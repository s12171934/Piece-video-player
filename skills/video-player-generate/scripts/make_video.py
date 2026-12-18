#!/usr/bin/env python3
"""장면 JSON(대본)으로 한국어 내레이션 설명 영상(mp4)과 타임라인을 만들어 Video Player 영상 폴더에 넣는다.

  make_video.py scenes.json                  설정의 영상 폴더에 만든다
  make_video.py scenes.json --force          같은 이름이 있으면 덮어쓴다
  make_video.py scenes.json --folder DIR --output 이름.mp4 --size 1280x720 --speed 1.1 --device mps
  make_video.py scenes.json --engine supertonic --voice M1   TTS 엔진·목소리를 고른다
  make_video.py scenes.json --preview DIR    TTS·영상 없이 슬라이드 PNG 만 만든다(배치 확인용)
  make_video.py scenes.json --render slides  단계마다 정지 슬라이드로 만든다(기본 frames: 움직이는 장면)
  make_video.py scenes.json --bgm auto       직접 합성한 배경음악을 깐다(auto|none|음악 파일)

기본값은 보드 피스 설정($VIDEO_PLAYER_DATA/settings/modules/video-player/<key>)에서 읽는다.
진행 상황은 stderr, 끝나면 결과 JSON 을 stdout 에 출력한다. 시스템 python3(3.9) 표준 라이브러리만 쓴다.
내레이션은 문장마다 따로 합성해 이어 붙이므로 자막과 스크립트 타임라인의 문장 시각이 실제 음성과 맞는다.
슬라이드는 헤드리스 브라우저로 HTML 을 찍어 만든다(slides.py). 브라우저가 없으면 제목·이미지만 있는
장면 JSON 에 한해 ffmpeg 로 단순 슬라이드를 그린다.
"""

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import wave
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import slides  # noqa: E402  (같은 폴더의 슬라이드 모듈)
import cdp  # noqa: E402  (헤드리스 Chrome 조작, 프레임 렌더링)

SKILL_NAME = "video-player-generate"
MODULE_ID = "video-player"
DEFAULT_DATA = Path.home() / "Library/Application Support/peace piece/Piece Data" / MODULE_ID
FONT = "/System/Library/Fonts/AppleSDGothicNeo.ttc"
SUBTITLE_FONT = "Apple SD Gothic Neo"
KEG_DIRS = ["/opt/homebrew/opt/ffmpeg-full/bin", "/usr/local/opt/ffmpeg-full/bin"]
FPS = 30
LEAD = 0.4  # 장면 시작 뒤 내레이션까지의 여유(초)
TAIL = 0.8  # 내레이션 뒤 다음 장면까지의 여유(초)
SENTENCE_GAP = 0.3  # 문장과 문장 사이 무음(초). 문장 앞뒤에 남기는 EDGE 와 합쳐 약 0.4초 쉰다
EDGE = 0.05  # 문장 앞뒤 무음을 자르고 남기는 여유(초)
LOUDNESS = -21.0  # 문장마다 맞추는 평균 음량(dB). 엔진이 문장마다 음량을 달리 내므로(최대 약 10dB 차) 맞춘다
PEAK = 0.93  # 음량을 올린 뒤 넘지 않게 하는 최고 진폭
# 앞 무음 자르기 → 뒤집어 다시 자르기(= 뒤 무음) → 원래 방향. -50dB 보다 작은 소리를 무음으로 본다.
TRIM_FILTER = ("silenceremove=start_periods=1:start_threshold=-50dB:start_silence={0},areverse,"
               "silenceremove=start_periods=1:start_threshold=-50dB:start_silence={0},areverse").format(EDGE)
DEFAULT_BACKGROUND = "#1E2A44"
SUBTITLE_MAX = 66  # 자막 한 덩어리 최대 글자 수(1920 폭 기준 두 줄). 이보다 긴 문장만 나눈다
BGM_VOLUME = 0.30  # 배경음악 기본 음량(내레이션이 나올 때는 덕킹으로 더 줄어든다)
BGM_FADE_IN, BGM_FADE_OUT = 2.0, 3.0
STEP_FADE = 0.35  # 단계(요점 등장·강조)가 바뀔 때 교차 페이드(초)
SCENE_FADE = 0.3  # 장면 처음·끝에 배경색으로 페이드(장면 전환)
RENDERS = ("frames", "slides")
PARALLEL_BROWSERS = 4
TIMELINE_VERSION = 2  # crates/video-player/src/protocol.rs 의 TIMELINE_VERSION
# crates/video-player/src/config.rs 의 TTS_ENGINES 와 같다. (이름, 진행 표시)
TTS_ENGINES = [("melotts", "MeloTTS KR"), ("supertonic", "Supertonic 3"),
               ("kokoro-ko", "Kokoro 한국어(Canora)"), ("qwen3", "Qwen3-TTS 1.7B(MLX)")]
DEVICE_ENGINES = ("melotts", "kokoro-ko")  # ttsDevice(cpu|mps)를 쓰는 엔진
VOICE = re.compile(r"^[A-Za-z0-9_.-]{0,64}$")
COLOR = re.compile(r"^#[0-9A-Fa-f]{6}$")


class Failure(Exception):
    """사용자에게 그대로 보일 오류."""


def slide_check(call, *args):
    try:
        return call(*args)
    except slides.SlideError as error:
        raise Failure(str(error))


def log(message):
    print(message, file=sys.stderr, flush=True)


# ---------- 데이터 폴더와 설정 ----------


def data_dir():
    """VIDEO_PLAYER_DATA → <root>/skills/video-player-generate/scripts/ 의 <root> → 보드 기본 피스 데이터 폴더."""
    env = os.environ.get("VIDEO_PLAYER_DATA", "").strip()
    if env:
        return Path(env).expanduser()
    scripts = Path(__file__).resolve().parent
    if scripts.name == "scripts" and scripts.parent.name == SKILL_NAME and scripts.parent.parent.name == "skills":
        return scripts.parent.parent.parent
    return DEFAULT_DATA


def read_setting(data, key):
    try:
        value = (data / "settings/modules" / MODULE_ID / key).read_text(encoding="utf-8").strip()
    except OSError:
        return None
    return value or None


def parse_speed(value):
    try:
        speed = float(value)
    except (TypeError, ValueError):
        raise Failure("TTS 속도는 0.5~2.0 사이 숫자여야 합니다: {}".format(value))
    if not 0.5 <= speed <= 2.0:
        raise Failure("TTS 속도는 0.5~2.0 사이 숫자여야 합니다: {}".format(value))
    return speed


