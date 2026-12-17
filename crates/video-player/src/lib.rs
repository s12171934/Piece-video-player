//! Video Player 피스의 기능 라이브러리(AppKit 비의존).
//!
//! - `protocol`: 공유 서버 HTTP API 와 상태 파일의 약속(서버·macOS·iPhone 웹이 함께 쓴다).
//! - `config`: 보드 피스 설정(`settings/modules/video-player/<key>`). 영상 생성 스킬도 같은 값을 읽는다.
//! - `library`: 영상 폴더 작업(목록·폴더·이름 변경·이동·삭제·타임라인·재생목록).
//! - `tools`: 내장 영상 생성 스킬 설치와 스크립트 실행.
//! - `module`: 모듈 계약(`module-api`) 구현. 화면은 `video-player-appkit` 이 그린다.

pub mod config;
pub mod library;
mod module;
pub mod protocol;
pub mod tools;

pub use config::{PieceSettings, keys};
pub use library::{VideoEntry, VideoLocation};
pub use module::{
    MODULE_ID, Platform, SIDEBAR_ICON, SOURCES, SURFACE_MAIN, SURFACE_SETTINGS, Source, TITLE,
    ToolsState, VideoPlayerFactory, VideoPlayerModule, VideoPlayerState, actions,
};
