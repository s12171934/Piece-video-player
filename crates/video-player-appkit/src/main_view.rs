//! 메인 화면(표면 `main`). 왼쪽 사이드바에서 영상을 고르고 관리하며, 오른쪽에서 재생하고
//! 타임라인으로 이동한다. 타임라인은 목차(슬라이드 제목)와 스크립트(내레이션 문장) 두 가지를
//! 전환해 본다.

use crate::{Send, add, dialogs, label, media, ns, secondary_label, set_text};
use block2::RcBlock;
use module_api::{Command, Payload};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel},
    sel,
};
use objc2_app_kit::{
    NSBox, NSBoxType, NSButton, NSColor, NSControlTextEditingDelegate, NSFont, NSLayoutConstraint,
    NSLineBreakMode, NSMenuItem, NSPopUpButton, NSScrollView, NSSearchField, NSSegmentStyle,
    NSSegmentSwitchTracking, NSSegmentedControl, NSStackView, NSTableColumn,
    NSTableColumnResizingOptions, NSTableView, NSTableViewColumnAutoresizingStyle,
    NSTableViewDataSource, NSTableViewDelegate, NSTableViewStyle, NSTextField,
    NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_av_foundation::{AVPlayer, AVPlayerItem, AVPlayerItemDidPlayToEndTimeNotification};
use objc2_av_kit::AVPlayerView;
use objc2_foundation::{
    NSIndexSet, NSInteger, NSNotification, NSNotificationCenter, NSOperationQueue, NSString, NSURL,
};
use serde_json::json;
use std::{
    cell::{Cell, RefCell},
    ptr::NonNull,
    rc::{Rc, Weak},
};
use video_player::{
    Source, TITLE, VideoEntry, VideoLocation, VideoPlayerState, actions,
    library::scoped_key,
    protocol::{Chapter, ScriptLine},
};

const SIDEBAR_WIDTH: f64 = 250.0;
/// 표면 최소 크기. 보드 계약의 상한(764×572pt)보다 작게 둔다.
const MIN_WIDTH: f64 = 640.0;
const MIN_HEIGHT: f64 = 440.0;
const MIN_PLAYER_HEIGHT: f64 = 160.0;
const TIMELINE_HEIGHT: f64 = 150.0;
/// 원격 서버 머리글 행 높이.
const HEADER_HEIGHT: f64 = 26.0;
const VIDEO_TABLE: NSInteger = 1;
const CHAPTER_TABLE: NSInteger = 2;
/// 목차/스크립트 전환 버튼의 칸 이름(순서는 `TimelineMode` 와 같다).
const MODE_LABELS: [&str; 2] = ["목차", "스크립트"];
const ALL_VIDEOS: &str = "전체 영상";
const NO_FOLDER: &str = "피스 설정에서 영상 폴더를 지정하세요";
const TOP_LEVEL: &str = "(최상위)";

#[derive(Clone, Debug, PartialEq)]
struct VideoRow {
    /// 명령에 쓰는 키(`VideoEntry::key`).
    key: String,
    file_name: String,
    folder: String,
    server: Option<String>,
}

impl VideoRow {
    fn new(video: &VideoEntry) -> Self {
        Self {
            key: video.key(),
            file_name: video.file_name().to_string(),
            folder: video.folder().to_string(),
            server: video.server.clone(),
        }
    }
}

/// 사이드바 목록의 한 행: 원격 서버 묶음의 머리글이거나 영상.
#[derive(Clone, Debug, PartialEq)]
enum Row {
    Header {
        title: String,
        detail: String,
        error: bool,
    },
    Video(VideoRow),
}

/// 관리 메뉴가 쓰는 묶음(이 Mac 폴더 또는 원격 서버) 하나.
#[derive(Clone, Debug, Default, PartialEq)]
struct GroupInfo {
    server: Option<String>,
    label: String,
    folders: Vec<String>,
    /// `(키, 이름)`.
    playlists: Vec<(String, String)>,
    available: bool,
}

/// 타임라인 영역이 보여 주는 목록.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TimelineMode {
    /// 슬라이드 제목 목차(`VideoEntry.timeline`).
    Chapters,
    /// 내레이션 문장 단위 스크립트(`VideoEntry.script`).
    Script,
}

impl TimelineMode {
    fn segment(self) -> NSInteger {
        match self {
            Self::Chapters => 0,
            Self::Script => 1,
        }
    }

    /// 사용자가 고른 쪽이 비어 있으면 다른 쪽을 보인다. 둘 다 비면 `None`.
    fn effective(self, has_chapters: bool, has_script: bool) -> Option<Self> {
        match (self, has_chapters, has_script) {
            (_, false, false) => None,
            (Self::Chapters, true, _) | (Self::Script, true, false) => Some(Self::Chapters),
            _ => Some(Self::Script),
        }
    }
}

thread_local! {
    /// 마지막으로 고른 목차/스크립트. 표면을 다시 만들어도 이 프로세스(세션) 동안 유지한다.
    static LAST_MODE: Cell<TimelineMode> = const { Cell::new(TimelineMode::Chapters) };
}

/// 관리 메뉴가 쓰는 마지막 상태.
#[derive(Default)]
struct Snapshot {
    sources: Vec<&'static str>,
    /// 라이브러리 선택지: `(재생목록 키, 표시 이름)`.
    playlists: Vec<(String, String)>,
    groups: Vec<GroupInfo>,
    library: Option<String>,
    current: Option<VideoRow>,
    has_source: bool,
}

/// 메뉴 항목이 켜지는 조건.
#[derive(Clone, Copy)]
enum Need {
    Source,
    Video,
    VideoAndPlaylists,
    VideoInPlaylist,
    Playlists,
}

struct Loaded {
    location: VideoLocation,
    player: Retained<AVPlayer>,
    ended: Retained<ProtocolObject<dyn NSObjectProtocol>>,
    ticks: Retained<AnyObject>,
}

