//! `ResizableSplit` 的公开值模型、回调与选项。

use std::fmt;
use std::rc::Rc;

use zenui_runtime::{Memo, Once, Signal};
use zenui_style::{Direction, Length};

use crate::control::BoolProp;

/// 分栏的轴向。
///
/// `Horizontal` 的两个窗格左右排列，分隔条是竖直的；`Vertical` 的两个窗格
/// 上下排列，分隔条是水平的。比例始终表示起始窗格（LTR 的左窗格、垂直的
/// 上窗格）在主轴上占整条分栏的比例。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SplitOrientation {
    /// 窗格左右排列，分隔条竖直。
    #[default]
    Horizontal,
    /// 窗格上下排列，分隔条水平。
    Vertical,
}

impl SplitOrientation {
    /// 分隔条自身的语义方向；与窗格的排列轴相反。
    pub(super) const fn divider_orientation(self) -> &'static str {
        match self {
            Self::Horizontal => "vertical",
            Self::Vertical => "horizontal",
        }
    }
}

/// 起始窗格的比例来源。
///
/// `Uncontrolled` 由组件持有并在交互中提交；`Controlled` 的 signal 与
/// `Computed` 的 memo 是唯一权威，组件只经 `on_change` 提议新比例。受控分支
/// 不接受本地写入，外部读源变化直接成为新的可见比例。
#[derive(Clone, Debug)]
pub enum SplitRatio {
    /// 组件内部持有的初始比例。
    Uncontrolled(f32),
    /// 外部 signal 是比例权威。
    Controlled(Signal<f32>),
    /// 外部派生值是比例权威。
    Computed(Memo<f32>),
}

impl SplitRatio {
    /// 挂载时的原始比例；受控来源在这里注册初始依赖。
    pub(super) fn initial(&self) -> f32 {
        match self {
            Self::Uncontrolled(ratio) => *ratio,
            Self::Controlled(signal) => signal.get(),
            Self::Computed(memo) => memo.get(),
        }
    }
}

impl From<f32> for SplitRatio {
    fn from(ratio: f32) -> Self {
        Self::Uncontrolled(ratio)
    }
}

impl From<Once<f32>> for SplitRatio {
    fn from(ratio: Once<f32>) -> Self {
        Self::Uncontrolled(ratio.into_inner())
    }
}

impl From<Signal<f32>> for SplitRatio {
    fn from(signal: Signal<f32>) -> Self {
        Self::Controlled(signal)
    }
}

impl From<Memo<f32>> for SplitRatio {
    fn from(memo: Memo<f32>) -> Self {
        Self::Computed(memo)
    }
}

/// 比例变化回调。
///
/// 指针拖动在比例实际改变后调用一次；键盘、双击复位与辅助技术写入是离散
/// 操作，每次实际改变后调用一次。受控模式下它只接收提案。
#[derive(Clone)]
pub struct SplitHandler(Rc<dyn Fn(f32)>);

impl SplitHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(f32) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次。
    pub fn call(&self, ratio: f32) {
        (self.0)(ratio);
    }
}

impl<F: Fn(f32) + 'static> From<F> for SplitHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for SplitHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SplitHandler")
    }
}

/// `ResizableSplit` 的共享选项。
///
/// 选项用链式 setter 构造；未设置的字段取主题中立默认值。比例边界与键盘
/// 步长都以整条分栏为 1；`direction` 必须与窗口环境方向一致，它决定水平
/// 分栏的指针位移方向与左右方向键的增减。
#[derive(Clone)]
pub struct SplitOptions {
    orientation: SplitOrientation,
    direction: Direction,
    min_ratio: f32,
    max_ratio: f32,
    step: f32,
    reset_ratio: Option<f32>,
    disabled: BoolProp,
    width: Option<Length>,
    height: Option<Length>,
}

impl Default for SplitOptions {
    fn default() -> Self {
        Self {
            orientation: SplitOrientation::Horizontal,
            direction: Direction::Ltr,
            min_ratio: 0.0,
            max_ratio: 1.0,
            step: 0.05,
            reset_ratio: None,
            disabled: BoolProp::from(false),
            width: None,
            height: None,
        }
    }
}

impl fmt::Debug for SplitOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SplitOptions")
            .field("orientation", &self.orientation)
            .field("direction", &self.direction)
            .field("min_ratio", &self.min_ratio)
            .field("max_ratio", &self.max_ratio)
            .field("step", &self.step)
            .field("reset_ratio", &self.reset_ratio)
            .field("disabled", &self.disabled)
            .field("width", &self.width)
            .field("height", &self.height)
            .finish()
    }
}

impl SplitOptions {
    /// 全部使用默认值的选项：水平、LTR、0–1、步长 0.05、无固定尺寸。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置窗格排列轴。
    #[must_use]
    pub const fn orientation(mut self, orientation: SplitOrientation) -> Self {
        self.orientation = orientation;
        self
    }

    /// 设置方向；必须与窗口环境方向一致。
    #[must_use]
    pub const fn direction(mut self, direction: Direction) -> Self {
        self.direction = direction;
        self
    }

