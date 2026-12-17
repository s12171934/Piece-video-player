//! Video Player piece runtime (plain scaffold).
//!
//! Implements the Peace Piece runtime C ABI (interface version 1) and mounts an
//! AppKit view that only shows the "Video Player" title. Every entry point is
//! called by the board on the macOS main thread.

use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{NSTextField, NSView};
use objc2_foundation::NSString;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    ffi::{c_char, c_void},
    ptr,
};

const PIECE_TITLE: &str = "Video Player";

thread_local! {
    static NEXT_SESSION: Cell<u64> = const { Cell::new(1) };
    static SESSIONS: RefCell<BTreeMap<u64, Retained<NSView>>> = const { RefCell::new(BTreeMap::new()) };
}

fn make_view(mtm: MainThreadMarker) -> Retained<NSView> {
    let root = NSView::new(mtm);
    let title = NSTextField::labelWithString(&NSString::from_str(PIECE_TITLE), mtm);
    title.setTranslatesAutoresizingMaskIntoConstraints(false);
    root.addSubview(&title);
    title
        .centerXAnchor()
        .constraintEqualToAnchor(&root.centerXAnchor())
        .setActive(true);
    title
        .centerYAnchor()
        .constraintEqualToAnchor(&root.centerYAnchor())
        .setActive(true);
    root
}

#[unsafe(no_mangle)]
pub extern "C" fn peace_piece_runtime_version() -> u32 {
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn peace_piece_runtime_id() -> *const c_char {
    c"video-player".as_ptr()
}

/// Starts a session. The plain scaffold keeps no data, so the borrowed
/// `data_directory` is only checked for presence.
///
/// # Safety
/// When non-null, `data_directory` must point to a NUL-terminated string valid for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn peace_piece_runtime_start(data_directory: *const c_char) -> u64 {
    let Some(mtm) = MainThreadMarker::new() else {
        return 0;
    };
    if data_directory.is_null() {
        return 0;
    }
    let Some(id) = NEXT_SESSION.with(|next| {
        let id = next.get();
        next.set(id.checked_add(1)?);
        Some(id)
    }) else {
        return 0;
    };
    let view = make_view(mtm);
    SESSIONS.with(|sessions| sessions.borrow_mut().insert(id, view));
    id
}

/// Returns the session's `NSView`, owned by the session until `stop`.
#[unsafe(no_mangle)]
pub extern "C" fn peace_piece_runtime_view(session: u64) -> *mut c_void {
    if MainThreadMarker::new().is_none() {
        return ptr::null_mut();
    }
    SESSIONS.with(|sessions| {
        sessions
            .borrow()
            .get(&session)
            .map_or(ptr::null_mut(), |view| {
                Retained::as_ptr(view).cast_mut().cast()
            })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn peace_piece_runtime_stop(session: u64) {
    if MainThreadMarker::new().is_none() {
        return;
    }
    let view = SESSIONS.with(|sessions| sessions.borrow_mut().remove(&session));
    if let Some(view) = view {
        view.removeFromSuperview();
    }
}
