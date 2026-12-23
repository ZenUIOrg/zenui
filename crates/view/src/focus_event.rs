//! 焦点事件与来源词表（[`FocusCause`]、[`FocusOrigin`]、[`FocusEvent`]、[`BlurEvent`]）。

use zenui_presentation::NodeId;

use crate::event::EventFlow;
use crate::pointer::PointerType;

/// 焦点移动的来源：显式命令，或旧目标离开可见集合后的自动结算。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FocusCause {
    /// 显式焦点命令引起的移动。
    Command,
    /// 旧焦点目标离开可见集合后，由结构结算选择的接任目标。
    Settlement,
}

/// 触发本次焦点移动的输入来源。
///
/// 与 [`FocusCause`] 正交：`cause` 区分显式命令与结构结算，`origin` 区分
/// 焦点来自键盘遍历、指针按压、辅助技术还是程序化调用。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum FocusOrigin {
    /// 程序化焦点命令（如 `ElementRef::focus`、`focus_node`）或结构结算。
    #[default]
    Programmatic,
    /// 键盘焦点遍历（如 `Tab` / `Shift+Tab`、`focus_next` / `focus_previous`）。
    Keyboard,
    /// 指针按压落焦；携带宿主已知的指针种类（未知时为 `None`）。
    Pointer(Option<PointerType>),
    /// 辅助技术（如 UIA `SetFocus`）发起的焦点移动。
    Accessibility,
}

/// 焦点落到节点的 typed 载荷。
///
/// 结算只读取 [`HandlerOutcome`](crate::HandlerOutcome)：`Err`/panic 记入 turn 报告；
/// `consume`/`prevent_default` 完全不会生效，也不进入 turn outcome。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FocusEvent {
    target: NodeId,
    current_target: NodeId,
    related_target: Option<NodeId>,
    cause: FocusCause,
    origin: FocusOrigin,
    flow: EventFlow,
}

impl FocusEvent {
    #[doc(hidden)]
    pub const fn new(target: NodeId, cause: FocusCause) -> Self {
        Self::with_origin_and_related(target, cause, FocusOrigin::Programmatic, None)
    }

    #[doc(hidden)]
    pub const fn with_origin(target: NodeId, cause: FocusCause, origin: FocusOrigin) -> Self {
        Self::with_origin_and_related(target, cause, origin, None)
    }

    #[doc(hidden)]
    pub const fn with_origin_and_related(
        target: NodeId,
        cause: FocusCause,
        origin: FocusOrigin,
        related_target: Option<NodeId>,
    ) -> Self {
        Self {
            target,
            current_target: target,
            related_target,
            cause,
            origin,
            flow: EventFlow::NONE,
        }
    }

    /// 接收焦点的节点。
    pub const fn target(self) -> NodeId {
        self.target
    }

    /// 正在运行处理器的节点；`focus` 只在该节点运行，`focusin` 冒泡时沿祖先路径更新。
    pub const fn current_target(self) -> NodeId {
        self.current_target
    }

    /// 本次焦点转移中失去焦点的上一个节点；此前无焦点或已失效时为 `None`。
    pub const fn related_target(self) -> Option<NodeId> {
        self.related_target
    }

    #[doc(hidden)]
    pub fn set_current_target(&mut self, node: NodeId) {
        self.current_target = node;
    }

    /// 这次焦点移动的原因。
    pub const fn cause(self) -> FocusCause {
        self.cause
    }

    /// 触发这次焦点移动的输入来源（键盘、指针、辅助技术或程序化）。
    pub const fn origin(self) -> FocusOrigin {
        self.origin
    }

    /// 设置 flow 的消费位；焦点结算完全忽略 flow，因此不会阻止焦点移动
    /// 或改变 turn outcome。
    pub fn consume(&mut self) {
        self.flow.consume();
    }

    /// 设置 flow 的默认动作跳过位；焦点结算完全忽略它。
    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    /// 是否已消费；焦点结算忽略该值。
    pub const fn is_consumed(self) -> bool {
        self.flow.is_consumed()
    }

    /// 是否跳过默认动作；焦点结算不读取该值。
    pub const fn prevents_default(self) -> bool {
        self.flow.prevents_default()
    }
}

/// 焦点离开节点的 typed 载荷。
///
/// 与 [`FocusEvent`] 相同，结算只读取 [`HandlerOutcome`](crate::HandlerOutcome)；flow 完全不会
/// 生效，也不进入 turn outcome。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BlurEvent {
    target: NodeId,
    current_target: NodeId,
    related_target: Option<NodeId>,
    cause: FocusCause,
    origin: FocusOrigin,
    flow: EventFlow,
}

impl BlurEvent {
    #[doc(hidden)]
    pub const fn new(target: NodeId, cause: FocusCause) -> Self {
        Self::with_origin_and_related(target, cause, FocusOrigin::Programmatic, None)
    }

    #[doc(hidden)]
    pub const fn with_origin(target: NodeId, cause: FocusCause, origin: FocusOrigin) -> Self {
        Self::with_origin_and_related(target, cause, origin, None)
    }

    #[doc(hidden)]
    pub const fn with_origin_and_related(
        target: NodeId,
        cause: FocusCause,
        origin: FocusOrigin,
        related_target: Option<NodeId>,
    ) -> Self {
        Self {
            target,
            current_target: target,
            related_target,
            cause,
            origin,
            flow: EventFlow::NONE,
        }
    }

    /// 失去焦点的节点。
    pub const fn target(self) -> NodeId {
        self.target
    }

    /// 正在运行处理器的节点；`blur` 只在该节点运行，`focusout` 冒泡时沿祖先路径更新。
    pub const fn current_target(self) -> NodeId {
        self.current_target
    }

    /// 本次焦点转移中即将获得焦点的新节点；焦点清空时为 `None`。
    pub const fn related_target(self) -> Option<NodeId> {
        self.related_target
    }

    #[doc(hidden)]
    pub fn set_current_target(&mut self, node: NodeId) {
        self.current_target = node;
    }

    /// 这次焦点移动的原因。
    pub const fn cause(self) -> FocusCause {
        self.cause
    }

    /// 触发这次焦点移动的输入来源（键盘、指针、辅助技术或程序化）。
    pub const fn origin(self) -> FocusOrigin {
        self.origin
    }

    /// 设置 flow 的消费位；blur 结算忽略 flow，不改变焦点或 turn outcome。
    pub fn consume(&mut self) {
        self.flow.consume();
    }

    /// 设置默认动作跳过位；blur 结算忽略它。
    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    /// 是否已消费；blur 结算忽略该值。
    pub const fn is_consumed(self) -> bool {
        self.flow.is_consumed()
    }

    /// 是否跳过默认动作；blur 结算不读取该值。
    pub const fn prevents_default(self) -> bool {
        self.flow.prevents_default()
    }
}
