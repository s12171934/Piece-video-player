//! AppKit 앱 껍데기. 런타임 함수를 보드와 같은 순서·스레드(메인)로 부른다.

use crate::Options;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained,
    runtime::ProtocolObject, sel,
};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSBackingStoreType,
    NSMenu, NSMenuItem, NSView, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{
    NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString,
};
use std::{cell::Cell, ffi::CString, os::unix::ffi::OsStrExt};
use video_player_piece_runtime as runtime;

pub struct State {
    session: Cell<u64>,
    background: Cell<u64>,
    main: Retained<NSWindow>,
    settings: Retained<NSWindow>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "VideoPlayerHarnessDelegate"]
    #[ivars = State]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl NSApplicationDelegate for Delegate {
        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn last_window_closed(&self, _app: &NSApplication) -> bool {
            false
        }

        #[unsafe(method(applicationWillTerminate:))]
        fn will_terminate(&self, _notification: &NSNotification) {
            self.shutdown();
        }
    }

    impl Delegate {
        #[unsafe(method(showSettings:))]
        fn show_settings(&self, _sender: Option<&NSObject>) {
            self.ivars().settings.makeKeyAndOrderFront(None);
        }

        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, notification: &NSNotification) {
            // 메인 창을 닫으면 끝낸다(설정 창은 숨기기만 한다).
            let closing = notification.object();
            let main: &NSObject = &self.ivars().main;
            if closing.as_deref().is_some_and(|object| std::ptr::eq(object as *const _ as *const NSObject, main)) {
                NSApplication::sharedApplication(self.mtm()).terminate(None);
            }
        }
    }
);

impl Delegate {
    fn shutdown(&self) {
        let state = self.ivars();
        let session = state.session.replace(0);
        if session != 0 {
            runtime::peace_piece_runtime_stop(session);
            eprintln!("[harness] stop({session})");
        }
        let background = state.background.replace(0);
        if background != 0 {
            runtime::peace_piece_runtime_background_stop(background);
            eprintln!("[harness] background_stop({background})");
        }
    }
}

fn window(mtm: MainThreadMarker, title: &str, origin: NSPoint, size: NSSize) -> Retained<NSWindow> {
    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::Resizable;
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(origin, size),
            style,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&NSString::from_str(title));
    window
}

/// 런타임이 준 뷰를 창 내용으로 붙인다. 뷰의 최소 크기를 창 최소 크기로 쓴다.
fn attach(window: &NSWindow, view: *mut std::ffi::c_void) -> Result<(), String> {
    if view.is_null() {
        return Err(format!("{} 뷰를 받지 못함", window.title()));
    }
    // SAFETY: 런타임이 세션이 소유한 NSView 를 +0 으로 돌려준다. 창이 따로 보유한다.
    let view: Retained<NSView> =
        unsafe { Retained::retain(view.cast::<NSView>()) }.ok_or("뷰 포인터가 잘못됨")?;
    let fitting = view.fittingSize();
    window.setContentView(Some(&view));
    window.setContentMinSize(fitting);
    eprintln!(
        "[harness] {} 최소 크기 {:.0}×{:.0}",
        window.title(),
        fitting.width,
        fitting.height
    );
    Ok(())
}

pub fn run(options: Options) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("메인 스레드가 아님")?;
    let settings_dir = options.data_dir.join("settings/modules/video-player");
    if let Some(folder) = &options.folder {
        std::fs::create_dir_all(&settings_dir).map_err(|e| e.to_string())?;
        std::fs::write(settings_dir.join("folder"), folder.as_os_str().as_bytes())
            .map_err(|e| e.to_string())?;
    }
    let data = CString::new(options.data_dir.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    eprintln!("[harness] 데이터 폴더: {}", options.data_dir.display());
    eprintln!(
        "[harness] runtime version={} id={:?}",
        runtime::peace_piece_runtime_version(),
        unsafe { std::ffi::CStr::from_ptr(runtime::peace_piece_runtime_id()) }
    );

    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);

    let background = if options.background {
        let id = unsafe { runtime::peace_piece_runtime_background_start(data.as_ptr()) };
        eprintln!("[harness] background_start → {id}");
        id
    } else {
        0
    };
    let session = unsafe { runtime::peace_piece_runtime_start(data.as_ptr()) };
    if session == 0 {
        if background != 0 {
            runtime::peace_piece_runtime_background_stop(background);
        }
        return Err("start 가 0 을 돌려줌".into());
    }
    eprintln!("[harness] start → {session}");

    let main = window(
        mtm,
        "Video Player",
        NSPoint::new(120.0, 120.0),
        NSSize::new(1100.0, 700.0),
    );
    let settings = window(
        mtm,
        "Video Player 설정",
        NSPoint::new(1240.0, 120.0),
        NSSize::new(520.0, 700.0),
    );
    attach(&main, runtime::peace_piece_runtime_view(session))?;
    attach(
        &settings,
        runtime::peace_piece_runtime_settings_view(session),
    )?;

    let delegate = Delegate::alloc(mtm).set_ivars(State {
        session: Cell::new(session),
        background: Cell::new(background),
        main: main.clone(),
        settings: settings.clone(),
    });
    let delegate: Retained<Delegate> = unsafe { msg_send![super(delegate), init] };
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    unsafe {
        let center = objc2_foundation::NSNotificationCenter::defaultCenter();
        center.addObserver_selector_name_object(
            &delegate,
            sel!(windowWillClose:),
            Some(objc2_app_kit::NSWindowWillCloseNotification),
            Some(&main),
        );
    }

    // 메뉴: 설정…(⌘,), 끝내기(⌘Q).
    let menu_bar = NSMenu::new(mtm);
    let app_item = NSMenuItem::new(mtm);
    let app_menu = NSMenu::new(mtm);
    let item = |title: &str, action, key: &str| unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            Some(action),
            &NSString::from_str(key),
        )
    };
    let settings_item = item("설정…", sel!(showSettings:), ",");
    unsafe { settings_item.setTarget(Some(&delegate)) };
    app_menu.addItem(&settings_item);
    app_menu.addItem(&NSMenuItem::separatorItem(mtm));
    app_menu.addItem(&item("Video Player 하네스 끝내기", sel!(terminate:), "q"));
    app_item.setSubmenu(Some(&app_menu));
    menu_bar.addItem(&app_item);
    app.setMainMenu(Some(&menu_bar));

    main.makeKeyAndOrderFront(None);
    settings.orderFront(None);
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    app.run();
    delegate.shutdown();
    Ok(())
}