struct Shared {
    send: Send,
    root: Retained<NSView>,
    sources: Retained<NSPopUpButton>,
    library: Retained<NSPopUpButton>,
    search: Retained<NSSearchField>,
    videos: Retained<NSTableView>,
    manage: Retained<NSPopUpButton>,
    status: Retained<NSTextField>,
    player_view: Retained<AVPlayerView>,
    placeholder: Retained<NSStackView>,
    hint: Retained<NSTextField>,
    timeline_title: Retained<NSTextField>,
    timeline_mode: Retained<NSSegmentedControl>,
    timeline_scroll: Retained<NSScrollView>,
    timeline: Retained<NSTableView>,
    timeline_height: Retained<NSLayoutConstraint>,
    menu: RefCell<Vec<(Retained<NSMenuItem>, Need)>>,
    rows: RefCell<Vec<Row>>,
    chapters: RefCell<Vec<Chapter>>,
    script: RefCell<Vec<ScriptLine>>,
    /// 지금 표에 보이는 목록. 둘 다 비면 `None`.
    shown_mode: Cell<Option<TimelineMode>>,
    /// 강조한 행.
    active_row: Cell<Option<usize>>,
    /// 마지막으로 받은 재생 위치(초). 목록을 바꿀 때 바로 강조하는 데 쓴다.
    position: Cell<f64>,
    snapshot: RefCell<Snapshot>,
    loaded: RefCell<Option<Loaded>>,
}

pub struct VideoPlayerSurface {
    shared: Rc<Shared>,
    _controls: Retained<Controls>,
}

fn make_table(
    mtm: MainThreadMarker,
    tag: NSInteger,
    row_height: f64,
) -> (Retained<NSScrollView>, Retained<NSTableView>) {
    let table = NSTableView::new(mtm);
    let column = NSTableColumn::initWithIdentifier(NSTableColumn::alloc(mtm), &ns("main"));
    column.setResizingMask(NSTableColumnResizingOptions::AutoresizingMask);
    table.addTableColumn(&column);
    table.setHeaderView(None);
    table.setRowHeight(row_height);
    table.setStyle(NSTableViewStyle::FullWidth);
    table.setColumnAutoresizingStyle(
        NSTableViewColumnAutoresizingStyle::UniformColumnAutoresizingStyle,
    );
    table.setTag(tag);
    let scroll = NSScrollView::new(mtm);
    scroll.setDocumentView(Some(&table));
    scroll.setHasVerticalScroller(true);
    scroll.setAutohidesScrollers(true);
    (scroll, table)
}

fn activate(constraints: &[Retained<NSLayoutConstraint>]) {
    for constraint in constraints {
        constraint.setActive(true);
    }
}

