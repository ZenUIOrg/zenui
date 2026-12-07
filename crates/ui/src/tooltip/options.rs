//! tooltip / hover card 的延迟、交互内容、放置与禁用选项。
//!
//! 选项在 [`TooltipController`](super::TooltipController) 构造时固定；组件按同一
//! 份选项渲染触发器与锚定面板。放置值直接使用 B03 的
//! `side`/`align`/`offset`/`collision` 词汇，组件不重新计算几何；延迟是行为
//! 的一次性计时器输入，组件不读系统时间。
//!
//! 两个预设对应界面层的两个组件：默认是纯 tooltip（内容不可交互、指针离开
//! 立即关闭），[`TooltipOptions::hover_card`] 是 hover card（内容可交互、跨
//! 间隙关闭使用宽限）。组件函数按预设校验配置，避免把交互内容投影成纯提示
//! 或反之。

use std::time::Duration;

use zenui_style::vocabulary::{CollisionPolicy, PlacementAlign, PlacementSide};

/// 一个 tooltip / hover card 的延迟、内容与放置配置。
///
/// 默认值：
///
/// | 字段 | 默认 |
/// | --- | --- |
/// | 打开延迟 | 500 毫秒（悬停与焦点共用） |
/// | 关闭宽限 | 0（指针离开立即关闭） |
/// | 交互内容 | `false`（纯 tooltip） |
/// | 焦点打开 | `true` |
/// | 禁用 | `false` |
/// | 放置边 / 对齐 | `top` / `center` |
/// | 主轴间距 | 4 逻辑点 |
/// | 碰撞策略 | `flip`；声明箭头时挂载固定为 `clamp` |
/// | 方向箭头 | 开 |
/// | 进入/退出动画 | 开（renderer 在 reduced motion 时跳过） |
#[derive(Clone, Debug, PartialEq)]
pub struct TooltipOptions {
    pub(crate) open_delay: Duration,
    pub(crate) close_delay: Duration,
    pub(crate) interactive: bool,
    pub(crate) focus_open: bool,
    pub(crate) disabled: bool,
    pub(crate) side: PlacementSide,
    pub(crate) align: PlacementAlign,
    pub(crate) offset: f32,
    pub(crate) collision: CollisionPolicy,
    pub(crate) arrow: bool,
    pub(crate) enter_motion: bool,
    pub(crate) exit_motion: bool,
}

impl Default for TooltipOptions {
    fn default() -> Self {
        Self {
            open_delay: Duration::from_millis(500),
            close_delay: Duration::ZERO,
            interactive: false,
            focus_open: true,
            disabled: false,
            // tooltip 传统上出现在触发器上方；空间不足时由场景翻转到对侧。
            side: PlacementSide::Top,
            align: PlacementAlign::Center,
            offset: 4.0,
            collision: CollisionPolicy::Flip,
            arrow: true,
            enter_motion: true,
            exit_motion: true,
        }
    }
}

impl TooltipOptions {
    /// hover card 预设：内容可交互，指针跨越锚点—内容间隙时使用 150 毫秒
    /// 关闭宽限。
    ///
    /// 行为与纯 tooltip 相同，区别只在内容指针/焦点事件参与保持，以及离开
    /// 锚点后不立即关闭。宽限必须长于指针跨越间隙的时间；进入锚点或内容会
    /// 取消待关闭。
    #[must_use]
    pub fn hover_card() -> Self {
        Self {
            interactive: true,
            close_delay: Duration::from_millis(150),
            ..Self::default()
        }
    }

    /// 设置打开延迟；悬停与焦点打开共用同一条计时器。零延迟在下一次
    /// runtime tick 打开，而不是在输入事件内打开。
    #[must_use]
    pub fn open_delay(mut self, delay: Duration) -> Self {
        self.open_delay = delay;
        self
    }

    /// 设置关闭宽限；零表示指针离开锚点立即关闭。
    #[must_use]
    pub fn close_delay(mut self, delay: Duration) -> Self {
        self.close_delay = delay;
        self
    }

    /// 声明内容是否可交互。
    ///
    /// 只有交互内容上的指针/焦点事件会取消待关闭；纯 tooltip 忽略它们，
    /// 指针离开锚点即关闭。`HoverCard` 组件要求该值为 `true`。
    #[must_use]
    pub fn interactive(mut self, interactive: bool) -> Self {
        self.interactive = interactive;
        self
    }

    /// 设置锚点获得焦点时是否按打开延迟打开。
    #[must_use]
    pub fn focus_open(mut self, open: bool) -> Self {
        self.focus_open = open;
        self
    }

