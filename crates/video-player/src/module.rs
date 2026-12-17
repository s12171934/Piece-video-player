//! `ModuleFactory` / `Module` 구현. 화면(`main`)과 설정 화면(`settings`) 두 표면이 같은 상태를 본다.
//!
//! 소스는 둘이다. **이 Mac**: 설정한 영상 폴더를 직접 다룬다. **원격 서버**: 다른 Mac 의 공유 서버
//! (`tailscale serve` HTTPS 주소)에 같은 작업을 HTTP 로 요청한다. 느린 일(폴더 훑기, 요청, 휴지통, 스크립트)은
//! 모두 작업 스레드에서 하고 결과 통로로 돌려받는다.

use crate::{
    config::{PieceSettings, keys},
    library::{self, VideoEntry, VideoLocation},
    protocol::{
        self, API_DELETE, API_FOLDERS, API_LIBRARY, API_MOVE, API_PLAYLISTS, API_RENAME,
        FolderRequest, Library, MoveRequest, NameRequest, Playlist, PlaylistsRequest,
        RenameRequest, STATUS_FILE, STATUS_STALE_SECONDS, ServerStatus,
    },
    tools::{self, ToolCommand},
};
use module_api::*;
use serde::Deserialize;
use std::{
    any::{Any, TypeId},
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    thread,
};

pub const MODULE_ID: ModuleId = ModuleId("video-player");
pub const TITLE: &str = "Video Player";
pub const SURFACE_MAIN: SurfaceId = SurfaceId("main");
pub const SURFACE_SETTINGS: SurfaceId = SurfaceId("settings");
/// 보드 사이드바 아이콘(SF Symbols). `piece.json` 의 `presentation.sidebar.icon` 과 같아야 한다.
pub const SIDEBAR_ICON: &str = "play.rectangle";
/// 기능 데이터 폴더(`<root>/data`)에서 마지막 소스를 기록하는 파일.
const SOURCE_FILE: &str = "source";

/// 호스트가 주는 플랫폼 기능. 런타임은 `curl`·`NSFileManager` 로, 테스트는 가짜로 채운다.
pub trait Platform: Send + Sync {
    /// HTTP(S) 요청. 2xx 면 본문, 아니면 사람이 읽을 오류(서버 `ApiError.error` 우선).
    fn request(&self, method: &str, url: &str, body: Option<&[u8]>) -> Result<Vec<u8>, String>;
    /// 파일을 macOS 휴지통으로 옮긴다.
    fn trash(&self, path: &Path) -> Result<(), String>;
}

