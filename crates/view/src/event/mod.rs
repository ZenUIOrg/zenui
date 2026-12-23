use std::fmt;

use zenui_presentation::NodeId;

use crate::HandlerOutcome;
use crate::pointer::PointerType;

mod dom;
mod handlers;

pub use self::dom::*;
pub use self::handlers::*;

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

/// overlay 生命周期事实所属的已提交树。
///
/// 目录窗口使用 [`WindowTarget`]，携带 activation；headless 根树使用
/// `Root`，携带该 runtime 的根挂载代际。根树不伪造窗口 activation，因此
/// 旧根挂载或旧窗口激活的事实不能命中新实例。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum FactTree {
    /// 目录窗口的 activation。
    Window(WindowTarget),
    /// headless 根树及其挂载代际。
    Root {
        /// 所属 runtime。
        runtime: u32,
        /// 根树的挂载代际；重新挂载产生新值。
        generation: u64,
    },
}

impl FactTree {
    /// runtime 身份。
    pub const fn runtime_id(self) -> u32 {
        match self {
            Self::Window(window) => window.runtime_id(),
            Self::Root { runtime, .. } => runtime,
        }
    }

    /// 窗口树返回 activation；根树返回 `None`。
    pub const fn window(self) -> Option<WindowTarget> {
        match self {
            Self::Window(window) => Some(window),
            Self::Root { .. } => None,
        }
    }

    /// 根树的挂载代际；窗口树返回 `None`。
    pub const fn root_generation(self) -> Option<u64> {
        match self {
            Self::Window(_) => None,
            Self::Root { generation, .. } => Some(generation),
        }
    }
}

impl fmt::Debug for FactTree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Window(window) => write!(f, "FactTree::Window({window:?})"),
            Self::Root {
                runtime,
                generation,
            } => {
                write!(f, "FactTree::Root({runtime}@{generation})")
            }
        }
    }
}

/// 已提交场景的锚点可见性事实。
///
/// 载荷只描述一次成功提交的场景读数：锚点是否仍在自己的有效裁剪内。
/// 它不提供 `consume`/`prevent_default`：事实不能由处理器撤销，事件也不
/// 参与输入路由、冒泡或最近处理器选择。`relation_revision` 与
/// `scene_sequence` 是输送身份，用于拒绝旧关系或旧场景的迟到读数。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct AnchorVisibilityEvent {
    tree: FactTree,
    receiver: NodeId,
    anchor: NodeId,
    relation_revision: u64,
    scene_sequence: u64,
    visible: bool,
}

impl AnchorVisibilityEvent {
    #[doc(hidden)]
    pub const fn new(
        tree: FactTree,
        receiver: NodeId,
        anchor: NodeId,
        relation_revision: u64,
        scene_sequence: u64,
        visible: bool,
    ) -> Self {
        Self {
            tree,
            receiver,
            anchor,
            relation_revision,
            scene_sequence,
            visible,
        }
    }

    /// 事实所属的已提交树。
    pub const fn tree(self) -> FactTree {
        self.tree
    }

    /// 接收这次事实的元素；与声明槽位的节点一致。
    pub const fn receiver(self) -> NodeId {
        self.receiver
    }

    /// 已提交关系解析出的锚点元素。
    pub const fn anchor(self) -> NodeId {
        self.anchor
    }

    /// 关系修订；改向或重新建立关系时单调推进。
    pub const fn relation_revision(self) -> u64 {
        self.relation_revision
    }

    /// 产出这次读数的场景发布序号；树内单调。
    pub const fn scene_sequence(self) -> u64 {
        self.scene_sequence
    }

    /// 锚点是否仍在有效裁剪内；部分可见即为可见。
    pub const fn visible(self) -> bool {
        self.visible
    }
}

/// 已绑定锚点关系失效的事实。
///
/// 关系不再发布（引用解绑、目标卸载或跨树）时由 runtime 交付；它不是
/// 几何不可见，几何不可见仍走 [`AnchorVisibilityEvent`]。载荷不参与路由，
/// 也没有可撤销的传播控制。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct AnchorLostEvent {
    tree: FactTree,
    receiver: NodeId,
    anchor: NodeId,
    relation_revision: u64,
}

impl AnchorLostEvent {
    #[doc(hidden)]
    pub const fn new(
        tree: FactTree,
        receiver: NodeId,
        anchor: NodeId,
        relation_revision: u64,
    ) -> Self {
        Self {
            tree,
            receiver,
            anchor,
            relation_revision,
        }
    }

