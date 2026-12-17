//! `ModuleFactory` / `Module` 구현. 화면(`main`)과 설정 화면(`settings`) 두 표면이 같은 상태를 본다.
//!
//! 소스는 둘이다. **이 Mac**: 설정한 영상 폴더를 직접 다룬다. **원격 서버**: 다른 Mac 의 공유 서버
//! (`tailscale serve` HTTPS 주소)에 같은 작업을 HTTP 로 요청한다. 느린 일(폴더 훑기, 요청, 휴지통, 스크립트)은
//! 모두 작업 스레드에서 하고 결과 통로로 돌려받는다.

use crate::{
    config::{PieceSettings, keys},
    library::{self, VideoEntry, VideoLocation, scoped_key},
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

/// 목록의 한 묶음: 이 Mac 의 영상 폴더, 또는 원격 서버 하나.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LibraryGroup {
    /// 원격 서버 주소. 이 Mac 의 폴더면 `None`.
    pub server: Option<String>,
    /// 화면에 보일 이름(`protocol::server_label`, 이 Mac 은 "이 Mac").
    pub label: String,
    pub videos: Vec<VideoEntry>,
    /// 빈 폴더를 포함한 하위 폴더(상대 경로).
    pub folders: Vec<String>,
    pub playlists: Vec<Playlist>,
    /// 마지막으로 불러오지 못한 이유. 있으면 `videos` 는 비어 있다.
    pub error: Option<String>,
    pub loading: bool,
}

impl LibraryGroup {
    /// 이 묶음의 항목(영상·재생목록·폴더) 이름을 명령에 쓰는 키로 바꾼다.
    pub fn key(&self, name: &str) -> String {
        scoped_key(self.server.as_deref(), name)
    }
}

