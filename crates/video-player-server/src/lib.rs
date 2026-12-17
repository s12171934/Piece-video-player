//! Video Player 백그라운드 공유 서버.
//!
//! - `127.0.0.1:0` 에만 바인드한 HTTP 서버(작업 스레드 여러 개)가 `video_player::protocol` 의 API 와 영상을 제공한다.
//! - 제어 스레드가 2초마다 설정을 다시 읽어 `tailscale serve` 공유를 맞추고 `data/server.json` 을 갱신한다.
//! - `stop` 하면 이 서버가 연 `tailscale serve` 설정만 끄고 상태 파일을 지운다.

mod http;
pub mod platform;
mod tailscale;
#[cfg(test)]
mod tests;

use module_host::FileSettings;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use video_player::{
    MODULE_ID, PieceSettings, Platform, library,
    protocol::{STATUS_FILE, ServerStatus, unix_now},
};

pub use tailscale::{CLI_CANDIDATES, CLI_ENV, OWNED_FILE};

/// HTTP 작업 스레드 수. 영상 스트리밍 몇 개와 API 요청을 함께 받는다.
const WORKERS: usize = 6;
/// 작업 스레드가 멈춤 신호를 확인하는 간격.
const POLL: Duration = Duration::from_millis(200);
/// `stop` 이 작업 스레드를 기다리는 최대 시간.
const STOP_WAIT: Duration = Duration::from_secs(2);

/// `ShareServer::start_with` 의 선택 사항. 테스트가 플랫폼과 tailscale CLI 를 바꿔 끼운다.
#[derive(Clone)]
pub struct ServerOptions {
    /// 삭제(휴지통)에 쓴다.
    pub platform: Arc<dyn Platform>,
    /// tailscale CLI 경로. `None` 이면 `VIDEO_PLAYER_TAILSCALE` → 알려진 설치 위치 순서로 찾는다.
    pub tailscale_cli: Option<PathBuf>,
    /// 설정을 다시 읽고 상태 파일을 쓰는 간격.
    pub interval: Duration,
}

impl Default for ServerOptions {
    fn default() -> Self {
        Self {
            platform: Arc::new(platform::HostPlatform),
            tailscale_cli: None,
            interval: Duration::from_secs(2),
        }
    }
}

/// 백그라운드 공유 서버. `root` 는 보드가 준 피스 데이터 폴더다.
pub struct ShareServer {
    port: u16,
    stopping: Arc<AtomicBool>,
    stop_signal: Option<mpsc::Sender<()>>,
    /// HTTP 작업 스레드.
    workers: Vec<JoinHandle<()>>,
    /// 제어 스레드(멈출 때 tailscale 정리와 상태 파일 삭제를 한다).
    control: Option<JoinHandle<()>>,
}

impl ShareServer {
    /// 서버를 시작한다. 실패하면 사람이 읽을 오류.
    pub fn start(root: &Path) -> Result<Self, String> {
        Self::start_with(root, ServerOptions::default())
    }

    /// `start` 와 같고, 플랫폼·tailscale CLI·갱신 간격을 지정한다.
    pub fn start_with(root: &Path, options: ServerOptions) -> Result<Self, String> {
        let data_dir = root.join("data");
        fs::create_dir_all(&data_dir).map_err(|e| format!("데이터 폴더를 만들지 못함: {e}"))?;
        let server = tiny_http::Server::http("127.0.0.1:0")
            .map_err(|e| format!("공유 서버를 열지 못함: {e}"))?;
        let port = server
            .server_addr()
            .to_ip()
            .map(|addr| addr.port())
            .ok_or("공유 서버 주소를 알 수 없음")?;
        let server = Arc::new(server);
        let stopping = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(http::Shared {
            root: root.to_path_buf(),
            data_dir: data_dir.clone(),
            platform: options.platform.clone(),
            ops: Mutex::new(()),
            stopping: stopping.clone(),
        });

        let mut threads = Vec::with_capacity(WORKERS);
        for index in 0..WORKERS {
            let (server, shared, stop_flag) = (server.clone(), shared.clone(), stopping.clone());
            let worker = thread::Builder::new()
                .name(format!("video-player-http-{index}"))
                .spawn(move || {
                    while !stop_flag.load(Ordering::Relaxed) {
                        match server.recv_timeout(POLL) {
                            Ok(Some(request)) => http::handle(&shared, request),
                            Ok(None) => {}
                            Err(_) => thread::sleep(POLL),
                        }
                    }
                });
            match worker {
                Ok(handle) => threads.push(handle),
                Err(error) => {
                    stopping.store(true, Ordering::Relaxed);
                    threads.into_iter().for_each(|t| drop(t.join()));
                    return Err(format!("공유 서버 스레드를 만들지 못함: {error}"));
                }
            }
        }

        let control = Control {
            root: root.to_path_buf(),
            data_dir,
            port,
            tailscale: tailscale::Tailscale::new(
                options.tailscale_cli.clone(),
                &root.join("data"),
                port,
            ),
        };
        // 시작 직후에도 화면 세션이 서버를 찾을 수 있게 먼저 한 번 쓴다(공유 상태는 다음 확인에서 채운다).
        control.write_status(&control.local_status(), &tailscale::ShareOutcome::default());
        let (stop_signal, stop_wait) = mpsc::channel::<()>();
        let interval = options.interval;
        let control_thread = thread::Builder::new()
            .name("video-player-control".to_string())
            .spawn(move || control.run(interval, stop_wait));
        let control = match control_thread {
            Ok(handle) => handle,
            Err(error) => {
                stopping.store(true, Ordering::Relaxed);
                threads.into_iter().for_each(|t| drop(t.join()));
                let _ = fs::remove_file(root.join("data").join(STATUS_FILE));
                return Err(format!("공유 서버 스레드를 만들지 못함: {error}"));
            }
        };
        Ok(Self {
            port,
            stopping,
            stop_signal: Some(stop_signal),
            workers: threads,
            control: Some(control),
        })
    }