    /// 事实所属的已提交树。
    pub const fn tree(self) -> FactTree {
        self.tree
    }

    /// 接收这次事实的元素。
    pub const fn receiver(self) -> NodeId {
        self.receiver
    }

    /// 失效前最后发布的锚点元素。
    pub const fn anchor(self) -> NodeId {
        self.anchor
    }

    /// 失效关系的修订；与它建立时的可见性事实使用同一修订空间。
    pub const fn relation_revision(self) -> u64 {
        self.relation_revision
    }
}

/// runtime 窗口隐藏的事实。
///
/// 窗口隐藏保留 activation、树与本地状态；该事实在节点与 owner 仍存活时
/// 交付一次，用于关闭不残留的 overlay、取消计时与结束退出阶段。隐藏窗口
/// 不再接收普通输入，但事实派发绕过 hidden/disabled/inert 输入门。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct WindowHiddenEvent {
    tree: FactTree,
    receiver: NodeId,
}

impl WindowHiddenEvent {
    #[doc(hidden)]
    pub const fn new(tree: FactTree, receiver: NodeId) -> Self {
        Self { tree, receiver }
    }

    /// 事实所属的窗口树。
    pub const fn tree(self) -> FactTree {
        self.tree
    }

    /// 接收这次事实的元素。
    pub const fn receiver(self) -> NodeId {
        self.receiver
    }
}

/// runtime 窗口最终关闭的事实。
///
/// 关闭决定已经生效时、节点与 owner 释放之前交付一次；关闭请求、
/// `Pending` 与 `Deny` 都不是这个事实。处理器仍可提交最后的信号写入与
/// 日志，但不能复活 activation 或恢复指向它的焦点。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct WindowClosedEvent {
    tree: FactTree,
    receiver: NodeId,
}

impl WindowClosedEvent {
    #[doc(hidden)]
    pub const fn new(tree: FactTree, receiver: NodeId) -> Self {
        Self { tree, receiver }
    }

    /// 事实所属的窗口树。
    pub const fn tree(self) -> FactTree {
        self.tree
    }

    /// 接收这次事实的元素。
    pub const fn receiver(self) -> NodeId {
        self.receiver
    }
}

/// 场景报告一个 overlay 根完成进入动画的事实。
///
/// 根没有声明过渡、时长为零或系统减少动态时，首次成功构建直接交付本事实；
/// 它只表示 renderer 已完成进入阶段，不改变打开状态本身。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct EnterFinishedEvent {
    tree: FactTree,
    receiver: NodeId,
}

impl EnterFinishedEvent {
    #[doc(hidden)]
    pub const fn new(tree: FactTree, receiver: NodeId) -> Self {
        Self { tree, receiver }
    }

    /// 事实所属的窗口树。
    pub const fn tree(self) -> FactTree {
        self.tree
    }

    /// 接收这次事实的 overlay 根。
    pub const fn receiver(self) -> NodeId {
        self.receiver
    }
}

/// 场景报告一个 overlay 根完成退出动画的事实。
///
/// 根从快照移除后由上一帧的退出记录承载；设计上在退出结束的构建交付一次，
/// 之后该根不再出现在场景中。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ExitFinishedEvent {
    tree: FactTree,
    receiver: NodeId,
}

impl ExitFinishedEvent {
    #[doc(hidden)]
    pub const fn new(tree: FactTree, receiver: NodeId) -> Self {
        Self { tree, receiver }
    }

    /// 事实所属的窗口树。
    pub const fn tree(self) -> FactTree {
        self.tree
    }

    /// 接收这次事实的 overlay 根。
    pub const fn receiver(self) -> NodeId {
        self.receiver
    }
}

/// 路由型输入的来源；指针、键盘、菜单等共享同一套目标校验与错误通道。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EventSource {
    /// 指针输入：鼠标、触摸或手写笔命中元素后进入事件路由的点击。
    Pointer,
    /// 键盘输入：Enter/Space 节点激活、表单提交与文本编辑派发都以此标记
    /// 来源。
    Keyboard,
    /// 菜单命令发起的节点交互来源。
    Menu,
    /// 托盘动作发起的节点交互来源。
    Tray,
    /// 辅助技术动作：UIA provider 排队的 Invoke/Toggle/ReplaceValue 等节点操作。
    Accessibility,
    /// 窗口级命令：激活窗口或应用，不以节点为路由目标。
    Window,
}

