//! 背景渐变与多图层背景的类型化计算样式（定点、`Eq`，帧路径零 CSS 字符串解析）。
//!
//! 本模块在 `resolve_apply` 阶段直接从已解析的 `CssValue` AST 求值产出
//! [`BackgroundImageLayer`] 与多图层 `background-{size,position,repeat,origin,clip}`，
//! 供 `zenui-render` 直接映射至 `peniko::Gradient` 与背景图层管线，彻底消除渲染期文本解析。

use std::sync::Arc;

use zenui_css_value_parse::value::{ColorSpace, CssValue, HueInterpolationMethod, ListSeparator};

use super::calc_eval::{
    CalcContext, EvalQty, clamp_css_angle_deg, eval_angle_percentage_qty, eval_css_qty,
};
use super::capability_calc::space_items;
use super::capability_images::{
    is_valid_conic_gradient_prelude, is_valid_linear_gradient_prelude,
    is_valid_radial_gradient_prelude,
};
use super::color_eval::{ColorEvalCtx, EvalColorSpace, EvaluatedColor, eval_css_color};
use super::computed_enums::{BackgroundBoxVal, BackgroundRepeatVal, BlendModeVal};
use super::computed_typed::{ObjectPositionVal, eval_typed_lp};
use super::resolve_apply_bg::parse_background_box_layer;
use super::resolve_current_color::CurrentColorTemplate;
use super::resolve_current_color_compound::{
    CompiledCompoundKind, CompiledCompoundTemplate, CompiledTypedBgLayer,
};
use super::shorthand_bg_font::normalize_position_strict;
use super::types::{
    ColorRgba, FixedDeg, FixedPercent, FixedPx, LengthPercentage, LengthPercentageOrAuto,
};

/// 渐变色标插值色彩空间（CSS Color 4 `<color-space>`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GradientColorSpace {
    /// 未显式声明（传统 sRGB 色标默认 sRGB，宽色域色标默认 Oklab）。
    #[default]
    Default,
    /// `srgb`
    Srgb,
    /// `srgb-linear`
    SrgbLinear,
    /// `display-p3`
    DisplayP3,
    /// `a98-rgb`
    A98Rgb,
    /// `prophoto-rgb`
    ProphotoRgb,
    /// `rec2020`
    Rec2020,
    /// `lab`
    Lab,
    /// `oklab`
    Oklab,
    /// `xyz-d50`
    XyzD50,
    /// `xyz` / `xyz-d65`
    XyzD65,
    /// `hsl`
    Hsl,
    /// `hwb`
    Hwb,
    /// `lch`
    Lch,
    /// `oklch`
    Oklch,
}

impl GradientColorSpace {
    fn from_css(cs: ColorSpace) -> Self {
        match cs {
            ColorSpace::Srgb => Self::Srgb,
            ColorSpace::SrgbLinear => Self::SrgbLinear,
            ColorSpace::DisplayP3 => Self::DisplayP3,
            ColorSpace::A98Rgb => Self::A98Rgb,
            ColorSpace::ProphotoRgb => Self::ProphotoRgb,
            ColorSpace::Rec2020 => Self::Rec2020,
            ColorSpace::Lab => Self::Lab,
            ColorSpace::Oklab => Self::Oklab,
            ColorSpace::XyzD50 => Self::XyzD50,
            ColorSpace::Xyz | ColorSpace::XyzD65 => Self::XyzD65,
            ColorSpace::Hsl => Self::Hsl,
            ColorSpace::Hwb => Self::Hwb,
            ColorSpace::Lch => Self::Lch,
            ColorSpace::Oklch => Self::Oklch,
        }
    }
}

/// 极坐标色彩空间色相插值方向（CSS Color 4 `<hue-interpolation-method>`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GradientHueDirection {
    /// `shorter`（默认）。
    #[default]
    Shorter,
    /// `longer`
    Longer,
    /// `increasing`
    Increasing,
    /// `decreasing`
    Decreasing,
}

impl GradientHueDirection {
    fn from_css(m: HueInterpolationMethod) -> Self {
        match m {
            HueInterpolationMethod::Shorter => Self::Shorter,
            HueInterpolationMethod::Longer => Self::Longer,
            HueInterpolationMethod::Increasing => Self::Increasing,
            HueInterpolationMethod::Decreasing => Self::Decreasing,
        }
    }
}

/// 渐变色标插值配置（色彩空间 + 极坐标色相方向）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct GradientColorInterpolation {
    /// 目标插值色彩空间。
    pub color_space: GradientColorSpace,
    /// 极坐标色彩空间的色相插值方向。
    pub hue_direction: GradientHueDirection,
}

/// 线性渐变方向（角度或 `to <side-or-corner>`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LinearGradientDirection {
    /// 显式角度（CSS 定义：`0deg` 向上，顺时针递增；`180deg` 等价于 `to bottom`）。
    Angle(FixedDeg),
    /// `to top`
    ToTop,
    /// `to right`
    ToRight,
    /// `to bottom`（默认）
    #[default]
    ToBottom,
    /// `to left`
    ToLeft,
    /// `to top left`
    ToTopLeft,
    /// `to top right`
    ToTopRight,
    /// `to bottom left`
    ToBottomLeft,
    /// `to bottom right`
    ToBottomRight,
}

/// 径向渐变形状（`circle` / `ellipse`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RadialShape {
    /// 正圆。
    Circle,
    /// 椭圆（默认）。
    #[default]
    Ellipse,
}

/// 径向渐变关键字范围（`<extent-keyword>`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RadialExtent {
    /// `closest-side`
    ClosestSide,
    /// `farthest-side`
    FarthestSide,
    /// `closest-corner`
    ClosestCorner,
    /// `farthest-corner`（默认）
    #[default]
    FarthestCorner,
}

/// 径向渐变尺寸规格。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RadialSize {
    /// 关键字范围（随圆心位置和绘制盒动态求半径）。
    Extent(RadialExtent),
    /// 显式正圆半径（单非负长度）。
    CircleRadius(FixedPx),
    /// 显式椭圆双轴半径 `(rx, ry)`。
    EllipseRadii(LengthPercentage, LengthPercentage),
}

