//! 영상 폴더 하나를 다루는 작업. 화면 세션(이 Mac 소스)과 공유 서버가 같은 함수를 쓴다.
//!
//! - 영상 이름은 영상 폴더 기준 상대 경로(`/` 구분)다. 숨김 항목(`.` 으로 시작)과 심볼릭 링크는 다루지 않는다.
//! - 영상 옆 `<파일 이름>.timeline.json` 은 타임라인이다. 이름 변경·이동·삭제 때 함께 옮긴다.
//! - 재생목록은 기능 데이터 폴더의 `playlists.json` 에 둔다. 이름 변경·이동·삭제를 따라 고친다.

use crate::protocol::{Chapter, Library, LibraryVideo, Playlist, ScriptLine, TimelineFile};
use std::{
    collections::HashSet,
    fs,
    path::{Component, Path, PathBuf},
    time::UNIX_EPOCH,
};

/// 재생 대상 확장자(소문자). macOS AVFoundation 과 iOS WebKit 이 함께 재생하는 컨테이너만 둔다.
/// `web/player.js` 의 `VIDEO_EXTENSIONS` 와 같아야 한다.
pub const VIDEO_EXTENSIONS: [&str; 3] = ["mp4", "m4v", "mov"];
/// 한 폴더에서 읽는 최대 영상 수. 넘으면 이름순 앞에서부터 이만큼만 쓴다.
pub const MAX_VIDEOS: usize = 2000;
/// 영상 폴더 아래로 내려가는 최대 깊이.
pub const MAX_DEPTH: usize = 8;
pub const TIMELINE_SUFFIX: &str = ".timeline.json";
pub const PLAYLISTS_FILE: &str = "playlists.json";

/// 재생할 위치. 이 Mac 의 파일이거나 공유 서버의 URL 이다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VideoLocation {
    File(PathBuf),
    Url(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct VideoEntry {
    /// 영상 폴더 기준 상대 경로(`/` 구분). 목록 표시와 선택 키로 쓴다.
    pub name: String,
    pub location: VideoLocation,
    pub size: u64,
    pub modified: u64,
    pub timeline: Vec<Chapter>,
    /// 스크립트 타임라인(문장 단위).
    pub script: Vec<ScriptLine>,
    /// 원격 영상이면 그 영상이 있는 서버 주소. 이 Mac 의 파일이면 `None`.
    pub server: Option<String>,
}

/// 원격 항목(영상·재생목록·폴더)을 서버와 함께 가리키는 키: `<서버 주소>#<이름>`.
/// 서버 주소에는 `#` 가 없으므로(`protocol::normalize_server`) 처음 `#` 에서 나눈다. 이 Mac 항목은 이름 그대로다.
pub fn scoped_key(server: Option<&str>, name: &str) -> String {
    match server {
        Some(server) => format!("{server}#{name}"),
        None => name.to_string(),
    }
}

impl VideoEntry {
    /// 화면과 명령이 이 영상을 가리키는 키(`scoped_key`). 여러 서버의 같은 이름을 구분한다.
    pub fn key(&self) -> String {
        scoped_key(self.server.as_deref(), &self.name)
    }

    /// 로컬 파일이면 경로.
    pub fn path(&self) -> Option<&Path> {
        match &self.location {
            VideoLocation::File(path) => Some(path),
            VideoLocation::Url(_) => None,
        }
    }

    /// 마지막 `/` 뒤의 파일 이름.
    pub fn file_name(&self) -> &str {
        self.name.rsplit('/').next().unwrap_or(&self.name)
    }

    /// 들어 있는 폴더의 상대 경로. 영상 폴더 바로 아래면 빈 문자열.
    pub fn folder(&self) -> &str {
        self.name.rsplit_once('/').map_or("", |(folder, _)| folder)
    }

    pub fn to_library_video(&self) -> LibraryVideo {
        LibraryVideo {
            name: self.name.clone(),
            size: self.size,
            modified: self.modified,
            timeline: self.timeline.clone(),
            script: self.script.clone(),
        }
    }
}

pub fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            VIDEO_EXTENSIONS
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
        })
}

/// 영상 폴더를 훑은 결과.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FolderScan {
    pub videos: Vec<VideoEntry>,
    /// 빈 폴더를 포함한 하위 폴더(상대 경로, 이름순).
    pub folders: Vec<String>,
}

