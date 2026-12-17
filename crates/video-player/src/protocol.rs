//! 공유 서버(`video-player-server`)와 클라이언트(macOS 화면, iPhone 웹 피스)가 함께 쓰는 약속.
//! `web/player.js` 의 원격 모드도 같은 경로와 JSON 을 쓴다.

use serde::{Deserialize, Serialize};

/// 라이브러리 조회. `GET` → `Library`.
pub const API_LIBRARY: &str = "/api/library";
/// 이름 변경. `POST` `RenameRequest` → `Library`.
pub const API_RENAME: &str = "/api/rename";
/// 폴더 이동. `POST` `MoveRequest` → `Library`.
pub const API_MOVE: &str = "/api/move";
/// 삭제(휴지통으로 이동). `POST` `NameRequest` → `Library`.
pub const API_DELETE: &str = "/api/delete";
/// 폴더 만들기. `POST` `FolderRequest` → `Library`.
pub const API_FOLDERS: &str = "/api/folders";
/// 재생목록 전체 저장. `PUT` `PlaylistsRequest` → `Library`.
pub const API_PLAYLISTS: &str = "/api/playlists";
/// 영상 파일. 뒤에 `encode_name(name)` 을 붙인다. `GET`·`HEAD`, `Range` 요청을 받는다.
pub const VIDEO_PREFIX: &str = "/videos/";
/// 기능 데이터 폴더 안의 백그라운드 서버 상태 파일.
pub const STATUS_FILE: &str = "server.json";
/// 상태 파일이 이보다 오래되면 서버가 멈춘 것으로 본다(서버는 2초마다 갱신한다).
pub const STATUS_STALE_SECONDS: u64 = 10;

/// 타임라인의 한 지점. `time` 은 초 단위다.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chapter {
    pub time: f64,
    pub title: String,
}

/// 스크립트 타임라인의 한 줄: 내레이션 한 문장이 시작하는 시각(초)과 그 문장.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScriptLine {
    pub time: f64,
    pub text: String,
}

/// 영상 옆 `<파일 이름>.timeline.json` 의 내용. 영상 생성 스킬이 만든다.
///
/// - `chapters`: 슬라이드(장면) 제목으로 나눈 짧은 목차.
/// - `script`: 내레이션 문장 단위 타임라인(대본). 없으면 빈 목록(버전 1 파일과 호환).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TimelineFile {
    #[serde(default = "timeline_version")]
    pub version: u32,
    #[serde(default)]
    pub chapters: Vec<Chapter>,
    #[serde(default)]
    pub script: Vec<ScriptLine>,
}

fn timeline_version() -> u32 {
    TIMELINE_VERSION
}