impl VideoPlayerSurface {
    pub fn new(mtm: MainThreadMarker, send: impl Fn(Command) + 'static) -> Self {
        let send: Send = Rc::new(send);
        let root = NSView::new(mtm);

        // 사이드바
        let sidebar = NSView::new(mtm);
        let sources = NSPopUpButton::new(mtm);
        sources.setPullsDown(false);
        let library = NSPopUpButton::new(mtm);
        library.setPullsDown(false);
        let search = NSSearchField::new(mtm);
        search.setPlaceholderString(Some(&ns("이름·폴더 검색")));
        let (list, videos) = make_table(mtm, VIDEO_TABLE, 36.0);
        let manage = NSPopUpButton::new(mtm);
        manage.setPullsDown(true);
        manage.addItemWithTitle(&ns("관리"));
        let refresh = NSButton::new(mtm);
        refresh.setTitle(&ns("새로 고침"));
        refresh.setBezelStyle(objc2_app_kit::NSBezelStyle::Push);
        let bar = NSStackView::new(mtm);
        bar.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        bar.setSpacing(6.0);
        bar.addArrangedSubview(&manage);
        bar.addArrangedSubview(&refresh);
        add(&sidebar, &[&sources, &library, &search, &list, &bar]);

        let separator = NSBox::new(mtm);
        separator.setBoxType(NSBoxType::Separator);

        // 오른쪽
        let status = label("", mtm);
        status.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        status.setContentCompressionResistancePriority_forOrientation(
            1.0,
            objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
        );
        let player_view = unsafe { AVPlayerView::new(mtm) };
        unsafe { player_view.setAllowsPictureInPicturePlayback(true) };
        let title = label(TITLE, mtm);
        title.setFont(Some(&NSFont::boldSystemFontOfSize(24.0)));
        let hint = secondary_label("", 13.0, mtm);
        let placeholder = NSStackView::new(mtm);
        placeholder.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        placeholder.setSpacing(6.0);
        placeholder.addArrangedSubview(&title);
        placeholder.addArrangedSubview(&hint);
        let timeline_title = secondary_label("타임라인", 11.0, mtm);
        timeline_title.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        timeline_title.setContentCompressionResistancePriority_forOrientation(
            1.0,
            objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
        );
        let timeline_mode = NSSegmentedControl::new(mtm);
        timeline_mode.setSegmentCount(MODE_LABELS.len() as NSInteger);
        for (index, title) in MODE_LABELS.iter().enumerate() {
            timeline_mode.setLabel_forSegment(&ns(title), index as NSInteger);
        }
        timeline_mode.setTrackingMode(NSSegmentSwitchTracking::SelectOne);
        timeline_mode.setSegmentStyle(NSSegmentStyle::Rounded);
        timeline_mode.setControlSize(objc2_app_kit::NSControlSize::Small);
        timeline_mode.setFont(Some(&NSFont::systemFontOfSize(11.0)));
        timeline_mode.setSelectedSegment(LAST_MODE.get().segment());
        let (timeline_scroll, timeline) = make_table(mtm, CHAPTER_TABLE, 22.0);
        add(
            &root,
            &[
                &sidebar,
                &separator,
                &status,
                &player_view,
                &placeholder,
                &timeline_title,
                &timeline_mode,
                &timeline_scroll,
            ],
        );

        let timeline_height = timeline_scroll
            .heightAnchor()
            .constraintEqualToConstant(TIMELINE_HEIGHT);
        let content = separator.trailingAnchor();
        activate(&[
            sidebar
                .topAnchor()
                .constraintEqualToAnchor(&root.topAnchor()),
            sidebar
                .bottomAnchor()
                .constraintEqualToAnchor(&root.bottomAnchor()),
            sidebar
                .leadingAnchor()
                .constraintEqualToAnchor(&root.leadingAnchor()),
            sidebar
                .widthAnchor()
                .constraintEqualToConstant(SIDEBAR_WIDTH),
            sources
                .topAnchor()
                .constraintEqualToAnchor_constant(&sidebar.topAnchor(), 10.0),
            library
                .topAnchor()
                .constraintEqualToAnchor_constant(&sources.bottomAnchor(), 6.0),
            search
                .topAnchor()
                .constraintEqualToAnchor_constant(&library.bottomAnchor(), 8.0),
            list.topAnchor()
                .constraintEqualToAnchor_constant(&search.bottomAnchor(), 8.0),
            list.bottomAnchor()
                .constraintEqualToAnchor_constant(&bar.topAnchor(), -8.0),
            bar.bottomAnchor()
                .constraintEqualToAnchor_constant(&sidebar.bottomAnchor(), -10.0),
            bar.leadingAnchor()
                .constraintEqualToAnchor_constant(&sidebar.leadingAnchor(), 10.0),
            list.leadingAnchor()
                .constraintEqualToAnchor(&sidebar.leadingAnchor()),
            list.trailingAnchor()
                .constraintEqualToAnchor(&sidebar.trailingAnchor()),
            separator
                .topAnchor()
                .constraintEqualToAnchor(&root.topAnchor()),
            separator
                .bottomAnchor()
                .constraintEqualToAnchor(&root.bottomAnchor()),
            separator
                .leadingAnchor()
                .constraintEqualToAnchor(&sidebar.trailingAnchor()),
            separator.widthAnchor().constraintEqualToConstant(1.0),
            status
                .topAnchor()
                .constraintEqualToAnchor_constant(&root.topAnchor(), 10.0),
            status
                .leadingAnchor()
                .constraintEqualToAnchor_constant(&content, 12.0),
            status
                .trailingAnchor()
                .constraintEqualToAnchor_constant(&root.trailingAnchor(), -12.0),
            player_view
                .topAnchor()
                .constraintEqualToAnchor_constant(&status.bottomAnchor(), 8.0),
            player_view
                .leadingAnchor()
                .constraintEqualToAnchor(&content),
            player_view
                .trailingAnchor()
                .constraintEqualToAnchor(&root.trailingAnchor()),
            player_view
                .heightAnchor()
                .constraintGreaterThanOrEqualToConstant(MIN_PLAYER_HEIGHT),
            placeholder
                .centerXAnchor()
                .constraintEqualToAnchor(&player_view.centerXAnchor()),
            placeholder
                .centerYAnchor()
                .constraintEqualToAnchor(&player_view.centerYAnchor()),
            timeline_mode
                .topAnchor()
                .constraintEqualToAnchor_constant(&player_view.bottomAnchor(), 5.0),
            timeline_mode
                .trailingAnchor()
                .constraintEqualToAnchor_constant(&root.trailingAnchor(), -12.0),
            timeline_title
                .centerYAnchor()
                .constraintEqualToAnchor(&timeline_mode.centerYAnchor()),
            timeline_title
                .leadingAnchor()
                .constraintEqualToAnchor_constant(&content, 12.0),
            timeline_title
                .trailingAnchor()
                .constraintLessThanOrEqualToAnchor_constant(&timeline_mode.leadingAnchor(), -8.0),
            timeline_scroll
                .topAnchor()
                .constraintEqualToAnchor_constant(&timeline_mode.bottomAnchor(), 5.0),
            timeline_scroll
                .leadingAnchor()
                .constraintEqualToAnchor(&content),
            timeline_scroll
                .trailingAnchor()
                .constraintEqualToAnchor(&root.trailingAnchor()),
            timeline_scroll
                .bottomAnchor()
                .constraintEqualToAnchor(&root.bottomAnchor()),
            timeline_height.clone(),
            root.widthAnchor()
                .constraintGreaterThanOrEqualToConstant(MIN_WIDTH),
            root.heightAnchor()
                .constraintGreaterThanOrEqualToConstant(MIN_HEIGHT),
        ]);
        for view in [&*sources as &NSView, &library, &search] {
            activate(&[
                view.leadingAnchor()
                    .constraintEqualToAnchor_constant(&sidebar.leadingAnchor(), 10.0),
                view.trailingAnchor()
                    .constraintEqualToAnchor_constant(&sidebar.trailingAnchor(), -10.0),
            ]);
        }

        let shared = Rc::new(Shared {
            send,
            root,
            sources,
            library,
            search,
            videos,
            manage,
            status,
            player_view,
            placeholder,
            hint,
            timeline_title,
            timeline_mode,
            timeline_scroll,
            timeline,
            timeline_height,
            menu: RefCell::new(Vec::new()),
            rows: RefCell::new(Vec::new()),
            chapters: RefCell::new(Vec::new()),
            script: RefCell::new(Vec::new()),
            shown_mode: Cell::new(None),
            active_row: Cell::new(None),
            position: Cell::new(0.0),
            snapshot: RefCell::new(Snapshot::default()),
            loaded: RefCell::new(None),
        });
        let controls = Controls::new(mtm, shared.clone());
        unsafe {
            let target = Some(&*controls as &AnyObject);
            shared.sources.setTarget(target);
            shared.sources.setAction(Some(sel!(sourceChanged:)));
            shared.library.setTarget(target);
            shared.library.setAction(Some(sel!(libraryChanged:)));
            shared.search.setTarget(target);
            shared.search.setAction(Some(sel!(searchChanged:)));
            refresh.setTarget(target);
            refresh.setAction(Some(sel!(refresh:)));
            for table in [&shared.videos, &shared.timeline] {
                table.setDataSource(Some(ProtocolObject::from_ref(&*controls)));
                table.setDelegate(Some(ProtocolObject::from_ref(&*controls)));
                table.setTarget(target);
            }
            shared.videos.setAction(Some(sel!(videoClicked:)));
            shared.timeline.setAction(Some(sel!(chapterClicked:)));
            shared.timeline_mode.setTarget(target);
            shared
                .timeline_mode
                .setAction(Some(sel!(timelineModeChanged:)));
        }
        let menu_items: [(&str, Sel, Need); 8] = [
            ("새 폴더…", sel!(newFolder:), Need::Source),
            ("이름 변경…", sel!(renameVideo:), Need::Video),
            ("폴더로 이동…", sel!(moveVideo:), Need::Video),
            ("휴지통으로 이동…", sel!(deleteVideo:), Need::Video),
            ("새 재생목록…", sel!(newPlaylist:), Need::Source),
            (
                "재생목록에 추가…",
                sel!(addToPlaylist:),
                Need::VideoAndPlaylists,
            ),
            (
                "재생목록에서 빼기",
                sel!(removeFromPlaylist:),
                Need::VideoInPlaylist,
            ),
            ("재생목록 삭제…", sel!(deletePlaylist:), Need::Playlists),
        ];
        if let Some(menu) = shared.manage.menu() {
            menu.setAutoenablesItems(false);
            for (index, (title, action, need)) in menu_items.into_iter().enumerate() {
                // 영상 작업과 재생목록 작업 사이에 구분선을 둔다.
                if index == 4 {
                    menu.addItem(&NSMenuItem::separatorItem(mtm));
                }
                let item = unsafe {
                    NSMenuItem::initWithTitle_action_keyEquivalent(
                        NSMenuItem::alloc(mtm),
                        &ns(title),
                        Some(action),
                        &ns(""),
                    )
                };
                unsafe { item.setTarget(Some(&controls)) };
                menu.addItem(&item);
                shared.menu.borrow_mut().push((item, need));
            }
        }

        let surface = Self {
            shared,
            _controls: controls,
        };
        surface.render(&VideoPlayerState::default());
        surface
    }

