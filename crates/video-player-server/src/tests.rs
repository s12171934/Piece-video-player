//! 임시 폴더·가짜 휴지통·가짜 tailscale CLI 로 서버 전체를 시험한다.

use super::*;
use std::{
    collections::HashMap,
    io::{Read, Write},
    net::TcpStream,
    os::unix::fs::PermissionsExt,
    sync::atomic::AtomicUsize,
    time::Instant,
};
use video_player::{
    keys,
    protocol::{
        ApiError, FolderRequest, Library, MoveRequest, NameRequest, Playlist, PlaylistsRequest,
        RenameRequest, ShareState, encode_name,
    },
};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "vps-{name}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn set(root: &Path, key: &str, value: &str) {
    let settings = FileSettings::new(root.join("settings"), MODULE_ID);
    PieceSettings::write(&settings, key, value).unwrap();
}

/// 휴지통 대신 `trash` 폴더로 옮긴다.
struct FakeTrash(PathBuf);

impl Platform for FakeTrash {
    fn request(&self, _: &str, _: &str, _: Option<&[u8]>) -> Result<Vec<u8>, String> {
        Err("쓰지 않음".to_string())
    }
    fn trash(&self, path: &Path) -> Result<(), String> {
        fs::create_dir_all(&self.0).unwrap();
        fs::rename(path, self.0.join(path.file_name().unwrap())).map_err(|e| e.to_string())
    }
}

/// 인자를 `log` 에 남기고, `status.json`·`serve.json` 을 출력하는 가짜 CLI.
fn fake_cli(dir: &Path) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let script = dir.join("tailscale");
    fs::write(
        &script,
        r#"#!/bin/sh
dir="$(dirname "$0")"
# 실제 앱 번들 CLI 처럼: 터미널 없이 TAILSCALE_BE_CLI 가 없으면 GUI 로 뜨려다 실패한다.
if [ "$TAILSCALE_BE_CLI" != 1 ]; then echo "The Tailscale GUI failed to start"; exit 1; fi
echo "$*" >> "$dir/log"
case "$1 $2" in
  "status --json") cat "$dir/status.json" ;;
  "serve status") cat "$dir/serve.json" 2>/dev/null ;;
  *) if [ -f "$dir/fail" ]; then echo "serve 실패" >&2; exit 1; fi ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        dir.join("status.json"),
        r#"{"BackendState":"Running","Self":{"DNSName":"mac.tail1234.ts.net."}}"#,
    )
    .unwrap();
    script
}

fn serve_json(dir: &Path, entries: &[(u16, &str)]) {
    let web: serde_json::Map<String, serde_json::Value> = entries
        .iter()
        .map(|(port, proxy)| {
            (
                format!("mac.tail1234.ts.net:{port}"),
                serde_json::json!({"Handlers": {"/": {"Proxy": proxy}}}),
            )
        })
        .collect();
    fs::write(
        dir.join("serve.json"),
        serde_json::json!({ "Web": web }).to_string(),
    )
    .unwrap();
}

fn log_lines(dir: &Path) -> Vec<String> {
    fs::read_to_string(dir.join("log"))
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.ends_with("--json"))
        .map(str::to_string)
        .collect()
}

struct Reply {
    status: u16,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }
    fn json<T: serde::de::DeserializeOwned>(&self) -> T {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&self.body)))
    }
}