/// 명령 ID. 모두 `main`·`settings` 뷰에서 오는 `Invoke` 다. `Text` 인자의 JSON 은 camelCase 다.
pub mod actions {
    use module_api::ActionId;
    /// `Empty`: 설정과 목록을 다시 읽는다.
    pub const REFRESH: ActionId = ActionId("refresh");
    /// `Choice(SOURCES)`: 소스를 바꾼다.
    pub const SET_SOURCE: ActionId = ActionId("set-source");
    /// `Text`: 재생할 영상 이름.
    pub const SELECT_VIDEO: ActionId = ActionId("select-video");
    /// `Text`: 보여 줄 재생목록 이름. 빈 문자열이면 전체 영상.
    pub const SELECT_LIBRARY: ActionId = ActionId("select-library");
    /// `Text`: 검색어(이름·폴더 경로, 대소문자 무시). 빈 문자열이면 검색 해제.
    pub const SEARCH: ActionId = ActionId("search");
    /// `Empty`: 현재 영상 재생이 끝났다. 설정이 켜져 있으면 보이는 목록의 다음 영상으로 넘어간다.
    pub const PLAYBACK_ENDED: ActionId = ActionId("playback-ended");
    /// `Text`: `{"name","newName"}`.
    pub const RENAME_VIDEO: ActionId = ActionId("rename-video");
    /// `Text`: `{"name","folder"}` — `folder` 가 빈 문자열이면 영상 폴더 바로 아래.
    pub const MOVE_VIDEO: ActionId = ActionId("move-video");
    /// `Text`: 영상 이름. 휴지통으로 옮긴다.
    pub const DELETE_VIDEO: ActionId = ActionId("delete-video");
    /// `Text`: 만들 폴더의 상대 경로.
    pub const CREATE_FOLDER: ActionId = ActionId("create-folder");
    /// `Text`: 새 재생목록 이름.
    pub const CREATE_PLAYLIST: ActionId = ActionId("create-playlist");
    /// `Text`: 지울 재생목록 이름.
    pub const DELETE_PLAYLIST: ActionId = ActionId("delete-playlist");
    /// `Text`: `{"playlist","name"}` — 끝에 더한다(이미 있으면 그대로).
    pub const ADD_TO_PLAYLIST: ActionId = ActionId("add-to-playlist");
    /// `Text`: `{"playlist","name"}`.
    pub const REMOVE_FROM_PLAYLIST: ActionId = ActionId("remove-from-playlist");
    /// `Text`: `{"key","value"}` — `config::keys` 의 설정 하나.
    pub const SET_SETTING: ActionId = ActionId("set-setting");
    /// `Empty`: 백그라운드 서버 상태 파일을 다시 읽는다. 바뀐 게 없으면 효과가 없다(주기 호출용).
    pub const REFRESH_STATUS: ActionId = ActionId("refresh-status");
    /// `Choice(tools::ToolCommand::CHOICES)`: 영상 생성 도구.
    pub const RUN_TOOL: ActionId = ActionId("run-tool");

    pub const ALL: [ActionId; 17] = [
        REFRESH,
        SET_SOURCE,
        SELECT_VIDEO,
        SELECT_LIBRARY,
        SEARCH,
        PLAYBACK_ENDED,
        RENAME_VIDEO,
        MOVE_VIDEO,
        DELETE_VIDEO,
        CREATE_FOLDER,
        CREATE_PLAYLIST,
        DELETE_PLAYLIST,
        ADD_TO_PLAYLIST,
        REMOVE_FROM_PLAYLIST,
        SET_SETTING,
        REFRESH_STATUS,
        RUN_TOOL,
    ];
}

pub const SOURCES: &[&str] = &["local", "remote"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    #[default]
    Local,
    Remote,
}

impl Source {
    pub fn choice(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Remote => "remote",
        }
    }
}

/// 설정 화면의 영상 생성 도구 영역.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolsState {
    pub skill_dir: Option<PathBuf>,
    /// 마지막 도구 실행 결과(여러 줄).
    pub output: Option<String>,
    pub busy: bool,
}

/// `main`·`settings` 표면의 상태.
#[derive(Clone, Debug, Default)]
pub struct VideoPlayerState {
    pub source: Source,
    pub settings: PieceSettings,
    pub videos: Vec<VideoEntry>,
    pub folders: Vec<String>,
    pub playlists: Vec<Playlist>,
    /// 선택한 재생목록. `None` 이면 전체 영상.
    pub library: Option<String>,
    pub search: String,
    /// 재생 중인 영상 이름.
    pub current: Option<String>,
    pub loading: bool,
    pub error: Option<String>,
    /// 성공한 작업의 짧은 안내.
    pub notice: Option<String>,
    /// 백그라운드 서버 상태. `None` 이면 상태 파일이 없거나 오래됨(서버가 돌지 않음).
    pub server: Option<ServerStatus>,
    pub tools: ToolsState,
}

impl VideoPlayerState {
    pub fn local_available(&self) -> bool {
        self.settings.folder.is_some()
    }

    pub fn remote_available(&self) -> bool {
        self.settings.remote_server.is_some()
    }