    /// 设置初始禁用；禁用时触发器不接收指针与焦点，行为也不安排计时器。
    ///
    /// 动态禁用使用
    /// [`TooltipController::set_disabled`](super::TooltipController::set_disabled)：
    /// 重新启用不会让已经悬停或聚焦的锚点自动打开，必须重新进入或聚焦。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 设置首选放置边；物理边（`Top`/`Bottom`/`Left`/`Right`）不随 RTL 镜像，
    /// 逻辑边（`Start`/`End`/`InlineStart`/`InlineEnd`）在 RTL 下按书写方向镜像。
    #[must_use]
    pub fn side(mut self, side: PlacementSide) -> Self {
        self.side = side;
        self
    }

    /// 设置交叉轴对齐；逻辑对齐，RTL 下 start/end 翻转。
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

    /// 设置空间不足时的碰撞策略；`flip` 在主轴空间不足时翻转到对侧。
    ///
    /// 声明箭头时挂载固定使用 `clamp`：箭头不读取已解析的翻转结果，请求
    /// 边必须保持稳定。关闭箭头后这里配置的策略才生效。
    #[must_use]
    pub fn collision(mut self, collision: CollisionPolicy) -> Self {
        self.collision = collision;
        self
    }

    /// 是否在面板内绘制指向锚点的方向箭头。
    ///
    /// 箭头是内容之前的装饰图标，贴物理锚点边，不读取锚点几何也不参与
    /// 辅助功能语义。声明箭头时挂载把碰撞策略固定为 `clamp`，让请求的
    /// 放置边就是解析后的边；需要翻转时关闭箭头。
    #[must_use]
    pub fn arrow(mut self, arrow: bool) -> Self {
        self.arrow = arrow;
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

    /// 打开延迟。
    pub const fn open_delay_value(&self) -> Duration {
        self.open_delay
    }

    /// 关闭宽限。
    pub const fn close_delay_value(&self) -> Duration {
        self.close_delay
    }

    /// 内容是否可交互。
    pub const fn is_interactive(&self) -> bool {
        self.interactive
    }

    /// 锚点焦点是否打开。
    pub const fn opens_on_focus(&self) -> bool {
        self.focus_open
    }

    /// 是否初始禁用。
    pub const fn is_disabled(&self) -> bool {
        self.disabled
    }

    /// 首选放置边。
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

    /// 是否绘制方向箭头。
    pub const fn has_arrow(&self) -> bool {
        self.arrow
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
        let options = TooltipOptions::default();
        assert_eq!(options.open_delay_value(), Duration::from_millis(500));
        assert_eq!(options.close_delay_value(), Duration::ZERO);
        assert!(!options.is_interactive());
        assert!(options.opens_on_focus());
        assert!(!options.is_disabled());
        assert_eq!(options.side_value(), PlacementSide::Top);
        assert_eq!(options.align_value(), PlacementAlign::Center);
        assert_eq!(options.offset_value(), 4.0);
        assert_eq!(options.collision_value(), CollisionPolicy::Flip);
        assert!(options.has_arrow());
        assert!(options.has_enter_motion());
        assert!(options.has_exit_motion());
    }

    #[test]
    fn the_hover_card_preset_is_interactive_with_a_cross_gap_delay() {
        let options = TooltipOptions::hover_card();
        assert!(options.is_interactive());
        assert_eq!(options.close_delay_value(), Duration::from_millis(150));
        assert_eq!(
            options.open_delay_value(),
            TooltipOptions::default().open_delay_value()
        );
    }

    #[test]
    fn builders_override_only_their_field() {
        let options = TooltipOptions::default()
            .open_delay(Duration::from_millis(20))
            .close_delay(Duration::from_millis(30))
            .interactive(true)
            .focus_open(false)
            .disabled(true)
            .side(PlacementSide::Bottom)
            .align(PlacementAlign::End)
            .offset(-4.0)
            .collision(CollisionPolicy::Clamp)
            .arrow(false)
            .enter_motion(false)
            .exit_motion(false);
        assert_eq!(options.open_delay_value(), Duration::from_millis(20));
        assert_eq!(options.close_delay_value(), Duration::from_millis(30));
        assert!(options.is_interactive());
        assert!(!options.opens_on_focus());
        assert!(options.is_disabled());
        assert_eq!(options.side_value(), PlacementSide::Bottom);
        assert_eq!(options.align_value(), PlacementAlign::End);
        assert_eq!(
            options.offset_value(),
            0.0,
            "negative offsets clamp to zero"
        );
        assert_eq!(options.collision_value(), CollisionPolicy::Clamp);
        assert!(!options.has_arrow());
        assert!(!options.has_enter_motion());
        assert!(!options.has_exit_motion());
    }
}
