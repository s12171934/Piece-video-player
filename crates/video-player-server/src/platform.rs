//! 호스트 플랫폼 기능: `video_player::Platform` 구현.

use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
use video_player::protocol::ApiError;

const CURL: &str = "/usr/bin/curl";
/// `-w` 로 본문 뒤에 붙이는 상태 코드 표시.
const STATUS_MARKER: &str = "\n__video_player_status__:";

/// HTTP(S) 는 `/usr/bin/curl`, 휴지통은 `NSFileManager.trashItemAtURL` 로 처리한다.
#[derive(Clone, Copy, Debug, Default)]
pub struct HostPlatform;

impl video_player::Platform for HostPlatform {
    fn request(&self, method: &str, url: &str, body: Option<&[u8]>) -> Result<Vec<u8>, String> {
        let mut command = Command::new(CURL);
        command
            .args(["-sS", "--max-time", "20", "-X", method])
            .args(["-w", &format!("{STATUS_MARKER}%{{http_code}}")]);
        if body.is_some() {
            command.args([
                "-H",
                "Content-Type: application/json",
                "--data-binary",
                "@-",
            ]);
        }
        command
            .arg("--")
            .arg(url)
            .stdin(if body.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command
            .spawn()
            .map_err(|e| format!("curl 을 실행하지 못함: {e}"))?;
        if let (Some(body), Some(mut stdin)) = (body, child.stdin.take()) {
            // 실패하면 curl 이 오류를 낸다. 여기서는 무시하고 결과로 판단한다.
            let _ = stdin.write_all(body);
        }
        let output = child
            .wait_with_output()
            .map_err(|e| format!("curl 실행 실패: {e}"))?;
        if !output.status.success() {
            return Err(curl_error(
                output.status.code(),
                &String::from_utf8_lossy(&output.stderr),
            ));
        }
        parse_response(&output.stdout)
    }

    fn trash(&self, path: &Path) -> Result<(), String> {
        trash_item(path)
    }
}

/// curl 표준 출력(본문 + 상태 표시)을 결과로 바꾼다.
fn parse_response(stdout: &[u8]) -> Result<Vec<u8>, String> {
    let marker = STATUS_MARKER.as_bytes();
    let split = stdout
        .windows(marker.len())
        .rposition(|window| window == marker)
        .ok_or("서버 응답을 해석하지 못함")?;
    let body = stdout[..split].to_vec();
    let code: u16 = String::from_utf8_lossy(&stdout[split + marker.len()..])
        .trim()
        .parse()
        .map_err(|_| "서버 응답 상태를 해석하지 못함".to_string())?;
    if (200..300).contains(&code) {
        return Ok(body);
    }
    match serde_json::from_slice::<ApiError>(&body) {
        Ok(error) if !error.error.is_empty() => Err(error.error),
        _ => Err(format!("HTTP {code}")),
    }
}

fn curl_error(code: Option<i32>, stderr: &str) -> String {
    let detail = stderr.trim().trim_start_matches("curl: ");
    let reason = match code {
        Some(6) => "서버 이름을 찾을 수 없음",
        Some(7) => "서버에 연결할 수 없음",
        Some(28) => "응답 시간이 초과됨",
        Some(35 | 51 | 58 | 60) => "보안 연결(HTTPS)에 실패함",
        _ => "요청 실패",
    };
    if detail.is_empty() {
        reason.to_string()
    } else {
        format!("{reason}: {detail}")
    }
}

#[cfg(target_os = "macos")]
fn trash_item(path: &Path) -> Result<(), String> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    let text = path
        .to_str()
        .ok_or_else(|| format!("경로를 해석할 수 없음: {}", path.display()))?;
    let url = NSURL::fileURLWithPath(&NSString::from_str(text));
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|error| format!("휴지통으로 옮기지 못함: {}", error.localizedDescription()))
}

#[cfg(not(target_os = "macos"))]
fn trash_item(_path: &Path) -> Result<(), String> {
    Err("이 운영체제에서는 휴지통을 쓸 수 없음".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use video_player::Platform;

    #[test]
    fn parses_curl_output_and_errors() {
        let ok = format!("{{\"a\":1}}{STATUS_MARKER}200");
        assert_eq!(parse_response(ok.as_bytes()).unwrap(), b"{\"a\":1}");
        let api = format!("{{\"error\":\"영상을 찾을 수 없음: x\"}}{STATUS_MARKER}404");
        assert_eq!(
            parse_response(api.as_bytes()).unwrap_err(),
            "영상을 찾을 수 없음: x"
        );
        let plain = format!("oops{STATUS_MARKER}502");
        assert_eq!(parse_response(plain.as_bytes()).unwrap_err(), "HTTP 502");
        assert!(curl_error(Some(7), "curl: (7) Failed").starts_with("서버에 연결할 수 없음"));
    }

    #[test]
    fn request_reports_connection_failure_in_korean() {
        // 닫힌 포트: 바로 연결 거부된다.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let error = HostPlatform
            .request("GET", &format!("http://127.0.0.1:{port}/api/library"), None)
            .unwrap_err();
        assert!(error.starts_with("서버에 연결할 수 없음"), "{error}");
    }

    /// 실제 macOS 휴지통에 작은 파일을 남기므로 기본으로는 돌리지 않는다(`--ignored`).
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn trash_moves_file_out_of_place() {
        let dir = std::env::temp_dir().join(format!("vps-trash-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("휴지통 시험.txt");
        std::fs::write(&file, b"x").unwrap();
        HostPlatform.trash(&file).unwrap();
        assert!(!file.exists());
        assert!(HostPlatform.trash(&dir.join("없음.txt")).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