    /// 보드에 장착할 뷰. 이 값이 살아 있는 동안 유효하다.
    pub fn view(&self) -> &NSView {
        &self.shared.root
    }

    pub fn render(&self, state: &VideoPlayerState) {
        let shared = &self.shared;
        let mut snapshot = shared.snapshot.borrow_mut();

        // 소스: 쓸 수 있는 것만.
        let mut sources = Vec::new();
        if state.local_available() {
            sources.push(Source::Local.choice());
        }
        if state.remote_available() {
            sources.push(Source::Remote.choice());
        }
        if snapshot.sources != sources || shared.sources.numberOfItems() == 0 {
            shared.sources.removeAllItems();
            if sources.is_empty() {
                shared.sources.addItemWithTitle(&ns("소스 없음"));
            }
            for source in &sources {
                let title = if *source == "remote" {
                    "원격 서버"
                } else {
                    "이 Mac"
                };
                shared.sources.addItemWithTitle(&ns(title));
            }
            snapshot.sources = sources;
        }
        let selected = snapshot
            .sources
            .iter()
            .position(|source| *source == state.source.choice());
        shared
            .sources
            .selectItemAtIndex(selected.map_or(0, |index| index as isize));
        shared.sources.setEnabled(snapshot.sources.len() > 1);

        // 라이브러리: 전체 영상 + 재생목록(서버가 여럿이면 "서버 · 재생목록").
        let several = state.groups.len() > 1;
        let playlists: Vec<(String, String)> = state
            .groups
            .iter()
            .flat_map(|group| {
                group.playlists.iter().map(move |p| {
                    let title = if several {
                        format!("{} · {}", group.label, p.name)
                    } else {
                        p.name.clone()
                    };
                    (group.key(&p.name), title)
                })
            })
            .collect();
        if snapshot.playlists != playlists || shared.library.numberOfItems() == 0 {
            shared.library.removeAllItems();
            shared.library.addItemWithTitle(&ns(ALL_VIDEOS));
            for (_, title) in &playlists {
                // 같은 제목이 있으면 NSPopUpButton 이 하나로 합치므로 메뉴 항목으로 넣는다.
                if let Some(menu) = shared.library.menu() {
                    unsafe {
                        menu.addItemWithTitle_action_keyEquivalent(&ns(title), None, &ns(""))
                    };
                }
            }
            snapshot.playlists = playlists;
        }
        let selected = state
            .library
            .as_ref()
            .and_then(|key| snapshot.playlists.iter().position(|(k, _)| k == key))
            .map_or(0, |index| index + 1);
        shared.library.selectItemAtIndex(selected as isize);
        let has_source = state.local_available() || state.remote_available();
        shared.library.setEnabled(has_source);
        shared.search.setEnabled(has_source);
        set_text(&shared.search, &state.search);

        // 영상 목록. 원격이면 전체 영상을 서버별로 묶고 묶음마다 연결 상태를 보인다.
        let visible = state.visible();
        let grouped = state.source == Source::Remote && state.library.is_none();
        let rows: Vec<Row> = if grouped {
            let mut rows = Vec::new();
            for group in &state.groups {
                let videos: Vec<&&VideoEntry> = visible
                    .iter()
                    .filter(|video| video.server == group.server)
                    .collect();
                let (detail, error) = if let Some(error) = &group.error {
                    (format!("⚠︎ {error}"), true)
                } else if group.loading {
                    ("불러오는 중…".to_string(), false)
                } else if videos.len() == group.videos.len() {
                    (format!("영상 {}개", group.videos.len()), false)
                } else {
                    (
                        format!("영상 {}/{}개", videos.len(), group.videos.len()),
                        false,
                    )
                };
                rows.push(Row::Header {
                    title: group.label.clone(),
                    detail,
                    error,
                });
                rows.extend(
                    videos
                        .into_iter()
                        .map(|video| Row::Video(VideoRow::new(video))),
                );
            }
            rows
        } else {
            visible
                .into_iter()
                .map(|video| Row::Video(VideoRow::new(video)))
                .collect()
        };
        if *shared.rows.borrow() != rows {
            *shared.rows.borrow_mut() = rows;
            shared.videos.reloadData();
        }
        let current_row = state.current.as_ref().and_then(|current| {
            shared
                .rows
                .borrow()
                .iter()
                .position(|row| matches!(row, Row::Video(video) if &video.key == current))
        });
        select_row(&shared.videos, current_row);

        snapshot.groups = state
            .groups
            .iter()
            .map(|group| GroupInfo {
                server: group.server.clone(),
                label: group.label.clone(),
                folders: group.folders.clone(),
                playlists: group
                    .playlists
                    .iter()
                    .map(|p| (group.key(&p.name), p.name.clone()))
                    .collect(),
                available: group.error.is_none(),
            })
            .collect();
        snapshot.library = state.library.clone();
        snapshot.current = state.current_video().map(VideoRow::new);
        let current_has_playlists = snapshot
            .current
            .as_ref()
            .and_then(|video| snapshot.group(video.server.as_deref()))
            .is_some_and(|group| !group.playlists.is_empty());
        let any_group = snapshot.groups.iter().any(|group| group.available);
        snapshot.has_source = has_source;
        let busy = state.loading;
        for (item, need) in shared.menu.borrow().iter() {
            let enabled = !busy
                && has_source
                && match need {
                    Need::Source => any_group,
                    Need::Video => snapshot.current.is_some(),
                    Need::VideoAndPlaylists => current_has_playlists,
                    Need::VideoInPlaylist => {
                        snapshot.current.is_some() && snapshot.library.is_some()
                    }
                    Need::Playlists => !snapshot.playlists.is_empty(),
                };
            item.setEnabled(enabled);
        }
        shared.manage.setEnabled(has_source);
        drop(snapshot);

        // 상태 줄.
        let (status, error) = if let Some(error) = &state.error {
            (format!("⚠︎ {error}"), true)
        } else if state.loading {
            ("불러오는 중…".to_string(), false)
        } else if let Some(notice) = &state.notice {
            (notice.clone(), false)
        } else if !has_source {
            (NO_FOLDER.to_string(), false)
        } else {
            let place = match state.source {
                Source::Local => "이 Mac".to_string(),
                Source::Remote if state.groups.len() > 1 => {
                    format!("원격 서버 {}개", state.groups.len())
                }
                Source::Remote => "원격 서버".to_string(),
            };
            let mut text = format!("{place} · 영상 {}개", state.videos.len());
            let failed = state.failed_groups();
            if failed > 0 && state.groups.len() > 1 {
                text.push_str(&format!(" · 연결 실패 {failed}개"));
            }
            if let Some(library) = &state.library {
                text.push_str(&format!(" · 재생목록 {library}"));
            }
            (text, false)
        };
        shared.status.setStringValue(&ns(&status));
        shared.status.setTextColor(Some(&*if error {
            NSColor::systemRedColor()
        } else {
            NSColor::secondaryLabelColor()
        }));

        // 플레이어: 위치가 바뀔 때만 새로 연다(이름만 바뀐 원격 영상은 끊지 않는다).
        let location = state.current_video().map(|video| video.location.clone());
        let same = shared
            .loaded
            .borrow()
            .as_ref()
            .map(|loaded| &loaded.location)
            == location.as_ref();
        if !same {
            shared.unload();
            shared.position.set(0.0);
            if let Some(location) = location {
                Shared::load(&self.shared, location);
            }
        }

        let hint = if !has_source {
            NO_FOLDER
        } else if state.loading && state.videos.is_empty() {
            "불러오는 중…"
        } else if state.videos.is_empty() && state.failed_groups() > 0 {
            "서버에 연결하지 못했습니다"
        } else if state.videos.is_empty() {
            "재생할 영상(mp4·m4v·mov)이 없습니다"
        } else if !shared
            .rows
            .borrow()
            .iter()
            .any(|row| matches!(row, Row::Video(_)))
        {
            "검색 결과가 없습니다"
        } else {
            "목록에서 영상을 선택하세요"
        };
        shared.hint.setStringValue(&ns(hint));
        shared
            .placeholder
            .setHidden(shared.loaded.borrow().is_some());

        // 타임라인: 목차와 스크립트.
        let video = state.current_video();
        let chapters = video.map(|v| v.timeline.clone()).unwrap_or_default();
        let script = video.map(|v| v.script.clone()).unwrap_or_default();
        let mut changed = false;
        if *shared.chapters.borrow() != chapters {
            *shared.chapters.borrow_mut() = chapters;
            changed = true;
        }
        if *shared.script.borrow() != script {
            *shared.script.borrow_mut() = script;
            changed = true;
        }
        shared.show_timeline(changed, state.current.is_some());
    }
}

