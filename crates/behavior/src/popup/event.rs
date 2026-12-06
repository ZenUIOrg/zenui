//! popup 事件、关闭原因与观察到的状态变化。

use crate::kernel::ChangeReason;

use super::config::PopupId;

/// 弹层栈内部的关闭分类。
///
/// 这是输入侧与收敛机制的类型：它决定提案优先级、焦点恢复与生命周期
/// 失效记忆，并作为 [`PopupEvent::RequestDismiss`] 的载荷。**它不是公开的
/// 关闭原因**——公开的关闭原因一律是 [`ChangeReason`]，见
/// [`PopupChange::Closed`] 与 [`PopupChange::DismissRequested`]。
///
/// 原因互斥：一次关闭只记录一个值。受控模式下多个关闭提案按
/// [`DismissReason::priority`] 收敛，最终同步关闭时报告最强的一个；非受控
/// 模式下先到的事件提交关闭，之后的关闭原因不再改写已经记录的值。
#[non_exhaustive]
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum DismissReason {
    /// 指针按在 overlay 之外（backdrop、dismiss layer 或页面）。
    OutsidePress,
    /// Escape。
    Escape,
    /// 焦点移出了该项的 overlay 子树。
    FocusLost,
    /// 指针离开了悬停锚点。
    ///
    /// 弹层栈自身不会产生该原因；tooltip 与 hover card 的悬停生命周期经
    /// [`PopupEvent::RequestDismiss`] 提交它。指针离开是用户输入，但弱于
    /// 外点：外点同时移动焦点，关闭原因仍应记录外点。
    PointerLeave,
    /// 锚点滚出 viewport；来自已提交场景的 `anchor_visible() == false`。
    AnchorHidden,
    /// 锚点身份失效：关系不再发布或目标元素已卸载。
    AnchorLost,
    /// 窗口隐藏。
    WindowHidden,
    /// 窗口关闭。
    WindowClosed,
    /// trigger 卸载。
    TriggerUnmounted,
    /// 父层关闭：子项随父项一起关闭，不是被这次输入直接关掉的。
    ParentClose,
    /// 显式关闭：程序化请求或受控 `open` 提交为 `false` 且没有更强的提案。
    Explicit,
    /// 自动消失：toast 队列的计时器到期。
    ///
    /// 弹层栈自身不会产生该原因；它与 toast 共享同一关闭词表与单次 `Close`
    /// 语义，但不参与弹层受控模式的提案收敛。
    Timeout,
    /// 可见名额驱逐：toast 队列用更强的新条目替换最弱的可见项。
    ///
    /// 弹层栈自身不会产生该原因；它不参与受控模式的提案收敛。
    Overflow,
}

impl From<DismissReason> for ChangeReason {
    /// 弹层内部分类到共享 change 词表的全映射。
    ///
    /// `Explicit` 是没有更强提案时的默认关闭，对应程序化请求；
    /// 指针离开锚点对应 hover 生命周期；其余一一对应。
    ///
    /// 栈在有更具体的原因时直接使用它（例如
    /// [`PopupEvent::RequestClose`] 携带的 `ClosePress`），本映射只服务于
    /// [`PopupEvent::RequestDismiss`] 与没有提案时的回退。
    fn from(reason: DismissReason) -> Self {
        match reason {
            DismissReason::OutsidePress => Self::OutsidePress,
            DismissReason::Escape => Self::EscapeKey,
            DismissReason::FocusLost => Self::FocusOut,
            DismissReason::PointerLeave => Self::TriggerHover,
            DismissReason::AnchorHidden => Self::AnchorHidden,
            DismissReason::AnchorLost => Self::AnchorLost,
            DismissReason::WindowHidden => Self::WindowHidden,
            DismissReason::WindowClosed => Self::WindowClosed,
            DismissReason::TriggerUnmounted => Self::TriggerUnmounted,
            DismissReason::ParentClose => Self::ParentClose,
            DismissReason::Explicit => Self::Imperative,
            DismissReason::Timeout => Self::Timeout,
            DismissReason::Overflow => Self::Overflow,
        }
    }
}