    /// 사이드바에 보일 영상: 선택한 재생목록 순서(없으면 전체), 검색어로 거른다.
    pub fn visible(&self) -> Vec<&VideoEntry> {
        let query = self.search.trim().to_lowercase();
        let matches =
            |video: &&VideoEntry| query.is_empty() || video.name.to_lowercase().contains(&query);
        match self.library.as_ref().and_then(|name| self.playlist(name)) {
            Some(playlist) => playlist
                .items
                .iter()
                .filter_map(|item| self.videos.iter().find(|video| &video.name == item))
                .filter(matches)
                .collect(),
            None => self.videos.iter().filter(matches).collect(),
        }
    }

    pub fn playlist(&self, name: &str) -> Option<&Playlist> {
        self.playlists.iter().find(|playlist| playlist.name == name)
    }

    pub fn current_video(&self) -> Option<&VideoEntry> {
        let current = self.current.as_ref()?;
        self.videos.iter().find(|video| &video.name == current)
    }
}

pub struct VideoPlayerFactory {
    root: PathBuf,
    platform: Arc<dyn Platform>,
}

impl VideoPlayerFactory {
    /// `root` 는 보드가 준 피스 데이터 폴더다. 기능 데이터는 `root/data`, 도구는 `root/skills`.
    pub fn new(root: impl Into<PathBuf>, platform: Arc<dyn Platform>) -> Self {
        Self {
            root: root.into(),
            platform,
        }
    }
}

impl ModuleFactory for VideoPlayerFactory {
    fn descriptor(&self) -> ModuleDescriptor {
        let action = |id, title, input| ActionSpec {
            id,
            title,
            trigger: Trigger::Invoke,
            input,
            needs: Vec::new(),
            views: vec![SURFACE_MAIN, SURFACE_SETTINGS],
        };
        use PayloadKind::{Choice, Empty, Text};
        ModuleDescriptor {
            id: MODULE_ID,
            title: TITLE,
            menu_entry: Some(ModuleMenuSpec {
                surface: SURFACE_MAIN,
            }),
            // 보드 스위치로 그리는 설정만 둔다. 나머지는 설정 화면(`settings_view`)이 그린다.
            settings: vec![SettingSpec {
                key: keys::AUTOPLAY_NEXT,
                title: "다음 영상 자동 재생",
                kind: SettingKind::Toggle { default: true },
            }],
            actions: vec![
                action(actions::REFRESH, "새로 고침", Empty),
                action(actions::SET_SOURCE, "소스 선택", Choice(SOURCES)),
                action(actions::SELECT_VIDEO, "영상 선택", Text),
                action(actions::SELECT_LIBRARY, "재생목록 선택", Text),
                action(actions::SEARCH, "검색", Text),
                action(actions::PLAYBACK_ENDED, "재생 끝남", Empty),
                action(actions::RENAME_VIDEO, "이름 변경", Text),
                action(actions::MOVE_VIDEO, "폴더 이동", Text),
                action(actions::DELETE_VIDEO, "삭제", Text),
                action(actions::CREATE_FOLDER, "새 폴더", Text),
                action(actions::CREATE_PLAYLIST, "새 재생목록", Text),
                action(actions::DELETE_PLAYLIST, "재생목록 삭제", Text),
                action(actions::ADD_TO_PLAYLIST, "재생목록에 추가", Text),
                action(actions::REMOVE_FROM_PLAYLIST, "재생목록에서 빼기", Text),
                action(actions::SET_SETTING, "설정 저장", Text),
                action(actions::REFRESH_STATUS, "상태 확인", Empty),
                action(
                    actions::RUN_TOOL,
                    "영상 생성 도구",
                    Choice(ToolCommand::CHOICES),
                ),
            ],
            bindings: Vec::new(),
            surfaces: vec![
                SurfaceSpec {
                    id: SURFACE_MAIN,
                    title: TITLE,
                    kind: SurfaceKind::Content,
                    state_type: TypeId::of::<VideoPlayerState>(),
                },
                SurfaceSpec {
                    id: SURFACE_SETTINGS,
                    title: "Video Player 설정",
                    kind: SurfaceKind::Panel,
                    state_type: TypeId::of::<VideoPlayerState>(),
                },
            ],
        }
    }

