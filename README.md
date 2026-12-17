# Piece-video-player

Peace Piece 보드용 **Video Player** 피스의 시작(plain) 프로젝트다. 지금은 각 플랫폼에서 `Video Player` 제목만 보여 주며, 영상 재생·입력·설정 기능은 없다.

| 플랫폼 | 진입점 | 내용 |
| --- | --- | --- |
| macOS | `src/lib.rs` (`Cargo.toml`의 `cdylib`) | 피스 실행 인터페이스 버전 1(`peace_piece_runtime_version`·`id`·`start`·`view`·`stop`). 메인 스레드에서 제목 라벨만 있는 `NSView`를 만든다. |
| iOS | `web/index.html` | 별도 프런트엔드 빌드 없는 정적 HTML. |

`piece.json`의 `version`은 두 플랫폼이 공유한다. 배포할 변경이 있으면 값을 올리고, 그 커밋을 main에 push한 뒤 같은 값의 태그(`v0.0.1`)를 push한다. `.github/workflows/piece-release.yml`(보드 `templates/piece-release.yml` 복사본)이 Apple Silicon용 `piece-runtime.dylib`를 빌드해 릴리스에 올린다. 릴리스를 받지 못하면 보드가 `Cargo.toml`과 `Cargo.lock`으로 소스 빌드한다.

```sh
cargo check --locked
cargo build --locked --release   # target/release/libvideo_player_piece_runtime.dylib
```
