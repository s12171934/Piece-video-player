//! Video Player 의 AppKit 화면 두 개.
//!
//! - `VideoPlayerSurface`(표면 `main`): 왼쪽 사이드바(소스·라이브러리·검색·영상 목록·관리 메뉴)와
//!   오른쪽 `AVPlayerView`(PiP 허용)·타임라인.
//! - `SettingsSurface`(표면 `settings`): 영상 폴더, 공유, 원격 서버, 재생, 영상 생성 옵션과 도구.
//!
//! 사용자 입력은 `Command` 로만 모듈에 보내고, 화면은 `render(&VideoPlayerState)` 로만 갱신한다.
//! 모든 호출은 메인 스레드에서 이뤄진다.

mod dialogs;
mod main_view;
mod media;
mod settings_view;

pub use main_view::VideoPlayerSurface;
pub use settings_view::SettingsSurface;

use module_api::Command;
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{NSColor, NSFont, NSTextField, NSView};
use objc2_foundation::NSString;
use std::rc::Rc;

/// 표면이 모듈에 명령을 보내는 통로. 런타임이 발신 표면을 붙여 검사한다.
pub(crate) type Send = Rc<dyn Fn(Command)>;

pub(crate) fn ns(text: &str) -> Retained<NSString> {
    NSString::from_str(text)
}

pub(crate) fn label(text: &str, mtm: MainThreadMarker) -> Retained<NSTextField> {
    NSTextField::labelWithString(&ns(text), mtm)
}

pub(crate) fn secondary_label(
    text: &str,
    size: f64,
    mtm: MainThreadMarker,
) -> Retained<NSTextField> {
    let field = label(text, mtm);
    field.setTextColor(Some(&NSColor::secondaryLabelColor()));
    field.setFont(Some(&NSFont::systemFontOfSize(size)));
    field
}

/// 오토레이아웃으로 배치할 하위 뷰를 붙인다.
pub(crate) fn add(parent: &NSView, views: &[&NSView]) {
    for view in views {
        view.setTranslatesAutoresizingMaskIntoConstraints(false);
        parent.addSubview(view);
    }
}

/// 사용자가 편집 중인 텍스트 필드인지. 편집 중이면 다시 그리기로 덮어쓰지 않는다.
pub(crate) fn is_editing(field: &NSTextField) -> bool {
    field.currentEditor().is_some()
}

/// 편집 중이 아니고 값이 다를 때만 바꾼다.
pub(crate) fn set_text(field: &NSTextField, text: &str) {
    if !is_editing(field) && field.stringValue().to_string() != text {
        field.setStringValue(&ns(text));
    }
}
