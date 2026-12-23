//! DOM 交互事件载荷与键值模型（表单、剪贴板、选区、滚动、尺寸、组合与按键）。

use zenui_presentation::NodeId;

#[cfg(doc)]
use crate::HandlerOutcome;

use super::{EventFlow, EventSource, EventTarget, Modifiers};

/// 表单提交的 typed 载荷。
///
/// `form` 是最近的 form 祖先；提交由 `type="submit"` 按钮点击、文本输入
/// Enter 或辅助技术动作触发。`consume` 与 `prevent_default` 只进入本 turn
/// 的 outcome；submit 本身没有后续默认动作需要跳过。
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

    /// 触发提交的来源：指针、键盘或辅助技术。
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

    /// 是否已消费；只影响本 turn 的 outcome，不停止任何后续阶段。
    pub const fn is_consumed(&self) -> bool {
        self.flow.is_consumed()
    }

    /// 是否跳过默认动作；submit 没有后续默认动作，该值只进入 turn outcome。
    pub const fn is_prevented(&self) -> bool {
        self.flow.prevents_default()
    }

    /// 是否跳过默认动作（与其余事件类型统一的命名）。
    pub const fn prevents_default(&self) -> bool {
        self.flow.prevents_default()
    }
}

/// 表单重置的 typed 载荷。
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ResetEvent {
    form: NodeId,
    source: EventSource,
    flow: EventFlow,
}

impl ResetEvent {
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

    /// 触发重置的来源：指针、键盘或辅助技术。
    pub const fn source(&self) -> EventSource {
        self.source
    }

    /// 停止后续处理并记录消费位。
    pub fn consume(&mut self) {
        self.flow.consume();
    }

    /// 跳过默认动作。
    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    /// 是否已消费。
    pub const fn is_consumed(&self) -> bool {
        self.flow.is_consumed()
    }

    /// 是否跳过默认动作。
    pub const fn prevents_default(&self) -> bool {
        self.flow.prevents_default()
    }
}

/// 文本编辑应用前的可取消载荷（`on:beforeinput`）。
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct BeforeInputEvent {
    source: EventSource,
    target: NodeId,
    current_target: NodeId,
    input_type: String,
    data: Option<String>,
    flow: EventFlow,
}

impl BeforeInputEvent {
    #[doc(hidden)]
    pub fn new(
        source: EventSource,
        target: NodeId,
        input_type: impl Into<String>,
        data: Option<String>,
    ) -> Self {
        Self {
            source,
            target,
            current_target: target,
            input_type: input_type.into(),
            data,
            flow: EventFlow::NONE,
        }
    }

    /// 产生这次编辑的输入来源。
    pub const fn source(&self) -> EventSource {
        self.source
    }

    /// 目标输入节点。
    pub const fn target(&self) -> NodeId {
        self.target
    }

    /// 当前运行处理器的节点。
    pub const fn current_target(&self) -> NodeId {
        self.current_target
    }

    /// W3C Input Events 风格的编辑类型（如 `"insertText"`、`"deleteContentBackward"`）。
    pub fn input_type(&self) -> &str {
        &self.input_type
    }

    /// 本次待插入或替换的文本载荷；删除类编辑为 `None`。
    pub fn data(&self) -> Option<&str> {
        self.data.as_deref()
    }

    /// 消费并取消本次编辑。
    pub fn consume(&mut self) {
        self.flow.consume();
    }

    /// 阻止本次编辑应用到本地文本状态。
    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    /// 是否已消费。
    pub const fn is_consumed(&self) -> bool {
        self.flow.is_consumed()
    }

    /// 是否阻止默认编辑。
    pub const fn prevents_default(&self) -> bool {
        self.flow.prevents_default()
    }
}

/// 剪贴板 `copy` / `paste` / `cut` 事件的 typed 载荷。
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ClipboardEvent {
    target: NodeId,
    current_target: NodeId,
    text: Option<String>,
    flow: EventFlow,
}

impl ClipboardEvent {
    #[doc(hidden)]
    pub fn new(target: NodeId, text: Option<String>) -> Self {
        Self {
            target,
            current_target: target,
            text,
            flow: EventFlow::NONE,
        }
    }

    /// 最初命中/聚焦的目标节点。
    pub const fn target(&self) -> NodeId {
        self.target
    }

