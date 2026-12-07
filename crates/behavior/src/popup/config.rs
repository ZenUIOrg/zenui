//! popup 标识、所有权、焦点恢复与逐项策略。

/// 一个已注册 popup 的稳定标识。
///
/// 标识由 [`PopupStack::register`](super::PopupStack::register) 单调分配，
/// 永不复用。注销之后旧标识是 stale：携带它的所有事件被忽略，不会命中之后
/// 注册的新项。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct PopupId(u64);

impl PopupId {
    /// 栈内分配的数值；用于诊断与日志，不承诺跨栈唯一。
    pub const fn value(self) -> u64 {
        self.0
    }

    pub(crate) const fn new(value: u64) -> Self {
        Self(value)
    }
}

/// 打开状态的归属。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum PopupOwnership {
    /// 模型拥有打开状态：用户意图直接提交并产生命令。
    Uncontrolled,
    /// 父级拥有打开状态：用户意图只产生
    /// [`PopupChange::OpenRequested`](super::PopupChange::OpenRequested) 或
    /// [`PopupChange::DismissRequested`](super::PopupChange::DismissRequested)
    /// 提案；父级经 [`PopupEvent::SetOpen`](super::PopupEvent::SetOpen)
    /// 同步最终值。
    Controlled,
}

/// 关闭后的焦点恢复策略。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum FocusRestore {
    /// 不移动焦点。tooltip 与不移动焦点的浮层使用。
    None,
    /// 焦点已有新归属的关闭不恢复；其余关闭把焦点还给 trigger。
    ///
    /// 不恢复的原因：指针外点、指针离开锚点、焦点离开、窗口失焦、锚点失效、
    /// trigger 卸载、窗口隐藏/关闭、父层关闭，以及自动消失与驱逐——这些原因下
    /// 焦点已有新的归属、目标已不可达，或根本没有可恢复的交互。Escape、返回、
    /// 滑动、Close 部件按下与显式关闭恢复。trigger 卸载后模型清空保存的身份，
    /// 因此不会把焦点交给复用槽位上的新元素。完整判据见
    /// `popup::event::close_restores_focus`。
    Trigger,
    /// 焦点恢复由 B07 模态作用域负责；模型不产生 `Focus` 命令。
    ///
    /// 模态 dialog 使用本策略：`role="dialog"` + `modal={true}` 的作用域在
    /// 关闭时恢复它保存的焦点身份，并报告 stale 诊断。
    Runtime,
}

/// 关闭被拒绝时的上报语义。
///
/// 区分有意的关闭尝试（Escape、外点、返回、滑动）与静默拒绝：只有
/// [`Attempt`](Self::Attempt) 且原因属于有意关闭尝试时才发出
/// [`PopupChange::DismissAttempted`](super::PopupChange::DismissAttempted)；
/// 焦点离开与窗口失焦即使在 `Attempt` 下也保持静默。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum DismissRefusal {
    /// 拒绝关闭，并在原因属于有意关闭尝试时发出 `DismissAttempted`。
    Attempt,
    /// 静默拒绝关闭，不发出 `DismissAttempted`。
    Silent,
}

/// 单个关闭入口的策略：允许、尝试拒绝或静默拒绝。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum DismissPolicy {
    /// 允许该入口关闭（仍受层的 `dismissible` 总门约束）。
    Allow,
    /// 拒绝该入口关闭，并按指定方式决定是否上报 `DismissAttempted`。
    Refuse(DismissRefusal),
}

impl DismissPolicy {
    /// 该策略是否允许关闭。
    pub const fn is_allowed(self) -> bool {
        matches!(self, Self::Allow)
    }

    /// 拒绝时的上报方式；允许时返回 `None`。
    pub const fn refusal(self) -> Option<DismissRefusal> {
        match self {
            Self::Allow => None,
            Self::Refuse(refusal) => Some(refusal),
        }
    }
}

