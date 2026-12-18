//! 영상 생성 도구. 저장소의 `skills/video-player-generate/` 를 런타임에 내장해 피스 데이터 폴더의
//! `skills/video-player-generate/` 에 풀고(설치한 피스에는 소스 체크아웃이 없다), 그 안의 스크립트를 실행한다.
//! 스크립트는 `VIDEO_PLAYER_DATA`(피스 데이터 폴더)로 보드 설정(`settings/modules/video-player/*`)을 읽는다.

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

pub const SKILL_NAME: &str = "video-player-generate";

/// (상대 경로, 내용, 실행 권한). 파일을 더하거나 빼면 이 목록과 저장소의 스킬 폴더를 함께 바꾼다.
pub const SKILL_FILES: [(&str, &str, bool); 9] = [
    (
        "SKILL.md",
        include_str!("../../../skills/video-player-generate/SKILL.md"),
        false,
    ),
    (
        "scripts/setup-env.sh",
        include_str!("../../../skills/video-player-generate/scripts/setup-env.sh"),
        true,
    ),
    (
        "scripts/tts.py",
        include_str!("../../../skills/video-player-generate/scripts/tts.py"),
        true,
    ),
    (
        "scripts/make_video.py",
        include_str!("../../../skills/video-player-generate/scripts/make_video.py"),
        true,
    ),
    (
        "scripts/slides.py",
        include_str!("../../../skills/video-player-generate/scripts/slides.py"),
        false,
    ),
    (
        "scripts/cdp.py",
        include_str!("../../../skills/video-player-generate/scripts/cdp.py"),
        false,
    ),
    (
        "scripts/bgm.py",
        include_str!("../../../skills/video-player-generate/scripts/bgm.py"),
        true,
    ),
    (
        "scripts/link-skill.sh",
        include_str!("../../../skills/video-player-generate/scripts/link-skill.sh"),
        true,
    ),
    (
        "examples/scenes.json",
        include_str!("../../../skills/video-player-generate/examples/scenes.json"),
        false,
    ),
];

/// 설정 화면의 도구 버튼.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolCommand {
    /// 환경(`setup-env.sh --check`)과 스킬 링크(`link-skill.sh --check`) 상태를 읽는다.
    Status,
    /// 터미널에서 `setup-env.sh` 를 실행한다(진행이 길고 내려받기가 있어 사용자가 본다).
    Setup,
    /// `~/.claude/skills`·`~/.agents/skills` 에 스킬 링크를 만든다.
    Link,
    /// 이 피스가 만든 스킬 링크만 지운다.
    Unlink,
    /// Finder 로 스킬 폴더를 연다.
    OpenFolder,
}

impl ToolCommand {
    /// `Payload::Choice` 값.
    pub const CHOICES: &'static [&'static str] =
        &["status", "setup", "link", "unlink", "open-folder"];

    pub fn from_choice(choice: &str) -> Option<Self> {
        Some(match choice {
            "status" => Self::Status,
            "setup" => Self::Setup,
            "link" => Self::Link,
            "unlink" => Self::Unlink,
            "open-folder" => Self::OpenFolder,
            _ => return None,
        })
    }
}

pub fn skill_dir(root: &Path) -> PathBuf {
    root.join("skills").join(SKILL_NAME)
}

/// 내장 파일을 `root/skills/video-player-generate/` 에 쓴다. 내용이 같으면 건드리지 않는다.
pub fn install_skill(root: &Path) -> Result<PathBuf, String> {
    let dir = skill_dir(root);
    for (relative, content, executable) in SKILL_FILES {
        let path = dir.join(relative);
        if fs::read_to_string(&path).is_ok_and(|current| current == content) {
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("도구 폴더 생성 실패: {e}"))?;
        }
        let tmp = path.with_file_name(format!(
            ".{}.tmp",
            path.file_name().unwrap_or_default().to_string_lossy()
        ));
        fs::write(&tmp, content).map_err(|e| format!("도구 설치 실패({relative}): {e}"))?;
        let mode = if executable { 0o755 } else { 0o644 };
        fs::set_permissions(&tmp, fs::Permissions::from_mode(mode))
            .map_err(|e| format!("도구 권한 설정 실패({relative}): {e}"))?;
        fs::rename(&tmp, &path).map_err(|e| format!("도구 설치 실패({relative}): {e}"))?;
    }
    Ok(dir)
}

fn script(root: &Path, name: &str) -> Command {
    let mut command = Command::new("/bin/bash");
    command
        .arg(skill_dir(root).join("scripts").join(name))
        .env("VIDEO_PLAYER_DATA", root);
    command
}

fn output_text(output: std::process::Output) -> String {
    let mut text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stderr.trim().is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(stderr.trim());
    }
    text
}

/// 작업 스레드에서 부른다. 사용자에게 보일 결과 문장을 돌려준다.
pub fn run(root: &Path, command: ToolCommand) -> Result<String, String> {
    let dir = install_skill(root)?;
    match command {
        ToolCommand::Status => {
            let env = script(root, "setup-env.sh").arg("--check").output();
            let links = script(root, "link-skill.sh").arg("--check").output();
            let env = env
                .map(output_text)
                .map_err(|e| format!("환경 확인 실패: {e}"))?;
            let links = links
                .map(output_text)
                .map_err(|e| format!("링크 확인 실패: {e}"))?;
            Ok(format!("{env}\n{links}"))
        }
        ToolCommand::Setup => {
            let status = Command::new("/usr/bin/open")
                .args(["-a", "Terminal"])
                .arg(dir.join("scripts/setup-env.sh"))
                .status()
                .map_err(|e| format!("터미널을 열 수 없음: {e}"))?;
            if status.success() {
                Ok("터미널에서 환경 세팅을 시작했습니다. 끝나면 상태 확인을 누르세요.".to_string())
            } else {
                Err("터미널을 열 수 없음".to_string())
            }
        }
        ToolCommand::Link | ToolCommand::Unlink => {
            let mut command_line = script(root, "link-skill.sh");
            if command == ToolCommand::Unlink {
                command_line.arg("--unlink");
            }
            let output = command_line
                .output()
                .map_err(|e| format!("스킬 링크 실행 실패: {e}"))?;
            let success = output.status.success();
            let text = output_text(output);
            if success { Ok(text) } else { Err(text) }
        }
        ToolCommand::OpenFolder => Command::new("/usr/bin/open")
            .arg(&dir)
            .status()
            .map_err(|e| format!("폴더를 열 수 없음: {e}"))
            .map(|_| format!("스킬 폴더: {}", dir.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installs_embedded_skill_files_once() {
        let root = std::env::temp_dir().join(format!("video-player-tools-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = install_skill(&root).unwrap();
        for (relative, content, executable) in SKILL_FILES {
            let path = dir.join(relative);
            assert_eq!(fs::read_to_string(&path).unwrap(), content);
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, if executable { 0o755 } else { 0o644 }, "{relative}");
        }
        install_skill(&root).unwrap();
        assert!(
            ToolCommand::CHOICES
                .iter()
                .all(|c| ToolCommand::from_choice(c).is_some())
        );
        let _ = fs::remove_dir_all(root);
    }
}
