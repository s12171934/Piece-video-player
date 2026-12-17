//! Peace Piece 실행 인터페이스(버전 1). 보드가 dylib 을 같은 프로세스에 로드하고 macOS 메인
//! 스레드에서 부른다.
//!
//! - 화면 세션: `start` → `view`·`settings_view` → `stop`. 세션마다 셸 역할(설정 범위, 활성화에
//!   고정한 결과 통로, 발신 표면별 명령 검사)을 맡아 `video-player` 모듈과 두 AppKit 화면을 잇는다.
//! - 백그라운드: `background_start` → `background_stop`. 공유 서버(`video-player-server`)를 돌린다.

use dispatch2::{DispatchQueue, DispatchTime};
use module_api::{
    ActionEvent, ActivationId, Command, Effects, HostEffect, Module, ModuleContext,
    ModuleDescriptor, ModuleFactory, Payload, Phase, Source, SurfaceId,
};
use module_host::{
    FileSettings, HostResultSink, ResultQueue, check_view_command, validate_descriptor,
};
use objc2::MainThreadMarker;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    ffi::{CStr, c_char, c_void},
    fs,
    path::{Path, PathBuf},
    ptr,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
use video_player::{
    MODULE_ID, SURFACE_MAIN, SURFACE_SETTINGS, VideoPlayerFactory, VideoPlayerState, actions,
};
use video_player_appkit::{SettingsSurface, VideoPlayerSurface};
use video_player_server::{ShareServer, platform::HostPlatform};

/// 백그라운드 서버 상태 파일을 다시 읽는 주기.
const STATUS_INTERVAL: Duration = Duration::from_secs(2);

thread_local! {
    static NEXT_SESSION: Cell<u64> = const { Cell::new(1) };
    static SESSIONS: RefCell<BTreeMap<u64, Session>> = const { RefCell::new(BTreeMap::new()) };
    static BACKGROUNDS: RefCell<BTreeMap<u64, ShareServer>> = const { RefCell::new(BTreeMap::new()) };
}

struct Session {
    descriptor: ModuleDescriptor,
    module: Box<dyn Module>,
    main: VideoPlayerSurface,
    settings: SettingsSurface,
    /// 설정 화면을 처음 열 때 도구 상태를 한 번 읽는다.
    settings_opened: Cell<bool>,
    activation: ActivationId,
    sink: Arc<HostResultSink>,
    results: ResultQueue,
}

/// 표면이 보낸 명령을 다음 메인 턴에 처리한다(AppKit 콜백 안에서 세션을 다시 빌리지 않도록).
fn sender(id: u64, surface: SurfaceId) -> impl Fn(Command) + 'static {
    move |command| {
        DispatchQueue::main().exec_async(move || {
            on_session(id, |session| session.handle(surface, command));
        });
    }
}