/// 재생 위치 `seconds` 에 해당하는 행: 시작 시각이 지난 마지막 행.
fn active_index(times: &[f64], seconds: f64) -> Option<usize> {
    times.iter().rposition(|time| *time <= seconds + 0.05)
}

/// 눌린 행. 마우스가 아닌 동작(손쉬운 사용 등)이면 선택한 행.
fn acted_row(table: &NSTableView) -> NSInteger {
    match table.clickedRow() {
        row if row >= 0 => row,
        _ => table.selectedRow(),
    }
}

fn select_row(table: &NSTableView, row: Option<usize>) {
    match row {
        Some(row) => {
            if table.selectedRow() != row as NSInteger {
                table.selectRowIndexes_byExtendingSelection(
                    &NSIndexSet::indexSetWithIndex(row),
                    false,
                );
            }
            table.scrollRowToVisible(row as NSInteger);
        }
        None => unsafe { table.deselectAll(None) },
    }
}

impl Shared {
    fn command(&self, action: module_api::ActionId, payload: Payload) {
        (self.send)(Command { action, payload });
    }

    fn load(this: &Rc<Self>, location: VideoLocation) {
        let mtm = MainThreadMarker::from(&*this.root);
        let url = match &location {
            VideoLocation::File(path) => match path.to_str() {
                Some(path) => NSURL::fileURLWithPath(&NSString::from_str(path)),
                None => return,
            },
            VideoLocation::Url(url) => match NSURL::URLWithString(&NSString::from_str(url)) {
                Some(url) => url,
                None => return,
            },
        };
        let item = unsafe { AVPlayerItem::playerItemWithURL(&url, mtm) };
        let player = unsafe { AVPlayer::playerWithPlayerItem(Some(&item), mtm) };
        let send = this.send.clone();
        let ended = RcBlock::new(move |_: NonNull<NSNotification>| {
            send(Command {
                action: actions::PLAYBACK_ENDED,
                payload: Payload::Empty,
            });
        });
        let ended = unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(AVPlayerItemDidPlayToEndTimeNotification),
                Some(&item),
                Some(&NSOperationQueue::mainQueue()),
                &ended,
            )
        };
        let weak: Weak<Self> = Rc::downgrade(this);
        let ticks = media::add_time_observer(&player, 0.5, move |seconds| {
            if let Some(shared) = weak.upgrade() {
                shared.highlight(seconds);
            }
        });
        unsafe {
            this.player_view.setPlayer(Some(&player));
            player.play();
        }
        *this.loaded.borrow_mut() = Some(Loaded {
            location,
            player,
            ended,
            ticks,
        });
    }

    fn unload(&self) {
        if let Some(loaded) = self.loaded.borrow_mut().take() {
            unsafe {
                NSNotificationCenter::defaultCenter()
                    .removeObserver(AsRef::<AnyObject>::as_ref(&*loaded.ended));
                loaded.player.pause();
                self.player_view.setPlayer(None);
            }
            media::remove_time_observer(&loaded.player, &loaded.ticks);
        }
    }

    /// 보여 줄 목록을 정하고(사용자 선택 → 비었으면 다른 쪽) 표와 제목·전환 버튼을 맞춘다.
    /// `reload` 면 내용이 바뀐 것으로 보고 표를 다시 읽는다.
    fn show_timeline(&self, reload: bool, has_video: bool) {
        let has_chapters = !self.chapters.borrow().is_empty();
        let has_script = !self.script.borrow().is_empty();
        let chosen = LAST_MODE.get();
        let mode = chosen.effective(has_chapters, has_script);
        if reload || mode != self.shown_mode.get() {
            self.shown_mode.set(mode);
            self.active_row.set(None);
            self.timeline.reloadData();
            unsafe { self.timeline.deselectAll(None) };
            self.highlight(self.position.get());
        }
        // 둘 다 있을 때만 전환 버튼을 보인다. 선택 표시는 지금 보이는 쪽.
        self.timeline_mode.setHidden(!(has_chapters && has_script));
        if let Some(mode) = mode {
            self.timeline_mode.setSelectedSegment(mode.segment());
        }
        let title = match (has_video, mode) {
            (false, _) => "타임라인",
            (true, None) => "타임라인 없음",
            (true, Some(TimelineMode::Chapters)) => "목차 — 누르면 그 시간으로 이동합니다",
            (true, Some(TimelineMode::Script)) => "스크립트 — 누르면 그 문장으로 이동합니다",
        };
        self.timeline_title.setStringValue(&ns(title));
        let empty = mode.is_none();
        self.timeline_scroll.setHidden(empty);
        self.timeline_height
            .setConstant(if empty { 0.0 } else { TIMELINE_HEIGHT });
    }

    /// 지금 표에 보이는 목록의 시작 시각들.
    fn times(&self) -> Vec<f64> {
        match self.shown_mode.get() {
            Some(TimelineMode::Chapters) => self.chapters.borrow().iter().map(|c| c.time).collect(),
            Some(TimelineMode::Script) => self.script.borrow().iter().map(|l| l.time).collect(),
            None => Vec::new(),
        }
    }

    /// 표의 한 행: 시각과 문구.
    fn timeline_row(&self, row: usize) -> Option<(f64, String)> {
        match self.shown_mode.get()? {
            TimelineMode::Chapters => self
                .chapters
                .borrow()
                .get(row)
                .map(|c| (c.time, c.title.clone())),
            TimelineMode::Script => self
                .script
                .borrow()
                .get(row)
                .map(|l| (l.time, l.text.clone())),
        }
    }

    /// 재생 위치에 해당하는 타임라인 행을 강조한다. 스크립트는 현재 문장이 보이도록 스크롤한다.
    fn highlight(&self, seconds: f64) {
        self.position.set(seconds);
        let index = active_index(&self.times(), seconds);
        if index != self.active_row.get() {
            self.active_row.set(index);
            select_row(&self.timeline, index);
        }
    }

    fn seek(&self, row: usize) {
        let Some((time, _)) = self.timeline_row(row) else {
            return;
        };
        if let Some(loaded) = self.loaded.borrow().as_ref() {
            media::seek_exact(&loaded.player, time);
        }
        self.highlight(time);
    }

    fn current(&self) -> Option<VideoRow> {
        self.snapshot.borrow().current.clone()
    }

    fn is_header(&self, row: NSInteger) -> bool {
        usize::try_from(row)
            .ok()
            .is_some_and(|row| matches!(self.rows.borrow().get(row), Some(Row::Header { .. })))
    }

    /// 새 폴더·새 재생목록을 만들 묶음을 고른다. 묶음이 하나면 묻지 않는다.
    /// 여럿이면 지금 영상의 묶음을 먼저 고른 채로 보인다.
    fn target_groups(&self) -> (Vec<GroupInfo>, usize) {
        let snapshot = self.snapshot.borrow();
        let groups: Vec<GroupInfo> = snapshot
            .groups
            .iter()
            .filter(|group| group.available)
            .cloned()
            .collect();
        let selected = snapshot
            .current
            .as_ref()
            .and_then(|video| groups.iter().position(|g| g.server == video.server))
            .unwrap_or(0);
        (groups, selected)
    }
}