fn relative_name(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn sort_names(names: &mut [String]) {
    names.sort_by(|a, b| {
        a.to_lowercase()
            .cmp(&b.to_lowercase())
            .then_with(|| a.cmp(b))
    });
}

/// `root` 아래의 영상과 폴더를 상대 경로 순(대소문자 무시)으로 돌려준다.
pub fn scan_folder(root: &Path) -> Result<FolderScan, String> {
    if !root.is_dir() {
        return Err(format!("폴더를 찾을 수 없음: {}", root.display()));
    }
    let mut scan = FolderScan::default();
    let mut pending = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = pending.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            // 최상위를 못 읽으면 오류, 하위 폴더 하나를 못 읽으면 그 폴더만 건너뛴다.
            Err(error) if depth == 0 => return Err(format!("폴더를 읽을 수 없음: {error}")),
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() && depth < MAX_DEPTH {
                scan.folders.push(relative_name(root, &path));
                pending.push((path, depth + 1));
            } else if kind.is_file() && is_video(&path) {
                let metadata = entry.metadata().ok();
                let timeline = read_timeline_file(&path);
                scan.videos.push(VideoEntry {
                    name: relative_name(root, &path),
                    size: metadata.as_ref().map_or(0, fs::Metadata::len),
                    modified: metadata
                        .and_then(|m| m.modified().ok())
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map_or(0, |d| d.as_secs()),
                    timeline: timeline.chapters,
                    script: timeline.script,
                    location: VideoLocation::File(path),
                    server: None,
                });
            }
        }
    }
    scan.videos.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    scan.videos.truncate(MAX_VIDEOS);
    sort_names(&mut scan.folders);
    Ok(scan)
}

/// 영상 폴더와 재생목록을 합친 전체 모습. 재생목록에서 없는 영상은 뺀다.
pub fn load_library(root: &Path, data_dir: &Path) -> Result<(FolderScan, Library), String> {
    let scan = scan_folder(root)?;
    let names: HashSet<&str> = scan.videos.iter().map(|v| v.name.as_str()).collect();
    let playlists = load_playlists(data_dir)
        .into_iter()
        .map(|mut playlist| {
            playlist.items.retain(|item| names.contains(item.as_str()));
            playlist
        })
        .collect();
    let library = Library {
        videos: scan
            .videos
            .iter()
            .map(VideoEntry::to_library_video)
            .collect(),
        folders: scan.folders.clone(),
        playlists,
    };
    Ok((scan, library))
}

pub fn timeline_path(video: &Path) -> PathBuf {
    let mut name = video.file_name().unwrap_or_default().to_os_string();
    name.push(TIMELINE_SUFFIX);
    video.with_file_name(name)
}

/// 타임라인 파일을 읽는다. 없거나 형식이 틀리면 빈 내용. 목차·스크립트 모두 시간순으로 정렬하고
/// 음수·NaN·빈 제목/문장은 뺀다.
pub fn read_timeline_file(video: &Path) -> TimelineFile {
    let Some(file) = fs::read_to_string(timeline_path(video))
        .ok()
        .and_then(|text| serde_json::from_str::<TimelineFile>(&text).ok())
    else {
        return TimelineFile::default();
    };
    let valid = |time: f64, text: &str| time.is_finite() && time >= 0.0 && !text.trim().is_empty();
    let mut chapters: Vec<Chapter> = file
        .chapters
        .into_iter()
        .filter(|c| valid(c.time, &c.title))
        .collect();
    chapters.sort_by(|a, b| a.time.total_cmp(&b.time));
    let mut script: Vec<ScriptLine> = file
        .script
        .into_iter()
        .filter(|line| valid(line.time, &line.text))
        .collect();
    script.sort_by(|a, b| a.time.total_cmp(&b.time));
    TimelineFile {
        version: file.version,
        chapters,
        script,
    }
}

/// 목차만 읽는다.
pub fn read_timeline(video: &Path) -> Vec<Chapter> {
    read_timeline_file(video).chapters
}

