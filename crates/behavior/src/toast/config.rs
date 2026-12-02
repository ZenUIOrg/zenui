//! toast 标识、单条配置与队列策略。

use std::time::Duration;

use zenui_style::vocabulary::Role;

/// 一条 toast 的稳定标识。
///
/// 标识在队列内单调分配，永不复用；关闭、超时或驱逐之后旧标识一直 stale。
/// 标识与内核计时器一一对应，因此取值空间是 `u32`：耗尽后新的入队事件被
/// 忽略，不会回绕去命中已关闭的条目。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct ToastId(u32);

impl ToastId {
    /// 队列内分配的数值；用于诊断与日志，不承诺跨队列唯一。
    pub const fn value(self) -> u32 {
        self.0
    }

    pub(crate) const fn new(value: u32) -> Self {
        Self(value)
    }
}

/// toast 的优先级。
///
/// 优先级只影响可见名额的准入与驱逐：可见项始终按入队顺序呈现。数值越大越
/// 强，同一优先级按入队顺序比较。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
#[non_exhaustive]
pub enum ToastPriority {
    /// 低优先级；可见名额满时最先被驱逐。
    Low,
    /// 默认优先级。
    #[default]
    Normal,
    /// 高优先级；可见名额满时驱逐更弱的最旧可见项。
    High,
}

/// toast 的实时区域礼貌级别。
///
/// 适配器把它投射为语义角色：`Polite` 对应 `status`，`Assertive` 对应
/// `alert`。渲染器按角色派生 `LiveSetting` 并发出实时区域事件；行为本身不
/// 写辅助功能树。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[non_exhaustive]
pub enum ToastPoliteness {
    /// 等待读屏空闲后播报；适合普通状态通知。
    #[default]
    Polite,
    /// 立即播报；只用于需要用户马上注意的通知。
    Assertive,
}

impl ToastPoliteness {
    /// 对应的语义角色。
    pub const fn role(self) -> Role {
        match self {
            Self::Polite => Role::Status,
            Self::Assertive => Role::Alert,
        }
    }
}

/// 一条 toast 的入队配置。
///
/// 配置在入队时固定；去重替换会刷新超时、优先级与礼貌级别，但保留既有条目
/// 的标识与目标。默认值：
///
/// | 字段 | 默认 |
/// | --- | --- |
/// | 超时 | [`ToastConfig::DEFAULT_TIMEOUT`]（5 秒） |
/// | 优先级 | [`ToastPriority::Normal`] |
/// | 礼貌级别 | [`ToastPoliteness::Polite`] |
/// | 去重键 | 无（不参与去重） |
///
/// `timeout` 是 `Option<Duration>`：`None` 表示常驻，直到显式关闭或窗口
/// 生命周期事件；`Some(Duration::ZERO)` 是合法的零延迟，在安排后的下一次
/// 计时器轮询到期。
#[derive(Clone, Debug, PartialEq)]
pub struct ToastConfig<T> {
    pub(crate) target: T,
    pub(crate) timeout: Option<Duration>,
    pub(crate) priority: ToastPriority,
    pub(crate) politeness: ToastPoliteness,
    pub(crate) dedupe: Option<String>,
}

impl<T> ToastConfig<T> {
    /// 默认自动消失时间。
    pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

    /// 以命令目标创建配置；其余字段取默认值。
    ///
    /// `target` 是适配器识别一条 toast 的句柄，通常是 `ElementRef`；行为只会
    /// 把它原样放进 `Open`/`Close` 命令。
    pub fn new(target: T) -> Self {
        Self {
            target,
            timeout: Some(Self::DEFAULT_TIMEOUT),
            priority: ToastPriority::Normal,
            politeness: ToastPoliteness::Polite,
            dedupe: None,
        }
    }

    /// 设置自动消失时间；零延迟在安排后的下一次轮询到期。
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// 常驻，直到显式关闭或窗口生命周期事件。
    #[must_use]
    pub fn persistent(mut self) -> Self {
        self.timeout = None;
        self
    }

    /// 设置优先级。
    #[must_use]
    pub fn with_priority(mut self, priority: ToastPriority) -> Self {
        self.priority = priority;
        self
    }

    /// 设置实时区域礼貌级别。
    #[must_use]
    pub fn with_politeness(mut self, politeness: ToastPoliteness) -> Self {
        self.politeness = politeness;
        self
    }

    /// 设置去重键；与队列内的同键 toast 按 [`ToastQueueConfig::dedupe`] 处理。
    #[must_use]
    pub fn with_dedupe(mut self, key: impl Into<String>) -> Self {
        self.dedupe = Some(key.into());
        self
    }

