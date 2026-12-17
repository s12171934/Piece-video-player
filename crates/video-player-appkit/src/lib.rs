//! Video Player 의 AppKit 화면. 상단 막대(폴더 선택·폴더 이름·새로 고침·영상 목록·상태)와
//! AVKit `AVPlayerView` 로 이뤄진다. 사용자 입력은 `Command` 로만 모듈에 보내고, 화면은
//! `render(&VideoPlayerState)` 로만 갱신한다. 모든 호출은 메인 스레드에서 이뤄진다.

use block2::RcBlock;
use module_api::{Command, Payload};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject},
    sel,
};
use objc2_app_kit::{
    NSButton, NSLayoutConstraintOrientation, NSLineBreakMode, NSModalResponseOK, NSOpenPanel,
    NSPopUpButton, NSStackView, NSStackViewGravity, NSTextField, NSUserInterfaceLayoutOrientation,
    NSView,
};
use objc2_av_foundation::{AVPlayer, AVPlayerItem, AVPlayerItemDidPlayToEndTimeNotification};
use objc2_av_kit::AVPlayerView;
use objc2_foundation::{NSNotification, NSNotificationCenter, NSOperationQueue, NSString, NSURL};
use std::{cell::RefCell, path::PathBuf, ptr::NonNull, rc::Rc};
use video_player::{TITLE, VideoPlayerState, actions};

type Send = Rc<dyn Fn(Command)>;

/// 표면 최소 크기. 보드 계약의 상한(764×572pt)보다 작게 둔다.
const MIN_WIDTH: f64 = 480.0;
const MIN_HEIGHT: f64 = 320.0;

pub struct VideoPlayerSurface {
    root: Retained<NSView>,
    folder: Retained<NSTextField>,
    refresh: Retained<NSButton>,
    videos: Retained<NSPopUpButton>,
    status: Retained<NSTextField>,
    player_view: Retained<AVPlayerView>,
    placeholder: Retained<NSStackView>,
    hint: Retained<NSTextField>,
    send: Send,
    _target: Retained<Controls>,
    names: RefCell<Vec<String>>,
    loaded: RefCell<Option<Loaded>>,
}

