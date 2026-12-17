---
name: video-player-generate
description: 한국어 내레이션 설명 영상을 만들어 Video Player 영상 폴더에 넣을 때 쓴다. 대본(장면 JSON)을 쓰면 로컬 TTS(MeloTTS·Supertonic·Kokoro 한국어·Qwen3-TTS 중 설정한 엔진) 내레이션, 슬라이드(요점·코드·인용·표·이미지·HTML 본문, 말에 맞춘 단계 표시), 자막을 합쳐 mp4 와 목차·스크립트 타임라인을 만든다. "설명 영상 만들어줘", "이 내용으로 영상 만들어 Video Player 에 넣어줘" 같은 요청에서 쓴다.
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

예시: `$SKILL/examples/scenes.json`(본문 슬라이드 종류를 모두 쓴다).

```json
{
  "title": "영상 제목(메타데이터)",
  "output": "파일 이름.mp4",
  "background": "#1E2A44",
  "accent": "#6CB4FF",
  "scenes": [
    {"heading": "표지 제목", "subtitle": "한 줄 부제", "narration": "읽을 문장들."},
    {"heading": "요점 슬라이드", "section": "묶음 이름", "reveal": "build",
     "bullets": ["첫 요점", {"text": "둘째 요점", "sub": ["하위 요점"]}], "narration": "..."}
  ]
}
```

### 공통 필드

- `scenes[].heading`(필수): 슬라이드 제목이자 **목차 라벨**. 한 줄, 2~15자 정도의 짧은 명사구("설치 방법", "정리"). 문장으로 쓰지 않는다.
- `scenes[].narration`(필수): 읽을 대본. 장면당 2~4문장, 한 문장 40자 안팎. 문장은 `.`·`?`·`!` 로 끝낸다(문장마다 따로 합성하고, 자막·스크립트 타임라인·단계 표시가 문장 단위로 나뉜다). 숫자·영문 약어는 읽는 대로 쓰면 발음이 낫다("3개" → "세 개", "API" → "에이피아이"). 괄호·이모지·마크다운은 쓰지 않는다.
- `scenes[].section`(선택): 연속된 장면이 같은 `section` 이면 목차에서 하나로 묶이고 그 이름이 라벨이 된다. 슬라이드 왼쪽 위에도 작게 표시된다.
- `scenes[].subtitle`(선택): 제목 아래 한 줄 부제(120자 이하).
- `scenes[].background`, 최상위 `background`(선택): `#RRGGBB`. 밝은 배경이면 글자색이 자동으로 어두워진다.
- `output`(선택): 영상 폴더 기준 파일 이름(하위 폴더 `강의/1장.mp4` 가능). `.mp4` 가 없으면 붙인다. 점으로 시작하면 안 된다. 없으면 JSON 파일 이름.

### 슬라이드 본문(장면마다 하나만)

슬라이드는 HTML 로 지어 헤드리스 Chrome(Chromium·Edge·Brave, `VIDEO_PLAYER_BROWSER` 로 지정 가능)으로 찍는다. 본문이 없고 이미지도 없으면 **표지**(큰 제목 + 부제)가 된다.

| 필드 | 모양 | 쓰는 곳 |
|---|---|---|
| `bullets` | 요점 1~8개. 항목은 문자열 또는 `{"text", "sub": [하위 요점 ≤4], "at": 문장 번호}` | 설명·목록. 요점은 짧은 명사구(한 줄 30자 안팎) |
| `code` | 문자열 또는 `{"text", "lang", "title", "steps": ["1-2", "4", ...]}`(30줄 이하) | 코드 설명. `steps` 는 문장에 맞춰 강조할 줄 |
| `quote` + `cite` | 인용 한 문장(200자 이하)과 출처 | 핵심 문장·요약 |
| `table` | `{"columns": [...], "rows": [[...], ...]}`(열 ≤6, 행 ≤8) | 비교 |
| `html` | 본문 자리에 넣을 HTML 조각(제목·쪽 번호는 그대로) | 위 형식으로 안 되는 배치. 최상위 `css` 로 꾸밈 |
| `image` (+`caption`) | JSON 파일 기준 상대 경로 | 화면·그림. 본문과 함께 쓰면 오른쪽(세로 영상은 위)에 놓인다 |

- 문장 속 `**굵게**`(강조색)와 `` `코드` `` 를 쓸 수 있다(요점·표·인용·부제·캡션).
- 글자가 넘치면 자동으로 줄어든다. 그래도 요점은 적게, 짧게 쓴다.
- `layout: "cover"` 로 본문이 있어도 표지로 만들 수 있다(본문은 쓰이지 않는다).
- 최상위 `theme`(`auto`·`dark`·`light`, 기본 auto = 배경 밝기로), `accent`(강조색 `#RRGGBB`), `css`(모든 슬라이드에 덧붙일 CSS), `pageNumbers`·`progress`(쪽 번호·진행 막대, 기본 true).

### 말에 맞춘 단계 표시

- `reveal: "build"`: 요점·표 행이 자기 문장이 시작될 때 하나씩 나타나고, 막 나온 항목이 강조된다.
- `reveal: "highlight"`: 모두 보이고, 지금 말하는 항목만 강조(나머지 흐림).
- `code.steps` 는 늘 줄 강조로 동작한다.
- 항목이 나오는 문장(`at`, 1부터)을 따로 주지 않으면 **장면의 마지막 문장들에 하나씩** 맞춘다: 문장 4개·요점 3개면 첫 문장은 도입이고 요점은 2·3·4번째 문장에 나온다. 요점마다 그 요점을 말하는 문장 하나를 쓰면 가장 잘 맞는다.

타임라인은 두 가지다: `chapters`(장면·section 단위 목차, `heading` 기준)와 `script`(내레이션 문장마다 시작 시각과 문장). `script` 는 따로 쓰지 않는다 — 내레이션에서 자동으로 만든다.

장면 JSON 은 작업 폴더(영상 폴더 밖)에 쓴다. 브라우저가 없으면 제목·이미지만 쓴 장면 JSON 만 만들 수 있다(`setup-env.sh --check` 의 `슬라이드:` 줄).

## 4. 실행

먼저 슬라이드만 미리 찍어 본다(TTS 없이 몇 초):

```sh
python3 "$SKILL/scripts/make_video.py" scenes.json --preview "<작업 폴더>/preview"
```

결과 JSON 의 `slides[].png`(장면·단계마다 한 장)를 열어 글자 넘침·겹침·빈 화면을 확인하고 장면 JSON 을 고친다(다시 찍을 때 `--force`). 그다음 영상을 만든다:

```sh
python3 "$SKILL/scripts/make_video.py" scenes.json
```

- 같은 이름의 영상·타임라인이 있으면 거절한다. 사용자가 덮어쓰기를 원할 때만 `--force`.
- 그 밖의 인자: `--folder`, `--output`, `--size`, `--engine`, `--voice`, `--speed`, `--device`, `--keep-work`(중간 파일 남김), `--preview DIR`(슬라이드 PNG 만).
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
