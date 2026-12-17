//! 피스 설정. 값은 보드 계약대로 `settings/modules/video-player/<key>` 파일 하나에 하나씩 저장한다.
//! 화면 세션(설정 화면)이 쓰고, 백그라운드 서버가 2초마다 다시 읽는다.

use crate::protocol::parse_servers;
use module_api::Settings;
use std::path::PathBuf;

pub mod keys {
    /// 영상 폴더(절대 경로). 비우면 폴더 없음.
    pub const FOLDER: &str = "folder";
    /// `true` 면 백그라운드 서버를 `tailscale serve` 로 테일넷에 공유한다.
    pub const SHARE_TAILSCALE: &str = "shareTailscale";
    /// `tailscale serve --https=<port>` 에 쓸 포트.
    pub const SHARE_PORT: &str = "sharePort";
    /// 다른 Mac 의 공유 서버 주소(`https://…`). 여러 개면 줄바꿈으로 나눠 저장한다(쓸 때는 쉼표·공백도
    /// 받는다). 비우면 원격 소스 없음. 예전의 주소 하나짜리 값도 그대로 읽는다.
    pub const REMOTE_SERVER: &str = "remoteServer";
    /// 영상이 끝나면 다음 영상을 재생한다. iOS `ios.web.settings` 와 같은 키다.
    pub const AUTOPLAY_NEXT: &str = "autoplayNext";
    /// 영상 생성 스킬: TTS 엔진(`super::TTS_ENGINES` 중 하나).
    pub const TTS_ENGINE: &str = "ttsEngine";
    /// 영상 생성 스킬: 엔진의 목소리 이름. 비우면 엔진 기본 목소리.
    pub const TTS_VOICE: &str = "ttsVoice";
    /// 영상 생성 스킬: 말하기 속도(0.5~2.0).
    pub const TTS_SPEED: &str = "ttsSpeed";
    /// 영상 생성 스킬: 연산 장치(`cpu` 또는 `mps`). 장치를 고를 수 없는 엔진은 무시한다.
    pub const TTS_DEVICE: &str = "ttsDevice";
    /// 영상 생성 스킬: 출력 해상도(`가로x세로`, 예: 1920x1080).
    pub const VIDEO_SIZE: &str = "videoSize";

    pub const ALL: [&str; 10] = [
        FOLDER,
        SHARE_TAILSCALE,
        SHARE_PORT,
        REMOTE_SERVER,
        AUTOPLAY_NEXT,
        TTS_ENGINE,
        TTS_VOICE,
        TTS_SPEED,
        TTS_DEVICE,
        VIDEO_SIZE,
    ];
}

