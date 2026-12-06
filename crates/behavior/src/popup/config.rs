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

/// 一个 popup 项的注册配置。
///
/// 配置在注册时固定；`modal` 与 `disabled` 可以经事件动态同步。默认值：
///
/// | 字段 | 默认 |
/// | --- | --- |
/// | 所有权 | [`PopupOwnership::Uncontrolled`] |
/// | 模态 | `false` |
/// | 焦点恢复 | [`FocusRestore::None`] |
/// | 进入/退出动画 | `false`（打开直接到 `Open`，关闭直接到 `Closed`） |
/// | 外点 / Escape / 焦点离开 / 锚点隐藏关闭 | `true` |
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
    pub(crate) focus_restore: FocusRestore,
    pub(crate) enter_motion: bool,
    pub(crate) exit_motion: bool,
    pub(crate) disabled: bool,
    pub(crate) dismiss_on_outside_press: bool,
    pub(crate) dismiss_on_escape: bool,
    pub(crate) dismiss_on_focus_loss: bool,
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
            focus_restore: FocusRestore::None,
            enter_motion: false,
            exit_motion: false,
            disabled: false,
            dismiss_on_outside_press: true,
            dismiss_on_escape: true,
            dismiss_on_focus_loss: true,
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
    #[must_use]
    pub fn with_modal(mut self, modal: bool) -> Self {
        self.modal = modal;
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

    /// 设置指针外点是否关闭该项。
    #[must_use]
    pub fn with_outside_press_dismiss(mut self, dismiss: bool) -> Self {
        self.dismiss_on_outside_press = dismiss;
        self
    }

    /// 设置 Escape 是否关闭该项。
    #[must_use]
    pub fn with_escape_dismiss(mut self, dismiss: bool) -> Self {
        self.dismiss_on_escape = dismiss;
        self
    }

    /// 设置焦点离开该项子树时是否关闭。
    #[must_use]
    pub fn with_focus_loss_dismiss(mut self, dismiss: bool) -> Self {
        self.dismiss_on_focus_loss = dismiss;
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
        self.dismiss_on_outside_press
    }

    /// Escape 是否关闭。
    pub const fn dismisses_on_escape(&self) -> bool {
        self.dismiss_on_escape
    }

    /// 焦点离开是否关闭。
    pub const fn dismisses_on_focus_loss(&self) -> bool {
        self.dismiss_on_focus_loss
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