def parse_size(value):
    match = re.fullmatch(r"(\d+)x(\d+)", value or "")
    sizes = [int(n) for n in match.groups()] if match else []
    if len(sizes) != 2 or any(n < 160 or n > 4096 or n % 2 for n in sizes):
        raise Failure("해상도는 1920x1080 형식(짝수, 160~4096)이어야 합니다: {}".format(value))
    return sizes[0], sizes[1]


def parse_device(value):
    if value not in ("cpu", "mps"):
        raise Failure("TTS 장치는 cpu 또는 mps 여야 합니다: {}".format(value))
    return value


def parse_engine(value):
    names = [name for name, _ in TTS_ENGINES]
    if value not in names:
        raise Failure("TTS 엔진은 {} 중 하나여야 합니다: {}".format(", ".join(names), value))
    return value


def parse_voice(value):
    if not VOICE.match(value or ""):
        raise Failure("목소리 이름은 64자 이하의 영문·숫자·_·-·. 만 쓸 수 있습니다: {}".format(value))
    return value or ""


def engine_python(data, engine):
    """엔진별 가상환경 python. melotts 는 1차 버전과 같은 $DATA/video-env/venv 를 쓴다."""
    base = data / "video-env"
    return (base if engine == "melotts" else base / engine) / "venv/bin/python"


def engine_voices(engine):
    """tts.py --list-voices(표준 라이브러리만 써서 시스템 python 으로 된다)."""
    tts = Path(__file__).resolve().parent / "tts.py"
    result = subprocess.run([sys.executable, str(tts), "--engine", engine, "--list-voices"],
                            capture_output=True, text=True)
    return [line.split("\t", 1)[0] for line in result.stdout.splitlines() if line.strip()]


def setting_or_default(data, key, default, parser):
    """설정 파일 값이 형식에 맞지 않으면 피스처럼 기본값을 쓴다."""
    value = read_setting(data, key)
    if value is not None:
        try:
            return parser(value)
        except Failure:
            log("[설정] {} 값이 올바르지 않아 기본값을 씁니다: {}".format(key, value))
    return parser(default)


# ---------- ffmpeg ----------


def has_filters(ffmpeg, names):
    try:
        output = subprocess.run([ffmpeg, "-hide_banner", "-filters"], capture_output=True, text=True, timeout=30).stdout
    except (OSError, subprocess.SubprocessError):
        return False
    found = {line.split()[1] for line in output.splitlines() if len(line.split()) > 2}
    return all(name in found for name in names)


def find_tools():
    """FFMPEG/FFPROBE → ffmpeg-full keg → PATH 중 subtitles·drawtext 필터가 있는 ffmpeg."""
    candidates = []
    if os.environ.get("FFMPEG"):
        candidates.append(os.environ["FFMPEG"])
    candidates += [os.path.join(d, "ffmpeg") for d in KEG_DIRS]
    for directory in os.environ.get("PATH", "").split(os.pathsep):
        if directory:
            candidates.append(os.path.join(directory, "ffmpeg"))
    ffmpeg = next(
        (c for c in candidates if os.access(c, os.X_OK) and has_filters(c, ["subtitles", "drawtext"])),
        None,
    )
    if not ffmpeg:
        raise Failure(
            "자막(subtitles)·글자(drawtext) 필터가 있는 ffmpeg 가 없습니다. "
            "설정 화면의 '환경 세팅'을 누르거나 `brew install ffmpeg-full` 을 실행하세요."
        )
    probes = [os.environ.get("FFPROBE", ""), os.path.join(os.path.dirname(ffmpeg), "ffprobe")]
    probes += [os.path.join(d, "ffprobe") for d in KEG_DIRS]
    probes.append(shutil.which("ffprobe") or "")
    ffprobe = next((p for p in probes if p and os.access(p, os.X_OK)), None)
    if not ffprobe:
        raise Failure("ffprobe 를 찾을 수 없습니다.")
    return ffmpeg, ffprobe


def run(command, what):
    result = subprocess.run(command, capture_output=True, text=True)
    if result.returncode != 0:
        tail = "\n".join(result.stderr.strip().splitlines()[-15:])
        raise Failure("{} 실패(종료 코드 {}):\n{}".format(what, result.returncode, tail))
    return result.stdout


def duration_of(ffprobe, path):
    output = run(
        [ffprobe, "-v", "error", "-show_entries", "format=duration", "-of", "default=nw=1:nk=1", str(path)],
        "길이 확인({})".format(Path(path).name),
    )
    try:
        return float(output.strip())
    except ValueError:
        raise Failure("길이를 읽을 수 없습니다: {}".format(path))


def filter_value(value):
    """필터 옵션 값 이스케이프(옵션 단계 → 필터그래프 단계)."""
    value = str(value).replace("\\", "\\\\").replace("'", "\\'").replace(":", "\\:")
    return re.sub(r"([\\'\[\],;])", r"\\\1", value)


# ---------- 장면 JSON ----------


def load_scenes(path):
    try:
        spec = json.loads(path.read_text(encoding="utf-8"))
    except OSError as error:
        raise Failure("장면 파일을 읽을 수 없습니다: {}".format(error))
    except ValueError as error:
        raise Failure("장면 파일이 올바른 JSON 이 아닙니다: {}".format(error))
    if not isinstance(spec, dict) or not isinstance(spec.get("scenes"), list) or not spec["scenes"]:
        raise Failure("장면 파일에 비어 있지 않은 scenes 배열이 필요합니다.")
    background = spec.get("background", DEFAULT_BACKGROUND)
    deck = slide_check(slides.parse_deck, spec)
    scenes = []
    for index, raw in enumerate(spec["scenes"], 1):
        where = "scenes[{}]".format(index - 1)
        if not isinstance(raw, dict):
            raise Failure("{} 는 객체여야 합니다.".format(where))
        heading = str(raw.get("heading") or "").strip()
        narration = " ".join(str(raw.get("narration") or "").split())
        if not heading or "\n" in heading:
            raise Failure("{}.heading(슬라이드 제목, 한 줄)이 필요합니다.".format(where))
        if not narration:
            raise Failure("{}.narration(내레이션)이 필요합니다.".format(where))
        image = None
        if raw.get("image"):
            image = (path.parent / str(raw["image"])).resolve()
            if not image.is_file():
                raise Failure("{}.image 파일이 없습니다: {}".format(where, image))
        color = raw.get("background", background)
        if not isinstance(color, str) or not COLOR.match(color):
            raise Failure("{}.background 는 #RRGGBB 형식이어야 합니다: {}".format(where, color))
        section = str(raw.get("section") or "").strip() or None
        count = len(narration_sentences(narration))
        layout = slide_check(slides.parse_layout, raw, where, count)
        captions = parse_captions(raw.get("captions"), where, count)
        scenes.append({"index": index, "heading": heading, "narration": narration, "captions": captions,
                       "image": image, "section": section, "background": color, "layout": layout})
    return spec, deck, scenes


