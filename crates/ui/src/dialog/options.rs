//! Dialog 的打开来源、回调与 AlertDialog 的动作文案。
//!
//! 选项在 [`DialogController`](super::DialogController) 构造时固定；组件按
//! 同一份选项渲染窗口框架、背板与面板。Dialog 只交换打开状态、关闭原因与
//! 动作回调，焦点陷阱、背景 inert 与焦点恢复由 B07 焦点作用域拥有。

use std::fmt;
use std::rc::Rc;

use zenui_behavior::kernel::{ChangeDetails, ChangeReason};
use zenui_runtime::{Memo, Signal};

/// Dialog 打开状态的来源。
///
/// `Uncontrolled` 由控制器持有本地打开信号；`Controlled`/`Computed` 的外部
/// 值才是权威，用户意图只经 [`DialogOptions::on_open_change`] 提议，控制器
/// 在每次事件入口与显式 `sync` 时把弹层栈收敛到外部值。
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum DialogOpen {
    /// 控制器持有初始打开状态。
    Uncontrolled(bool),
    /// 外部 signal 是打开状态的权威。
    Controlled(Signal<bool>),
    /// 外部派生值是打开状态的权威。
    Computed(Memo<bool>),
}

impl Default for DialogOpen {
    fn default() -> Self {
        Self::Uncontrolled(false)
    }
}

/// 打开状态变化回调。
///
/// 在非受控与受控模式下都会在状态提交或记录提案之前调用，参数是目标打开
/// 状态与 [`ChangeDetails`]。非受控模式下调用 `details.cancel()` 阻止提交；
/// 受控模式下 `details.cancel()` 撤回本次提案，同一请求可以再次提出，父级
/// 自己写入 signal 仍然生效。生命周期原因（窗口隐藏/关闭）强制关闭时也调用
/// 一次 `false`，强制生命周期关闭不能被取消。回调必须可重复调用。
#[derive(Clone)]
pub struct DialogChangeHandler(Rc<dyn Fn(bool, ChangeDetails)>);

impl DialogChangeHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(bool, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次。
    pub fn call(&self, open: bool, details: ChangeDetails) {
        (self.0)(open, details);
    }
}

impl<F: Fn(bool, ChangeDetails) + 'static> From<F> for DialogChangeHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for DialogChangeHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DialogChangeHandler")
    }
}

/// 一次已提交关闭的回调；参数是唯一的关闭原因。
///
/// 非受控模式在每次提交关闭时调用；受控模式在父级同步 `open=false`、弹层栈
/// 提交关闭后调用。确认与取消按钮、Escape 与背板按下因此共享同一条出口。
#[derive(Clone)]
pub struct DialogCloseHandler(Rc<dyn Fn(ChangeReason)>);

impl DialogCloseHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(ChangeReason) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次。
    pub fn call(&self, reason: ChangeReason) {
        (self.0)(reason);
    }
}

impl<F: Fn(ChangeReason) + 'static> From<F> for DialogCloseHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for DialogCloseHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DialogCloseHandler")
    }
}

/// 一个无参数动作回调；AlertDialog 的确认按钮使用。
#[derive(Clone)]
pub struct DialogActionHandler(Rc<dyn Fn()>);

impl DialogActionHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn() + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次。
    pub fn call(&self) {
        (self.0)();
    }
}

impl<F: Fn() + 'static> From<F> for DialogActionHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for DialogActionHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DialogActionHandler")
    }
}

/// Dialog 控制器与组件的共享选项。
///
/// 默认值：
///
/// | 字段 | 默认 |
/// | --- | --- |
/// | 打开来源 | `Uncontrolled(false)` |
/// | 外点（背板按下）/ Escape 关闭 | 开 |
/// | 进出场动画 | 开 |
/// | 回调 | 无 |
///
/// 对话框始终是模态项：面板发布 `dialog`/`alertdialog` + `modal` 语义，由
/// B07 接管 Tab 循环、背景 inert 与关闭后的焦点恢复。
#[derive(Clone, Debug)]
pub struct DialogOptions {
    pub(crate) open: DialogOpen,
    pub(crate) outside_press_dismiss: bool,
    pub(crate) escape_dismiss: bool,
    pub(crate) enter_motion: bool,
    pub(crate) exit_motion: bool,
    pub(crate) on_open_change: Option<DialogChangeHandler>,
    pub(crate) on_close: Option<DialogCloseHandler>,
}

