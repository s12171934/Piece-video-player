---
name: video-player-generate
description: 한국어 내레이션 설명 영상을 만들어 Video Player 영상 폴더에 넣을 때 쓴다. 대본(장면 JSON)을 쓰면 로컬 TTS(MeloTTS·Supertonic·Kokoro 한국어·Qwen3-TTS 중 설정한 엔진) 내레이션, 슬라이드(이미지 또는 단색 배경 + 제목), 자막을 합쳐 mp4 와 목차·스크립트 타임라인을 만든다. "설명 영상 만들어줘", "이 내용으로 영상 만들어 Video Player 에 넣어줘" 같은 요청에서 쓴다.
---

# Video Player 영상 생성

대본 → 로컬 TTS(한국어) 내레이션 + 슬라이드 + 자막 → ffmpeg 로 mp4. 영상 옆에 타임라인(`<파일 이름>.timeline.json`: 슬라이드 목차 + 문장 단위 스크립트)과 mp4 챕터를 함께 넣는다. Video Player 는 이 타임라인을 재생 화면에 보여 준다.

아래에서 `$SKILL` 은 이 파일이 있는 폴더, `$DATA` 는 피스 데이터 폴더다. `$DATA` 는 `VIDEO_PLAYER_DATA` → 스크립트가 `<root>/skills/video-player-generate/scripts/` 에 있으면 `<root>` → `~/Library/Application Support/peace piece/Piece Data/video-player` 순서로 정해진다. 경로에 공백이 있으니 항상 따옴표로 감싼다.

## 1. 준비 확인

```sh
"$SKILL/scripts/setup-env.sh" --check
```

엔진마다 한 줄씩 상태가 나오고, 마지막 줄이 `상태: 준비됨 (<엔진>)` 이면 설정된 엔진(`ttsEngine`)을 쓸 수 있다. 다른 엔진을 쓰려면 `--check --engine <이름>` 으로 본다.

준비되지 않았으면 만들지 말고 사용자에게 알린다: 보드의 Video Player 피스 설정에서 **환경 세팅**(설정된 엔진 설치)을 누르거나 터미널에서 `"$SKILL/scripts/setup-env.sh" --engine <이름>`(모두: `--all`)을 실행한다(ffmpeg-full, 엔진별 Python 3.11 가상환경, 모델 내려받기). 설치를 대신 시작하려면 먼저 사용자에게 묻는다.

### TTS 엔진

| 이름 | 모델 | 목소리(첫 항목이 기본) | 장치(`ttsDevice`) | 참고 |
|---|---|---|---|---|
| `melotts` | MeloTTS 한국어 | `KR` | cpu·mps | 기본 엔진. 설치 약 4GB |
| `supertonic` | Supertonic 3(ONNX, OpenRAIL-M) | `F1`~`F5`(여성), `M1`~`M5`(남성) | 무시(CPU) | 가장 가볍다(약 0.5GB). 개발사 저장소는 보관(archived) 상태 |
| `kokoro-ko` | Canora Korean(Kokoro-82M 기반, Apache 2.0) | `seoyeon`(여성), `minjun`(남성) | cpu·mps | 가장 빠르다. **영문을 한 글자씩 읽으므로** 영문 단어는 한글로 쓴다 |
| `qwen3` | Qwen3-TTS 0.6B CustomVoice 8bit(MLX, Apache 2.0) | `sohee`(한국어 여성) 외 다른 언어 목소리 | 무시(MLX GPU) | Apple Silicon 전용. 가장 느리고(RTF 약 0.45) GPU 메모리 최대 약 6GB. 숫자·영문 읽기가 가장 정확 |

목소리 목록: `"<엔진 python>" "$SKILL/scripts/tts.py" --engine <이름> --list-voices`(시스템 `python3` 로도 된다).

엔진 폴더: `melotts` 는 1차 버전과 같은 `$DATA/video-env`(가상환경 `venv`, 표식 `ready`, 모델은 기본 Hugging Face 캐시 `~/.cache/huggingface`), 나머지는 `$DATA/video-env/<엔진>`(가상환경 `venv`, 표식 `ready`, 모델 `models`). 엔진 하나를 지우려면 그 폴더를 지우면 된다(melotts 는 `venv`·`mecab-ko`·`ready`).

## 2. 설정 값

기본값은 보드 피스 설정 파일 `$DATA/settings/modules/video-player/<key>`(파일 하나에 값 하나)에서 읽는다. 명령행 인자가 이긴다.

| 키 | 뜻 | 기본 | 인자 |
|---|---|---|---|
| `folder` | 출력 폴더(= 영상 폴더, 절대 경로) | 없음(필수) | `--folder` |
| `ttsEngine` | TTS 엔진(위 표) | melotts | `--engine` |
| `ttsVoice` | 목소리 이름. 비우면 엔진 기본 목소리 | 비어 있음 | `--voice` |
| `ttsSpeed` | 말하기 속도 0.5~2.0 | 1.0 | `--speed` |
| `ttsDevice` | `cpu` 또는 `mps`(melotts·kokoro-ko 만 씀) | cpu | `--device` |
| `videoSize` | `가로x세로`(짝수, 160~4096) | 1920x1080 | `--size` |

```sh
cat "$DATA/settings/modules/video-player/folder"
```

