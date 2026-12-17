//! `tailscale serve` 연결. 이 서버가 연 설정만 켜고 끈다.
//!
//! - 켤 때 기록한 `{port, proxy}` 를 기능 데이터 폴더의 `tailscale-serve.json` 에 둔다(소유 기록).
//! - 포트에 다른 설정이 있고 소유 기록과도 다르면 덮어쓰지 않는다.
//! - 끌 때는 현재 설정이 소유 기록과 같을 때만 그 포트 하나를 끈다. `serve reset` 은 쓰지 않는다.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use video_player::protocol::ShareState;

/// 테스트·문제 해결용으로 CLI 경로를 덮어쓰는 환경변수.
pub const CLI_ENV: &str = "VIDEO_PLAYER_TAILSCALE";
pub const CLI_CANDIDATES: [&str; 3] = [
    "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
    "/opt/homebrew/bin/tailscale",
    "/usr/local/bin/tailscale",
];
/// 소유 기록 파일(기능 데이터 폴더 안).
pub const OWNED_FILE: &str = "tailscale-serve.json";
const COMMAND_TIMEOUT: Duration = Duration::from_secs(20);

/// 환경변수 → 앱 번들 → Homebrew → /usr/local 순서로 CLI 를 찾는다.
pub fn find_cli() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(CLI_ENV).filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(path));
    }
    CLI_CANDIDATES
        .iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Owned {
    pub port: u16,
    pub proxy: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShareOutcome {
    pub state: ShareState,
    pub url: Option<String>,
    pub message: Option<String>,
}

impl ShareOutcome {
    fn error(message: impl Into<String>) -> Self {
        Self {
            state: ShareState::Error,
            url: None,
            message: Some(message.into()),
        }
    }
}

pub struct Tailscale {
    /// `None` 이면 매번 `find_cli` 로 찾는다.
    cli: Option<PathBuf>,
    data_dir: PathBuf,
    /// 이 서버의 주소(`http://127.0.0.1:<local_port>`).
    proxy: String,
}

impl Tailscale {
    pub fn new(cli: Option<PathBuf>, data_dir: &Path, local_port: u16) -> Self {
        Self {
            cli,
            data_dir: data_dir.to_path_buf(),
            proxy: format!("http://127.0.0.1:{local_port}"),
        }
    }

    fn owned_path(&self) -> PathBuf {
        self.data_dir.join(OWNED_FILE)
    }

    pub fn read_owned(&self) -> Option<Owned> {
        let text = fs::read_to_string(self.owned_path()).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn write_owned(&self, owned: &Owned) -> Result<(), String> {
        let text = serde_json::to_string_pretty(owned).map_err(|e| e.to_string())?;
        crate::write_atomic(&self.owned_path(), text.as_bytes())
    }

    fn remove_owned(&self) {
        let _ = fs::remove_file(self.owned_path());
    }

    fn cli(&self) -> Result<PathBuf, String> {
        self.cli.clone().or_else(find_cli).ok_or_else(|| {
            "Tailscale CLI 를 찾을 수 없음 — Tailscale 앱을 설치하거나 VIDEO_PLAYER_TAILSCALE 로 경로를 지정하세요"
                .to_string()
        })
    }

    /// `want` 포트로 공유(또는 `None` 이면 공유 해제)하도록 맞춘다.
    pub fn sync(&self, want: Option<u16>) -> ShareOutcome {
        let owned = self.read_owned();
        let Some(port) = want else {
            if owned.is_some()
                && let Err(error) = self.release()
            {
                return ShareOutcome {
                    message: Some(format!("이전 공유를 끄지 못함: {error}")),
                    ..ShareOutcome::default()
                };
            }
            return ShareOutcome::default();
        };
        if owned.as_ref().is_some_and(|owned| owned.port != port)
            && let Err(error) = self.release()
        {
            return ShareOutcome::error(format!("이전 공유 포트를 끄지 못함: {error}"));
        }
        match self.share(port) {
            Ok(url) => ShareOutcome {
                state: ShareState::On,
                url: Some(url),
                message: None,
            },
            Err(error) => ShareOutcome::error(error),
        }
    }

    fn share(&self, port: u16) -> Result<String, String> {
        let cli = self.cli()?;
        let dns = dns_name(&cli)?;
        let url = share_url(&dns, port);
        let current = current_proxy(&cli, &dns, port)?;
        let mine = Owned {
            port,
            proxy: self.proxy.clone(),
        };
        if current.as_deref() == Some(self.proxy.as_str()) {
            if self.read_owned().as_ref() != Some(&mine) {
                self.write_owned(&mine)?;
            }
            return Ok(url);
        }
        if let Some(other) = current {
            let ours_before = self
                .read_owned()
                .is_some_and(|owned| owned.port == port && owned.proxy == other);
            if !ours_before {
                return Err(format!(
                    "포트 {port} 은(는) 다른 tailscale serve 설정이 사용 중({other}) — 설정에서 공유 포트를 바꾸세요"
                ));
            }
        }
        run(
            &cli,
            &[
                "serve",
                "--bg",
                "--yes",
                &format!("--https={port}"),
                &self.proxy,
            ],
        )
        .map_err(|error| format!("tailscale serve 를 켜지 못함: {error}"))?;
        self.write_owned(&mine)?;
        Ok(url)
    }

    /// 소유 기록의 포트를 끈다. 현재 설정이 기록과 같을 때만 끄고, 기록은 지운다.
    pub fn release(&self) -> Result<(), String> {
        let Some(owned) = self.read_owned() else {
            return Ok(());
        };
        let cli = self.cli()?;
        let dns = dns_name(&cli)?;
        if current_proxy(&cli, &dns, owned.port)?.as_deref() == Some(owned.proxy.as_str()) {
            run(
                &cli,
                &["serve", "--yes", &format!("--https={}", owned.port), "off"],
            )
            .map_err(|error| format!("tailscale serve 를 끄지 못함: {error}"))?;
        }
        self.remove_owned();
        Ok(())
    }
}

pub fn share_url(dns: &str, port: u16) -> String {
    if port == 443 {
        format!("https://{dns}")
    } else {
        format!("https://{dns}:{port}")
    }
}

/// `status --json` 에서 이 기기의 DNS 이름(끝 `.` 제거)을 얻는다. 실행 중이 아니면 오류.
fn dns_name(cli: &Path) -> Result<String, String> {
    let text = run(cli, &["status", "--json"])
        .map_err(|error| format!("Tailscale 상태를 읽지 못함: {error}"))?;
    parse_dns_name(&text)
}

pub fn parse_dns_name(text: &str) -> Result<String, String> {
    let status: Value = serde_json::from_str(text)
        .map_err(|_| "Tailscale 상태(JSON)를 해석하지 못함".to_string())?;
    let state = status["BackendState"].as_str().unwrap_or("");
    if state != "Running" {
        return Err(format!(
            "Tailscale 이 연결되어 있지 않음(상태: {}) — Tailscale 에 로그인하고 연결하세요",
            if state.is_empty() {
                "알 수 없음"
            } else {
                state
            }
        ));
    }
    let dns = status["Self"]["DNSName"]
        .as_str()
        .unwrap_or("")
        .trim_end_matches('.');
    if dns.is_empty() {
        return Err("Tailscale 기기 이름(DNSName)을 찾을 수 없음 — MagicDNS 를 켜세요".to_string());
    }
    Ok(dns.to_string())
}

fn current_proxy(cli: &Path, dns: &str, port: u16) -> Result<Option<String>, String> {
    let text = run(cli, &["serve", "status", "--json"])
        .map_err(|error| format!("tailscale serve 상태를 읽지 못함: {error}"))?;
    parse_proxy(&text, dns, port)
}

/// `serve status --json` 의 `Web["<dns>:<port>"].Handlers["/"].Proxy`. 설정이 없으면 `None`.
/// 포트에 프록시가 아닌 설정(파일·텍스트·TCP 전달)이 있으면 그 설명을 값으로 돌려준다.
pub fn parse_proxy(text: &str, dns: &str, port: u16) -> Result<Option<String>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let config: Value = serde_json::from_str(text)
        .map_err(|_| "tailscale serve 상태(JSON)를 해석하지 못함".to_string())?;
    let handler = &config["Web"][format!("{dns}:{port}")]["Handlers"]["/"];
    if let Some(proxy) = handler["Proxy"].as_str() {
        return Ok(Some(proxy.to_string()));
    }
    if !handler.is_null() {
        return Ok(Some(format!("프록시가 아닌 설정 {handler}")));
    }
    let tcp = &config["TCP"][port.to_string()];
    if tcp["TCPForward"].is_string() {
        return Ok(Some(format!("TCP 전달 {}", tcp["TCPForward"])));
    }
    Ok(None)
}

/// CLI 를 실행해 표준 출력을 돌려준다. 시간이 넘으면 종료시킨다.
fn run(cli: &Path, args: &[&str]) -> Result<String, String> {
    let mut child = Command::new(cli)
        .args(args)
        // 앱 번들의 `Tailscale` 실행 파일은 터미널이 없으면(launchd 의 백그라운드 서비스 등) GUI 로 뜨려다
        // "The Tailscale GUI failed to start" 를 출력한다. 이 변수가 있으면 항상 CLI 로 동작한다.
        .env("TAILSCALE_BE_CLI", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{} 실행 실패: {e}", cli.display()))?;
    let readers = [
        child.stdout.take().map(|mut out| {
            thread::spawn(move || {
                let mut text = String::new();
                let _ = out.read_to_string(&mut text);
                text
            })
        }),
        child.stderr.take().map(|mut err| {
            thread::spawn(move || {
                let mut text = String::new();
                let _ = err.read_to_string(&mut text);
                text
            })
        }),
    ];
    let deadline = Instant::now() + COMMAND_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("응답 시간이 초과됨".to_string());
            }
            Err(error) => return Err(error.to_string()),
        }
    };
    let [stdout, stderr] =
        readers.map(|reader| reader.and_then(|r| r.join().ok()).unwrap_or_default());
    if status.success() {
        Ok(stdout)
    } else {
        let detail = stderr.trim();
        let detail = if detail.is_empty() {
            stdout.trim()
        } else {
            detail
        };
        Err(format!(
            "종료 코드 {}{}",
            status.code().unwrap_or(-1),
            if detail.is_empty() {
                String::new()
            } else {
                format!(": {detail}")
            }
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 실제 tailscale 에 읽기 전용 명령(`status --json`, `serve status --json`)만 실행해
    /// 해석이 실제 출력과 맞는지 본다. 설정은 바꾸지 않는다. `--ignored` 로 실행.
    #[test]
    #[ignore]
    fn real_tailscale_read_only() {
        let cli = find_cli().expect("tailscale CLI");
        let dns = dns_name(&cli).expect("DNS 이름");
        println!("cli={} dns={dns}", cli.display());
        assert!(dns.ends_with(".ts.net") && !dns.ends_with('.'));
        let text = run(&cli, &["serve", "status", "--json"]).expect("serve status");
        for port in [443, 8443, 8765] {
            println!("port {port}: {:?}", parse_proxy(&text, &dns, port).unwrap());
        }
    }
}