fn request(port: u16, method: &str, path: &str, headers: &[(&str, &str)], body: &[u8]) -> Reply {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let mut text = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n");
    for (name, value) in headers {
        text.push_str(&format!("{name}: {value}\r\n"));
    }
    if !body.is_empty() {
        text.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    text.push_str("\r\n");
    stream.write_all(text.as_bytes()).unwrap();
    stream.write_all(body).unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let mut lines = head.lines();
    let status = lines
        .next()
        .unwrap()
        .split(' ')
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    Reply {
        status,
        headers,
        body: raw[split + 4..].to_vec(),
    }
}

fn get(port: u16, path: &str) -> Reply {
    request(port, "GET", path, &[], b"")
}

fn send<T: Serialize>(port: u16, method: &str, path: &str, value: &T) -> Reply {
    let body = serde_json::to_vec(value).unwrap();
    request(
        port,
        method,
        path,
        &[("Content-Type", "application/json")],
        &body,
    )
}

use serde::Serialize;

fn names(library: &Library) -> Vec<&str> {
    library.videos.iter().map(|v| v.name.as_str()).collect()
}

/// 영상 폴더와 서버(tailscale 꺼짐)를 준비한다.
fn library_server() -> (PathBuf, PathBuf, ShareServer) {
    let root = temp("lib");
    let videos = root.join("videos");
    fs::create_dir_all(videos.join("sub")).unwrap();
    let bytes: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
    fs::write(videos.join("a b.mp4"), &bytes).unwrap();
    fs::write(videos.join("sub/c.mov"), b"0123456789").unwrap();
    fs::write(videos.join("notes.txt"), b"x").unwrap();
    fs::write(root.join("secret.mp4"), b"secret").unwrap();
    set(&root, keys::FOLDER, videos.to_str().unwrap());
    let options = ServerOptions {
        platform: Arc::new(FakeTrash(root.join("trash"))),
        tailscale_cli: Some(root.join("no-tailscale")),
        interval: Duration::from_millis(100),
    };
    let server = ShareServer::start_with(&root, options).unwrap();
    (root, videos, server)
}

#[test]
fn library_head_ranges_and_escape() {
    let (root, _videos, server) = library_server();
    let port = server.local_port();
    assert_ne!(port, 0);

    let reply = get(port, "/api/library");
    assert_eq!(reply.status, 200);
    assert_eq!(reply.header("access-control-allow-origin"), Some("*"));
    assert_eq!(reply.header("cache-control"), Some("no-store"));
    let library: Library = reply.json();
    assert_eq!(names(&library), ["a b.mp4", "sub/c.mov"]);
    assert_eq!(library.folders, ["sub"]);

    let head = request(port, "HEAD", "/api/library", &[], b"");
    assert_eq!(head.status, 200);
    assert!(head.body.is_empty());

    let path = format!("/videos/{}", encode_name("a b.mp4"));
    let full = get(port, &path);
    assert_eq!(full.status, 200);
    assert_eq!(full.body.len(), 1000);
    assert_eq!(full.header("content-length"), Some("1000"));
    assert_eq!(full.header("accept-ranges"), Some("bytes"));
    assert_eq!(full.header("content-type"), Some("video/mp4"));
    assert_eq!(full.header("access-control-allow-origin"), Some("*"));

    let head = request(port, "HEAD", &path, &[], b"");
    assert_eq!(head.status, 200);
    assert_eq!(head.header("content-length"), Some("1000"));
    assert!(head.body.is_empty());

    let expected: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
    let part = request(port, "GET", &path, &[("Range", "bytes=300-599")], b"");
    assert_eq!(part.status, 206);
    assert_eq!(part.header("content-range"), Some("bytes 300-599/1000"));
    assert_eq!(part.header("content-length"), Some("300"));
    assert_eq!(part.body, expected[300..600]);
    let tail = request(port, "GET", &path, &[("Range", "bytes=-10")], b"");
    assert_eq!(tail.status, 206);
    assert_eq!(tail.body, expected[990..]);
    let open = request(port, "GET", &path, &[("Range", "bytes=995-")], b"");
    assert_eq!(open.header("content-range"), Some("bytes 995-999/1000"));
    assert_eq!(open.body, expected[995..]);

    let outside = request(port, "GET", &path, &[("Range", "bytes=1000-")], b"");
    assert_eq!(outside.status, 416);
    assert_eq!(outside.header("content-range"), Some("bytes */1000"));
    assert_eq!(
        outside.header("content-type"),
        Some("application/json; charset=utf-8")
    );

    let mov = get(port, "/videos/sub/c.mov");
    assert_eq!(mov.header("content-type"), Some("video/quicktime"));
    assert_eq!(mov.body, b"0123456789");

    for escape in [
        "/videos/..%2Fsecret.mp4",
        "/videos/../secret.mp4",
        "/videos/..%2F..%2Fetc%2Fpasswd",
        "/videos/%2Fetc%2Fhosts",
        "/videos/notes.txt",
        "/videos/%zz",
    ] {
        let reply = get(port, escape);
        assert_eq!(reply.status, 404, "{escape}");
        assert!(!reply.json::<ApiError>().error.is_empty());
    }
    assert_eq!(get(port, "/nope").status, 404);
    assert_eq!(
        request(port, "DELETE", "/api/library", &[], b"").status,
        405
    );

    server.stop();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn cors_preflight() {
    let (root, _videos, server) = library_server();
    let reply = request(
        server.local_port(),
        "OPTIONS",
        "/api/rename",
        &[
            ("Origin", "null"),
            ("Access-Control-Request-Method", "POST"),
            ("Access-Control-Request-Headers", "content-type"),
        ],
        b"",
    );
    assert_eq!(reply.status, 204);
    assert_eq!(reply.header("access-control-allow-origin"), Some("*"));
    assert_eq!(
        reply.header("access-control-allow-methods"),
        Some("GET, HEAD, POST, PUT, OPTIONS")
    );
    assert_eq!(
        reply.header("access-control-allow-headers"),
        Some("Content-Type, Range")
    );
    server.stop();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn management_round_trip() {
    let (root, videos, server) = library_server();
    let port = server.local_port();

    let playlists = PlaylistsRequest {
        playlists: vec![Playlist {
            name: "모음".into(),
            items: vec!["a b.mp4".into(), "sub/c.mov".into()],
        }],
    };
    let reply = send(port, "PUT", "/api/playlists", &playlists);
    assert_eq!(reply.status, 200);
    assert_eq!(reply.json::<Library>().playlists, playlists.playlists);

    let reply = send(
        port,
        "POST",
        "/api/rename",
        &RenameRequest {
            name: "a b.mp4".into(),
            new_name: "소개".into(),
        },
    );
    assert_eq!(reply.status, 200);
    let library: Library = reply.json();
    assert_eq!(names(&library), ["sub/c.mov", "소개.mp4"]);
    assert_eq!(library.playlists[0].items, ["소개.mp4", "sub/c.mov"]);

    let conflict = send(
        port,
        "POST",
        "/api/rename",
        &RenameRequest {
            name: "소개.mp4".into(),
            new_name: "소개.mp4".into(),
        },
    );
    assert_eq!(conflict.status, 200, "같은 이름은 그대로 둔다");

    let reply = send(
        port,
        "POST",
        "/api/folders",
        &FolderRequest {
            folder: "새 폴더/2026".into(),
        },
    );
    assert_eq!(reply.status, 200);
    assert_eq!(
        reply.json::<Library>().folders,
        ["sub", "새 폴더", "새 폴더/2026"]
    );
    let again = send(
        port,
        "POST",
        "/api/folders",
        &FolderRequest {
            folder: "새 폴더/2026".into(),
        },
    );
    assert_eq!(again.status, 409);
    let bad = send(
        port,
        "POST",
        "/api/folders",
        &FolderRequest {
            folder: "../밖".into(),
        },
    );
    assert_eq!(bad.status, 400);

    let reply = send(
        port,
        "POST",
        "/api/move",
        &MoveRequest {
            name: "소개.mp4".into(),
            folder: "새 폴더/2026".into(),
        },
    );
    assert_eq!(reply.status, 200);
    assert!(names(&reply.json()).contains(&"새 폴더/2026/소개.mp4"));
    assert!(videos.join("새 폴더/2026/소개.mp4").is_file());
    let missing = send(
        port,
        "POST",
        "/api/move",
        &MoveRequest {
            name: "없음.mp4".into(),
            folder: "".into(),
        },
    );
    assert_eq!(missing.status, 404);

    let reply = send(
        port,
        "POST",
        "/api/delete",
        &NameRequest {
            name: "sub/c.mov".into(),
        },
    );
    assert_eq!(reply.status, 200);
    let library: Library = reply.json();
    assert_eq!(names(&library), ["새 폴더/2026/소개.mp4"]);
    assert_eq!(library.playlists[0].items, ["새 폴더/2026/소개.mp4"]);
    assert!(root.join("trash/c.mov").is_file(), "가짜 휴지통으로 옮김");

    let malformed = request(
        port,
        "POST",
        "/api/delete",
        &[("Content-Type", "application/json")],
        b"{",
    );
    assert_eq!(malformed.status, 400);
    assert!(malformed.json::<ApiError>().error.starts_with("요청 형식"));
    assert_eq!(get(port, "/api/rename").status, 405);

    // 호스트 플랫폼(curl)으로 같은 서버를 부른다: 성공 본문과 `ApiError` 문구.
    let host = platform::HostPlatform;
    let base = format!("http://127.0.0.1:{port}");
    let body = host
        .request("GET", &format!("{base}/api/library"), None)
        .unwrap();
    assert_eq!(
        names(&serde_json::from_slice(&body).unwrap()),
        ["새 폴더/2026/소개.mp4"]
    );
    let error = host
        .request(
            "POST",
            &format!("{base}/api/delete"),
            Some(br#"{"name":"../x.mp4"}"#),
        )
        .unwrap_err();
    assert!(error.starts_with("허용하지 않는 경로"), "{error}");

    // 폴더 설정을 비우면 409.
    set(&root, keys::FOLDER, "");
    let reply = get(port, "/api/library");
    assert_eq!(reply.status, 409);
    assert!(reply.json::<ApiError>().error.contains("영상 폴더"));

    server.stop();
    let _ = fs::remove_dir_all(root);
}

fn read_status(root: &Path) -> Option<ServerStatus> {
    let text = fs::read_to_string(root.join("data").join(STATUS_FILE)).ok()?;
    serde_json::from_str(&text).ok()
}

fn wait_for(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !check() {
        assert!(Instant::now() < deadline, "기다리다 시간 초과: {what}");
        thread::sleep(Duration::from_millis(30));
    }
}

#[test]
fn status_file_created_updated_removed() {
    let (root, videos, server) = library_server();
    let status = read_status(&root).expect("시작 직후 상태 파일");
    assert_eq!(status.pid, std::process::id());
    assert_eq!(status.local_port, server.local_port());
    assert_eq!(status.folder.as_deref(), videos.to_str());
    assert_eq!(status.video_count, 2);
    assert_eq!(status.share, ShareState::Off);

    fs::write(videos.join("new.m4v"), b"1").unwrap();
    wait_for("영상 수 갱신", || {
        read_status(&root).is_some_and(|s| s.video_count == 3)
    });

    // 공유를 켰는데 CLI 가 없으면 오류 상태(로컬 HTTP 는 계속 동작).
    set(&root, keys::SHARE_TAILSCALE, "true");
    wait_for("공유 오류", || {
        read_status(&root).is_some_and(|s| s.share == ShareState::Error)
    });
    let status = read_status(&root).unwrap();
    assert!(status.message.unwrap().contains("Tailscale"));
    assert_eq!(get(server.local_port(), "/api/library").status, 200);

    server.stop();
    assert!(read_status(&root).is_none(), "stop 하면 상태 파일 삭제");
    assert!(
        !root.join("data").join(STATUS_FILE).exists(),
        "상태 파일 삭제"
    );
    let _ = fs::remove_dir_all(root);
}

const OUR_PORT: u16 = 40001;
const OUR_PROXY: &str = "http://127.0.0.1:40001";

fn tailscale_fixture() -> (PathBuf, PathBuf, tailscale::Tailscale) {
    let dir = temp("ts");
    let cli = fake_cli(&dir.join("cli"));
    let data = dir.join("data");
    fs::create_dir_all(&data).unwrap();
    let ts = tailscale::Tailscale::new(Some(cli), &data, OUR_PORT);
    (dir.join("cli"), data, ts)
}

#[test]
fn tailscale_turns_on_with_expected_arguments() {
    let (cli, _data, ts) = tailscale_fixture();
    serve_json(&cli, &[(443, "http://127.0.0.1:8787")]);
    let outcome = ts.sync(Some(8443));
    assert_eq!(outcome.state, ShareState::On, "{outcome:?}");
    assert_eq!(
        outcome.url.as_deref(),
        Some("https://mac.tail1234.ts.net:8443")
    );
    assert_eq!(
        log_lines(&cli),
        [format!("serve --bg --yes --https=8443 {OUR_PROXY}")]
    );
    assert_eq!(
        ts.read_owned(),
        Some(tailscale::Owned {
            port: 8443,
            proxy: OUR_PROXY.into()
        })
    );
    // 이미 이 서버의 설정이면 다시 실행하지 않는다.
    serve_json(&cli, &[(443, "http://127.0.0.1:8787"), (8443, OUR_PROXY)]);
    assert_eq!(ts.sync(Some(8443)).state, ShareState::On);
    assert_eq!(log_lines(&cli).len(), 1);
    // 443 이면 포트 없는 주소.
    assert_eq!(tailscale::share_url("h.ts.net", 443), "https://h.ts.net");
}

#[test]
fn tailscale_refuses_port_used_by_other_config() {
    let (cli, _data, ts) = tailscale_fixture();
    serve_json(&cli, &[(8765, "http://127.0.0.1:8765")]);
    let outcome = ts.sync(Some(8765));
    assert_eq!(outcome.state, ShareState::Error);
    let message = outcome.message.unwrap();
    assert!(
        message.contains("포트 8765") && message.contains("다른 tailscale serve"),
        "{message}"
    );
    assert!(log_lines(&cli).is_empty(), "덮어쓰지 않음");
    assert!(ts.read_owned().is_none());
}

#[test]
fn tailscale_takes_over_own_stale_record() {
    let (cli, data, ts) = tailscale_fixture();
    // 이전 실행(다른 로컬 포트)이 남긴 설정과 소유 기록.
    let stale = "http://127.0.0.1:39999";
    fs::write(
        data.join(OWNED_FILE),
        format!(r#"{{"port":8443,"proxy":"{stale}"}}"#),
    )
    .unwrap();
    serve_json(&cli, &[(8443, stale)]);
    assert_eq!(ts.sync(Some(8443)).state, ShareState::On);
    assert_eq!(
        log_lines(&cli),
        [format!("serve --bg --yes --https=8443 {OUR_PROXY}")]
    );
    assert_eq!(ts.read_owned().unwrap().proxy, OUR_PROXY);
}

#[test]
fn tailscale_turns_off_only_when_record_matches() {
    let (cli, data, ts) = tailscale_fixture();
    let owned = format!(r#"{{"port":8443,"proxy":"{OUR_PROXY}"}}"#);

    // 일치: 그 포트만 끄고 기록을 지운다.
    fs::write(data.join(OWNED_FILE), &owned).unwrap();
    serve_json(&cli, &[(443, "http://127.0.0.1:8787"), (8443, OUR_PROXY)]);
    let outcome = ts.sync(None);
    assert_eq!(outcome.state, ShareState::Off);
    assert_eq!(log_lines(&cli), ["serve --yes --https=8443 off"]);
    assert!(ts.read_owned().is_none());
    // 기록이 없으면 아무것도 실행하지 않는다.
    ts.sync(None);
    assert_eq!(log_lines(&cli).len(), 1);

    // 불일치(다른 설정이 포트를 가져감): 끄지 않고 기록만 지운다.
    fs::write(data.join(OWNED_FILE), &owned).unwrap();
    serve_json(&cli, &[(8443, "http://127.0.0.1:5555")]);
    ts.release().unwrap();
    assert_eq!(log_lines(&cli).len(), 1, "다른 설정은 끄지 않음");
    assert!(ts.read_owned().is_none());

    // 끄기 실패: 기록을 남겨 다음에 다시 시도한다.
    fs::write(data.join(OWNED_FILE), &owned).unwrap();
    serve_json(&cli, &[(8443, OUR_PROXY)]);
    fs::write(cli.join("fail"), "").unwrap();
    let outcome = ts.sync(None);
    assert!(outcome.message.unwrap().contains("serve 실패"));
    assert!(ts.read_owned().is_some());
    assert!(
        log_lines(&cli).iter().all(|line| !line.contains("reset")),
        "reset 금지"
    );
}

#[test]
fn tailscale_port_change_turns_previous_port_off() {
    let (cli, _data, ts) = tailscale_fixture();
    serve_json(&cli, &[]);
    assert_eq!(ts.sync(Some(8443)).state, ShareState::On);
    serve_json(&cli, &[(8443, OUR_PROXY)]);
    let outcome = ts.sync(Some(9443));
    assert_eq!(outcome.state, ShareState::On);
    assert_eq!(
        outcome.url.as_deref(),
        Some("https://mac.tail1234.ts.net:9443")
    );
    assert_eq!(
        log_lines(&cli),
        [
            format!("serve --bg --yes --https=8443 {OUR_PROXY}"),
            "serve --yes --https=8443 off".to_string(),
            format!("serve --bg --yes --https=9443 {OUR_PROXY}"),
        ]
    );
    assert_eq!(ts.read_owned().unwrap().port, 9443);
}

#[test]
fn tailscale_reports_missing_cli_and_stopped_backend() {
    let dir = temp("ts-missing");
    let ts = tailscale::Tailscale::new(Some(dir.join("none")), &dir, OUR_PORT);
    let outcome = ts.sync(Some(8443));
    assert_eq!(outcome.state, ShareState::Error);
    assert!(outcome.message.unwrap().contains("실행 실패"));

    let (cli, _data, ts) = tailscale_fixture();
    fs::write(
        cli.join("status.json"),
        r#"{"BackendState":"Stopped","Self":{"DNSName":""}}"#,
    )
    .unwrap();
    let outcome = ts.sync(Some(8443));
    assert_eq!(outcome.state, ShareState::Error);
    assert!(outcome.message.unwrap().contains("Stopped"));
    assert!(log_lines(&cli).is_empty());
}

#[test]
fn tailscale_parses_status_and_serve_json() {
    assert_eq!(
        tailscale::parse_dns_name(
            r#"{"BackendState":"Running","Self":{"DNSName":"example-mac.tail0000.ts.net."}}"#
        )
        .unwrap(),
        "example-mac.tail0000.ts.net"
    );
    let serve = r#"{"TCP":{"443":{"HTTPS":true}},"Web":{"m.ts.net:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:8787"}}}}}"#;
    assert_eq!(
        tailscale::parse_proxy(serve, "m.ts.net", 443)
            .unwrap()
            .as_deref(),
        Some("http://127.0.0.1:8787")
    );
    assert_eq!(
        tailscale::parse_proxy(serve, "m.ts.net", 8443).unwrap(),
        None
    );
    assert_eq!(tailscale::parse_proxy("", "m.ts.net", 443).unwrap(), None);
    assert_eq!(tailscale::parse_proxy("{}", "m.ts.net", 443).unwrap(), None);
    let tcp = r#"{"TCP":{"9000":{"TCPForward":"127.0.0.1:22"}}}"#;
    assert!(
        tailscale::parse_proxy(tcp, "m.ts.net", 9000)
            .unwrap()
            .is_some()
    );
}

#[test]
fn server_shares_switches_port_and_cleans_up_on_stop() {
    let root = temp("e2e");
    let cli_dir = root.join("cli");
    let cli = fake_cli(&cli_dir);
    serve_json(&cli_dir, &[]);
    let videos = root.join("videos");
    fs::create_dir_all(&videos).unwrap();
    set(&root, keys::FOLDER, videos.to_str().unwrap());
    set(&root, keys::SHARE_TAILSCALE, "true");
    set(&root, keys::SHARE_PORT, "8443");
    let server = ShareServer::start_with(
        &root,
        ServerOptions {
            platform: Arc::new(FakeTrash(root.join("trash"))),
            tailscale_cli: Some(cli),
            interval: Duration::from_millis(50),
        },
    )
    .unwrap();
    let proxy = format!("http://127.0.0.1:{}", server.local_port());
    wait_for("공유 켜짐", || {
        read_status(&root).is_some_and(|s| s.share == ShareState::On)
    });
    assert_eq!(
        read_status(&root).unwrap().share_url.as_deref(),
        Some("https://mac.tail1234.ts.net:8443")
    );
    // 가짜 CLI 는 설정을 기억하지 않으므로 켜진 상태를 직접 반영한다.
    serve_json(&cli_dir, &[(8443, &proxy)]);

    set(&root, keys::SHARE_PORT, "9443");
    wait_for("새 포트", || {
        read_status(&root)
            .and_then(|s| s.share_url)
            .is_some_and(|url| url.ends_with(":9443"))
    });
    serve_json(&cli_dir, &[(8443, "http://127.0.0.1:1"), (9443, &proxy)]);
    let lines = log_lines(&cli_dir);
    assert!(
        lines.contains(&"serve --yes --https=8443 off".to_string()),
        "{lines:?}"
    );

    server.stop();
    let lines = log_lines(&cli_dir);
    assert_eq!(lines.last().unwrap(), "serve --yes --https=9443 off");
    assert!(!root.join("data").join(OWNED_FILE).exists());
    assert!(read_status(&root).is_none());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn stop_does_not_hang_on_stalled_download() {
    let (root, videos, server) = library_server();
    // 소켓 버퍼보다 훨씬 큰 영상을 받다가 읽기를 멈춘 클라이언트.
    let file = fs::File::create(videos.join("big.mp4")).unwrap();
    file.set_len(64 * 1024 * 1024).unwrap();
    let mut stream = TcpStream::connect(("127.0.0.1", server.local_port())).unwrap();
    stream
        .write_all(b"GET /videos/big.mp4 HTTP/1.1\r\nHost: x\r\n\r\n")
        .unwrap();
    let mut first = [0u8; 1024];
    let _ = stream.read(&mut first).unwrap();
    let started = Instant::now();
    server.stop();
    assert!(started.elapsed() < Duration::from_secs(5), "stop 이 막힘");
    assert!(read_status(&root).is_none());
    drop(stream);
    let _ = fs::remove_dir_all(root);
}
