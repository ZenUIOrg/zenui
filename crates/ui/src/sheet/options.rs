//! Sheet 与 Drawer 的贴边方向、打开来源、尺寸、dismiss 与回调。
//!
//! 选项在 [`SheetController`](super::SheetController) 构造时固定；`Sheet` 与
//! `Drawer` 按同一份选项渲染窗口框架、背板与边缘面板。焦点陷阱、背景 inert
//! 与焦点恢复由 B07 焦点作用域拥有，组件不复制作用域。

use std::fmt;
use std::rc::Rc;

use zenui_behavior::kernel::{ChangeDetails, ChangeReason};
use zenui_runtime::{Memo, Signal};
use zenui_style::Length;

/// 面板贴靠的窗口边。
///
/// `Start`/`End` 是行内逻辑边：LTR 中是左/右，RTL 中是右/左；`Left`/`Right`
/// 始终是物理边。`Top`/`Bottom` 不随方向改变。方向由场景环境解析，组件不
/// 读取窗口几何。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SheetSide {
    /// 顶部；面板占满宽度。
    Top,
    /// 底部；面板占满宽度。
    Bottom,
    /// 行内终点：LTR 右、RTL 左；面板占满高度。
    #[default]
    End,
    /// 行内起点：LTR 左、RTL 右；面板占满高度。
    Start,
    /// 物理左边；面板占满高度。
    Left,
    /// 物理右边；面板占满高度。
    Right,
}

impl SheetSide {
    /// canonical 名称；同时是 `slide-from` 的取值。
    pub const fn name(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Bottom => "bottom",
            Self::End => "end",
            Self::Start => "start",
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    /// 面板是否占满窗口高度（左右向的边）。
    pub const fn is_vertical(self) -> bool {
        matches!(self, Self::Start | Self::End | Self::Left | Self::Right)
    }
}

/// Sheet/Drawer 打开状态的来源。
///
/// `Uncontrolled` 由控制器持有本地打开信号；`Controlled`/`Computed` 的外部
/// 值才是权威，用户意图只经 [`SheetOptions::on_open_change`] 提议，控制器
/// 在每次事件入口与显式 `sync` 时把弹层栈收敛到外部值。
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum SheetOpen {
    /// 控制器持有初始打开状态。
    Uncontrolled(bool),
    /// 外部 signal 是打开状态的权威。
    Controlled(Signal<bool>),
    /// 外部派生值是打开状态的权威。
    Computed(Memo<bool>),
}

impl Default for SheetOpen {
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
pub struct SheetChangeHandler(Rc<dyn Fn(bool, ChangeDetails)>);

impl SheetChangeHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(bool, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次。
    pub fn call(&self, open: bool, details: ChangeDetails) {
        (self.0)(open, details);
    }
}

impl<F: Fn(bool, ChangeDetails) + 'static> From<F> for SheetChangeHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for SheetChangeHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SheetChangeHandler")
    }
}

/// 一次已提交关闭的回调；参数是唯一的关闭原因。
///
/// 非受控模式在每次提交关闭时调用；受控模式在父级同步 `open=false`、弹层
/// 栈提交关闭后调用。动作按钮、Escape 与背板按下因此共享同一条出口。
#[derive(Clone)]
pub struct SheetCloseHandler(Rc<dyn Fn(ChangeReason)>);

impl SheetCloseHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(ChangeReason) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次。
    pub fn call(&self, reason: ChangeReason) {
        (self.0)(reason);
    }
}

impl<F: Fn(ChangeReason) + 'static> From<F> for SheetCloseHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for SheetCloseHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SheetCloseHandler")
    }
}

/// Sheet 与 Drawer 控制器、组件的共享选项。
///
/// 默认值：
///
/// | 字段 | 默认 |
/// | --- | --- |
/// | 打开来源 | `Uncontrolled(false)` |
/// | 贴边 | `End`（LTR 右、RTL 左） |
/// | 尺寸 | 24em（左右为宽，上下为高） |
/// | 模态 | 开 |
/// | 外点关闭 | 模态时开、非模态时关 |
/// | Escape 关闭 | 开 |
/// | 进出场动画 | 开 |
/// | 回调 | 无 |
///
/// 模态面板发布 `role="dialog"` + `modal={true}`，由 B07 接管 Tab 循环、
/// 背景 inert 与关闭后的焦点恢复；非模态面板发布 `modal={false}`，背景
/// 继续可交互，关闭不移动焦点。
#[derive(Clone, Debug)]
pub struct SheetOptions {
    pub(crate) open: SheetOpen,
    pub(crate) side: SheetSide,
    pub(crate) size: Length,
    pub(crate) modal: bool,
    pub(crate) outside_press_dismiss: Option<bool>,
    pub(crate) escape_dismiss: bool,
    pub(crate) enter_motion: bool,
    pub(crate) exit_motion: bool,
    pub(crate) on_open_change: Option<SheetChangeHandler>,
    pub(crate) on_close: Option<SheetCloseHandler>,
}

