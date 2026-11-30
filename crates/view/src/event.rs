use std::fmt;

use zenui_presentation::NodeId;

use crate::{Attr, HandlerOutcome, IntoHandlerOutcome};

/// runtime 全局唯一的窗口激活令牌；可跨线程传递。
///
/// `slot` 由 runtime 单调分配且不复用，`generation` 是目录键上的打开代际。
/// provider 把 `(runtime, activation)` 注入动作请求，UI 线程据此拒绝旧
/// activation 或其它窗口的竞态动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ActivationId {
    slot: u32,
    generation: u32,
}

impl ActivationId {
    #[doc(hidden)]
    pub const fn new(slot: u32, generation: u32) -> Self {
        Self { slot, generation }
    }

    /// 打包为 provider 可保存的普通整数。
    pub const fn to_bits(self) -> u64 {
        ((self.slot as u64) << 32) | self.generation as u64
    }

    /// 从 [`ActivationId::to_bits`] 的打包值恢复。
    pub const fn from_bits(bits: u64) -> Self {
        Self {
            slot: (bits >> 32) as u32,
            generation: bits as u32,
        }
    }

    /// runtime 内全局唯一的窗口槽；关闭后永不复用。
    pub const fn slot(self) -> u32 {
        self.slot
    }

    /// 目录键上的打开代际；重新打开递增。
    pub const fn generation(self) -> u32 {
        self.generation
    }
}

/// 事件路由到窗口根时的目标身份：runtime 身份 + 窗口 activation。
///
/// 事件载荷只携带这个可复制身份，不携带 [`crate::EventTarget`] 之外的
/// 运行时窗口句柄；需要操作窗口时由 runtime 按身份解析。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct WindowTarget {
    runtime: u32,
    activation: ActivationId,
}

impl WindowTarget {
    #[doc(hidden)]
    pub const fn new(runtime: u32, activation: ActivationId) -> Self {
        Self {
            runtime,
            activation,
        }
    }

    /// 窗口所属的 runtime 身份。
    pub const fn runtime_id(self) -> u32 {
        self.runtime
    }

    /// 窗口的 activation 令牌；重新打开会换新令牌。
    pub const fn activation_id(self) -> ActivationId {
        self.activation
    }
}

impl fmt::Debug for WindowTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "WindowTarget({}:{}@{})",
            self.activation.slot(),
            self.activation.generation(),
            self.runtime
        )
    }
}

/// 路由型输入的来源；指针、键盘、菜单等共享同一套目标校验与错误通道。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EventSource {
    Pointer,
    Keyboard,
    Menu,
    Tray,
    Accessibility,
    Window,
}

/// 一次 Intent 的目标；窗口目标携带打开时的 activation。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EventTarget {
    Node(NodeId),
    Window(WindowTarget),
    App,
}

impl EventTarget {
    pub const fn node(self) -> Option<NodeId> {
        match self {
            Self::Node(node) => Some(node),
            Self::Window(_) | Self::App => None,
        }
    }

    pub const fn window(self) -> Option<WindowTarget> {
        match self {
            Self::Window(window) => Some(window),
            Self::Node(_) | Self::App => None,
        }
    }
}

impl fmt::Debug for EventTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Node(node) => write!(f, "Node({node:?})"),
            Self::Window(window) => write!(f, "Window({window:?})"),
            Self::App => f.write_str("App"),
        }
    }
}

/// 键盘修饰键快照；指针点击当前只带默认值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    shift: bool,
    control: bool,
    alt: bool,
    meta: bool,
}

impl Modifiers {
    pub const fn new(shift: bool, control: bool, alt: bool, meta: bool) -> Self {
        Self {
            shift,
            control,
            alt,
            meta,
        }
    }

    pub const fn shift(self) -> bool {
        self.shift
    }

    pub const fn control(self) -> bool {
        self.control
    }

    pub const fn alt(self) -> bool {
        self.alt
    }

    pub const fn meta(self) -> bool {
        self.meta
    }
}

/// 逻辑坐标下的指针位置；UIA 与无坐标的原语为 `None`。
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Point {
    x: f32,
    y: f32,
}

impl Point {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    pub const fn x(self) -> f32 {
        self.x
    }