impl Session {
    /// `root` 는 보드가 준 모듈 데이터 폴더다. 설정은 `settings/modules/<id>/`, 기능 데이터는 `data/`.
    fn start(id: u64, mtm: MainThreadMarker, root: &Path) -> Result<Self, String> {
        // 서버 크레이트의 공개 계약은 `Default` 다(필드가 생겨도 그대로 쓴다).
        #[allow(clippy::default_constructed_unit_structs)]
        let platform = Arc::new(HostPlatform::default());
        let factory = VideoPlayerFactory::new(root, platform);
        let descriptor = factory.descriptor();
        validate_descriptor(&descriptor).map_err(|errors| errors.join(", "))?;
        let activation = ActivationId(id);
        let results = ResultQueue::new(move || {
            DispatchQueue::main().exec_async(move || {
                on_session(id, Session::drain);
            });
        });
        let sink = results.sink(MODULE_ID, activation);
        let mut session = Self {
            descriptor,
            module: factory.create()?,
            main: VideoPlayerSurface::new(mtm, sender(id, SURFACE_MAIN)),
            settings: SettingsSurface::new(mtm, sender(id, SURFACE_SETTINGS)),
            settings_opened: Cell::new(false),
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
        session.apply(Ok(effects), None);
        Ok(session)
    }

    fn handle(&mut self, surface: SurfaceId, command: Command) {
        let effects = check_view_command(&self.descriptor, surface, &command).and_then(|()| {
            self.module.handle_action(ActionEvent {
                command,
                source: Source::View(surface),
                phase: Phase::Invoke,
                at: Instant::now(),
            })
        });
        self.apply(effects, Some(surface));
    }

    fn drain(&mut self) {
        for result in self.results.drain() {
            if result.activation == self.activation && result.module == MODULE_ID {
                let effects = self.module.handle_result(result);
                self.apply(effects, None);
            }
        }
    }

    /// 효과를 반영한다. 거절된 명령은 보낸 표면(모르면 두 표면)의 상태 줄에 사유를 보인다.
    fn apply(&self, effects: Effects, origin: Option<SurfaceId>) {
        match effects {
            Ok(effects) => {
                let invalidated = |surface: SurfaceId| {
                    effects
                        .iter()
                        .any(|effect| matches!(effect, HostEffect::Invalidate(s) if *s == surface))
                };
                if invalidated(SURFACE_MAIN) {
                    self.render(SURFACE_MAIN, None);
                }
                if invalidated(SURFACE_SETTINGS) {
                    self.render(SURFACE_SETTINGS, None);
                }
            }
            Err(error) => {
                for surface in [SURFACE_MAIN, SURFACE_SETTINGS] {
                    if origin.is_none_or(|origin| origin == surface) {
                        self.render(surface, Some(error.clone()));
                    }
                }
            }
        }
    }

    /// 현재 상태를 그린다. 명령이 거절됐으면 그 사유를 함께 보인다.
    fn render(&self, surface: SurfaceId, error: Option<String>) {
        let state = self.module.view_state(surface).and_then(|state| {
            state
                .downcast_ref::<VideoPlayerState>()
                .ok_or("Video Player 화면 상태를 확인할 수 없습니다.".to_string())
        });
        let owned;
        let state = match (state, error) {
            (Ok(state), None) => state,
            (Ok(state), Some(error)) => {
                owned = VideoPlayerState {
                    error: Some(error),
                    ..state.clone()
                };
                &owned
            }
            (Err(error), _) => {
                owned = VideoPlayerState {
                    error: Some(error),
                    ..VideoPlayerState::default()
                };
                &owned
            }
        };
        if surface == SURFACE_SETTINGS {
            self.settings.render(state);
        } else {
            self.main.render(state);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.sink.close();
        let _ = self.module.stop();
    }
}

/// 세션이 있으면 `action` 을 부르고 `true`.
fn on_session(id: u64, action: impl FnOnce(&mut Session)) -> bool {
    SESSIONS.with(|sessions| match sessions.borrow_mut().get_mut(&id) {
        Some(session) => {
            action(session);
            true
        }
        None => false,
    })
}

/// 세션이 살아 있는 동안 주기적으로 백그라운드 서버 상태를 다시 읽는다.
fn schedule_status(id: u64) {
    let Ok(when) = DispatchTime::try_from(STATUS_INTERVAL) else {
        return;
    };
    let _ = DispatchQueue::main().after(when, move || {
        let command = Command {
            action: actions::REFRESH_STATUS,
            payload: Payload::Empty,
        };
        if on_session(id, |session| session.handle(SURFACE_MAIN, command)) {
            schedule_status(id);
        }
    });
}

fn next_id() -> Option<u64> {
    NEXT_SESSION.with(|next| {
        let id = next.get();
        next.set(id.checked_add(1)?);
        Some(id)
    })
}

/// # Safety
/// When non-null, `data_directory` must point to a readable, NUL-terminated path for this call.
unsafe fn data_path(data_directory: *const c_char) -> Option<PathBuf> {
    if data_directory.is_null() {
        return None;
    }
    let text = (unsafe { CStr::from_ptr(data_directory) }).to_str().ok()?;
    (!text.is_empty()).then(|| PathBuf::from(text))
}

fn session_view(session: u64, view: impl Fn(&Session) -> *mut c_void) -> *mut c_void {
    if MainThreadMarker::new().is_none() {
        return ptr::null_mut();
    }
    SESSIONS.with(|sessions| {
        sessions
            .borrow()
            .get(&session)
            .map_or(ptr::null_mut(), view)
    })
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
    let Some(root) = (unsafe { data_path(data_directory) }) else {
        return 0;
    };
    let Some(id) = next_id() else {
        return 0;
    };
    let Ok(session) = Session::start(id, mtm, &root) else {
        return 0;
    };
    SESSIONS.with(|sessions| sessions.borrow_mut().insert(id, session));
    schedule_status(id);
    id
}

#[unsafe(no_mangle)]
pub extern "C" fn peace_piece_runtime_view(session: u64) -> *mut c_void {
    session_view(session, |session| {
        ptr::from_ref(session.main.view()).cast_mut().cast()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn peace_piece_runtime_settings_view(session: u64) -> *mut c_void {
    let id = session;
    session_view(session, |session| {
        if !session.settings_opened.replace(true) {
            let send = sender(id, SURFACE_SETTINGS);
            send(Command {
                action: actions::RUN_TOOL,
                payload: Payload::Choice("status"),
            });
        }
        ptr::from_ref(session.settings.view()).cast_mut().cast()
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

/// # Safety
/// When non-null, `data_directory` must point to a readable, NUL-terminated path for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn peace_piece_runtime_background_start(
    data_directory: *const c_char,
) -> u64 {
    if MainThreadMarker::new().is_none() {
        return 0;
    }
    let Some(root) = (unsafe { data_path(data_directory) }) else {
        return 0;
    };
    if fs::create_dir_all(&root).is_err() {
        return 0;
    }
    // 피스를 업데이트하면 보드는 백그라운드만 다시 띄운다. 화면을 열지 않아도 스킬이 새 버전이 되도록 여기서도 푼다.
    // 실패해도 공유 서버는 띄운다(화면을 열면 오류가 설정 화면에 보인다).
    let _ = video_player::tools::install_skill(&root);
    let Some(id) = next_id() else {
        return 0;
    };
    let Ok(server) = ShareServer::start(&root) else {
        return 0;
    };
    BACKGROUNDS.with(|servers| servers.borrow_mut().insert(id, server));
    id
}

#[unsafe(no_mangle)]
pub extern "C" fn peace_piece_runtime_background_stop(session: u64) {
    if MainThreadMarker::new().is_none() {
        return;
    }
    let server = BACKGROUNDS.with(|servers| servers.borrow_mut().remove(&session));
    if let Some(server) = server {
        server.stop();
    }
}