/// 상대 경로를 검사한다: 빈 조각, `.`·`..`, 숨김 조각, 절대 경로, NUL·역슬래시는 거절한다.
pub fn check_relative(text: &str) -> Result<(), String> {
    let bad = || Err(format!("허용하지 않는 경로: {text}"));
    if text.is_empty() || text.starts_with('/') || text.contains(['\0', '\\']) {
        return bad();
    }
    for part in text.split('/') {
        if part.is_empty() || part == "." || part == ".." || part.starts_with('.') {
            return bad();
        }
    }
    if Path::new(text)
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
    {
        return bad();
    }
    Ok(())
}

/// 이름이 가리키는 영상 파일. 영상 확장자의 일반 파일이어야 한다(심볼릭 링크 거절).
pub fn resolve_video(root: &Path, name: &str) -> Result<PathBuf, String> {
    check_relative(name)?;
    let path = root.join(name);
    let metadata =
        fs::symlink_metadata(&path).map_err(|_| format!("영상을 찾을 수 없음: {name}"))?;
    if !metadata.is_file() || !is_video(&path) {
        return Err(format!("영상을 찾을 수 없음: {name}"));
    }
    Ok(path)
}

fn resolve_folder(root: &Path, folder: &str) -> Result<PathBuf, String> {
    if folder.is_empty() {
        return Ok(root.to_path_buf());
    }
    check_relative(folder)?;
    let path = root.join(folder);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_dir() => Ok(path),
        _ => Err(format!("폴더를 찾을 수 없음: {folder}")),
    }
}

/// 영상과 타임라인을 함께 옮긴다. 대상이 있으면 거절한다.
fn relocate(from: &Path, to: &Path) -> Result<(), String> {
    if fs::symlink_metadata(to).is_ok() {
        return Err(format!(
            "같은 이름이 이미 있음: {}",
            to.file_name().unwrap_or_default().to_string_lossy()
        ));
    }
    let (timeline_from, timeline_to) = (timeline_path(from), timeline_path(to));
    if timeline_from.exists() && fs::symlink_metadata(&timeline_to).is_ok() {
        return Err("대상 위치에 같은 이름의 타임라인 파일이 이미 있음".to_string());
    }
    fs::rename(from, to).map_err(|e| format!("옮기기 실패: {e}"))?;
    if timeline_from.exists() {
        // 영상은 이미 옮겼다. 타임라인 실패는 영상 이동을 되돌리지 않고 알린다.
        fs::rename(&timeline_from, &timeline_to)
            .map_err(|e| format!("영상은 옮겼지만 타임라인을 옮기지 못함: {e}"))?;
    }
    Ok(())
}

fn join_name(folder: &str, file: &str) -> String {
    if folder.is_empty() {
        file.to_string()
    } else {
        format!("{folder}/{file}")
    }
}

/// 파일 이름만 바꾼다(폴더 유지). 확장자가 영상 확장자가 아니면 원래 확장자를 붙인다. 새 이름을 돌려준다.
pub fn rename_video(
    root: &Path,
    data_dir: &Path,
    name: &str,
    new_file_name: &str,
) -> Result<String, String> {
    let from = resolve_video(root, name)?;
    let new_file_name = new_file_name.trim();
    if new_file_name.contains('/') {
        return Err("새 이름에는 폴더 구분자(/)를 쓸 수 없음 — 폴더 이동을 쓰세요".to_string());
    }
    let mut file = new_file_name.to_string();
    if !is_video(Path::new(&file)) {
        let ext = from.extension().unwrap_or_default().to_string_lossy();
        file = format!("{file}.{ext}");
    }
    check_relative(&file)?;
    if file.ends_with(TIMELINE_SUFFIX) {
        return Err("허용하지 않는 이름".to_string());
    }
    let folder = name.rsplit_once('/').map_or("", |(folder, _)| folder);
    let new_name = join_name(folder, &file);
    if new_name == name {
        return Ok(new_name);
    }
    relocate(&from, &root.join(&new_name))?;
    rewrite_playlists(data_dir, |item| (item == name).then(|| new_name.clone()))?;
    Ok(new_name)
}

/// 다른 폴더로 옮긴다(파일 이름 유지). 새 이름을 돌려준다.
pub fn move_video(
    root: &Path,
    data_dir: &Path,
    name: &str,
    folder: &str,
) -> Result<String, String> {
    let from = resolve_video(root, name)?;
    let folder = folder.trim().trim_matches('/');
    let target = resolve_folder(root, folder)?;
    let file = from
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let new_name = join_name(folder, &file);
    if new_name == name {
        return Ok(new_name);
    }
    relocate(&from, &target.join(&file))?;
    rewrite_playlists(data_dir, |item| (item == name).then(|| new_name.clone()))?;
    Ok(new_name)
}