pub const DEFAULT_SHARE_PORT: u16 = 8443;
/// 영상 생성 스킬이 지원하는 TTS 엔진(`setup-env.sh --engine`, `tts.py --engine` 과 같은 이름).
/// `(이름, 화면 표시)`. 첫 항목이 기본값이다.
pub const TTS_ENGINES: [(&str, &str); 4] = [
    ("melotts", "MeloTTS"),
    ("supertonic", "Supertonic"),
    ("kokoro-ko", "Kokoro 한국어(Canora)"),
    ("qwen3", "Qwen3-TTS (MLX)"),
];
pub const DEFAULT_TTS_ENGINE: &str = TTS_ENGINES[0].0;
pub const DEFAULT_TTS_SPEED: &str = "1.0";
pub const DEFAULT_TTS_DEVICE: &str = "cpu";
pub const DEFAULT_VIDEO_SIZE: &str = "1920x1080";
/// 설정 화면이 고르게 하는 해상도. 스킬은 다른 `가로x세로` 값도 받는다.
pub const VIDEO_SIZES: [&str; 3] = ["1920x1080", "1280x720", "1080x1920"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PieceSettings {
    pub folder: Option<PathBuf>,
    pub share_tailscale: bool,
    pub share_port: u16,
    /// 원격 서버 주소들(정규화, 중복 없음, 최대 `protocol::MAX_SERVERS`개). 비면 원격 소스 없음.
    pub remote_servers: Vec<String>,
    pub autoplay_next: bool,
    pub tts_engine: String,
    /// 비어 있으면 엔진 기본 목소리.
    pub tts_voice: String,
    pub tts_speed: String,
    pub tts_device: String,
    pub video_size: String,
}

impl Default for PieceSettings {
    fn default() -> Self {
        Self {
            folder: None,
            share_tailscale: false,
            share_port: DEFAULT_SHARE_PORT,
            remote_servers: Vec::new(),
            autoplay_next: true,
            tts_engine: DEFAULT_TTS_ENGINE.to_string(),
            tts_voice: String::new(),
            tts_speed: DEFAULT_TTS_SPEED.to_string(),
            tts_device: DEFAULT_TTS_DEVICE.to_string(),
            video_size: DEFAULT_VIDEO_SIZE.to_string(),
        }
    }
}

impl PieceSettings {
    /// 읽지 못하거나 형식이 틀린 값은 기본값으로 둔다.
    pub fn read(settings: &dyn Settings) -> Self {
        let get = |key| {
            settings
                .read(key)
                .ok()
                .flatten()
                .filter(|value| !value.is_empty())
        };
        let defaults = Self::default();
        Self {
            folder: get(keys::FOLDER)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute()),
            share_tailscale: get(keys::SHARE_TAILSCALE).is_some_and(|value| value == "true"),
            share_port: get(keys::SHARE_PORT)
                .and_then(|value| value.parse().ok())
                .filter(|port| *port > 0)
                .unwrap_or(defaults.share_port),
            // 잘못된 주소는 빼고 나머지만 쓴다(설정 화면은 저장할 때 거른다).
            remote_servers: get(keys::REMOTE_SERVER)
                .map(|value| parse_servers(&value).0)
                .unwrap_or_default(),
            autoplay_next: get(keys::AUTOPLAY_NEXT).is_none_or(|value| value != "false"),
            tts_engine: get(keys::TTS_ENGINE)
                .filter(|value| is_engine(value))
                .unwrap_or(defaults.tts_engine),
            tts_voice: get(keys::TTS_VOICE)
                .filter(|value| check_voice(value).is_ok())
                .unwrap_or(defaults.tts_voice),
            tts_speed: get(keys::TTS_SPEED)
                .filter(|value| parse_speed(value).is_ok())
                .unwrap_or(defaults.tts_speed),
            tts_device: get(keys::TTS_DEVICE)
                .filter(|value| matches!(value.as_str(), "cpu" | "mps"))
                .unwrap_or(defaults.tts_device),
            video_size: get(keys::VIDEO_SIZE)
                .filter(|value| parse_size(value).is_ok())
                .unwrap_or(defaults.video_size),
        }
    }

    /// 값을 검사해 정규화한 뒤 저장한다. 실패하면 기존 값을 유지한다.
    pub fn write(settings: &dyn Settings, key: &str, value: &str) -> Result<(), String> {
        let value = value.trim();
        let stored = match key {
            keys::FOLDER if value.is_empty() => String::new(),
            keys::FOLDER => {
                let path = PathBuf::from(value);
                if !path.is_absolute() || !path.is_dir() {
                    return Err(format!("폴더를 찾을 수 없음: {value}"));
                }
                value.to_string()
            }
            keys::SHARE_TAILSCALE | keys::AUTOPLAY_NEXT => match value {
                "true" | "false" => value.to_string(),
                _ => return Err(format!("`{key}` 는 true 또는 false 여야 함")),
            },
            keys::SHARE_PORT => match value.parse::<u16>() {
                Ok(port) if port > 0 => port.to_string(),
                _ => return Err("공유 포트는 1~65535 사이 숫자여야 함".to_string()),
            },
            keys::REMOTE_SERVER => {
                let (servers, rejected) = parse_servers(value);
                if let Some((item, error)) = rejected.first() {
                    return Err(format!("{error}: {item}"));
                }
                servers.join("\n")
            }
            keys::TTS_ENGINE if is_engine(value) => value.to_string(),
            keys::TTS_ENGINE => {
                let names: Vec<&str> = TTS_ENGINES.iter().map(|(name, _)| *name).collect();
                return Err(format!("TTS 엔진은 {} 중 하나여야 함", names.join(", ")));
            }
            keys::TTS_VOICE => {
                check_voice(value)?;
                value.to_string()
            }
            keys::TTS_SPEED => {
                parse_speed(value)?;
                value.to_string()
            }
            keys::TTS_DEVICE => match value {
                "cpu" | "mps" => value.to_string(),
                _ => return Err("TTS 장치는 cpu 또는 mps 여야 함".to_string()),
            },
            keys::VIDEO_SIZE => {
                parse_size(value)?;
                value.to_string()
            }
            _ => return Err(format!("알 수 없는 설정 `{key}`")),
        };
        settings.write(key, &stored)
    }
}

fn parse_speed(value: &str) -> Result<f64, String> {
    match value.parse::<f64>() {
        Ok(speed) if (0.5..=2.0).contains(&speed) => Ok(speed),
        _ => Err("TTS 속도는 0.5~2.0 사이 숫자여야 함".to_string()),
    }
}

/// `가로x세로`. 둘 다 짝수(H.264 요구)이고 160~4096 사이여야 한다.
pub fn is_engine(value: &str) -> bool {
    TTS_ENGINES.iter().any(|(name, _)| *name == value)
}

/// 목소리 이름: 비어 있거나 64자 이하의 영문·숫자·`_`·`-`·`.`.
pub fn check_voice(value: &str) -> Result<(), String> {
    if value.len() <= 64
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        Ok(())
    } else {
        Err("목소리 이름은 64자 이하의 영문·숫자·_·-·. 만 쓸 수 있음".to_string())
    }
}

