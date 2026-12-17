//! HTTP 요청 처리. 경로와 JSON 은 `video_player::protocol` 그대로다.

use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs::File,
    io::{Cursor, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tiny_http::{Header, Method, Request, Response, StatusCode};
use video_player::{
    Platform,
    library::{self, load_library},
    protocol::{
        self, API_DELETE, API_FOLDERS, API_LIBRARY, API_MOVE, API_PLAYLISTS, API_RENAME, ApiError,
        FolderRequest, Library, MoveRequest, NameRequest, PlaylistsRequest, RenameRequest,
        VIDEO_PREFIX,
    },
};

/// JSON 요청 본문의 최대 크기.
const MAX_BODY: u64 = 1024 * 1024;

type Body = Box<dyn Read + Send>;
type Reply = Response<Body>;

/// 요청 처리에 필요한 공유 상태.
pub struct Shared {
    pub root: PathBuf,
    pub data_dir: PathBuf,
    pub platform: Arc<dyn Platform>,
    /// 폴더를 바꾸는 작업은 한 번에 하나씩.
    pub ops: Mutex<()>,
    /// 서버가 멈추는 중이면 `true`. 영상 전송을 중간에 끊는다.
    pub stopping: Arc<AtomicBool>,
}

/// 서버가 멈추면 읽기를 끊는 리더. 긴 영상 전송이 `stop` 을 붙잡지 않게 한다.
struct StopAware<R> {
    inner: R,
    stopping: Arc<AtomicBool>,
}

impl<R: Read> Read for StopAware<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.stopping.load(Ordering::Relaxed) {
            return Err(std::io::Error::other("서버가 멈추는 중"));
        }
        self.inner.read(buf)
    }
}

impl Shared {
    fn folder(&self) -> Result<PathBuf, Failure> {
        crate::read_settings(&self.root).folder.ok_or_else(|| {
            Failure::new(
                409,
                "영상 폴더가 설정되지 않음 — 설정에서 영상 폴더를 고르세요",
            )
        })
    }
}

struct Failure {
    status: u16,
    message: String,
}

impl Failure {
    fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    /// 라이브러리 함수의 오류 문구로 상태 코드를 고른다.
    fn from_library(message: String) -> Self {
        let status = if message.contains("찾을 수 없음") {
            404
        } else if message.contains("이미 있음") || message.contains("같은 이름") {
            409
        } else if message.contains("허용하지 않는")
            || message.contains("비어 있음")
            || message.contains("쓸 수 없음")
        {
            400
        } else {
            500
        };
        Self::new(status, message)
    }
}

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("올바른 헤더")
}

fn reply(status: u16, headers: Vec<Header>, body: Body, length: usize) -> Reply {
    let mut response = Response::new(StatusCode(status), headers, body, Some(length), None)
        // 큰 영상도 `Content-Length` 로 보낸다(청크 전송 금지).
        .with_chunked_threshold(usize::MAX);
    for (name, value) in [
        ("Access-Control-Allow-Origin", "*"),
        (
            "Access-Control-Expose-Headers",
            "Content-Length, Content-Range, Accept-Ranges",
        ),
    ] {
        response.add_header(header(name, value));
    }
    response
}

fn json_reply<T: Serialize>(status: u16, value: &T) -> Reply {
    let bytes = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    let length = bytes.len();
    reply(
        status,
        vec![
            header("Content-Type", "application/json; charset=utf-8"),
            header("Cache-Control", "no-store"),
        ],
        Box::new(Cursor::new(bytes)),
        length,
    )
}

fn error_reply(failure: Failure) -> Reply {
    json_reply(
        failure.status,
        &ApiError {
            error: failure.message,
        },
    )
}

fn empty_reply(status: u16, headers: Vec<Header>) -> Reply {
    reply(status, headers, Box::new(std::io::empty()), 0)
}

pub fn handle(shared: &Shared, mut request: Request) {
    let response = route(shared, &mut request);
    let _ = request.respond(response);
}

