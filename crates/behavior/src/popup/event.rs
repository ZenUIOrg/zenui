//! popup 事件、关闭原因与观察到的状态变化。

use crate::kernel::ChangeReason;

use super::config::PopupId;

/// 关闭原因的收敛优先级；数值越大越强。
///
/// 受控模式下同一项可能收到多个关闭提案，栈保留最强的一个并在最终关闭时
/// 报告它。结构性与几何原因强于用户输入，用户输入强于焦点离开这类副产物：
/// 外点会移动焦点，关闭原因仍应是外点。指针离开锚点弱于外点但强于焦点
/// 离开。数值不承诺跨版本稳定。
///
/// 没有单独列出的原因按显式关闭处理：它们要么是控制器调用，要么这次输入
/// 本身就是关闭的决定。
pub(crate) const fn close_priority(reason: ChangeReason) -> u8 {
    match reason {
        ChangeReason::ClosePress | ChangeReason::Imperative => 10,
        ChangeReason::TriggerUnmounted => 9,
        ChangeReason::ParentClose | ChangeReason::WindowClosed => 8,
        ChangeReason::WindowHidden => 7,
        ChangeReason::AnchorLost => 6,
        ChangeReason::AnchorHidden => 5,
        ChangeReason::EscapeKey | ChangeReason::Back | ChangeReason::Swipe => 4,
        ChangeReason::OutsidePress | ChangeReason::TriggerRelease => 3,
        ChangeReason::TriggerHover => 2,
        ChangeReason::FocusOut | ChangeReason::WindowBlur => 1,
        ChangeReason::Timeout | ChangeReason::Overflow => 0,
        _ => 10,
    }
}

/// 关闭原因是否触发 `FocusRestore::Trigger`。
///
/// 焦点已经有新归属的原因不恢复：外点、层外释放、指针离开、焦点离开与窗口失焦
/// 已经移动或放开了交互归属，锚点、窗口与 trigger 原因下恢复目标不可达或已被
/// 清除，级联关闭由父层接管焦点，自动消失与驱逐没有可恢复的交互。`Back` 与
/// `Swipe` 与 Escape 同级：它们是用户有意做出的关闭，焦点还给 trigger。
pub(crate) const fn close_restores_focus(reason: ChangeReason) -> bool {
    !matches!(
        reason,
        ChangeReason::OutsidePress
            | ChangeReason::TriggerRelease
            | ChangeReason::TriggerHover
            | ChangeReason::FocusOut
            | ChangeReason::WindowBlur
            | ChangeReason::AnchorHidden
            | ChangeReason::AnchorLost
            | ChangeReason::WindowHidden
            | ChangeReason::WindowClosed
            | ChangeReason::TriggerUnmounted
            | ChangeReason::ParentClose
            | ChangeReason::Timeout
            | ChangeReason::Overflow
    )
}

/// 强制关闭的支撑性原因；受控项因此记录旧期望失效。
pub(crate) const fn close_is_lifecycle(reason: ChangeReason) -> bool {
    matches!(
        reason,
        ChangeReason::TriggerUnmounted
            | ChangeReason::WindowClosed
            | ChangeReason::WindowHidden
            | ChangeReason::AnchorLost
            | ChangeReason::AnchorHidden
            | ChangeReason::ParentClose
    )
}

#[cfg(test)]
mod policy_tests {
    use super::*;

    /// 文档承诺的强弱顺序；相邻两项必须严格递增。`ParentClose` 与
    /// `WindowClosed` 同级，不在这条严格序列里。
    const ORDERED: [ChangeReason; 10] = [
        ChangeReason::FocusOut,
        ChangeReason::TriggerHover,
        ChangeReason::OutsidePress,
        ChangeReason::EscapeKey,
        ChangeReason::AnchorHidden,
        ChangeReason::AnchorLost,
        ChangeReason::WindowHidden,
        ChangeReason::WindowClosed,
        ChangeReason::TriggerUnmounted,
        ChangeReason::ClosePress,
    ];