/// 스킬이 쓰는 타임라인 파일 버전. 2 부터 `script` 가 있다(읽기는 1 도 받는다).
pub const TIMELINE_VERSION: u32 = 2;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryVideo {
    /// 영상 폴더 기준 상대 경로(`/` 구분). 모든 요청의 영상 식별자다.
    pub name: String,
    pub size: u64,
    /// 수정 시각(유닉스 초).
    pub modified: u64,
    #[serde(default)]
    pub timeline: Vec<Chapter>,
    /// 스크립트 타임라인(문장 단위). 없으면 빈 목록.
    #[serde(default)]
    pub script: Vec<ScriptLine>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Playlist {
    pub name: String,
    pub items: Vec<String>,
}

/// 영상 폴더 하나의 전체 모습. `folders` 는 빈 폴더를 포함한 하위 폴더의 상대 경로다(루트 제외).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Library {
    pub videos: Vec<LibraryVideo>,
    pub folders: Vec<String>,
    pub playlists: Vec<Playlist>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameRequest {
    pub name: String,
    /// 새 파일 이름(폴더 제외). 확장자가 없으면 원래 확장자를 붙인다.
    pub new_name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveRequest {
    pub name: String,
    /// 옮길 폴더의 상대 경로. 빈 문자열이면 영상 폴더 바로 아래.
    pub folder: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NameRequest {
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderRequest {
    pub folder: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistsRequest {
    pub playlists: Vec<Playlist>,
}

/// 4xx·5xx 응답의 본문.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    pub error: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShareState {
    #[default]
    Off,
    On,
    Error,
}

/// 백그라운드 서버가 2초마다 `data/server.json` 에 쓰는 상태. 화면 세션은 이 파일로 서버에 연결한다.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerStatus {
    pub pid: u32,
    pub local_port: u16,
    pub folder: Option<String>,
    pub video_count: usize,
    pub share: ShareState,
    pub share_url: Option<String>,
    pub message: Option<String>,
    pub updated_at: u64,
}

pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// 경로 조각을 퍼센트 인코딩한다. `/` 는 구분자로 남긴다.
pub fn encode_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// `encode_name` 의 역. 잘못된 인코딩이나 UTF-8 이 아니면 `None`.
pub fn decode_name(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = text.get(index + 1..index + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// 사용자가 입력한 서버 주소를 `https://host[:port]` 형태(끝 `/` 없음)로 맞춘다.
pub fn normalize_server(text: &str) -> Result<String, String> {
    let text = text.trim().trim_end_matches('/');
    let rest = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"))
        .ok_or("서버 주소는 https:// 로 시작해야 합니다")?;
    if rest.is_empty() || rest.contains(['/', '?', '#', ' ']) {
        return Err("서버 주소는 https://기기.테일넷.ts.net:포트 형식이어야 합니다".to_string());
    }
    Ok(text.to_string())
}

/// 한 번에 연결하는 원격 서버의 최대 수. `web/player.js` 의 `MAX_SERVERS` 와 같아야 한다.
pub const MAX_SERVERS: usize = 8;

/// 여러 서버 주소(줄바꿈·쉼표·공백 구분)를 읽는다. 주소마다 `normalize_server` 로 맞추고 중복을 뺀다
/// (대소문자 무시). 잘못된 주소는 `(주소, 이유)` 로 따로 돌려준다. `MAX_SERVERS` 를 넘는 주소도 잘못된
/// 주소로 본다.
pub fn parse_servers(text: &str) -> (Vec<String>, Vec<(String, String)>) {
    let mut servers: Vec<String> = Vec::new();
    let mut rejected = Vec::new();
    for item in text
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|item| !item.is_empty())
    {
        match normalize_server(item) {
            Ok(server) if servers.iter().any(|s| s.eq_ignore_ascii_case(&server)) => {}
            Ok(_) if servers.len() >= MAX_SERVERS => rejected.push((
                item.to_string(),
                format!("원격 서버는 최대 {MAX_SERVERS}개까지 지정할 수 있습니다"),
            )),
            Ok(server) => servers.push(server),
            Err(error) => rejected.push((item.to_string(), error)),
        }
    }
    (servers, rejected)
}

/// 목록에서 서버를 구분할 짧은 이름: 호스트의 첫 마디(`mac.tail0000.ts.net` → `mac`).
/// IP 주소나 `localhost` 는 `호스트:포트` 그대로 쓴다. `servers` 안에서 이름이 겹치면 `호스트:포트` 로 쓴다.
pub fn server_label(server: &str, servers: &[String]) -> String {
    fn short(server: &str) -> (String, String) {
        let authority = server
            .split_once("://")
            .map_or(server, |(_, rest)| rest)
            .to_string();
        let host = authority
            .rsplit_once(':')
            .filter(|(_, port)| port.chars().all(|c| c.is_ascii_digit()))
            .map_or(authority.as_str(), |(host, _)| host);
        let numeric = host.chars().all(|c| c.is_ascii_digit() || c == '.') || host.contains(':');
        let label = if numeric || !host.contains('.') {
            authority.clone()
        } else {
            host.split('.').next().unwrap_or(host).to_string()
        };
        (label, authority)
    }
    let (label, authority) = short(server);
    let clashes = servers
        .iter()
        .filter(|other| !other.eq_ignore_ascii_case(server))
        .any(|other| short(other).0.eq_ignore_ascii_case(&label));
    if clashes { authority } else { label }
}

pub fn api_url(server: &str, path: &str) -> String {
    format!("{server}{path}")
}

pub fn video_url(server: &str, name: &str) -> String {
    format!("{server}{VIDEO_PREFIX}{}", encode_name(name))
}

pub fn content_type(name: &str) -> &'static str {
    match name
        .rsplit('.')
        .next()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("mov") => "video/quicktime",
        Some("m4v") => "video/x-m4v",
        _ => "video/mp4",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_and_servers_normalize() {
        let name = "폴더/a b#1.mp4";
        let encoded = encode_name(name);
        assert!(!encoded.contains(' ') && !encoded.contains('#') && encoded.contains('/'));
        assert_eq!(decode_name(&encoded).as_deref(), Some(name));
        assert_eq!(decode_name("%zz"), None);
        assert_eq!(
            normalize_server(" https://mac.tail.ts.net:8443/ ").unwrap(),
            "https://mac.tail.ts.net:8443"
        );
        assert!(normalize_server("mac.tail.ts.net").is_err());
        assert!(normalize_server("https://mac/x").is_err());
        assert_eq!(
            video_url("https://h", "a b.mov"),
            "https://h/videos/a%20b.mov"
        );
        assert_eq!(content_type("X.MOV"), "video/quicktime");
    }

    #[test]
    fn several_servers_parse_dedupe_and_label() {
        let (servers, rejected) = parse_servers(
            "https://a.tail0000.ts.net:8443/\nhttps://B.tail0000.ts.net:8443, ftp://x \
             https://A.tail0000.ts.net:8443  http://127.0.0.1:4000",
        );
        assert_eq!(
            servers,
            [
                "https://a.tail0000.ts.net:8443",
                "https://B.tail0000.ts.net:8443",
                "http://127.0.0.1:4000"
            ]
        );
        assert_eq!(rejected.len(), 1);
        assert_eq!(rejected[0].0, "ftp://x");
        assert_eq!(server_label(&servers[0], &servers), "a");
        assert_eq!(server_label(&servers[2], &servers), "127.0.0.1:4000");
        let clash = vec![
            "https://mac.tail0000.ts.net:8443".to_string(),
            "https://mac.tail0000.ts.net:9443".to_string(),
        ];
        assert_eq!(server_label(&clash[1], &clash), "mac.tail0000.ts.net:9443");
        let many: String = (0..10).map(|i| format!("https://m{i}.t.ts.net ")).collect();
        let (servers, rejected) = parse_servers(&many);
        assert_eq!((servers.len(), rejected.len()), (MAX_SERVERS, 2));
        assert_eq!(parse_servers(" \n ,"), (Vec::new(), Vec::new()));
    }
}