impl Default for RadialSize {
    fn default() -> Self {
        Self::Extent(RadialExtent::FarthestCorner)
    }
}

/// 渐变色标或过渡提示的位置值。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GradientStopPos {
    /// 线性/径向渐变的 `<length-percentage>` 位置。
    Length(LengthPercentage),
    /// 圆锥渐变的 `<angle>` 位置（度）。
    Angle(FixedDeg),
    /// 圆锥渐变的 `<percentage>` 位置（`100% = 360deg`）。
    Percent(FixedPercent),
}

/// 渐变色标无损颜色表示（传统 sRGB 走紧凑 4 字节，宽色域或含 `none` 分量保留原始色彩空间与通道）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GradientStopColor {
    /// 传统 sRGB8 颜色（hex、命名色、无缺失分量的 `rgb()`/`hsl()`/`hwb()` 与系统色）。
    Srgb(ColorRgba),
    /// 宽色域（`display-p3`/`rec2020`/`oklch`/`lab` 等）或含 `none` 缺失分量的无损色标。
    Wide {
        /// 原始色彩空间（与 CSS Color 4 通道单位一致）。
        space: GradientColorSpace,
        /// 三个颜色通道（规范化 `f32::to_bits()`；`None` 表示 CSS `none` 缺失分量）。
        channels: [Option<u32>; 3],
        /// Alpha 通道（`[0.0, 1.0]` 规范化 `f32::to_bits()`；`None` 表示 `none`）。
        alpha: Option<u32>,
        /// 预计算 sRGB8 裁剪回退（供单色快路径与测试断言零开销访问）。
        rgba8: ColorRgba,
    },
}

impl GradientStopColor {
    /// 以传统 sRGB8 构造色标颜色。
    pub const fn srgb(rgba: ColorRgba) -> Self {
        Self::Srgb(rgba)
    }

    /// 返回色标的 sRGB8 近似值（与 `EvaluatedColor::to_rgba8` 一致）。
    pub const fn to_rgba8(self) -> ColorRgba {
        match self {
            Self::Srgb(rgba) => rgba,
            Self::Wide { rgba8, .. } => rgba8,
        }
    }

    /// 若为宽色域或含 `none` 缺失分量的色标，返回 `(space, channels, alpha)` 供渲染端无损插值。
    pub fn wide_components(self) -> Option<(GradientColorSpace, [Option<f32>; 3], Option<f32>)> {
        match self {
            Self::Srgb(_) => None,
            Self::Wide {
                space,
                channels,
                alpha,
                ..
            } => Some((
                space,
                [
                    channels[0].map(f32::from_bits),
                    channels[1].map(f32::from_bits),
                    channels[2].map(f32::from_bits),
                ],
                alpha.map(f32::from_bits),
            )),
        }
    }

    pub(crate) fn from_evaluated(color: EvaluatedColor) -> Self {
        let rgba8 = color.to_rgba8();
        if color.is_legacy_srgb_serialization() {
            return Self::Srgb(rgba8);
        }
        let EvaluatedColor::Color {
            space,
            channels,
            alpha,
        } = color
        else {
            return Self::Srgb(rgba8);
        };
        let grad_space = match space {
            EvalColorSpace::LegacySrgb | EvalColorSpace::Srgb => GradientColorSpace::Srgb,
            EvalColorSpace::SrgbLinear => GradientColorSpace::SrgbLinear,
            EvalColorSpace::DisplayP3 => GradientColorSpace::DisplayP3,
            EvalColorSpace::A98Rgb => GradientColorSpace::A98Rgb,
            EvalColorSpace::ProphotoRgb => GradientColorSpace::ProphotoRgb,
            EvalColorSpace::Rec2020 => GradientColorSpace::Rec2020,
            EvalColorSpace::XyzD50 => GradientColorSpace::XyzD50,
            EvalColorSpace::XyzD65 => GradientColorSpace::XyzD65,
            EvalColorSpace::Oklab => GradientColorSpace::Oklab,
            EvalColorSpace::Oklch => GradientColorSpace::Oklch,
            EvalColorSpace::Lab => GradientColorSpace::Lab,
            EvalColorSpace::Lch => GradientColorSpace::Lch,
            EvalColorSpace::Hsl => GradientColorSpace::Hsl,
            EvalColorSpace::Hwb => GradientColorSpace::Hwb,
        };
        let canon = |v: f64| -> u32 {
            let f = v as f32;
            if !f.is_finite() || f == 0.0 {
                0.0_f32.to_bits()
            } else {
                f.to_bits()
            }
        };
        Self::Wide {
            space: grad_space,
            channels: [
                channels[0].map(canon),
                channels[1].map(canon),
                channels[2].map(canon),
            ],
            alpha: alpha.map(canon),
            rgba8,
        }
    }
}

/// 渐变色标列表单项（颜色色标或中间过渡提示）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GradientStopItem {
    /// 颜色色标（双位置色标已在求值期按 CSS Images 4 展开为两个相邻色标）。
    ColorStop {
        /// 色标颜色（传统 sRGB 或无损宽色域，已代入 `currentColor` 与系统色）。
        color: GradientStopColor,
        /// 可选显式位置（`None` 表示自动等距分布）。
        position: Option<GradientStopPos>,
    },
    /// 两个色标之间的色彩过渡中点提示（`<color-hint>`）。
    Hint(GradientStopPos),
}

/// 单层 `background-image` 的类型化渲染表示。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BackgroundImageLayer {
    /// `none`（空层占位，保持与其他 `background-*` 列表索引对齐）。
    None,
    /// `linear-gradient(...)` / `repeating-linear-gradient(...)`
    LinearGradient {
        /// 是否为重复渐变。
        repeating: bool,
        /// 渐变方向。
        direction: LinearGradientDirection,
        /// 色标插值配置。
        interpolation: GradientColorInterpolation,
        /// 有序色标与过渡提示列表。
        stops: Arc<[GradientStopItem]>,
    },
    /// `radial-gradient(...)` / `repeating-radial-gradient(...)`
    RadialGradient {
        /// 是否为重复渐变。
        repeating: bool,
        /// 渐变形状。
        shape: RadialShape,
        /// 渐变半径规格。
        size: RadialSize,
        /// 渐变动心位置（默认 `50% 50%`）。
        center: ObjectPositionVal,
        /// 色标插值配置。
        interpolation: GradientColorInterpolation,
        /// 有序色标与过渡提示列表。
        stops: Arc<[GradientStopItem]>,
    },
    /// `conic-gradient(...)` / `repeating-conic-gradient(...)`
    ConicGradient {
        /// 是否为重复渐变。
        repeating: bool,
        /// 起始角（默认 `0deg`，12 点钟方向顺时针递增）。
        from_angle: FixedDeg,
        /// 渐变中心位置（默认 `50% 50%`）。
        center: ObjectPositionVal,
        /// 色标插值配置。
        interpolation: GradientColorInterpolation,
        /// 有序色标与过渡提示列表。
        stops: Arc<[GradientStopItem]>,
    },
}