    /// `127.0.0.1` 에서 듣는 포트.
    pub fn local_port(&self) -> u16 {
        self.port
    }

    /// 서버를 멈추고 이 서버가 연 `tailscale serve` 설정을 지운다.
    pub fn stop(self) {}
}

impl Drop for ShareServer {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Relaxed);
        // 보내는 쪽을 닫으면 제어 스레드가 바로 깨어나 정리한다.
        self.stop_signal.take();
        if let Some(control) = self.control.take() {
            let _ = control.join();
        }
        // 작업 스레드는 멈춤 신호를 곧 보지만, 응답을 받지 않는 클라이언트에 쓰는 중이면 막혀 있을 수 있다.
        // 그런 스레드는 잠시 기다린 뒤 떼어 놓는다(연결이 끊기면 스스로 끝난다).
        let workers = std::mem::take(&mut self.workers);
        let (done, wait) = mpsc::channel();
        let joiner = thread::spawn(move || {
            workers.into_iter().for_each(|t| drop(t.join()));
            let _ = done.send(());
        });
        if wait.recv_timeout(STOP_WAIT).is_ok() {
            let _ = joiner.join();
        }
    }
}

pub(crate) fn read_settings(root: &Path) -> PieceSettings {
    PieceSettings::read(&FileSettings::new(root.join("settings"), MODULE_ID))
}

/// 임시 파일에 쓴 뒤 바꿔 넣는다.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    fs::write(&tmp, bytes)
        .and_then(|()| fs::rename(&tmp, path))
        .map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("{} 저장 실패: {e}", path.display())
        })
}

struct Control {
    root: PathBuf,
    data_dir: PathBuf,
    port: u16,
    tailscale: tailscale::Tailscale,
}

/// 설정에서 읽은 영상 폴더 상태.
struct LocalStatus {
    settings: PieceSettings,
    video_count: usize,
    folder_message: Option<String>,
}

impl Control {
    fn run(self, interval: Duration, stop_wait: mpsc::Receiver<()>) {
        loop {
            let local = self.local_status();
            let want = local
                .settings
                .share_tailscale
                .then_some(local.settings.share_port);
            let share = self.tailscale.sync(want);
            self.write_status(&local, &share);
            match stop_wait.recv_timeout(interval) {
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                _ => break,
            }
        }
        let _ = self.tailscale.release();
        let _ = fs::remove_file(self.data_dir.join(STATUS_FILE));
    }

    fn local_status(&self) -> LocalStatus {
        let settings = read_settings(&self.root);
        let (video_count, folder_message) = match &settings.folder {
            None => (0, Some("영상 폴더가 설정되지 않음".to_string())),
            Some(folder) => match library::scan_folder(folder) {
                Ok(scan) => (scan.videos.len(), None),
                Err(error) => (0, Some(error)),
            },
        };
        LocalStatus {
            settings,
            video_count,
            folder_message,
        }
    }

    fn write_status(&self, local: &LocalStatus, share: &tailscale::ShareOutcome) {
        let message = [local.folder_message.as_deref(), share.message.as_deref()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        let status = ServerStatus {
            pid: std::process::id(),
            local_port: self.port,
            folder: local
                .settings
                .folder
                .as_ref()
                .map(|folder| folder.display().to_string()),
            video_count: local.video_count,
            share: share.state,
            share_url: share.url.clone(),
            message: (!message.is_empty()).then_some(message),
            updated_at: unix_now(),
        };
        if let Ok(text) = serde_json::to_vec_pretty(&status) {
            let _ = write_atomic(&self.data_dir.join(STATUS_FILE), &text);
        }
    }
}
