# Piece-video-player

Peace Piece 보드용 **Video Player** 피스다. 고른 폴더(하위 폴더 포함)의 영상(`mp4`·`m4v`·`mov`)을 목록으로 보여 주고, 선택한 영상을 재생한다. 피스 설정 **다음 영상 자동 재생**(`autoplayNext`, 기본 켜짐)이 켜져 있으면 영상이 끝날 때 목록의 다음 영상을 재생한다.

| 플랫폼 | 진입점 | 동작 |
| --- | --- | --- |
| macOS | `crates/video-player/src/lib.rs` · 런타임 `crates/peace-piece-runtime` | **폴더 선택…**(`NSOpenPanel`)으로 폴더를 고르면 기능 데이터 폴더에 기록해 다음에 열 때 복원한다. 영상 목록은 팝업 버튼, 재생은 AVKit `AVPlayerView`다. |
| iPhone | `web/index.html` | 별도 빌드 없는 정적 웹 피스. **폴더 선택**(`webkitdirectory`) 또는 **파일 선택**으로 영상을 고르고 `<video>`로 재생한다. 웹 피스는 기기 폴더에 계속 접근할 수 없으므로 화면을 닫으면 다시 골라야 한다. |

## 구성

[다른 피스](https://github.com/s12171934/Piece-html-comment-viewer)와 같은 모듈 계약 구조를 쓴다.

| 크레이트 | 역할 | AppKit |
| --- | --- | --- |
| `crates/module-api` | 보드 [모듈 계약](https://github.com/s12171934/Peace-Piece-board/blob/main/docs/module-contract.md)의 Rust 코드 블록 사본 | 없음 |
| `crates/module-host` | 셸 코어 대역: 선언 검증, `modules/<id>/` 설정 범위, 활성화에 고정한 결과 통로 | 없음 |
| `crates/video-player` | 기능 라이브러리: `VideoPlayerFactory`/`VideoPlayerModule`, 폴더 훑기(작업 스레드), 선택·자동 재생 상태 | 없음 |
| `crates/video-player-appkit` | 화면 어댑터: 상단 막대와 `AVPlayerView`, 사용자 입력을 `Command` 로 보낸다 | macOS |
| `crates/peace-piece-runtime` | 실행 인터페이스 버전 1(`version`·`id`·`start`·`view`·`stop`) `cdylib` | macOS |

보드가 준 데이터 폴더 아래 `settings/modules/video-player/autoplayNext` 에 설정을, `data/folder` 에 고른 폴더 경로를 둔다.

## 배포

`piece.json`의 `version`은 두 플랫폼이 공유한다. 배포할 변경이 있으면 값을 올리고, 그 커밋을 main에 push한 뒤 같은 값의 태그(`v0.0.2`)를 push한다. `.github/workflows/piece-release.yml`(보드 `templates/piece-release.yml` 복사본)이 Apple Silicon용 `piece-runtime.dylib`를 빌드해 릴리스에 올린다. 릴리스를 받지 못하면 보드가 `runtimeBuild.manifestPath`와 `Cargo.lock`으로 소스 빌드한다.

```sh
cargo test --workspace
cargo build --locked --release --manifest-path crates/peace-piece-runtime/Cargo.toml
```