impl DismissReason {
    /// 原因优先级；数值越大越强。
    ///
    /// 受控模式下同一项可能收到多个提案，模型保留最强的一个并在最终关闭时
    /// 报告它。结构性与几何原因强于用户输入，用户输入强于焦点离开这类副
    /// 产物：外点会移动焦点，关闭原因仍应是外点。指针离开锚点弱于外点但强于
    /// 焦点离开。`Timeout`/`Overflow` 只由 toast 队列产生，在弹层受控收敛中
    /// 没有提案可竞争，取值 0。数值不承诺跨版本稳定。
    pub const fn priority(self) -> u8 {
        match self {
            Self::Explicit => 10,
            Self::TriggerUnmounted => 9,
            Self::ParentClose => 8,
            Self::WindowClosed => 8,
            Self::WindowHidden => 7,
            Self::AnchorLost => 6,
            Self::AnchorHidden => 5,
            Self::Escape => 4,
            Self::OutsidePress => 3,
            Self::PointerLeave => 2,
            Self::FocusLost => 1,
            Self::Timeout | Self::Overflow => 0,
        }
    }

    /// 关闭原因是否触发 `FocusRestore::Trigger`。
    ///
    /// 只有 Escape 与显式关闭恢复：外点、指针离开与焦点离开已经让焦点有了
    /// 新的归属，锚点、窗口与 trigger 原因下恢复目标不可达或已被清除。
    pub(crate) const fn restores_focus(self) -> bool {
        matches!(self, Self::Explicit | Self::Escape)
    }
}

/// popup 栈的输入事件。
///
/// 除 `Escape`、外点、焦点变化与窗口事件外，事件都携带 [`PopupId`]；未知
/// 或已注销的标识是 stale，事件被忽略且不产生命令或变化。
#[non_exhaustive]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PopupEvent {
    /// 用户意图打开（trigger 激活）。受控模式下只产生打开提案。
    RequestOpen {
        /// 目标项。
        id: PopupId,
        /// 这次打开的原因；行为不知道是 trigger 按下、悬停还是焦点到达。
        reason: ChangeReason,
    },
    /// 显式关闭请求；弹层原因记为 [`DismissReason::Explicit`]。
    RequestClose {
        /// 目标项。
        id: PopupId,
        /// 这次关闭的原因：Close 部件按下、程序化请求或控制器调用。
        reason: ChangeReason,
    },
    /// 行为拥有的关闭请求，携带明确的关闭原因。
    ///
    /// tooltip 的指针离开用 [`DismissReason::PointerLeave`] 走这条路径；它
    /// 与 [`PopupEvent::RequestClose`] 共享阶段、ownership 与单次 `Close`
    /// 语义，只是不改写原因。受控模式下它与其他用户原因一样只提案，并按
    /// [`DismissReason::priority`] 收敛。`Timeout`/`Overflow` 只属于 toast
    /// 队列，弹层栈不产生它们，但不会拒绝携带它们的请求。
    RequestDismiss {
        /// 目标项。
        id: PopupId,
        /// 关闭原因。
        reason: DismissReason,
    },
    /// 父级同步最终的打开值。
    ///
    /// 这是显式权威值：不受所有权、禁用或已有提案影响；仍然要求父项已经
    /// 打开，锚点已被最新事实判为不可见时也拒绝打开。显式值可以解除生命
    /// 周期关闭记录的“旧期望已失效”记忆，因为它是父级的新权威提交。
    SetOpen {
        /// 目标项。
        id: PopupId,
        /// 最终的打开值。
        open: bool,
        /// 这次同步的原因；没有先前的提案时它就是这次变化的原因。
        reason: ChangeReason,
    },
    /// 记录一次新的显式打开意图，不立即打开。
    ///
    /// 适配器在受控提案之前用它标记失效后的重开资格；随后同步的最终值
    /// （即使仍是 `true`）才决定是否真正打开。它不是用户可见的变化，没有
    /// 命令或回调。
    NoteOpenIntent {
        /// 目标项。
        id: PopupId,
    },
    /// 适配器同步观察到的受控来源值（被动）。
    ///
    /// 与 [`PopupEvent::SetOpen`] 的区别在生命周期强制关闭之后：被动同步的
    /// `true` 不能让旧期望复活。只有观察到交付过的 `false` 之后再看到
    /// `true`，或先有新的显式打开意图，才允许重新打开。受控来源未发生变化
    /// 时的 `true`（同值 Memo 重算、父级保持旧值）是无操作。
    SyncOpen {
        /// 目标项。
        id: PopupId,
        /// 观察到的期望值。
        open: bool,
        /// 这次同步的原因；没有先前的提案时它就是这次变化的原因。
        reason: ChangeReason,
    },
    /// 同步禁用状态；只影响之后的 `RequestOpen`，不关闭已经打开的项。
    SetDisabled {
        /// 目标项。
        id: PopupId,
        /// 是否禁用。
        disabled: bool,
    },
    /// 同步模态标记；影响之后的外点屏障顺序。
    SetModal {
        /// 目标项。
        id: PopupId,
        /// 是否模态。
        modal: bool,
    },
    /// Escape。
    ///
    /// 只作用于打开顺序最上层的项；该项禁用 Escape 关闭时事件被消费，
    /// 不会穿透到更下层。没有打开的项时是静默无操作。
    Escape,
    /// 指针按在 overlay 之外。
    ///
    /// `hit` 是命中点所在的最内层打开项（页面或 backdrop 为 `None`）。
    /// 模型从最上层向下关闭可外点关闭的项，遇到 `hit` 停止；模态项无论
    /// 是否允许 backdrop 关闭都形成屏障，屏障以下不再关闭。
    OutsidePress {
        /// 命中点所在的最内层打开项；没有命中任何 overlay 时为 `None`。
        hit: Option<PopupId>,
    },
    /// 焦点移动。
    ///
    /// `to` 是焦点新位置所在的最内层打开项；焦点落到页面时为 `None`。
    /// 对每个允许焦点离开关闭的项：`to` 在它的子树内则保持，否则关闭。
    FocusChanged {
        /// 焦点新位置所在的最内层打开项。
        to: Option<PopupId>,
    },
    /// 已提交场景报告锚点可见性。
    ///
    /// 适配器只读取 `ResolvedPlacement::anchor_visible()`，不在行为层重新
    /// 计算几何。可见性恢复为 `true` 不重新打开已经关闭的项。
    AnchorVisibility {
        /// 目标项。
        id: PopupId,
        /// 锚点是否与 viewport 相交。
        visible: bool,
    },
    /// 锚点身份失效：关系不再发布或目标元素已卸载。
    ///
    /// 无条件关闭（包括受控项），不等待父级同步。
    AnchorLost {
        /// 目标项。
        id: PopupId,
    },
    /// trigger 卸载。
    ///
    /// 清除模型保存的 trigger 身份；按照配置无条件关闭打开项，之后的焦点
    /// 恢复没有目标可用，不会向复用槽位的新元素发命令。
    TriggerUnmounted {
        /// 目标项。
        id: PopupId,
    },
    /// 父层关闭；无条件关闭目标项（包括受控项），不恢复焦点。
    ///
    /// 父项消失后子项不再有可用的父层；子项的原因是「父层关闭」，不是
    /// 父项那次输入的原因。
    ParentClose {
        /// 目标项。
        id: PopupId,
    },
    /// 进入动画完成；`Opening` → `Open`。其他阶段忽略。
    EnterFinished {
        /// 目标项。
        id: PopupId,
    },
    /// 退出动画完成；`Closing` → `Closed`。其他阶段忽略。
    ExitFinished {
        /// 目标项。
        id: PopupId,
    },
    /// 窗口隐藏；按逐项策略关闭，受控项也被关闭。
    WindowHidden,
    /// 窗口关闭；关闭全部打开项并结束仍在退出的项。
    WindowClosed,
}

