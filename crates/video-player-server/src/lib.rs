//! 공개 API 자리표시(계약). 구현은 서버 워커가 채운다. 서명은 바꾸지 않는다.

use std::path::Path;

pub mod platform {
    //! 호스트 플랫폼 기능: `video_player::Platform` 구현.
    use std::path::Path;

    /// HTTP(S) 는 `/usr/bin/curl`, 휴지통은 `NSFileManager.trashItemAtURL` 로 처리한다.
    #[derive(Clone, Copy, Debug, Default)]
    pub struct HostPlatform;

    impl video_player::Platform for HostPlatform {
        fn request(
            &self,
            _method: &str,
            _url: &str,
            _body: Option<&[u8]>,
        ) -> Result<Vec<u8>, String> {
            Err("미구현".to_string())
        }

        fn trash(&self, _path: &Path) -> Result<(), String> {
            Err("미구현".to_string())
        }
    }
}

/// 백그라운드 공유 서버. `root` 는 보드가 준 피스 데이터 폴더다.
pub struct ShareServer;

impl ShareServer {
    /// 서버를 시작한다. 실패하면 사람이 읽을 오류.
    pub fn start(_root: &Path) -> Result<Self, String> {
        Err("미구현".to_string())
    }

    /// `127.0.0.1` 에서 듣는 포트.
    pub fn local_port(&self) -> u16 {
        0
    }

    /// 서버를 멈추고 이 서버가 연 `tailscale serve` 설정을 지운다.
    pub fn stop(self) {}
}