fn route(shared: &Shared, request: &mut Request) -> Reply {
    let path = request
        .url()
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .to_string();
    let method = request.method().clone();
    if method == Method::Options {
        return empty_reply(
            204,
            vec![
                header(
                    "Access-Control-Allow-Methods",
                    "GET, HEAD, POST, PUT, OPTIONS",
                ),
                header("Access-Control-Allow-Headers", "Content-Type, Range"),
                header("Access-Control-Max-Age", "600"),
            ],
        );
    }
    if let Some(encoded) = path.strip_prefix(VIDEO_PREFIX) {
        return match method {
            Method::Get | Method::Head => serve_video(shared, encoded, request),
            _ => method_not_allowed("GET, HEAD, OPTIONS"),
        };
    }
    let result = match (path.as_str(), &method) {
        (API_LIBRARY, Method::Get | Method::Head) => library_of(shared),
        (API_RENAME, Method::Post) => mutate(shared, request, |folder, data, r: RenameRequest| {
            library::rename_video(folder, data, &r.name, &r.new_name).map(drop)
        }),
        (API_MOVE, Method::Post) => mutate(shared, request, |folder, data, r: MoveRequest| {
            library::move_video(folder, data, &r.name, &r.folder).map(drop)
        }),
        (API_DELETE, Method::Post) => mutate(shared, request, |folder, data, r: NameRequest| {
            let platform = shared.platform.clone();
            library::delete_video(folder, data, &r.name, &move |path| platform.trash(path))
        }),
        (API_FOLDERS, Method::Post) => mutate(shared, request, |folder, _, r: FolderRequest| {
            library::create_folder(folder, &r.folder)
        }),
        (API_PLAYLISTS, Method::Put) => mutate(shared, request, |_, data, r: PlaylistsRequest| {
            library::save_playlists(data, &r.playlists)
        }),
        (API_LIBRARY, _) => return method_not_allowed("GET, HEAD, OPTIONS"),
        (API_RENAME | API_MOVE | API_DELETE | API_FOLDERS, _) => {
            return method_not_allowed("POST, OPTIONS");
        }
        (API_PLAYLISTS, _) => return method_not_allowed("PUT, OPTIONS"),
        _ => Err(Failure::new(404, format!("없는 경로: {path}"))),
    };
    match result {
        Ok(library) => json_reply(200, &library),
        Err(failure) => error_reply(failure),
    }
}

fn method_not_allowed(allow: &str) -> Reply {
    let mut response = error_reply(Failure::new(405, "허용하지 않는 요청 방식"));
    response.add_header(header("Allow", allow));
    response
}

fn library_of(shared: &Shared) -> Result<Library, Failure> {
    let folder = shared.folder()?;
    load_library(&folder, &shared.data_dir)
        .map(|(_, library)| library)
        .map_err(|error| Failure::new(409, error))
}

fn read_json<T: DeserializeOwned>(request: &mut Request) -> Result<T, Failure> {
    let mut body = Vec::new();
    request
        .as_reader()
        .take(MAX_BODY + 1)
        .read_to_end(&mut body)
        .map_err(|e| Failure::new(400, format!("요청 본문을 읽지 못함: {e}")))?;
    if body.len() as u64 > MAX_BODY {
        return Err(Failure::new(413, "요청 본문이 너무 큼"));
    }
    serde_json::from_slice(&body).map_err(|e| Failure::new(400, format!("요청 형식이 잘못됨: {e}")))
}

/// 본문을 읽고, 폴더 작업을 하나씩 실행한 뒤 갱신된 목록을 돌려준다.
fn mutate<T: DeserializeOwned>(
    shared: &Shared,
    request: &mut Request,
    operation: impl FnOnce(&Path, &Path, T) -> Result<(), String>,
) -> Result<Library, Failure> {
    let input = read_json::<T>(request)?;
    let folder = shared.folder()?;
    let _guard = shared.ops.lock().unwrap_or_else(|e| e.into_inner());
    operation(&folder, &shared.data_dir, input).map_err(Failure::from_library)?;
    library_of(shared)
}

/// `Range` 헤더 해석 결과.
#[derive(Debug, PartialEq, Eq)]
pub enum ByteRange {
    /// 범위 없음(또는 해석할 수 없는 범위): 전체를 200 으로.
    Full,
    /// `start..=end`
    Partial(u64, u64),
    Unsatisfiable,
}