struct Loaded {
    path: PathBuf,
    player: Retained<AVPlayer>,
    observer: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

impl VideoPlayerSurface {
    pub fn new(mtm: MainThreadMarker, send: impl Fn(Command) + 'static) -> Self {
        let send: Send = Rc::new(send);
        let label = |text: &str| NSTextField::labelWithString(&NSString::from_str(text), mtm);
        let videos = NSPopUpButton::new(mtm);
        videos.setPullsDown(false);
        let target = Controls::new(mtm, send.clone(), videos.clone());
        let button = |title: &str, action| unsafe {
            NSButton::buttonWithTitle_target_action(
                &NSString::from_str(title),
                Some(&target),
                Some(action),
                mtm,
            )
        };

        let choose = button("폴더 선택…", sel!(chooseFolder:));
        let folder = label("폴더를 선택하지 않음");
        folder.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
        folder.setContentCompressionResistancePriority_forOrientation(
            1.0,
            NSLayoutConstraintOrientation::Horizontal,
        );
        let refresh = button("새로 고침", sel!(refresh:));
        let status = label("");
        status.setTextColor(Some(&objc2_app_kit::NSColor::secondaryLabelColor()));
        unsafe {
            videos.setTarget(Some(&target));
            videos.setAction(Some(sel!(selectVideo:)));
        }

        let bar = NSStackView::new(mtm);
        bar.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        bar.setSpacing(8.0);
        for view in [&*choose as &NSView, &*folder, &*refresh, &*videos] {
            bar.addView_inGravity(view, NSStackViewGravity::Leading);
        }
        bar.addView_inGravity(&status, NSStackViewGravity::Trailing);

        let player_view = unsafe { AVPlayerView::new(mtm) };

        let title = label(TITLE);
        title.setFont(Some(&objc2_app_kit::NSFont::boldSystemFontOfSize(28.0)));
        let hint = label("영상이 있는 폴더를 선택하세요");
        hint.setTextColor(Some(&objc2_app_kit::NSColor::secondaryLabelColor()));
        let placeholder = NSStackView::new(mtm);
        placeholder.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        placeholder.setSpacing(6.0);
        placeholder.addArrangedSubview(&title);
        placeholder.addArrangedSubview(&hint);

        let root = NSView::new(mtm);
        for view in [&*bar, &*player_view as &NSView, &*placeholder] {
            view.setTranslatesAutoresizingMaskIntoConstraints(false);
            root.addSubview(view);
        }
        let constraints = [
            bar.topAnchor()
                .constraintEqualToAnchor_constant(&root.topAnchor(), 10.0),
            bar.leadingAnchor()
                .constraintEqualToAnchor_constant(&root.leadingAnchor(), 12.0),
            bar.trailingAnchor()
                .constraintEqualToAnchor_constant(&root.trailingAnchor(), -12.0),
            player_view
                .topAnchor()
                .constraintEqualToAnchor_constant(&bar.bottomAnchor(), 10.0),
            player_view
                .leadingAnchor()
                .constraintEqualToAnchor(&root.leadingAnchor()),
            player_view
                .trailingAnchor()
                .constraintEqualToAnchor(&root.trailingAnchor()),
            player_view
                .bottomAnchor()
                .constraintEqualToAnchor(&root.bottomAnchor()),
            placeholder
                .centerXAnchor()
                .constraintEqualToAnchor(&player_view.centerXAnchor()),
            placeholder
                .centerYAnchor()
                .constraintEqualToAnchor(&player_view.centerYAnchor()),
            root.widthAnchor()
                .constraintGreaterThanOrEqualToConstant(MIN_WIDTH),
            root.heightAnchor()
                .constraintGreaterThanOrEqualToConstant(MIN_HEIGHT),
        ];
        for constraint in constraints {
            constraint.setActive(true);
        }

        let surface = Self {
            root,
            folder,
            refresh,
            videos,
            status,
            player_view,
            placeholder,
            hint,
            send,
            _target: target,
            names: RefCell::new(Vec::new()),
            loaded: RefCell::new(None),
        };
        surface.render(&VideoPlayerState::default());
        surface
    }

    /// 보드에 장착할 뷰. 이 값이 살아 있는 동안 유효하다.
    pub fn view(&self) -> &NSView {
        &self.root
    }

    pub fn render(&self, state: &VideoPlayerState) {
        let folder = state.folder.as_ref();
        self.folder.setStringValue(&NSString::from_str(
            &folder.map_or("폴더를 선택하지 않음".to_string(), |path| {
                path.display().to_string()
            }),
        ));
        self.refresh.setEnabled(folder.is_some() && !state.scanning);

        let names: Vec<String> = state
            .videos
            .iter()
            .map(|video| video.name.clone())
            .collect();
        if *self.names.borrow() != names {
            self.videos.removeAllItems();
            for name in &names {
                self.videos.addItemWithTitle(&NSString::from_str(name));
            }
            *self.names.borrow_mut() = names;
        }
        self.videos.setEnabled(!state.videos.is_empty());
        self.videos
            .selectItemAtIndex(state.current.map_or(-1, |index| index as isize));

        let status = if let Some(error) = &state.error {
            error.clone()
        } else if state.scanning {
            "폴더를 읽는 중…".to_string()
        } else if folder.is_some() {
            format!("영상 {}개", state.videos.len())
        } else {
            String::new()
        };
        self.status.setStringValue(&NSString::from_str(&status));

        let hint = if folder.is_none() {
            "영상이 있는 폴더를 선택하세요"
        } else if state.scanning {
            "폴더를 읽는 중…"
        } else if state.videos.is_empty() {
            "이 폴더에 재생할 영상(mp4·m4v·mov)이 없습니다"
        } else {
            "목록에서 영상을 선택하세요"
        };
        self.hint.setStringValue(&NSString::from_str(hint));

        let current = state.current_video().map(|video| video.path.clone());
        let same = self.loaded.borrow().as_ref().map(|loaded| &loaded.path) == current.as_ref();
        if !same {
            self.unload();
            if let Some(path) = current {
                self.load(path);
            }
        }
        self.placeholder.setHidden(self.loaded.borrow().is_some());
    }

