# Piece-video-player

Peace Piece 보드용 **Video Player** 피스다. 설정한 영상 폴더(하위 폴더 포함, `mp4`·`m4v`·`mov`)를 사이드바 목록으로 보여 주고 재생한다. 백그라운드 공유 서버를 `tailscale serve` HTTPS 로 테일넷에 열어 다른 Mac 의 보드 앱과 iPhone 앱에서도 목록을 보고 재생·관리할 수 있다. 원격 서버는 여러 개(최대 8개)를 한꺼번에 연결해 서버별로 묶어 보여 준다. 영상 생성 도구(로컬 TTS + ffmpeg)와 그 스킬을 함께 제공한다. TTS 엔진은 MeloTTS·Supertonic·Kokoro 한국어(Canora)·Qwen3-TTS(MLX) 중에서 고른다.

- 목록: 검색, 재생목록, 폴더 만들기·폴더 이동, 이름 변경, 삭제(휴지통)
- 재생: PiP, 다음 영상 자동 재생, 타임라인(`<영상>.timeline.json`) — **목차**(슬라이드 제목)와 **스크립트**(내레이션 문장) 두 가지를 전환해 보고, 누르면 그 시간으로 이동
- 접근 제어: 테일넷만(토큰 없음). 서버는 `127.0.0.1` 에만 바인드하고 공개는 `tailscale serve` 가 맡는다.

| 플랫폼 | 진입점 | 동작 |
| --- | --- | --- |
| macOS | 런타임 `crates/peace-piece-runtime` | 메인 화면(사이드바 + `AVPlayerView` + 타임라인), 설정 화면(`runtimeSettings`), 백그라운드 공유 서버(`runtimeBackground`) |
| iPhone | `web/index.html` | 정적 웹 피스. 원격 서버(공유 HTTPS 주소, 여러 개) 또는 이 기기 파일. 반쯤 접히면(듀오) 위 절반에 영상, 아래 절반에 목록·목차·스크립트 탭. 원격 접속에는 보드 변경이 필요하다 — [`docs/board-requests.md`](docs/board-requests.md) |

## 설정

보드가 준 데이터 폴더 아래 `settings/modules/video-player/<key>` 에 둔다(설정 화면에서 바꾼다). 영상 생성 스킬도 같은 값을 읽는다.

| 키 | 뜻 | 기본 |
| --- | --- | --- |
| `folder` | 영상 폴더(절대 경로) | 없음 |
| `shareTailscale` | Tailscale 로 공유 | `false` |
| `sharePort` | 공유 HTTPS 포트(이 포트의 `tailscale serve` 설정만 만들고 지운다) | `8443` |
| `remoteServer` | 원격 서버 주소(`https://<기기>.<테일넷>.ts.net:<포트>`). 여러 개는 줄바꿈·쉼표·공백으로 나눈다(최대 8개, 중복 제거, 줄바꿈으로 저장). 예전 주소 하나짜리 값도 그대로 읽는다 | 없음 |
| `autoplayNext` | 다음 영상 자동 재생(보드 스위치) | `true` |
| `ttsEngine` | 영상 생성 TTS 엔진: `melotts`·`supertonic`·`kokoro-ko`·`qwen3` | `melotts` |
| `ttsVoice` | 엔진의 목소리 이름(비우면 엔진 기본 목소리) | 없음 |
| `ttsSpeed` · `ttsDevice` · `videoSize` | 영상 생성 기본값(`ttsDevice` 는 `melotts`·`kokoro-ko` 만 사용) | `1.0` · `cpu` · `1920x1080` |

## 원격 서버 여러 개

- macOS: 설정 화면의 **서버 주소** 칸(여러 줄, ⌥↩ 로 줄바꿈)에 넣는다. 메인 화면은 모든 서버를 동시에 불러와 서버별로 묶고, 묶음 머리글에 서버 이름(호스트 첫 마디, 겹치면 `호스트:포트`)과 영상 수 또는 오류를 보인다. 한 서버가 실패해도 나머지는 보인다.
- 영상·재생목록·폴더는 서버마다 따로다. 이름 변경·이동·삭제·재생목록은 그 영상의 서버로 보내고, 재생목록에는 같은 서버의 영상만 넣는다. 새 폴더·새 재생목록은 서버를 고른다.
- 모듈 명령은 원격 항목을 `<서버 주소>#<이름>` 키로 가리킨다(`library::scoped_key`). 서버가 하나면 이름만 줘도 된다.

## iPhone 웹 피스

