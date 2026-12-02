//! tooltip / hover card 事件与计时器。

use std::time::Duration;

/// tooltip 行为的一次输入事件。
///
/// 时间只经事件载荷进入行为：指针与焦点事件携带适配器从注入时钟读取的
/// `now`，与 `BehaviorHost` 的读数保持同一来源；延迟本身是相对计时器，
/// 过渡不比较事件时间。锚点可见性来自已提交场景的
/// `ResolvedPlacement::anchor_visible()`，行为不重新计算几何。
///
/// 未打开、定时器已取消或不适用的输入是静默无操作，不产生命令或状态变化。
#[non_exhaustive]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TooltipEvent {
    /// 指针进入锚点；安排打开延迟。
    PointerEnterAnchor {
        /// 事件发生时的注入时钟读数。
        now: Duration,
    },
    /// 指针离开锚点；取消待打开，或安排关闭宽限。
    PointerLeaveAnchor {
        /// 事件发生时的注入时钟读数。
        now: Duration,
    },
    /// 锚点获得焦点；按配置安排打开延迟。
    FocusAnchor {
        /// 事件发生时的注入时钟读数。
        now: Duration,
    },
    /// 锚点失去焦点；没有指针或内容焦点保持时安排关闭。
    BlurAnchor {
        /// 事件发生时的注入时钟读数。
        now: Duration,
    },
    /// 指针进入交互内容；取消待关闭。纯 tooltip 忽略本事件。
    PointerEnterContent {
        /// 事件发生时的注入时钟读数。
        now: Duration,
    },
    /// 指针离开交互内容；没有其它保持来源时安排关闭。
    PointerLeaveContent {
        /// 事件发生时的注入时钟读数。
        now: Duration,
    },
    /// 焦点进入交互内容；取消待关闭。纯 tooltip 忽略本事件。
    FocusContent {
        /// 事件发生时的注入时钟读数。
        now: Duration,
    },
    /// 焦点离开交互内容；没有其它保持来源时安排关闭。
    BlurContent {
        /// 事件发生时的注入时钟读数。
        now: Duration,
    },
    /// Escape。
    ///
    /// 已打开时经 popup 栈的 Escape 语义关闭，继承其 topmost 与策略规则；
    /// 只有待打开延迟时取消打开。
    Escape,
    /// 指针按在 tooltip 内容之内或之外。
    ///
    /// 适配器把已提交场景的命中映射成布尔值：命中内容为 `true`，页面或
    /// 其它 overlay 为 `false`。行为把它翻译成 popup 的 `OutsidePress`，
    /// 因此外点策略、原因与优先级仍由栈拥有。交互内容内的按下同时取消
    /// 待关闭并把指针视为停在内容内。
    OutsidePress {
        /// 命中点是否落在 tooltip 内容子树内。
        hit_inside: bool,
    },
    /// 已提交场景报告锚点可见性。
    ///
    /// `false` 取消待打开的延迟并按 popup 策略关闭；`true` 不重新打开已经
    /// 关闭的浮层。
    AnchorVisibility {
        /// 锚点是否与 viewport 相交。
        visible: bool,
    },
    /// 锚点身份失效：关系不再发布或目标元素已卸载。
    AnchorLost,
    /// 锚点卸载；清除 popup 保存的 trigger 身份。
    TriggerUnmounted,
    /// 进入动画完成；`Opening` → `Open`。
    EnterFinished,
    /// 退出动画完成；`Closing` → `Closed`。
    ExitFinished,
    /// 同步禁用状态；禁用会取消待打开并关闭已打开的浮层。
    SetDisabled {
        /// 是否禁用。
        disabled: bool,
    },
    /// 窗口隐藏；取消计时器并按 popup 策略关闭。
    WindowHidden,
    /// 窗口关闭；取消计时器并关闭。
    WindowClosed,
    /// 打开延迟计时器到期；由行为在安排时构造。
    OpenDelayElapsed,
    /// 关闭宽限计时器到期；由行为在安排时构造。
    CloseDelayElapsed,
}