impl Default for SheetOptions {
    fn default() -> Self {
        Self {
            open: SheetOpen::default(),
            side: SheetSide::default(),
            size: Length::em(24.0),
            modal: true,
            outside_press_dismiss: None,
            escape_dismiss: true,
            enter_motion: true,
            exit_motion: true,
            on_open_change: None,
            on_close: None,
        }
    }
}

impl SheetOptions {
    /// Drawer 的非模态默认值：其余字段与 [`SheetOptions::default`] 相同。
    ///
    /// 非模态时外点默认不关闭，页面在面板之外保持指针与键盘可交互。
    #[must_use]
    pub fn drawer() -> Self {
        Self::default().modal(false)
    }

    /// 设置打开状态来源。
    #[must_use]
    pub fn open(mut self, open: SheetOpen) -> Self {
        self.open = open;
        self
    }

    /// 设置贴边方向。
    #[must_use]
    pub const fn side(mut self, side: SheetSide) -> Self {
        self.side = side;
        self
    }

    /// 设置面板沿交叉轴的尺寸：左右为宽、上下为高。
    ///
    /// 尺寸受窗口客户区的 100% 上限约束；`em` 在文本缩放之后解析。
    #[must_use]
    pub const fn size(mut self, size: Length) -> Self {
        self.size = size;
        self
    }

    /// 设置是否模态。
    ///
    /// `Sheet` 要求模态；`Drawer` 默认非模态，也可以显式设为模态。
    #[must_use]
    pub const fn modal(mut self, modal: bool) -> Self {
        self.modal = modal;
        self
    }

    /// 外点按下是否关闭。
    ///
    /// 默认跟随模态：模态面板的背板按下关闭，非模态面板不渲染 dismiss 层，
    /// 面板之外的页面继续接收输入。显式打开后，非模态面板会渲染一个覆盖
    /// 窗口的透明 dismiss 层，第一次外点按下被它消费并关闭面板。
    #[must_use]
    pub const fn outside_press_dismiss(mut self, dismiss: bool) -> Self {
        self.outside_press_dismiss = Some(dismiss);
        self
    }

    /// Escape 是否关闭。
    #[must_use]
    pub const fn escape_dismiss(mut self, dismiss: bool) -> Self {
        self.escape_dismiss = dismiss;
        self
    }

    /// 声明进入动画；renderer 在 reduced motion 时跳过。
    #[must_use]
    pub const fn enter_motion(mut self, enabled: bool) -> Self {
        self.enter_motion = enabled;
        self
    }

    /// 声明退出动画；renderer 在 reduced motion 时跳过。
    #[must_use]
    pub const fn exit_motion(mut self, enabled: bool) -> Self {
        self.exit_motion = enabled;
        self
    }

    /// 设置打开状态变化回调。
    #[must_use]
    pub fn on_open_change(mut self, handler: impl Into<SheetChangeHandler>) -> Self {
        self.on_open_change = Some(handler.into());
        self
    }

    /// 设置已提交关闭的回调。
    #[must_use]
    pub fn on_close(mut self, handler: impl Into<SheetCloseHandler>) -> Self {
        self.on_close = Some(handler.into());
        self
    }

    /// 打开状态来源。
    pub fn open_source(&self) -> &SheetOpen {
        &self.open
    }

    /// 贴边方向。
    pub const fn side_value(&self) -> SheetSide {
        self.side
    }

    /// 面板沿交叉轴的尺寸。
    pub const fn size_value(&self) -> Length {
        self.size
    }

    /// 是否模态。
    pub const fn is_modal(&self) -> bool {
        self.modal
    }

    /// 外点是否关闭；未显式设置时跟随模态。
    pub const fn dismisses_on_outside_press(&self) -> bool {
        match self.outside_press_dismiss {
            Some(dismiss) => dismiss,
            None => self.modal,
        }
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
