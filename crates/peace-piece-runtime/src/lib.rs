//! Peace Piece 실행 인터페이스(버전 1). 보드가 dylib 을 같은 프로세스에 로드하고 macOS 메인
//! 스레드에서 `start` → `view` → `stop` 을 부른다. 세션마다 셸 역할(설정 범위, 활성화에 고정한
//! 결과 통로, 명령 검사)을 맡아 `video-player` 모듈과 AppKit 화면을 잇는다.

use dispatch2::DispatchQueue;
use module_api::{
    ActionEvent, ActivationId, Command, Effects, HostEffect, Module, ModuleContext,
    ModuleDescriptor, ModuleFactory, Phase, Source,
};
use module_host::{
    FileSettings, HostResultSink, ResultQueue, check_view_command, validate_descriptor,
};
use objc2::MainThreadMarker;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    ffi::{CStr, c_char, c_void},
    path::Path,
    ptr,
    rc::Rc,
    sync::Arc,
    time::Instant,
};
use video_player::{MODULE_ID, SURFACE_MAIN, VideoPlayerFactory, VideoPlayerState};
use video_player_appkit::VideoPlayerSurface;

thread_local! {
    static NEXT_SESSION: Cell<u64> = const { Cell::new(1) };
    static SESSIONS: RefCell<BTreeMap<u64, Session>> = const { RefCell::new(BTreeMap::new()) };
}

struct Session {
    descriptor: ModuleDescriptor,
    module: Box<dyn Module>,
    surface: VideoPlayerSurface,
    activation: ActivationId,
    sink: Arc<HostResultSink>,
    results: ResultQueue,
}

impl Session {
    /// `root` 는 보드가 준 모듈 데이터 폴더다. 설정은 `settings/modules/<id>/`, 기능 데이터는 `data/`.
    fn start(id: u64, mtm: MainThreadMarker, root: &Path) -> Result<Self, String> {
        let factory = VideoPlayerFactory::new(root.join("data"));
        let descriptor = factory.descriptor();
        validate_descriptor(&descriptor).map_err(|errors| errors.join(", "))?;
        let activation = ActivationId(id);
        let results = ResultQueue::new(move || {
            DispatchQueue::main().exec_async(move || on_session(id, Session::drain));
        });
        let sink = results.sink(MODULE_ID, activation);
        // AppKit 콜백 안에서 세션을 다시 빌리지 않도록 다음 메인 턴에 처리한다.
        let send = move |command| {
            DispatchQueue::main().exec_async(move || on_session(id, |s| s.handle(command)));
        };
        let mut session = Self {
            descriptor,
            module: factory.create()?,
            surface: VideoPlayerSurface::new(mtm, send),
            activation,
            sink,
            results,
        };
        let effects = session.module.start(ModuleContext {
            settings: Rc::new(FileSettings::new(root.join("settings"), MODULE_ID)),
            results: session.sink.clone(),
        });
        // 부분 시작이어도 Drop 이 통로를 닫고 `stop` 을 부른다.
        let effects = effects?;
        session.apply(Ok(effects));
        Ok(session)
    }

    fn handle(&mut self, command: Command) {
        let effects = check_view_command(&self.descriptor, SURFACE_MAIN, &command).and_then(|()| {
            self.module.handle_action(ActionEvent {
                command,
                source: Source::View(SURFACE_MAIN),
                phase: Phase::Invoke,
                at: Instant::now(),
            })
        });
        self.apply(effects);
    }

    fn drain(&mut self) {
        for result in self.results.drain() {
            if result.activation == self.activation && result.module == MODULE_ID {
                let effects = self.module.handle_result(result);
                self.apply(effects);
            }
        }
    }

    fn apply(&self, effects: Effects) {
        match effects {
            Ok(effects) => {
                let invalidated = effects.iter().any(
                    |effect| matches!(effect, HostEffect::Invalidate(surface) if *surface == SURFACE_MAIN),
                );
                if invalidated {
                    self.render(None);
                }
            }
            Err(error) => self.render(Some(error)),
        }
    }

    /// 현재 상태를 그린다. 명령이 거절됐으면 그 사유를 상태 줄에 함께 보인다.
    fn render(&self, error: Option<String>) {
        let state = self.module.view_state(SURFACE_MAIN).and_then(|state| {
            state
                .downcast_ref::<VideoPlayerState>()
                .ok_or("Video Player 화면 상태를 확인할 수 없습니다.".to_string())
        });
        match (state, error) {
            (Ok(state), None) => self.surface.render(state),
            (Ok(state), Some(error)) => self.surface.render(&VideoPlayerState {
                folder: state.folder.clone(),
                videos: state.videos.clone(),
                current: state.current,
                scanning: state.scanning,
                error: Some(error),
            }),
            (Err(error), _) => self.surface.render(&VideoPlayerState {
                error: Some(error),
                ..VideoPlayerState::default()
            }),
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.sink.close();
        let _ = self.module.stop();
    }
}

fn on_session(id: u64, action: impl FnOnce(&mut Session)) {
    SESSIONS.with(|sessions| {
        if let Some(session) = sessions.borrow_mut().get_mut(&id) {
            action(session);
        }
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn peace_piece_runtime_version() -> u32 {
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn peace_piece_runtime_id() -> *const c_char {
    c"video-player".as_ptr()
}

/// # Safety
/// When non-null, `data_directory` must point to a readable, NUL-terminated path for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn peace_piece_runtime_start(data_directory: *const c_char) -> u64 {
    let Some(mtm) = MainThreadMarker::new() else {
        return 0;
    };
    if data_directory.is_null() {
        return 0;
    }
    let Ok(data_directory) = (unsafe { CStr::from_ptr(data_directory) }).to_str() else {
        return 0;
    };
    let Some(id) = NEXT_SESSION.with(|next| {
        let id = next.get();
        next.set(id.checked_add(1)?);
        Some(id)
    }) else {
        return 0;
    };
    let Ok(session) = Session::start(id, mtm, Path::new(data_directory)) else {
        return 0;
    };
    SESSIONS.with(|sessions| sessions.borrow_mut().insert(id, session));
    id
}

#[unsafe(no_mangle)]
pub extern "C" fn peace_piece_runtime_view(session: u64) -> *mut c_void {
    if MainThreadMarker::new().is_none() {
        return ptr::null_mut();
    }
    SESSIONS.with(|sessions| {
        sessions
            .borrow()
            .get(&session)
            .map_or(ptr::null_mut(), |session| {
                ptr::from_ref(session.surface.view()).cast_mut().cast()
            })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn peace_piece_runtime_stop(session: u64) {
    if MainThreadMarker::new().is_none() {
        return;
    }
    // 대여를 끝낸 뒤 Drop 으로 통로를 닫고 모듈과 화면을 정리한다.
    let session = SESSIONS.with(|sessions| sessions.borrow_mut().remove(&session));
    drop(session);
}
