use super::*;
use module_host::{MemorySettings, ResultQueue, check_view_command, validate_descriptor};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

#[derive(Default)]
struct FakePlatform {
    requests: Mutex<Vec<(String, String, Option<String>)>>,
    response: Mutex<Option<Result<Vec<u8>, String>>>,
}

impl Platform for FakePlatform {
    fn request(&self, method: &str, url: &str, body: Option<&[u8]>) -> Result<Vec<u8>, String> {
        self.requests.lock().unwrap().push((
            method.into(),
            url.into(),
            body.map(|b| String::from_utf8_lossy(b).into_owned()),
        ));
        self.response
            .lock()
            .unwrap()
            .clone()
            .unwrap_or(Err("응답 없음".into()))
    }

    fn trash(&self, path: &Path) -> Result<(), String> {
        fs::remove_file(path).map_err(|e| e.to_string())
    }
}

fn invoke(action: ActionId, payload: Payload) -> ActionEvent {
    ActionEvent {
        command: Command { action, payload },
        source: module_api::Source::View(SURFACE_MAIN),
        phase: Phase::Invoke,
        at: Instant::now(),
    }
}

fn text(value: &str) -> Payload {
    Payload::Text(value.to_string())
}

fn state(module: &dyn Module) -> &VideoPlayerState {
    module
        .view_state(SURFACE_MAIN)
        .unwrap()
        .downcast_ref::<VideoPlayerState>()
        .unwrap()
}

/// 작업 결과 하나가 올 때까지 기다려 반영한다.
fn settle(module: &mut dyn Module, queue: &ResultQueue) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let results = queue.drain();
        if !results.is_empty() {
            for result in results {
                module.handle_result(result).unwrap();
            }
            return;
        }
        assert!(Instant::now() < deadline, "작업 결과가 오지 않음");
        thread::sleep(Duration::from_millis(5));
    }
}