/// 单层 `background-size` 的类型化表示。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BackgroundSizeLayer {
    /// `cover`
    Cover,
    /// `contain`
    Contain,
    /// `<width> <height>`（各轴可为 `auto` 或非负 `<length-percentage>`）。
    Explicit(LengthPercentageOrAuto, LengthPercentageOrAuto),
}

impl Default for BackgroundSizeLayer {
    fn default() -> Self {
        Self::Explicit(LengthPercentageOrAuto::Auto, LengthPercentageOrAuto::Auto)
    }
}

/// 单轴 `background-repeat` 模式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BackgroundRepeatAxis {
    /// `repeat`
    #[default]
    Repeat,
    /// `space`
    Space,
    /// `round`
    Round,
    /// `no-repeat`
    NoRepeat,
}

/// 单层 `background-repeat` 的双轴表示。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct BackgroundRepeatLayer {
    /// 水平轴平铺模式。
    pub x: BackgroundRepeatAxis,
    /// 垂直轴平铺模式。
    pub y: BackgroundRepeatAxis,
}

impl BackgroundRepeatLayer {
    /// 构造双轴相同的平铺模式。
    #[must_use]
    pub const fn both(axis: BackgroundRepeatAxis) -> Self {
        Self { x: axis, y: axis }
    }

    /// 将标量 [`BackgroundRepeatVal`] 映射为双轴表示。
    #[must_use]
    pub const fn from_scalar(val: BackgroundRepeatVal) -> Self {
        match val {
            BackgroundRepeatVal::Repeat => Self::both(BackgroundRepeatAxis::Repeat),
            BackgroundRepeatVal::NoRepeat => Self::both(BackgroundRepeatAxis::NoRepeat),
            BackgroundRepeatVal::RepeatX => Self {
                x: BackgroundRepeatAxis::Repeat,
                y: BackgroundRepeatAxis::NoRepeat,
            },
            BackgroundRepeatVal::RepeatY => Self {
                x: BackgroundRepeatAxis::NoRepeat,
                y: BackgroundRepeatAxis::Repeat,
            },
            BackgroundRepeatVal::Round => Self::both(BackgroundRepeatAxis::Round),
            BackgroundRepeatVal::Space => Self::both(BackgroundRepeatAxis::Space),
        }
    }

    /// 尝试折叠为标量 [`BackgroundRepeatVal`]（仅 6 种标准组合返回 `Some`）。
    #[must_use]
    pub const fn to_scalar(self) -> Option<BackgroundRepeatVal> {
        match (self.x, self.y) {
            (BackgroundRepeatAxis::Repeat, BackgroundRepeatAxis::Repeat) => {
                Some(BackgroundRepeatVal::Repeat)
            }
            (BackgroundRepeatAxis::NoRepeat, BackgroundRepeatAxis::NoRepeat) => {
                Some(BackgroundRepeatVal::NoRepeat)
            }
            (BackgroundRepeatAxis::Repeat, BackgroundRepeatAxis::NoRepeat) => {
                Some(BackgroundRepeatVal::RepeatX)
            }
            (BackgroundRepeatAxis::NoRepeat, BackgroundRepeatAxis::Repeat) => {
                Some(BackgroundRepeatVal::RepeatY)
            }
            (BackgroundRepeatAxis::Round, BackgroundRepeatAxis::Round) => {
                Some(BackgroundRepeatVal::Round)
            }
            (BackgroundRepeatAxis::Space, BackgroundRepeatAxis::Space) => {
                Some(BackgroundRepeatVal::Space)
            }
            _ => None,
        }
    }
}

/// 稀疏多图层背景渲染规格（仅在声明渐变、非默认 `background-size` 或多图层背景属性时分配）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackgroundLayers {
    /// 多层类型化 `background-image`（CSS 层序：索引 0 为最顶层）。
    pub images: Option<Arc<[BackgroundImageLayer]>>,
    /// 多层类型化 `background-size`（仅非单层 `auto auto` 时保存）。
    pub sizes: Option<Arc<[BackgroundSizeLayer]>>,
    /// 多层 `background-position-x`（仅图层数 > 1 时保存；单层在 `PaintStyle.background_position_x`）。
    pub positions_x: Option<Arc<[LengthPercentage]>>,
    /// 多层 `background-position-y`（仅图层数 > 1 时保存；单层在 `PaintStyle.background_position_y`）。
    pub positions_y: Option<Arc<[LengthPercentage]>>,
    /// 多层或双轴异构 `background-repeat`（单层可由标量表示时为 `None`）。
    pub repeats: Option<Arc<[BackgroundRepeatLayer]>>,
    /// 多层 `background-origin`（仅图层数 > 1 时保存；单层在 `PaintStyle.background_origin`）。
    pub origins: Option<Arc<[BackgroundBoxVal]>>,
    /// 多层 `background-clip`（仅图层数 > 1 时保存；单层在 `PaintStyle.background_clip`）。
    pub clips: Option<Arc<[BackgroundBoxVal]>>,
    /// 多层 `background-blend-mode`（仅图层数 > 1 且不全相同时保存；单层在 `PaintStyle.background_blend_mode`）。
    pub blend_modes: Option<Arc<[BlendModeVal]>>,
}