/// `main`·`settings` 표면의 상태.
#[derive(Clone, Debug, Default)]
pub struct VideoPlayerState {
    pub source: Source,
    pub settings: PieceSettings,
    /// 소스의 묶음들. 이 Mac 이면 하나, 원격이면 설정한 서버마다 하나(설정 순서).
    pub groups: Vec<LibraryGroup>,
    /// 모든 묶음의 영상을 묶음 순서대로 이은 것.
    pub videos: Vec<VideoEntry>,
    /// 선택한 재생목록의 키(`LibraryGroup::key`). `None` 이면 전체 영상.
    pub library: Option<String>,
    pub search: String,
    /// 재생 중인 영상의 키(`VideoEntry::key`).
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
        !self.settings.remote_servers.is_empty()
    }

    /// 사이드바에 보일 영상: 선택한 재생목록 순서(없으면 전체), 검색어로 거른다.
    /// 검색어는 이름·폴더 경로와 서버 이름에 맞춘다.
    pub fn visible(&self) -> Vec<&VideoEntry> {
        let query = self.search.trim().to_lowercase();
        let label = |video: &VideoEntry| {
            self.groups
                .iter()
                .find(|group| group.server == video.server)
                .map(|group| group.label.to_lowercase())
                .unwrap_or_default()
        };
        let matches = |video: &&VideoEntry| {
            query.is_empty()
                || video.name.to_lowercase().contains(&query)
                || (video.server.is_some() && label(video).contains(&query))
        };
        match self.library.as_ref().and_then(|key| self.playlist(key)) {
            Some((group, playlist)) => playlist
                .items
                .iter()
                .filter_map(|item| group.videos.iter().find(|video| &video.name == item))
                .filter(matches)
                .collect(),
            None => self.videos.iter().filter(matches).collect(),
        }
    }

    /// 키로 재생목록과 그 묶음을 찾는다.
    pub fn playlist(&self, key: &str) -> Option<(&LibraryGroup, &Playlist)> {
        self.groups.iter().find_map(|group| {
            group
                .playlists
                .iter()
                .find(|playlist| group.key(&playlist.name) == key)
                .map(|playlist| (group, playlist))
        })
    }

    pub fn group(&self, server: Option<&str>) -> Option<&LibraryGroup> {
        self.groups
            .iter()
            .find(|group| group.server.as_deref() == server)
    }

    pub fn video(&self, key: &str) -> Option<&VideoEntry> {
        self.videos.iter().find(|video| video.key() == key)
    }

    pub fn current_video(&self) -> Option<&VideoEntry> {
        self.video(self.current.as_ref()?)
    }

    /// 원격 서버 중 불러오지 못한 것의 수.
    pub fn failed_groups(&self) -> usize {
        self.groups
            .iter()
            .filter(|group| group.error.is_some())
            .count()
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

/// 묶음 하나의 목록 결과: 영상(서버가 붙은)과 라이브러리.
type Loaded = Result<(Vec<VideoEntry>, Library), String>;

/// 작업 스레드가 돌려주는 값.
enum Outcome {
    Library {
        /// 묶음마다(`server`) 결과. `full` 이면 모든 묶음, 아니면 바꾼 묶음 하나다.
        results: Vec<(Option<String>, Loaded)>,
        full: bool,
        /// 이름이 바뀐 영상의 키(`(이전, 이후)`). 재생 중이면 선택을 따라간다.
        renamed: Option<(String, String)>,
        notice: Option<String>,
    },
    /// 바꾸는 작업이 실패했다. 목록은 그대로 둔다.
    Failed(String),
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

/// `Target::run` 의 성공 값: 영상, 라이브러리, 이름이 바뀐 영상(상대 이름), 안내.
struct Ran {
    videos: Vec<VideoEntry>,
    library: Library,
    renamed: Option<(String, String)>,
    notice: Option<String>,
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
    /// 재생목록 키.
    playlist: String,
    /// 영상 키.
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
    fn server(&self) -> Option<String> {
        match self {
            Target::Local { .. } => None,
            Target::Remote { server } => Some(server.clone()),
        }
    }

    fn run(&self, platform: &dyn Platform, job: Job) -> Result<Ran, String> {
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
                Ok(Ran {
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
                        server: Some(server.clone()),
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
                Ok(Ran {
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

    /// 지금 소스의 묶음들(설정 순서).
    fn targets(&self) -> Vec<Target> {
        match self.state.source {
            Source::Local => self
                .state
                .settings
                .folder
                .clone()
                .map(|folder| Target::Local {
                    folder,
                    data: self.data_dir(),
                })
                .into_iter()
                .collect(),
            Source::Remote => self
                .state
                .settings
                .remote_servers
                .iter()
                .map(|server| Target::Remote {
                    server: server.clone(),
                })
                .collect(),
        }
    }

    fn label(&self, server: Option<&str>) -> String {
        match server {
            Some(server) => protocol::server_label(server, &self.state.settings.remote_servers),
            None => "이 Mac".to_string(),
        }
    }

    /// 키(`scoped_key`)를 `(서버, 이름)` 으로 나눈다. 원격 서버가 하나뿐이면 서버 없는 이름도 그 서버로 본다.
    fn resolve<'a>(&self, key: &'a str) -> Result<(Option<String>, &'a str), String> {
        if self.state.source == Source::Local {
            return Ok((None, key));
        }
        let servers = &self.state.settings.remote_servers;
        for server in servers {
            if let Some(name) = key
                .strip_prefix(server.as_str())
                .and_then(|rest| rest.strip_prefix('#'))
            {
                return Ok((Some(server.clone()), name));
            }
        }
        match servers.as_slice() {
            [server] => Ok((Some(server.clone()), key)),
            _ => Err(format!("어느 서버의 항목인지 알 수 없음: {key}")),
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

    fn begin(&mut self) -> RequestId {
        let request = self.request_id();
        self.pending_library = Some(request);
        self.state.loading = true;
        self.state.error = None;
        self.state.notice = None;
        request
    }

    /// 모든 묶음의 목록을 다시 읽는다. 원격 서버는 동시에 묻고, 한 서버가 실패해도 나머지는 보인다.
    /// 마지막 요청의 결과만 반영한다.
    fn load(&mut self) -> Effects {
        let targets = self.targets();
        // 설정한 순서대로 묶음을 맞춘다. 이미 읽은 목록은 결과가 올 때까지 그대로 보인다.
        let groups = targets
            .iter()
            .map(|target| {
                let server = target.server();
                let mut group = self
                    .state
                    .group(server.as_deref())
                    .cloned()
                    .unwrap_or_else(|| LibraryGroup {
                        label: self.label(server.as_deref()),
                        server,
                        ..LibraryGroup::default()
                    });
                group.loading = true;
                group
            })
            .collect();
        self.state.groups = groups;
        self.rebuild_videos();
        if targets.is_empty() {
            self.pending_library = None;
            self.state.loading = false;
            self.state.current = None;
            self.state.library = None;
            return invalidate();
        }
        let request = self.begin();
        let platform = self.platform.clone();
        self.spawn(request, move || {
            let results = thread::scope(|scope| {
                let handles: Vec<_> = targets
                    .iter()
                    .map(|target| scope.spawn(|| target.run(platform.as_ref(), Job::Load)))
                    .collect();
                targets
                    .iter()
                    .zip(handles)
                    .map(|(target, handle)| {
                        let ran = handle
                            .join()
                            .unwrap_or_else(|_| Err("목록 작업이 중단됨".to_string()))
                            .map(|ran| (ran.videos, ran.library));
                        (target.server(), ran)
                    })
                    .collect()
            });
            Outcome::Library {
                results,
                full: true,
                renamed: None,
                notice: None,
            }
        })?;
        invalidate()
    }

    /// 묶음 하나(`server`)를 바꾸는 작업. 성공하면 그 묶음만 새 목록으로 바꾼다.
    fn change(&mut self, server: Option<String>, job: Job) -> Effects {
        let target = self
            .targets()
            .into_iter()
            .find(|target| target.server() == server)
            .ok_or("설정에서 영상 폴더나 원격 서버를 먼저 지정하세요")?;
        let request = self.begin();
        if let Some(group) = self
            .state
            .groups
            .iter_mut()
            .find(|group| group.server == server)
        {
            group.loading = true;
        }
        let platform = self.platform.clone();
        self.spawn(request, move || match target.run(platform.as_ref(), job) {
            Ok(ran) => {
                let key = |name: &str| scoped_key(server.as_deref(), name);
                Outcome::Library {
                    renamed: ran.renamed.map(|(old, new)| (key(&old), key(&new))),
                    results: vec![(server, Ok((ran.videos, ran.library)))],
                    full: false,
                    notice: ran.notice,
                }
            }
            Err(error) => Outcome::Failed(error),
        })?;
        invalidate()
    }

    fn rebuild_videos(&mut self) {
        self.state.videos = self
            .state
            .groups
            .iter()
            .flat_map(|group| group.videos.iter().cloned())
            .collect();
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
            self.state.groups.clear();
            let _ = fs::create_dir_all(self.data_dir());
            let _ = fs::write(self.data_dir().join(SOURCE_FILE), source.choice());
        }
        self.load()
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
                state.source,
                state.settings.folder.clone(),
                state.settings.remote_servers.clone(),
            )
        };
        let before = sources(&self.state);
        self.reload_settings();
        if before != sources(&self.state) {
            self.state.current = None;
            self.state.library = None;
            if before.0 != self.state.source {
                self.state.groups.clear();
            }
            return self.load();
        }
        invalidate()
    }

    /// 재생목록 하나(키)를 고쳐 그 묶음의 재생목록 전체를 저장한다.
    fn update_playlist(
        &mut self,
        key: &str,
        edit: impl FnOnce(&LibraryGroup, &mut Playlist) -> Result<String, String>,
    ) -> Effects {
        let (group, playlist) = self
            .state
            .playlist(key)
            .ok_or_else(|| format!("재생목록이 없음: {key}"))?;
        let mut playlists = group.playlists.clone();
        let index = group
            .playlists
            .iter()
            .position(|p| p.name == playlist.name)
            .unwrap_or_default();
        let message = edit(group, &mut playlists[index])?;
        let server = group.server.clone();
        self.change(server, Job::SavePlaylists(playlists, message))
    }

    /// 키로 가리킨 묶음의 재생목록 목록(없으면 빈 목록)과 그 서버.
    fn group_playlists(&self, server: &Option<String>) -> Result<Vec<Playlist>, String> {
        self.state
            .group(server.as_deref())
            .map(|group| group.playlists.clone())
            .ok_or_else(|| "목록을 먼저 불러오세요".to_string())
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
        self.load()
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
            self.load()
        } else if action == actions::SET_SOURCE {
            match choice(payload)? {
                "remote" => self.select_source(Source::Remote),
                _ => self.select_source(Source::Local),
            }
        } else if action == actions::SELECT_VIDEO {
            let key = text(payload)?;
            let key = match self.state.video(key) {
                Some(video) => video.key(),
                // 서버가 하나면 서버 없는 이름도 받는다.
                None => {
                    let (server, name) = self.resolve(key)?;
                    scoped_key(server.as_deref(), name)
                }
            };
            if self.state.video(&key).is_none() {
                return Err(format!("목록에 없는 영상: {key}"));
            }
            self.state.current = Some(key);
            invalidate()
        } else if action == actions::SELECT_LIBRARY {
            let key = text(payload)?;
            self.state.library = if key.is_empty() {
                None
            } else {
                let (server, name) = self.resolve(key)?;
                let key = scoped_key(server.as_deref(), name);
                self.state
                    .playlist(&key)
                    .ok_or_else(|| format!("재생목록이 없음: {name}"))?;
                Some(key)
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
                .and_then(|current| visible.iter().position(|video| &video.key() == current))
                .and_then(|index| visible.get(index + 1))
                .map(|video| video.key());
            match next {
                Some(next) => {
                    self.state.current = Some(next);
                    invalidate()
                }
                None => Ok(Vec::new()),
            }
        } else if action == actions::RENAME_VIDEO {
            let mut request: RenameRequest = json(payload)?;
            let (server, name) = self.resolve(&request.name)?;
            request.name = name.to_string();
            self.change(server, Job::Rename(request))
        } else if action == actions::MOVE_VIDEO {
            let mut request: MoveRequest = json(payload)?;
            let (server, name) = self.resolve(&request.name)?;
            request.name = name.to_string();
            self.change(server, Job::Move(request))
        } else if action == actions::DELETE_VIDEO {
            let (server, name) = self.resolve(text(payload)?)?;
            let key = scoped_key(server.as_deref(), name);
            let name = name.to_string();
            if self.state.current.as_deref() == Some(key.as_str()) {
                self.state.current = None;
            }
            self.change(server, Job::Delete(name))
        } else if action == actions::CREATE_FOLDER {
            let (server, name) = self.resolve(text(payload)?.trim())?;
            let name = name.trim().to_string();
            self.change(server, Job::CreateFolder(name))
        } else if action == actions::CREATE_PLAYLIST {
            let (server, name) = self.resolve(text(payload)?.trim())?;
            let name = name.trim().to_string();
            if name.is_empty() {
                return Err("재생목록 이름이 비어 있음".to_string());
            }
            let mut playlists = self.group_playlists(&server)?;
            playlists.push(Playlist {
                name: name.clone(),
                items: Vec::new(),
            });
            let message = format!("재생목록을 만들었습니다: {name}");
            self.change(server, Job::SavePlaylists(playlists, message))
        } else if action == actions::DELETE_PLAYLIST {
            let (server, name) = self.resolve(text(payload)?)?;
            let key = scoped_key(server.as_deref(), name);
            let mut playlists = self.group_playlists(&server)?;
            let before = playlists.len();
            playlists.retain(|playlist| playlist.name != name);
            if playlists.len() == before {
                return Err(format!("재생목록이 없음: {name}"));
            }
            if self.state.library.as_deref() == Some(key.as_str()) {
                self.state.library = None;
            }
            let message = format!("재생목록을 지웠습니다: {name}");
            self.change(server, Job::SavePlaylists(playlists, message))
        } else if action == actions::ADD_TO_PLAYLIST || action == actions::REMOVE_FROM_PLAYLIST {
            let item: PlaylistItem = json(payload)?;
            let (server, playlist) = self.resolve(&item.playlist)?;
            let playlist = scoped_key(server.as_deref(), playlist);
            let (video_server, name) = self.resolve(&item.name)?;
            let name = name.to_string();
            if video_server != server {
                return Err("다른 서버의 영상은 이 재생목록에 넣거나 뺄 수 없음".to_string());
            }
            if action == actions::REMOVE_FROM_PLAYLIST {
                return self.update_playlist(&playlist, |_, playlist| {
                    playlist.items.retain(|item| item != &name);
                    Ok(format!("{} 에서 뺐습니다", playlist.name))
                });
            }
            self.update_playlist(&playlist, |group, playlist| {
                if !group.videos.iter().any(|video| video.name == name) {
                    return Err(format!("목록에 없는 영상: {name}"));
                }
                if !playlist.items.contains(&name) {
                    playlist.items.push(name.clone());
                }
                Ok(format!("{} 에 추가했습니다", playlist.name))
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
        for group in &mut self.state.groups {
            group.loading = false;
        }
        match outcome {
            Some(Outcome::Library {
                results,
                full,
                renamed,
                notice,
            }) => {
                let single = results.len() == 1 && full;
                let mut errors = Vec::new();
                for (server, loaded) in results {
                    let label = self.label(server.as_deref());
                    let index = match self
                        .state
                        .groups
                        .iter()
                        .position(|group| group.server == server)
                    {
                        Some(index) => index,
                        None => {
                            self.state.groups.push(LibraryGroup {
                                server,
                                ..LibraryGroup::default()
                            });
                            self.state.groups.len() - 1
                        }
                    };
                    let group = &mut self.state.groups[index];
                    group.label = label;
                    match loaded {
                        Ok((videos, library)) => {
                            group.videos = videos;
                            group.folders = library.folders;
                            group.playlists = library.playlists;
                            group.error = None;
                        }
                        // 불러오지 못한 서버는 비우고 이유를 남긴다. 다른 서버는 그대로 보인다.
                        Err(error) => {
                            group.videos.clear();
                            group.folders.clear();
                            group.playlists.clear();
                            group.error = Some(error.clone());
                            errors.push(error);
                        }
                    }
                }
                self.rebuild_videos();
                if let Some((old, new)) = renamed
                    && self.state.current.as_deref() == Some(old.as_str())
                {
                    self.state.current = Some(new);
                }
                if let Some(key) = &self.state.library
                    && self.state.playlist(key).is_none()
                {
                    self.state.library = None;
                }
                if self.state.current_video().is_none() {
                    self.state.current = None;
                }
                // 묶음이 하나면 그 오류를 화면 오류로 올린다. 여럿이면 묶음마다 보인다.
                self.state.error = if single { errors.pop() } else { None };
                self.state.notice = notice;
            }
            // 작업이 실패해도 이전 목록은 유지한다(잘못된 이름 변경 등).
            Some(Outcome::Failed(error)) => self.state.error = Some(error),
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