/// 一次 Intent 的目标；窗口目标携带打开时的 activation。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EventTarget {
    /// 已解析的节点目标；派发前按 Node 身份校验存活、可见与启用。
    Node(NodeId),
    /// 窗口根目标；携带打开时的 activation，旧 activation 在路由前被拒绝。
    Window(WindowTarget),
    /// 应用级目标；不需要窗口或节点。
    App,
}

impl EventTarget {
    /// 节点目标时返回该 Node；[`EventTarget::Window`] 与 [`EventTarget::App`] 返回 `None`。
    pub const fn node(self) -> Option<NodeId> {
        match self {
            Self::Node(node) => Some(node),
            Self::Window(_) | Self::App => None,
        }
    }

    /// 窗口目标时返回携带 activation 的 [`WindowTarget`]；其它目标返回 `None`。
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
    /// 按 shift、control、alt、meta 的顺序构造修饰键快照。
    pub const fn new(shift: bool, control: bool, alt: bool, meta: bool) -> Self {
        Self {
            shift,
            control,
            alt,
            meta,
        }
    }

    /// Shift 是否按下。
    pub const fn shift(self) -> bool {
        self.shift
    }

    /// Control 是否按下。
    pub const fn control(self) -> bool {
        self.control
    }

    /// Alt 是否按下。
    pub const fn alt(self) -> bool {
        self.alt
    }

    /// Meta（Windows 键或 Command 键）是否按下。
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
    /// 以逻辑坐标（逻辑点）构造位置；不做范围或 DPI 校验。
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    /// 水平逻辑坐标。
    pub const fn x(self) -> f32 {
        self.x
    }

    /// 垂直逻辑坐标。
    pub const fn y(self) -> f32 {
        self.y
    }
}

/// 触发点击的鼠标键；辅助技术与合成点击没有具体按键。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MouseButton {
    /// 主键，通常是左键。
    Primary,
    /// 次键，通常是右键。
    Secondary,
    /// 中键。
    Middle,
    /// 宿主识别的其它键，或无法归类的按键。
    Other,
}

/// 一次事件的传播与默认动作决定。
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct EventFlow {
    consumed: bool,
    prevented: bool,
}

impl EventFlow {
    /// 未消费、未跳过默认动作的初始 flow；新事件载荷以它开始。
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

    /// 是否已消费；消费同时停止后续阶段与默认动作。
    pub const fn is_consumed(self) -> bool {
        self.consumed
    }

    /// 是否跳过默认动作；它不停止传播。
    pub const fn prevents_default(self) -> bool {
        self.prevented
    }
}

/// click 与 dblclick 的 typed 载荷。
///
/// `target` 是最初命中的节点，`current_target` 随捕获/冒泡阶段变为正在
/// 运行处理器的节点。处理器可 `consume` 停止后续阶段与节点默认，或
/// `prevent_default` 只跳过默认。`click_count >= 2` 时，常规路由结束后
/// 还会派发 dblclick。
#[derive(Clone, PartialEq, Debug)]
pub struct ClickEvent {
    source: EventSource,
    target: NodeId,
    current_target: NodeId,
    position: Option<Point>,
    button: Option<MouseButton>,
    click_count: u8,
    pointer_type: Option<PointerType>,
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
        pointer_type: Option<PointerType>,
        modifiers: Modifiers,
    ) -> Self {
        Self {
            source,
            target,
            current_target: target,
            position,
            button,
            click_count,
            pointer_type,
            modifiers,
            flow: EventFlow::NONE,
        }
    }

    /// 产生这次点击的输入来源。
    pub const fn source(&self) -> EventSource {
        self.source
    }

    /// 最初命中的节点；捕获/冒泡中的祖先处理器不应把它当作自身。
    pub const fn target(&self) -> NodeId {
        self.target
    }

    /// 正在运行处理器的节点；捕获/冒泡阶段沿路径替换，`Click` 槽运行时是
    /// closest-wins 选中的节点。
    pub const fn current_target(&self) -> NodeId {
        self.current_target
    }

    /// 指针在逻辑坐标下的位置；辅助技术、键盘激活与无坐标原语为 `None`。
    pub const fn position(&self) -> Option<Point> {
        self.position
    }

    /// 触发的鼠标键；没有具体按键时为 `None`。
    pub const fn button(&self) -> Option<MouseButton> {
        self.button
    }

    /// 产生这次点击的指针种类。
    ///
    /// 指针序列合成的点击由宿主声明种类；键盘激活、辅助技术动作与没有指针
    /// 序列在后面的合成点击是 `None`。
    pub const fn pointer_type(&self) -> Option<PointerType> {
        self.pointer_type
    }

    /// 宿主给出的点击计数：1 是普通单击；2 及以上让路由在常规 click 之后
    /// 尝试 dblclick。
    pub const fn click_count(&self) -> u8 {
        self.click_count
    }

    /// 点击发生时的修饰键快照；宿主未提供时为默认值（全部未按下）。
    pub const fn modifiers(&self) -> Modifiers {
        self.modifiers
    }

    /// 停止后续捕获/冒泡阶段与全部节点默认动作；已提交的写入保留。
    pub fn consume(&mut self) {
        self.flow.consume();
    }

    /// 只跳过节点默认动作，后续捕获/冒泡阶段继续。
    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    /// 是否已消费；消费让本 turn 的 `TurnOutcome.consumed` 为真。
    pub const fn is_consumed(&self) -> bool {
        self.flow.is_consumed()
    }

    /// 是否跳过默认动作；它不停止传播，但关闭默认动作门。
    pub const fn prevents_default(&self) -> bool {
        self.flow.prevents_default()
    }

    #[doc(hidden)]
    pub fn set_current_target(&mut self, node: NodeId) {
        self.current_target = node;
    }
}

