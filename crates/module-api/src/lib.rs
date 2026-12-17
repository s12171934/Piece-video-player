//! piece 모듈 등록 계약(module-contract.md)의 Rust 코드 블록을 문서 순서대로 옮긴 임시 크레이트.
//! 셸 저장소에 정식 `module-api` 크레이트가 생기면 의존만 바꾼다. 원문에서 바꾼 곳은 `// [수정]` 주석으로 표시한다.

use std::{
    any::{Any, TypeId},
    rc::Rc,
    sync::Arc,
    time::Instant,
};

pub type ModuleError = String;
pub type Effects = Result<Vec<HostEffect>, ModuleError>;
pub type ViewState = dyn Any;

pub trait ModuleFactory {
    fn descriptor(&self) -> ModuleDescriptor;
    fn create(&self) -> Result<Box<dyn Module>, ModuleError>;
}

pub trait Module {
    fn start(&mut self, cx: ModuleContext) -> Effects;
    fn handle_action(&mut self, event: ActionEvent) -> Effects;
    fn handle_result(&mut self, result: WorkResult) -> Effects;
    fn view_state(&self, surface: SurfaceId) -> Result<&ViewState, ModuleError>;
    fn stop(&mut self) -> Result<(), ModuleError>;
}

pub struct ModuleContext {
    pub settings: Rc<dyn Settings>,
    pub results: Arc<dyn ResultSink>,
}

pub trait Settings {
    fn read(&self, key: &str) -> Result<Option<String>, ModuleError>;
    fn write(&self, key: &str, value: &str) -> Result<(), ModuleError>;
}

pub trait ResultSink: Send + Sync {
    fn post(&self, request: RequestId, outcome: WorkOutcome) -> Result<(), ModuleError>;
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ModuleId(pub &'static str);
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ActionId(pub &'static str);
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct SurfaceId(pub &'static str);

pub struct ModuleDescriptor {
    pub id: ModuleId,
    pub title: &'static str,
    pub menu_entry: Option<ModuleMenuSpec>,
    pub settings: Vec<SettingSpec>,
    pub actions: Vec<ActionSpec>,
    pub bindings: Vec<Binding>,
    pub surfaces: Vec<SurfaceSpec>,
}

pub struct ModuleMenuSpec {
    pub surface: SurfaceId,
}

pub struct SettingSpec {
    pub key: &'static str,
    pub title: &'static str,
    pub kind: SettingKind,
}
pub enum SettingKind {
    Toggle { default: bool },
}

pub struct ActionSpec {
    pub id: ActionId,
    pub title: &'static str,
    pub trigger: Trigger,
    pub input: PayloadKind,
    pub needs: Vec<Need>,
    pub views: Vec<SurfaceId>,
}
pub enum Trigger {
    Invoke,
    PressRelease,
}
pub enum PayloadKind {
    Empty,
    Text,
    Choice(&'static [&'static str]),
}
pub enum Payload {
    Empty,
    Text(String),
    Choice(&'static str),
}
pub enum Need {
    Required(Capability),
    ForBranch(Capability),
}
pub enum Capability {
    Microphone,
    Model(&'static str),
}

pub struct Command {
    pub action: ActionId,
    pub payload: Payload,
}
pub struct Shortcut {
    pub key: &'static str,
    pub modifiers: Vec<Modifier>,
}
pub enum Modifier {
    Control,
    Option,
    Command,
    Shift,
}
pub enum Binding {
    Menu(Command),
    Toolbar(Command),
    Window(SurfaceId, Shortcut, Command),
    Global(Shortcut, Command),
}

pub struct SurfaceSpec {
    pub id: SurfaceId,
    pub title: &'static str,
    pub kind: SurfaceKind,
    pub state_type: TypeId,
}
pub enum SurfaceKind {
    Content,
    Panel,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ActivationId(pub u64);
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct RequestId(pub u64);

pub struct ActionEvent {
    pub command: Command,
    pub source: Source,
    pub phase: Phase,
    pub at: Instant,
}
pub enum Source {
    Menu,
    Toolbar,
    Window(SurfaceId),
    Global,
    View(SurfaceId),
}
pub enum Phase {
    Invoke,
    Press,
    Release,
}

pub struct WorkResult {
    pub module: ModuleId,
    pub activation: ActivationId,
    pub request: RequestId,
    pub outcome: WorkOutcome,
}
pub type WorkOutcome = Result<WorkValue, ModuleError>;
pub enum WorkValue {
    Data(Box<dyn Any + Send>),
    Permission(bool),
    Confirmed(bool),
}

pub enum DisplayPolicy {
    KeepFocus,
    RequestFocus,
}
pub enum HostEffect {
    Invalidate(SurfaceId),
    Show(SurfaceId, DisplayPolicy),
    Hide(SurfaceId),
    Confirm(RequestId, String),
    RequestPermission(RequestId, Capability),
    Availability(Capability, bool, String),
}