impl BackgroundLayers {
    /// 是否全部字段均为默认 `None`。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.images.is_none()
            && self.sizes.is_none()
            && self.positions_x.is_none()
            && self.positions_y.is_none()
            && self.repeats.is_none()
            && self.origins.is_none()
            && self.clips.is_none()
            && self.blend_modes.is_none()
    }
}

fn strip_interp_typed(items: &[CssValue]) -> (&[CssValue], Option<GradientColorInterpolation>) {
    let parse_interp = |slice: &[CssValue]| -> Option<GradientColorInterpolation> {
        match slice {
            [CssValue::Ident(in_kw), CssValue::Ident(sp)] if in_kw.eq_ignore_ascii_case("in") => {
                let cs = ColorSpace::from_css(&sp.to_ascii_lowercase())?;
                Some(GradientColorInterpolation {
                    color_space: GradientColorSpace::from_css(cs),
                    hue_direction: GradientHueDirection::Shorter,
                })
            }
            [
                CssValue::Ident(in_kw),
                CssValue::Ident(sp),
                CssValue::Ident(method),
                CssValue::Ident(hue_kw),
            ] if in_kw.eq_ignore_ascii_case("in") && hue_kw.eq_ignore_ascii_case("hue") => {
                let cs = ColorSpace::from_css(&sp.to_ascii_lowercase())?;
                let hm = HueInterpolationMethod::from_css(&method.to_ascii_lowercase())?;
                Some(GradientColorInterpolation {
                    color_space: GradientColorSpace::from_css(cs),
                    hue_direction: GradientHueDirection::from_css(hm),
                })
            }
            _ => None,
        }
    };
    if items
        .first()
        .is_some_and(|it| matches!(it, CssValue::Ident(s) if s.eq_ignore_ascii_case("in")))
    {
        if items.len() >= 4
            && let Some(interp) = parse_interp(&items[..4])
        {
            return (&items[4..], Some(interp));
        }
        if items.len() >= 2
            && let Some(interp) = parse_interp(&items[..2])
        {
            return (&items[2..], Some(interp));
        }
    }
    if let Some(in_idx) = items
        .iter()
        .position(|it| matches!(it, CssValue::Ident(s) if s.eq_ignore_ascii_case("in")))
        && let Some(interp) = parse_interp(&items[in_idx..])
    {
        return (&items[..in_idx], Some(interp));
    }
    (items, None)
}

fn eval_gradient_stop_pos_typed(
    pos: &CssValue,
    ctx: &CalcContext,
    is_conic: bool,
) -> Option<GradientStopPos> {
    if is_conic {
        match eval_angle_percentage_qty(pos, ctx)? {
            EvalQty::Deg(d) => Some(GradientStopPos::Angle(FixedDeg::from_f64_deg(
                clamp_css_angle_deg(d),
            ))),
            EvalQty::Percent(p) => {
                Some(GradientStopPos::Percent(FixedPercent::from_f64_percent(p)))
            }
            _ => None,
        }
    } else {
        eval_typed_lp(pos, ctx, false).map(GradientStopPos::Length)
    }
}

pub(super) fn eval_gradient_position_axis_typed(
    value: &CssValue,
    ctx: &CalcContext,
    is_x_axis: bool,
) -> Option<LengthPercentage> {
    let parts: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    let (start_kw, end_kw) = if is_x_axis {
        ("left", "right")
    } else {
        ("top", "bottom")
    };
    match parts {
        [CssValue::Ident(s)] => {
            let lower = s.to_ascii_lowercase();
            let pct = if lower == start_kw {
                0.0
            } else if lower == "center" {
                50.0
            } else if lower == end_kw {
                100.0
            } else {
                return None;
            };
            Some(LengthPercentage::Percent(FixedPercent::from_f64_percent(
                pct,
            )))
        }
        [single] => eval_typed_lp(single, ctx, false),
        [CssValue::Ident(edge), offset] => {
            let lower = edge.to_ascii_lowercase();
            let lp = eval_typed_lp(offset, ctx, false)?;
            if lower == start_kw {
                Some(lp)
            } else if lower == end_kw {
                match lp {
                    LengthPercentage::Px(px) => {
                        let v = px.to_f64_px();
                        if v.abs() < 1e-9 {
                            Some(LengthPercentage::Percent(FixedPercent::HUNDRED))
                        } else {
                            Some(LengthPercentage::Calc {
                                percent: FixedPercent::HUNDRED,
                                px: FixedPx::from_f64_px(-v),
                            })
                        }
                    }
                    LengthPercentage::Percent(pct) => Some(LengthPercentage::Percent(
                        FixedPercent::from_f64_percent(100.0 - pct.to_f64_percent()),
                    )),
                    LengthPercentage::Calc { percent, px } => Some(LengthPercentage::Calc {
                        percent: FixedPercent::from_f64_percent(100.0 - percent.to_f64_percent()),
                        px: FixedPx::from_f64_px(-px.to_f64_px()),
                    }),
                    LengthPercentage::Math(id) => {
                        let inner = id.clone_node()?;
                        let sub = super::types::DeferredMathNode::Sub(
                            Box::new(super::types::DeferredMathNode::Percent(
                                FixedPercent::HUNDRED,
                            )),
                            Box::new(inner),
                        );
                        super::types::MathLengthId::try_intern(sub).map(LengthPercentage::Math)
                    }
                }
            } else {
                None
            }
        }
        _ => None,
    }
}

fn eval_gradient_center(pos: &[CssValue], ctx: &CalcContext) -> Option<ObjectPositionVal> {
    let (x_val, y_val) = normalize_position_strict(pos)?;
    let x = eval_gradient_position_axis_typed(&x_val, ctx, true)?;
    let y = eval_gradient_position_axis_typed(&y_val, ctx, false)?;
    Some(ObjectPositionVal { x, y })
}

