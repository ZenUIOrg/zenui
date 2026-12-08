//! popover 的打开来源、触发器、放置与 dismiss 选项。
//!
//! 选项在 [`PopoverController`](super::PopoverController) 构造时固定；组件按
//! 同一份选项渲染触发器、dismiss 层与锚定面板。放置值直接使用 B03 的
//! `side`/`align`/`offset`/`collision` 词汇，组件不重新计算几何。

use std::fmt;
use std::rc::Rc;

use zenui_behavior::kernel::ChangeDetails;
use zenui_runtime::{Memo, Signal};
use zenui_style::vocabulary::{CollisionPolicy, PlacementAlign, PlacementSide};

/// 打开 popover 的触发器组合。
///
/// 默认是 click：触发器激活后切换打开状态。hover 在指针进入触发器时打开、
/// 离开触发器与面板后关闭；focus 在触发器获得焦点时打开（同时启用 click
/// 时指针按下聚焦留给随后的抬起 click 单次切换；仅启用 focus 时同次按压
/// 抬起合成的指针 click 被一次性抑制）。三者可以组合。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct PopoverTrigger {
    bits: u8,
}

impl PopoverTrigger {
    /// 不响应任何触发器；打开与关闭完全由应用调用控制器。
    pub const NONE: Self = Self { bits: 0 };
    /// 触发器点击切换。
    pub const CLICK: Self = Self { bits: 1 };
    /// 指针进入触发器打开，离开触发器与面板关闭。
    pub const HOVER: Self = Self { bits: 2 };
    /// 触发器获得焦点时打开（同时包含 `CLICK` 时跳过指针按下聚焦；不含 `CLICK`
    /// 时同一次按压抬起合成的指针 click 不重复提案）。
    pub const FOCUS: Self = Self { bits: 4 };
    /// 其余两种之外的全部触发器。
    pub const ALL: Self = Self {
        bits: Self::CLICK.bits | Self::HOVER.bits | Self::FOCUS.bits,
    };

    /// 是否包含 `other` 的所有触发器。
    pub const fn contains(self, other: Self) -> bool {
        self.bits & other.bits == other.bits
    }

    /// 是否没有触发器。
    pub const fn is_empty(self) -> bool {
        self.bits == 0
    }

    /// 并集；两个触发器组合同时生效。
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self {
            bits: self.bits | other.bits,
        }
    }
}

impl Default for PopoverTrigger {
    fn default() -> Self {
        Self::CLICK
    }
}

impl std::ops::BitOr for PopoverTrigger {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        self.union(rhs)
    }
}

/// popover 打开状态的来源。
///
/// `Uncontrolled` 由控制器持有本地打开信号；`Controlled`/`Computed` 的外部
/// 值才是权威，用户意图只经 [`PopoverOptions::on_open_change`] 提议，组件在
/// 每次事件入口与显式 `sync` 时把弹层栈收敛到外部值。
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum PopoverOpen {
    /// 控制器持有初始打开状态。
    Uncontrolled(bool),
    /// 外部 signal 是打开状态的权威。
    Controlled(Signal<bool>),
    /// 外部派生值是打开状态的权威。
    Computed(Memo<bool>),
}

impl Default for PopoverOpen {
    fn default() -> Self {
        Self::Uncontrolled(false)
    }
}

/// 打开状态变化回调。
///
/// 无论非受控还是受控，都在提交或记录提案前以 `(open, details)` 调用一次；
/// 回调调用 [`ChangeDetails::cancel`] 在非受控模式下阻止本次提交，在受控模式
/// 下撤回本次提案（父级直接写入外部 signal 仍会收敛）。生命周期原因（锚点
/// 失效/隐藏、窗口隐藏/关闭、父层关闭）强制关闭时也以 `(false, details)` 通知
/// 一次，不可取消。回调可以同步写入 signal，必须可重复调用。
#[derive(Clone)]
pub struct PopoverChangeHandler(Rc<dyn Fn(bool, ChangeDetails)>);