def parse_captions(value, where, count):
    """자막 표기(선택). 내레이션은 읽는 대로("십이월 십오일", "에이아이") 쓰고, 자막·스크립트에는
    숫자·영문을 섞은 표기("12월 15일", "AI")를 보이게 한다. 내레이션 문장 수와 같은 개수여야 한다."""
    if value is None:
        return None
    if not isinstance(value, list) or not all(isinstance(v, str) and v.strip() and "\n" not in v for v in value):
        raise Failure("{}.captions 는 한 줄 문자열 배열이어야 합니다.".format(where))
    if len(value) != count:
        raise Failure("{}.captions 는 내레이션 문장 수({}개)와 같아야 합니다: {}개".format(where, count, len(value)))
    return [" ".join(v.split()) for v in value]


def parse_bgm(value, base):
    """배경음악: none(기본) | auto(직접 합성 루프) | 음악 파일 경로(장면 JSON 기준). 객체면 {"src", "volume"}."""
    volume = BGM_VOLUME
    if isinstance(value, dict):
        try:
            volume = float(value.get("volume", BGM_VOLUME))
        except (TypeError, ValueError):
            volume = -1
        if not 0 < volume <= 1:
            raise Failure("bgm.volume 은 0 초과 1 이하 숫자여야 합니다: {}".format(value.get("volume")))
        value = value.get("src", "auto")
    if value in (None, False, "", "none"):
        return None
    if value in (True, "auto"):
        return ("auto", volume)
    path = (base / str(value)).expanduser().resolve()
    if not path.is_file():
        raise Failure("배경음악 파일이 없습니다: {}".format(path))
    return (path, volume)


def output_name(value):
    """영상 폴더 기준 상대 경로. 숨김·상위 경로는 거절하고 확장자가 없으면 .mp4 를 붙인다."""
    name = str(value or "").strip()
    parts = name.split("/")
    if not name or name.startswith("/") or any(not p or p.startswith(".") for p in parts):
        raise Failure("출력 이름이 올바르지 않습니다(점으로 시작하거나 빈 경로는 안 됨): {}".format(value))
    if not parts[-1].lower().endswith(".mp4"):
        if re.search(r"\.[A-Za-z0-9]{2,4}$", parts[-1]):
            raise Failure("출력 파일은 .mp4 여야 합니다: {}".format(value))
        name += ".mp4"
    return name


# ---------- 자막·목차 ----------


def srt_time(seconds):
    millis = int(round(seconds * 1000))
    hours, millis = divmod(millis, 3600000)
    minutes, millis = divmod(millis, 60000)
    secs, millis = divmod(millis, 1000)
    return "{:02d}:{:02d}:{:02d},{:03d}".format(hours, minutes, secs, millis)


def narration_sentences(narration):
    """스크립트 타임라인 한 줄 = 내레이션 한 문장(`.`·`?`·`!` 로 끝나는 단위)."""
    return [s.strip() for s in re.split(r"(?<=[.!?。…])\s+", narration) if s.strip()]