/// contextmenu 的 typed 载荷。
///
/// `target` 是最初命中的节点，`current_target` 随捕获/冒泡阶段变为正在
/// 运行处理器的节点。处理器可 `consume` 停止后续阶段与宿主默认动作，或
/// `prevent_default` 只跳过默认。`position` 是逻辑坐标下的指针位置；键盘
/// 调用（Apps/Shift+F10）与无坐标原语为 `None`，由宿主决定菜单锚点。
/// 处理器不直接展示菜单：需要节点菜单时经 runtime 的窗口句柄排队请求。
#[derive(Clone, PartialEq, Debug)]
pub struct ContextMenuEvent {
    target: NodeId,
    current_target: NodeId,
    position: Option<Point>,
    modifiers: Modifiers,
    flow: EventFlow,
}

impl ContextMenuEvent {
    #[doc(hidden)]
    pub fn new(target: NodeId, position: Option<Point>, modifiers: Modifiers) -> Self {
        Self {
            target,
            current_target: target,
            position,
            modifiers,
            flow: EventFlow::NONE,
        }
    }

    /// 最初命中的节点；捕获/冒泡中的祖先处理器不应把它当作自身。
    pub const fn target(&self) -> NodeId {
        self.target
    }

    /// 正在运行处理器的节点；捕获/冒泡阶段沿路径替换。
    pub const fn current_target(&self) -> NodeId {
        self.current_target
    }

    /// 指针在逻辑坐标下的位置；键盘调用与无坐标原语为 `None`。
    pub const fn position(&self) -> Option<Point> {
        self.position
    }

    /// 触发这次请求的修饰键快照；宿主未提供时为默认值（全部未按下）。
    pub const fn modifiers(&self) -> Modifiers {
        self.modifiers
    }

    /// 停止后续捕获/冒泡阶段与全部宿主默认动作；已提交的写入保留。
    pub fn consume(&mut self) {
        self.flow.consume();
    }

    /// 只跳过宿主默认动作，后续捕获/冒泡阶段继续。
    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    /// 是否已消费；消费让本 turn 的 `TurnOutcome.consumed` 为真。
    pub const fn is_consumed(&self) -> bool {
        self.flow.is_consumed()
    }

    /// 是否跳过默认动作；它不停止传播，但关闭默认动作门。
    pub const fn prevents_default(&self) -> bool {
        self.flow.prevents_default()
    }

    #[doc(hidden)]
    pub fn set_current_target(&mut self, node: NodeId) {
        self.current_target = node;
    }
}