    /// 命令目标。
    pub fn target(&self) -> &T {
        &self.target
    }

    /// 自动消失时间；`None` 表示常驻。
    pub const fn timeout(&self) -> Option<Duration> {
        self.timeout
    }

    /// 优先级。
    pub const fn priority(&self) -> ToastPriority {
        self.priority
    }

    /// 实时区域礼貌级别。
    pub const fn politeness(&self) -> ToastPoliteness {
        self.politeness
    }

    /// 去重键。
    pub fn dedupe(&self) -> Option<&str> {
        self.dedupe.as_deref()
    }
}

/// 同键 toast 的去重策略。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[non_exhaustive]
pub enum ToastDedupe {
    /// 丢弃新的同键 toast；既有条目完全不变。
    Ignore,
    /// 刷新既有条目：重置超时并按新配置更新优先级、礼貌级别与去重键；保留
    /// 既有标识与目标，不产生第二条 `Open`/`Close`。排队中的条目保持排队。
    #[default]
    Replace,
}

/// 队列级配置。
///
/// 可见上限是队列的准入容量：隐藏或待晋升的 toast 不占名额。配置在行为
/// 定义构造时固定。
///
/// | 字段 | 默认 |
/// | --- | --- |
/// | 可见上限 | [`ToastQueueConfig::DEFAULT_MAX_VISIBLE`]（5） |
/// | 去重策略 | [`ToastDedupe::Replace`] |
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToastQueueConfig {
    max_visible: usize,
    dedupe: ToastDedupe,
}

impl ToastQueueConfig {
    /// 默认可见上限。
    pub const DEFAULT_MAX_VISIBLE: usize = 5;

    /// 用可见上限创建配置；零按 1 处理，避免把队列变成只进不出的黑洞。
    pub const fn new(max_visible: usize) -> Self {
        Self {
            max_visible: if max_visible == 0 { 1 } else { max_visible },
            dedupe: ToastDedupe::Replace,
        }
    }

    /// 设置同键去重策略。
    #[must_use]
    pub const fn with_dedupe(mut self, dedupe: ToastDedupe) -> Self {
        self.dedupe = dedupe;
        self
    }

    /// 可见上限；至少为 1。
    pub const fn max_visible(&self) -> usize {
        self.max_visible
    }

    /// 同键去重策略。
    pub const fn dedupe(&self) -> ToastDedupe {
        self.dedupe
    }
}

impl Default for ToastQueueConfig {
    fn default() -> Self {
        Self::new(Self::DEFAULT_MAX_VISIBLE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_visibility_is_clamped_to_one() {
        assert_eq!(ToastQueueConfig::new(0).max_visible(), 1);
        assert_eq!(ToastQueueConfig::new(3).max_visible(), 3);
    }

    #[test]
    fn toast_defaults_are_stable() {
        let config = ToastConfig::new("toast");
        assert_eq!(config.target(), &"toast");
        assert_eq!(config.timeout(), Some(Duration::from_secs(5)));
        assert_eq!(config.priority(), ToastPriority::Normal);
        assert_eq!(config.politeness(), ToastPoliteness::Polite);
        assert_eq!(config.dedupe(), None);
        assert_eq!(ToastQueueConfig::default().max_visible(), 5);
        assert_eq!(ToastQueueConfig::default().dedupe(), ToastDedupe::Replace);
    }

    #[test]
    fn builders_override_only_their_field() {
        let config = ToastConfig::new(7)
            .with_timeout(Duration::from_millis(20))
            .with_priority(ToastPriority::High)
            .with_politeness(ToastPoliteness::Assertive)
            .with_dedupe("saved");
        assert_eq!(config.timeout(), Some(Duration::from_millis(20)));
        assert_eq!(config.priority(), ToastPriority::High);
        assert_eq!(config.politeness(), ToastPoliteness::Assertive);
        assert_eq!(config.dedupe(), Some("saved"));
        assert_eq!(config.persistent().timeout(), None);
    }

    #[test]
    fn politeness_maps_to_the_live_region_roles() {
        assert_eq!(ToastPoliteness::Polite.role(), Role::Status);
        assert_eq!(ToastPoliteness::Assertive.role(), Role::Alert);
    }

    #[test]
    fn priorities_order_from_low_to_high() {
        assert!(ToastPriority::Low < ToastPriority::Normal);
        assert!(ToastPriority::Normal < ToastPriority::High);
        assert_eq!(ToastPriority::default(), ToastPriority::Normal);
    }
}