def split_long(sentence):
    """자막은 문장을 통째로 보인다(두 줄까지는 libass 가 줄을 바꾼다). 두 줄을 넘는 문장만
    가운데에 가까운 쉼표, 없으면 공백에서 나눈다(문장 중간에서 자막이 바뀌면 읽기 어렵다)."""
    pieces = []
    while len(sentence) > SUBTITLE_MAX:
        half = min(len(sentence) // 2 + 8, SUBTITLE_MAX - 4)
        cut = sentence.rfind(", ", 0, half)
        if cut < len(sentence) // 3:
            cut = sentence.rfind(" ", 0, half)
        if cut < 12:
            break
        pieces.append(sentence[: cut + 1].strip())
        sentence = sentence[cut + 1 :].strip()
    pieces.append(sentence)
    return pieces


def sentence_starts(lengths, lead):
    """문장 음성 길이로 각 문장의 장면 안 시작 시각을 낸다(문장 사이 SENTENCE_GAP)."""
    starts, cursor = [], lead
    for length in lengths:
        starts.append(cursor)
        cursor += length + SENTENCE_GAP
    return starts


def subtitle_cues(sentences, starts, voice_end):
    """문장마다 실제 시작 시각부터 다음 문장 시작까지 자막을 띄운다.
    자막 두 줄을 넘는 문장은 조각의 글자 수에 비례해 그 문장 구간을 나눈다(첫 조각 = 문장 시작)."""
    cues = []
    for index, (sentence, start) in enumerate(zip(sentences, starts)):
        end = starts[index + 1] if index + 1 < len(starts) else voice_end
        pieces = split_long(sentence)
        weights = [max(1, len(re.sub(r"\s", "", p))) for p in pieces]
        total, cursor = float(sum(weights)), start
        for piece, weight in zip(pieces, weights):
            stop = cursor + (end - start) * weight / total
            cues.append((cursor, stop, piece))
            cursor = stop
    return cues


def write_srt(path, cues):
    blocks = ["{}\n{} --> {}\n{}\n".format(i, srt_time(a), srt_time(b), text) for i, (a, b, text) in enumerate(cues, 1)]
    path.write_text("\n".join(blocks), encoding="utf-8")


def table_of_contents(scenes, durations):
    """장면 단위 목차. 연속된 장면이 같은 section 이면 section 이름으로 하나로 묶는다."""
    chapters, cursor, previous = [], 0.0, None
    for scene, length in zip(scenes, durations):
        section = scene["section"]
        if section is None or section != previous:
            chapters.append({"time": round(cursor, 3), "title": section or scene["heading"], "end": cursor + length})
        else:
            chapters[-1]["end"] = cursor + length
        previous = section
        cursor += length
    return chapters


def script_timeline(scene_script, durations):
    """스크립트 타임라인: 문장마다 영상 전체 기준 시작 시각(초, 소수 3자리)과 문장. 자막 시작과 같다."""
    script, offset = [], 0.0
    for lines, length in zip(scene_script, durations):
        for start, sentence in lines:
            script.append({"time": round(offset + start, 3), "text": sentence})
        offset += length
    return script


def metadata_value(text):
    return re.sub(r"([=;#\\\n])", r"\\\1", text)


def write_ffmetadata(path, title, chapters):
    lines = [";FFMETADATA1", "title=" + metadata_value(title)]
    for chapter in chapters:
        lines += ["[CHAPTER]", "TIMEBASE=1/1000", "START={}".format(int(round(chapter["time"] * 1000))),
                  "END={}".format(int(round(chapter["end"] * 1000))), "title=" + metadata_value(chapter["title"])]
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")


# ---------- 렌더링 ----------


def text_width(text):
    """글꼴 크기 1 기준 대략 폭(한글·전각 1, 나머지 0.55)."""
    return sum(1.0 if ord(ch) > 0x2E80 else 0.55 for ch in text)


def title_size(text, width, base):
    return int(max(24, min(base, width * 0.88 / max(1.0, text_width(text)))))


def wav_length(path, ffprobe):
    """WAV 길이(초). 표준 WAV 가 아니면 ffprobe 로 잰다."""
    try:
        with wave.open(str(path), "rb") as handle:
            return handle.getnframes() / float(handle.getframerate())
    except (wave.Error, EOFError, OSError):
        return duration_of(ffprobe, path)


def synthesize(scenes, work, data, tts_options, ffmpeg, ffprobe):
    """문장마다 따로 합성하고 장면마다 문장 사이에 SENTENCE_GAP 무음을 넣어 잇는다.
    장면마다 (음성 파일, 문장 목록, 문장별 길이)."""
    engine, voice, speed, device = tts_options
    label = dict(TTS_ENGINES)[engine]
    tts = Path(__file__).resolve().parent / "tts.py"
    python = engine_python(data, engine)
    stub = os.environ.get("VIDEO_PLAYER_TTS_STUB") == "1"
    if not os.access(str(python), os.X_OK):
        if not stub:
            raise Failure(
                "{} 엔진 가상환경이 없습니다({}). 설정 화면의 '환경 세팅'을 누르거나 "
                "`setup-env.sh --engine {}` 를 실행한 뒤 다시 시도하세요.".format(engine, python, engine)
            )
        python = Path(sys.executable)
    jobs, plan = [], []
    for scene in scenes:
        sentences = narration_sentences(scene["narration"])
        files = []
        for number, sentence in enumerate(sentences, 1):
            out = work / "voice_{:02d}_{:02d}.wav".format(scene["index"], number)
            jobs.append({"text": sentence, "out": str(out)})
            files.append(out)
        plan.append((scene, sentences, files))
    jobs_file = work / "tts-jobs.json"
    jobs_file.write_text(json.dumps(jobs, ensure_ascii=False), encoding="utf-8")
    log("[1/4] 내레이션 합성: {}개 장면, {}개 문장(엔진 {}{}{}, 속도 {}{})".format(
        len(scenes), len(jobs), engine, " — 테스트용 대체 음성" if stub else " — " + label,
        ", 목소리 " + voice if voice else "", speed, ", 장치 " + device if engine in DEVICE_ENGINES else ""))
    command = [str(python), str(tts), "--engine", engine, "--jobs", str(jobs_file), "--speed", str(speed),
               "--device", device]
    if voice:
        command += ["--voice", voice]
    result = subprocess.run(command, stdout=sys.stderr, env=dict(os.environ, FFMPEG=ffmpeg))
    if result.returncode != 0:
        raise Failure("내레이션 합성 실패({} 엔진, 종료 코드 {}). 위 출력을 확인하세요.".format(engine, result.returncode))

    voices = []
    for scene, sentences, files in plan:
        # 엔진마다 문장 앞뒤 무음 길이가 다르다(0.1~0.7초). 잘라서 문장 시작 = 실제 말 시작에 맞춘다.
        trimmed = []
        for path in files:
            out = path.with_suffix(".trim.wav")
            run([ffmpeg, "-hide_banner", "-y", "-nostdin", "-i", str(path), "-af", TRIM_FILTER,
                 "-ar", "48000", "-ac", "1", "-c:a", "pcm_s16le", str(out)], "문장 무음 자르기({})".format(path.name))
            # 무음뿐인 결과(엔진 오류 등)는 원본을 쓴다.
            source = out if wav_length(out, ffprobe) > 0.05 else path
            trimmed.append(level_sentence(ffmpeg, source))
        files = trimmed
        lengths = [wav_length(f, ffprobe) for f in files]
        voice_file = work / "voice_{:02d}.wav".format(scene["index"])
        inputs, graph = [], []
        for number, path in enumerate(files):
            inputs += ["-i", str(path)]
            pad = ",apad=pad_dur={}".format(SENTENCE_GAP) if number + 1 < len(files) else ""
            graph.append("[{}:a]aresample=48000,aformat=sample_fmts=s16:channel_layouts=mono{}[s{}]".format(
                number, pad, number))
        graph.append("{}concat=n={}:v=0:a=1[a]".format("".join("[s{}]".format(n) for n in range(len(files))), len(files)))
        run([ffmpeg, "-hide_banner", "-y", "-nostdin"] + inputs +
            ["-filter_complex", ";".join(graph), "-map", "[a]", "-c:a", "pcm_s16le", str(voice_file)],
            "장면 {} 음성 잇기".format(scene["index"]))
        voices.append((voice_file, sentences, lengths))
    return voices


def mean_volume(ffmpeg, path):
    output = subprocess.run([ffmpeg, "-hide_banner", "-nostdin", "-i", str(path), "-af", "volumedetect", "-f", "null", "-"],
                            capture_output=True, text=True).stderr
    match = re.search(r"mean_volume:\s*(-?[0-9.]+) dB", output)
    return float(match.group(1)) if match else None


def level_sentence(ffmpeg, path):
    """문장 음성의 평균 음량을 LOUDNESS 에 맞추고, 올린 소리가 깨지지 않게 PEAK 로 제한한다."""
    level = mean_volume(ffmpeg, path)
    if level is None or level < -70:
        return path
    gain = max(-12.0, min(12.0, LOUDNESS - level))
    out = path.with_name(path.stem.replace(".trim", "") + ".level.wav")
    run([ffmpeg, "-hide_banner", "-y", "-nostdin", "-i", str(path), "-af",
         "volume={:.2f}dB,alimiter=limit={}:level=disabled".format(gain, PEAK),
         "-ar", "48000", "-ac", "1", "-c:a", "pcm_s16le", str(out)], "문장 음량 맞추기({})".format(path.name))
    return out


def render_scene(ffmpeg, scene, voice, voice_length, cues, work, size, total):
    """브라우저가 없을 때의 단순 슬라이드(단색 배경 + 제목 + 이미지)."""
    width, height = size
    length = LEAD + voice_length + TAIL
    index = scene["index"]
    title_file = work / "title_{:02d}.txt".format(index)
    title_file.write_text(scene["heading"], encoding="utf-8")
    srt = work / "scene_{:02d}.srt".format(index)
    write_srt(srt, cues)
    clip = work / "clip_{:02d}.mp4".format(index)

    short = min(width, height)
    inputs = ["-f", "lavfi", "-i", "color=c={}:s={}x{}:r={}:d={:.3f}".format(
        scene["background"].replace("#", "0x"), width, height, FPS, length)]
    graph = []
    base = "[0:v]"
    if scene["image"]:
        # 제목 띠 아래, 자막 위 영역에 비율을 지켜 맞추고 남는 곳은 배경색 여백.
        box_w, box_h = int(width * 0.9) // 2 * 2, int(height * 0.58) // 2 * 2
        top = int(height * 0.17)
        inputs += ["-loop", "1", "-framerate", str(FPS), "-i", str(scene["image"])]
        graph.append("[1:v]scale={}:{}:force_original_aspect_ratio=decrease,format=rgba[img]".format(box_w, box_h))
        graph.append("{}[img]overlay=x=(W-w)/2:y={}+({}-h)/2:shortest=1[bg]".format(base, top, box_h))
        base = "[bg]"
        audio_index = 2
        font_size = title_size(scene["heading"], width, short * 0.068)
        title_y = "{}-th/2".format(int(height * 0.09))
    else:
        audio_index = 1
        font_size = title_size(scene["heading"], width, short * 0.095)
        title_y = "(h-th)/2-{}".format(int(height * 0.08))
    inputs += ["-i", str(voice)]

    font = filter_value(FONT)
    drawings = ["drawtext=fontfile={}:textfile={}:expansion=none:fontcolor=white:fontsize={}:x=(w-tw)/2:y={}"
                ":shadowcolor=black@0.5:shadowx=2:shadowy=2".format(font, filter_value(title_file), font_size, title_y)]
    if scene["section"]:
        section_file = work / "section_{:02d}.txt".format(index)
        section_file.write_text(scene["section"], encoding="utf-8")
        drawings.append("drawtext=fontfile={}:textfile={}:expansion=none:fontcolor=white@0.7:fontsize={}:x={}:y={}".format(
            font, filter_value(section_file), int(short * 0.032), int(width * 0.04), int(height * 0.04)))
    drawings.append(subtitle_filter(srt, size))
    graph.append("{}{},format=yuv420p[v]".format(base, ",".join(drawings)))
    return encode_scene(ffmpeg, inputs, graph, audio_index, length, clip, scene, total)


def subtitle_filter(srt, size):
    """자막: 반투명 검은 상자 위 흰 글자(밝은·어두운 슬라이드 모두에서 읽힌다)."""
    width, height = size
    short = min(width, height)
    # SRT 는 libass 기본 해상도(384x288) 기준으로 크기·여백이 정해진다.
    scale = 288.0 / height
    style = ("FontName={},FontSize={},PrimaryColour=&H00FFFFFF,OutlineColour=&H70000000,BackColour=&H70000000,"
             "BorderStyle=3,Outline=1.2,Shadow=0,MarginV={},MarginL={},MarginR={}").format(
        SUBTITLE_FONT, round(short * 0.042 * scale, 1), int(height * 0.055 * scale), int(384 * 0.08), int(384 * 0.08))
    return "subtitles=filename={}:charenc=UTF-8:force_style={}".format(filter_value(srt), filter_value(style))


def encode_scene(ffmpeg, inputs, graph, audio_index, length, clip, scene, total):
    graph = graph + ["[{}:a]aresample=48000,adelay=delays={}:all=1,apad,atrim=0:{:.3f},asetpts=N/SR/TB[a]".format(
        audio_index, int(LEAD * 1000), length)]
    command = [ffmpeg, "-hide_banner", "-y", "-nostdin"] + inputs + [
        "-filter_complex", ";".join(graph), "-map", "[v]", "-map", "[a]", "-t", "{:.3f}".format(length),
        "-c:v", "libx264", "-preset", "medium", "-crf", "20", "-pix_fmt", "yuv420p", "-r", str(FPS),
        "-c:a", "aac", "-b:a", "192k", "-ar", "48000", "-ac", "2", str(clip)]
    log("[2/4] 장면 {}/{} 렌더링: {} ({:.1f}초)".format(scene["index"], total, scene["heading"], length))
    run(command, "장면 {} 렌더링".format(scene["index"]))
    return clip


def slide_states(scene):
    return slides.states(scene["layout"], len(narration_sentences(scene["narration"])))


def draw_slides(browser, deck, scenes, size, folder, prefix="slide"):
    """장면마다 단계 상태별 PNG. {장면 번호: [(문장 번호, PNG)]}."""
    pages, plan = [], {}
    for scene in scenes:
        plan[scene["index"]] = []
        for step, (sentence, state) in enumerate(slide_states(scene), 1):
            out = folder / "{}_{:02d}_{}.png".format(prefix, scene["index"], step)
            pages.append((slides.slide_html(deck, scene, scene["layout"], state, len(scenes)), out))
            plan[scene["index"]].append((sentence, out))
    log("슬라이드 {}장 찍기({})".format(len(pages), Path(browser).name))
    slide_check(slides.render_pages, browser, pages, size, folder)
    return plan


def render_scene_slides(ffmpeg, scene, voice, voice_length, cues, starts, pictures, work, size, total):
    """슬라이드 PNG(단계별)를 문장 시작 시각에 맞춰 바꾸고 자막·음성을 얹는다."""
    length = LEAD + voice_length + TAIL
    index = scene["index"]
    srt = work / "scene_{:02d}.srt".format(index)
    write_srt(srt, cues)
    clip = work / "clip_{:02d}.mp4".format(index)
    times = [0.0] + [starts[sentence - 1] for sentence, _ in pictures[1:]] + [length]
    width, height = size
    inputs, graph = [], []
    last = len(pictures) - 1
    for number, (_, picture) in enumerate(pictures):
        # 다음 단계와 STEP_FADE 만큼 겹치도록 마지막이 아닌 단계는 그만큼 길게 둔다.
        span = times[number + 1] - times[number] + (STEP_FADE if number < last else 0)
        inputs += ["-loop", "1", "-framerate", str(FPS), "-t", "{:.3f}".format(span), "-i", str(picture)]
        graph.append("[{}:v]scale={}:{},setsar=1,fps={},format=yuv420p[p{}]".format(number, width, height, FPS, number))
    current = "[p0]"
    for number in range(1, len(pictures)):
        # 새 단계는 그 문장이 시작될 때 나타나기 시작한다.
        graph.append("{}[p{}]xfade=transition=fade:duration={}:offset={:.3f}[x{}]".format(
            current, number, STEP_FADE, times[number], number))
        current = "[x{}]".format(number)
    color = scene["background"].replace("#", "0x")
    graph.append("{}fade=t=in:st=0:d={f}:c={c},fade=t=out:st={o:.3f}:d={f}:c={c},{s},format=yuv420p[v]".format(
        current, f=SCENE_FADE, c=color, o=max(0.0, length - SCENE_FADE), s=subtitle_filter(srt, size)))
    inputs += ["-i", str(voice)]
    return encode_scene(ffmpeg, inputs, graph, len(pictures), length, clip, scene, total)


def frame_plan(windows, length):
    """[(찍을 시각, 화면에 머무는 시간)]. 움직이는 구간은 1/FPS 마다, 그 사이는 한 장을 늘려 쓴다."""
    plan, cursor, step = [], 0.0, 1.0 / FPS
    for begin, end in windows:
        if begin > cursor + 1e-6:
            plan.append((cursor, begin - cursor))
            cursor = begin
        count = max(1, int(round((end - cursor) * FPS)))
        plan += [(cursor + k * step, step) for k in range(count)]
        cursor += count * step
    if length > cursor + 1e-6:
        plan.append((cursor, length - cursor))
    return plan


def capture_frames(browser, deck, jobs, size, total, work):
    """jobs: [(scene, 장면 안 문장 시작 시각, 장면 길이)] → {장면 번호: [(JPEG, 머무는 시간)]}.
    브라우저 PARALLEL_BROWSERS 개가 장면을 나눠 찍는다."""
    from concurrent.futures import ThreadPoolExecutor
    lanes = [jobs[n::PARALLEL_BROWSERS] for n in range(PARALLEL_BROWSERS)]
    result = {}

    def lane(group):
        if not group:
            return
        with cdp.Browser(browser, size) as tab:
            for scene, starts, length in group:
                folder = work / "frames_{:02d}".format(scene["index"])
                folder.mkdir()
                page = folder / "scene.html"
                page.write_text(slides.motion_html(deck, scene, scene["layout"], total, starts), encoding="utf-8")
                tab.open(page.as_uri())
                plan = frame_plan(slides.motion_windows(scene["layout"], starts, length), length)
                shots = []
                for number, (moment, hold) in enumerate(plan):
                    out = folder / "f_{:05d}.jpg".format(number)
                    tab.evaluate("render({:.4f})".format(moment))
                    tab.shot(str(out))
                    shots.append((out, hold))
                result[scene["index"]] = shots
                log("[2/4] 장면 {}/{} 프레임: {}장(움직임 {:.1f}초 / 장면 {:.1f}초)".format(
                    scene["index"], total, len(shots), sum(h for _, h in shots if h < 0.05), length))

    with ThreadPoolExecutor(max_workers=PARALLEL_BROWSERS) as pool:
        for future in [pool.submit(lane, group) for group in lanes]:
            try:
                future.result()
            except cdp.CdpError as error:
                raise Failure("프레임 렌더링 실패: {}".format(error))
    return result


def render_scene_frames(ffmpeg, scene, voice, length, cues, shots, work, size, total):
    """찍은 프레임(정지 구간은 한 장을 늘림)을 30fps 영상으로 잇고 자막·음성을 얹는다."""
    index = scene["index"]
    srt = work / "scene_{:02d}.srt".format(index)
    write_srt(srt, cues)
    listing = work / "frames_{:02d}.txt".format(index)
    lines = []
    for path, hold in shots:
        lines += [concat_list_entry(path), "duration {:.5f}".format(hold)]
    lines.append(concat_list_entry(shots[-1][0]))  # concat 은 마지막 장의 길이를 쓰지 않으므로 한 번 더
    listing.write_text("\n".join(lines) + "\n", encoding="utf-8")
    width, height = size
    color = scene["background"].replace("#", "0x")
    inputs = ["-f", "concat", "-safe", "0", "-i", str(listing), "-i", str(voice)]
    graph = ["[0:v]fps={fps},scale={w}:{h},setsar=1,fade=t=out:st={o:.3f}:d={f}:c={c},{s},format=yuv420p[v]".format(
        fps=FPS, w=width, h=height, o=max(0.0, length - SCENE_FADE), f=SCENE_FADE, c=color, s=subtitle_filter(srt, size))]
    clip = work / "clip_{:02d}.mp4".format(index)
    return encode_scene(ffmpeg, inputs, graph, 1, length, clip, scene, total)


def concat_list_entry(path):
    return "file '{}'".format(str(path).replace("'", "'\\''"))


def make_video(args):
    data = data_dir()
    scenes_path = Path(args.scenes).expanduser().resolve()
    spec, deck, scenes = load_scenes(scenes_path)
    browser = slides.find_browser()
    if args.preview:
        return preview(args, deck, scenes, browser, data)
    render_mode = args.render or spec.get("render") or "frames"
    if render_mode not in RENDERS:
        raise Failure("render 는 {} 중 하나여야 합니다: {}".format("·".join(RENDERS), render_mode))
    if browser is None and slides.uses_slides(deck, [s["layout"] for s in scenes]):
        raise Failure(NO_BROWSER)
    if browser is None:
        render_mode = "slides"

    folder_value = args.folder or read_setting(data, "folder")
    if not folder_value:
        raise Failure("영상 폴더가 정해지지 않았습니다. 피스 설정에서 영상 폴더를 고르거나 --folder 를 주세요.")
    folder = Path(folder_value).expanduser()
    if not folder.is_absolute() or not folder.is_dir():
        raise Failure("영상 폴더를 찾을 수 없습니다: {}".format(folder))
    size = parse_size(args.size) if args.size else setting_or_default(data, "videoSize", "1920x1080", parse_size)
    speed = parse_speed(args.speed) if args.speed else setting_or_default(data, "ttsSpeed", "1.0", parse_speed)
    device = parse_device(args.device) if args.device else setting_or_default(data, "ttsDevice", "cpu", parse_device)
    engine = parse_engine(args.engine) if args.engine else setting_or_default(data, "ttsEngine", "melotts", parse_engine)
    if args.voice is not None:
        voice = parse_voice(args.voice)
    elif args.engine and args.engine != (read_setting(data, "ttsEngine") or "melotts"):
        voice = ""  # 설정과 다른 엔진을 고르면 설정 목소리는 그 엔진 것이 아니므로 기본 목소리
    else:
        voice = setting_or_default(data, "ttsVoice", "", parse_voice)
        if voice and voice.lower() not in [v.lower() for v in engine_voices(engine)]:
            log("[설정] ttsVoice '{}' 는 {} 엔진 목소리가 아니어서 기본 목소리를 씁니다.".format(voice, engine))
            voice = ""
    tts_options = (engine, voice, speed, device)
    bgm = parse_bgm(args.bgm if args.bgm is not None else spec.get("bgm"), scenes_path.parent)
    name = output_name(args.output or spec.get("output") or scenes_path.stem)
    title = str(spec.get("title") or Path(name).stem)

    target = folder / name
    timeline = target.with_name(target.name + ".timeline.json")
    existing = [p for p in (target, timeline) if os.path.lexists(str(p))]
    if existing and not args.force:
        raise Failure("같은 이름이 이미 있습니다: {}. 덮어쓰려면 --force 를 주세요.".format(
            ", ".join(str(p) for p in existing)))
    if target.is_dir():
        raise Failure("같은 이름의 폴더가 있습니다: {}".format(target))
    ffmpeg, ffprobe = find_tools()
    warnings = image_warnings(ffprobe, scenes, size)
    log("렌더링: {}".format("프레임(움직이는 장면, 변화 구간만 30fps)" if render_mode == "frames" else "슬라이드(단계별 정지 화면)"))
    log("데이터 폴더: {}\nffmpeg: {}\nTTS 엔진: {}{}\n슬라이드: {}\n출력: {} ({}x{})".format(
        data, ffmpeg, engine, " (목소리 {})".format(voice) if voice else "",
        browser or "브라우저 없음 — 단순 슬라이드(제목·이미지)", target, size[0], size[1]))

    work = Path(tempfile.mkdtemp(prefix="video-player-generate-"))
    part = target.with_name(".{}.part.mp4".format(target.name))
    timeline_part = target.with_name(".{}.timeline.json.part".format(target.name))
    try:
        frames = render_mode == "frames"
        pictures = draw_slides(browser, deck, scenes, size, work) if browser and not frames else None
        voices = synthesize(scenes, work, data, tts_options, ffmpeg, ffprobe)
        timing = []
        for scene, (voice_file, sentences, lengths) in zip(scenes, voices):
            voice_length = duration_of(ffprobe, voice_file)
            timing.append((voice_length, sentence_starts(lengths, LEAD)))
        shots = capture_frames(browser, deck, [(scene, starts, LEAD + length + TAIL)
                                               for scene, (length, starts) in zip(scenes, timing)],
                               size, len(scenes), work) if frames else None
        clips, scene_script = [], []
        for scene, (voice_file, sentences, lengths), (voice_length, starts) in zip(scenes, voices, timing):
            shown = scene["captions"] or sentences
            cues = subtitle_cues(shown, starts, LEAD + voice_length)
            if shots:
                clips.append(render_scene_frames(ffmpeg, scene, voice_file, LEAD + voice_length + TAIL, cues,
                                                 shots[scene["index"]], work, size, len(scenes)))
            elif pictures:
                clips.append(render_scene_slides(ffmpeg, scene, voice_file, voice_length, cues, starts,
                                                 pictures[scene["index"]], work, size, len(scenes)))
            else:
                clips.append(render_scene(ffmpeg, scene, voice_file, voice_length, cues, work, size, len(scenes)))
            scene_script.append(list(zip(starts, shown)))
        durations = [duration_of(ffprobe, c) for c in clips]
        chapters = table_of_contents(scenes, durations)
        script = script_timeline(scene_script, durations)

        log("[3/4] 장면 잇기와 목차(챕터) 넣기")
        concat = work / "concat.txt"
        concat.write_text("\n".join(concat_list_entry(c) for c in clips) + "\n", encoding="utf-8")
        metadata = work / "chapters.txt"
        write_ffmetadata(metadata, title, chapters)
        target.parent.mkdir(parents=True, exist_ok=True)
        if bgm:
            source, volume = bgm
            if source == "auto":
                source = work / "bgm-loop.wav"
                run([sys.executable, str(Path(__file__).resolve().parent / "bgm.py"), str(source)], "배경음악 합성")
            length = sum(durations)
            log("배경음악: {} (음량 {}, 내레이션 덕킹)".format("직접 합성 루프" if bgm[0] == "auto" else source, volume))
            # 음악은 영상 길이만큼 반복하고 앞뒤 페이드. 내레이션이 나오면 사이드체인으로 줄인다.
            graph = ("[0:a]asplit=2[nar][sc];[1:a]aresample=48000,volume={v},afade=t=in:d={fi},"
                     "afade=t=out:st={fo:.3f}:d={fd}[bg];[bg][sc]sidechaincompress=threshold=0.03:ratio=6:"
                     "attack=40:release=600[bgd];[nar][bgd]amix=inputs=2:duration=first:normalize=0[a]").format(
                v=volume, fi=BGM_FADE_IN, fo=max(0.0, length - BGM_FADE_OUT), fd=BGM_FADE_OUT)
            run([ffmpeg, "-hide_banner", "-y", "-nostdin", "-f", "concat", "-safe", "0", "-i", str(concat),
                 "-stream_loop", "-1", "-i", str(source), "-i", str(metadata),
                 "-filter_complex", graph, "-map", "0:v", "-map", "[a]", "-map_metadata", "2", "-map_chapters", "2",
                 "-t", "{:.3f}".format(length), "-c:v", "copy", "-c:a", "aac", "-b:a", "192k", "-ar", "48000",
                 "-movflags", "+faststart", "-f", "mp4", str(part)], "영상 합치기(배경음악)")
        else:
            run([ffmpeg, "-hide_banner", "-y", "-nostdin", "-f", "concat", "-safe", "0", "-i", str(concat),
                 "-i", str(metadata), "-map", "0", "-map_metadata", "1", "-map_chapters", "1",
                 "-c", "copy", "-movflags", "+faststart", "-f", "mp4", str(part)], "영상 합치기")

        log("[4/4] 타임라인 쓰기와 영상 옮기기")
        timeline_doc = {"version": TIMELINE_VERSION,
                        "chapters": [{"time": c["time"], "title": c["title"]} for c in chapters],
                        "script": script}
        timeline_part.write_text(json.dumps(timeline_doc, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        os.replace(str(timeline_part), str(timeline))
        os.replace(str(part), str(target))
        total = duration_of(ffprobe, target)
    finally:
        for leftover in (part, timeline_part):
            if os.path.lexists(str(leftover)):
                os.unlink(str(leftover))
        if args.keep_work:
            log("작업 폴더(남겨 둠): {}".format(work))
        else:
            shutil.rmtree(str(work), ignore_errors=True)

    return {
        "output": str(target),
        "name": name,
        "timeline": str(timeline),
        "duration": round(total, 3),
        "size": "{}x{}".format(*size),
        "engine": engine,
        "voice": voice,
        "render": render_mode,
        "bgm": None if not bgm else ("auto" if bgm[0] == "auto" else str(bgm[0])),
        "warnings": warnings,
        "chapters": timeline_doc["chapters"],
        "script": script,
    }


def image_size(ffprobe, path):
    try:
        out = subprocess.run([ffprobe, "-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height",
                              "-of", "csv=p=0", str(path)], capture_output=True, text=True, timeout=30).stdout
        w, h = (int(n) for n in out.strip().split(",")[:2])
        return w, h
    except (OSError, ValueError, subprocess.SubprocessError):
        return None


def image_warnings(ffprobe, scenes, size):
    """이미지가 슬라이드에서 원본보다 크게(확대돼 흐리게) 보이면 경고한다.
    본문 옆·표지 이미지 상자는 화면 폭의 약 41~46%, 이미지만 있는 장면은 약 90% x 높이 60%."""
    width, height = size
    found = []
    for scene in scenes:
        if not scene["image"] or not ffprobe:
            continue
        dims = image_size(ffprobe, scene["image"])
        if not dims:
            continue
        w, h = dims
        layout = scene["layout"]
        if layout.get("layout") == "cover":
            box_w, box_h = width * 0.46, height * 0.68
        elif layout.get("kind"):
            box_w, box_h = width * 0.41, height * 0.6
        else:
            box_w, box_h = width * 0.9, height * 0.6
        shown = min(box_w, box_h * w / float(h))
        if w < shown * 0.95:
            found.append("장면 {} 이미지 {}: 원본 폭 {}px 가 화면 표시 폭 약 {}px 보다 작아 흐리게 보입니다. "
                         "더 큰 원본(기사 사진이면 큰 사이즈 URL)을 쓰세요.".format(
                             scene["index"], scene["image"].name, w, int(shown)))
    for message in found:
        log("[경고] " + message)
    return found


NO_BROWSER = ("이 장면 JSON 은 본문 슬라이드(bullets·code·quote·table·html·subtitle·theme 등)를 써서 "
              "헤드리스 브라우저가 필요합니다. Google Chrome(또는 Chromium·Edge·Brave)을 설치하거나 "
              "VIDEO_PLAYER_BROWSER 에 실행 파일 경로를 주세요.")


def preview(args, deck, scenes, browser, data):
    """TTS·영상 없이 슬라이드 PNG(단계마다 한 장)만 만든다."""
    if browser is None:
        raise Failure(NO_BROWSER)
    size = parse_size(args.size) if args.size else setting_or_default(data, "videoSize", "1920x1080", parse_size)
    folder = Path(args.preview).expanduser().resolve()
    folder.mkdir(parents=True, exist_ok=True)
    stale = sorted(folder.glob("slide_*.png"))
    if stale and not args.force:
        raise Failure("미리보기 폴더에 이전 슬라이드가 있습니다: {}. 지우거나 --force 를 주세요.".format(folder))
    for path in stale:
        path.unlink()
    plan = draw_slides(browser, deck, scenes, size, folder)
    try:
        warnings = image_warnings(find_tools()[1], scenes, size)
    except Failure:
        warnings = []
    for path in folder.glob("slide_*.html"):
        path.unlink()
    return {"preview": str(folder), "size": "{}x{}".format(*size), "warnings": warnings,
            "slides": [{"scene": index, "sentence": sentence, "png": str(png)}
                       for index, steps in sorted(plan.items()) for sentence, png in steps]}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("scenes", help="장면 JSON 파일")
    parser.add_argument("--folder", help="출력 폴더(기본: 피스 설정의 영상 폴더)")
    parser.add_argument("--output", help="출력 파일 이름(기본: 장면 JSON 의 output, 없으면 JSON 파일 이름)")
    parser.add_argument("--size", help="가로x세로(기본: 설정 videoSize, 없으면 1920x1080)")
    parser.add_argument("--speed", help="TTS 속도 0.5~2.0(기본: 설정 ttsSpeed, 없으면 1.0)")
    parser.add_argument("--device", help="TTS 장치 cpu|mps(기본: 설정 ttsDevice, 없으면 cpu). melotts·kokoro-ko 만 씀")
    parser.add_argument("--engine", help="TTS 엔진 {}(기본: 설정 ttsEngine, 없으면 melotts)".format(
        "|".join(name for name, _ in TTS_ENGINES)))
    parser.add_argument("--voice", help="목소리 이름(기본: 설정 ttsVoice, 비우면 엔진 기본 목소리). "
                        "목록: <엔진 python> tts.py --engine <이름> --list-voices")
    parser.add_argument("--render", choices=RENDERS, help="frames(기본, 움직이는 장면) | slides(단계별 정지 슬라이드)")
    parser.add_argument("--bgm", help="배경음악 auto(직접 합성 루프)|none|음악 파일(기본: 장면 JSON 의 bgm, 없으면 none)")
    parser.add_argument("--force", action="store_true", help="같은 이름의 영상·타임라인을 덮어쓴다")
    parser.add_argument("--keep-work", action="store_true", help="중간 파일(음성·장면 클립·자막·슬라이드)을 남긴다")
    parser.add_argument("--preview", metavar="DIR", help="TTS·영상 없이 슬라이드 PNG(단계마다 한 장)만 DIR 에 만든다")
    args = parser.parse_args()
    try:
        result = make_video(args)
    except Failure as error:
        log("오류: {}".format(error))
        return 1
    except KeyboardInterrupt:
        log("중단했습니다.")
        return 130
    print(json.dumps(result, ensure_ascii=False, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
