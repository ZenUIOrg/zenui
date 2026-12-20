//! CSS `filter` 类型化定点计算值（[`FilterOp`]）。
//!
//! 在 resolve 阶段把全部 10 个标准 CSS `<filter-function>` 一次性求值为零浮点、
//! 确定性 `Eq + Hash` 的定点数列表，使渲染器、damage 与效果树在帧路径上彻底免除
//! CSS 滤镜字符串重解析。

use super::types::{ColorRgba, FixedDeg, FixedFactor, FixedPx};

/// 单个 CSS `<filter-function>` 的定点计算值。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FilterOp {
    /// `blur(<length>)`（标准差 σ ≥ 0，定点像素）。
    Blur(FixedPx),
    /// `brightness(<number-percentage>)`（非负比例因子，1.0 为恒等）。
    Brightness(FixedFactor),
    /// `contrast(<number-percentage>)`（非负比例因子，1.0 为恒等）。
    Contrast(FixedFactor),
    /// `grayscale(<number-percentage>)`（钳制在 `[0, 1]`，0.0 为恒等）。
    Grayscale(FixedFactor),
    /// `hue-rotate(<angle>)`（色相旋转角，定点度数，0° 的整数倍为恒等）。
    HueRotate(FixedDeg),
    /// `invert(<number-percentage>)`（钳制在 `[0, 1]`，0.0 为恒等）。
    Invert(FixedFactor),
    /// `opacity(<number-percentage>)`（钳制在 `[0, 1]`，1.0 为恒等）。
    Opacity(FixedFactor),
    /// `saturate(<number-percentage>)`（非负比例因子，1.0 为恒等）。
    Saturate(FixedFactor),
    /// `sepia(<number-percentage>)`（钳制在 `[0, 1]`，0.0 为恒等）。
    Sepia(FixedFactor),
    /// `drop-shadow(<length>{2,3} <color>?)`（`color` 已完成 `currentColor` 与系统色求值）。
    DropShadow {
        /// 水平偏移（逻辑像素）。
        offset_x: FixedPx,
        /// 垂直偏移（逻辑像素）。
        offset_y: FixedPx,
        /// 高斯模糊标准差（非负逻辑像素）。
        blur_radius: FixedPx,
        /// 阴影颜色（RGBA8）。
        color: ColorRgba,
    },
}

impl FilterOp {
    /// 该操作是否为数学恒等变换（不改变任何输出像素）。
    ///
    /// 即使整条 `filter` 链全部为恒等操作（例如 `filter: blur(0px)` 或 `brightness(1)`），
    /// 元素仍须按 CSS Filter Effects 1 建立层叠上下文与 `position: fixed`/`absolute` 包含块；
    /// 渲染器可据此省略离屏滤波 pass，保持零 GPU 额外开销。
    #[must_use]
    pub fn is_identity(self) -> bool {
        match self {
            Self::Blur(px) => px.raw() <= 0,
            Self::Brightness(f) | Self::Contrast(f) | Self::Opacity(f) | Self::Saturate(f) => {
                f == FixedFactor::ONE
            }
            Self::Grayscale(f) | Self::Invert(f) | Self::Sepia(f) => f == FixedFactor::ZERO,
            Self::HueRotate(deg) => {
                // `FixedDeg` 以 1/1000 度为单位，360° = 360_000。
                const FULL_TURN_RAW: i64 = 360_i64 * (FixedDeg::SCALE as i64);
                i64::from(deg.raw()).rem_euclid(FULL_TURN_RAW) == 0
            }
            Self::DropShadow { color, .. } => color.alpha() == 0,
        }
    }
}

/// 判断类型化滤镜链中是否存在至少一个非恒等像素操作。
#[must_use]
pub fn filter_ops_has_active(ops: &[FilterOp]) -> bool {
    ops.iter().any(|op| !op.is_identity())
}