    fn create(&self) -> Result<Box<dyn Module>, ModuleError> {
        Ok(Box::new(VideoPlayerModule {
            root: self.root.clone(),
            platform: self.platform.clone(),
            settings: None,
            results: None,
            state: VideoPlayerState::default(),
            next_request: 1,
            pending_library: None,
            pending_tool: None,
        }))
    }
}

/// 작업 스레드가 돌려주는 값.
enum Outcome {
    Library {
        videos: Vec<VideoEntry>,
        library: Library,
        /// 이름이 바뀐 영상(`(이전, 이후)`). 재생 중이면 선택을 따라간다.
        renamed: Option<(String, String)>,
        notice: Option<String>,
    },
    Tool(Result<String, String>),
}

/// 소스별 접근점. 작업 스레드로 넘긴다.
#[derive(Clone)]
enum Target {
    Local { folder: PathBuf, data: PathBuf },
    Remote { server: String },
}

enum Job {
    Load,
    Rename(RenameRequest),
    Move(MoveRequest),
    Delete(String),
    CreateFolder(String),
    SavePlaylists(Vec<Playlist>, String),
}

pub struct VideoPlayerModule {
    root: PathBuf,
    platform: Arc<dyn Platform>,
    settings: Option<Rc<dyn Settings>>,
    results: Option<Arc<dyn ResultSink>>,
    state: VideoPlayerState,
    next_request: u64,
    pending_library: Option<RequestId>,
    pending_tool: Option<RequestId>,
}

#[derive(Deserialize)]
struct SettingChange {
    key: String,
    value: String,
}

#[derive(Deserialize)]
struct PlaylistItem {
    playlist: String,
    name: String,
}

fn invalidate() -> Effects {
    Ok(vec![
        HostEffect::Invalidate(SURFACE_MAIN),
        HostEffect::Invalidate(SURFACE_SETTINGS),
    ])
}

fn text(payload: &Payload) -> Result<&str, ModuleError> {
    match payload {
        Payload::Text(text) => Ok(text),
        _ => Err("문자열 인자가 필요함".to_string()),
    }
}

fn json<T: for<'a> Deserialize<'a>>(payload: &Payload) -> Result<T, ModuleError> {
    serde_json::from_str(text(payload)?).map_err(|e| format!("인자 형식이 다름: {e}"))
}

fn choice(payload: &Payload) -> Result<&'static str, ModuleError> {
    match payload {
        Payload::Choice(choice) => Ok(choice),
        _ => Err("선택 인자가 필요함".to_string()),
    }
}