impl Snapshot {
    fn group(&self, server: Option<&str>) -> Option<&GroupInfo> {
        self.groups
            .iter()
            .find(|group| group.server.as_deref() == server)
    }
}

/// 묶음의 항목 이름을 명령에 쓰는 키로 바꾼다(`LibraryGroup::key` 와 같은 규칙).
fn group_key(group: &GroupInfo, name: &str) -> String {
    scoped_key(group.server.as_deref(), name)
}

impl Drop for VideoPlayerSurface {
    fn drop(&mut self) {
        self.shared.unload();
        self.shared.root.removeFromSuperview();
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PeacePieceVideoPlayerMainControls"]
    #[ivars = Rc<Shared>]
    struct Controls;

    unsafe impl NSObjectProtocol for Controls {}
    unsafe impl NSControlTextEditingDelegate for Controls {}

    unsafe impl NSTableViewDataSource for Controls {
        #[unsafe(method(numberOfRowsInTableView:))]
        fn number_of_rows(&self, table: &NSTableView) -> NSInteger {
            let shared = self.ivars();
            (if table.tag() == VIDEO_TABLE {
                shared.rows.borrow().len()
            } else {
                shared.times().len()
            }) as NSInteger
        }
    }

    unsafe impl NSTableViewDelegate for Controls {
        #[unsafe(method_id(tableView:viewForTableColumn:row:))]
        fn view_for_row(
            &self,
            table: &NSTableView,
            _column: Option<&NSTableColumn>,
            row: NSInteger,
        ) -> Option<Retained<NSView>> {
            self.ivars().row_view(self.mtm(), table, row)
        }

        #[unsafe(method(tableView:heightOfRow:))]
        fn height_of_row(&self, table: &NSTableView, row: NSInteger) -> f64 {
            if table.tag() == VIDEO_TABLE && self.ivars().is_header(row) {
                HEADER_HEIGHT
            } else {
                table.rowHeight()
            }
        }

        #[unsafe(method(tableView:isGroupRow:))]
        fn is_group_row(&self, table: &NSTableView, row: NSInteger) -> bool {
            table.tag() == VIDEO_TABLE && self.ivars().is_header(row)
        }

        #[unsafe(method(tableView:shouldSelectRow:))]
        fn should_select_row(&self, table: &NSTableView, row: NSInteger) -> bool {
            table.tag() != VIDEO_TABLE || !self.ivars().is_header(row)
        }
    }

    impl Controls {
        #[unsafe(method(sourceChanged:))]
        fn source_changed(&self, sender: &NSPopUpButton) {
            let shared = self.ivars();
            let index = sender.indexOfSelectedItem();
            let choice = usize::try_from(index)
                .ok()
                .and_then(|index| shared.snapshot.borrow().sources.get(index).copied());
            if let Some(choice) = choice {
                shared.command(actions::SET_SOURCE, Payload::Choice(choice));
            }
        }

        #[unsafe(method(libraryChanged:))]
        fn library_changed(&self, sender: &NSPopUpButton) {
            let shared = self.ivars();
            let index = sender.indexOfSelectedItem();
            let name = match usize::try_from(index) {
                Ok(0) | Err(_) => String::new(),
                Ok(index) => shared
                    .snapshot
                    .borrow()
                    .playlists
                    .get(index - 1)
                    .map(|(key, _)| key.clone())
                    .unwrap_or_default(),
            };
            shared.command(actions::SELECT_LIBRARY, Payload::Text(name));
        }

        #[unsafe(method(searchChanged:))]
        fn search_changed(&self, sender: &NSSearchField) {
            let text = sender.stringValue().to_string();
            self.ivars().command(actions::SEARCH, Payload::Text(text));
        }

        #[unsafe(method(refresh:))]
        fn refresh(&self, _sender: &AnyObject) {
            self.ivars().command(actions::REFRESH, Payload::Empty);
        }

        #[unsafe(method(videoClicked:))]
        fn video_clicked(&self, sender: &NSTableView) {
            let shared = self.ivars();
            let name = usize::try_from(acted_row(sender))
                .ok()
                .and_then(|row| match shared.rows.borrow().get(row) {
                    Some(Row::Video(video)) => Some(video.key.clone()),
                    _ => None,
                });
            if let Some(name) = name {
                shared.command(actions::SELECT_VIDEO, Payload::Text(name));
            }
        }

        #[unsafe(method(chapterClicked:))]
        fn chapter_clicked(&self, sender: &NSTableView) {
            if let Ok(row) = usize::try_from(acted_row(sender)) {
                self.ivars().seek(row);
            }
        }

        #[unsafe(method(timelineModeChanged:))]
        fn timeline_mode_changed(&self, sender: &NSSegmentedControl) {
            let mode = match sender.selectedSegment() {
                1 => TimelineMode::Script,
                _ => TimelineMode::Chapters,
            };
            LAST_MODE.set(mode);
            let shared = self.ivars();
            let has_video = shared.snapshot.borrow().current.is_some();
            shared.show_timeline(false, has_video);
        }

        #[unsafe(method(newFolder:))]
        fn new_folder(&self, _sender: &AnyObject) {
            let shared = self.ivars().clone();
            let (groups, selected) = shared.target_groups();
            let labels: Vec<String> = groups.iter().map(|g| g.label.clone()).collect();
            dialogs::prompt_text_in(
                &self.ivars().root,
                "새 폴더",
                "영상 폴더 안에 만들 폴더의 경로를 입력하세요(예: 강의/1주차).",
                &labels,
                selected,
                "만들기",
                move |index, name| {
                    if let Some(group) = groups.get(index) {
                        let key = group_key(group, &name);
                        shared.command(actions::CREATE_FOLDER, Payload::Text(key));
                    }
                },
            );
        }

        #[unsafe(method(renameVideo:))]
        fn rename_video(&self, _sender: &AnyObject) {
            let shared = self.ivars().clone();
            let Some(video) = shared.current() else { return };
            dialogs::prompt_text(
                &self.ivars().root,
                "이름 변경",
                &format!("‘{}’ 의 새 파일 이름을 입력하세요. 확장자를 빼면 원래 확장자를 붙입니다.", video.file_name),
                &video.file_name,
                "이름 변경",
                move |new_name| {
                    let body = json!({ "name": video.key, "newName": new_name });
                    shared.command(actions::RENAME_VIDEO, Payload::Text(body.to_string()));
                },
            );
        }

        #[unsafe(method(moveVideo:))]
        fn move_video(&self, _sender: &AnyObject) {
            let shared = self.ivars().clone();
            let Some(video) = shared.current() else { return };
            let folders = shared
                .snapshot
                .borrow()
                .group(video.server.as_deref())
                .map(|group| group.folders.clone())
                .unwrap_or_default();
            let mut options = vec![TOP_LEVEL.to_string()];
            options.extend(folders.iter().cloned());
            let selected = folders
                .iter()
                .position(|folder| *folder == video.folder)
                .map_or(0, |index| index + 1);
            dialogs::choose(
                &self.ivars().root,
                "폴더로 이동",
                &format!("‘{}’ 을(를) 옮길 폴더를 고르세요.", video.file_name),
                &options,
                selected,
                "이동",
                move |index| {
                    let folder = if index == 0 { String::new() } else { folders[index - 1].clone() };
                    let body = json!({ "name": video.key, "folder": folder });
                    shared.command(actions::MOVE_VIDEO, Payload::Text(body.to_string()));
                },
            );
        }

        #[unsafe(method(deleteVideo:))]
        fn delete_video(&self, _sender: &AnyObject) {
            let shared = self.ivars().clone();
            let Some(video) = shared.current() else { return };
            dialogs::confirm(
                &self.ivars().root,
                &format!("‘{}’ 을(를) 휴지통으로 옮길까요?", video.file_name),
                "타임라인 파일도 함께 옮기고, 재생목록에서도 뺍니다.",
                "휴지통으로 이동",
                move || shared.command(actions::DELETE_VIDEO, Payload::Text(video.key.clone())),
            );
        }

        #[unsafe(method(newPlaylist:))]
        fn new_playlist(&self, _sender: &AnyObject) {
            let shared = self.ivars().clone();
            let (groups, selected) = shared.target_groups();
            let labels: Vec<String> = groups.iter().map(|g| g.label.clone()).collect();
            dialogs::prompt_text_in(
                &self.ivars().root,
                "새 재생목록",
                "재생목록 이름을 입력하세요. 재생목록에는 같은 서버의 영상만 넣을 수 있습니다.",
                &labels,
                selected,
                "만들기",
                move |index, name| {
                    if let Some(group) = groups.get(index) {
                        let key = group_key(group, &name);
                        shared.command(actions::CREATE_PLAYLIST, Payload::Text(key));
                    }
                },
            );
        }

        #[unsafe(method(addToPlaylist:))]
        fn add_to_playlist(&self, _sender: &AnyObject) {
            let shared = self.ivars().clone();
            let Some(video) = shared.current() else { return };
            let playlists = shared
                .snapshot
                .borrow()
                .group(video.server.as_deref())
                .map(|group| group.playlists.clone())
                .unwrap_or_default();
            let library = shared.snapshot.borrow().library.clone();
            let selected = playlists
                .iter()
                .position(|(key, _)| Some(key) == library.as_ref())
                .unwrap_or(0);
            let titles: Vec<String> = playlists.iter().map(|(_, name)| name.clone()).collect();
            dialogs::choose(
                &self.ivars().root,
                "재생목록에 추가",
                &format!("‘{}’ 을(를) 더할 재생목록을 고르세요.", video.file_name),
                &titles,
                selected,
                "추가",
                move |index| {
                    let body = json!({ "playlist": playlists[index].0, "name": video.key });
                    shared.command(actions::ADD_TO_PLAYLIST, Payload::Text(body.to_string()));
                },
            );
        }

        #[unsafe(method(removeFromPlaylist:))]
        fn remove_from_playlist(&self, _sender: &AnyObject) {
            let shared = self.ivars();
            let Some(video) = shared.current() else { return };
            let Some(playlist) = shared.snapshot.borrow().library.clone() else { return };
            let body = json!({ "playlist": playlist, "name": video.key });
            shared.command(actions::REMOVE_FROM_PLAYLIST, Payload::Text(body.to_string()));
        }

        #[unsafe(method(deletePlaylist:))]
        fn delete_playlist(&self, _sender: &AnyObject) {
            let shared = self.ivars().clone();
            let (playlists, selected) = shared.playlist_choice();
            let titles: Vec<String> = playlists.iter().map(|(_, title)| title.clone()).collect();
            dialogs::choose(
                &self.ivars().root,
                "재생목록 삭제",
                "지울 재생목록을 고르세요. 영상 파일은 지우지 않습니다.",
                &titles,
                selected,
                "삭제",
                move |index| {
                    let key = playlists[index].0.clone();
                    shared.command(actions::DELETE_PLAYLIST, Payload::Text(key));
                },
            );
        }
    }
);

impl Shared {
    fn row_view(
        &self,
        mtm: MainThreadMarker,
        table: &NSTableView,
        row: NSInteger,
    ) -> Option<Retained<NSView>> {
        let shared = self;
        let row = usize::try_from(row).ok()?;
        if table.tag() == VIDEO_TABLE {
            let rows = shared.rows.borrow();
            let video = match rows.get(row)? {
                Row::Video(video) => video,
                Row::Header {
                    title,
                    detail,
                    error,
                } => {
                    let title = label(title, mtm);
                    title.setFont(Some(&NSFont::boldSystemFontOfSize(12.0)));
                    let detail = secondary_label(detail, 11.0, mtm);
                    detail.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
                    detail.setToolTip(Some(&detail.stringValue()));
                    if *error {
                        detail.setTextColor(Some(&NSColor::systemRedColor()));
                    }
                    detail.setContentCompressionResistancePriority_forOrientation(
                        1.0,
                        objc2_app_kit::NSLayoutConstraintOrientation::Horizontal,
                    );
                    let stack = NSStackView::new(mtm);
                    stack.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
                    stack.setSpacing(6.0);
                    stack.setEdgeInsets(objc2_foundation::NSEdgeInsets {
                        top: 2.0,
                        left: 10.0,
                        bottom: 2.0,
                        right: 8.0,
                    });
                    stack.addArrangedSubview(&title);
                    stack.addArrangedSubview(&detail);
                    return Some(Retained::into_super(stack));
                }
            };
            let name = label(&video.file_name, mtm);
            name.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
            let stack = NSStackView::new(mtm);
            stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
            stack.setAlignment(objc2_app_kit::NSLayoutAttribute::Leading);
            stack.setSpacing(1.0);
            stack.setEdgeInsets(objc2_foundation::NSEdgeInsets {
                top: 2.0,
                left: 10.0,
                bottom: 2.0,
                right: 8.0,
            });
            stack.addArrangedSubview(&name);
            if !video.folder.is_empty() {
                let folder = secondary_label(&video.folder, 11.0, mtm);
                folder.setLineBreakMode(NSLineBreakMode::ByTruncatingHead);
                stack.addArrangedSubview(&folder);
            }
            Some(Retained::into_super(stack))
        } else {
            let (time, title) = shared.timeline_row(row)?;
            let text = label(&format!("  {}   {}", media::clock(time), title), mtm);
            // 긴 문장은 말줄임하고, 마우스를 올리면 전체 문장을 보인다.
            text.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
            text.setToolTip(Some(&ns(&title)));
            Some(Retained::into_super(Retained::into_super(text)))
        }
    }

