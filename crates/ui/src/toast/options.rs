//! toast 的队列选项、单条请求、变体与放置。
//!
//! 超时、优先级、礼貌级别与去重直接使用 C09 队列的词表；请求只是把显示
//! 内容与这些队列策略组合起来。放置是组件的物理角位；锚点元素落在最近
//! 定位祖先的角上，因此把 `ToastHost` 挂到窗口根（或全页定位容器）即可
//! 得到窗口级堆叠。

use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use zenui_behavior::toast::{ToastConfig, ToastPoliteness, ToastPriority, ToastQueueConfig};
use zenui_style::Direction;

/// toast 堆叠的物理角位。
///
/// 角位是物理方向；RTL 下不会自动镜像。`ToastOptions::direction` 决定
/// 逻辑 `start`/`end` 对齐如何落到物理角上，调用方必须让它与窗口方向一致；
/// 需要另一侧的布局时显式选择左侧或右侧角位。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum ToastPlacement {
    /// 左上。
    TopLeft,
    /// 右上。
    TopRight,
    /// 左下。
    BottomLeft,
    /// 右下；默认。
    #[default]
    BottomRight,
}

impl ToastPlacement {
    /// overlay 的放置边：角位在窗口上方时向下展开，否则向上展开。
    pub(crate) const fn side(self) -> zenui_style::vocabulary::PlacementSide {
        match self {
            Self::TopLeft | Self::TopRight => zenui_style::vocabulary::PlacementSide::Bottom,
            Self::BottomLeft | Self::BottomRight => zenui_style::vocabulary::PlacementSide::Top,
        }
    }

    /// overlay 的交叉轴对齐：堆叠贴着窗口的物理左/右角。
    ///
    /// `Start`/`End` 是逻辑对齐，RTL 下会翻到另一侧；这里按 `direction`
    /// 取反，让命名中的物理角位在两种方向下保持不变。
    pub(crate) const fn align(
        self,
        direction: Direction,
    ) -> zenui_style::vocabulary::PlacementAlign {
        let left = matches!(self, Self::TopLeft | Self::BottomLeft);
        match (left, direction.is_rtl()) {
            (true, false) | (false, true) => zenui_style::vocabulary::PlacementAlign::Start,
            _ => zenui_style::vocabulary::PlacementAlign::End,
        }
    }
}

/// toast 的状态变体；只影响强调色与默认礼貌级别，不改变优先级。
///
/// `Danger` 的默认礼貌级别是 `Assertive`，其余是 `Polite`；
/// [`ToastRequest::politeness`] 可以显式覆盖。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[non_exhaustive]
pub enum ToastVariant {
    /// 一般信息；默认。
    #[default]
    Info,
    /// 成功。
    Success,
    /// 警告。
    Warning,
    /// 破坏性或失败。
    Danger,
}

impl ToastVariant {
    /// 强调色 token。
    pub(crate) const fn color(self) -> zenui_style::token::ColorToken {
        match self {
            Self::Info => zenui_style::token::ColorToken::Info,
            Self::Success => zenui_style::token::ColorToken::Success,
            Self::Warning => zenui_style::token::ColorToken::Warning,
            Self::Danger => zenui_style::token::ColorToken::Destructive,
        }
    }

    /// 变体对应的默认礼貌级别：危险通知立即播报。
    pub(crate) const fn default_politeness(self) -> ToastPoliteness {
        match self {
            Self::Danger => ToastPoliteness::Assertive,
            Self::Info | Self::Success | Self::Warning => ToastPoliteness::Polite,
        }
    }
}

/// toast 上的一个动作按钮。
#[derive(Clone)]
pub struct ToastAction {
    label: String,
    handler: Rc<dyn Fn()>,
}

impl ToastAction {
    /// 用按钮文本与可重复调用的处理器构造。
    pub fn new(label: impl Into<String>, handler: impl Fn() + 'static) -> Self {
        Self {
            label: label.into(),
            handler: Rc::new(handler),
        }
    }

    /// 按钮文本。
    pub fn label(&self) -> &str {
        &self.label
    }

    /// 调用处理器。
    pub fn call(&self) {
        (self.handler)();
    }
}

impl fmt::Debug for ToastAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToastAction")
            .field("label", &self.label)
            .finish_non_exhaustive()
    }
}