impl Target {
    fn run(&self, platform: &dyn Platform, job: Job) -> Result<Outcome, String> {
        match self {
            Target::Local { folder, data } => {
                let mut renamed = None;
                let notice = match job {
                    Job::Load => None,
                    Job::Rename(request) => {
                        let new =
                            library::rename_video(folder, data, &request.name, &request.new_name)?;
                        renamed = Some((request.name, new.clone()));
                        Some(format!("이름을 바꿨습니다: {new}"))
                    }
                    Job::Move(request) => {
                        let new =
                            library::move_video(folder, data, &request.name, &request.folder)?;
                        renamed = Some((request.name, new.clone()));
                        Some(format!("옮겼습니다: {new}"))
                    }
                    Job::Delete(name) => {
                        library::delete_video(folder, data, &name, &|path| platform.trash(path))?;
                        Some(format!("휴지통으로 옮겼습니다: {name}"))
                    }
                    Job::CreateFolder(name) => {
                        library::create_folder(folder, &name)?;
                        Some(format!("폴더를 만들었습니다: {name}"))
                    }
                    Job::SavePlaylists(playlists, message) => {
                        library::save_playlists(data, &playlists)?;
                        Some(message)
                    }
                };
                let (scan, library) = library::load_library(folder, data)?;
                Ok(Outcome::Library {
                    videos: scan.videos,
                    library,
                    renamed,
                    notice,
                })
            }
            Target::Remote { server } => {
                let mut renamed = None;
                let (method, path, body, notice) = match job {
                    Job::Load => ("GET", API_LIBRARY, None, None),
                    Job::Rename(request) => {
                        let body = serde_json::to_vec(&request);
                        let message = format!("이름을 바꿨습니다: {}", request.new_name);
                        renamed = Some(request);
                        ("POST", API_RENAME, Some(body), Some(message))
                    }
                    Job::Move(request) => {
                        let body = serde_json::to_vec(&request);
                        let folder = request.folder.trim_matches('/');
                        let file = request.name.rsplit('/').next().unwrap_or(&request.name);
                        let new = if folder.is_empty() {
                            file.to_string()
                        } else {
                            format!("{folder}/{file}")
                        };
                        let message = format!("옮겼습니다: {new}");
                        renamed = Some(RenameRequest {
                            name: request.name,
                            new_name: new,
                        });
                        ("POST", API_MOVE, Some(body), Some(message))
                    }
                    Job::Delete(name) => {
                        let message = format!("휴지통으로 옮겼습니다: {name}");
                        let body = serde_json::to_vec(&NameRequest { name });
                        ("POST", API_DELETE, Some(body), Some(message))
                    }
                    Job::CreateFolder(folder) => {
                        let message = format!("폴더를 만들었습니다: {folder}");
                        let body = serde_json::to_vec(&FolderRequest { folder });
                        ("POST", API_FOLDERS, Some(body), Some(message))
                    }
                    Job::SavePlaylists(playlists, message) => {
                        let body = serde_json::to_vec(&PlaylistsRequest { playlists });
                        ("PUT", API_PLAYLISTS, Some(body), Some(message))
                    }
                };
                let body = body.transpose().map_err(|e| e.to_string())?;
                let bytes =
                    platform.request(method, &protocol::api_url(server, path), body.as_deref())?;
                let library: Library = serde_json::from_slice(&bytes)
                    .map_err(|e| format!("서버 응답 형식이 다름: {e}"))?;
                let videos: Vec<VideoEntry> = library
                    .videos
                    .iter()
                    .map(|video| VideoEntry {
                        name: video.name.clone(),
                        location: VideoLocation::Url(protocol::video_url(server, &video.name)),
                        size: video.size,
                        modified: video.modified,
                        timeline: video.timeline.clone(),
                        script: video.script.clone(),
                    })
                    .collect();
                // 서버가 확장자를 붙였을 수 있다: 같은 폴더에서 새 이름으로 시작하는 항목을 찾는다.
                let renamed = renamed.and_then(|request| {
                    let folder = request.name.rsplit_once('/').map_or("", |(f, _)| f);
                    let wanted = if request.new_name.contains('/') || folder.is_empty() {
                        request.new_name.clone()
                    } else {
                        format!("{folder}/{}", request.new_name)
                    };
                    videos
                        .iter()
                        .find(|v| v.name == wanted || v.name.starts_with(&format!("{wanted}.")))
                        .map(|v| (request.name, v.name.clone()))
                });
                Ok(Outcome::Library {
                    videos,
                    library,
                    renamed,
                    notice,
                })
            }
        }
    }
}

impl VideoPlayerModule {
    fn data_dir(&self) -> PathBuf {
        self.root.join("data")
    }

    fn reload_settings(&mut self) {
        if let Some(settings) = &self.settings {
            self.state.settings = PieceSettings::read(settings.as_ref());
        }
        // 쓸 수 없는 소스를 고르고 있으면 쓸 수 있는 쪽으로 옮긴다.
        self.state.source = match self.state.source {
            Source::Remote if !self.state.remote_available() => Source::Local,
            Source::Local if !self.state.local_available() && self.state.remote_available() => {
                Source::Remote
            }
            source => source,
        };
    }

    fn target(&self) -> Option<Target> {
        match self.state.source {
            Source::Local => self
                .state
                .settings
                .folder
                .clone()
                .map(|folder| Target::Local {
                    folder,
                    data: self.data_dir(),
                }),
            Source::Remote => self
                .state
                .settings
                .remote_server
                .clone()
                .map(|server| Target::Remote { server }),
        }
    }

