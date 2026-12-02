//! 滑块值范围、步进、轨道几何与单/范围值。

use std::fmt;

use zenui_view::Point;

use super::auto_scroll::DragAxis;

/// 范围滑块的 thumb 身份。
///
/// 单选滑块只有一个 thumb，键盘与指针都使用 [`SliderThumb::Lower`]；
/// 范围滑块用同一对值表达两个可独立调整的端点。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SliderThumb {
    /// 较低（起点侧）的值。
    Lower,
    /// 较高（终点侧）的值。
    Upper,
}

/// 值范围构造失败。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ValueRangeError {
    /// 边界或步长不是有限数，或跨度溢出。
    NotFinite,
    /// 最小值大于最大值。
    Inverted,
    /// 步长不是正数。
    StepNotPositive,
}

impl fmt::Display for ValueRangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFinite => f.write_str("value range must be finite"),
            Self::Inverted => f.write_str("value range minimum exceeds maximum"),
            Self::StepNotPositive => f.write_str("value range step must be positive"),
        }
    }
}

impl std::error::Error for ValueRangeError {}

/// 滑块的闭区间、显式步长与量化规则。
///
/// 所有值都按 `min + round((value - min) / step) * step` 量化，再夹到
/// `[min, max]`。两端点始终可达：输入恰好等于 `max` 时保留 `max`，即使它
/// 不是步长的整数倍。`min == max` 是合法退化范围，所有输入都收敛到该值。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ValueRange {
    min: f64,
    max: f64,
    step: f64,
}

impl ValueRange {
    /// 构造值范围。
    ///
    /// # Errors
    ///
    /// 边界或步长不是有限数、跨度溢出、`min > max` 或 `step <= 0` 时返回
    /// 对应错误；`min == max` 合法。
    pub fn new(min: f64, max: f64, step: f64) -> Result<Self, ValueRangeError> {
        if !(min.is_finite() && max.is_finite() && step.is_finite() && (max - min).is_finite()) {
            return Err(ValueRangeError::NotFinite);
        }
        if min > max {
            return Err(ValueRangeError::Inverted);
        }
        if step <= 0.0 {
            return Err(ValueRangeError::StepNotPositive);
        }
        Ok(Self { min, max, step })
    }

    /// 最小值。
    pub const fn min(self) -> f64 {
        self.min
    }

    /// 最大值。
    pub const fn max(self) -> f64 {
        self.max
    }

    /// 步长。
    pub const fn step(self) -> f64 {
        self.step
    }

    /// 量化并夹到闭区间；非有限输入收敛到最近的端点。
    pub fn snap(self, value: f64) -> f64 {
        if self.max <= self.min {
            return self.min;
        }
        if !value.is_finite() {
            return if value.is_sign_negative() {
                self.min
            } else {
                self.max
            };
        }
        let value = value.clamp(self.min, self.max);
        if value == self.min || value == self.max {
            return value;
        }
        let steps = ((value - self.min) / self.step).round();
        if !steps.is_finite() {
            return value;
        }
        let snapped = self.min + steps * self.step;
        if snapped.is_finite() {
            snapped.clamp(self.min, self.max)
        } else {
            value
        }
    }

    /// 以步长为单位移动并量化；零步返回量化后的当前值。
    pub fn shift(self, value: f64, steps: i64) -> f64 {
        if steps == 0 {
            return self.snap(value);
        }
        let shifted = value + steps as f64 * self.step;
        if shifted.is_finite() {
            self.snap(shifted)
        } else if steps.is_negative() {
            self.min
        } else {
            self.max
        }
    }

    /// 值在范围内的比例（0 是最小值，1 是最大值）。
    pub fn fraction(self, value: f64) -> f64 {
        let span = self.max - self.min;
        if span <= 0.0 || value.is_nan() {
            return 0.0;
        }
        ((value.clamp(self.min, self.max) - self.min) / span).clamp(0.0, 1.0)
    }

