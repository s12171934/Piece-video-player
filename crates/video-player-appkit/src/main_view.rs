//! 메인 화면(표면 `main`). 왼쪽 사이드바에서 영상을 고르고 관리하며, 오른쪽에서 재생하고
//! 타임라인으로 이동한다.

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
    NSLineBreakMode, NSMenuItem, NSPopUpButton, NSScrollView, NSSearchField, NSStackView,
    NSTableColumn, NSTableColumnResizingOptions, NSTableView, NSTableViewColumnAutoresizingStyle,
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
use video_player::{Source, TITLE, VideoLocation, VideoPlayerState, actions, protocol::Chapter};

const SIDEBAR_WIDTH: f64 = 250.0;
/// 표면 최소 크기. 보드 계약의 상한(764×572pt)보다 작게 둔다.
const MIN_WIDTH: f64 = 640.0;
const MIN_HEIGHT: f64 = 440.0;
const MIN_PLAYER_HEIGHT: f64 = 160.0;
const TIMELINE_HEIGHT: f64 = 150.0;
const VIDEO_TABLE: NSInteger = 1;
const CHAPTER_TABLE: NSInteger = 2;
const ALL_VIDEOS: &str = "전체 영상";
const NO_FOLDER: &str = "피스 설정에서 영상 폴더를 지정하세요";
const TOP_LEVEL: &str = "(최상위)";

#[derive(Clone, Debug, PartialEq)]
struct VideoRow {
    name: String,
    file_name: String,
    folder: String,
}

/// 관리 메뉴가 쓰는 마지막 상태.
#[derive(Default)]
struct Snapshot {
    sources: Vec<&'static str>,
    playlists: Vec<String>,
    folders: Vec<String>,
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
    timeline_scroll: Retained<NSScrollView>,
    timeline: Retained<NSTableView>,
    timeline_height: Retained<NSLayoutConstraint>,
    menu: RefCell<Vec<(Retained<NSMenuItem>, Need)>>,
    rows: RefCell<Vec<VideoRow>>,
    chapters: RefCell<Vec<Chapter>>,
    active_chapter: Cell<Option<usize>>,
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
            timeline_title
                .topAnchor()
                .constraintEqualToAnchor_constant(&player_view.bottomAnchor(), 6.0),
            timeline_title
                .leadingAnchor()
                .constraintEqualToAnchor_constant(&content, 12.0),
            timeline_title
                .trailingAnchor()
                .constraintEqualToAnchor_constant(&root.trailingAnchor(), -12.0),
            timeline_scroll
                .topAnchor()
                .constraintEqualToAnchor_constant(&timeline_title.bottomAnchor(), 4.0),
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
            timeline_scroll,
            timeline,
            timeline_height,
            menu: RefCell::new(Vec::new()),
            rows: RefCell::new(Vec::new()),
            chapters: RefCell::new(Vec::new()),
            active_chapter: Cell::new(None),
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

        // 라이브러리: 전체 영상 + 재생목록.
        let playlists: Vec<String> = state.playlists.iter().map(|p| p.name.clone()).collect();
        if snapshot.playlists != playlists || shared.library.numberOfItems() == 0 {
            shared.library.removeAllItems();
            shared.library.addItemWithTitle(&ns(ALL_VIDEOS));
            for name in &playlists {
                shared.library.addItemWithTitle(&ns(name));
            }
            snapshot.playlists = playlists;
        }
        let selected = state
            .library
            .as_ref()
            .and_then(|name| snapshot.playlists.iter().position(|p| p == name))
            .map_or(0, |index| index + 1);
        shared.library.selectItemAtIndex(selected as isize);
        let has_source = state.local_available() || state.remote_available();
        shared.library.setEnabled(has_source);
        shared.search.setEnabled(has_source);
        set_text(&shared.search, &state.search);

        // 영상 목록.
        let rows: Vec<VideoRow> = state
            .visible()
            .into_iter()
            .map(|video| VideoRow {
                name: video.name.clone(),
                file_name: video.file_name().to_string(),
                folder: video.folder().to_string(),
            })
            .collect();
        if *shared.rows.borrow() != rows {
            *shared.rows.borrow_mut() = rows;
            shared.videos.reloadData();
        }
        let current_row = state.current.as_ref().and_then(|current| {
            shared
                .rows
                .borrow()
                .iter()
                .position(|row| &row.name == current)
        });
        select_row(&shared.videos, current_row);