    /// 재생목록 `(키, 표시 이름)` 들과, 지금 보고 있는 재생목록의 위치(없으면 0).
    fn playlist_choice(&self) -> (Vec<(String, String)>, usize) {
        let snapshot = self.snapshot.borrow();
        let selected = snapshot
            .library
            .as_ref()
            .and_then(|key| snapshot.playlists.iter().position(|(k, _)| k == key))
            .unwrap_or(0);
        (snapshot.playlists.clone(), selected)
    }
}

impl Controls {
    fn new(mtm: MainThreadMarker, shared: Rc<Shared>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(shared);
        unsafe { msg_send![super(this), init] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_mode_falls_back_to_the_other_list() {
        use TimelineMode::*;
        assert_eq!(Chapters.effective(true, true), Some(Chapters));
        assert_eq!(Script.effective(true, true), Some(Script));
        assert_eq!(Script.effective(true, false), Some(Chapters));
        assert_eq!(Chapters.effective(false, true), Some(Script));
        assert_eq!(Script.effective(false, false), None);
    }

    #[test]
    fn active_index_is_last_started_row() {
        let times = [0.0, 2.5, 5.0];
        assert_eq!(active_index(&times, 0.0), Some(0));
        assert_eq!(active_index(&times, 2.46), Some(1));
        assert_eq!(active_index(&times, 4.9), Some(1));
        assert_eq!(active_index(&times, 9.0), Some(2));
        assert_eq!(active_index(&[1.0], 0.5), None);
    }
}