    fn request_id(&mut self) -> RequestId {
        let request = RequestId(self.next_request);
        self.next_request += 1;
        request
    }

    fn spawn(
        &self,
        request: RequestId,
        work: impl FnOnce() -> Outcome + Send + 'static,
    ) -> Result<(), ModuleError> {
        let sink = self.results.clone().ok_or("모듈이 시작되지 않음")?;
        thread::Builder::new()
            .name("video-player-work".into())
            .spawn(move || {
                let outcome = work();
                let _ = sink.post(
                    request,
                    Ok(WorkValue::Data(Box::new(outcome) as Box<dyn Any + Send>)),
                );
            })
            .map(|_| ())
            .map_err(|e| format!("작업을 시작할 수 없음: {e}"))
    }

    /// 목록 작업을 시작한다. 마지막 요청의 결과만 반영한다.
    fn library_job(&mut self, job: Job) -> Effects {
        let Some(target) = self.target() else {
            self.pending_library = None;
            self.state.videos.clear();
            self.state.folders.clear();
            self.state.playlists.clear();
            self.state.loading = false;
            return match job {
                Job::Load => invalidate(),
                _ => Err("설정에서 영상 폴더나 원격 서버를 먼저 지정하세요".to_string()),
            };
        };
        let request = self.request_id();
        self.pending_library = Some(request);
        self.state.loading = true;
        self.state.error = None;
        self.state.notice = None;
        let platform = self.platform.clone();
        self.spawn(request, move || {
            target
                .run(platform.as_ref(), job)
                .unwrap_or_else(|error| Outcome::Tool(Err(error)))
        })?;
        invalidate()
    }

    fn select_source(&mut self, source: Source) -> Effects {
        let available = match source {
            Source::Local => self.state.local_available(),
            Source::Remote => self.state.remote_available(),
        };
        if !available {
            return Err(match source {
                Source::Local => "설정에서 영상 폴더를 지정하세요",
                Source::Remote => "설정에서 원격 서버 주소를 지정하세요",
            }
            .to_string());
        }
        if self.state.source != source {
            self.state.source = source;
            self.state.current = None;
            self.state.library = None;
            let _ = fs::create_dir_all(self.data_dir());
            let _ = fs::write(self.data_dir().join(SOURCE_FILE), source.choice());
        }
        self.library_job(Job::Load)
    }

    fn read_status(&self) -> Option<ServerStatus> {
        let text = fs::read_to_string(self.data_dir().join(STATUS_FILE)).ok()?;
        let status: ServerStatus = serde_json::from_str(&text).ok()?;
        (protocol::unix_now().saturating_sub(status.updated_at) <= STATUS_STALE_SECONDS)
            .then_some(status)
    }

    fn run_tool(&mut self, command: ToolCommand) -> Effects {
        let request = self.request_id();
        self.pending_tool = Some(request);
        self.state.tools.busy = true;
        let root = self.root.clone();
        self.spawn(request, move || Outcome::Tool(tools::run(&root, command)))?;
        invalidate()
    }

    fn set_setting(&mut self, change: SettingChange) -> Effects {
        let settings = self.settings.clone().ok_or("모듈이 시작되지 않음")?;
        PieceSettings::write(settings.as_ref(), &change.key, &change.value)?;
        let sources = |state: &VideoPlayerState| {
            (
                state.settings.folder.clone(),
                state.settings.remote_server.clone(),
            )
        };
        let before = sources(&self.state);
        self.reload_settings();
        if before != sources(&self.state) {
            self.state.current = None;
            self.state.library = None;
            return self.library_job(Job::Load);
        }
        invalidate()
    }

    fn update_playlist(
        &mut self,
        name: &str,
        edit: impl FnOnce(&mut Playlist) -> String,
    ) -> Effects {
        let mut playlists = self.state.playlists.clone();
        let playlist = playlists
            .iter_mut()
            .find(|playlist| playlist.name == name)
            .ok_or_else(|| format!("재생목록이 없음: {name}"))?;
        let message = edit(playlist);
        self.library_job(Job::SavePlaylists(playlists, message))
    }
}