fn temp(name: &str) -> PathBuf {
    let root =
        std::env::temp_dir().join(format!("video-player-module-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root
}

fn start(
    root: &Path,
    platform: Arc<FakePlatform>,
) -> (Box<dyn Module>, ResultQueue, Rc<MemorySettings>) {
    let factory = VideoPlayerFactory::new(root, platform);
    let queue = ResultQueue::new(|| {});
    let settings = Rc::new(MemorySettings::default());
    let mut module = factory.create().unwrap();
    module
        .start(ModuleContext {
            settings: settings.clone(),
            results: queue.sink(MODULE_ID, ActivationId(1)),
        })
        .unwrap();
    (module, queue, settings)
}

#[test]
fn descriptor_is_valid() {
    let descriptor =
        VideoPlayerFactory::new("/tmp", Arc::new(FakePlatform::default())).descriptor();
    validate_descriptor(&descriptor).unwrap();
    assert_eq!(descriptor.actions.len(), actions::ALL.len());
    for surface in [SURFACE_MAIN, SURFACE_SETTINGS] {
        let command = Command {
            action: actions::RUN_TOOL,
            payload: Payload::Choice("status"),
        };
        check_view_command(&descriptor, surface, &command).unwrap();
    }
}

/// 보드가 읽는 `piece.json` 의 id·이름·아이콘·설정 화면 선언이 모듈과 같아야 한다.
#[test]
fn piece_manifest_matches_descriptor() {
    let manifest = include_str!("../../../../piece.json");
    let descriptor =
        VideoPlayerFactory::new("/tmp", Arc::new(FakePlatform::default())).descriptor();
    assert!(manifest.contains(&format!("\"id\": \"{}\"", descriptor.id.0)));
    assert!(manifest.contains(&format!("\"title\": \"{}\"", descriptor.title)));
    assert!(manifest.contains(&format!("\"icon\": \"{SIDEBAR_ICON}\"")));
    assert!(manifest.contains("\"runtimeSettings\": true"));
    assert!(manifest.contains("\"runtimeBackground\": true"));
    assert!(manifest.contains("\"entryPoint\": \"crates/video-player/src/lib.rs\""));
    assert!(manifest.contains(&format!("\"key\": \"{}\"", keys::AUTOPLAY_NEXT)));
}

#[test]
fn local_library_search_playlists_and_file_operations() {
    let root = temp("local");
    let videos = root.join("videos");
    fs::create_dir_all(&videos).unwrap();
    for file in ["1.mp4", "2.mov", "3.mp4"] {
        fs::write(videos.join(file), b"x").unwrap();
    }
    let platform = Arc::new(FakePlatform::default());
    let (mut module, queue, _settings) = start(&root, platform);
    let skill = root.join("skills/video-player-generate/SKILL.md");
    assert!(skill.exists(), "시작할 때 영상 생성 도구를 설치한다");
    assert!(state(&*module).videos.is_empty());

    let setting =
        |key: &str, value: &str| text(&serde_json::json!({"key": key, "value": value}).to_string());
    module
        .handle_action(invoke(
            actions::SET_SETTING,
            setting(keys::FOLDER, videos.to_str().unwrap()),
        ))
        .unwrap();
    settle(&mut *module, &queue);
    let names = |m: &dyn Module| -> Vec<String> {
        state(m).visible().iter().map(|v| v.name.clone()).collect()
    };
    assert_eq!(names(&*module), ["1.mp4", "2.mov", "3.mp4"]);

    module
        .handle_action(invoke(actions::SEARCH, text("MOV")))
        .unwrap();
    assert_eq!(names(&*module), ["2.mov"]);
    module
        .handle_action(invoke(actions::SEARCH, text("")))
        .unwrap();

    // 재생목록: 3 → 1 순서로 만들고, 그 순서로 자동 재생한다.
    module
        .handle_action(invoke(actions::CREATE_PLAYLIST, text("저녁")))
        .unwrap();
    settle(&mut *module, &queue);
    for name in ["3.mp4", "1.mp4"] {
        let item = serde_json::json!({"playlist": "저녁", "name": name}).to_string();
        module
            .handle_action(invoke(actions::ADD_TO_PLAYLIST, text(&item)))
            .unwrap();
        settle(&mut *module, &queue);
    }
    module
        .handle_action(invoke(actions::SELECT_LIBRARY, text("저녁")))
        .unwrap();
    assert_eq!(names(&*module), ["3.mp4", "1.mp4"]);
    module
        .handle_action(invoke(actions::SELECT_VIDEO, text("3.mp4")))
        .unwrap();
    module
        .handle_action(invoke(actions::PLAYBACK_ENDED, Payload::Empty))
        .unwrap();
    assert_eq!(state(&*module).current.as_deref(), Some("1.mp4"));
    assert!(
        module
            .handle_action(invoke(actions::PLAYBACK_ENDED, Payload::Empty))
            .unwrap()
            .is_empty()
    );

    // 이름 변경은 재생 중 선택과 재생목록을 따라간다.
    let rename = serde_json::json!({"name": "1.mp4", "newName": "첫 영상"}).to_string();
    module
        .handle_action(invoke(actions::RENAME_VIDEO, text(&rename)))
        .unwrap();
    settle(&mut *module, &queue);
    assert_eq!(state(&*module).current.as_deref(), Some("첫 영상.mp4"));
    assert_eq!(names(&*module), ["3.mp4", "첫 영상.mp4"]);

    // 폴더 만들기와 이동.
    module
        .handle_action(invoke(actions::CREATE_FOLDER, text("모음")))
        .unwrap();
    settle(&mut *module, &queue);
    assert_eq!(state(&*module).folders, ["모음"]);
    let movement = serde_json::json!({"name": "첫 영상.mp4", "folder": "모음"}).to_string();
    module
        .handle_action(invoke(actions::MOVE_VIDEO, text(&movement)))
        .unwrap();
    settle(&mut *module, &queue);
    assert_eq!(state(&*module).current.as_deref(), Some("모음/첫 영상.mp4"));

    // 실패한 작업은 오류만 남기고 목록을 유지한다.
    let clash = serde_json::json!({"name": "3.mp4", "newName": "2.mov"}).to_string();
    module
        .handle_action(invoke(actions::RENAME_VIDEO, text(&clash)))
        .unwrap();
    settle(&mut *module, &queue);
    assert!(
        state(&*module)
            .error
            .as_deref()
            .unwrap()
            .contains("이미 있음")
    );
    assert_eq!(state(&*module).videos.len(), 3);

    // 삭제는 재생목록에서도 빠진다.
    module
        .handle_action(invoke(actions::DELETE_VIDEO, text("3.mp4")))
        .unwrap();
    settle(&mut *module, &queue);
    assert!(!videos.join("3.mp4").exists());
    assert_eq!(names(&*module), ["모음/첫 영상.mp4"]);

    module
        .handle_action(invoke(actions::DELETE_PLAYLIST, text("저녁")))
        .unwrap();
    settle(&mut *module, &queue);
    assert_eq!(state(&*module).library, None);
    assert!(state(&*module).playlists.is_empty());
    module.stop().unwrap();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn remote_source_uses_server_api() {
    let root = temp("remote");
    let platform = Arc::new(FakePlatform::default());
    let library = Library {
        videos: vec![protocol::LibraryVideo {
            name: "a b.mp4".into(),
            size: 3,
            modified: 1,
            timeline: vec![protocol::Chapter {
                time: 1.5,
                title: "도입".into(),
            }],
            script: vec![protocol::ScriptLine {
                time: 1.5,
                text: "안녕하세요.".into(),
            }],
        }],
        folders: vec!["모음".into()],
        playlists: Vec::new(),
    };
    *platform.response.lock().unwrap() = Some(Ok(serde_json::to_vec(&library).unwrap()));
    let (mut module, queue, _settings) = start(&root, platform.clone());
    let setting =
        serde_json::json!({"key": keys::REMOTE_SERVER, "value": "https://mac.t.ts.net:8443/"})
            .to_string();
    module
        .handle_action(invoke(actions::SET_SETTING, text(&setting)))
        .unwrap();
    assert_eq!(
        state(&*module).source,
        super::Source::Remote,
        "폴더가 없으면 원격으로 옮긴다"
    );
    settle(&mut *module, &queue);
    let video = &state(&*module).videos[0];
    assert_eq!(
        video.location,
        VideoLocation::Url("https://mac.t.ts.net:8443/videos/a%20b.mp4".into())
    );
    assert_eq!(video.timeline[0].title, "도입");
    assert_eq!(video.script[0].text, "안녕하세요.");

    module
        .handle_action(invoke(actions::DELETE_VIDEO, text("a b.mp4")))
        .unwrap();
    settle(&mut *module, &queue);
    let requests = platform.requests.lock().unwrap().clone();
    assert_eq!(requests[0].0, "GET");
    assert_eq!(requests[0].1, "https://mac.t.ts.net:8443/api/library");
    assert_eq!(requests[1].0, "POST");
    assert_eq!(requests[1].1, "https://mac.t.ts.net:8443/api/delete");
    assert_eq!(requests[1].2.as_deref(), Some(r#"{"name":"a b.mp4"}"#));

    *platform.response.lock().unwrap() = Some(Err("서버에 연결할 수 없음".into()));
    module
        .handle_action(invoke(actions::REFRESH, Payload::Empty))
        .unwrap();
    settle(&mut *module, &queue);
    assert_eq!(
        state(&*module).error.as_deref(),
        Some("서버에 연결할 수 없음")
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn server_status_is_read_and_goes_stale() {
    let root = temp("status");
    let (mut module, _queue, _settings) = start(&root, Arc::new(FakePlatform::default()));
    fs::create_dir_all(root.join("data")).unwrap();
    let mut status = ServerStatus {
        pid: 1,
        local_port: 4000,
        share: protocol::ShareState::On,
        share_url: Some("https://m.t.ts.net:8443".into()),
        updated_at: protocol::unix_now(),
        ..ServerStatus::default()
    };
    fs::write(
        root.join("data").join(STATUS_FILE),
        serde_json::to_string(&status).unwrap(),
    )
    .unwrap();
    assert!(
        !module
            .handle_action(invoke(actions::REFRESH_STATUS, Payload::Empty))
            .unwrap()
            .is_empty()
    );
    assert_eq!(state(&*module).server.as_ref().unwrap().local_port, 4000);
    assert!(
        module
            .handle_action(invoke(actions::REFRESH_STATUS, Payload::Empty))
            .unwrap()
            .is_empty()
    );
    status.updated_at -= STATUS_STALE_SECONDS + 5;
    fs::write(
        root.join("data").join(STATUS_FILE),
        serde_json::to_string(&status).unwrap(),
    )
    .unwrap();
    module
        .handle_action(invoke(actions::REFRESH_STATUS, Payload::Empty))
        .unwrap();
    assert!(state(&*module).server.is_none());
    let _ = fs::remove_dir_all(root);
}