    pub const fn y(self) -> f32 {
        self.y
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MouseButton {
    Primary,
    Secondary,
    Middle,
    Other,
}

/// 一次事件的传播与默认动作决定。
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct EventFlow {
    consumed: bool,
    prevented: bool,
}

impl EventFlow {
    pub const NONE: Self = Self {
        consumed: false,
        prevented: false,
    };

    /// 停止后续捕获/冒泡阶段与全部默认动作。
    pub fn consume(&mut self) {
        self.consumed = true;
    }

    /// 只跳过默认动作，传播继续。
    pub fn prevent_default(&mut self) {
        self.prevented = true;
    }

    pub const fn is_consumed(self) -> bool {
        self.consumed
    }

    pub const fn prevents_default(self) -> bool {
        self.prevented
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct ClickEvent {
    source: EventSource,
    target: NodeId,
    current_target: NodeId,
    position: Option<Point>,
    button: Option<MouseButton>,
    click_count: u8,
    modifiers: Modifiers,
    flow: EventFlow,
}

impl ClickEvent {
    #[doc(hidden)]
    pub fn new(
        source: EventSource,
        target: NodeId,
        position: Option<Point>,
        button: Option<MouseButton>,
        click_count: u8,
        modifiers: Modifiers,
    ) -> Self {
        Self {
            source,
            target,
            current_target: target,
            position,
            button,
            click_count,
            modifiers,
            flow: EventFlow::NONE,
        }
    }

    pub const fn source(&self) -> EventSource {
        self.source
    }

    pub const fn target(&self) -> NodeId {
        self.target
    }

    pub const fn current_target(&self) -> NodeId {
        self.current_target
    }

    pub const fn position(&self) -> Option<Point> {
        self.position
    }

    pub const fn button(&self) -> Option<MouseButton> {
        self.button
    }

    pub const fn click_count(&self) -> u8 {
        self.click_count
    }

    pub const fn modifiers(&self) -> Modifiers {
        self.modifiers
    }

    pub fn consume(&mut self) {
        self.flow.consume();
    }

    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    pub const fn is_consumed(&self) -> bool {
        self.flow.is_consumed()
    }

    pub const fn prevents_default(&self) -> bool {
        self.flow.prevents_default()
    }

    #[doc(hidden)]
    pub fn set_current_target(&mut self, node: NodeId) {
        self.current_target = node;
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct InputEvent {
    source: EventSource,
    target: NodeId,
    current_target: NodeId,
    value: String,
    flow: EventFlow,
}

impl InputEvent {
    #[doc(hidden)]
    pub fn new(source: EventSource, target: NodeId, value: String) -> Self {
        Self {
            source,
            target,
            current_target: target,
            value,
            flow: EventFlow::NONE,
        }
    }

    pub const fn source(&self) -> EventSource {
        self.source
    }

    pub const fn target(&self) -> NodeId {
        self.target
    }

    pub const fn current_target(&self) -> NodeId {
        self.current_target
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn consume(&mut self) {
        self.flow.consume();
    }

    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    pub const fn is_consumed(&self) -> bool {
        self.flow.is_consumed()
    }

    pub const fn prevents_default(&self) -> bool {
        self.flow.prevents_default()
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ChangeEvent {
    source: EventSource,
    target: NodeId,
    current_target: NodeId,
    proposed: bool,
    flow: EventFlow,
}

impl ChangeEvent {
    #[doc(hidden)]
    pub fn new(source: EventSource, target: NodeId, proposed: bool) -> Self {
        Self {
            source,
            target,
            current_target: target,
            proposed,
            flow: EventFlow::NONE,
        }
    }

    pub const fn source(&self) -> EventSource {
        self.source
    }

    pub const fn target(&self) -> NodeId {
        self.target
    }

    pub const fn current_target(&self) -> NodeId {
        self.current_target
    }

    /// 建议的新状态；不是当前绑定值。
    pub const fn proposed(&self) -> bool {
        self.proposed
    }

    pub fn consume(&mut self) {
        self.flow.consume();
    }

    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    pub const fn is_consumed(&self) -> bool {
        self.flow.is_consumed()
    }

    pub const fn prevents_default(&self) -> bool {
        self.flow.prevents_default()
    }
}

pub enum Event {
    Click(Box<dyn FnMut(&mut ClickEvent) -> HandlerOutcome>),
    ClickCapture(Box<dyn FnMut(&mut ClickEvent) -> HandlerOutcome>),
    ClickBubble(Box<dyn FnMut(&mut ClickEvent) -> HandlerOutcome>),
    DblClick(Box<dyn FnMut(&mut ClickEvent) -> HandlerOutcome>),
    Input(Box<dyn FnMut(&mut InputEvent) -> HandlerOutcome>),
    Change(Box<dyn FnMut(&mut ChangeEvent) -> HandlerOutcome>),
    Submit(Box<dyn FnMut(&mut SubmitEvent) -> HandlerOutcome>),
    KeyDown(Box<dyn FnMut(&mut KeyEvent) -> HandlerOutcome>),
    KeyDownCapture(Box<dyn FnMut(&mut KeyEvent) -> HandlerOutcome>),
    KeyDownBubble(Box<dyn FnMut(&mut KeyEvent) -> HandlerOutcome>),
    Focus(Box<dyn FnMut(&mut FocusEvent) -> HandlerOutcome>),
    Blur(Box<dyn FnMut(&mut BlurEvent) -> HandlerOutcome>),
    CompositionStart(Box<dyn FnMut(&mut CompositionEvent) -> HandlerOutcome>),
    CompositionUpdate(Box<dyn FnMut(&mut CompositionEvent) -> HandlerOutcome>),
    CompositionEnd(Box<dyn FnMut(&mut CompositionEvent) -> HandlerOutcome>),
    CompositionCancel(Box<dyn FnMut(&mut CompositionEvent) -> HandlerOutcome>),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SubmitEvent {
    form: NodeId,
    source: EventSource,
    flow: EventFlow,
}

impl SubmitEvent {
    #[doc(hidden)]
    pub fn new(form: NodeId, source: EventSource) -> Self {
        Self {
            form,
            source,
            flow: EventFlow::NONE,
        }
    }

    /// 最近的 form 祖先。
    pub const fn form(&self) -> NodeId {
        self.form
    }

    pub const fn source(&self) -> EventSource {
        self.source
    }

    /// 停止后续处理；submit 本身没有后续默认动作，consume 用于统一的 turn flow。
    pub fn consume(&mut self) {
        self.flow.consume();
    }

    /// 统一 flow 方法；submit 没有可跳过的后续默认动作。
    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    pub const fn is_consumed(&self) -> bool {
        self.flow.is_consumed()
    }

    pub const fn is_prevented(&self) -> bool {
        self.flow.prevents_default()
    }
}

/// 焦点移动的来源：显式命令，或旧目标离开可见集合后的自动结算。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FocusCause {
    Command,
    Settlement,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FocusEvent {
    target: NodeId,
    current_target: NodeId,
    cause: FocusCause,
    flow: EventFlow,
}

impl FocusEvent {
    #[doc(hidden)]
    pub const fn new(target: NodeId, cause: FocusCause) -> Self {
        Self {
            target,
            current_target: target,
            cause,
            flow: EventFlow::NONE,
        }
    }

    pub const fn target(self) -> NodeId {
        self.target
    }

    pub const fn current_target(self) -> NodeId {
        self.current_target
    }

    pub const fn cause(self) -> FocusCause {
        self.cause
    }

    pub fn consume(&mut self) {
        self.flow.consume();
    }

    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    pub const fn is_consumed(self) -> bool {
        self.flow.is_consumed()
    }

    pub const fn prevents_default(self) -> bool {
        self.flow.prevents_default()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BlurEvent {
    target: NodeId,
    current_target: NodeId,
    cause: FocusCause,
    flow: EventFlow,
}

impl BlurEvent {
    #[doc(hidden)]
    pub const fn new(target: NodeId, cause: FocusCause) -> Self {
        Self {
            target,
            current_target: target,
            cause,
            flow: EventFlow::NONE,
        }
    }

    pub const fn target(self) -> NodeId {
        self.target
    }

    pub const fn current_target(self) -> NodeId {
        self.current_target
    }

    pub const fn cause(self) -> FocusCause {
        self.cause
    }

    pub fn consume(&mut self) {
        self.flow.consume();
    }

    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    pub const fn is_consumed(self) -> bool {
        self.flow.is_consumed()
    }

    pub const fn prevents_default(self) -> bool {
        self.flow.prevents_default()
    }
}

/// 一次本地 composition 的阶段；候选确认是 `End`，取消恢复是 `Cancel`。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CompositionPhase {
    Start,
    Update,
    End,
    Cancel,
}

/// 编辑器本地 composition 的 typed 载荷；`text` 在 Start/Update 是 preedit，
/// 在 End 是确认的候选文本，在 Cancel 是被丢弃的 preedit。
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CompositionEvent {
    target: NodeId,
    current_target: NodeId,
    phase: CompositionPhase,
    text: String,
    caret: usize,
    selection: Option<(usize, usize)>,
    flow: EventFlow,
}

impl CompositionEvent {
    #[doc(hidden)]
    pub fn new(
        target: NodeId,
        phase: CompositionPhase,
        text: String,
        caret: usize,
        selection: Option<(usize, usize)>,
    ) -> Self {
        Self {
            target,
            current_target: target,
            phase,
            text,
            caret,
            selection,
            flow: EventFlow::NONE,
        }
    }

    pub const fn target(&self) -> NodeId {
        self.target
    }

    pub const fn current_target(&self) -> NodeId {
        self.current_target
    }

    pub const fn phase(&self) -> CompositionPhase {
        self.phase
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub const fn caret(&self) -> usize {
        self.caret
    }

    pub const fn selection(&self) -> Option<(usize, usize)> {
        self.selection
    }

    pub fn consume(&mut self) {
        self.flow.consume();
    }

    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    pub const fn is_consumed(&self) -> bool {
        self.flow.is_consumed()
    }

    pub const fn prevents_default(&self) -> bool {
        self.flow.prevents_default()
    }
}

/// 逻辑键；字符与功能键可被节点处理器直接识别。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Escape,
    Enter,
    Tab,
    Space,
    Backspace,
    Delete,
    Insert,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    Home,
    End,
    PageUp,
    PageDown,
    /// 可打印字符（小写字母、数字或符号），由宿主布局解析。
    Character(char),
    /// F1–F24；越界值由宿主折算为 `Other`。
    Function(u8),
    Other,
}

/// 物理键；与逻辑 `Key` 分开，供布局无关的快捷键使用。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Code {
    Escape,
    Enter,
    Tab,
    Space,
    Backspace,
    Delete,
    Insert,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    Home,
    End,
    PageUp,
    PageDown,
    /// 字母键，统一小写。
    Key(char),
    /// 主键盘数字键。
    Digit(u8),
    /// F1–F24。
    Function(u8),
    /// 其它物理键以宿主虚拟键表示。
    Other(u32),
}

/// 一次 keydown 的载荷；处理器可消费事件或只跳过默认动作。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct KeyEvent {
    key: Key,
    code: Code,
    modifiers: Modifiers,
    repeat: bool,
    target: EventTarget,
    current_target: EventTarget,
    flow: EventFlow,
}

impl KeyEvent {
    pub const fn new(key: Key) -> Self {
        Self {
            key,
            code: Code::Other(0),
            modifiers: Modifiers::new(false, false, false, false),
            repeat: false,
            target: EventTarget::App,
            current_target: EventTarget::App,
            flow: EventFlow::NONE,
        }
    }

    #[doc(hidden)]
    pub const fn with_details(
        key: Key,
        code: Code,
        modifiers: Modifiers,
        repeat: bool,
        target: EventTarget,
    ) -> Self {
        Self {
            key,
            code,
            modifiers,
            repeat,
            target,
            current_target: target,
            flow: EventFlow::NONE,
        }
    }

    pub const fn key(self) -> Key {
        self.key
    }

    pub const fn code(self) -> Code {
        self.code
    }

    pub const fn modifiers(self) -> Modifiers {
        self.modifiers
    }

    pub const fn repeat(self) -> bool {
        self.repeat
    }

    /// 事件的路由目标。
    ///
    /// 以节点为目标的路由 keydown 与直接 `Runtime::keydown_node` 以被派发
    /// 的节点为目标，即使此刻另一个节点持有焦点；以窗口为目标派发时，有
    /// 焦点则是焦点节点，[`EventTarget::Window`] 只在没有焦点时作为窗口根
    /// fallback 的目标。处理过程中 [`Self::current_target`] 是正在运行处理器
    /// 的节点，`target` 始终是最初的派发目标。
    pub const fn target(self) -> EventTarget {
        self.target
    }

    /// 当前正在运行处理器的路由目标。
    ///
    /// 捕获、目标与冒泡各阶段在调用某个节点的处理器之前把当前目标设为
    /// 该节点；祖先上的捕获/冒泡处理器因此看到自己的节点，而不是最初
    /// 派发的节点。窗口根 fallback 处理器——只有没有焦点走窗口目标、或
    /// 没有节点处理器接手时才运行——以 [`EventTarget::Window`] 为当前
    /// 目标。它随路由阶段变化，而 [`Self::target`] 始终是最初的派发目标。
    pub const fn current_target(self) -> EventTarget {
        self.current_target
    }

    #[doc(hidden)]
    pub fn set_current_target(&mut self, target: EventTarget) {
        self.current_target = target;
    }

    /// 停止后续捕获/冒泡阶段与全部默认动作。
    pub fn consume(&mut self) {
        self.flow.consume();
    }

    /// 只跳过默认动作，传播继续。
    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    pub const fn is_consumed(self) -> bool {
        self.flow.is_consumed()
    }

    pub const fn prevents_default(self) -> bool {
        self.flow.prevents_default()
    }
}

pub fn on_click<R>(mut handler: impl FnMut(&mut ClickEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Click(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 零参数 click 处理器：不接收 payload，因此不能控制传播或默认动作。
pub fn on_click0<R>(mut handler: impl FnMut() -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Click(Box::new(move |_event| {
        handler().into_handler_outcome()
    })))
}

pub fn on_click_capture<R>(mut handler: impl FnMut(&mut ClickEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::ClickCapture(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_click_bubble<R>(mut handler: impl FnMut(&mut ClickEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::ClickBubble(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_dblclick<R>(mut handler: impl FnMut(&mut ClickEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::DblClick(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_input<R>(mut handler: impl FnMut(&mut InputEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Input(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 兼容旧式的 `String` input 处理器；新代码应使用 [`InputEvent`]。
pub fn on_input_string<R>(mut handler: impl FnMut(String) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Input(Box::new(move |event| {
        handler(event.value().to_owned()).into_handler_outcome()
    })))
}

/// 兼容旧式的 `bool` change 处理器；新代码应使用 [`ChangeEvent`]。
pub fn on_change_bool<R>(mut handler: impl FnMut(bool) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Change(Box::new(move |event| {
        handler(event.proposed()).into_handler_outcome()
    })))
}

/// 兼容按值接收 payload 的 focus 处理器；新代码应使用 `&mut FocusEvent`。
///
/// 返回值的 [`HandlerOutcome`] 会进入 turn 报告；payload 是按值副本，
/// `consume`/`prevent_default` 的修改无法回到真实事件。焦点结算从不读取
/// flow（`fire_focus` 只看 handler 结果），`&mut FocusEvent` 写法同样不会
/// 让 flow 生效；本适配器保留为兼容拼写并已废弃。
#[deprecated(
    note = "use on_focus with `&mut FocusEvent`; focus settlement reports errors only and never reads flow"
)]
pub fn on_focus_value<R>(mut handler: impl FnMut(FocusEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Focus(Box::new(move |event| {
        handler(*event).into_handler_outcome()
    })))
}

/// 兼容按值接收 payload 的 blur 处理器；新代码应使用 `&mut BlurEvent`。
///
/// 返回值的 [`HandlerOutcome`] 会进入 turn 报告；payload 是按值副本，
/// `consume`/`prevent_default` 的修改无法回到真实事件。blur 结算从不读取
/// flow（`fire_blur` 只看 handler 结果），`&mut BlurEvent` 写法同样不会
/// 让 flow 生效；本适配器保留为兼容拼写并已废弃。
#[deprecated(
    note = "use on_blur with `&mut BlurEvent`; blur settlement reports errors only and never reads flow"
)]
pub fn on_blur_value<R>(mut handler: impl FnMut(BlurEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Blur(Box::new(move |event| {
        handler(*event).into_handler_outcome()
    })))
}

/// 兼容按值接收 payload 的 composition start 处理器。
///
/// 返回值的 [`HandlerOutcome`] 会进入 turn 报告；`CompositionEvent` 不是
/// Copy，按值副本上的 `consume`/`prevent_default` 无法同步回真实事件。
/// 需要传播 flow 时使用 [`on_composition_start`] 的 `&mut CompositionEvent`。
#[deprecated(
    note = "use on_composition_start with `&mut CompositionEvent`; a by-value payload cannot propagate consume/prevent_default"
)]
pub fn on_composition_start_value<R>(
    mut handler: impl FnMut(CompositionEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::CompositionStart(Box::new(move |event| {
        handler(event.clone()).into_handler_outcome()
    })))
}

/// 兼容按值接收 payload 的 composition update 处理器。
///
/// 返回值的 [`HandlerOutcome`] 会进入 turn 报告；`CompositionEvent` 不是
/// Copy，按值副本上的 `consume`/`prevent_default` 无法同步回真实事件。
/// 需要传播 flow 时使用 [`on_composition_update`] 的 `&mut CompositionEvent`。
#[deprecated(
    note = "use on_composition_update with `&mut CompositionEvent`; a by-value payload cannot propagate consume/prevent_default"
)]
pub fn on_composition_update_value<R>(
    mut handler: impl FnMut(CompositionEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::CompositionUpdate(Box::new(move |event| {
        handler(event.clone()).into_handler_outcome()
    })))
}

/// 兼容按值接收 payload 的 composition end 处理器。
///
/// 返回值的 [`HandlerOutcome`] 会进入 turn 报告；`CompositionEvent` 不是
/// Copy，按值副本上的 `consume`/`prevent_default` 无法同步回真实事件。
/// 需要传播 flow 时使用 [`on_composition_end`] 的 `&mut CompositionEvent`。
#[deprecated(
    note = "use on_composition_end with `&mut CompositionEvent`; a by-value payload cannot propagate consume/prevent_default"
)]
pub fn on_composition_end_value<R>(mut handler: impl FnMut(CompositionEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::CompositionEnd(Box::new(move |event| {
        handler(event.clone()).into_handler_outcome()
    })))
}

/// 兼容按值接收 payload 的 composition cancel 处理器。
///
/// 返回值的 [`HandlerOutcome`] 会进入 turn 报告；`CompositionEvent` 不是
/// Copy，按值副本上的 `consume`/`prevent_default` 无法同步回真实事件。
/// 需要传播 flow 时使用 [`on_composition_cancel`] 的 `&mut CompositionEvent`。
#[deprecated(
    note = "use on_composition_cancel with `&mut CompositionEvent`; a by-value payload cannot propagate consume/prevent_default"
)]
pub fn on_composition_cancel_value<R>(
    mut handler: impl FnMut(CompositionEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::CompositionCancel(Box::new(move |event| {
        handler(event.clone()).into_handler_outcome()
    })))
}

pub fn on_change<R>(mut handler: impl FnMut(&mut ChangeEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Change(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_submit<R>(mut handler: impl FnMut(&mut SubmitEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Submit(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_keydown<R>(mut handler: impl FnMut(&mut KeyEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::KeyDown(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_keydown_capture<R>(mut handler: impl FnMut(&mut KeyEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::KeyDownCapture(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_keydown_bubble<R>(mut handler: impl FnMut(&mut KeyEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::KeyDownBubble(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_focus<R>(mut handler: impl FnMut(&mut FocusEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Focus(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_blur<R>(mut handler: impl FnMut(&mut BlurEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Blur(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_composition_start<R>(
    mut handler: impl FnMut(&mut CompositionEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::CompositionStart(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_composition_update<R>(
    mut handler: impl FnMut(&mut CompositionEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::CompositionUpdate(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_composition_end<R>(mut handler: impl FnMut(&mut CompositionEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::CompositionEnd(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

pub fn on_composition_cancel<R>(
    mut handler: impl FnMut(&mut CompositionEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::CompositionCancel(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}