impl Module for VideoPlayerModule {
    fn start(&mut self, cx: ModuleContext) -> Effects {
        self.settings = Some(cx.settings);
        self.results = Some(cx.results);
        self.state.source = match fs::read_to_string(self.data_dir().join(SOURCE_FILE)).as_deref() {
            Ok("remote") => Source::Remote,
            _ => Source::Local,
        };
        self.reload_settings();
        self.state.server = self.read_status();
        match tools::install_skill(&self.root) {
            Ok(dir) => self.state.tools.skill_dir = Some(dir),
            Err(error) => self.state.tools.output = Some(error),
        }
        self.library_job(Job::Load)
    }

    fn handle_action(&mut self, event: ActionEvent) -> Effects {
        if !matches!(event.phase, Phase::Invoke) {
            return Err("Invoke 만 받음".to_string());
        }
        let Command { action, payload } = &event.command;
        let action = *action;
        if action == actions::REFRESH {
            self.reload_settings();
            self.state.server = self.read_status();
            self.library_job(Job::Load)
        } else if action == actions::SET_SOURCE {
            match choice(payload)? {
                "remote" => self.select_source(Source::Remote),
                _ => self.select_source(Source::Local),
            }
        } else if action == actions::SELECT_VIDEO {
            let name = text(payload)?;
            if !self.state.videos.iter().any(|video| video.name == name) {
                return Err(format!("목록에 없는 영상: {name}"));
            }
            self.state.current = Some(name.to_string());
            invalidate()
        } else if action == actions::SELECT_LIBRARY {
            let name = text(payload)?;
            self.state.library = if name.is_empty() {
                None
            } else {
                self.state
                    .playlist(name)
                    .ok_or_else(|| format!("재생목록이 없음: {name}"))?;
                Some(name.to_string())
            };
            invalidate()
        } else if action == actions::SEARCH {
            self.state.search = text(payload)?.to_string();
            invalidate()
        } else if action == actions::PLAYBACK_ENDED {
            if !self.state.settings.autoplay_next {
                return Ok(Vec::new());
            }
            let visible = self.state.visible();
            let next = self
                .state
                .current
                .as_ref()
                .and_then(|current| visible.iter().position(|video| &video.name == current))
                .and_then(|index| visible.get(index + 1))
                .map(|video| video.name.clone());
            match next {
                Some(next) => {
                    self.state.current = Some(next);
                    invalidate()
                }
                None => Ok(Vec::new()),
            }
        } else if action == actions::RENAME_VIDEO {
            self.library_job(Job::Rename(json(payload)?))
        } else if action == actions::MOVE_VIDEO {
            self.library_job(Job::Move(json(payload)?))
        } else if action == actions::DELETE_VIDEO {
            let name = text(payload)?.to_string();
            if self.state.current.as_deref() == Some(name.as_str()) {
                self.state.current = None;
            }
            self.library_job(Job::Delete(name))
        } else if action == actions::CREATE_FOLDER {
            self.library_job(Job::CreateFolder(text(payload)?.trim().to_string()))
        } else if action == actions::CREATE_PLAYLIST {
            let name = text(payload)?.trim().to_string();
            if name.is_empty() {
                return Err("재생목록 이름이 비어 있음".to_string());
            }
            let mut playlists = self.state.playlists.clone();
            playlists.push(Playlist {
                name: name.clone(),
                items: Vec::new(),
            });
            let message = format!("재생목록을 만들었습니다: {name}");
            self.library_job(Job::SavePlaylists(playlists, message))
        } else if action == actions::DELETE_PLAYLIST {
            let name = text(payload)?.to_string();
            let mut playlists = self.state.playlists.clone();
            let before = playlists.len();
            playlists.retain(|playlist| playlist.name != name);
            if playlists.len() == before {
                return Err(format!("재생목록이 없음: {name}"));
            }
            if self.state.library.as_deref() == Some(name.as_str()) {
                self.state.library = None;
            }
            let message = format!("재생목록을 지웠습니다: {name}");
            self.library_job(Job::SavePlaylists(playlists, message))
        } else if action == actions::ADD_TO_PLAYLIST {
            let item: PlaylistItem = json(payload)?;
            if !self
                .state
                .videos
                .iter()
                .any(|video| video.name == item.name)
            {
                return Err(format!("목록에 없는 영상: {}", item.name));
            }
            self.update_playlist(&item.playlist, |playlist| {
                if !playlist.items.contains(&item.name) {
                    playlist.items.push(item.name.clone());
                }
                format!("{} 에 추가했습니다", playlist.name)
            })
        } else if action == actions::REMOVE_FROM_PLAYLIST {
            let item: PlaylistItem = json(payload)?;
            self.update_playlist(&item.playlist, |playlist| {
                playlist.items.retain(|name| name != &item.name);
                format!("{} 에서 뺐습니다", playlist.name)
            })
        } else if action == actions::SET_SETTING {
            self.set_setting(json(payload)?)
        } else if action == actions::REFRESH_STATUS {
            let status = self.read_status();
            if status == self.state.server {
                return Ok(Vec::new());
            }
            self.state.server = status;
            invalidate()
        } else if action == actions::RUN_TOOL {
            let command = ToolCommand::from_choice(choice(payload)?).ok_or("알 수 없는 도구")?;
            self.run_tool(command)
        } else {
            Err(format!("알 수 없는 명령 `{}`", action.0))
        }
    }