/// text-input 编辑后的 typed 载荷。
///
/// 只在文本实际改变（编辑或组合提交）时派发，caret 与 selection 移动不
/// 派发。`value` 是编辑后的完整文本，组合提交在 compositionend 之后派发。
/// 本地编辑在处理器运行前已经应用到编辑器，flow 不会回滚它。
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

    /// 产生这次编辑的输入来源：键盘或辅助技术。
    pub const fn source(&self) -> EventSource {
        self.source
    }

    /// 发生编辑的输入节点。
    pub const fn target(&self) -> NodeId {
        self.target
    }

    /// 正在运行处理器的节点；输入事件不沿祖先路由，因而等于 `target`。
    pub const fn current_target(&self) -> NodeId {
        self.current_target
    }

    /// 编辑后的完整文本，不是插入片段；替换、删除与组合提交都给出整串新值。
    pub fn value(&self) -> &str {
        &self.value
    }

    /// 设置消费位；输入事件已是本次编辑的最后一个节点处理器，已应用到
    /// 编辑器的文本不回滚。
    pub fn consume(&mut self) {
        self.flow.consume();
    }

    /// 只跳过宿主默认动作；本地编辑已经应用，输入事件没有祖先传播阶段。
    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    /// 是否已消费；消费让本 turn 的 `TurnOutcome.consumed` 为真。
    pub const fn is_consumed(&self) -> bool {
        self.flow.is_consumed()
    }

    /// 是否跳过默认动作。
    pub const fn prevents_default(&self) -> bool {
        self.flow.prevents_default()
    }
}

/// `change` 事件驱动的类型化布尔状态。
///
/// 同一次事件只表达一个状态：复选框等 intrinsic 的本地切换是 [`Self::Toggle`]，
/// 辅助功能写动作会显式给出 `Selected` 或 `Expanded`，让同时声明两个状态的
/// 元素（例如树项）能区分目标。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ChangeSubject {
    /// intrinsic 的布尔切换：复选框勾选或按下状态。
    Toggle,
    /// 类型化 `selected` 状态。
    Selected,
    /// 类型化 `expanded` 状态。
    Expanded,
}

/// checkbox 等布尔控件的 change 载荷。
///
/// `proposed` 是处理器运行前建议的新值；处理器可消费或跳过默认来阻止
/// 本地切换，已提交的模型写入不受影响。
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ChangeEvent {
    source: EventSource,
    target: NodeId,
    current_target: NodeId,
    proposed: bool,
    subject: ChangeSubject,
    flow: EventFlow,
}

impl ChangeEvent {
    #[doc(hidden)]
    pub fn new(source: EventSource, target: NodeId, proposed: bool) -> Self {
        Self::new_with_subject(source, target, proposed, ChangeSubject::Toggle)
    }

    /// 带类型化目标状态的 change 事件；辅助功能 action 使用。
    #[doc(hidden)]
    pub fn new_with_subject(
        source: EventSource,
        target: NodeId,
        proposed: bool,
        subject: ChangeSubject,
    ) -> Self {
        Self {
            source,
            target,
            current_target: target,
            proposed,
            subject,
            flow: EventFlow::NONE,
        }
    }

    /// 本次变化针对的布尔状态。
    pub const fn subject(&self) -> ChangeSubject {
        self.subject
    }

    /// 触发这次切换的来源。
    pub const fn source(&self) -> EventSource {
        self.source
    }

    /// 发生切换的布尔控件节点。
    pub const fn target(&self) -> NodeId {
        self.target
    }

    /// 正在运行处理器的节点；change 不沿祖先路由，因而等于 `target`。
    pub const fn current_target(&self) -> NodeId {
        self.current_target
    }

    /// 建议的新状态；不是当前绑定值。
    pub const fn proposed(&self) -> bool {
        self.proposed
    }

    /// 阻止本地切换与后续默认动作；已在处理器内提交的写入保留。
    pub fn consume(&mut self) {
        self.flow.consume();
    }

    /// 只阻止本地切换；事件结果仍按 `prevented` 报告给宿主。
    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    /// 是否已消费；消费让本 turn 的 `TurnOutcome.consumed` 为真。
    pub const fn is_consumed(&self) -> bool {
        self.flow.is_consumed()
    }

    /// 是否跳过默认动作（本地切换）。
    pub const fn prevents_default(&self) -> bool {
        self.flow.prevents_default()
    }
}