        snapshot.folders = state.folders.clone();
        snapshot.library = state.library.clone();
        snapshot.current = state.current_video().map(|video| VideoRow {
            name: video.name.clone(),
            file_name: video.file_name().to_string(),
            folder: video.folder().to_string(),
        });
        snapshot.has_source = has_source;
        let busy = state.loading;
        for (item, need) in shared.menu.borrow().iter() {
            let enabled = !busy
                && has_source
                && match need {
                    Need::Source => true,
                    Need::Video => snapshot.current.is_some(),
                    Need::VideoAndPlaylists => {
                        snapshot.current.is_some() && !snapshot.playlists.is_empty()
                    }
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
                Source::Local => "이 Mac",
                Source::Remote => "원격 서버",
            };
            let mut text = format!("{place} · 영상 {}개", state.videos.len());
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
            if let Some(location) = location {
                Shared::load(&self.shared, location);
            }
        }

        let hint = if !has_source {
            NO_FOLDER
        } else if state.loading && state.videos.is_empty() {
            "불러오는 중…"
        } else if state.videos.is_empty() {
            "재생할 영상(mp4·m4v·mov)이 없습니다"
        } else if shared.rows.borrow().is_empty() {
            "검색 결과가 없습니다"
        } else {
            "목록에서 영상을 선택하세요"
        };
        shared.hint.setStringValue(&ns(hint));
        shared
            .placeholder
            .setHidden(shared.loaded.borrow().is_some());

