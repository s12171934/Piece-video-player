//! 수동 확인용: `cargo run -p video-player-server --example serve -- <피스 데이터 폴더>`.
//! tailscale CLI 경로를 없는 파일로 지정해 실제 `tailscale serve` 설정은 건드리지 않는다.
//! 표준 입력이 닫히거나 줄을 받으면 멈춘다.

use std::{io::BufRead, path::PathBuf};
use video_player_server::{ServerOptions, ShareServer};

fn main() {
    let root = PathBuf::from(std::env::args().nth(1).expect("피스 데이터 폴더 경로"));
    let options = ServerOptions {
        tailscale_cli: Some(PathBuf::from("/nonexistent/tailscale")),
        ..ServerOptions::default()
    };
    let server = ShareServer::start_with(&root, options).expect("서버 시작");
    println!("port={}", server.local_port());
    let _ = std::io::stdin().lock().lines().next();
    server.stop();
    println!("stopped");
}
