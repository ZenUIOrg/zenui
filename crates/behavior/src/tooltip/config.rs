//! tooltip / hover card 的内容目标、锚点、延迟与悬停意图配置。

use std::time::Duration;

/// 一个 tooltip 或 hover card 的配置。
///
/// `content` 是 overlay 内容的命令目标，`anchor` 是 trigger 身份；两者都只是
/// 适配器句柄，行为把它们原样放进 `Open`/`Close` 命令。放置边、对齐、偏移与
/// 碰撞策略属于 B03 的 `overlay` 属性，箭头几何由渲染场景从
/// `ResolvedPlacement` 派生；本配置不重复这些几何。
///
/// 默认值：
///
/// | 字段 | 默认 |
/// | --- | --- |
/// | 打开延迟 | [`TooltipConfig::DEFAULT_OPEN_DELAY`]（500 毫秒） |
/// | 关闭延迟 | 0（指针离开立即关闭） |
/// | 交互内容 | `false`（纯 tooltip） |
/// | 焦点打开 | `true` |
/// | 禁用 | `false` |
/// | 进入/退出动画 | `false`（适配器按主题与 reduced motion 声明） |
#[derive(Clone, Debug, PartialEq)]
pub struct TooltipConfig<T> {
    pub(crate) content: T,
    pub(crate) anchor: T,
    pub(crate) open_delay: Duration,
    pub(crate) close_delay: Duration,
    pub(crate) interactive: bool,
    pub(crate) open_on_focus: bool,
    pub(crate) disabled: bool,
    pub(crate) enter_motion: bool,
    pub(crate) exit_motion: bool,
}

impl<T> TooltipConfig<T> {
    /// 默认悬停/焦点延迟。
    pub const DEFAULT_OPEN_DELAY: Duration = Duration::from_millis(500);

    /// hover card 预设的跨间隙关闭宽限。
    pub const DEFAULT_HOVER_CARD_CLOSE_DELAY: Duration = Duration::from_millis(150);

    /// 以内容目标与锚点创建纯 tooltip 配置；其余字段取默认值。
    ///
    /// 纯 tooltip 的内容不接收指针，指针离开锚点立即关闭；焦点与 Escape
    /// 仍按默认策略关闭。
    pub fn new(content: T, anchor: T) -> Self {
        Self {
            content,
            anchor,
            open_delay: Self::DEFAULT_OPEN_DELAY,
            close_delay: Duration::ZERO,
            interactive: false,
            open_on_focus: true,
            disabled: false,
            enter_motion: false,
            exit_motion: false,
        }
    }

    /// 交互式 hover card 预设：指针可以进入内容，离开契约使用宽限。
    ///
    /// 关闭宽限必须长于指针跨越锚点与浮层间隙的时间；指针在宽限内进入
    /// 锚点或内容会取消关闭。
    pub fn hover_card(content: T, anchor: T) -> Self {
        Self::new(content, anchor)
            .with_interactive(true)
            .with_close_delay(Self::DEFAULT_HOVER_CARD_CLOSE_DELAY)
    }

    /// 设置打开延迟；悬停与焦点打开都使用它。零延迟在下一次计时器轮询
    /// 打开。
    #[must_use]
    pub fn with_open_delay(mut self, delay: Duration) -> Self {
        self.open_delay = delay;
        self
    }

    /// 设置关闭宽限；指针离开锚点或内容后等待该时长再关闭。
    ///
    /// 零表示立即关闭；此时 interactive 内容无法接收跨间隙的指针，纯
    /// tooltip 应保持零。
    #[must_use]
    pub fn with_close_delay(mut self, delay: Duration) -> Self {
        self.close_delay = delay;
        self
    }

    /// 声明内容是否可交互。
    ///
    /// 只有交互内容会取消关闭并让指针在内容内保持打开；纯 tooltip 忽略
    /// 内容指针事件，也从不让内容参与焦点保持。
    #[must_use]
    pub fn with_interactive(mut self, interactive: bool) -> Self {
        self.interactive = interactive;
        self
    }

    /// 设置锚点获得焦点时是否按打开延迟打开。
    #[must_use]
    pub fn with_focus_open(mut self, open: bool) -> Self {
        self.open_on_focus = open;
        self
    }

    /// 设置禁用；禁用的 tooltip 忽略悬停与焦点打开，并在启用中的浮层被
    /// 禁用时关闭。
    #[must_use]
    pub fn with_disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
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

    /// overlay 内容的命令目标。
    pub fn content(&self) -> &T {
        &self.content
    }

    /// trigger/锚点身份。
    pub fn anchor(&self) -> &T {
        &self.anchor
    }

    /// 打开延迟。
    pub const fn open_delay(&self) -> Duration {
        self.open_delay
    }

    /// 关闭宽限。
    pub const fn close_delay(&self) -> Duration {
        self.close_delay
    }

    /// 内容是否可交互。
    pub const fn is_interactive(&self) -> bool {
        self.interactive
    }

    /// 锚点焦点是否打开。
    pub const fn opens_on_focus(&self) -> bool {
        self.open_on_focus
    }

    /// 是否禁用。
    pub const fn is_disabled(&self) -> bool {
        self.disabled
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tooltip_defaults_are_stable() {
        let config = TooltipConfig::new("content", "anchor");
        assert_eq!(config.content(), &"content");
        assert_eq!(config.anchor(), &"anchor");
        assert_eq!(config.open_delay(), Duration::from_millis(500));
        assert_eq!(config.close_delay(), Duration::ZERO);
        assert!(!config.is_interactive());
        assert!(config.opens_on_focus());
        assert!(!config.is_disabled());
        assert!(!config.has_enter_motion());
        assert!(!config.has_exit_motion());
    }

    #[test]
    fn the_hover_card_preset_is_interactive_with_a_cross_gap_delay() {
        let config = TooltipConfig::hover_card("content", "anchor");
        assert!(config.is_interactive());
        assert_eq!(config.close_delay(), Duration::from_millis(150));
        assert_eq!(config.open_delay(), TooltipConfig::<()>::DEFAULT_OPEN_DELAY);
    }

    #[test]
    fn builders_override_only_their_field() {
        let config = TooltipConfig::new("content", "anchor")
            .with_open_delay(Duration::from_millis(20))
            .with_close_delay(Duration::from_millis(30))
            .with_interactive(true)
            .with_focus_open(false)
            .with_disabled(true)
            .with_enter_motion(true)
            .with_exit_motion(true);
        assert_eq!(config.open_delay(), Duration::from_millis(20));
        assert_eq!(config.close_delay(), Duration::from_millis(30));
        assert!(config.is_interactive());
        assert!(!config.opens_on_focus());
        assert!(config.is_disabled());
        assert!(config.has_enter_motion());
        assert!(config.has_exit_motion());
        assert_eq!(config.content(), &"content");
        assert_eq!(config.anchor(), &"anchor");
    }
}