        // 타임라인.
        let chapters = state
            .current_video()
            .map(|video| video.timeline.clone())
            .unwrap_or_default();
        if *shared.chapters.borrow() != chapters {
            *shared.chapters.borrow_mut() = chapters;
            shared.active_chapter.set(None);
            shared.timeline.reloadData();
            unsafe { shared.timeline.deselectAll(None) };
        }
        let empty = shared.chapters.borrow().is_empty();
        shared
            .timeline_title
            .setStringValue(&ns(match (state.current.is_some(), empty) {
                (false, _) => "타임라인",
                (true, true) => "타임라인 없음",
                (true, false) => "타임라인 — 누르면 그 시간으로 이동합니다",
            }));
        shared.timeline_scroll.setHidden(empty);
        shared
            .timeline_height
            .setConstant(if empty { 0.0 } else { TIMELINE_HEIGHT });
    }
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

    /// 재생 위치에 해당하는 타임라인 행을 강조한다.
    fn highlight(&self, seconds: f64) {
        let index = self
            .chapters
            .borrow()
            .iter()
            .rposition(|chapter| chapter.time <= seconds + 0.05);
        if index != self.active_chapter.get() {
            self.active_chapter.set(index);
            select_row(&self.timeline, index);
        }
    }

    fn seek(&self, row: usize) {
        let Some(time) = self.chapters.borrow().get(row).map(|chapter| chapter.time) else {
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
                shared.chapters.borrow().len()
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
                    .cloned()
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
                .and_then(|row| shared.rows.borrow().get(row).map(|row| row.name.clone()));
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

        #[unsafe(method(newFolder:))]
        fn new_folder(&self, _sender: &AnyObject) {
            let shared = self.ivars().clone();
            dialogs::prompt_text(
                &self.ivars().root,
                "새 폴더",
                "영상 폴더 안에 만들 폴더의 경로를 입력하세요(예: 강의/1주차).",
                "",
                "만들기",
                move |name| shared.command(actions::CREATE_FOLDER, Payload::Text(name)),
            );
        }

        #[unsafe(method(renameVideo:))]
        fn rename_video(&self, _sender: &AnyObject) {
            let shared = self.ivars().clone();
            let Some(video) = shared.current() else { return };
            dialogs::prompt_text(
                &self.ivars().root,
                "이름 변경",
                &format!("‘{}’ 의 새 파일 이름을 입력하세요. 확장자를 빼면 원래 확장자를 붙입니다.", video.name),
                &video.file_name,
                "이름 변경",
                move |new_name| {
                    let body = json!({ "name": video.name, "newName": new_name });
                    shared.command(actions::RENAME_VIDEO, Payload::Text(body.to_string()));
                },
            );
        }

        #[unsafe(method(moveVideo:))]
        fn move_video(&self, _sender: &AnyObject) {
            let shared = self.ivars().clone();
            let Some(video) = shared.current() else { return };
            let folders = shared.snapshot.borrow().folders.clone();
            let mut options = vec![TOP_LEVEL.to_string()];
            options.extend(folders.iter().cloned());
            let selected = folders
                .iter()
                .position(|folder| *folder == video.folder)
                .map_or(0, |index| index + 1);
            dialogs::choose(
                &self.ivars().root,
                "폴더로 이동",
                &format!("‘{}’ 을(를) 옮길 폴더를 고르세요.", video.name),
                &options,
                selected,
                "이동",
                move |index| {
                    let folder = if index == 0 { String::new() } else { folders[index - 1].clone() };
                    let body = json!({ "name": video.name, "folder": folder });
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
                move || shared.command(actions::DELETE_VIDEO, Payload::Text(video.name.clone())),
            );
        }

        #[unsafe(method(newPlaylist:))]
        fn new_playlist(&self, _sender: &AnyObject) {
            let shared = self.ivars().clone();
            dialogs::prompt_text(
                &self.ivars().root,
                "새 재생목록",
                "재생목록 이름을 입력하세요.",
                "",
                "만들기",
                move |name| shared.command(actions::CREATE_PLAYLIST, Payload::Text(name)),
            );
        }

        #[unsafe(method(addToPlaylist:))]
        fn add_to_playlist(&self, _sender: &AnyObject) {
            let shared = self.ivars().clone();
            let Some(video) = shared.current() else { return };
            let (playlists, selected) = shared.playlist_choice();
            let names = playlists.clone();
            dialogs::choose(
                &self.ivars().root,
                "재생목록에 추가",
                &format!("‘{}’ 을(를) 더할 재생목록을 고르세요.", video.file_name),
                &playlists,
                selected,
                "추가",
                move |index| {
                    let body = json!({ "playlist": names[index], "name": video.name });
                    shared.command(actions::ADD_TO_PLAYLIST, Payload::Text(body.to_string()));
                },
            );
        }

        #[unsafe(method(removeFromPlaylist:))]
        fn remove_from_playlist(&self, _sender: &AnyObject) {
            let shared = self.ivars();
            let Some(video) = shared.current() else { return };
            let Some(playlist) = shared.snapshot.borrow().library.clone() else { return };
            let body = json!({ "playlist": playlist, "name": video.name });
            shared.command(actions::REMOVE_FROM_PLAYLIST, Payload::Text(body.to_string()));
        }

        #[unsafe(method(deletePlaylist:))]
        fn delete_playlist(&self, _sender: &AnyObject) {
            let shared = self.ivars().clone();
            let (playlists, selected) = shared.playlist_choice();
            let names = playlists.clone();
            dialogs::choose(
                &self.ivars().root,
                "재생목록 삭제",
                "지울 재생목록을 고르세요. 영상 파일은 지우지 않습니다.",
                &playlists,
                selected,
                "삭제",
                move |index| {
                    shared.command(actions::DELETE_PLAYLIST, Payload::Text(names[index].clone()));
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
            let video = rows.get(row)?;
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
            let chapters = shared.chapters.borrow();
            let chapter = chapters.get(row)?;
            let text = label(
                &format!("  {}   {}", media::clock(chapter.time), chapter.title),
                mtm,
            );
            text.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
            Some(Retained::into_super(Retained::into_super(text)))
        }
    }

    /// 재생목록 이름들과, 지금 보고 있는 재생목록의 위치(없으면 0).
    fn playlist_choice(&self) -> (Vec<String>, usize) {
        let snapshot = self.snapshot.borrow();
        let selected = snapshot
            .library
            .as_ref()
            .and_then(|name| snapshot.playlists.iter().position(|p| p == name))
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