- **원격 서버 주소**: 보드 iOS 가 글자 설정(`piece.json` `ios.web.settings` 의 `"type": "text"`)을 지원하면 피스 설정의 **원격 서버 주소**(`remoteServers`, 여러 줄)를 쓰고 화면 안 입력칸을 숨긴다. 옛 보드(값 없음)에서는 화면 입력칸에 여러 주소를 넣고 이 기기에 저장한다.
- **반쯤 접힘(듀오)**: 보드가 `window.pieceHalfFolded` 와 `piece-posture-change` 로 알리면 위 절반에 영상과 지금 문장 한 줄, 아래 절반에 **목록·목차·스크립트** 탭을 둔다. 접힌 선(가운데) 위아래 32pt 에는 조작부를 두지 않는다. 펴면 원래 배치로 돌아간다.

## 구성

| 경로 | 역할 |
| --- | --- |
| `crates/module-api` · `crates/module-host` | 보드 모듈 계약 사본과 셸 코어 대역 |
| `crates/video-player` | 기능 라이브러리: 서버 API 약속(`protocol`), 설정(`config`), 폴더 작업(`library`), 내장 도구(`tools`), 모듈 상태·명령 |
| `crates/video-player-server` | 공유 서버(HTTP API, Range 스트리밍, `tailscale serve` 연결, 상태 파일 `data/server.json`)와 호스트 플랫폼 기능 |
| `crates/video-player-appkit` | macOS 메인·설정 화면 |
| `crates/peace-piece-runtime` | 실행 인터페이스 버전 1 `cdylib`(`start`·`view`·`settings_view`·`stop`·`background_start`·`background_stop` 등) |
| `skills/video-player-generate` | 영상 생성 스킬: `setup-env.sh`(엔진별 가상환경 세팅), `tts.py`(엔진 공통 합성), `make_video.py`(장면 JSON → 내레이션 영상 + 목차·스크립트 타임라인), `slides.py`(요점·코드·인용·표·HTML 본문 슬라이드를 헤드리스 Chrome 으로 찍고 말에 맞춰 단계 표시), `link-skill.sh`(`~/.claude/skills`·`~/.agents/skills` 링크). 런타임에 내장되어 `<데이터 폴더>/skills/` 에 풀린다 |
| `crates/video-player-harness` | 보드 없이 런타임을 같은 프로세스에서 불러 메인·설정 창과 백그라운드 서버를 띄우는 테스트 호스트(macOS) |
| `web/` | iPhone 웹 피스 |

## TTS 엔진

엔진마다 가상환경을 따로 둔다(`<데이터 폴더>/video-env/<엔진>`, MeloTTS 는 기존 `video-env/venv`). 설정 화면의 **환경 세팅** 버튼은 설정한 엔진을 설치한다. 측정값(Apple M4 16GB, 예시 4장면 약 40초 영상 생성):

| 엔진 | 생성 시간 | 특징 |
| --- | --- | --- |
| `melotts` | cpu 20초 · mps 16초 | 기본. 한국어·영문 섞인 문장이 자연스럽다 |
| `supertonic` | 12초 | 가볍다(ONNX). 영문은 영어식 발음. 공식 저장소가 보관(archived) 상태, 모델 라이선스 OpenRAIL-M |
| `kokoro-ko` | cpu 11초 · mps 10초 | 가장 빠르다. 영문을 한 글자씩 읽어 영문이 섞인 대본에는 맞지 않는다 |
| `qwen3` | 26초 | 가장 정확하다. Apple Silicon 전용, GPU 메모리 최대 약 6GB |

## 배포

`piece.json`의 `version`은 두 플랫폼이 공유한다. 배포할 변경이 있으면 값을 올리고, 그 커밋을 main에 push한 뒤 같은 값의 태그(`v0.0.13`)를 push한다. `.github/workflows/piece-release.yml`(보드 `templates/piece-release.yml` 복사본)이 Apple Silicon용 `piece-runtime.dylib`를 빌드해 릴리스에 올린다. 릴리스를 받지 못하면 보드가 `runtimeBuild.manifestPath`와 `Cargo.lock`으로 소스 빌드한다.

```sh
# 보드 없이 실행(테스트 호스트). 데이터 폴더 기본값: ~/Library/Application Support/video-player-harness
cargo run -p video-player-harness -- --folder <영상 폴더> [--data-dir <폴더>] [--no-background]

cargo test --workspace
cargo build --locked --release --manifest-path crates/peace-piece-runtime/Cargo.toml
```