    /// 同级的原因；它们在收敛时互不覆盖。
    #[test]
    fn the_documented_ties_hold() {
        assert_eq!(
            close_priority(ChangeReason::WindowBlur),
            close_priority(ChangeReason::FocusOut),
            "window blur is a focus side effect"
        );
        for reason in [ChangeReason::Back, ChangeReason::Swipe] {
            assert_eq!(
                close_priority(reason),
                close_priority(ChangeReason::EscapeKey),
                "{reason:?} is a purposeful dismissal"
            );
        }
        assert_eq!(
            close_priority(ChangeReason::TriggerRelease),
            close_priority(ChangeReason::OutsidePress),
            "press-and-hold release outside the popup shares outside-press tier"
        );
        assert_eq!(
            close_priority(ChangeReason::ParentClose),
            close_priority(ChangeReason::WindowClosed)
        );
    }

    #[test]
    fn the_documented_priority_order_is_strictly_increasing() {
        for pair in ORDERED.windows(2) {
            assert!(
                close_priority(pair[1]) > close_priority(pair[0]),
                "{:?} must outrank {:?}",
                pair[1],
                pair[0]
            );
        }
    }

    #[test]
    fn only_reasons_with_a_new_focus_owner_skip_the_restore() {
        assert!(close_restores_focus(ChangeReason::ClosePress));
        assert!(close_restores_focus(ChangeReason::Imperative));
        assert!(close_restores_focus(ChangeReason::EscapeKey));
        assert!(close_restores_focus(ChangeReason::Back));
        assert!(close_restores_focus(ChangeReason::Swipe));
        assert!(!close_restores_focus(ChangeReason::OutsidePress));
        assert!(!close_restores_focus(ChangeReason::TriggerRelease));
        assert!(!close_restores_focus(ChangeReason::WindowBlur));
        assert!(!close_restores_focus(ChangeReason::ParentClose));
        assert!(!close_restores_focus(ChangeReason::Timeout));
    }

    /// 参考实现的 dismissal 集合是 `escape-key`、`outside-press`、`focus-out`、
    /// `window-blur`、`back`、`swipe`；它们都不是显式关闭，也不该把焦点还给
    /// trigger——`escape-key`、`back` 与 `swipe` 除外，它们是用户有意做出的关闭。
    #[test]
    fn no_dismissal_reason_falls_into_the_explicit_catch_all() {
        for reason in ChangeReason::ALL {
            if !reason.is_dismissal() {
                continue;
            }
            assert!(
                close_priority(reason) < 10,
                "{reason:?} is a dismissal and must not take explicit priority"
            );
            assert_eq!(
                close_restores_focus(reason),
                matches!(
                    reason,
                    ChangeReason::EscapeKey | ChangeReason::Back | ChangeReason::Swipe
                ),
                "{reason:?}"
            );
        }
    }