/// 一条 toast 的显示请求。
///
/// 标题必填；描述、动作、变体、超时、优先级、礼貌级别与去重键可选。超时
/// 默认 [`ToastConfig::DEFAULT_TIMEOUT`](zenui_behavior::toast::ToastConfig::DEFAULT_TIMEOUT)；
/// [`ToastRequest::persistent`] 表示常驻直到显式关闭。
#[derive(Clone, Debug)]
pub struct ToastRequest {
    pub(crate) title: String,
    pub(crate) description: Option<String>,
    pub(crate) variant: ToastVariant,
    pub(crate) timeout: Option<Duration>,
    pub(crate) priority: ToastPriority,
    pub(crate) politeness: Option<ToastPoliteness>,
    pub(crate) dedupe: Option<String>,
    pub(crate) action: Option<ToastAction>,
}

impl ToastRequest {
    /// 以标题创建请求，其余字段取默认值。
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            description: None,
            variant: ToastVariant::Info,
            timeout: Some(ToastConfig::<()>::DEFAULT_TIMEOUT),
            priority: ToastPriority::Normal,
            politeness: None,
            dedupe: None,
            action: None,
        }
    }

    /// 设置描述文本。
    #[must_use]
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// 设置状态变体。
    #[must_use]
    pub fn variant(mut self, variant: ToastVariant) -> Self {
        self.variant = variant;
        self
    }

    /// 设置自动消失时间。
    #[must_use]
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// 常驻，直到显式关闭或窗口生命周期事件。
    #[must_use]
    pub fn persistent(mut self) -> Self {
        self.timeout = None;
        self
    }

    /// 设置可见名额的优先级。
    #[must_use]
    pub fn priority(mut self, priority: ToastPriority) -> Self {
        self.priority = priority;
        self
    }

    /// 覆盖由变体推导的实时区域礼貌级别。
    #[must_use]
    pub fn politeness(mut self, politeness: ToastPoliteness) -> Self {
        self.politeness = Some(politeness);
        self
    }

    /// 设置同键去重键。
    #[must_use]
    pub fn dedupe(mut self, key: impl Into<String>) -> Self {
        self.dedupe = Some(key.into());
        self
    }

    /// 设置动作按钮。
    #[must_use]
    pub fn action(mut self, action: ToastAction) -> Self {
        self.action = Some(action);
        self
    }

    /// 标题文本。
    pub fn title(&self) -> &str {
        &self.title
    }
}

/// 队列级选项。
///
/// 可见上限决定同时显示的 lane 数；超过上限的 toast 排队等待晋升。上限
/// 夹在 `1..=8`：每个 lane 是一个独立的实时区域分支，更多 lane 不再有
/// 可读性收益。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToastOptions {
    max_visible: usize,
    placement: ToastPlacement,
    direction: Direction,
}

impl ToastOptions {
    /// lane 数上限。
    pub const MAX_VISIBLE: usize = 8;

    /// 默认可见上限，与 C09 队列一致。
    pub const DEFAULT_MAX_VISIBLE: usize = ToastQueueConfig::DEFAULT_MAX_VISIBLE;

    /// 用可见上限与角位创建选项；零按 1、超过上限按 8 处理。
    pub const fn new(max_visible: usize, placement: ToastPlacement) -> Self {
        Self {
            max_visible: if max_visible == 0 {
                1
            } else if max_visible > Self::MAX_VISIBLE {
                Self::MAX_VISIBLE
            } else {
                max_visible
            },
            placement,
            direction: Direction::Ltr,
        }
    }

    /// 设置角位。
    #[must_use]
    pub const fn placement(mut self, placement: ToastPlacement) -> Self {
        self.placement = placement;
        self
    }

    /// 设置逻辑方向；必须与窗口方向一致。
    ///
    /// 它只影响命名中的物理角位映射到逻辑 `start`/`end` 对齐，不改变
    /// 角位本身。
    #[must_use]
    pub const fn direction(mut self, direction: Direction) -> Self {
        self.direction = direction;
        self
    }

    /// 逻辑方向。
    pub const fn direction_value(self) -> Direction {
        self.direction
    }

    /// 可见上限。
    pub const fn max_visible(self) -> usize {
        self.max_visible
    }

    /// 角位。
    pub const fn placement_value(self) -> ToastPlacement {
        self.placement
    }

    /// C09 队列配置。
    pub(crate) const fn queue_config(self) -> ToastQueueConfig {
        ToastQueueConfig::new(self.max_visible)
    }
}

impl Default for ToastOptions {
    fn default() -> Self {
        Self::new(Self::DEFAULT_MAX_VISIBLE, ToastPlacement::default())
    }
}