/// 层在栈中的顺序位置；用于跨层比较与快捷键裁决。
///
/// 顺序严格单调：[`Page`](Self::Page) < [`Layer`](Self::Layer) <
/// [`Persistent`](Self::Persistent)。持久层（如 toast 区域）始终位于所有模态与
/// 阻塞层之上。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum LayerOrder {
    /// 页面根层（不在任何打开的弹层内）。
    Page,
    /// 按打开先后单调递增的层序；数值越大越靠上。
    Layer(u64),
    /// 持久层；始终位于所有普通层与模态层之上。
    Persistent,
}

/// 一个 popup 项的注册配置。
///
/// 配置在注册时固定；`modal`、`disabled`、`dismissible` 与 `blocking` 可以经
/// 事件动态同步。默认值：
///
/// | 字段 | 默认 |
/// | --- | --- |
/// | 所有权 | [`PopupOwnership::Uncontrolled`] |
/// | 模态 | `false` |
/// | 阻塞下层快捷键 | 跟随 `modal` |
/// | 持久层 | `false` |
/// | 允许用户关闭（`dismissible`） | `true` |
/// | 焦点恢复 | [`FocusRestore::None`] |
/// | 进入/退出动画 | `false`（打开直接到 `Open`，关闭直接到 `Closed`） |
/// | 外点 / Escape / 返回 / 滑动 | [`DismissPolicy::Allow`] |
/// | 焦点离开 / 锚点隐藏 | `true` |
/// | 窗口失焦 | `false` |
/// | trigger 卸载 / 窗口隐藏关闭 | `true` |
/// | 初始焦点 | 无 |
/// | 父项 | 无 |
///
/// 典型配置：
///
/// - 菜单/popover：`FocusRestore::Trigger`，进出场动画按声明打开；
/// - 模态 dialog：`with_modal(true)`、`FocusRestore::Runtime`，通常关闭
///   `dismiss_on_focus_loss`，由 B07 把焦点锁在作用域内；
/// - tooltip：`FocusRestore::None`；指针离开经 `RequestDismiss` 报告
///   `ChangeReason::TriggerHover`，外点与焦点离开仍按各自的策略关闭，由
///   适配器按 hover 生命周期驱动。
#[derive(Clone, Debug, PartialEq)]
pub struct PopupConfig<T> {
    pub(crate) target: T,
    pub(crate) trigger: Option<T>,
    pub(crate) initial_focus: Option<T>,
    pub(crate) parent: Option<PopupId>,
    pub(crate) ownership: PopupOwnership,
    pub(crate) modal: bool,
    pub(crate) blocking: Option<bool>,
    pub(crate) persistent: bool,
    pub(crate) dismissible: bool,
    pub(crate) focus_restore: FocusRestore,
    pub(crate) enter_motion: bool,
    pub(crate) exit_motion: bool,
    pub(crate) disabled: bool,
    pub(crate) dismiss_on_outside_press: DismissPolicy,
    pub(crate) dismiss_on_escape: DismissPolicy,
    pub(crate) dismiss_on_back: DismissPolicy,
    pub(crate) dismiss_on_swipe: DismissPolicy,
    pub(crate) dismiss_on_focus_loss: bool,
    pub(crate) dismiss_on_window_blur: bool,
    pub(crate) dismiss_on_anchor_hidden: bool,
    pub(crate) close_on_trigger_unmount: bool,
    pub(crate) close_on_window_hide: bool,
}

