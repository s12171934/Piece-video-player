#!/usr/bin/env python3
"""TTS 엔진으로 한국어 내레이션 WAV 를 만든다. setup-env.sh 가 만든 엔진별 가상환경의 python 으로 실행한다.

  tts.py --engine supertonic --voice F1 --text "문장" --out a.wav
  tts.py --engine melotts --jobs jobs.json     # [{"text": "...", "out": "/abs/a.wav"}, ...] 모델을 한 번만 올린다
  tts.py --engine kokoro-ko --list-voices      # 목소리 목록(모델을 올리지 않는다)

엔진: melotts(MeloTTS KR), supertonic(Supertonic 3, ONNX), kokoro-ko(Kokoro-82M 기반 Canora 한국어),
qwen3(Qwen3-TTS 1.7B CustomVoice, MLX, Apple Silicon 전용). --voice 를 비우면 엔진 기본 목소리.
--device(cpu|mps)는 melotts·kokoro-ko 만 쓰고 나머지는 무시한다(supertonic 은 CPU, qwen3 는 MLX 가 GPU 를 쓴다).

melotts 가 아닌 엔진의 모델은 <엔진 폴더>/models 에 받는다(<엔진 폴더>/venv 의 python 으로 실행할 때).

테스트 전용: VIDEO_PLAYER_TTS_STUB=1 이면 엔진 없이 글자 수에 비례한 길이의 약한 톤 WAV 를
ffmpeg($FFMPEG, 없으면 PATH)로 만든다. 실제 영상에는 쓰지 않는다.
"""

import argparse
import json
import os
import re
import subprocess
import sys
import time
import wave
from pathlib import Path

# 엔진 이름은 crates/video-player/src/config.rs 의 TTS_ENGINES 와 같다.
ENGINES = {
    "melotts": {"label": "MeloTTS KR", "voices": ["KR"]},
    "supertonic": {"label": "Supertonic 3",
                   "voices": ["F1", "F2", "F3", "F4", "F5", "M1", "M2", "M3", "M4", "M5"]},
    "kokoro-ko": {"label": "Kokoro 한국어(Canora)", "voices": ["seoyeon", "minjun"]},
    "qwen3": {"label": "Qwen3-TTS 1.7B",
              "voices": ["sohee", "vivian", "serena", "uncle_fu", "dylan", "eric", "ryan", "aiden", "ono_anna"]},
}
VOICE_NOTES = {
    "KR": "MeloTTS 한국어 목소리 하나",
    "F1": "여성", "F2": "여성", "F3": "여성", "F4": "여성", "F5": "여성",
    "M1": "남성", "M2": "남성", "M3": "남성", "M4": "남성", "M5": "남성",
    "seoyeon": "여성(서연)", "minjun": "남성(민준)",
    "sohee": "한국어 여성(한국어 원어민 목소리)",
    "vivian": "중국어 여성", "serena": "중국어 여성", "uncle_fu": "중국어 남성", "dylan": "중국어(베이징) 남성",
    "eric": "중국어(쓰촨) 남성", "ryan": "영어 남성", "aiden": "영어 남성", "ono_anna": "일본어 여성",
}
DEFAULT_ENGINE = "melotts"
CANORA_REPO = "empiriolabsai/canora-korean"
# 1.7B bf16: 0.6B 8bit 보다 문장 사이 속도·음높이 편차가 1/3~1/2 로 작고 평서문 끝이 자연스럽게 내려간다(2026-12-18 측정).
# 1.7B 8bit 는 bf16 보다 편차가 커서 쓰지 않는다. 처음 쓸 때 약 3.8GB 를 내려받는다.
QWEN3_MODEL = os.environ.get("VIDEO_PLAYER_QWEN3_MODEL", "mlx-community/Qwen3-TTS-12Hz-1.7B-CustomVoice-bf16")
SENTENCE_GAP = 0.3  # 엔진이 문장을 나누지 않을 때 한 작업 안의 문장 사이 무음(초)


def log(message):
    print(message, file=sys.stderr, flush=True)


class EngineError(Exception):
    """사용자에게 그대로 보일 엔진 오류."""