/// 元素上的事件槽。
///
/// 每个元素对同一事件种类至多一个槽；重复声明在挂载时报
/// [`crate::MountError::DuplicateHandler`]。普通路由槽的 `Err` 与 panic
/// 停止本事件的剩余阶段与默认动作，并把错误交给 turn 报告；焦点/失焦槽
/// 只报告结果。
pub enum Event {
    /// closest-wins 选出的元素处理器（命中节点或其最近祖先），在捕获之后、
    /// 冒泡之前运行。
    Click(Box<dyn FnMut(&mut ClickEvent) -> HandlerOutcome>),
    /// 捕获阶段：从窗口根沿路径到命中节点，路径上每个带槽元素（含命中
    /// 节点）各运行一次。
    ClickCapture(Box<dyn FnMut(&mut ClickEvent) -> HandlerOutcome>),
    /// 冒泡阶段：从命中节点的父节点向窗口根，每个带槽的祖先各运行一次，晚于目标处理器。
    ClickBubble(Box<dyn FnMut(&mut ClickEvent) -> HandlerOutcome>),
    /// 双击处理器；仅当 `click_count >= 2` 且常规路由未被消费时，在命中节点上按 closest-wins 运行。
    DblClick(Box<dyn FnMut(&mut ClickEvent) -> HandlerOutcome>),
    /// closest-wins 选出的元素上下文菜单处理器（命中节点或其最近祖先），
    /// 在捕获之后、冒泡之前运行。
    ContextMenu(Box<dyn FnMut(&mut ContextMenuEvent) -> HandlerOutcome>),
    /// 捕获阶段 contextmenu：从窗口根沿路径到命中节点，路径上每个带槽
    /// 元素（含命中节点）各运行一次，早于 `ContextMenu`。
    ContextMenuCapture(Box<dyn FnMut(&mut ContextMenuEvent) -> HandlerOutcome>),
    /// 冒泡阶段 contextmenu：从命中节点的父节点向窗口根，每个带槽的祖先
    /// 各运行一次，晚于 `ContextMenu`。
    ContextMenuBubble(Box<dyn FnMut(&mut ContextMenuEvent) -> HandlerOutcome>),
    /// text-input 编辑后的处理器；组合提交在 compositionend 之后运行。
    Input(Box<dyn FnMut(&mut InputEvent) -> HandlerOutcome>),
    /// 布尔控件切换前的处理器；`proposed` 尚未应用。
    Change(Box<dyn FnMut(&mut ChangeEvent) -> HandlerOutcome>),
    /// form 提交处理器；`type="submit"` 按钮点击或输入框 Enter 触发。
    Submit(Box<dyn FnMut(&mut SubmitEvent) -> HandlerOutcome>),
    /// form 重置处理器；`type="reset"` 按钮激活或显式派发触发。
    Reset(Box<dyn FnMut(&mut ResetEvent) -> HandlerOutcome>),
    /// 节点 keydown 处理器；从派发目标节点向窗口根选择最近的处理器
    /// （closest-wins），只运行一个。
    KeyDown(Box<dyn FnMut(&mut KeyEvent) -> HandlerOutcome>),
    /// 捕获阶段 keydown：窗口根到派发目标节点沿途的带槽元素（含目标
    /// 节点）；早于 `KeyDown`。
    KeyDownCapture(Box<dyn FnMut(&mut KeyEvent) -> HandlerOutcome>),
    /// 冒泡阶段 keydown：目标节点的父节点到窗口根；晚于 `KeyDown`。
    KeyDownBubble(Box<dyn FnMut(&mut KeyEvent) -> HandlerOutcome>),
    /// 节点 keyup 处理器；按 closest-wins 派发。
    KeyUp(Box<dyn FnMut(&mut KeyEvent) -> HandlerOutcome>),
    /// 捕获阶段 keyup：窗口根到派发目标节点。
    KeyUpCapture(Box<dyn FnMut(&mut KeyEvent) -> HandlerOutcome>),
    /// 冒泡阶段 keyup：目标节点的父节点到窗口根。
    KeyUpBubble(Box<dyn FnMut(&mut KeyEvent) -> HandlerOutcome>),
    /// 焦点落到节点时运行；不冒泡。结算只读取 [`HandlerOutcome`]，不读取 flow。
    Focus(Box<dyn FnMut(&mut FocusEvent) -> HandlerOutcome>),
    /// 焦点离开节点时运行；不冒泡。结算只读取 [`HandlerOutcome`]，不读取 flow。
    Blur(Box<dyn FnMut(&mut BlurEvent) -> HandlerOutcome>),
    /// 节点或其后代获得焦点时沿祖先链冒泡运行。
    FocusIn(Box<dyn FnMut(&mut FocusEvent) -> HandlerOutcome>),
    /// 节点或其后代失去焦点时沿祖先链冒泡运行。
    FocusOut(Box<dyn FnMut(&mut BlurEvent) -> HandlerOutcome>),
    /// 本地组合开始；`text` 是空 preedit。
    CompositionStart(Box<dyn FnMut(&mut CompositionEvent) -> HandlerOutcome>),
    /// 组合 preedit 更新；`text` 是新的 preedit 全文。
    CompositionUpdate(Box<dyn FnMut(&mut CompositionEvent) -> HandlerOutcome>),
    /// 组合确认；`text` 是最终候选文本，本地提交已经应用。
    CompositionEnd(Box<dyn FnMut(&mut CompositionEvent) -> HandlerOutcome>),
    /// 组合取消；`text` 是被丢弃的 preedit，编辑器已恢复到组合前的位置。
    CompositionCancel(Box<dyn FnMut(&mut CompositionEvent) -> HandlerOutcome>),
    /// 文本编辑应用前的可取消事件；`consume`/`prevent_default` 阻止本次编辑。
    BeforeInput(Box<dyn FnMut(&mut BeforeInputEvent) -> HandlerOutcome>),
    /// 剪贴板复制事件；沿祖先链冒泡。
    Copy(Box<dyn FnMut(&mut ClipboardEvent) -> HandlerOutcome>),
    /// 剪贴板粘贴事件；沿祖先链冒泡。
    Paste(Box<dyn FnMut(&mut ClipboardEvent) -> HandlerOutcome>),
    /// 剪贴板剪切事件；沿祖先链冒泡。
    Cut(Box<dyn FnMut(&mut ClipboardEvent) -> HandlerOutcome>),
    /// 文本选区或光标位置变化事件。
    SelectionChange(Box<dyn FnMut(&mut SelectionChangeEvent) -> HandlerOutcome>),
    /// 滚动容器滚动事件。
    Scroll(Box<dyn FnMut(&mut ScrollEvent) -> HandlerOutcome>),
    /// 滚动容器滚动结束事件。
    ScrollEnd(Box<dyn FnMut(&mut ScrollEvent) -> HandlerOutcome>),
    /// 元素布局尺寸变化事件。
    Resize(Box<dyn FnMut(&mut ResizeEvent) -> HandlerOutcome>),
    /// closest-wins 选出的 pointerdown 处理器（命中元素或其最近祖先），在
    /// 捕获之后、冒泡之前运行。
    PointerDown(Box<dyn FnMut(&mut crate::PointerEvent) -> HandlerOutcome>),
    /// 捕获阶段 pointerdown：从窗口根沿路径到命中元素。
    PointerDownCapture(Box<dyn FnMut(&mut crate::PointerEvent) -> HandlerOutcome>),
    /// 冒泡阶段 pointerdown：从命中元素父级向窗口根。
    PointerDownBubble(Box<dyn FnMut(&mut crate::PointerEvent) -> HandlerOutcome>),
    /// closest-wins 选出的 pointermove 处理器。
    PointerMove(Box<dyn FnMut(&mut crate::PointerEvent) -> HandlerOutcome>),
    /// 捕获阶段 pointermove。
    PointerMoveCapture(Box<dyn FnMut(&mut crate::PointerEvent) -> HandlerOutcome>),
    /// 冒泡阶段 pointermove。
    PointerMoveBubble(Box<dyn FnMut(&mut crate::PointerEvent) -> HandlerOutcome>),
    /// closest-wins 选出的 pointerup 处理器。
    PointerUp(Box<dyn FnMut(&mut crate::PointerEvent) -> HandlerOutcome>),
    /// 捕获阶段 pointerup。
    PointerUpCapture(Box<dyn FnMut(&mut crate::PointerEvent) -> HandlerOutcome>),
    /// 冒泡阶段 pointerup。
    PointerUpBubble(Box<dyn FnMut(&mut crate::PointerEvent) -> HandlerOutcome>),
    /// closest-wins 选出的 pointercancel 处理器。
    PointerCancel(Box<dyn FnMut(&mut crate::PointerEvent) -> HandlerOutcome>),
    /// 捕获阶段 pointercancel。
    PointerCancelCapture(Box<dyn FnMut(&mut crate::PointerEvent) -> HandlerOutcome>),
    /// 冒泡阶段 pointercancel。
    PointerCancelBubble(Box<dyn FnMut(&mut crate::PointerEvent) -> HandlerOutcome>),
    /// 元素进入命中路径；只在该元素上运行一次，不冒泡。
    PointerEnter(Box<dyn FnMut(&mut crate::PointerEvent) -> HandlerOutcome>),
    /// 元素离开命中路径；只在该元素上运行一次，不冒泡。
    PointerLeave(Box<dyn FnMut(&mut crate::PointerEvent) -> HandlerOutcome>),
    /// 指针捕获释放或丢失；只在原捕获元素上运行一次，不冒泡。
    LostPointerCapture(Box<dyn FnMut(&mut crate::PointerEvent) -> HandlerOutcome>),
    /// closest-wins 选出的 tap 处理器；笔/触控短按识别。
    GestureTap(Box<dyn FnMut(&mut crate::GestureEvent) -> HandlerOutcome>),
    /// closest-wins 选出的 long-press 处理器；未消费时默认打开上下文菜单。
    GestureLongPress(Box<dyn FnMut(&mut crate::GestureEvent) -> HandlerOutcome>),
    /// closest-wins 选出的 pan 开始处理器。
    GesturePanStart(Box<dyn FnMut(&mut crate::GestureEvent) -> HandlerOutcome>),
    /// closest-wins 选出的 pan 移动处理器。
    GesturePanMove(Box<dyn FnMut(&mut crate::GestureEvent) -> HandlerOutcome>),
    /// closest-wins 选出的 pan 结束处理器。
    GesturePanEnd(Box<dyn FnMut(&mut crate::GestureEvent) -> HandlerOutcome>),
    /// closest-wins 选出的 pan 取消处理器。
    GesturePanCancel(Box<dyn FnMut(&mut crate::GestureEvent) -> HandlerOutcome>),
    /// closest-wins 选出的 pinch/rotate 开始处理器。
    GesturePinchStart(Box<dyn FnMut(&mut crate::GestureEvent) -> HandlerOutcome>),
    /// closest-wins 选出的 pinch/rotate 更新处理器。
    GesturePinchMove(Box<dyn FnMut(&mut crate::GestureEvent) -> HandlerOutcome>),
    /// closest-wins 选出的 pinch/rotate 结束处理器。
    GesturePinchEnd(Box<dyn FnMut(&mut crate::GestureEvent) -> HandlerOutcome>),
    /// closest-wins 选出的 pinch/rotate 取消处理器。
    GesturePinchCancel(Box<dyn FnMut(&mut crate::GestureEvent) -> HandlerOutcome>),
    /// closest-wins 选出的 wheel 处理器。
    Wheel(Box<dyn FnMut(&mut crate::WheelEvent) -> HandlerOutcome>),
    /// 捕获阶段 wheel。
    WheelCapture(Box<dyn FnMut(&mut crate::WheelEvent) -> HandlerOutcome>),
    /// 冒泡阶段 wheel。
    WheelBubble(Box<dyn FnMut(&mut crate::WheelEvent) -> HandlerOutcome>),
    /// 已提交场景的锚点可见性；只在该接收根上运行一次，不冒泡。
    ///
    /// 槽位只允许位于声明了元素 `anchor` 关系的锚定 `overlay` 根；挂载时
    /// 校验位置，非法放置是 typed 挂载错误。
    AnchorVisibility(Box<dyn FnMut(&mut AnchorVisibilityEvent) -> HandlerOutcome>),
    /// 已绑定锚点关系失效；只在该接收根上运行一次，不冒泡。
    AnchorLost(Box<dyn FnMut(&mut AnchorLostEvent) -> HandlerOutcome>),
    /// runtime 窗口隐藏；只在该 activation 登记的接收元素上运行。
    WindowHidden(Box<dyn FnMut(&mut WindowHiddenEvent) -> HandlerOutcome>),
    /// runtime 窗口最终关闭；只在该 activation 登记的接收元素上运行。
    WindowClosed(Box<dyn FnMut(&mut WindowClosedEvent) -> HandlerOutcome>),
    /// 场景报告 overlay 根完成进入动画；只在该 overlay 根上运行一次。
    EnterFinished(Box<dyn FnMut(&mut EnterFinishedEvent) -> HandlerOutcome>),
    /// 场景报告 overlay 根完成退出动画；只在该 overlay 根上运行一次。
    ExitFinished(Box<dyn FnMut(&mut ExitFinishedEvent) -> HandlerOutcome>),
}