    fn handle_result(&mut self, result: WorkResult) -> Effects {
        let request = Some(result.request);
        let is_library = request == self.pending_library;
        let is_tool = request == self.pending_tool;
        if !is_library && !is_tool {
            return Ok(Vec::new());
        }
        let outcome = match result.outcome {
            Ok(WorkValue::Data(data)) => data.downcast::<Outcome>().map(|outcome| *outcome).ok(),
            _ => None,
        };
        if is_tool {
            self.pending_tool = None;
            self.state.tools.busy = false;
            self.state.tools.output = Some(match outcome {
                Some(Outcome::Tool(Ok(text))) => text,
                Some(Outcome::Tool(Err(error))) => format!("실패: {error}"),
                _ => "도구 결과 형식이 다름".to_string(),
            });
            return invalidate();
        }
        self.pending_library = None;
        self.state.loading = false;
        match outcome {
            Some(Outcome::Library {
                videos,
                library,
                renamed,
                notice,
            }) => {
                if let Some((old, new)) = renamed
                    && self.state.current.as_deref() == Some(old.as_str())
                {
                    self.state.current = Some(new);
                }
                self.state.videos = videos;
                self.state.folders = library.folders;
                self.state.playlists = library.playlists;
                if let Some(name) = &self.state.library
                    && self.state.playlist(name).is_none()
                {
                    self.state.library = None;
                }
                if self.state.current_video().is_none() {
                    self.state.current = None;
                }
                self.state.error = None;
                self.state.notice = notice;
            }
            // 작업이 실패해도 이전 목록은 유지한다(잘못된 이름 변경 등).
            Some(Outcome::Tool(Err(error))) => self.state.error = Some(error),
            _ => self.state.error = Some("작업 결과 형식이 다름".to_string()),
        }
        invalidate()
    }

    fn view_state(&self, surface: SurfaceId) -> Result<&ViewState, ModuleError> {
        if surface == SURFACE_MAIN || surface == SURFACE_SETTINGS {
            Ok(&self.state)
        } else {
            Err(format!("알 수 없는 표면 `{}`", surface.0))
        }
    }

    fn stop(&mut self) -> Result<(), ModuleError> {
        // 진행 중인 작업의 결과는 셸이 통로를 닫아 버린다. 늦게 와도 반영하지 않는다.
        self.pending_library = None;
        self.pending_tool = None;
        self.state.loading = false;
        self.state.tools.busy = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