def resolve_voice(engine, voice):
    voices = ENGINES[engine]["voices"]
    if not voice:
        return voices[0]
    for name in voices:
        if name.lower() == voice.lower():
            return name
    raise EngineError("{} 엔진에 '{}' 목소리가 없습니다. 고를 수 있는 목소리: {}".format(
        engine, voice, ", ".join(voices)))


def split_sentences(text):
    return [s.strip() for s in re.split(r"(?<=[.!?。…])\s+", text) if s.strip()] or [text.strip()]


def write_wav(path, samples, rate):
    """float 배열(-1~1)을 16비트 모노 WAV 로 쓴다."""
    import numpy as np

    data = (np.clip(np.asarray(samples, dtype=np.float32).reshape(-1), -1.0, 1.0) * 32767).astype("<i2")
    with wave.open(str(path), "wb") as handle:
        handle.setnchannels(1)
        handle.setsampwidth(2)
        handle.setframerate(int(rate))
        handle.writeframes(data.tobytes())
    return len(data) / float(rate)


def join_with_gaps(parts, rate):
    import numpy as np

    gap = np.zeros(int(SENTENCE_GAP * rate), dtype=np.float32)
    joined = []
    for index, part in enumerate(parts):
        if index:
            joined.append(gap)
        joined.append(np.asarray(part, dtype=np.float32).reshape(-1))
    return np.concatenate(joined)


def change_tempo(path, speed):
    """속도 인자가 없는 엔진: ffmpeg atempo 로 음높이를 지키며 빠르기만 바꾼다."""
    ffmpeg = os.environ.get("FFMPEG") or "ffmpeg"
    temp = Path(str(path) + ".tempo.wav")
    command = [ffmpeg, "-hide_banner", "-loglevel", "error", "-y", "-nostdin", "-i", str(path),
               "-af", "atempo={:.3f}".format(speed), str(temp)]
    if subprocess.run(command).returncode != 0:
        raise EngineError("속도 바꾸기(ffmpeg atempo) 실패: {}".format(path))
    os.replace(str(temp), str(path))


def engine_models_dir():
    """<엔진 폴더>/venv 의 python 이면 <엔진 폴더>/models, 아니면 None(기본 캐시).
    setup-env.sh 가 합성 확인 표식(<엔진 폴더>/ready)을 남겼으면 모델을 이미 받은 것이므로
    Hugging Face 를 오프라인으로 읽는다(네트워크 재확인이 수십 초씩 멈추는 일을 막는다)."""
    prefix = Path(sys.prefix)
    if prefix.name == "venv" and prefix != Path(sys.base_prefix):
        if (prefix.parent / "ready").is_file() and (prefix.parent / "models").is_dir():
            os.environ.setdefault("HF_HUB_OFFLINE", "1")
        return prefix.parent / "models"
    return None


# ---------- 엔진 ----------


class MeloEngine:
    rate = None

    def __init__(self, voice, device):
        from melo.api import TTS  # 가상환경에서만 있다

        self.model = TTS(language="KR", device=device)
        speakers = self.model.hps.data.spk2id
        self.speaker = speakers["KR"] if "KR" in speakers else next(iter(speakers.values()))

    def synthesize(self, text, out, speed):
        self.model.tts_to_file(text, self.speaker, str(out), speed=speed, quiet=True)
        with wave.open(str(out), "rb") as handle:
            return handle.getnframes() / float(handle.getframerate())


class SupertonicEngine:
    # 패키지 기본 빠르기(1.05)를 속도 1.0 으로 본다.
    BASE_SPEED = 1.05

    def __init__(self, voice, device):
        models = engine_models_dir()
        if models:
            os.environ.setdefault("SUPERTONIC_CACHE_DIR", str(models / "supertonic3"))
        from supertonic import TTS

        self.model = TTS(model="supertonic-3", auto_download=True)
        self.style = self.model.get_voice_style(voice)

    def synthesize(self, text, out, speed):
        audio, _ = self.model.synthesize(text, voice_style=self.style, lang="ko", speed=self.BASE_SPEED * speed)
        return write_wav(out, audio, self.model.sample_rate)