    /// 当前运行处理器的节点（随冒泡更新）。
    pub const fn current_target(&self) -> NodeId {
        self.current_target
    }

    /// 剪贴板文本载荷；`paste` 是待粘贴文本，`copy`/`cut` 是默认选区文本。
    pub fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }

    /// 覆盖本次剪贴板操作的文本载荷（例如 `copy`/`cut` 自定义写出文本或 `paste` 清洗文本）。
    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = Some(text.into());
    }

    /// 停止冒泡并跳过默认剪贴板动作。
    pub fn consume(&mut self) {
        self.flow.consume();
    }

    /// 跳过默认剪贴板动作，冒泡继续。
    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    /// 是否已消费。
    pub const fn is_consumed(&self) -> bool {
        self.flow.is_consumed()
    }

    /// 是否跳过默认动作。
    pub const fn prevents_default(&self) -> bool {
        self.flow.prevents_default()
    }

    #[doc(hidden)]
    pub fn set_current_target(&mut self, node: NodeId) {
        self.current_target = node;
    }
}

/// 文本选区或光标位置变化的载荷（`on:selectionchange`）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SelectionChangeEvent {
    target: NodeId,
    current_target: NodeId,
    caret: usize,
    anchor: usize,
    selection: Option<(usize, usize)>,
    flow: EventFlow,
}

impl SelectionChangeEvent {
    #[doc(hidden)]
    pub const fn new(
        target: NodeId,
        caret: usize,
        anchor: usize,
        selection: Option<(usize, usize)>,
    ) -> Self {
        Self {
            target,
            current_target: target,
            caret,
            anchor,
            selection,
            flow: EventFlow::NONE,
        }
    }

    /// 发生选区变化的输入节点。
    pub const fn target(self) -> NodeId {
        self.target
    }

    /// 当前运行处理器的节点。
    pub const fn current_target(self) -> NodeId {
        self.current_target
    }

    /// 光标字符偏移。
    pub const fn caret(self) -> usize {
        self.caret
    }

    /// 选区锚点字符偏移。
    pub const fn anchor(self) -> usize {
        self.anchor
    }

    /// 归一化选区区间 `(start, end)`；无选区时为 `None`。
    pub const fn selection(self) -> Option<(usize, usize)> {
        self.selection
    }

    /// 设置消费位。
    pub fn consume(&mut self) {
        self.flow.consume();
    }

    /// 设置默认跳过位。
    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    /// 是否已消费。
    pub const fn is_consumed(self) -> bool {
        self.flow.is_consumed()
    }

    /// 是否跳过默认动作。
    pub const fn prevents_default(self) -> bool {
        self.flow.prevents_default()
    }
}

/// 滚动容器 `scroll` / `scrollend` 事件的载荷。
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ScrollEvent {
    target: NodeId,
    current_target: NodeId,
    scroll_x: f32,
    scroll_y: f32,
    scroll_width: f32,
    scroll_height: f32,
    client_width: f32,
    client_height: f32,
    flow: EventFlow,
}

impl ScrollEvent {
    #[doc(hidden)]
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        target: NodeId,
        scroll_x: f32,
        scroll_y: f32,
        scroll_width: f32,
        scroll_height: f32,
        client_width: f32,
        client_height: f32,
    ) -> Self {
        Self {
            target,
            current_target: target,
            scroll_x,
            scroll_y,
            scroll_width,
            scroll_height,
            client_width,
            client_height,
            flow: EventFlow::NONE,
        }
    }

    /// 滚动容器节点。
    pub const fn target(self) -> NodeId {
        self.target
    }

    /// 当前运行处理器的节点。
    pub const fn current_target(self) -> NodeId {
        self.current_target
    }

    /// 当前水平滚动偏移（逻辑点）。
    pub const fn scroll_x(self) -> f32 {
        self.scroll_x
    }

    /// 当前垂直滚动偏移（逻辑点）。
    pub const fn scroll_y(self) -> f32 {
        self.scroll_y
    }

    /// 内容总宽度（逻辑点）。
    pub const fn scroll_width(self) -> f32 {
        self.scroll_width
    }

    /// 内容总高度（逻辑点）。
    pub const fn scroll_height(self) -> f32 {
        self.scroll_height
    }

    /// 可视视口宽度（逻辑点）。
    pub const fn client_width(self) -> f32 {
        self.client_width
    }

    /// 可视视口高度（逻辑点）。
    pub const fn client_height(self) -> f32 {
        self.client_height
    }

    /// 设置消费位。
    pub fn consume(&mut self) {
        self.flow.consume();
    }

    /// 设置默认跳过位。
    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    /// 是否已消费。
    pub const fn is_consumed(self) -> bool {
        self.flow.is_consumed()
    }

    /// 是否跳过默认动作。
    pub const fn prevents_default(self) -> bool {
        self.flow.prevents_default()
    }
}