/// 영상과 타임라인을 `trash` 로 보낸다(호스트는 macOS 휴지통을 쓴다). 재생목록에서도 뺀다.
pub fn delete_video(
    root: &Path,
    data_dir: &Path,
    name: &str,
    trash: &dyn Fn(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let path = resolve_video(root, name)?;
    let timeline = timeline_path(&path);
    trash(&path)?;
    if timeline.exists() {
        trash(&timeline)?;
    }
    rewrite_playlists(data_dir, |item| (item == name).then(String::new))
}

/// 하위 폴더를 만든다(중간 폴더 포함). 이미 있으면 거절한다.
pub fn create_folder(root: &Path, folder: &str) -> Result<(), String> {
    let folder = folder.trim().trim_matches('/');
    check_relative(folder)?;
    if !root.is_dir() {
        return Err(format!("영상 폴더를 찾을 수 없음: {}", root.display()));
    }
    let path = root.join(folder);
    if fs::symlink_metadata(&path).is_ok() {
        return Err(format!("이미 있음: {folder}"));
    }
    fs::create_dir_all(&path).map_err(|e| format!("폴더 만들기 실패: {e}"))
}

pub fn load_playlists(data_dir: &Path) -> Vec<Playlist> {
    fs::read_to_string(data_dir.join(PLAYLISTS_FILE))
        .ok()
        .and_then(|text| serde_json::from_str::<Vec<Playlist>>(&text).ok())
        .unwrap_or_default()
}

/// 이름이 비었거나 겹치는(대소문자 무시) 재생목록은 거절한다. 항목 중복은 첫 번째만 남긴다.
pub fn save_playlists(data_dir: &Path, playlists: &[Playlist]) -> Result<(), String> {
    let mut seen = HashSet::new();
    let mut cleaned = Vec::with_capacity(playlists.len());
    for playlist in playlists {
        let name = playlist.name.trim();
        if name.is_empty() {
            return Err("재생목록 이름이 비어 있음".to_string());
        }
        if !seen.insert(name.to_lowercase()) {
            return Err(format!("같은 이름의 재생목록이 있음: {name}"));
        }
        let mut items_seen = HashSet::new();
        let items = playlist
            .items
            .iter()
            .filter(|item| check_relative(item).is_ok() && items_seen.insert(item.as_str()))
            .cloned()
            .collect();
        cleaned.push(Playlist {
            name: name.to_string(),
            items,
        });
    }
    fs::create_dir_all(data_dir).map_err(|e| format!("데이터 폴더 생성 실패: {e}"))?;
    let text = serde_json::to_string_pretty(&cleaned).map_err(|e| e.to_string())?;
    let tmp = data_dir.join(format!(".{PLAYLISTS_FILE}.tmp"));
    fs::write(&tmp, text).map_err(|e| format!("재생목록 저장 실패: {e}"))?;
    fs::rename(&tmp, data_dir.join(PLAYLISTS_FILE)).map_err(|e| format!("재생목록 저장 실패: {e}"))
}

/// 각 항목에 `map` 을 적용한다: `None` 은 그대로, `Some("")` 은 빼기, `Some(new)` 는 바꾸기.
fn rewrite_playlists(data_dir: &Path, map: impl Fn(&str) -> Option<String>) -> Result<(), String> {
    let mut playlists = load_playlists(data_dir);
    let mut changed = false;
    for playlist in &mut playlists {
        let mut items = Vec::with_capacity(playlist.items.len());
        for item in &playlist.items {
            match map(item) {
                None => items.push(item.clone()),
                Some(new) => {
                    changed = true;
                    if !new.is_empty() {
                        items.push(new);
                    }
                }
            }
        }
        playlist.items = items;
    }
    if changed {
        save_playlists(data_dir, &playlists)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("video-player-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn scans_nested_videos_folders_and_timelines() {
        let root = temp("scan");
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::create_dir_all(root.join("empty")).unwrap();
        fs::create_dir_all(root.join(".hidden")).unwrap();
        for file in [
            "b.MP4",
            "a.mov",
            "notes.txt",
            "sub/c.m4v",
            ".hidden/d.mp4",
            ".e.mp4",
        ] {
            fs::write(root.join(file), b"xy").unwrap();
        }
        fs::write(
            root.join("a.mov.timeline.json"),
            r#"{"version":2,"chapters":[{"time":5,"title":"둘"},{"time":0,"title":"하나"},{"time":-1,"title":"x"}],
                "script":[{"time":2.5,"text":"둘째 문장."},{"time":0,"text":"첫 문장."},{"time":1,"text":" "}]}"#,
        )
        .unwrap();
        let scan = scan_folder(&root).unwrap();
        let names: Vec<_> = scan.videos.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, ["a.mov", "b.MP4", "sub/c.m4v"]);
        assert_eq!(scan.folders, ["empty", "sub"]);
        assert_eq!(scan.videos[0].size, 2);
        let titles: Vec<_> = scan.videos[0]
            .timeline
            .iter()
            .map(|c| c.title.as_str())
            .collect();
        assert_eq!(titles, ["하나", "둘"]);
        let lines: Vec<_> = scan.videos[0]
            .script
            .iter()
            .map(|l| l.text.as_str())
            .collect();
        assert_eq!(lines, ["첫 문장.", "둘째 문장."]);
        assert!(
            scan.videos[1].script.is_empty(),
            "버전 1 이나 파일 없음은 빈 스크립트"
        );
        assert_eq!(scan.videos[2].folder(), "sub");
        assert_eq!(scan.videos[2].file_name(), "c.m4v");
        assert!(scan_folder(&root.join("missing")).is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rename_move_delete_follow_timeline_and_playlists() {
        let root = temp("ops");
        let data = root.join(".data");
        fs::write(root.join("a.mp4"), b"1").unwrap();
        fs::write(root.join("a.mp4.timeline.json"), r#"{"chapters":[]}"#).unwrap();
        fs::write(root.join("b.mp4"), b"2").unwrap();
        save_playlists(
            &data,
            &[Playlist {
                name: "목록".into(),
                items: vec!["a.mp4".into(), "b.mp4".into()],
            }],
        )
        .unwrap();

        assert_eq!(
            rename_video(&root, &data, "a.mp4", "intro").unwrap(),
            "intro.mp4"
        );
        assert!(root.join("intro.mp4.timeline.json").exists());
        assert!(
            rename_video(&root, &data, "intro.mp4", "b").is_err(),
            "덮어쓰지 않음"
        );
        assert!(rename_video(&root, &data, "intro.mp4", "x/y").is_err());
        assert!(rename_video(&root, &data, "../etc", "x").is_err());

        create_folder(&root, "모음/2026").unwrap();
        assert!(create_folder(&root, "모음/2026").is_err());
        assert!(create_folder(&root, "../out").is_err());
        assert_eq!(
            move_video(&root, &data, "intro.mp4", "모음/2026").unwrap(),
            "모음/2026/intro.mp4"
        );
        assert!(root.join("모음/2026/intro.mp4.timeline.json").exists());
        assert!(move_video(&root, &data, "b.mp4", "없음").is_err());
        assert_eq!(
            load_playlists(&data)[0].items,
            ["모음/2026/intro.mp4", "b.mp4"]
        );

        let trashed = std::cell::RefCell::new(Vec::new());
        delete_video(&root, &data, "모음/2026/intro.mp4", &|path| {
            trashed.borrow_mut().push(path.to_path_buf());
            fs::remove_file(path).map_err(|e| e.to_string())
        })
        .unwrap();
        assert_eq!(trashed.borrow().len(), 2, "영상과 타임라인");
        assert_eq!(load_playlists(&data)[0].items, ["b.mp4"]);

        let (_, library) = load_library(&root, &data).unwrap();
        assert_eq!(library.videos.len(), 1);
        assert_eq!(library.folders, ["모음", "모음/2026"]);
        assert!(save_playlists(&data, &[Playlist::default()]).is_err());
        let dup = Playlist {
            name: "A".into(),
            items: vec![],
        };
        let dup2 = Playlist {
            name: "a".into(),
            items: vec![],
        };
        assert!(save_playlists(&data, &[dup, dup2]).is_err());
        let _ = fs::remove_dir_all(root);
    }
}