fn eval_gradient_stops_typed(
    stop_args: &[CssValue],
    ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
    is_conic: bool,
) -> Option<(Arc<[GradientStopItem]>, bool)> {
    if stop_args.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(stop_args.len());
    let mut all_legacy = true;
    let mut prev_was_hint = false;
    for (idx, arg) in stop_args.iter().enumerate() {
        let can_be_hint = idx > 0 && idx + 1 < stop_args.len() && !prev_was_hint;
        let items: &[CssValue] = match arg {
            CssValue::List {
                separator: ListSeparator::Space,
                items,
            } => items.as_slice(),
            other => std::slice::from_ref(other),
        };
        if items.len() <= 3
            && let Some(first) = items.first()
            && let Some(color) = eval_css_color(first, color_ctx)
        {
            if !color.is_legacy_srgb_serialization() {
                all_legacy = false;
            }
            let stop_color = GradientStopColor::from_evaluated(color);
            match items.len() {
                1 => out.push(GradientStopItem::ColorStop {
                    color: stop_color,
                    position: None,
                }),
                2 => {
                    let pos = eval_gradient_stop_pos_typed(&items[1], ctx, is_conic)?;
                    out.push(GradientStopItem::ColorStop {
                        color: stop_color,
                        position: Some(pos),
                    });
                }
                3 => {
                    let p1 = eval_gradient_stop_pos_typed(&items[1], ctx, is_conic)?;
                    let p2 = eval_gradient_stop_pos_typed(&items[2], ctx, is_conic)?;
                    out.push(GradientStopItem::ColorStop {
                        color: stop_color,
                        position: Some(p1),
                    });
                    out.push(GradientStopItem::ColorStop {
                        color: stop_color,
                        position: Some(p2),
                    });
                }
                _ => return None,
            }
            prev_was_hint = false;
        } else if can_be_hint
            && !matches!(arg, CssValue::List { .. })
            && let Some(hint) = eval_gradient_stop_pos_typed(arg, ctx, is_conic)
        {
            out.push(GradientStopItem::Hint(hint));
            prev_was_hint = true;
        } else {
            return None;
        }
    }
    Some((Arc::from(out), all_legacy))
}

fn eval_single_gradient_layer(
    value: &CssValue,
    ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<(BackgroundImageLayer, Option<GradientColorInterpolation>)> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
        return Some((BackgroundImageLayer::None, None));
    }
    let CssValue::Function { name, args } = value else {
        return None;
    };
    let lower = name.to_ascii_lowercase();
    let (kind, repeating) = match lower.as_str() {
        "linear-gradient" => (0u8, false),
        "repeating-linear-gradient" => (0u8, true),
        "radial-gradient" => (1u8, false),
        "repeating-radial-gradient" => (1u8, true),
        "conic-gradient" => (2u8, false),
        "repeating-conic-gradient" => (2u8, true),
        _ => return None,
    };
    if args.is_empty() {
        return None;
    }
    let has_prelude = args.len() >= 2
        && match kind {
            0 => is_valid_linear_gradient_prelude(&args[0], true),
            1 => is_valid_radial_gradient_prelude(&args[0], true),
            _ => is_valid_conic_gradient_prelude(&args[0], true),
        };
    let stop_args = &args[usize::from(has_prelude)..];
    let (stops, all_legacy) = eval_gradient_stops_typed(stop_args, ctx, color_ctx, kind == 2)?;
    let default_interp = GradientColorInterpolation {
        color_space: if all_legacy {
            GradientColorSpace::Srgb
        } else {
            GradientColorSpace::Oklab
        },
        hue_direction: GradientHueDirection::Shorter,
    };

    let prelude_items: &[CssValue] = if has_prelude {
        match &args[0] {
            CssValue::List {
                separator: ListSeparator::Space,
                items,
            } => items.as_slice(),
            other => std::slice::from_ref(other),
        }
    } else {
        &[]
    };
    let (geom, parsed_interp) = strip_interp_typed(prelude_items);
    let interpolation = parsed_interp.unwrap_or(default_interp);

    match kind {
        0 => {
            let direction = match geom {
                [] => LinearGradientDirection::ToBottom,
                [CssValue::Ident(to_kw), CssValue::Ident(side)]
                    if to_kw.eq_ignore_ascii_case("to") =>
                {
                    match side.to_ascii_lowercase().as_str() {
                        "top" => LinearGradientDirection::ToTop,
                        "right" => LinearGradientDirection::ToRight,
                        "bottom" => LinearGradientDirection::ToBottom,
                        "left" => LinearGradientDirection::ToLeft,
                        _ => return None,
                    }
                }
                [
                    CssValue::Ident(to_kw),
                    CssValue::Ident(s1),
                    CssValue::Ident(s2),
                ] if to_kw.eq_ignore_ascii_case("to") => {
                    let a = s1.to_ascii_lowercase();
                    let b = s2.to_ascii_lowercase();
                    match (a.as_str(), b.as_str()) {
                        ("top", "left") | ("left", "top") => LinearGradientDirection::ToTopLeft,
                        ("top", "right") | ("right", "top") => LinearGradientDirection::ToTopRight,
                        ("bottom", "left") | ("left", "bottom") => {
                            LinearGradientDirection::ToBottomLeft
                        }
                        ("bottom", "right") | ("right", "bottom") => {
                            LinearGradientDirection::ToBottomRight
                        }
                        _ => return None,
                    }
                }
                [single] => {
                    let deg = match single {
                        CssValue::Number(n) if *n == 0.0 => 0.0,
                        _ => match eval_css_qty(single, ctx)? {
                            EvalQty::Deg(d) => clamp_css_angle_deg(d),
                            _ => return None,
                        },
                    };
                    LinearGradientDirection::Angle(FixedDeg::from_f64_deg(deg))
                }
                _ => return None,
            };
            Some((
                BackgroundImageLayer::LinearGradient {
                    repeating,
                    direction,
                    interpolation,
                    stops,
                },
                parsed_interp,
            ))
        }
        1 => {
            let at_idx = geom
                .iter()
                .position(|it| matches!(it, CssValue::Ident(s) if s.eq_ignore_ascii_case("at")));
            let (head, pos_part) = match at_idx {
                Some(idx) => (&geom[..idx], Some(&geom[idx + 1..])),
                None => (geom, None),
            };
            let center = match pos_part {
                Some(pos) => eval_gradient_center(pos, ctx)?,
                None => ObjectPositionVal::CENTER,
            };
            let mut explicit_shape: Option<RadialShape> = None;
            let mut extent: Option<RadialExtent> = None;
            let mut radii: Vec<LengthPercentage> = Vec::new();
            for item in head {
                if let CssValue::Ident(s) = item {
                    match s.to_ascii_lowercase().as_str() {
                        "circle" => explicit_shape = Some(RadialShape::Circle),
                        "ellipse" => explicit_shape = Some(RadialShape::Ellipse),
                        "closest-side" => extent = Some(RadialExtent::ClosestSide),
                        "farthest-side" => extent = Some(RadialExtent::FarthestSide),
                        "closest-corner" => extent = Some(RadialExtent::ClosestCorner),
                        "farthest-corner" => extent = Some(RadialExtent::FarthestCorner),
                        _ => return None,
                    }
                } else {
                    radii.push(eval_typed_lp(item, ctx, true)?);
                }
            }
            let (shape, size) = match radii.as_slice() {
                [] => (
                    explicit_shape.unwrap_or(RadialShape::Ellipse),
                    RadialSize::Extent(extent.unwrap_or(RadialExtent::FarthestCorner)),
                ),
                [r] => {
                    let px = match *r {
                        LengthPercentage::Px(px) => px,
                        _ => return None,
                    };
                    (RadialShape::Circle, RadialSize::CircleRadius(px))
                }
                [rx, ry] => (RadialShape::Ellipse, RadialSize::EllipseRadii(*rx, *ry)),
                _ => return None,
            };
            Some((
                BackgroundImageLayer::RadialGradient {
                    repeating,
                    shape,
                    size,
                    center,
                    interpolation,
                    stops,
                },
                parsed_interp,
            ))
        }
        _ => {
            let at_idx = geom
                .iter()
                .position(|it| matches!(it, CssValue::Ident(s) if s.eq_ignore_ascii_case("at")));
            let (head, pos_part) = match at_idx {
                Some(idx) => (&geom[..idx], Some(&geom[idx + 1..])),
                None => (geom, None),
            };
            let center = match pos_part {
                Some(pos) => eval_gradient_center(pos, ctx)?,
                None => ObjectPositionVal::CENTER,
            };
            let from_angle = match head {
                [] => FixedDeg::ZERO,
                [CssValue::Ident(from_kw), ang] if from_kw.eq_ignore_ascii_case("from") => {
                    let deg = match ang {
                        CssValue::Number(n) if *n == 0.0 => 0.0,
                        _ => match eval_css_qty(ang, ctx)? {
                            EvalQty::Deg(d) => clamp_css_angle_deg(d),
                            _ => return None,
                        },
                    };
                    FixedDeg::from_f64_deg(deg)
                }
                _ => return None,
            };
            Some((
                BackgroundImageLayer::ConicGradient {
                    repeating,
                    from_angle,
                    center,
                    interpolation,
                    stops,
                },
                parsed_interp,
            ))
        }
    }
}