/// 元素布局尺寸变化事件（`on:resize`）的载荷。
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ResizeEvent {
    target: NodeId,
    current_target: NodeId,
    width: f32,
    height: f32,
    content_width: f32,
    content_height: f32,
    flow: EventFlow,
}

impl ResizeEvent {
    #[doc(hidden)]
    pub const fn new(
        target: NodeId,
        width: f32,
        height: f32,
        content_width: f32,
        content_height: f32,
    ) -> Self {
        Self {
            target,
            current_target: target,
            width,
            height,
            content_width,
            content_height,
            flow: EventFlow::NONE,
        }
    }

    /// 尺寸变化的元素节点。
    pub const fn target(self) -> NodeId {
        self.target
    }

    /// 当前运行处理器的节点。
    pub const fn current_target(self) -> NodeId {
        self.current_target
    }

    /// 元素外边框盒宽度（逻辑点）。
    pub const fn width(self) -> f32 {
        self.width
    }

    /// 元素外边框盒高度（逻辑点）。
    pub const fn height(self) -> f32 {
        self.height
    }

    /// 元素内容盒宽度（逻辑点）。
    pub const fn content_width(self) -> f32 {
        self.content_width
    }

    /// 元素内容盒高度（逻辑点）。
    pub const fn content_height(self) -> f32 {
        self.content_height
    }

    /// 设置消费位。
    pub fn consume(&mut self) {
        self.flow.consume();
    }

    /// 设置默认跳过位。
    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    /// 是否已消费。
    pub const fn is_consumed(self) -> bool {
        self.flow.is_consumed()
    }

    /// 是否跳过默认动作。
    pub const fn prevents_default(self) -> bool {
        self.flow.prevents_default()
    }
}

pub use crate::focus_event::{BlurEvent, FocusCause, FocusEvent, FocusOrigin};

/// 一次本地 composition 的阶段；候选确认是 `End`，取消恢复是 `Cancel`。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CompositionPhase {
    /// 组合开始；`text` 是空 preedit。
    Start,
    /// preedit 更新；`text` 是新的 preedit 全文。
    Update,
    /// 候选确认；`text` 是最终提交的文本。
    End,
    /// 组合取消；`text` 是被丢弃的 preedit。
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

    /// 发生组合的输入节点。
    pub const fn target(&self) -> NodeId {
        self.target
    }

    /// 正在运行处理器的节点；组合事件只在输入节点上运行，因而等于 `target`。
    pub const fn current_target(&self) -> NodeId {
        self.current_target
    }

    /// 当前组合阶段。
    pub const fn phase(&self) -> CompositionPhase {
        self.phase
    }

    /// 阶段相关的文本：Start/Update 是 preedit 全文，End 是确认的候选文本，Cancel 是被丢弃的 preedit。
    pub fn text(&self) -> &str {
        &self.text
    }

    /// 编辑器 caret 的字符偏移（Unicode scalar），相对输入框完整文本，不是 preedit 内偏移。
    pub const fn caret(&self) -> usize {
        self.caret
    }

    /// 归一化的选区区间 `(start, end)`，按字符偏移；`None` 或折叠选择表示
    /// 没有选中文本。
    pub const fn selection(&self) -> Option<(usize, usize)> {
        self.selection
    }

    /// 设置消费位；Start/Update/End 把它写入本 turn outcome，Cancel 的结算
    /// 只读取 [`HandlerOutcome`]。组合已应用到本地编辑器，消费不会回滚编辑。
    pub fn consume(&mut self) {
        self.flow.consume();
    }

    /// 只跳过宿主默认动作；组合的本地应用已经发生，Cancel 结算不读取该值。
    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    /// 是否已设置消费位；Start/Update/End 将它写入本 turn 的 `TurnOutcome`，
    /// Cancel 不读取。
    pub const fn is_consumed(&self) -> bool {
        self.flow.is_consumed()
    }

    /// 是否跳过默认动作；Start/Update/End 写入 turn outcome，Cancel 不读取。
    pub const fn prevents_default(&self) -> bool {
        self.flow.prevents_default()
    }
}