pub fn parse_size(value: &str) -> Result<(u32, u32), String> {
    let error = || "해상도는 1920x1080 형식(짝수, 160~4096)이어야 함".to_string();
    let (width, height) = value.split_once('x').ok_or_else(error)?;
    let parse = |text: &str| {
        text.parse::<u32>()
            .ok()
            .filter(|n| (160..=4096).contains(n) && n % 2 == 0)
    };
    Ok((
        parse(width).ok_or_else(error)?,
        parse(height).ok_or_else(error)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Memory(std::cell::RefCell<std::collections::HashMap<String, String>>);
    impl Settings for Memory {
        fn read(&self, key: &str) -> Result<Option<String>, String> {
            Ok(self.0.borrow().get(key).cloned())
        }
        fn write(&self, key: &str, value: &str) -> Result<(), String> {
            self.0.borrow_mut().insert(key.into(), value.into());
            Ok(())
        }
    }

    #[test]
    fn defaults_validation_and_round_trip() {
        let memory = Memory(Default::default());
        assert_eq!(PieceSettings::read(&memory), PieceSettings::default());
        let dir = std::env::temp_dir();
        PieceSettings::write(&memory, keys::FOLDER, dir.to_str().unwrap()).unwrap();
        PieceSettings::write(&memory, keys::SHARE_TAILSCALE, "true").unwrap();
        PieceSettings::write(&memory, keys::SHARE_PORT, "9443").unwrap();
        PieceSettings::write(&memory, keys::REMOTE_SERVER, "https://m.t.ts.net:8443/").unwrap();
        PieceSettings::write(&memory, keys::AUTOPLAY_NEXT, "false").unwrap();
        let read = PieceSettings::read(&memory);
        assert_eq!(read.folder.as_deref(), Some(dir.as_path()));
        assert!(read.share_tailscale && !read.autoplay_next);
        assert_eq!(read.share_port, 9443);
        assert_eq!(read.remote_servers, ["https://m.t.ts.net:8443"]);
        PieceSettings::write(
            &memory,
            keys::REMOTE_SERVER,
            "https://a.t.ts.net:8443, https://b.t.ts.net:8443\nhttps://a.t.ts.net:8443/",
        )
        .unwrap();
        assert_eq!(
            memory.read(keys::REMOTE_SERVER).unwrap().as_deref(),
            Some("https://a.t.ts.net:8443\nhttps://b.t.ts.net:8443")
        );
        assert_eq!(PieceSettings::read(&memory).remote_servers.len(), 2);
        assert!(
            PieceSettings::write(&memory, keys::REMOTE_SERVER, "https://a.t.ts.net x").is_err()
        );
        // 손으로 고친 파일의 잘못된 줄은 읽을 때 건너뛴다.
        memory
            .write(keys::REMOTE_SERVER, "nope\nhttps://c.t.ts.net")
            .unwrap();
        assert_eq!(
            PieceSettings::read(&memory).remote_servers,
            ["https://c.t.ts.net"]
        );
        PieceSettings::write(&memory, keys::REMOTE_SERVER, "").unwrap();
        assert!(PieceSettings::read(&memory).remote_servers.is_empty());
        assert!(PieceSettings::write(&memory, keys::SHARE_PORT, "0").is_err());
        assert!(PieceSettings::write(&memory, keys::FOLDER, "relative").is_err());
        assert!(PieceSettings::write(&memory, keys::REMOTE_SERVER, "ftp://x").is_err());
        assert!(PieceSettings::write(&memory, "other", "1").is_err());
        PieceSettings::write(&memory, keys::TTS_SPEED, "1.2").unwrap();
        PieceSettings::write(&memory, keys::TTS_DEVICE, "mps").unwrap();
        PieceSettings::write(&memory, keys::VIDEO_SIZE, "1080x1920").unwrap();
        let read = PieceSettings::read(&memory);
        assert_eq!(
            (read.tts_speed.as_str(), read.tts_device.as_str()),
            ("1.2", "mps")
        );
        assert_eq!(read.video_size, "1080x1920");
        assert!(PieceSettings::write(&memory, keys::TTS_SPEED, "3").is_err());
        assert!(PieceSettings::write(&memory, keys::VIDEO_SIZE, "1921x1080").is_err());
        PieceSettings::write(&memory, keys::TTS_ENGINE, "supertonic").unwrap();
        PieceSettings::write(&memory, keys::TTS_VOICE, "F1").unwrap();
        let read = PieceSettings::read(&memory);
        assert_eq!(
            (read.tts_engine.as_str(), read.tts_voice.as_str()),
            ("supertonic", "F1")
        );
        assert!(PieceSettings::write(&memory, keys::TTS_ENGINE, "say").is_err());
        assert!(PieceSettings::write(&memory, keys::TTS_VOICE, "a b").is_err());
        PieceSettings::write(&memory, keys::TTS_VOICE, "").unwrap();
        assert_eq!(PieceSettings::read(&memory).tts_voice, "");
        PieceSettings::write(&memory, keys::FOLDER, "").unwrap();
        assert_eq!(PieceSettings::read(&memory).folder, None);
    }
}