impl Default for DialogOptions {
    fn default() -> Self {
        Self {
            open: DialogOpen::default(),
            outside_press_dismiss: true,
            escape_dismiss: true,
            enter_motion: true,
            exit_motion: true,
            on_open_change: None,
            on_close: None,
        }
    }
}

impl DialogOptions {
    /// 设置打开状态来源。
    #[must_use]
    pub fn open(mut self, open: DialogOpen) -> Self {
        self.open = open;
        self
    }

    /// 背板按下是否关闭；`false` 时背板仍消费按下但不关闭。
    #[must_use]
    pub fn outside_press_dismiss(mut self, dismiss: bool) -> Self {
        self.outside_press_dismiss = dismiss;
        self
    }

    /// Escape 是否关闭。
    #[must_use]
    pub fn escape_dismiss(mut self, dismiss: bool) -> Self {
        self.escape_dismiss = dismiss;
        self
    }

    /// 声明进入动画；renderer 在 reduced motion 时跳过。
    #[must_use]
    pub fn enter_motion(mut self, enabled: bool) -> Self {
        self.enter_motion = enabled;
        self
    }

    /// 声明退出动画；renderer 在 reduced motion 时跳过。
    #[must_use]
    pub fn exit_motion(mut self, enabled: bool) -> Self {
        self.exit_motion = enabled;
        self
    }

    /// 设置打开状态变化回调。
    #[must_use]
    pub fn on_open_change(mut self, handler: impl Into<DialogChangeHandler>) -> Self {
        self.on_open_change = Some(handler.into());
        self
    }

    /// 设置已提交关闭的回调。
    #[must_use]
    pub fn on_close(mut self, handler: impl Into<DialogCloseHandler>) -> Self {
        self.on_close = Some(handler.into());
        self
    }

    /// 打开状态来源。
    pub fn open_source(&self) -> &DialogOpen {
        &self.open
    }

    /// 外点是否关闭。
    pub const fn dismisses_on_outside_press(&self) -> bool {
        self.outside_press_dismiss
    }

    /// Escape 是否关闭。
    pub const fn dismisses_on_escape(&self) -> bool {
        self.escape_dismiss
    }

    /// 是否声明进入动画。
    pub const fn has_enter_motion(&self) -> bool {
        self.enter_motion
    }

    /// 是否声明退出动画。
    pub const fn has_exit_motion(&self) -> bool {
        self.exit_motion
    }
}

/// AlertDialog 的确认/取消文案与破坏性强调。
///
/// 默认文案是 `Confirm`/`Cancel`；`danger(true)` 让确认按钮使用 `danger`
/// 主题颜色。Escape 与取消按钮都不调用 `on_confirm`。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlertDialogOptions {
    confirm_label: String,
    cancel_label: String,
    danger: bool,
}

impl Default for AlertDialogOptions {
    fn default() -> Self {
        Self {
            confirm_label: String::from("Confirm"),
            cancel_label: String::from("Cancel"),
            danger: false,
        }
    }
}

impl AlertDialogOptions {
    /// 设置确认按钮文案。
    #[must_use]
    pub fn confirm_label(mut self, label: impl Into<String>) -> Self {
        self.confirm_label = label.into();
        self
    }

    /// 设置取消按钮文案。
    #[must_use]
    pub fn cancel_label(mut self, label: impl Into<String>) -> Self {
        self.cancel_label = label.into();
        self
    }

    /// 使用破坏性强调：确认按钮使用 `danger` 颜色。
    #[must_use]
    pub const fn danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }

    /// 确认按钮文案。
    pub fn confirm_label_value(&self) -> &str {
        &self.confirm_label
    }

    /// 取消按钮文案。
    pub fn cancel_label_value(&self) -> &str {
        &self.cancel_label
    }

    /// 是否破坏性强调。
    pub const fn is_danger(&self) -> bool {
        self.danger
    }
}
