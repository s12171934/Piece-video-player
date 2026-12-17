//! `AVPlayer` 의 시간 API. `CMTime` 은 CoreMedia 값 구조체라 바인딩 크레이트 없이 같은 배치로 둔다.

use block2::RcBlock;
use objc2::{Encode, Encoding, msg_send, rc::Retained, runtime::AnyObject};
use objc2_av_foundation::AVPlayer;
use std::ptr;

/// CoreMedia `CMTime`(`{?=qiIq}`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}

unsafe impl Encode for CMTime {
    const ENCODING: Encoding = Encoding::Struct(
        "?",
        &[i64::ENCODING, i32::ENCODING, u32::ENCODING, i64::ENCODING],
    );
}

/// `kCMTimeFlags_Valid`.
const VALID: u32 = 1;
const TIMESCALE: i32 = 1000;

impl CMTime {
    pub(crate) fn from_seconds(seconds: f64) -> Self {
        Self {
            value: (seconds.max(0.0) * f64::from(TIMESCALE)).round() as i64,
            timescale: TIMESCALE,
            flags: VALID,
            epoch: 0,
        }
    }

    /// 유효하지 않으면 `None`.
    pub(crate) fn seconds(self) -> Option<f64> {
        (self.flags & VALID != 0 && self.timescale > 0)
            .then(|| self.value as f64 / f64::from(self.timescale))
    }
}

/// 허용 오차 0 으로 정확히 그 시간으로 옮긴다.
pub(crate) fn seek_exact(player: &AVPlayer, seconds: f64) {
    let zero = CMTime::from_seconds(0.0);
    let time = CMTime::from_seconds(seconds);
    unsafe {
        let _: () =
            msg_send![player, seekToTime: time, toleranceBefore: zero, toleranceAfter: zero];
    }
}

/// 재생 위치가 바뀔 때 `interval` 초마다 메인 큐에서 `tick(초)` 를 부른다. 돌려준 토큰은
/// `remove_time_observer` 로 지워야 한다.
pub(crate) fn add_time_observer(
    player: &AVPlayer,
    interval: f64,
    tick: impl Fn(f64) + 'static,
) -> Retained<AnyObject> {
    let block = RcBlock::new(move |time: CMTime| {
        if let Some(seconds) = time.seconds() {
            tick(seconds);
        }
    });
    let queue: *mut AnyObject = ptr::null_mut();
    unsafe {
        msg_send![
            player,
            addPeriodicTimeObserverForInterval: CMTime::from_seconds(interval),
            queue: queue,
            usingBlock: &*block
        ]
    }
}

pub(crate) fn remove_time_observer(player: &AVPlayer, token: &AnyObject) {
    unsafe {
        let _: () = msg_send![player, removeTimeObserver: token];
    }
}

/// `mm:ss`(한 시간이 넘으면 `h:mm:ss`).
pub(crate) fn clock(seconds: f64) -> String {
    let total = seconds.max(0.0).floor() as u64;
    let (hours, minutes, seconds) = (total / 3600, total / 60 % 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_and_time_round_trip() {
        assert_eq!(clock(0.0), "00:00");
        assert_eq!(clock(75.9), "01:15");
        assert_eq!(clock(3725.0), "1:02:05");
        assert_eq!(CMTime::from_seconds(12.5).seconds(), Some(12.5));
        let invalid = CMTime {
            value: 1,
            timescale: 1,
            flags: 0,
            epoch: 0,
        };
        assert_eq!(invalid.seconds(), None);
    }
}
