use std::fmt;

use zenui_presentation::NodeId;

use crate::pointer::PointerType;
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

/// 注册元素最近命中的 click 处理器；`consume` 停止后续捕获/冒泡与默认动作，
/// `prevent_default` 只跳过默认动作。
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

/// 注册捕获阶段 click 处理器；在从窗口根到命中节点的路径上运行，早于目标处理器。
pub fn on_click_capture<R>(mut handler: impl FnMut(&mut ClickEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::ClickCapture(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册冒泡阶段 click 处理器；在从命中节点父级到窗口根的路径上运行，晚于目标处理器。
pub fn on_click_bubble<R>(mut handler: impl FnMut(&mut ClickEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::ClickBubble(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册双击处理器；宿主报告 `click_count >= 2` 且常规 click 路由未停止时运行。
pub fn on_dblclick<R>(mut handler: impl FnMut(&mut ClickEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::DblClick(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册元素最近命中的 contextmenu 处理器；`consume` 停止后续捕获/冒泡与
/// 宿主默认，`prevent_default` 只跳过宿主默认。
pub fn on_contextmenu<R>(mut handler: impl FnMut(&mut ContextMenuEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::ContextMenu(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册捕获阶段 contextmenu 处理器；在从窗口根到命中节点的路径上运行，
/// 早于目标处理器。
pub fn on_contextmenu_capture<R>(
    mut handler: impl FnMut(&mut ContextMenuEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::ContextMenuCapture(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册冒泡阶段 contextmenu 处理器；在从命中节点父级到窗口根的路径上运行，
/// 晚于目标处理器。
pub fn on_contextmenu_bubble<R>(
    mut handler: impl FnMut(&mut ContextMenuEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::ContextMenuBubble(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册 text-input 编辑处理器；`value` 是编辑后的完整文本，caret/selection 移动不派发。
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

/// 注册布尔控件 change 处理器；`proposed` 是尚未应用的切换值。
pub fn on_change<R>(mut handler: impl FnMut(&mut ChangeEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Change(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册 form 提交处理器；按钮点击或输入框 Enter 触发。`consume` 与
/// `prevent_default` 只进入本 turn 的 outcome，submit 没有后续默认动作。
pub fn on_submit<R>(mut handler: impl FnMut(&mut SubmitEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Submit(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册 form 重置处理器；`type="reset"` 按钮激活或显式派发触发。
pub fn on_reset<R>(mut handler: impl FnMut(&mut ResetEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Reset(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册节点 keyup 处理器；按 closest-wins 运行。
pub fn on_keyup<R>(mut handler: impl FnMut(&mut KeyEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::KeyUp(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册捕获阶段 keyup 处理器。
pub fn on_keyup_capture<R>(mut handler: impl FnMut(&mut KeyEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::KeyUpCapture(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册冒泡阶段 keyup 处理器。
pub fn on_keyup_bubble<R>(mut handler: impl FnMut(&mut KeyEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::KeyUpBubble(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册冒泡焦点进入处理器（`on:focusin`）。
pub fn on_focusin<R>(mut handler: impl FnMut(&mut FocusEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::FocusIn(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册冒泡焦点离开处理器（`on:focusout`）。
pub fn on_focusout<R>(mut handler: impl FnMut(&mut BlurEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::FocusOut(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册文本编辑应用前的可取消处理器（`on:beforeinput`）。
pub fn on_beforeinput<R>(mut handler: impl FnMut(&mut BeforeInputEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::BeforeInput(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册剪贴板复制处理器（`on:copy`）。
pub fn on_copy<R>(mut handler: impl FnMut(&mut ClipboardEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Copy(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册剪贴板粘贴处理器（`on:paste`）。
pub fn on_paste<R>(mut handler: impl FnMut(&mut ClipboardEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Paste(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册剪贴板剪切处理器（`on:cut`）。
pub fn on_cut<R>(mut handler: impl FnMut(&mut ClipboardEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Cut(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册文本选区/光标变化处理器（`on:selectionchange`）。
pub fn on_selectionchange<R>(
    mut handler: impl FnMut(&mut SelectionChangeEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::SelectionChange(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册滚动事件处理器（`on:scroll`）。
pub fn on_scroll<R>(mut handler: impl FnMut(&mut ScrollEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Scroll(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册滚动结束事件处理器（`on:scrollend`）。
pub fn on_scrollend<R>(mut handler: impl FnMut(&mut ScrollEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::ScrollEnd(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册元素布局尺寸变化处理器（`on:resize`）。
pub fn on_resize<R>(mut handler: impl FnMut(&mut ResizeEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Resize(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册节点 keydown 处理器；从派发目标节点向窗口根按 closest-wins 只运行
/// 一个节点处理器。
pub fn on_keydown<R>(mut handler: impl FnMut(&mut KeyEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::KeyDown(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册捕获阶段 keydown 处理器；在窗口根到派发目标节点的路径上运行，早于
/// closest-wins 的节点处理器。
pub fn on_keydown_capture<R>(mut handler: impl FnMut(&mut KeyEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::KeyDownCapture(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册冒泡阶段 keydown 处理器；在派发目标节点父级到窗口根的路径上运行，
/// 晚于节点处理器。
pub fn on_keydown_bubble<R>(mut handler: impl FnMut(&mut KeyEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::KeyDownBubble(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册焦点处理器；焦点结算只读取 [`HandlerOutcome`]，
/// `consume`/`prevent_default` 完全不会生效。
pub fn on_focus<R>(mut handler: impl FnMut(&mut FocusEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Focus(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册失焦处理器；结算只读取 [`HandlerOutcome`]，flow 完全不会生效。
pub fn on_blur<R>(mut handler: impl FnMut(&mut BlurEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::Blur(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册组合开始处理器；`text` 是空 preedit。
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

/// 注册组合更新处理器；`text` 是新的 preedit 全文。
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

/// 注册组合确认处理器；本地文本提交已应用，`text` 是最终候选文本。
pub fn on_composition_end<R>(mut handler: impl FnMut(&mut CompositionEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::CompositionEnd(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册组合取消处理器；编辑器已恢复组合前的位置，`text` 是被丢弃的 preedit。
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

/// 注册已提交场景的锚点可见性处理器。
///
/// 槽位只允许位于声明了元素 `anchor` 关系的锚定 `overlay` 根；该根在关闭
/// 或等待打开时仍须挂载。事实不冒泡，也不能被 `consume` 或
/// `prevent_default` 撤销；处理器结果只进入 turn 报告。
pub fn on_anchor_visibility<R>(
    mut handler: impl FnMut(&mut AnchorVisibilityEvent) -> R + 'static,
) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::AnchorVisibility(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册已绑定锚点关系失效的处理器；位置约束与
/// [`on_anchor_visibility`] 相同。
pub fn on_anchor_lost<R>(mut handler: impl FnMut(&mut AnchorLostEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::AnchorLost(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册 runtime 窗口隐藏处理器。
///
/// 可挂在任意 intrinsic 元素上；元素必须在窗口隐藏/关闭期间仍然挂载，
/// 例如稳定的触发器、lane 容器或窗口框架。事实不经过隐藏/禁用/惰性输入门。
pub fn on_window_hidden<R>(mut handler: impl FnMut(&mut WindowHiddenEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::WindowHidden(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册 runtime 窗口最终关闭处理器。
///
/// 交付发生在关闭决定生效之后、节点与 owner 释放之前；关闭请求与
/// `Pending`/`Deny` 不产生这个事实。
pub fn on_window_closed<R>(mut handler: impl FnMut(&mut WindowClosedEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::WindowClosed(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册 overlay 进入动画完成处理器。
///
/// 只允许挂在 intrinsics `overlay` 根上；场景在该根的进入动画完成（或没有
/// 动画、直接呈现最终状态）的构建中交付一次。事实不冒泡，也不改变命中或
/// 布局。
pub fn on_enter_finished<R>(mut handler: impl FnMut(&mut EnterFinishedEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::EnterFinished(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册 overlay 退出动画完成处理器；位置约束与 [`on_enter_finished`] 相同。
///
/// 退出完成的 overlay 子树已经从快照移除；事实在该根的最后一次场景构建
/// 交付一次，之后再无该根的场景记录。
pub fn on_exit_finished<R>(mut handler: impl FnMut(&mut ExitFinishedEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    Attr::Event(Event::ExitFinished(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

macro_rules! chain_events {
    ($first:expr, $second:expr; flow: [$($flow_variant:ident),+ $(,)?]; fact: [$($fact_variant:ident),+ $(,)?]) => {
        match ($first, $second) {
            $(
                (Event::$flow_variant(mut first), Event::$flow_variant(mut second)) => {
                    Ok(Event::$flow_variant(Box::new(move |event| {
                        let outcome = first(event);
                        if outcome.is_err() {
                            return outcome;
                        }
                        if event.is_consumed() || event.prevents_default() {
                            return outcome;
                        }
                        let later = second(event);
                        if later.is_err() { later } else { outcome }
                    })))
                }
            )+
            $(
                (Event::$fact_variant(mut first), Event::$fact_variant(mut second)) => {
                    Ok(Event::$fact_variant(Box::new(move |event| {
                        let outcome = first(event);
                        if outcome.is_err() {
                            return outcome;
                        }
                        let later = second(event);
                        if later.is_err() { later } else { outcome }
                    })))
                }
            )+
            (first, second) => Err((first, second)),
        }
    };
}
/// 把两个同种事件合并成一个处理器。
///
/// 合并后的处理器先运行 `first`（调用方处理器）：
/// - 若 `first` 返回错误，停止；
/// - 若为携带 [`EventFlow`] 的交互事件且 `first` 调用了 `consume()` 或 `prevent_default()`，
///   停止运行 `second`（部件默认行为处理器），使调用方可以显式拦截部件默认行为；
/// - 否则继续运行 `second`，任一错误优先返回。
///
/// 种类不同返回 `Err((first, second))`，调用方据此判断两个事件是否冲突。
pub fn chain_events(first: Event, second: Event) -> Result<Event, (Event, Event)> {
    chain_events!(
        first, second;
        flow: [
            Click, ClickCapture, ClickBubble, DblClick, ContextMenu, ContextMenuCapture,
            ContextMenuBubble, Input, Change, Submit, Reset, KeyDown, KeyDownCapture,
            KeyDownBubble, KeyUp, KeyUpCapture, KeyUpBubble, Focus, Blur, FocusIn, FocusOut,
            CompositionStart, CompositionUpdate, CompositionEnd, CompositionCancel, BeforeInput,
            Copy, Paste, Cut, SelectionChange, Scroll, ScrollEnd, Resize, PointerDown,
            PointerDownCapture, PointerDownBubble, PointerMove, PointerMoveCapture,
            PointerMoveBubble, PointerUp, PointerUpCapture, PointerUpBubble, PointerCancel,
            PointerCancelCapture, PointerCancelBubble, PointerEnter, PointerLeave,
            LostPointerCapture, GestureTap, GestureLongPress, GesturePanStart, GesturePanMove,
            GesturePanEnd, GesturePanCancel, GesturePinchStart, GesturePinchMove, GesturePinchEnd,
            GesturePinchCancel, Wheel, WheelCapture, WheelBubble,
        ];
        fact: [
            AnchorVisibility, AnchorLost, WindowHidden, WindowClosed, EnterFinished, ExitFinished,
        ]
    )
}