`--engine` 으로 설정과 다른 엔진을 고르면 설정의 `ttsVoice` 는 쓰지 않고 그 엔진의 기본 목소리를 쓴다(`--voice` 를 함께 주면 그 목소리). 설정의 `ttsVoice` 가 그 엔진에 없는 목소리여도 경고를 내고 기본 목소리를 쓴다(명령행 `--voice` 로 준 없는 목소리는 오류).

`folder` 가 비어 있으면 사용자에게 피스 설정에서 영상 폴더를 고르게 하거나 `--folder` 를 받는다.

## 3. 장면 JSON(대본) 쓰기

예시: `$SKILL/examples/scenes.json`.

```json
{
  "title": "영상 제목(메타데이터)",
  "output": "파일 이름.mp4",
  "background": "#1E2A44",
  "scenes": [
    {"heading": "슬라이드 제목", "narration": "읽을 문장들.", "image": "slides/1.png", "section": "묶음 이름"}
  ]
}
```

- `scenes[].heading`(필수): 슬라이드 제목이자 **목차 라벨**. 한 줄, 2~15자 정도의 짧은 명사구("설치 방법", "정리"). 문장으로 쓰지 않는다.
- `scenes[].narration`(필수): 읽을 대본. 장면당 2~4문장, 한 문장 40자 안팎. 문장은 `.`·`?`·`!` 로 끝낸다(문장마다 따로 합성하고, 자막과 스크립트 타임라인이 문장 단위로 나뉜다). 숫자·영문 약어는 읽는 대로 쓰면 발음이 낫다("3개" → "세 개", "API" → "에이피아이"). 괄호·이모지·마크다운은 쓰지 않는다.
- `scenes[].image`(선택): JSON 파일 기준 상대 경로. 비율을 지켜 가운데에 맞추고 남는 곳은 배경색. 없으면 단색 배경에 제목만 크게.
- `scenes[].section`(선택): 연속된 장면이 같은 `section` 이면 목차에서 하나로 묶이고 그 이름이 라벨이 된다. 화면 왼쪽 위에도 작게 표시된다.
- `scenes[].background`, 최상위 `background`(선택): `#RRGGBB`.
- `output`(선택): 영상 폴더 기준 파일 이름(하위 폴더 `강의/1장.mp4` 가능). `.mp4` 가 없으면 붙인다. 점으로 시작하면 안 된다. 없으면 JSON 파일 이름.
- 타임라인은 두 가지다: `chapters`(장면·section 단위 목차, `heading` 기준)와 `script`(내레이션 문장마다 시작 시각과 문장). `script` 는 따로 쓰지 않는다 — 내레이션에서 자동으로 만든다.

장면 JSON 은 작업 폴더(영상 폴더 밖)에 쓴다.

## 4. 실행

```sh
python3 "$SKILL/scripts/make_video.py" scenes.json
```

- 같은 이름의 영상·타임라인이 있으면 거절한다. 사용자가 덮어쓰기를 원할 때만 `--force`.
- 그 밖의 인자: `--folder`, `--output`, `--size`, `--engine`, `--voice`, `--speed`, `--device`, `--keep-work`(중간 파일 남김).
- 진행은 stderr(엔진 이름 포함), 끝나면 stdout 에 결과 JSON(`output`, `timeline`, `duration`, `size`, `engine`, `voice`, `chapters`, `script`). 영상은 숨김 임시 파일(`.이름.part.mp4`)로 만든 뒤 바꿔 넣으므로 만드는 동안 목록에 나타나지 않는다.
- 내레이션은 문장마다 따로 합성하고, 문장 앞뒤 무음을 잘라(0.05초 남김) 0.3초 간격으로 잇는다. 그래서 자막과 `script` 의 문장 시각이 실제 음성 시작과 맞는다(약 0.07초 안). 두 줄을 넘는 긴 문장은 자막만 글자 수 비례로 나누고 `script` 에는 한 줄로 둔다.
- 4장면(약 40초) 영상 기준 이 Mac(M4)에서 10~30초 걸린다(kokoro-ko 가장 빠름, qwen3 가장 느림). 첫 실행은 모델을 내려받는다.

테스트 전용: `VIDEO_PLAYER_TTS_STUB=1` 이면 엔진 대신 약한 톤 음성을 쓴다(가상환경이 없어도 된다). 실제 영상에는 쓰지 않는다.

## 5. 결과 확인

```sh
FFPROBE=/opt/homebrew/opt/ffmpeg-full/bin/ffprobe
"$FFPROBE" -v error -show_entries format=duration:stream=codec_name,width,height -of compact "<output>"
"$FFPROBE" -v error -show_chapters -of compact "<output>"
cat "<output>.timeline.json"
```

h264 영상 + aac 음성, 챕터 수 = `chapters` 항목 수, `version` 이 2 이고 `script` 줄 수 = 내레이션 문장 수, 길이가 결과 JSON 과 같은지 본다.

## 6. 보고

사용자에게 짧게:

- 영상: 영상 폴더 기준 이름, 길이(분:초), 해상도
- 목차: `분:초 제목` 목록
- TTS 엔진·목소리, 설정과 다르게 준 인자(엔진·목소리·속도·장치·해상도)와 덮어쓰기 여부
- 실패했으면 오류 문장 그대로와 다음 할 일(환경 세팅, 폴더 설정 등)