    #[test]
    fn lifecycle_reasons_are_exactly_the_forced_ones() {
        for reason in ChangeReason::ALL {
            assert_eq!(
                close_is_lifecycle(reason),
                matches!(
                    reason,
                    ChangeReason::AnchorHidden
                        | ChangeReason::AnchorLost
                        | ChangeReason::WindowHidden
                        | ChangeReason::WindowClosed
                        | ChangeReason::ParentClose
                        | ChangeReason::TriggerUnmounted
                ),
                "{reason:?}"
            );
        }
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
    /// 关闭请求；收敛按提交的原因进行，没有更强的提案时由它自己决定。
    RequestClose {
        /// 目标项。
        id: PopupId,
        /// 这次关闭的原因：Close 部件按下、程序化请求或控制器调用。
        reason: ChangeReason,
    },
    /// 由行为或组件适配器提交的带显式原因关闭请求。
    ///
    /// tooltip 的指针离开用 [`ChangeReason::TriggerHover`]、按住打开菜单在层外
    /// 释放指针用 [`ChangeReason::TriggerRelease`] 走这条路径；它与
    /// [`PopupEvent::RequestClose`] 共享阶段、ownership 与单次 `Close` 语义。
    /// 非 dismissal 原因（例如 `TriggerHover`、`TriggerRelease`）不受
    /// `dismissible` 与外点拒绝策略拦截，受控模式下仍只产生提案并按收敛优先级
    /// 裁决。`Timeout`/`Overflow` 只属于 toast 队列，弹层栈不产生它们，但不会
    /// 拒绝携带它们的请求。
    RequestDismiss {
        /// 目标项。
        id: PopupId,
        /// 关闭原因；与公开的关闭原因同一套词表。
        reason: ChangeReason,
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
    /// 同步模态标记；影响之后的外点屏障顺序，未显式覆盖 `blocking` 时也
    /// 同步阻塞行为。
    SetModal {
        /// 目标项。
        id: PopupId,
        /// 是否模态。
        modal: bool,
    },
    /// 同步用户关闭总门（`dismissible`）；`false` 时拒绝用户关闭并按原因决定
    /// 是否发出 [`PopupChange::DismissAttempted`]。
    SetDismissible {
        /// 目标项。
        id: PopupId,
        /// 是否允许用户关闭。
        dismissible: bool,
    },
    /// 同步是否阻塞更低层序的快捷键；`None` 恢复为跟随 `modal`。
    SetBlocking {
        /// 目标项。
        id: PopupId,
        /// 阻塞覆盖值。
        blocking: Option<bool>,
    },
    /// Escape。
    ///
    /// 只作用于打开顺序最上层的项；该项拒绝 Escape 时事件被消费，不会穿透到
    /// 更下层，并按策略决定是否发出 [`PopupChange::DismissAttempted`]。没有
    /// 打开的项时是静默无操作。
    Escape,
    /// 系统返回手势。
    ///
    /// 只作用于打开顺序最上层的项；规则与 [`PopupEvent::Escape`] 对称。
    Back,
    /// 对指定层的滑动关闭手势（例如抽屉或边缘面板的拖曳关闭）。
    Swipe {
        /// 目标项。
        id: PopupId,
    },
    /// 指针按在 overlay 之外。
    ///
    /// `hit` 是命中点所在的最内层打开项或持久层（页面或 backdrop 为 `None`）。
    /// 命中持久层（或其子层）时不关闭任何层；否则从最上层向下处理可外点关闭的
    /// 项，遇到包含 `hit` 的层停止；模态项无论是否允许外点关闭都形成屏障，
    /// 屏障以下不再关闭。
    OutsidePress {
        /// 命中点所在的最内层打开项或持久层；没有命中任何层时为 `None`。
        hit: Option<PopupId>,
    },
    /// 焦点移动。
    ///
    /// `to` 是焦点新位置所在的最内层打开项；焦点落到页面时为 `None`。
    /// 对每个允许焦点离开关闭的项：`to` 在它的子树内则保持，否则关闭。
    /// 被拒绝时始终静默，不发出 [`PopupChange::DismissAttempted`]。
    FocusChanged {
        /// 焦点新位置所在的最内层打开项。
        to: Option<PopupId>,
    },
    /// 窗口失去焦点（例如点击到另一个窗口）。
    ///
    /// 从最上层向下检查每个打开项的 `dismiss_on_window_blur` 与 `dismissible`
    /// 策略；被拒绝时始终静默，不发出 [`PopupChange::DismissAttempted`]。
    WindowBlur,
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
/// 关闭的收敛策略由 `close_priority` 从原因派生，栈内没有第二套词表。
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
        /// 当前最强提案的原因；后续更强提案会再发一条。
        reason: ChangeReason,
    },
    /// 一次有意的关闭尝试被 `dismissible` 或 `DismissRefusal::Attempt` 拒绝。
    ///
    /// 只在原因属于有意关闭尝试（`EscapeKey`、`OutsidePress`、`Back`、
    /// `Swipe`）时发出；`FocusOut` 与 `WindowBlur` 被拒绝时从不发出此变化。
    DismissAttempted {
        /// 拒绝该次尝试的项。
        id: PopupId,
        /// 被拒绝的关闭原因。
        reason: ChangeReason,
    },
}