impl PopoverChangeHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(bool, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次。
    pub fn call(&self, open: bool, details: ChangeDetails) {
        (self.0)(open, details);
    }
}

impl<F: Fn(bool, ChangeDetails) + 'static> From<F> for PopoverChangeHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for PopoverChangeHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PopoverChangeHandler")
    }
}

/// popover 组件与适配器的共享选项。
///
/// 默认值：
///
/// | 字段 | 默认 |
/// | --- | --- |
/// | 打开来源 | `Uncontrolled(false)` |
/// | 触发器 | `PopoverTrigger::CLICK` |
/// | 放置边 / 对齐 | `bottom` / `start` |
/// | 主轴间距 | 4 逻辑点 |
/// | 碰撞策略 | `flip`；声明箭头时改为 `clamp` |
/// | 外点 / Escape / 锚点隐藏关闭 | 开 |
/// | 焦点离开关闭 | 关（组件层拿不到焦点新位置，见 [`PopoverOptions::focus_loss_dismiss`]） |
/// | 进出场动画 | 开 |
/// | 模态、箭头 | 关 |
#[derive(Clone, Debug)]
pub struct PopoverOptions {
    pub(crate) open: PopoverOpen,
    pub(crate) triggers: PopoverTrigger,
    pub(crate) side: PlacementSide,
    pub(crate) align: PlacementAlign,
    pub(crate) offset: f32,
    pub(crate) collision: CollisionPolicy,
    pub(crate) outside_press_dismiss: bool,
    pub(crate) escape_dismiss: bool,
    pub(crate) focus_loss_dismiss: bool,
    pub(crate) anchor_hidden_dismiss: bool,
    pub(crate) enter_motion: bool,
    pub(crate) exit_motion: bool,
    pub(crate) modal: bool,
    pub(crate) arrow: bool,
    pub(crate) on_open_change: Option<PopoverChangeHandler>,
}

impl Default for PopoverOptions {
    fn default() -> Self {
        Self {
            open: PopoverOpen::default(),
            triggers: PopoverTrigger::default(),
            side: PlacementSide::Bottom,
            align: PlacementAlign::Start,
            offset: 4.0,
            collision: CollisionPolicy::Flip,
            outside_press_dismiss: true,
            escape_dismiss: true,
            // 组件层只能观察焦点离开整个子树，无法区分焦点移入面板内部与
            // 移到页面其它位置；默认关闭避免把内部移动当成 dismiss。
            focus_loss_dismiss: false,
            anchor_hidden_dismiss: true,
            enter_motion: true,
            exit_motion: true,
            modal: false,
            arrow: false,
            on_open_change: None,
        }
    }
}

impl PopoverOptions {
    /// 设置打开状态来源。
    #[must_use]
    pub fn open(mut self, open: PopoverOpen) -> Self {
        self.open = open;
        self
    }

    /// 设置触发器组合。
    #[must_use]
    pub fn triggers(mut self, triggers: PopoverTrigger) -> Self {
        self.triggers = triggers;
        self
    }

    /// 设置放置边。
    #[must_use]
    pub fn side(mut self, side: PlacementSide) -> Self {
        self.side = side;
        self
    }

    /// 设置交叉轴对齐。
    #[must_use]
    pub fn align(mut self, align: PlacementAlign) -> Self {
        self.align = align;
        self
    }

    /// 设置与锚点的主轴间距；非有限值或负值按 0 处理。
    #[must_use]
    pub fn offset(mut self, offset: f32) -> Self {
        self.offset = if offset.is_finite() {
            offset.max(0.0)
        } else {
            0.0
        };
        self
    }

    /// 设置碰撞策略。
    #[must_use]
    pub fn collision(mut self, collision: CollisionPolicy) -> Self {
        self.collision = collision;
        self
    }