/// 一次 `apply` 观察到的状态变化。
///
/// 变化按发生顺序排列；关闭子项时子项的变化先于父项。适配器用
/// `Closed { reason }` 驱动 `on_close` 回调、`DismissRequested` 请求父级
/// 关闭受控项、`OpenRequested` 请求父级打开受控项。
///
/// 两个关闭变化的原因都是 [`ChangeReason`]：公开的关闭原因只有一套词表，
/// [`DismissReason`] 只在栈内部用于提案收敛。
#[non_exhaustive]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PopupChange {
    /// 打开已提交；命令中已有一次 `Open`。
    Opened {
        /// 目标项。
        id: PopupId,
    },
    /// 关闭已提交；命令中已有一次 `Close`。
    ///
    /// 声明退出动画时本变化在进入 `Closing` 时发出，`ExitFinished` 之后
    /// 阶段才变成 `Closed`，不会重复发出。
    Closed {
        /// 目标项。
        id: PopupId,
        /// 唯一关闭原因；与同一次 `Close` 命令携带的原因相同。
        reason: ChangeReason,
    },
    /// 受控项请求打开；父级应把 `open` 置为 `true` 并调用 `SetOpen`。
    OpenRequested {
        /// 目标项。
        id: PopupId,
    },
    /// 受控项请求关闭；父级应把 `open` 置为 `false` 并调用 `SetOpen`。
    DismissRequested {
        /// 目标项。
        id: PopupId,
        /// 当前最强提案的公开原因；后续更强提案会再发一条。
        reason: ChangeReason,
    },
}