impl<T> PopupConfig<T> {
    /// 以 overlay 的命令目标创建配置；其余字段取模型默认值。
    ///
    /// `target` 是适配器识别 overlay 的句柄，通常是 `ElementRef`；模型只会
    /// 把它原样放进 `Open`/`Close` 命令。
    pub fn new(target: T) -> Self {
        Self {
            target,
            trigger: None,
            initial_focus: None,
            parent: None,
            ownership: PopupOwnership::Uncontrolled,
            modal: false,
            blocking: None,
            persistent: false,
            dismissible: true,
            focus_restore: FocusRestore::None,
            enter_motion: false,
            exit_motion: false,
            disabled: false,
            dismiss_on_outside_press: DismissPolicy::Allow,
            dismiss_on_escape: DismissPolicy::Allow,
            dismiss_on_back: DismissPolicy::Allow,
            dismiss_on_swipe: DismissPolicy::Allow,
            dismiss_on_focus_loss: true,
            dismiss_on_window_blur: false,
            dismiss_on_anchor_hidden: true,
            close_on_trigger_unmount: true,
            close_on_window_hide: true,
        }
    }

    /// 设置 trigger/锚点身份；也用于 `FocusRestore::Trigger` 的恢复目标。
    #[must_use]
    pub fn with_trigger(mut self, trigger: T) -> Self {
        self.trigger = Some(trigger);
        self
    }

    /// 设置打开时聚焦的目标；模型在 `Open` 命令之后发出 `Focus`。
    #[must_use]
    pub fn with_initial_focus(mut self, focus: T) -> Self {
        self.initial_focus = Some(focus);
        self
    }

    /// 设置父项；父项必须先注册，子项只能在父项打开时打开。
    ///
    /// 父项关闭时先关闭仍在打开的子项，命令顺序是子项在前。
    #[must_use]
    pub fn with_parent(mut self, parent: PopupId) -> Self {
        self.parent = Some(parent);
        self
    }

    /// 设置打开状态归属。
    #[must_use]
    pub fn with_ownership(mut self, ownership: PopupOwnership) -> Self {
        self.ownership = ownership;
        self
    }

    /// 设置是否模态。
    ///
    /// 模态项在外点处理中形成屏障：命中屏障之上时只关闭到它为止，不穿透到
    /// 更下层；它对应 B07 的 `role="dialog"`/`role="alertdialog"` +
    /// `modal={true}` 焦点作用域，本模型不复制焦点陷阱。
    ///
    /// 未显式调用 [`with_blocking`](Self::with_blocking) 时，模态项同时阻塞
    /// 更低层序的快捷键。
    #[must_use]
    pub fn with_modal(mut self, modal: bool) -> Self {
        self.modal = modal;
        self
    }

    /// 显式设置是否阻塞更低层序的快捷键。
    ///
    /// 默认跟随 `modal`：模态层暂停注册在它之下的快捷键，自身与更上层的快捷键
    /// 仍运行。
    #[must_use]
    pub fn with_blocking(mut self, blocking: bool) -> Self {
        self.blocking = Some(blocking);
        self
    }

    /// 标记为持久层（例如 toast 区域）。
    ///
    /// 持久层始终位于所有模态与阻塞层之上：其中的按压不会 dismiss 任何层，
    /// 持久层自身也不会被 Escape、外点、焦点离开或窗口失焦关闭。
    #[must_use]
    pub fn with_persistent(mut self, persistent: bool) -> Self {
        self.persistent = persistent;
        self
    }

    /// 设置用户关闭总门（`dismissible`）。
    ///
    /// 置为 `false` 时拒绝一切用户关闭原因（Escape、外点、焦点离开、窗口失焦、
    /// 返回、滑动）；其中有意的关闭尝试会发出
    /// [`PopupChange::DismissAttempted`](super::PopupChange::DismissAttempted)，
    /// 焦点离开与窗口失焦则静默拒绝。Close 部件按下与程序化关闭始终不受此门限制。
    #[must_use]
    pub fn with_dismissible(mut self, dismissible: bool) -> Self {
        self.dismissible = dismissible;
        self
    }

    /// 设置关闭后的焦点恢复策略。
    #[must_use]
    pub fn with_focus_restore(mut self, restore: FocusRestore) -> Self {
        self.focus_restore = restore;
        self
    }