    fn load(&self, path: PathBuf) {
        let mtm = MainThreadMarker::from(&*self.root);
        let Some(text) = path.to_str() else {
            return;
        };
        let url = NSURL::fileURLWithPath(&NSString::from_str(text));
        let item = unsafe { AVPlayerItem::playerItemWithURL(&url, mtm) };
        let player = unsafe { AVPlayer::playerWithPlayerItem(Some(&item), mtm) };
        let send = self.send.clone();
        let ended = RcBlock::new(move |_: NonNull<NSNotification>| {
            send(Command {
                action: actions::PLAYBACK_ENDED,
                payload: Payload::Empty,
            });
        });
        let observer = unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(AVPlayerItemDidPlayToEndTimeNotification),
                Some(&item),
                Some(&NSOperationQueue::mainQueue()),
                &ended,
            )
        };
        unsafe {
            self.player_view.setPlayer(Some(&player));
            player.play();
        }
        *self.loaded.borrow_mut() = Some(Loaded {
            path,
            player,
            observer,
        });
    }

    fn unload(&self) {
        if let Some(loaded) = self.loaded.borrow_mut().take() {
            unsafe {
                NSNotificationCenter::defaultCenter()
                    .removeObserver(AsRef::<AnyObject>::as_ref(&*loaded.observer));
                loaded.player.pause();
                self.player_view.setPlayer(None);
            }
        }
    }
}

impl Drop for VideoPlayerSurface {
    fn drop(&mut self) {
        self.unload();
        self.root.removeFromSuperview();
    }
}

struct ControlState {
    send: Send,
    videos: Retained<NSPopUpButton>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PeacePieceVideoPlayerControls"]
    #[ivars = ControlState]
    struct Controls;

    unsafe impl NSObjectProtocol for Controls {}

    impl Controls {
        #[unsafe(method(chooseFolder:))]
        fn choose_folder(&self, sender: &NSButton) {
            let panel = NSOpenPanel::openPanel(self.mtm());
            panel.setCanChooseFiles(false);
            panel.setCanChooseDirectories(true);
            panel.setAllowsMultipleSelection(false);
            panel.setPrompt(Some(&NSString::from_str("이 폴더 사용")));
            panel.setMessage(Some(&NSString::from_str("재생할 영상이 있는 폴더를 고르세요(하위 폴더 포함)")));
            let send = self.ivars().send.clone();
            let chosen = panel.clone();
            let completion = RcBlock::new(move |response| {
                if response != NSModalResponseOK {
                    return;
                }
                if let Some(path) = chosen.URL().and_then(|url| url.path()) {
                    send(Command {
                        action: actions::SET_FOLDER,
                        payload: Payload::Text(path.to_string()),
                    });
                }
            });
            match sender.window() {
                Some(window) => panel.beginSheetModalForWindow_completionHandler(&window, &completion),
                None => panel.beginWithCompletionHandler(&completion),
            }
        }

        #[unsafe(method(refresh:))]
        fn refresh(&self, _sender: &AnyObject) {
            (self.ivars().send)(Command { action: actions::REFRESH, payload: Payload::Empty });
        }

        #[unsafe(method(selectVideo:))]
        fn select_video(&self, _sender: &AnyObject) {
            let inputs = self.ivars();
            if let Some(title) = inputs.videos.titleOfSelectedItem() {
                (inputs.send)(Command {
                    action: actions::SELECT_VIDEO,
                    payload: Payload::Text(title.to_string()),
                });
            }
        }
    }
);

impl Controls {
    fn new(mtm: MainThreadMarker, send: Send, videos: Retained<NSPopUpButton>) -> Retained<Self> {
        let target = Self::alloc(mtm).set_ivars(ControlState { send, videos });
        unsafe { msg_send![super(target), init] }
    }
}
