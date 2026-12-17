//! Video Player 테스트 호스트. 보드 없이 런타임(`video-player-piece-runtime`)을 같은 프로세스에서 불러
//! 보드와 같은 순서로 실행 인터페이스를 호출한다. 모듈은 런타임 안의 `module-host` 대역 위에서 돈다.
//!
//! ```text
//! cargo run -p video-player-harness -- [--data-dir <폴더>] [--folder <영상 폴더>] [--no-background]
//! ```
//!
//! - 메인 화면(`view`)과 설정 화면(`settings_view`)을 각각 창으로 띄운다. 설정 창은 메뉴 "설정…"(⌘,)으로 다시 연다.
//! - 기본으로 백그라운드 공유 서버(`background_start`)도 같은 프로세스에서 돌린다. 설정에서 Tailscale 공유를 켜면
//!   실제 `tailscale serve` 가 `sharePort`(기본 8443)에 켜진다.
//! - 메인 창을 닫거나 ⌘Q 로 끝내면 `stop`·`background_stop` 을 부른다.

#[cfg(target_os = "macos")]
mod app;

pub const USAGE: &str =
    "사용법: video-player-harness [--data-dir <폴더>] [--folder <영상 폴더>] [--no-background]
  --data-dir       피스 데이터 폴더 (기본: ~/Library/Application Support/video-player-harness)
  --folder         시작 전에 피스 설정 `folder` 를 이 폴더로 쓴다
  --no-background  백그라운드 공유 서버를 띄우지 않는다";

pub struct Options {
    pub data_dir: std::path::PathBuf,
    pub folder: Option<std::path::PathBuf>,
    pub background: bool,
}

fn parse() -> Result<Options, String> {
    let home = std::env::var_os("HOME").ok_or("HOME 이 없음")?;
    let mut options = Options {
        data_dir: std::path::Path::new(&home)
            .join("Library/Application Support/video-player-harness"),
        folder: None,
        background: true,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} 에 값이 필요함"));
        match arg.as_str() {
            "--data-dir" => options.data_dir = value()?.into(),
            "--folder" => {
                let folder = std::path::PathBuf::from(value()?);
                options.folder = Some(
                    std::fs::canonicalize(&folder)
                        .map_err(|e| format!("{}: {e}", folder.display()))?,
                );
            }
            "--no-background" => options.background = false,
            "-h" | "--help" => return Err(String::new()),
            other => return Err(format!("알 수 없는 인자: {other}")),
        }
    }
    std::fs::create_dir_all(&options.data_dir)
        .map_err(|e| format!("{}: {e}", options.data_dir.display()))?;
    options.data_dir = std::fs::canonicalize(&options.data_dir).map_err(|e| e.to_string())?;
    Ok(options)
}

fn main() {
    let options = match parse() {
        Ok(options) => options,
        Err(error) => {
            if !error.is_empty() {
                eprintln!("{error}\n");
            }
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };
    #[cfg(target_os = "macos")]
    if let Err(error) = app::run(options) {
        eprintln!("[harness] 실패: {error}");
        std::process::exit(1);
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = options;
        eprintln!("macOS 전용입니다.");
        std::process::exit(1);
    }
}