    /// 声明进入动画；打开先进入 `Opening`，由 `EnterFinished` 到达 `Open`。
    #[must_use]
    pub fn with_enter_motion(mut self, enabled: bool) -> Self {
        self.enter_motion = enabled;
        self
    }

    /// 声明退出动画；关闭先进入 `Closing`，由 `ExitFinished` 到达 `Closed`。
    #[must_use]
    pub fn with_exit_motion(mut self, enabled: bool) -> Self {
        self.exit_motion = enabled;
        self
    }

    /// 注册时禁用；禁用的项忽略 `RequestOpen`，但 `SetOpen(true)` 仍被接受。
    #[must_use]
    pub fn with_disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 设置指针外点是否关闭该项；`false` 等价于静默拒绝。
    #[must_use]
    pub fn with_outside_press_dismiss(mut self, dismiss: bool) -> Self {
        self.dismiss_on_outside_press = if dismiss {
            DismissPolicy::Allow
        } else {
            DismissPolicy::Refuse(DismissRefusal::Silent)
        };
        self
    }

    /// 设置指针外点的关闭策略（允许、尝试拒绝或静默拒绝）。
    #[must_use]
    pub fn with_outside_press_policy(mut self, policy: DismissPolicy) -> Self {
        self.dismiss_on_outside_press = policy;
        self
    }

    /// 设置 Escape 是否关闭该项；`false` 等价于静默拒绝。
    #[must_use]
    pub fn with_escape_dismiss(mut self, dismiss: bool) -> Self {
        self.dismiss_on_escape = if dismiss {
            DismissPolicy::Allow
        } else {
            DismissPolicy::Refuse(DismissRefusal::Silent)
        };
        self
    }

    /// 设置 Escape 的关闭策略（允许、尝试拒绝或静默拒绝）。
    #[must_use]
    pub fn with_escape_policy(mut self, policy: DismissPolicy) -> Self {
        self.dismiss_on_escape = policy;
        self
    }

    /// 设置系统返回手势是否关闭该项；`false` 等价于静默拒绝。
    #[must_use]
    pub fn with_back_dismiss(mut self, dismiss: bool) -> Self {
        self.dismiss_on_back = if dismiss {
            DismissPolicy::Allow
        } else {
            DismissPolicy::Refuse(DismissRefusal::Silent)
        };
        self
    }

    /// 设置系统返回手势的关闭策略。
    #[must_use]
    pub fn with_back_policy(mut self, policy: DismissPolicy) -> Self {
        self.dismiss_on_back = policy;
        self
    }

    /// 设置滑动手势是否关闭该项；`false` 等价于静默拒绝。
    #[must_use]
    pub fn with_swipe_dismiss(mut self, dismiss: bool) -> Self {
        self.dismiss_on_swipe = if dismiss {
            DismissPolicy::Allow
        } else {
            DismissPolicy::Refuse(DismissRefusal::Silent)
        };
        self
    }

    /// 设置滑动手势的关闭策略。
    #[must_use]
    pub fn with_swipe_policy(mut self, policy: DismissPolicy) -> Self {
        self.dismiss_on_swipe = policy;
        self
    }

    /// 设置焦点离开该项子树时是否关闭。
    #[must_use]
    pub fn with_focus_loss_dismiss(mut self, dismiss: bool) -> Self {
        self.dismiss_on_focus_loss = dismiss;
        self
    }

    /// 设置窗口失焦时是否关闭；默认不关闭，被拒绝时始终静默。
    #[must_use]
    pub fn with_window_blur_dismiss(mut self, dismiss: bool) -> Self {
        self.dismiss_on_window_blur = dismiss;
        self
    }

    /// 设置锚点离开 viewport 时是否关闭。
    #[must_use]
    pub fn with_anchor_hidden_dismiss(mut self, dismiss: bool) -> Self {
        self.dismiss_on_anchor_hidden = dismiss;
        self
    }