/// `bytes=a-b`, `bytes=a-`, `bytes=-n` 단일 범위만 다룬다. 여러 범위나 모르는 단위는 무시한다.
pub fn parse_range(value: Option<&str>, length: u64) -> ByteRange {
    let Some(spec) = value.and_then(|v| v.trim().strip_prefix("bytes=")) else {
        return ByteRange::Full;
    };
    if spec.contains(',') {
        return ByteRange::Full;
    }
    let Some((start, end)) = spec.trim().split_once('-') else {
        return ByteRange::Full;
    };
    let (start, end) = (start.trim(), end.trim());
    let number = |text: &str| text.parse::<u64>().ok();
    match (start.is_empty(), end.is_empty()) {
        (true, true) => ByteRange::Full,
        (true, false) => match number(end) {
            None => ByteRange::Full,
            Some(0) => ByteRange::Unsatisfiable,
            Some(_) if length == 0 => ByteRange::Unsatisfiable,
            Some(suffix) => ByteRange::Partial(length.saturating_sub(suffix), length - 1),
        },
        (false, open_end) => {
            let Some(first) = number(start) else {
                return ByteRange::Full;
            };
            let last = if open_end {
                u64::MAX
            } else {
                match number(end) {
                    Some(last) if last >= first => last,
                    _ => return ByteRange::Full,
                }
            };
            if first >= length {
                ByteRange::Unsatisfiable
            } else {
                ByteRange::Partial(first, last.min(length - 1))
            }
        }
    }
}

fn serve_video(shared: &Shared, encoded: &str, request: &Request) -> Reply {
    match open_video(shared, encoded, request) {
        Ok(response) => response,
        Err(failure) => error_reply(failure),
    }
}

fn open_video(shared: &Shared, encoded: &str, request: &Request) -> Result<Reply, Failure> {
    let folder = shared.folder()?;
    let not_found = || Failure::new(404, "영상을 찾을 수 없음");
    let name = protocol::decode_name(encoded).ok_or_else(not_found)?;
    let path = library::resolve_video(&folder, &name).map_err(|e| Failure::new(404, e))?;
    let mut file = File::open(&path).map_err(|_| not_found())?;
    let length = file
        .metadata()
        .map_err(|e| Failure::new(500, format!("영상 정보를 읽지 못함: {e}")))?
        .len();
    let range = request
        .headers()
        .iter()
        .find(|h| h.field.equiv("Range"))
        .map(|h| h.value.as_str().to_string());
    let mut headers = vec![
        header("Accept-Ranges", "bytes"),
        header("Content-Type", protocol::content_type(&name)),
    ];
    let too_big = || Failure::new(500, "영상이 너무 큼");
    match parse_range(range.as_deref(), length) {
        ByteRange::Full => {
            let size = usize::try_from(length).map_err(|_| too_big())?;
            let body = StopAware {
                inner: file,
                stopping: shared.stopping.clone(),
            };
            Ok(reply(200, headers, Box::new(body), size))
        }
        ByteRange::Partial(start, end) => {
            file.seek(SeekFrom::Start(start))
                .map_err(|e| Failure::new(500, format!("영상을 읽지 못함: {e}")))?;
            let count = end - start + 1;
            headers.push(header(
                "Content-Range",
                &format!("bytes {start}-{end}/{length}"),
            ));
            let size = usize::try_from(count).map_err(|_| too_big())?;
            let body = StopAware {
                inner: file.take(count),
                stopping: shared.stopping.clone(),
            };
            Ok(reply(206, headers, Box::new(body), size))
        }
        ByteRange::Unsatisfiable => {
            // 본문은 JSON 오류이므로 영상 `Content-Type` 은 붙이지 않는다.
            let mut response = error_reply(Failure::new(416, "요청한 범위가 영상 밖임"));
            response.add_header(header("Accept-Ranges", "bytes"));
            response.add_header(header("Content-Range", &format!("bytes */{length}")));
            Ok(response)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        use ByteRange::*;
        assert_eq!(parse_range(None, 10), Full);
        assert_eq!(parse_range(Some("bytes=2-5"), 10), Partial(2, 5));
        assert_eq!(parse_range(Some("bytes=2-"), 10), Partial(2, 9));
        assert_eq!(parse_range(Some("bytes=3-100"), 10), Partial(3, 9));
        assert_eq!(parse_range(Some("bytes=-3"), 10), Partial(7, 9));
        assert_eq!(parse_range(Some("bytes=-30"), 10), Partial(0, 9));
        assert_eq!(parse_range(Some("bytes=10-"), 10), Unsatisfiable);
        assert_eq!(parse_range(Some("bytes=-0"), 10), Unsatisfiable);
        assert_eq!(parse_range(Some("bytes=0-"), 0), Unsatisfiable);
        assert_eq!(parse_range(Some("bytes=5-2"), 10), Full);
        assert_eq!(parse_range(Some("bytes=0-1,3-4"), 10), Full);
        assert_eq!(parse_range(Some("items=0-1"), 10), Full);
        assert_eq!(parse_range(Some("bytes=x-1"), 10), Full);
    }
}
