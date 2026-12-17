//! 설정 화면(표면 `settings`). 보드의 피스 설정에 장착된다.
//!
//! 체크박스·팝업은 바로 저장하고, 텍스트 필드는 "저장" 버튼으로 바뀐 것만 보낸다.
//! 사용자가 고친 뒤 아직 저장하지 않은 필드는 다시 그리기로 덮어쓰지 않는다.

use crate::{Send, add, label, ns, secondary_label};
use block2::RcBlock;
use module_api::{Command, Payload};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject, NSObjectProtocol},
    sel,
};
use objc2_app_kit::{
    NSButton, NSColor, NSControlStateValueOff, NSControlStateValueOn, NSFont, NSLayoutAttribute,
    NSLayoutConstraint, NSLineBreakMode, NSModalResponseOK, NSOpenPanel, NSPasteboard,
    NSPasteboardTypeString, NSPopUpButton, NSScrollView, NSStackView, NSTextField,
    NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::NSEdgeInsets;
use serde_json::json;
use std::{cell::RefCell, rc::Rc};
use video_player::{
    PieceSettings, VideoPlayerState, actions,
    config::{TTS_ENGINES, VIDEO_SIZES, keys},
    protocol::{MAX_SERVERS, ShareState},
    tools::ToolCommand,
};

const MIN_WIDTH: f64 = 520.0;
const MIN_HEIGHT: f64 = 360.0;
const LABEL_WIDTH: f64 = 130.0;
/// 원격 서버 주소 칸 높이(세 줄쯤).
const REMOTE_HEIGHT: f64 = 54.0;
const TTS_DEVICES: [&str; 2] = ["cpu", "mps"];
/// 장치(cpu/mps)를 고를 수 있는 엔진. Supertonic(ONNX, CPU)과 Qwen3-TTS(MLX, Apple GPU)는
/// 장치가 정해져 있어 `ttsDevice` 를 쓰지 않는다.
const DEVICE_ENGINES: [&str; 2] = ["melotts", "kokoro-ko"];
const TOOL_TITLES: [&str; 5] = [
    "상태 확인",
    "환경 세팅…",
    "스킬 링크 만들기",
    "링크 해제",
    "도구 폴더 열기",
];

/// "저장" 버튼으로 보내는 텍스트 설정 하나.
struct TextSetting {
    key: &'static str,
    field: Retained<NSTextField>,
    /// 마지막으로 그린 상태 값. 필드 값이 이와 다르면 사용자가 고친 것이다.
    shown: RefCell<String>,
}

impl TextSetting {
    fn value(settings: &PieceSettings, key: &str) -> String {
        match key {
            keys::FOLDER => settings
                .folder
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_default(),
            keys::SHARE_PORT => settings.share_port.to_string(),
            keys::REMOTE_SERVER => settings.remote_servers.join("\n"),
            keys::TTS_SPEED => settings.tts_speed.clone(),
            keys::TTS_VOICE => settings.tts_voice.clone(),
            _ => String::new(),
        }
    }

    fn current(&self) -> String {
        self.field.stringValue().to_string()
    }

    fn render(&self, settings: &PieceSettings) {
        let value = Self::value(settings, self.key);
        let mut shown = self.shown.borrow_mut();
        let untouched = self.current() == *shown;
        if untouched && !crate::is_editing(&self.field) && self.current() != value {
            self.field.setStringValue(&ns(&value));
        }
        *shown = value;
    }
}

struct Shared {
    send: Send,
    root: Retained<NSView>,
    message: Retained<NSTextField>,
    texts: Vec<TextSetting>,
    share: Retained<NSButton>,
    autoplay: Retained<NSButton>,
    engine: Retained<NSPopUpButton>,
    engine_hint: Retained<NSTextField>,
    device: Retained<NSPopUpButton>,
    device_hint: Retained<NSTextField>,
    size: Retained<NSPopUpButton>,
    sizes: RefCell<Vec<String>>,
    server: Retained<NSTextField>,
    url_row: Retained<NSStackView>,
    url: Retained<NSTextField>,
    server_message: Retained<NSTextField>,
    tools: Vec<Retained<NSButton>>,
    skill_dir: Retained<NSTextField>,
    output: Retained<NSTextField>,
}

pub struct SettingsSurface {
    shared: Rc<Shared>,
    scroll: Retained<NSScrollView>,
    _controls: Retained<Controls>,
}

fn activate(constraints: &[Retained<NSLayoutConstraint>]) {
    for constraint in constraints {
        constraint.setActive(true);
    }
}

fn hstack(views: &[&NSView], mtm: MainThreadMarker) -> Retained<NSStackView> {
    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    stack.setSpacing(8.0);
    stack.setAlignment(NSLayoutAttribute::FirstBaseline);
    for view in views {
        stack.addArrangedSubview(view);
    }
    stack
}

/// 왼쪽 제목 + 오른쪽 컨트롤 한 줄.
fn row(title: &str, views: &[&NSView], mtm: MainThreadMarker) -> Retained<NSStackView> {
    let name = label(title, mtm);
    name.setAlignment(objc2_app_kit::NSTextAlignment::Right);
    name.widthAnchor()
        .constraintEqualToConstant(LABEL_WIDTH)
        .setActive(true);
    let mut all: Vec<&NSView> = vec![&name];
    all.extend_from_slice(views);
    hstack(&all, mtm)
}

fn section(title: &str, mtm: MainThreadMarker) -> Retained<NSTextField> {
    let field = label(title, mtm);
    field.setFont(Some(&NSFont::boldSystemFontOfSize(13.0)));
    field
}

fn text_field(
    placeholder: &str,
    width: Option<f64>,
    mtm: MainThreadMarker,
) -> Retained<NSTextField> {
    let field = NSTextField::textFieldWithString(&ns(""), mtm);
    field.setPlaceholderString(Some(&ns(placeholder)));
    field.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
    match width {
        Some(width) => field
            .widthAnchor()
            .constraintEqualToConstant(width)
            .setActive(true),
        None => field
            .widthAnchor()
            .constraintGreaterThanOrEqualToConstant(160.0)
            .setActive(true),
    }
    field
}

fn wrapping(text: &str, mtm: MainThreadMarker) -> Retained<NSTextField> {
    let field = NSTextField::wrappingLabelWithString(&ns(text), mtm);
    field.setSelectable(true);
    field
}

fn set_checked(button: &NSButton, on: bool) {
    button.setState(if on {
        NSControlStateValueOn
    } else {
        NSControlStateValueOff
    });
}

impl SettingsSurface {
    pub fn new(mtm: MainThreadMarker, send: impl Fn(Command) + 'static) -> Self {
        let send: Send = Rc::new(send);
        let root = NSView::new(mtm);
        let scroll = NSScrollView::new(mtm);
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setDrawsBackground(false);
        let stack = NSStackView::new(mtm);
        stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        stack.setAlignment(NSLayoutAttribute::Leading);
        stack.setSpacing(10.0);
        stack.setEdgeInsets(NSEdgeInsets {
            top: 16.0,
            left: 20.0,
            bottom: 20.0,
            right: 20.0,
        });
        // 내용이 창보다 짧아도 위에서부터 놓이도록 뒤집힌 문서 뷰에 담는다.
        let document = FlippedView::new(mtm);
        document.setTranslatesAutoresizingMaskIntoConstraints(false);
        add(&document, &[&stack]);
        scroll.setDocumentView(Some(&document));
        add(&root, &[&scroll]);
        let clip = scroll.contentView();
        activate(&[
            scroll
                .topAnchor()
                .constraintEqualToAnchor(&root.topAnchor()),
            scroll
                .bottomAnchor()
                .constraintEqualToAnchor(&root.bottomAnchor()),
            scroll
                .leadingAnchor()
                .constraintEqualToAnchor(&root.leadingAnchor()),
            scroll
                .trailingAnchor()
                .constraintEqualToAnchor(&root.trailingAnchor()),
            document
                .topAnchor()
                .constraintEqualToAnchor(&clip.topAnchor()),
            document
                .leadingAnchor()
                .constraintEqualToAnchor(&clip.leadingAnchor()),
            document
                .widthAnchor()
                .constraintEqualToAnchor(&clip.widthAnchor()),
            stack
                .topAnchor()
                .constraintEqualToAnchor(&document.topAnchor()),
            stack
                .bottomAnchor()
                .constraintEqualToAnchor(&document.bottomAnchor()),
            stack
                .leadingAnchor()
                .constraintEqualToAnchor(&document.leadingAnchor()),
            stack
                .trailingAnchor()
                .constraintEqualToAnchor(&document.trailingAnchor()),
            root.widthAnchor()
                .constraintGreaterThanOrEqualToConstant(MIN_WIDTH),
            root.heightAnchor()
                .constraintGreaterThanOrEqualToConstant(MIN_HEIGHT),
        ]);

        let message = wrapping("", mtm);
        message.setSelectable(true);

        // 영상 폴더
        let folder = text_field("/Users/…/Movies", None, mtm);
        let choose = NSButton::new(mtm);
        choose.setTitle(&ns("선택…"));
        // 공유
        let share = NSButton::new(mtm);
        share.setButtonType(objc2_app_kit::NSButtonType::Switch);
        share.setTitle(&ns("Tailscale 로 테일넷에 공유"));
        let port = text_field("8443", Some(80.0), mtm);
        let server = wrapping("", mtm);
        let url = label("", mtm);
        url.setSelectable(true);
        url.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
        let copy = NSButton::new(mtm);
        copy.setTitle(&ns("복사"));
        let url_row = row("공유 주소", &[&url, &copy], mtm);
        let server_message = wrapping("", mtm);
        server_message.setTextColor(Some(&NSColor::secondaryLabelColor()));
        // 원격·재생
        // 여러 줄 입력: 줄바꿈(⌥↩)·쉼표·공백으로 서버를 나눈다.
        let remote = text_field("https://기기.테일넷.ts.net:8443", None, mtm);
        remote.setUsesSingleLineMode(false);
        remote.setLineBreakMode(NSLineBreakMode::ByCharWrapping);
        if let Some(cell) = remote.cell() {
            cell.setWraps(true);
            cell.setScrollable(false);
        }
        remote
            .heightAnchor()
            .constraintEqualToConstant(REMOTE_HEIGHT)
            .setActive(true);
        let remote_hint = secondary_label(
            &format!("여러 서버는 줄바꿈(⌥↩)·쉼표·공백으로 나눕니다. 최대 {MAX_SERVERS}개"),
            11.0,
            mtm,
        );
        let autoplay = NSButton::new(mtm);
        autoplay.setButtonType(objc2_app_kit::NSButtonType::Switch);
        autoplay.setTitle(&ns("영상이 끝나면 목록의 다음 영상 재생"));
        // 영상 생성
        let engine = NSPopUpButton::new(mtm);
        for (_, title) in TTS_ENGINES {
            engine.addItemWithTitle(&ns(title));
        }
        let engine_hint = wrapping("", mtm);
        engine_hint.setTextColor(Some(&NSColor::secondaryLabelColor()));
        engine_hint.setFont(Some(&NSFont::systemFontOfSize(11.0)));
        // 문구 폭이 설정 화면의 최소 폭을 넓히지 않도록 줄바꿈 폭을 정한다.
        engine_hint.setPreferredMaxLayoutWidth(320.0);
        let voice = text_field("비우면 엔진 기본 목소리", Some(200.0), mtm);
        let device_hint = secondary_label("", 11.0, mtm);
        let speed = text_field("1.0", Some(80.0), mtm);
        let device = NSPopUpButton::new(mtm);
        for name in TTS_DEVICES {
            device.addItemWithTitle(&ns(name));
        }
        let size = NSPopUpButton::new(mtm);
        let save = NSButton::new(mtm);
        save.setTitle(&ns("저장"));
        save.setKeyEquivalent(&ns("\r"));
        let save_hint = secondary_label("텍스트 칸은 저장을 눌러야 반영됩니다", 11.0, mtm);
        // 도구
        let tools: Vec<Retained<NSButton>> = TOOL_TITLES
            .iter()
            .enumerate()
            .map(|(index, title)| {
                let button = NSButton::new(mtm);
                button.setTitle(&ns(title));
                button.setTag(index as isize);
                button
            })
            .collect();
        let skill_dir = secondary_label("", 11.0, mtm);
        skill_dir.setSelectable(true);
        skill_dir.setLineBreakMode(NSLineBreakMode::ByTruncatingMiddle);
        let output = wrapping("", mtm);
        output.setFont(Some(
            &NSFont::userFixedPitchFontOfSize(11.0)
                .unwrap_or_else(|| NSFont::systemFontOfSize(11.0)),
        ));

        let tool_views: Vec<&NSView> = tools.iter().map(|b| &**b as &NSView).collect();
        let items: Vec<Retained<NSView>> = vec![
            Retained::into_super(Retained::into_super(message.clone())),
            Retained::into_super(Retained::into_super(section("영상 폴더", mtm))),
            Retained::into_super(row("이 Mac 의 폴더", &[&folder, &choose], mtm)),
            Retained::into_super(Retained::into_super(section("공유", mtm))),
            Retained::into_super(row("", &[&share], mtm)),
            Retained::into_super(row("HTTPS 포트", &[&port], mtm)),
            Retained::into_super(row("공유 상태", &[&server], mtm)),
            Retained::into_super(url_row.clone()),
            Retained::into_super(row("", &[&server_message], mtm)),
            Retained::into_super(Retained::into_super(section("원격 서버", mtm))),
            Retained::into_super(row("서버 주소", &[&remote], mtm)),
            Retained::into_super(row("", &[&remote_hint], mtm)),
            Retained::into_super(Retained::into_super(section("재생", mtm))),
            Retained::into_super(row("", &[&autoplay], mtm)),
            Retained::into_super(Retained::into_super(section("영상 생성 옵션", mtm))),
            Retained::into_super(row("TTS 엔진", &[&engine], mtm)),
            Retained::into_super(row("", &[&engine_hint], mtm)),
            Retained::into_super(row("목소리", &[&voice], mtm)),
            Retained::into_super(row(
                "TTS 속도",
                &[&speed, &secondary_label("0.5~2.0", 11.0, mtm)],
                mtm,
            )),
            Retained::into_super(row("TTS 장치", &[&device, &device_hint], mtm)),
            Retained::into_super(row("해상도", &[&size], mtm)),
            Retained::into_super(row("", &[&save, &save_hint], mtm)),
            Retained::into_super(Retained::into_super(section("영상 생성 도구", mtm))),
            Retained::into_super(hstack(&tool_views, mtm)),
            Retained::into_super(Retained::into_super(skill_dir.clone())),
            Retained::into_super(Retained::into_super(output.clone())),
        ];
        for item in &items {
            stack.addArrangedSubview(item);
        }
        // 여러 줄 문구는 화면 폭에 맞춰 줄바꿈한다.
        for view in [&*message as &NSView, &output, &skill_dir] {
            view.widthAnchor()
                .constraintLessThanOrEqualToAnchor_constant(&stack.widthAnchor(), -40.0)
                .setActive(true);
        }
        for view in [&*server as &NSView, &server_message, &url] {
            view.widthAnchor()
                .constraintLessThanOrEqualToAnchor_constant(
                    &stack.widthAnchor(),
                    -(LABEL_WIDTH + 100.0),
                )
                .setActive(true);
        }
        for view in [&*folder as &NSView, &remote] {
            view.widthAnchor()
                .constraintLessThanOrEqualToConstant(420.0)
                .setActive(true);
        }

        let texts = vec![
            (keys::FOLDER, folder),
            (keys::SHARE_PORT, port),
            (keys::REMOTE_SERVER, remote),
            (keys::TTS_VOICE, voice),
            (keys::TTS_SPEED, speed),
        ]
        .into_iter()
        .map(|(key, field)| TextSetting {
            key,
            field,
            shown: RefCell::new(String::new()),
        })
        .collect();
        let shared = Rc::new(Shared {
            send,
            root,
            message,
            texts,
            share,
            autoplay,
            engine,
            engine_hint,
            device,
            device_hint,
            size,
            sizes: RefCell::new(Vec::new()),
            server,
            url_row,
            url,
            server_message,
            tools,
            skill_dir,
            output,
        });
        let controls = Controls::new(mtm, shared.clone());
        unsafe {
            let target = Some(&*controls as &AnyObject);
            for (control, action) in [
                (&*choose as &objc2_app_kit::NSControl, sel!(chooseFolder:)),
                (&shared.share, sel!(toggleShare:)),
                (&shared.autoplay, sel!(toggleAutoplay:)),
                (&shared.engine, sel!(engineChanged:)),
                (&shared.device, sel!(deviceChanged:)),
                (&shared.size, sel!(sizeChanged:)),
                (&save, sel!(save:)),
                (&copy, sel!(copyUrl:)),
            ] {
                control.setTarget(target);
                control.setAction(Some(action));
            }
            for button in &shared.tools {
                button.setTarget(target);
                button.setAction(Some(sel!(runTool:)));
            }
        }
        let surface = Self {
            shared,
            scroll,
            _controls: controls,
        };
        surface.render(&VideoPlayerState::default());
        surface
    }

    /// 보드의 피스 설정에 장착할 뷰. 이 값이 살아 있는 동안 유효하다.
    pub fn view(&self) -> &NSView {
        &self.shared.root
    }

    pub fn render(&self, state: &VideoPlayerState) {
        let shared = &self.shared;
        let settings = &state.settings;

        let (message, error) = match (&state.error, &state.notice) {
            (Some(error), _) => (format!("⚠︎ {error}"), true),
            (None, Some(notice)) => (notice.clone(), false),
            (None, None) if settings.folder.is_none() => (
                "영상 폴더를 지정하면 이 Mac 의 영상을 재생하고 공유할 수 있습니다.".to_string(),
                false,
            ),
            (None, None) => (String::new(), false),
        };
        shared.message.setStringValue(&ns(&message));
        shared.message.setHidden(message.is_empty());
        shared.message.setTextColor(Some(&*if error {
            NSColor::systemRedColor()
        } else {
            NSColor::secondaryLabelColor()
        }));

        for text in &shared.texts {
            text.render(settings);
        }
        set_checked(&shared.share, settings.share_tailscale);
        set_checked(&shared.autoplay, settings.autoplay_next);
        let engine = TTS_ENGINES
            .iter()
            .position(|(name, _)| *name == settings.tts_engine)
            .unwrap_or(0);
        shared.engine.selectItemAtIndex(engine as isize);
        let engine_title = TTS_ENGINES[engine].1;
        shared.engine_hint.setStringValue(&ns(&format!(
            "아래 ‘환경 세팅…’ 은 선택한 엔진({engine_title})을 설치합니다. 엔진을 바꾸면 다시 실행하세요."
        )));
        let device = TTS_DEVICES
            .iter()
            .position(|name| *name == settings.tts_device)
            .unwrap_or(0);
        shared.device.selectItemAtIndex(device as isize);
        let uses_device = DEVICE_ENGINES.contains(&settings.tts_engine.as_str());
        shared.device.setEnabled(uses_device);
        shared.device_hint.setStringValue(&ns(if uses_device {
            ""
        } else {
            "이 엔진은 장치 설정을 쓰지 않습니다"
        }));
        shared.device_hint.setHidden(uses_device);
        let mut sizes: Vec<String> = VIDEO_SIZES.iter().map(|s| s.to_string()).collect();
        if !sizes.contains(&settings.video_size) {
            sizes.push(settings.video_size.clone());
        }
        if *shared.sizes.borrow() != sizes {
            shared.size.removeAllItems();
            for size in &sizes {
                shared.size.addItemWithTitle(&ns(size));
            }
            *shared.sizes.borrow_mut() = sizes;
        }
        let size = shared
            .sizes
            .borrow()
            .iter()
            .position(|size| *size == settings.video_size)
            .unwrap_or(0);
        shared.size.selectItemAtIndex(size as isize);

        // 백그라운드 서버 상태.
        match &state.server {
            None => {
                shared
                    .server
                    .setStringValue(&ns("백그라운드 서버가 실행 중이 아닙니다"));
                shared.url_row.setHidden(true);
                shared
                    .server_message
                    .setStringValue(&ns("보드에서 피스를 켜면 백그라운드 서버가 시작됩니다."));
                shared.server_message.setHidden(false);
            }
            Some(status) => {
                let share = match status.share {
                    ShareState::On => "공유 중",
                    ShareState::Off => "공유 꺼짐",
                    ShareState::Error => "공유 오류",
                };
                shared.server.setStringValue(&ns(&format!(
                    "서버 실행 중(127.0.0.1:{}) · 영상 {}개 · {share}",
                    status.local_port, status.video_count
                )));
                match &status.share_url {
                    Some(url) => {
                        crate::set_text(&shared.url, url);
                        shared.url_row.setHidden(false);
                    }
                    None => shared.url_row.setHidden(true),
                }
                let message = status.message.clone().unwrap_or_default();
                shared.server_message.setStringValue(&ns(&message));
                shared.server_message.setHidden(message.is_empty());
            }
        }

        // 영상 생성 도구.
        for button in &shared.tools {
            button.setEnabled(!state.tools.busy);
        }
        shared.skill_dir.setStringValue(&ns(&state
            .tools
            .skill_dir
            .as_ref()
            .map_or(String::new(), |dir| format!("스킬 폴더: {}", dir.display()))));
        let output = if state.tools.busy {
            "실행 중…".to_string()
        } else {
            state.tools.output.clone().unwrap_or_default()
        };
        shared.output.setStringValue(&ns(&output));
        shared.output.setHidden(output.is_empty());
    }
}

impl Drop for SettingsSurface {
    fn drop(&mut self) {
        self.scroll.setDocumentView(None);
        self.shared.root.removeFromSuperview();
    }
}

impl Shared {
    fn set(&self, key: &str, value: &str) {
        let body = json!({ "key": key, "value": value });
        (self.send)(Command {
            action: actions::SET_SETTING,
            payload: Payload::Text(body.to_string()),
        });
    }
}

define_class!(
    /// 위쪽이 원점인 문서 뷰.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "PeacePieceVideoPlayerFlippedView"]
    struct FlippedView;

    impl FlippedView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

impl FlippedView {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PeacePieceVideoPlayerSettingsControls"]
    #[ivars = Rc<Shared>]
    struct Controls;

    unsafe impl NSObjectProtocol for Controls {}

    impl Controls {
        #[unsafe(method(chooseFolder:))]
        fn choose_folder(&self, _sender: &AnyObject) {
            let shared = self.ivars().clone();
            let panel = NSOpenPanel::openPanel(self.mtm());
            panel.setCanChooseFiles(false);
            panel.setCanChooseDirectories(true);
            panel.setAllowsMultipleSelection(false);
            panel.setPrompt(Some(&ns("이 폴더 사용")));
            panel.setMessage(Some(&ns("재생할 영상이 있는 폴더를 고르세요(하위 폴더 포함)")));
            let chosen = panel.clone();
            let completion = RcBlock::new(move |response| {
                if response != NSModalResponseOK {
                    return;
                }
                if let Some(path) = chosen.URL().and_then(|url| url.path()) {
                    let path = path.to_string();
                    if let Some(text) = shared.texts.iter().find(|t| t.key == keys::FOLDER) {
                        text.field.setStringValue(&ns(&path));
                        // 바로 보내므로 고친 값으로 보지 않는다.
                        *text.shown.borrow_mut() = path.clone();
                    }
                    shared.set(keys::FOLDER, &path);
                }
            });
            match self.ivars().root.window() {
                Some(window) => panel.beginSheetModalForWindow_completionHandler(&window, &completion),
                None => panel.beginWithCompletionHandler(&completion),
            }
        }

        #[unsafe(method(toggleShare:))]
        fn toggle_share(&self, sender: &NSButton) {
            let on = sender.state() == NSControlStateValueOn;
            self.ivars().set(keys::SHARE_TAILSCALE, if on { "true" } else { "false" });
        }

        #[unsafe(method(toggleAutoplay:))]
        fn toggle_autoplay(&self, sender: &NSButton) {
            let on = sender.state() == NSControlStateValueOn;
            self.ivars().set(keys::AUTOPLAY_NEXT, if on { "true" } else { "false" });
        }

        #[unsafe(method(engineChanged:))]
        fn engine_changed(&self, sender: &NSPopUpButton) {
            let name = usize::try_from(sender.indexOfSelectedItem())
                .ok()
                .and_then(|index| TTS_ENGINES.get(index))
                .map(|(name, _)| *name);
            if let Some(name) = name {
                self.ivars().set(keys::TTS_ENGINE, name);
            }
        }

        #[unsafe(method(deviceChanged:))]
        fn device_changed(&self, sender: &NSPopUpButton) {
            if let Some(title) = sender.titleOfSelectedItem() {
                self.ivars().set(keys::TTS_DEVICE, &title.to_string());
            }
        }

        #[unsafe(method(sizeChanged:))]
        fn size_changed(&self, sender: &NSPopUpButton) {
            if let Some(title) = sender.titleOfSelectedItem() {
                self.ivars().set(keys::VIDEO_SIZE, &title.to_string());
            }
        }

        #[unsafe(method(save:))]
        fn save(&self, _sender: &AnyObject) {
            let shared = self.ivars();
            // 편집 중인 값을 필드에 확정한다.
            if let Some(window) = shared.root.window() {
                window.makeFirstResponder(None);
            }
            for text in &shared.texts {
                let value = text.current();
                if value != *text.shown.borrow() {
                    // 다음 다시 그리기가 저장된(정규화된) 값이나 실패 시 이전 값으로 맞춘다.
                    *text.shown.borrow_mut() = value.clone();
                    shared.set(text.key, &value);
                }
            }
        }

        #[unsafe(method(copyUrl:))]
        fn copy_url(&self, _sender: &AnyObject) {
            let url = self.ivars().url.stringValue();
            let pasteboard = NSPasteboard::generalPasteboard();
            pasteboard.clearContents();
            pasteboard.setString_forType(&url, unsafe { NSPasteboardTypeString });
        }

        #[unsafe(method(runTool:))]
        fn run_tool(&self, sender: &NSButton) {
            let choice = usize::try_from(sender.tag())
                .ok()
                .and_then(|index| ToolCommand::CHOICES.get(index).copied());
            if let Some(choice) = choice {
                (self.ivars().send)(Command {
                    action: actions::RUN_TOOL,
                    payload: Payload::Choice(choice),
                });
            }
        }
    }
);

impl Controls {
    fn new(mtm: MainThreadMarker, shared: Rc<Shared>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(shared);
        unsafe { msg_send![super(this), init] }
    }
}
