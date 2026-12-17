//! 이름 입력·선택·확인 알림. 창에 붙어 있으면 시트로, 아니면 모달로 띄운다.

use crate::ns;
use block2::RcBlock;
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertStyle, NSModalResponse, NSPopUpButton, NSTextField,
    NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};

fn alert(mtm: MainThreadMarker, title: &str, message: &str, ok: &str) -> Retained<NSAlert> {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&ns(title));
    alert.setInformativeText(&ns(message));
    alert.addButtonWithTitle(&ns(ok));
    alert.addButtonWithTitle(&ns("취소"));
    alert
}

fn present(
    owner: &NSView,
    alert: Retained<NSAlert>,
    done: impl Fn(&NSAlert, NSModalResponse) + 'static,
) {
    match owner.window() {
        Some(window) => {
            let shown = alert.clone();
            let completion = RcBlock::new(move |response: NSModalResponse| done(&shown, response));
            alert.beginSheetModalForWindow_completionHandler(&window, Some(&completion));
        }
        None => {
            let response = alert.runModal();
            done(&alert, response);
        }
    }
}

fn frame(width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, height))
}

/// 한 줄 입력. 확인하면 다듬은 값이 비어 있지 않을 때만 `done` 을 부른다.
pub(crate) fn prompt_text(
    owner: &NSView,
    title: &str,
    message: &str,
    initial: &str,
    ok: &str,
    done: impl Fn(String) + 'static,
) {
    let mtm = MainThreadMarker::from(owner);
    let alert = alert(mtm, title, message, ok);
    let field = NSTextField::textFieldWithString(&ns(initial), mtm);
    field.setFrame(frame(300.0, 24.0));
    alert.setAccessoryView(Some(&field));
    alert.window().setInitialFirstResponder(Some(&field));
    present(owner, alert, move |_, response| {
        let text = field.stringValue().to_string();
        let text = text.trim();
        if response == NSAlertFirstButtonReturn && !text.is_empty() {
            done(text.to_string());
        }
    });
}

/// 어디에(`places`) 만들지 고르고 이름을 입력한다. 고를 곳이 하나면 입력칸만 보인다.
/// 확인하면 고른 위치와 다듬은 값(비어 있지 않을 때만)으로 `done` 을 부른다.
#[allow(clippy::too_many_arguments)]
pub(crate) fn prompt_text_in(
    owner: &NSView,
    title: &str,
    message: &str,
    places: &[String],
    selected: usize,
    ok: &str,
    done: impl Fn(usize, String) + 'static,
) {
    let mtm = MainThreadMarker::from(owner);
    let alert = alert(mtm, title, message, ok);
    let field = NSTextField::textFieldWithString(&ns(""), mtm);
    let popup = NSPopUpButton::new(mtm);
    popup.setPullsDown(false);
    if places.len() > 1 {
        for place in places {
            // 같은 제목이 있어도 합치지 않도록 메뉴 항목으로 넣는다.
            if let Some(menu) = popup.menu() {
                unsafe { menu.addItemWithTitle_action_keyEquivalent(&ns(place), None, &ns("")) };
            }
        }
        popup.selectItemAtIndex(selected.min(places.len() - 1) as isize);
        let stack = NSView::new(mtm);
        stack.setFrame(frame(300.0, 58.0));
        popup.setFrame(NSRect::new(
            NSPoint::new(0.0, 32.0),
            NSSize::new(300.0, 26.0),
        ));
        field.setFrame(frame(300.0, 24.0));
        stack.addSubview(&popup);
        stack.addSubview(&field);
        alert.setAccessoryView(Some(&stack));
    } else {
        field.setFrame(frame(300.0, 24.0));
        alert.setAccessoryView(Some(&field));
    }
    alert.window().setInitialFirstResponder(Some(&field));
    present(owner, alert, move |_, response| {
        let text = field.stringValue().to_string();
        let text = text.trim();
        let index = popup.indexOfSelectedItem().max(0) as usize;
        if response == NSAlertFirstButtonReturn && !text.is_empty() {
            done(index, text.to_string());
        }
    });
}

/// 목록에서 하나 고르기. 확인하면 고른 위치로 `done` 을 부른다.
pub(crate) fn choose(
    owner: &NSView,
    title: &str,
    message: &str,
    options: &[String],
    selected: usize,
    ok: &str,
    done: impl Fn(usize) + 'static,
) {
    let mtm = MainThreadMarker::from(owner);
    let alert = alert(mtm, title, message, ok);
    let popup = NSPopUpButton::new(mtm);
    popup.setPullsDown(false);
    for option in options {
        popup.addItemWithTitle(&ns(option));
    }
    popup.selectItemAtIndex(selected.min(options.len().saturating_sub(1)) as isize);
    popup.setFrame(frame(300.0, 26.0));
    alert.setAccessoryView(Some(&popup));
    present(owner, alert, move |_, response| {
        let index = popup.indexOfSelectedItem();
        if response == NSAlertFirstButtonReturn && index >= 0 {
            done(index as usize);
        }
    });
}

/// 되돌리기 어려운 작업의 확인.
pub(crate) fn confirm(
    owner: &NSView,
    title: &str,
    message: &str,
    ok: &str,
    done: impl Fn() + 'static,
) {
    let mtm = MainThreadMarker::from(owner);
    let alert = alert(mtm, title, message, ok);
    alert.setAlertStyle(NSAlertStyle::Warning);
    present(owner, alert, move |_, response| {
        if response == NSAlertFirstButtonReturn {
            done();
        }
    });
}