    /// 把比例映射成量化后的值；比例夹到 `[0, 1]`，端点返回精确的
    /// `min`/`max`。
    pub fn at_fraction(self, fraction: f64) -> f64 {
        if self.max <= self.min {
            return self.min;
        }
        let fraction = if fraction.is_nan() {
            0.0
        } else {
            fraction.clamp(0.0, 1.0)
        };
        if fraction <= 0.0 {
            return self.min;
        }
        if fraction >= 1.0 {
            return self.max;
        }
        self.snap(self.min + fraction * (self.max - self.min))
    }
}

/// 滑块轨道：最小值与最大值所在的物理位置。
///
/// 适配器按布局、方向与 RTL 把逻辑端点换算成窗口逻辑坐标后传入；行为只
/// 投影到声明轴上，不再翻转方向。`start` 对应最小值，`end` 对应最大值，
/// 两者可以反向（RTL 水平轨道通常 `start > end`）。零长度或非有限跨度的
/// 轨道不产生映射。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackGeometry {
    axis: DragAxis,
    start: f32,
    end: f32,
}

impl TrackGeometry {
    /// 用轴与最小/最大值的物理位置构造。
    pub const fn new(axis: DragAxis, start: f32, end: f32) -> Self {
        Self { axis, start, end }
    }

    /// 轨道轴。
    pub const fn axis(self) -> DragAxis {
        self.axis
    }

    /// 最小值所在位置。
    pub const fn start(self) -> f32 {
        self.start
    }

    /// 最大值所在位置。
    pub const fn end(self) -> f32 {
        self.end
    }

    /// 指针位置在轨道上的比例；越界夹到 `[0, 1]`。
    ///
    /// 零长度、非有限跨度或非有限坐标返回 `None`。
    pub fn fraction_at(self, point: Point) -> Option<f64> {
        let span = self.end - self.start;
        if !span.is_finite() || span == 0.0 {
            return None;
        }
        let coordinate = match self.axis {
            DragAxis::Horizontal => point.x(),
            DragAxis::Vertical => point.y(),
        };
        if !coordinate.is_finite() {
            return None;
        }
        let fraction = f64::from((coordinate - self.start) / span);
        if fraction.is_nan() {
            None
        } else {
            Some(fraction.clamp(0.0, 1.0))
        }
    }

    /// 比例对应的物理位置；只用于选择最近的 thumb。
    pub(super) fn position_of(self, fraction: f64) -> f32 {
        let fraction = fraction.clamp(0.0, 1.0) as f32;
        self.start + fraction * (self.end - self.start)
    }
}

/// 滑块的已提交值：单值或一对不可交叉的端点。
///
/// 范围值在构造与每次过渡中都保持 `lower <= upper`。端点相等是合法状态；
/// 拖动一个 thumb 越过另一个时，被拖动的 thumb 停在另一个上，而不是推动
/// 或交换。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SliderValues {
    /// 单值滑块。
    Single(f64),
    /// 范围滑块的两个端点。
    Range {
        /// 较低的值。
        lower: f64,
        /// 较高的值。
        upper: f64,
    },
}

impl SliderValues {
    /// 是否范围值。
    pub const fn is_range(self) -> bool {
        matches!(self, Self::Range { .. })
    }

    /// 单值；范围值返回 `None`。
    pub const fn single_value(self) -> Option<f64> {
        match self {
            Self::Single(value) => Some(value),
            Self::Range { .. } => None,
        }
    }

    /// 较低端点；单值返回该值。
    pub const fn lower(self) -> f64 {
        match self {
            Self::Single(value) => value,
            Self::Range { lower, .. } => lower,
        }
    }

    /// 较高端点；单值返回该值。
    pub const fn upper(self) -> f64 {
        match self {
            Self::Single(value) => value,
            Self::Range { upper, .. } => upper,
        }
    }

    /// 指定 thumb 的当前值；单选滑块两个 thumb 都是同一个值。
    pub const fn thumb_value(self, thumb: SliderThumb) -> f64 {
        match (self, thumb) {
            (Self::Single(value), _) => value,
            (Self::Range { lower, .. }, SliderThumb::Lower) => lower,
            (Self::Range { upper, .. }, SliderThumb::Upper) => upper,
        }
    }
}