pub(crate) type TypedBgImagesWithTemplate =
    (Arc<[BackgroundImageLayer]>, Box<[CompiledTypedBgLayer]>);

/// 从 `background-image` AST 直接求值类型化图层列表及各层显式插值空间（含非渐变源时返回 `None`）。
pub(crate) fn eval_background_images_typed(
    value: &CssValue,
    ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
) -> Option<TypedBgImagesWithTemplate> {
    let layers: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    if layers.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(layers.len());
    let mut tpl = Vec::with_capacity(layers.len());
    let mut any_gradient = false;
    for layer in layers {
        let (typed, explicit_interp) = eval_single_gradient_layer(layer, ctx, color_ctx)?;
        if !matches!(typed, BackgroundImageLayer::None) {
            any_gradient = true;
        }
        tpl.push(CompiledTypedBgLayer {
            base: typed.clone(),
            explicit_interp,
        });
        out.push(typed);
    }
    (any_gradient || out.len() > 1).then(|| (Arc::from(out), tpl.into_boxed_slice()))
}

/// 从 `background-size` AST 直接求值类型化图层尺寸列表（单层 `auto auto` 折叠为 `None`）。
pub(crate) fn eval_background_sizes_typed(
    value: &CssValue,
    ctx: &CalcContext,
) -> Option<Arc<[BackgroundSizeLayer]>> {
    let layers: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    if layers.is_empty() {
        return None;
    }
    let eval_dim = |v: &CssValue| -> Option<LengthPercentageOrAuto> {
        if matches!(v, CssValue::Ident(s) if s.eq_ignore_ascii_case("auto")) {
            Some(LengthPercentageOrAuto::Auto)
        } else {
            eval_typed_lp(v, ctx, true).map(LengthPercentageOrAuto::Value)
        }
    };
    let mut out = Vec::with_capacity(layers.len());
    for layer in layers {
        let items = space_items(layer)?;
        match items {
            [CssValue::Ident(s)] if s.eq_ignore_ascii_case("cover") => {
                out.push(BackgroundSizeLayer::Cover);
            }
            [CssValue::Ident(s)] if s.eq_ignore_ascii_case("contain") => {
                out.push(BackgroundSizeLayer::Contain);
            }
            [single] => {
                let w = eval_dim(single)?;
                out.push(BackgroundSizeLayer::Explicit(
                    w,
                    LengthPercentageOrAuto::Auto,
                ));
            }
            [first, second] => {
                let w = eval_dim(first)?;
                let h = eval_dim(second)?;
                out.push(BackgroundSizeLayer::Explicit(w, h));
            }
            _ => return None,
        }
    }
    if out.len() == 1 && out[0] == BackgroundSizeLayer::default() {
        return None;
    }
    Some(Arc::from(out))
}