    /// 外点（dismiss 层按下）是否关闭。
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

    /// 焦点离开是否关闭。
    ///
    /// 组件适配器只在宿主显式调用
    /// [`PopoverController::focus_changed`](super::PopoverController::focus_changed)
    /// 时把焦点新位置送入模型；挂载组件自身不监听任意子元素的 blur，因为
    /// 运行时的 blur 载荷不携带焦点新目标，无法区分面板内部移动与离开。
    #[must_use]
    pub fn focus_loss_dismiss(mut self, dismiss: bool) -> Self {
        self.focus_loss_dismiss = dismiss;
        self
    }

    /// 锚点滚出 viewport 是否关闭；可见性由宿主经
    /// [`PopoverController::anchor_visible`](super::PopoverController::anchor_visible)
    /// 送入。
    #[must_use]
    pub fn anchor_hidden_dismiss(mut self, dismiss: bool) -> Self {
        self.anchor_hidden_dismiss = dismiss;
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

    /// 是否作为模态作用域：面板发布 `dialog` + `modal` 语义，焦点陷阱由
    /// B07 负责，组件不实现第二套作用域。
    #[must_use]
    pub fn modal(mut self, modal: bool) -> Self {
        self.modal = modal;
        self
    }

    /// 是否在锚点一侧绘制方向指示箭头。
    ///
    /// 箭头是面板内的装饰图标，指向请求的放置边；因为它不读取已解析的
    /// 翻转结果，声明箭头时碰撞策略改为 `clamp`，避免面板翻转后箭头仍指向
    /// 旧边。精确的锚点瞄准箭头由 renderer 的放置结果承担，组件不计算几何。
    #[must_use]
    pub fn arrow(mut self, arrow: bool) -> Self {
        self.arrow = arrow;
        if arrow && self.collision == CollisionPolicy::Flip {
            self.collision = CollisionPolicy::Clamp;
        }
        self
    }

    /// 设置打开状态变化回调。
    #[must_use]
    pub fn on_open_change(mut self, handler: impl Into<PopoverChangeHandler>) -> Self {
        self.on_open_change = Some(handler.into());
        self
    }

    /// 打开状态来源。
    pub fn open_source(&self) -> &PopoverOpen {
        &self.open
    }

    /// 触发器组合。
    pub const fn triggers_value(&self) -> PopoverTrigger {
        self.triggers
    }

    /// 放置边。
    pub const fn side_value(&self) -> PlacementSide {
        self.side
    }

    /// 交叉轴对齐。
    pub const fn align_value(&self) -> PlacementAlign {
        self.align
    }

    /// 主轴间距。
    pub const fn offset_value(&self) -> f32 {
        self.offset
    }

    /// 碰撞策略。
    pub const fn collision_value(&self) -> CollisionPolicy {
        self.collision
    }

    /// 外点是否关闭。
    pub const fn dismisses_on_outside_press(&self) -> bool {
        self.outside_press_dismiss
    }

    /// Escape 是否关闭。
    pub const fn dismisses_on_escape(&self) -> bool {
        self.escape_dismiss
    }

    /// 焦点离开是否关闭。
    pub const fn dismisses_on_focus_loss(&self) -> bool {
        self.focus_loss_dismiss
    }

    /// 锚点隐藏是否关闭。
    pub const fn dismisses_on_anchor_hidden(&self) -> bool {
        self.anchor_hidden_dismiss
    }

    /// 是否声明进入动画。
    pub const fn has_enter_motion(&self) -> bool {
        self.enter_motion
    }

    /// 是否声明退出动画。
    pub const fn has_exit_motion(&self) -> bool {
        self.exit_motion
    }

    /// 是否模态。
    pub const fn is_modal(&self) -> bool {
        self.modal
    }

    /// 是否绘制箭头。
    pub const fn has_arrow(&self) -> bool {
        self.arrow
    }
}