/// 逻辑键；字符与功能键可被节点处理器直接识别。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    /// Esc。
    Escape,
    /// Enter/Return。
    Enter,
    /// Tab。
    Tab,
    /// 空格。
    Space,
    /// 退格。
    Backspace,
    /// Delete。
    Delete,
    /// Insert。
    Insert,
    /// 左方向键。
    ArrowLeft,
    /// 右方向键。
    ArrowRight,
    /// 上方向键。
    ArrowUp,
    /// 下方向键。
    ArrowDown,
    /// Home。
    Home,
    /// End。
    End,
    /// PageUp。
    PageUp,
    /// PageDown。
    PageDown,
    /// 可打印字符（小写字母、数字或符号），由宿主布局解析。
    Character(char),
    /// F1–F24；越界值由宿主折算为 `Other`。
    Function(u8),
    /// 宿主未映射的键；`Function` 越界值也折算到这里。
    Other,
}

/// 物理键；与逻辑 `Key` 分开，供布局无关的快捷键使用。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Code {
    /// Esc。
    Escape,
    /// Enter/Return。
    Enter,
    /// Tab。
    Tab,
    /// 空格。
    Space,
    /// 退格。
    Backspace,
    /// Delete。
    Delete,
    /// Insert。
    Insert,
    /// 左方向键。
    ArrowLeft,
    /// 右方向键。
    ArrowRight,
    /// 上方向键。
    ArrowUp,
    /// 下方向键。
    ArrowDown,
    /// Home。
    Home,
    /// End。
    End,
    /// PageUp。
    PageUp,
    /// PageDown。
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

/// 一次 keydown / keyup 的载荷；处理器可消费事件或只跳过默认动作。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct KeyEvent {
    key: Key,
    code: Code,
    modifiers: Modifiers,
    repeat: bool,
    composing: bool,
    target: EventTarget,
    current_target: EventTarget,
    flow: EventFlow,
}

impl KeyEvent {
    /// 构造一个只有逻辑键的 keydown：`code` 为 `Code::Other(0)`，无修饰键、
    /// 非 repeat、目标为 [`EventTarget::App`]。测试与合成输入使用它；宿主
    /// 派发使用带完整细节的构造路径。
    pub const fn new(key: Key) -> Self {
        Self {
            key,
            code: Code::Other(0),
            modifiers: Modifiers::new(false, false, false, false),
            repeat: false,
            composing: false,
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
            composing: false,
            target,
            current_target: target,
            flow: EventFlow::NONE,
        }
    }

    /// 标记本次按键是否发生在 IME 组合过程中。
    #[doc(hidden)]
    pub const fn with_composing(mut self, composing: bool) -> Self {
        self.composing = composing;
        self
    }

    /// 宿主布局解析出的逻辑键。
    pub const fn key(self) -> Key {
        self.key
    }

    /// 物理键；与 `key()` 分开，供布局无关的快捷键使用。
    pub const fn code(self) -> Code {
        self.code
    }

    /// keydown 发生时的修饰键快照。
    pub const fn modifiers(self) -> Modifiers {
        self.modifiers
    }

    /// 是否为按住产生的自动重复事件；首次按下为 `false`。
    pub const fn repeat(self) -> bool {
        self.repeat
    }

    /// 本次按键是否发生在 IME 组合（preedit）期间。
    pub const fn is_composing(self) -> bool {
        self.composing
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

    /// 是否已消费；消费让本 turn 的 `TurnOutcome.consumed` 为真。
    pub const fn is_consumed(self) -> bool {
        self.flow.is_consumed()
    }

    /// 是否跳过默认动作；默认动作（Tab 遍历、Enter/Space 激活、编辑键）只在未消费且未跳过时运行。
    pub const fn prevents_default(self) -> bool {
        self.flow.prevents_default()
    }
}