    /// 设置 trigger 卸载时是否关闭。
    #[must_use]
    pub fn with_trigger_unmount_close(mut self, close: bool) -> Self {
        self.close_on_trigger_unmount = close;
        self
    }

    /// 设置窗口隐藏时是否关闭。
    #[must_use]
    pub fn with_window_hide_close(mut self, close: bool) -> Self {
        self.close_on_window_hide = close;
        self
    }

    /// 命令目标。
    pub fn target(&self) -> &T {
        &self.target
    }

    /// 注册时声明的 trigger；`TriggerUnmounted` 之后以
    /// [`PopupStack::trigger`](super::PopupStack::trigger) 的实时值为准。
    pub fn trigger(&self) -> Option<&T> {
        self.trigger.as_ref()
    }

    /// 打开时的初始焦点目标。
    pub fn initial_focus(&self) -> Option<&T> {
        self.initial_focus.as_ref()
    }

    /// 父项。
    pub const fn parent(&self) -> Option<PopupId> {
        self.parent
    }

    /// 打开状态归属。
    pub const fn ownership(&self) -> PopupOwnership {
        self.ownership
    }

    /// 是否模态。
    pub const fn is_modal(&self) -> bool {
        self.modal
    }

    /// 是否阻塞更低层序的快捷键；未显式覆盖时跟随 `modal`。
    pub const fn is_blocking(&self) -> bool {
        match self.blocking {
            Some(blocking) => blocking,
            None => self.modal,
        }
    }

    /// 是否为持久层。
    pub const fn is_persistent(&self) -> bool {
        self.persistent
    }

    /// 是否允许用户关闭（`dismissible`）。
    pub const fn is_dismissible(&self) -> bool {
        self.dismissible
    }

    /// 焦点恢复策略。
    pub const fn focus_restore(&self) -> FocusRestore {
        self.focus_restore
    }

    /// 是否声明进入动画。
    pub const fn has_enter_motion(&self) -> bool {
        self.enter_motion
    }

    /// 是否声明退出动画。
    pub const fn has_exit_motion(&self) -> bool {
        self.exit_motion
    }

    /// 是否禁用。
    pub const fn is_disabled(&self) -> bool {
        self.disabled
    }

    /// 指针外点是否关闭。
    pub const fn dismisses_on_outside_press(&self) -> bool {
        self.dismiss_on_outside_press.is_allowed()
    }

    /// 指针外点的完整关闭策略。
    pub const fn outside_press_policy(&self) -> DismissPolicy {
        self.dismiss_on_outside_press
    }

    /// Escape 是否关闭。
    pub const fn dismisses_on_escape(&self) -> bool {
        self.dismiss_on_escape.is_allowed()
    }

    /// Escape 的完整关闭策略。
    pub const fn escape_policy(&self) -> DismissPolicy {
        self.dismiss_on_escape
    }

    /// 系统返回手势的关闭策略。
    pub const fn back_policy(&self) -> DismissPolicy {
        self.dismiss_on_back
    }

    /// 滑动手势的关闭策略。
    pub const fn swipe_policy(&self) -> DismissPolicy {
        self.dismiss_on_swipe
    }

    /// 焦点离开是否关闭。
    pub const fn dismisses_on_focus_loss(&self) -> bool {
        self.dismiss_on_focus_loss
    }

    /// 窗口失焦是否关闭。
    pub const fn dismisses_on_window_blur(&self) -> bool {
        self.dismiss_on_window_blur
    }

    /// 锚点隐藏是否关闭。
    pub const fn dismisses_on_anchor_hidden(&self) -> bool {
        self.dismiss_on_anchor_hidden
    }

    /// trigger 卸载是否关闭。
    pub const fn closes_on_trigger_unmount(&self) -> bool {
        self.close_on_trigger_unmount
    }

    /// 窗口隐藏是否关闭。
    pub const fn closes_on_window_hide(&self) -> bool {
        self.close_on_window_hide
    }
}