class KokoroEngine:
    rate = 24000

    def __init__(self, voice, device):
        models = engine_models_dir()
        if models:
            os.environ.setdefault("HF_HOME", str(models))
        if device == "mps":
            os.environ.setdefault("PYTORCH_ENABLE_MPS_FALLBACK", "1")
        import importlib

        import torch
        from huggingface_hub import hf_hub_download
        from kokoro import KModel

        g2p_file = hf_hub_download(CANORA_REPO, "g2p_ko.py")
        sys.path.insert(0, str(Path(g2p_file).parent))
        self.g2p = importlib.import_module("g2p_ko").KoreanG2P()
        self.torch = torch
        self.device = device
        self.model = KModel(repo_id=CANORA_REPO, config=hf_hub_download(CANORA_REPO, "config.json"),
                            model=hf_hub_download(CANORA_REPO, "canora-korean.pth")).to(device).eval()
        self.voice = torch.load(hf_hub_download(CANORA_REPO, "voices/{}.pt".format(voice)), weights_only=True)

    def synthesize(self, text, out, speed):
        if re.search(r"[A-Za-z]", text):
            log("[tts] 주의: kokoro-ko 는 영문을 한 글자씩 읽습니다. 한글로 쓰면 낫습니다: {}".format(text))
        parts = []
        # 한 번에 500 음소 안팎까지 된다. 문장마다 나눠 합성한다.
        for sentence in split_sentences(text):
            phonemes, _ = self.g2p(sentence)
            if not phonemes:
                continue
            if len(phonemes) > 500:
                raise EngineError("문장이 너무 깁니다(음소 {}개, 500개까지): {}".format(len(phonemes), sentence))
            with self.torch.no_grad():
                style = self.voice[len(phonemes) - 1].to(self.device)
                audio = self.model(phonemes, style, speed)
            parts.append(audio.detach().cpu().numpy())
        if not parts:
            raise EngineError("읽을 내용이 없습니다: {}".format(text))
        return write_wav(out, join_with_gaps(parts, self.rate), self.rate)


class Qwen3Engine:
    def __init__(self, voice, device):
        import platform

        if sys.platform != "darwin" or platform.machine() != "arm64":
            raise EngineError("qwen3 엔진은 Apple Silicon Mac 에서만 동작합니다(MLX).")
        models = engine_models_dir()
        if models:
            os.environ.setdefault("HF_HOME", str(models))
            # 기본 모델이 바뀌었거나(0.6B → 1.7B) 아직 받지 않은 모델이면 오프라인 표식을 풀고 내려받는다.
            snapshots = Path(os.environ["HF_HOME"]) / "hub" / ("models--" + QWEN3_MODEL.replace("/", "--")) / "snapshots"
            if not (snapshots.is_dir() and any(snapshots.iterdir())):
                os.environ["HF_HUB_OFFLINE"] = "0"
                print("[qwen3] 모델을 처음 내려받습니다: {}(약 3.8GB, 몇 분 걸릴 수 있음)".format(QWEN3_MODEL),
                      file=sys.stderr, flush=True)
        import mlx.core as mx
        from mlx_audio.tts.utils import load_model

        self.mx = mx
        self.model = load_model(QWEN3_MODEL)
        self.voice = voice

    def synthesize(self, text, out, speed):
        import numpy as np

        # 샘플링 모델이라 같은 문장이 같은 소리가 되도록 씨앗을 고정한다.
        self.mx.random.seed(0)
        # 끝나지 않고 계속 말하는 경우를 막는다(12.5 토큰/초, 글자당 넉넉히 0.4초).
        limit = int(12.5 * (len(text) * 0.4 + 4))
        results = self.model.generate(text, voice=self.voice, lang_code="korean", max_tokens=min(2048, limit))
        audio = np.concatenate([np.asarray(r.audio, dtype=np.float32).reshape(-1) for r in results])
        length = write_wav(out, audio, self.model.sample_rate)
        if abs(speed - 1.0) > 1e-3:
            change_tempo(out, speed)
            length /= speed
        return length


ENGINE_CLASSES = {"melotts": MeloEngine, "supertonic": SupertonicEngine, "kokoro-ko": KokoroEngine, "qwen3": Qwen3Engine}