pub(super) fn parse_repeat_layer(layer: &CssValue) -> Option<BackgroundRepeatLayer> {
    let parse_axis = |kw: &str| match kw {
        "repeat" => Some(BackgroundRepeatAxis::Repeat),
        "no-repeat" => Some(BackgroundRepeatAxis::NoRepeat),
        "round" => Some(BackgroundRepeatAxis::Round),
        "space" => Some(BackgroundRepeatAxis::Space),
        _ => None,
    };
    let items: &[CssValue] = match layer {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    match items {
        [CssValue::Ident(s)] => match s.to_ascii_lowercase().as_str() {
            "repeat" => Some(BackgroundRepeatLayer::both(BackgroundRepeatAxis::Repeat)),
            "no-repeat" => Some(BackgroundRepeatLayer::both(BackgroundRepeatAxis::NoRepeat)),
            "repeat-x" => Some(BackgroundRepeatLayer {
                x: BackgroundRepeatAxis::Repeat,
                y: BackgroundRepeatAxis::NoRepeat,
            }),
            "repeat-y" => Some(BackgroundRepeatLayer {
                x: BackgroundRepeatAxis::NoRepeat,
                y: BackgroundRepeatAxis::Repeat,
            }),
            "round" => Some(BackgroundRepeatLayer::both(BackgroundRepeatAxis::Round)),
            "space" => Some(BackgroundRepeatLayer::both(BackgroundRepeatAxis::Space)),
            _ => None,
        },
        [CssValue::Ident(a), CssValue::Ident(b)] => Some(BackgroundRepeatLayer {
            x: parse_axis(&a.to_ascii_lowercase())?,
            y: parse_axis(&b.to_ascii_lowercase())?,
        }),
        _ => None,
    }
}

/// 从 `background-repeat` AST 求值多层或双轴异构类型化平铺列表（单层可由标量表示时返回 `None`）。
pub(crate) fn eval_background_repeats_typed(
    value: &CssValue,
) -> Option<Arc<[BackgroundRepeatLayer]>> {
    let layers: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    if layers.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(layers.len());
    for layer in layers {
        out.push(parse_repeat_layer(layer)?);
    }
    if out.len() == 1 && out[0].to_scalar().is_some() {
        return None;
    }
    Some(Arc::from(out))
}

/// 从 `background-origin` / `background-clip` AST 求值多图层列表（单层返回 `None`）。
pub(crate) fn eval_background_boxes_typed(
    value: &CssValue,
    allow_text: bool,
) -> Option<Arc<[BackgroundBoxVal]>> {
    let CssValue::List {
        separator: ListSeparator::Comma,
        items,
    } = value
    else {
        return None;
    };
    if items.len() <= 1 {
        return None;
    }
    let mut out = Vec::with_capacity(items.len());
    for layer in items {
        let (v, _) = parse_background_box_layer(layer, allow_text)?;
        out.push(v);
    }
    Some(Arc::from(out))
}

/// 从 `background-position-x` / `background-position-y` AST 求值多图层位置列表（单层返回 `None`）。
pub(crate) fn eval_bg_positions_axis_typed(
    value: &CssValue,
    ctx: &CalcContext,
    is_x_axis: bool,
) -> Option<Arc<[LengthPercentage]>> {
    let CssValue::List {
        separator: ListSeparator::Comma,
        items,
    } = value
    else {
        return None;
    };
    if items.len() <= 1 {
        return None;
    }
    let mut out = Vec::with_capacity(items.len());
    for layer in items {
        out.push(eval_gradient_position_axis_typed(layer, ctx, is_x_axis)?);
    }
    Some(Arc::from(out))
}

impl super::computed::PaintStyle {
    /// 四角垂直圆角半径（仅存在椭圆角 `y != x` 时返回 `Some`，否则与 `border_radius` 相同）。
    #[must_use]
    pub fn border_radius_y(&self) -> Option<&super::types::BorderRadii> {
        self.border_radius_y.as_deref()
    }

    /// 四角 `corner-shape`（仅存在非默认 `round` 时返回 `Some`；全默认时返回 `None` 零堆分配）。
    #[must_use]
    pub fn corner_shapes(&self) -> Option<&super::corner_shape::CornerShapes> {
        self.corner_shapes.as_deref()
    }

    /// 返回生效的四角 `corner-shape`（未声明时返回默认四角 `round`）。
    #[must_use]
    pub fn corner_shapes_or_default(&self) -> super::corner_shape::CornerShapes {
        self.corner_shapes
            .as_deref()
            .copied()
            .unwrap_or(super::corner_shape::CornerShapes::ROUND)
    }

    /// 完整稀疏多图层背景块（常态未声明多层或渐变时为 `None`）。
    #[must_use]
    pub fn background_layers(&self) -> Option<&Arc<BackgroundLayers>> {
        self.bg_layers.as_ref()
    }

    /// 类型化 `background-image` 图层列表（CSS 层序：索引 0 为最顶层；无渐变时返回 `None`）。
    #[must_use]
    pub fn background_images_typed(&self) -> Option<&[BackgroundImageLayer]> {
        self.bg_layers.as_deref().and_then(|b| b.images.as_deref())
    }

    /// 类型化 `background-size` 图层列表（单层默认 `auto auto` 时返回 `None`）。
    #[must_use]
    pub fn background_sizes_typed(&self) -> Option<&[BackgroundSizeLayer]> {
        self.bg_layers.as_deref().and_then(|b| b.sizes.as_deref())
    }

    /// 类型化 `background-position-x` 列表（单层返回自身标量切片）。
    #[must_use]
    pub fn background_positions_x_typed(&self) -> &[LengthPercentage] {
        self.bg_layers
            .as_deref()
            .and_then(|b| b.positions_x.as_deref())
            .unwrap_or(std::slice::from_ref(&self.background_position_x))
    }

    /// 类型化 `background-position-y` 列表（单层返回自身标量切片）。
    #[must_use]
    pub fn background_positions_y_typed(&self) -> &[LengthPercentage] {
        self.bg_layers
            .as_deref()
            .and_then(|b| b.positions_y.as_deref())
            .unwrap_or(std::slice::from_ref(&self.background_position_y))
    }

    /// 类型化 `background-repeat` 图层列表（单层可由 `background_repeat` 标量表达时返回 `None`）。
    #[must_use]
    pub fn background_repeats_typed(&self) -> Option<&[BackgroundRepeatLayer]> {
        self.bg_layers.as_deref().and_then(|b| b.repeats.as_deref())
    }

    /// 类型化 `background-origin` 列表（单层返回自身标量切片）。
    #[must_use]
    pub fn background_origins_typed(&self) -> &[BackgroundBoxVal] {
        self.bg_layers
            .as_deref()
            .and_then(|b| b.origins.as_deref())
            .unwrap_or(std::slice::from_ref(&self.background_origin))
    }

    /// 类型化 `background-clip` 列表（单层返回自身标量切片）。
    #[must_use]
    pub fn background_clips_typed(&self) -> &[BackgroundBoxVal] {
        self.bg_layers
            .as_deref()
            .and_then(|b| b.clips.as_deref())
            .unwrap_or(std::slice::from_ref(&self.background_clip))
    }

    /// 类型化 `background-blend-mode` 列表（单层返回自身标量切片）。
    #[must_use]
    pub fn background_blend_modes_typed(&self) -> &[BlendModeVal] {
        self.bg_layers
            .as_deref()
            .and_then(|b| b.blend_modes.as_deref())
            .unwrap_or(std::slice::from_ref(&self.background_blend_mode))
    }

    pub(crate) fn set_bg_layer<T>(
        &mut self,
        val: Option<Arc<[T]>>,
        setter: impl FnOnce(&mut BackgroundLayers, Option<Arc<[T]>>),
    ) {
        if val.is_none() && self.bg_layers.is_none() {
            return;
        }
        let layers = Arc::make_mut(
            self.bg_layers
                .get_or_insert_with(|| Arc::new(BackgroundLayers::default())),
        );
        setter(layers, val);
        if layers.is_empty() {
            self.bg_layers = None;
        }
    }
}

/// 将 7 个可多层背景长手属性统一求值并同步写入标量槽与稀疏 [`BackgroundLayers`]。
pub(crate) fn apply_background_layer_prop(
    prop: super::property::StandardProperty,
    value: &CssValue,
    style: &mut super::computed::ComputedStyle,
    calc_ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
    current_color_template: &mut Option<CurrentColorTemplate>,
) -> Option<String> {
    use super::property::StandardProperty as P;
    use super::resolve_apply_bg::{
        eval_background_box_list, eval_background_image, eval_background_or_mask_size,
        eval_background_repeat_list, eval_bg_position_axis,
    };
    match prop {
        P::BackgroundImage => {
            let (img, txt, tmpl_layers) = eval_background_image(value, calc_ctx, color_ctx)?;
            let typed_pair = eval_background_images_typed(value, calc_ctx, color_ctx);
            let (typed, typed_tpl) = match typed_pair {
                Some((layers, tpl)) => (Some(layers), Some(tpl)),
                None => (None, None),
            };
            *current_color_template = tmpl_layers.map(|layers| {
                CurrentColorTemplate::Compound(CompiledCompoundTemplate::new(
                    CompiledCompoundKind::BackgroundImage {
                        layers,
                        typed_layers: typed_tpl,
                    },
                ))
            });
            style.paint.background_image = img;
            style.paint.set_bg_layer(typed, |b, v| b.images = v);
            Some(txt)
        }
        P::BackgroundPositionX => {
            let (lp, txt) = eval_bg_position_axis(value, calc_ctx, true)?;
            let typed = eval_bg_positions_axis_typed(value, calc_ctx, true);
            style.paint.background_position_x = lp;
            style.paint.set_bg_layer(typed, |b, v| b.positions_x = v);
            Some(txt)
        }
        P::BackgroundPositionY => {
            let (lp, txt) = eval_bg_position_axis(value, calc_ctx, false)?;
            let typed = eval_bg_positions_axis_typed(value, calc_ctx, false);
            style.paint.background_position_y = lp;
            style.paint.set_bg_layer(typed, |b, v| b.positions_y = v);
            Some(txt)
        }
        P::BackgroundRepeat => {
            let (rep, txt) = eval_background_repeat_list(value)?;
            let typed = eval_background_repeats_typed(value);
            style.paint.background_repeat = rep;
            style.paint.set_bg_layer(typed, |b, v| b.repeats = v);
            Some(txt)
        }
        P::BackgroundOrigin => {
            let (v, txt) = eval_background_box_list(value, false)?;
            let typed = eval_background_boxes_typed(value, false);
            style.paint.background_origin = v;
            style.paint.set_bg_layer(typed, |b, x| b.origins = x);
            Some(txt)
        }
        P::BackgroundClip => {
            let (v, txt) = eval_background_box_list(value, true)?;
            let typed = eval_background_boxes_typed(value, true);
            style.paint.background_clip = v;
            style.paint.set_bg_layer(typed, |b, x| b.clips = x);
            Some(txt)
        }
        P::BackgroundSize => {
            let txt = eval_background_or_mask_size(value, calc_ctx)?;
            let typed = eval_background_sizes_typed(value, calc_ctx);
            style.paint.background_size = (txt != "auto").then(|| Arc::from(txt.as_str()));
            style.paint.set_bg_layer(typed, |b, v| b.sizes = v);
            Some(txt)
        }
        _ => None,
    }
}

/// 将 7 个可多层背景长手属性重置为 CSS 初始值（同时同步清理稀疏 [`BackgroundLayers`]）。
pub(crate) fn reset_background_layer_prop(
    prop: super::property::StandardProperty,
    style: &mut super::computed::ComputedStyle,
    init: &super::computed::ComputedStyle,
) {
    use super::property::StandardProperty as P;
    match prop {
        P::BackgroundImage => {
            style.paint.background_image = None;
            style.paint.set_bg_layer(None, |b, v| b.images = v);
        }
        P::BackgroundSize => {
            style.paint.background_size = None;
            style.paint.set_bg_layer(None, |b, v| b.sizes = v);
        }
        P::BackgroundPositionX => {
            style.paint.background_position_x = init.paint.background_position_x;
            style.paint.set_bg_layer(None, |b, v| b.positions_x = v);
        }
        P::BackgroundPositionY => {
            style.paint.background_position_y = init.paint.background_position_y;
            style.paint.set_bg_layer(None, |b, v| b.positions_y = v);
        }
        P::BackgroundRepeat => {
            style.paint.background_repeat = init.paint.background_repeat;
            style.paint.set_bg_layer(None, |b, v| b.repeats = v);
        }
        P::BackgroundOrigin => {
            style.paint.background_origin = init.paint.background_origin;
            style.paint.set_bg_layer(None, |b, v| b.origins = v);
        }
        P::BackgroundClip => {
            style.paint.background_clip = init.paint.background_clip;
            style.paint.set_bg_layer(None, |b, v| b.clips = v);
        }
        _ => {}
    }
}