    /// 设置起始窗格的最小比例；`0` 允许窗格完全收起。
    #[must_use]
    pub const fn min_ratio(mut self, min_ratio: f32) -> Self {
        self.min_ratio = min_ratio;
        self
    }

    /// 设置起始窗格的最大比例；`1` 允许结束窗格完全收起。
    #[must_use]
    pub const fn max_ratio(mut self, max_ratio: f32) -> Self {
        self.max_ratio = max_ratio;
        self
    }

    /// 设置方向键、Home/End 使用的比例步长；必须是有限正数。
    #[must_use]
    pub const fn step(mut self, step: f32) -> Self {
        self.step = step;
        self
    }

    /// 设置双击分隔条或按 `Enter` 复位到的比例。
    ///
    /// 未设置时复位到挂载时的比例；见 `ResizableSplit` 的复位策略。
    #[must_use]
    pub const fn reset_ratio(mut self, reset_ratio: f32) -> Self {
        self.reset_ratio = Some(reset_ratio);
        self
    }

    /// 设置禁用读源；禁用时拒绝指针、键盘与辅助技术写入。
    #[must_use]
    pub fn disabled(mut self, disabled: impl Into<BoolProp>) -> Self {
        self.disabled = disabled.into();
        self
    }

    /// 给分栏根设置固定宽度；水平分栏通常需要确定的宽度。
    #[must_use]
    pub const fn width(mut self, width: Length) -> Self {
        self.width = Some(width);
        self
    }

    /// 给分栏根设置固定高度；垂直分栏需要确定的高度，百分比窗格才有参照。
    #[must_use]
    pub const fn height(mut self, height: Length) -> Self {
        self.height = Some(height);
        self
    }

    /// 窗格排列轴。
    pub(super) const fn get_orientation(&self) -> SplitOrientation {
        self.orientation
    }

    /// 方向。
    pub(super) const fn get_direction(&self) -> Direction {
        self.direction
    }

    /// 起始窗格最小比例。
    pub(super) const fn get_min_ratio(&self) -> f32 {
        self.min_ratio
    }

    /// 起始窗格最大比例。
    pub(super) const fn get_max_ratio(&self) -> f32 {
        self.max_ratio
    }

    /// 键盘步长。
    pub(super) const fn get_step(&self) -> f32 {
        self.step
    }

    /// 双击复位比例；未设置时为挂载时的比例。
    pub(super) const fn get_reset_ratio(&self) -> Option<f32> {
        self.reset_ratio
    }

    /// 禁用读源。
    pub(super) const fn get_disabled(&self) -> &BoolProp {
        &self.disabled
    }

    /// 固定宽度。
    pub(super) const fn get_width(&self) -> Option<Length> {
        self.width
    }

    /// 固定高度。
    pub(super) const fn get_height(&self) -> Option<Length> {
        self.height
    }

    /// 拒绝非有限边界、倒序边界、非正步长与越界复位值。
    pub(super) fn validate(&self) -> Result<(), zenui_runtime::MountError> {
        let component = zenui_runtime::MountError::Component("ResizableSplit");
        if !(self.min_ratio.is_finite()
            && self.max_ratio.is_finite()
            && self.step.is_finite()
            && self.min_ratio >= 0.0
            && self.max_ratio <= 1.0
            && self.min_ratio <= self.max_ratio
            && self.step > 0.0)
        {
            return Err(component);
        }
        if let Some(reset) = self.reset_ratio
            && (!reset.is_finite() || reset < self.min_ratio || reset > self.max_ratio)
        {
            return Err(component);
        }
        if [self.width, self.height]
            .into_iter()
            .flatten()
            .any(|length| length.fixed() < 0)
        {
            return Err(component);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_horizontal_ltr_and_unbounded() {
        let options = SplitOptions::default();
        assert_eq!(options.get_orientation(), SplitOrientation::Horizontal);
        assert_eq!(options.get_direction(), Direction::Ltr);
        assert_eq!(options.get_min_ratio(), 0.0);
        assert_eq!(options.get_max_ratio(), 1.0);
        assert_eq!(options.get_step(), 0.05);
        assert!(options.get_reset_ratio().is_none());
        assert!(options.validate().is_ok());
    }

    #[test]
    fn invalid_bounds_and_steps_are_rejected() {
        assert!(
            SplitOptions::new()
                .min_ratio(0.6)
                .max_ratio(0.4)
                .validate()
                .is_err()
        );
        assert!(SplitOptions::new().min_ratio(f32::NAN).validate().is_err());
        assert!(SplitOptions::new().max_ratio(1.5).validate().is_err());
        assert!(SplitOptions::new().step(0.0).validate().is_err());
        assert!(SplitOptions::new().step(-0.1).validate().is_err());
        assert!(
            SplitOptions::new()
                .min_ratio(0.2)
                .reset_ratio(0.1)
                .validate()
                .is_err()
        );
    }

    #[test]
    fn the_divider_orientation_is_opposite_the_split_axis() {
        assert_eq!(
            SplitOrientation::Horizontal.divider_orientation(),
            "vertical"
        );
        assert_eq!(
            SplitOrientation::Vertical.divider_orientation(),
            "horizontal"
        );
    }
}