def load_engine(engine, voice=None, device="cpu"):
    """엔진을 올린다. (엔진 객체, 실제 목소리 이름)."""
    if engine not in ENGINES:
        raise EngineError("알 수 없는 TTS 엔진: {} ({} 중 하나)".format(engine, ", ".join(ENGINES)))
    voice = resolve_voice(engine, voice)
    try:
        return ENGINE_CLASSES[engine](voice, device), voice
    except ImportError as error:
        raise EngineError("{} 엔진이 설치되지 않았습니다({}). `setup-env.sh --engine {}` 를 실행하세요.".format(
            engine, error, engine))


# ---------- 테스트용 대체 음성 ----------


def stub_tts(jobs, speed):
    ffmpeg = os.environ.get("FFMPEG") or "ffmpeg"
    for index, job in enumerate(jobs, 1):
        characters = len(re.sub(r"\s", "", job["text"]))
        seconds = max(0.8, characters * 0.11) / speed
        command = [ffmpeg, "-hide_banner", "-loglevel", "error", "-y", "-nostdin", "-f", "lavfi",
                   "-i", "sine=frequency=330:sample_rate=44100:duration={:.3f}".format(seconds),
                   "-af", "volume=0.05", "-ac", "1", job["out"]]
        if subprocess.run(command).returncode != 0:
            log("[tts] 대체 음성 생성 실패: {}".format(job["out"]))
            return 1
        log("[tts] {}/{} {} (테스트용 대체 음성 {:.1f}초)".format(index, len(jobs), job["out"], seconds))
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--engine", default=DEFAULT_ENGINE, help="TTS 엔진({}, 기본 {})".format(
        ", ".join(ENGINES), DEFAULT_ENGINE))
    parser.add_argument("--voice", default="", help="목소리 이름(비우면 엔진 기본 목소리)")
    parser.add_argument("--list-voices", action="store_true", help="엔진의 목소리 목록을 출력한다")
    parser.add_argument("--text")
    parser.add_argument("--out")
    parser.add_argument("--jobs", help="[{text, out}] JSON 파일")
    parser.add_argument("--speed", type=float, default=1.0)
    parser.add_argument("--device", default="cpu", help="cpu 또는 mps(기본 cpu, melotts·kokoro-ko 만 씀)")
    args = parser.parse_args()

    if args.engine not in ENGINES:
        parser.error("알 수 없는 TTS 엔진: {} ({} 중 하나)".format(args.engine, ", ".join(ENGINES)))
    if args.list_voices:
        for index, name in enumerate(ENGINES[args.engine]["voices"]):
            print("{}\t{}{}".format(name, VOICE_NOTES.get(name, ""), " (기본)" if index == 0 else ""))
        return 0
    if args.jobs:
        with open(args.jobs, encoding="utf-8") as handle:
            jobs = json.load(handle)
    elif args.text and args.out:
        jobs = [{"text": args.text, "out": args.out}]
    else:
        parser.error("--text 와 --out, 또는 --jobs 가 필요합니다")
    if not jobs or any(not str(job.get("text", "")).strip() or not job.get("out") for job in jobs):
        parser.error("모든 작업에 비어 있지 않은 text 와 out 이 필요합니다")
    if not 0.5 <= args.speed <= 2.0:
        parser.error("--speed 는 0.5~2.0 사이여야 합니다")
    if args.device not in ("cpu", "mps"):
        parser.error("--device 는 cpu 또는 mps 여야 합니다")
    try:
        resolve_voice(args.engine, args.voice)
    except EngineError as error:
        parser.error(str(error))

    if os.environ.get("VIDEO_PLAYER_TTS_STUB") == "1":
        return stub_tts(jobs, args.speed)

    try:
        started = time.time()
        engine, voice = load_engine(args.engine, args.voice, args.device)
        log("[tts] {} 목소리 {} 준비 {:.1f}초".format(ENGINES[args.engine]["label"], voice, time.time() - started))
        for index, job in enumerate(jobs, 1):
            started = time.time()
            length = engine.synthesize(" ".join(str(job["text"]).split()), job["out"], args.speed)
            log("[tts] {}/{} {} ({:.2f}초 음성, {:.2f}초 걸림)".format(
                index, len(jobs), job["out"], length, time.time() - started))
    except EngineError as error:
        log("[tts] 오류: {}".format(error))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
