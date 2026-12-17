---
name: video-player-generate
description: 한국어 내레이션 설명 영상을 만들어 Video Player 영상 폴더에 넣을 때 쓴다. 대본(장면 JSON)을 쓰면 로컬 MeloTTS 내레이션, 슬라이드(이미지 또는 단색 배경 + 제목), 자막을 합쳐 mp4 와 목차 타임라인을 만든다. "설명 영상 만들어줘", "이 내용으로 영상 만들어 Video Player 에 넣어줘" 같은 요청에서 쓴다.
---

# Video Player 영상 생성

대본 → MeloTTS(한국어) 내레이션 + 슬라이드 + 자막 → ffmpeg 로 mp4. 영상 옆에 목차 타임라인(`<파일 이름>.timeline.json`)과 mp4 챕터를 함께 넣는다. Video Player 는 이 목차를 재생 화면 타임라인으로 보여 준다.

아래에서 `$SKILL` 은 이 파일이 있는 폴더, `$DATA` 는 피스 데이터 폴더다. `$DATA` 는 `VIDEO_PLAYER_DATA` → 스크립트가 `<root>/skills/video-player-generate/scripts/` 에 있으면 `<root>` → `~/Library/Application Support/peace piece/Piece Data/video-player` 순서로 정해진다. 경로에 공백이 있으니 항상 따옴표로 감싼다.

## 1. 준비 확인

```sh
"$SKILL/scripts/setup-env.sh" --check
```

마지막 줄이 `상태: 준비됨` 이 아니면 만들지 말고 사용자에게 알린다: 보드의 Video Player 피스 설정에서 **환경 세팅**을 누르거나 터미널에서 `"$SKILL/scripts/setup-env.sh"` 를 실행한다(ffmpeg-full, Python 3.11 가상환경, MeloTTS, 수 GB 내려받기). 설치를 대신 시작하려면 먼저 사용자에게 묻는다.

## 2. 설정 값

기본값은 보드 피스 설정 파일 `$DATA/settings/modules/video-player/<key>`(파일 하나에 값 하나)에서 읽는다. 명령행 인자가 이긴다.

| 키 | 뜻 | 기본 | 인자 |
|---|---|---|---|
| `folder` | 출력 폴더(= 영상 폴더, 절대 경로) | 없음(필수) | `--folder` |
| `ttsSpeed` | 말하기 속도 0.5~2.0 | 1.0 | `--speed` |
| `ttsDevice` | `cpu` 또는 `mps` | cpu | `--device` |
| `videoSize` | `가로x세로`(짝수, 160~4096) | 1920x1080 | `--size` |

```sh
cat "$DATA/settings/modules/video-player/folder"
```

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
- `scenes[].narration`(필수): 읽을 대본. 장면당 2~4문장, 한 문장 40자 안팎. 문장은 `.`·`?`·`!` 로 끝낸다(자막이 문장 단위로 나뉜다). 숫자·영문 약어는 읽는 대로 쓰면 발음이 낫다("3개" → "세 개", "API" → "에이피아이"). 괄호·이모지·마크다운은 쓰지 않는다.
- `scenes[].image`(선택): JSON 파일 기준 상대 경로. 비율을 지켜 가운데에 맞추고 남는 곳은 배경색. 없으면 단색 배경에 제목만 크게.
- `scenes[].section`(선택): 연속된 장면이 같은 `section` 이면 목차에서 하나로 묶이고 그 이름이 라벨이 된다. 화면 왼쪽 위에도 작게 표시된다.
- `scenes[].background`, 최상위 `background`(선택): `#RRGGBB`.
- `output`(선택): 영상 폴더 기준 파일 이름(하위 폴더 `강의/1장.mp4` 가능). `.mp4` 가 없으면 붙인다. 점으로 시작하면 안 된다. 없으면 JSON 파일 이름.
- 타임라인은 장면(슬라이드) 단위 목차만 만든다. 문장 단위로 쪼개지 않는다.

장면 JSON 은 작업 폴더(영상 폴더 밖)에 쓴다.

## 4. 실행

```sh
python3 "$SKILL/scripts/make_video.py" scenes.json
```

- 같은 이름의 영상·타임라인이 있으면 거절한다. 사용자가 덮어쓰기를 원할 때만 `--force`.
- 그 밖의 인자: `--folder`, `--output`, `--size`, `--speed`, `--device`, `--keep-work`(중간 파일 남김).
- 진행은 stderr, 끝나면 stdout 에 결과 JSON(`output`, `timeline`, `duration`, `size`, `chapters`). 영상은 숨김 임시 파일(`.이름.part.mp4`)로 만든 뒤 바꿔 넣으므로 만드는 동안 목록에 나타나지 않는다.
- MeloTTS 는 장면 수에 따라 몇 분 걸린다. 첫 실행은 모델을 내려받는다.

테스트 전용: `VIDEO_PLAYER_TTS_STUB=1` 이면 MeloTTS 대신 약한 톤 음성을 쓴다. 실제 영상에는 쓰지 않는다.

## 5. 결과 확인

```sh
FFPROBE=/opt/homebrew/opt/ffmpeg-full/bin/ffprobe
"$FFPROBE" -v error -show_entries format=duration:stream=codec_name,width,height -of compact "<output>"
"$FFPROBE" -v error -show_chapters -of compact "<output>"
cat "<output>.timeline.json"
```

h264 영상 + aac 음성, 챕터 수 = 타임라인 항목 수, 길이가 결과 JSON 과 같은지 본다.

## 6. 보고

사용자에게 짧게:

- 영상: 영상 폴더 기준 이름, 길이(분:초), 해상도
- 목차: `분:초 제목` 목록
- 설정과 다르게 준 인자(속도·장치·해상도)와 덮어쓰기 여부
- 실패했으면 오류 문장 그대로와 다음 할 일(환경 세팅, 폴더 설정 등)
