//! S06 计算值插值与动画纯数学内核（零外部依赖、全 `f64` 确定性求值）。
//!
//! 覆盖四类 CSS 可动画属性：
//! 1. **绘制（Paint）**：`opacity`、Oklab 色彩、圆角、轮廓、`box-shadow`、`text-shadow`、`transform`（含 2D QR 分解）、独立 `translate`/`scale`/`rotate`、`transform-origin`、`filter`、`clip-path`、`background-position`、`object-position`、`z-index` 等；
//! 2. **文本（Text）**：`font-size`、`font-weight`、`font-stretch`、`line-height`、`letter-spacing`、`word-spacing`、`text-indent`、`text-underline-offset`、`text-decoration-thickness`、`tab-size` 等；
//! 3. **布局（Layout）**：`width`/`height`/`min-*`/`max-*`、`margin-*`、`padding-*`、`top`/`right`/`bottom`/`left`、`border-*-width`、`flex-grow`/`flex-shrink`/`flex-basis`、`row-gap`/`column-gap`、`aspect-ratio`、`order`、`grid-template-columns`/`grid-template-rows`（支持 `0fr <-> 1fr`）等；
//! 4. **离散（Discrete）**：`visibility`（CSS Transitions 1 可见优先翻转）、`display`（`allow-discrete` 下 `none <-> non-none` 全程保持可见）、其余关键字与不兼容值对（50% 翻转）以及已注册 `@property`。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::theme::oklch::{
    channel_to_byte, decode_srgb_channel, encode_srgb_channel, linear_srgb_to_oklab,
    oklab_to_linear_srgb, oklch_to_rgba8,
};

use super::Clock;
use super::animate_complex::{
    interpolate_box_shadows_cont, interpolate_clip_path_cont, interpolate_custom_prop_value_cont,
    interpolate_filter_ops_cont, interpolate_grid_tracks_cont, interpolate_mask_positions_cont,
    interpolate_mask_sizes_cont, interpolate_text_shadows, interpolate_transform_ops_cont,
};
pub use super::animate_keyframes::{
    CompiledKeyframeStop, CompiledKeyframeTimeline, KeyframeEvalResult, evaluate_keyframe_timeline,
    evaluate_keyframe_timeline_layer,
};
use super::calc_eval::CalcContext;
use super::color_eval::{ColorEvalCtx, EvaluatedColor};
use super::computed::{
    AspectRatioVal, ComputedLineHeight, ComputedStyle, DisplayVal, Effects, GridTracks,
    ObjectPositionVal, RegisteredProps, SpacingVal, TabSizeVal, VisibilityVal, ZIndexVal,
};
use super::facts::Environment;
use super::property::{CustomPropId, StandardProperty};
use super::resolve_inherit::reapply_current_color_expr;
use super::resolve_reset::{compute_used_color_scheme, effective_system_colors};
use super::types::{
    ColorRgba, FixedDeg, FixedFactor, FixedPercent, FixedPx, GapVal, LengthPercentage,
    LengthPercentageOrAuto, SizeValue, TextDecorationThicknessVal,
};
use super::written::WrittenProperties;

/// animate 阶段的输入：相邻两个计算样式与时钟读数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnimateInput<'a> {
    from: &'a ComputedStyle,
    to: &'a ComputedStyle,
    clock: Clock,
}

impl<'a> AnimateInput<'a> {
    /// 一次 animate 的全部输入。
    pub const fn new(from: &'a ComputedStyle, to: &'a ComputedStyle, clock: Clock) -> Self {
        Self { from, to, clock }
    }

    /// 过渡起点。
    pub const fn from(&self) -> &'a ComputedStyle {
        self.from
    }

    /// 过渡终点。
    pub const fn to(&self) -> &'a ComputedStyle {
        self.to
    }

    /// 时钟读数。
    pub const fn clock(&self) -> Clock {
        self.clock
    }
}

/// 动画属性类别位掩码：用于向渲染管线汇报当前帧插值触及的脏域（`PAINT`/`TEXT`/`LAYOUT` 等）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct AnimCategoryFlags(u8);

impl AnimCategoryFlags {
    /// 未触及任何动画域。
    pub const NONE: Self = Self(0);
    /// 影响绘制或属性树（颜色、阴影、变换、滤镜、裁剪、透明度、`z-index` 等）。
    pub const PAINT: Self = Self(1 << 0);
    /// 影响文本整形与字形度量（字号、字重、行高、字距等；必然伴随重新测量）。
    pub const TEXT: Self = Self(1 << 1);
    /// 影响 Taffy 几何布局（尺寸、内外边距、定位、边框宽度、网格轨道、`display` 等）。
    pub const LAYOUT: Self = Self(1 << 2);
    /// 属于固有离散属性（过渡期默认需 `transition-behavior: allow-discrete`）。
    pub const DISCRETE: Self = Self(1 << 3);
    /// 遵循 CSS 继承语义，动画期间需沿树向下增量传播给未显式覆写的后代。
    pub const INHERITED: Self = Self(1 << 4);
    /// 变更会联动同元素 `currentColor` 槽位与符号模板（即 `color`）。
    pub const AFFECTS_CURRENT_COLOR: Self = Self(1 << 5);
    /// 变更可能改变 `position: fixed` 包含块（`transform`/`translate`/`scale`/`rotate`/`filter`）。
    pub const AFFECTS_FIXED_CB: Self = Self(1 << 6);

    /// 按位合并两个标志集。
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// 检查是否包含给定标志。
    #[must_use]
    pub const fn contains(self, flag: Self) -> bool {
        (self.0 & flag.0) == flag.0 && flag.0 != 0
    }

    /// 是否触及几何布局或文本重排（需要驱动 Taffy 布局重算）。
    #[must_use]
    pub const fn affects_layout(self) -> bool {
        (self.0 & (Self::LAYOUT.0 | Self::TEXT.0)) != 0
    }

    /// 是否为空标志集。
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// 动画目标属性标识：物理标准长手或已注册 `@property` 自定义属性。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AnimatableProp {
    /// 标准物理 CSS 长手属性。
    Standard(StandardProperty),
    /// 已注册的自定义属性句柄。
    Custom(CustomPropId),
}

/// 全部参与计算值过渡/关键帧差分与插值的标准物理长手清单（不含简写、逻辑别名与 `transition-*`/`animation-*`）。
const ANIMATABLE_STANDARD_PROPS: &[StandardProperty] = &[
    // --- 绘制连续 ---
    StandardProperty::Opacity,
    StandardProperty::BackgroundColor,
    StandardProperty::Color,
    StandardProperty::BorderTopColor,
    StandardProperty::BorderRightColor,
    StandardProperty::BorderBottomColor,
    StandardProperty::BorderLeftColor,
    StandardProperty::OutlineColor,
    StandardProperty::TextDecorationColor,
    StandardProperty::AccentColor,
    StandardProperty::CaretColor,
    StandardProperty::ScrollbarColor,
    StandardProperty::ScrollMarginTop,
    StandardProperty::ScrollMarginRight,
    StandardProperty::ScrollMarginBottom,
    StandardProperty::ScrollMarginLeft,
    StandardProperty::ScrollPaddingTop,
    StandardProperty::ScrollPaddingRight,
    StandardProperty::ScrollPaddingBottom,
    StandardProperty::ScrollPaddingLeft,
    StandardProperty::Fill,
    StandardProperty::Stroke,
    StandardProperty::StrokeWidth,
    StandardProperty::BorderTopLeftRadius,
    StandardProperty::BorderTopRightRadius,
    StandardProperty::BorderBottomRightRadius,
    StandardProperty::BorderBottomLeftRadius,
    StandardProperty::CornerTopLeftShape,
    StandardProperty::CornerTopRightShape,
    StandardProperty::CornerBottomRightShape,
    StandardProperty::CornerBottomLeftShape,
    StandardProperty::OutlineWidth,
    StandardProperty::OutlineOffset,
    StandardProperty::BoxShadow,
    StandardProperty::TextShadow,
    StandardProperty::Transform,
    StandardProperty::TransformOrigin,
    StandardProperty::Translate,
    StandardProperty::Scale,
    StandardProperty::Rotate,
    StandardProperty::Filter,
    StandardProperty::BackdropFilter,
    StandardProperty::ClipPath,
    StandardProperty::MaskPosition,
    StandardProperty::MaskSize,
    StandardProperty::BackgroundPositionX,
    StandardProperty::BackgroundPositionY,
    StandardProperty::ObjectPosition,
    StandardProperty::ZIndex,
    // --- 文本连续 ---
    StandardProperty::FontSize,
    StandardProperty::FontWeight,
    StandardProperty::FontStretch,
    StandardProperty::LineHeight,
    StandardProperty::LetterSpacing,
    StandardProperty::WordSpacing,
    StandardProperty::TextIndent,
    StandardProperty::TextUnderlineOffset,
    StandardProperty::TextDecorationThickness,
    StandardProperty::TabSize,
    // --- 布局连续 ---
    StandardProperty::Width,
    StandardProperty::Height,
    StandardProperty::MinWidth,
    StandardProperty::MaxWidth,
    StandardProperty::MinHeight,
    StandardProperty::MaxHeight,
    StandardProperty::FlexBasis,
    StandardProperty::FlexGrow,
    StandardProperty::FlexShrink,
    StandardProperty::MarginTop,
    StandardProperty::MarginRight,
    StandardProperty::MarginBottom,
    StandardProperty::MarginLeft,
    StandardProperty::PaddingTop,
    StandardProperty::PaddingRight,
    StandardProperty::PaddingBottom,
    StandardProperty::PaddingLeft,
    StandardProperty::Top,
    StandardProperty::Right,
    StandardProperty::Bottom,
    StandardProperty::Left,
    StandardProperty::BorderTopWidth,
    StandardProperty::BorderRightWidth,
    StandardProperty::BorderBottomWidth,
    StandardProperty::BorderLeftWidth,
    StandardProperty::RowGap,
    StandardProperty::ColumnGap,
    StandardProperty::AspectRatio,
    StandardProperty::Order,
    StandardProperty::GridTemplateColumns,
    StandardProperty::GridTemplateRows,
    // --- 特殊 / 离散 ---
    StandardProperty::Visibility,
    StandardProperty::Display,
    StandardProperty::Position,
    StandardProperty::BoxSizing,
    StandardProperty::Isolation,
    StandardProperty::OverflowX,
    StandardProperty::OverflowY,
    StandardProperty::OverscrollBehaviorX,
    StandardProperty::OverscrollBehaviorY,
    StandardProperty::ScrollbarGutter,
    StandardProperty::ScrollSnapType,
    StandardProperty::ScrollSnapAlign,
    StandardProperty::ScrollSnapStop,
    StandardProperty::ScrollBehavior,
    StandardProperty::FlexDirection,
    StandardProperty::FlexWrap,
    StandardProperty::AlignContent,
    StandardProperty::AlignItems,
    StandardProperty::AlignSelf,
    StandardProperty::JustifyContent,
    StandardProperty::JustifyItems,
    StandardProperty::JustifySelf,
    StandardProperty::GridAutoFlow,
    StandardProperty::BorderTopStyle,
    StandardProperty::BorderRightStyle,
    StandardProperty::BorderBottomStyle,
    StandardProperty::BorderLeftStyle,
    StandardProperty::OutlineStyle,
    StandardProperty::MixBlendMode,
    StandardProperty::MaskImage,
    StandardProperty::MaskMode,
    StandardProperty::MaskComposite,
    StandardProperty::MaskOrigin,
    StandardProperty::MaskClip,
    StandardProperty::MaskRepeat,
    StandardProperty::BackgroundBlendMode,
    StandardProperty::BackgroundRepeat,
    StandardProperty::BackgroundOrigin,
    StandardProperty::BackgroundClip,
    StandardProperty::BackgroundAttachment,
    StandardProperty::ObjectFit,
    StandardProperty::TransformBox,
    StandardProperty::PointerEvents,
    StandardProperty::Cursor,
    StandardProperty::UserSelect,
    StandardProperty::FontStyle,
    StandardProperty::FontVariantCaps,
    StandardProperty::FontFeatureSettings,
    StandardProperty::FontVariationSettings,
    StandardProperty::TextAlign,
    StandardProperty::TextTransform,
    StandardProperty::TextOverflow,
    StandardProperty::TextDecorationLine,
    StandardProperty::TextDecorationStyle,
    StandardProperty::TextWrapMode,
    StandardProperty::TextWrapStyle,
    StandardProperty::WhiteSpaceCollapse,
    StandardProperty::WordBreak,
    StandardProperty::OverflowWrap,
    StandardProperty::Hyphens,
    StandardProperty::WebkitFontSmoothing,
];

/// 可沿父子链增量传播的继承可动画标准属性子集。
const INHERITED_ANIMATABLE_PROPS: &[StandardProperty] = &[
    StandardProperty::Color,
    StandardProperty::Visibility,
    StandardProperty::FontSize,
    StandardProperty::FontWeight,
    StandardProperty::FontStretch,
    StandardProperty::FontStyle,
    StandardProperty::FontVariantCaps,
    StandardProperty::FontFeatureSettings,
    StandardProperty::FontVariationSettings,
    StandardProperty::LineHeight,
    StandardProperty::LetterSpacing,
    StandardProperty::WordSpacing,
    StandardProperty::TextIndent,
    StandardProperty::TextShadow,
    StandardProperty::TextUnderlineOffset,
    StandardProperty::TabSize,
    StandardProperty::TextAlign,
    StandardProperty::TextTransform,
    StandardProperty::TextWrapMode,
    StandardProperty::TextWrapStyle,
    StandardProperty::WhiteSpaceCollapse,
    StandardProperty::WordBreak,
    StandardProperty::OverflowWrap,
    StandardProperty::Hyphens,
    StandardProperty::WebkitFontSmoothing,
    StandardProperty::AccentColor,
    StandardProperty::CaretColor,
    StandardProperty::ScrollbarColor,
    StandardProperty::Fill,
    StandardProperty::Stroke,
    StandardProperty::StrokeWidth,
    StandardProperty::PointerEvents,
    StandardProperty::Cursor,
    StandardProperty::UserSelect,
];

/// 返回全部受支持的可动画标准物理长手切片。
#[must_use]
pub const fn all_animatable_standard_props() -> &'static [StandardProperty] {
    ANIMATABLE_STANDARD_PROPS
}

/// 查询指定属性的动画类别标志。
#[must_use]
pub const fn anim_category(prop: AnimatableProp) -> AnimCategoryFlags {
    use AnimCategoryFlags as F;
    use StandardProperty as P;
    let p = match prop {
        AnimatableProp::Standard(p) => p,
        AnimatableProp::Custom(_) => return F::PAINT.union(F::INHERITED),
    };
    let inherited = if p.is_inherited() {
        F::INHERITED
    } else {
        F::NONE
    };
    let base = match p {
        P::Color => F::PAINT.union(F::AFFECTS_CURRENT_COLOR),
        P::Transform | P::Translate | P::Scale | P::Rotate | P::Filter | P::BackdropFilter => {
            F::PAINT.union(F::AFFECTS_FIXED_CB)
        }
        P::Opacity
        | P::BackgroundColor
        | P::BorderTopColor
        | P::BorderRightColor
        | P::BorderBottomColor
        | P::BorderLeftColor
        | P::OutlineColor
        | P::TextDecorationColor
        | P::AccentColor
        | P::CaretColor
        | P::ScrollbarColor
        | P::ScrollMarginTop
        | P::ScrollMarginRight
        | P::ScrollMarginBottom
        | P::ScrollMarginLeft
        | P::ScrollPaddingTop
        | P::ScrollPaddingRight
        | P::ScrollPaddingBottom
        | P::ScrollPaddingLeft
        | P::Fill
        | P::Stroke
        | P::StrokeWidth
        | P::BorderTopLeftRadius
        | P::BorderTopRightRadius
        | P::BorderBottomRightRadius
        | P::BorderBottomLeftRadius
        | P::CornerTopLeftShape
        | P::CornerTopRightShape
        | P::CornerBottomRightShape
        | P::CornerBottomLeftShape
        | P::OutlineWidth
        | P::OutlineOffset
        | P::BoxShadow
        | P::TextShadow
        | P::TransformOrigin
        | P::ClipPath
        | P::MaskPosition
        | P::MaskSize
        | P::BackgroundPositionX
        | P::BackgroundPositionY
        | P::ObjectPosition
        | P::ZIndex
        | P::Visibility => F::PAINT,
        P::FontSize
        | P::FontWeight
        | P::FontStretch
        | P::LineHeight
        | P::LetterSpacing
        | P::WordSpacing
        | P::TextIndent
        | P::TextUnderlineOffset
        | P::TextDecorationThickness
        | P::TabSize => F::TEXT.union(F::LAYOUT),
        P::Width
        | P::Height
        | P::MinWidth
        | P::MaxWidth
        | P::MinHeight
        | P::MaxHeight
        | P::FlexBasis
        | P::FlexGrow
        | P::FlexShrink
        | P::MarginTop
        | P::MarginRight
        | P::MarginBottom
        | P::MarginLeft
        | P::PaddingTop
        | P::PaddingRight
        | P::PaddingBottom
        | P::PaddingLeft
        | P::Top
        | P::Right
        | P::Bottom
        | P::Left
        | P::BorderTopWidth
        | P::BorderRightWidth
        | P::BorderBottomWidth
        | P::BorderLeftWidth
        | P::RowGap
        | P::ColumnGap
        | P::AspectRatio
        | P::Order
        | P::GridTemplateColumns
        | P::GridTemplateRows => F::LAYOUT,
        P::Display
        | P::Position
        | P::BoxSizing
        | P::OverflowX
        | P::OverflowY
        | P::ScrollbarGutter
        | P::FlexDirection
        | P::FlexWrap
        | P::AlignContent
        | P::AlignItems
        | P::AlignSelf
        | P::JustifyContent
        | P::JustifyItems
        | P::JustifySelf
        | P::GridAutoFlow => F::LAYOUT.union(F::DISCRETE),
        P::BorderTopStyle | P::BorderRightStyle | P::BorderBottomStyle | P::BorderLeftStyle => {
            F::PAINT.union(F::LAYOUT).union(F::DISCRETE)
        }
        P::FontStyle
        | P::FontVariantCaps
        | P::FontFeatureSettings
        | P::FontVariationSettings
        | P::TextAlign
        | P::TextTransform
        | P::TextOverflow
        | P::TextWrapMode
        | P::TextWrapStyle
        | P::WhiteSpaceCollapse
        | P::WordBreak
        | P::OverflowWrap
        | P::Hyphens => F::TEXT.union(F::LAYOUT).union(F::DISCRETE),
        P::WebkitFontSmoothing => F::PAINT.union(F::DISCRETE),
        _ => F::PAINT.union(F::DISCRETE),
    };
    base.union(inherited)
}

// ============================================================================
// CSS Color 4 Oklab 预乘插值与基础标量插值
// ============================================================================

/// 按 CSS Color 4 规范在预乘 Oklab 感知均匀色空间插值两个 sRGB RGBA8 颜色。
///
/// 满足三项不变量：
/// 1. `from == to`、`t == 0.0`、`t == 1.0` 严格无损返回端点字节，零舍入漂移；
/// 2. 任一端点完全透明（`alpha == 0`）时其 RGB 通道按无力通道规则直接承接非透明端点的色相与亮度，
///    消除 `transparent -> color` 的灰黑边缘；
/// 3. 过冲或高饱和插值超出 sRGB 色域时自动走 `oklch_to_rgba8` 的 16 步确定性色度二分色域映射。
#[must_use]
pub fn interpolate_color_oklab(from: ColorRgba, to: ColorRgba, t: f64) -> ColorRgba {
    if from == to || t == 0.0 {
        return from;
    }
    if t == 1.0 {
        return to;
    }
    let [r1, g1, b1, a1_u8] = from.to_array();
    let [r2, g2, b2, a2_u8] = to.to_array();
    let a1 = f64::from(a1_u8) / 255.0;
    let a2 = f64::from(a2_u8) / 255.0;
    let a_unclamped = a1 + (a2 - a1) * t;
    let a_clamped = a_unclamped.clamp(0.0, 1.0);
    if a_clamped <= 0.0 {
        return ColorRgba::TRANSPARENT;
    }
    if a1_u8 == 0 {
        return ColorRgba::new(r2, g2, b2, channel_to_byte(a_clamped));
    }
    if a2_u8 == 0 {
        return ColorRgba::new(r1, g1, b1, channel_to_byte(a_clamped));
    }
    if a_unclamped.abs() < 1e-12 {
        return ColorRgba::TRANSPARENT;
    }
    let (l1, oa1, ob1) = linear_srgb_to_oklab(
        decode_srgb_channel(f64::from(r1) / 255.0),
        decode_srgb_channel(f64::from(g1) / 255.0),
        decode_srgb_channel(f64::from(b1) / 255.0),
    );
    let (l2, oa2, ob2) = linear_srgb_to_oklab(
        decode_srgb_channel(f64::from(r2) / 255.0),
        decode_srgb_channel(f64::from(g2) / 255.0),
        decode_srgb_channel(f64::from(b2) / 255.0),
    );
    let w1 = a1 * (1.0 - t);
    let w2 = a2 * t;
    let l = ((l1 * w1 + l2 * w2) / a_unclamped).clamp(0.0, 1.0);
    let oa = (oa1 * w1 + oa2 * w2) / a_unclamped;
    let ob = (ob1 * w1 + ob2 * w2) / a_unclamped;
    let (lr, lg, lb) = oklab_to_linear_srgb(l, oa, ob);
    const EPS: f64 = 1e-6;
    if (-EPS..=1.0 + EPS).contains(&lr)
        && (-EPS..=1.0 + EPS).contains(&lg)
        && (-EPS..=1.0 + EPS).contains(&lb)
    {
        ColorRgba::new(
            channel_to_byte(encode_srgb_channel(lr.clamp(0.0, 1.0))),
            channel_to_byte(encode_srgb_channel(lg.clamp(0.0, 1.0))),
            channel_to_byte(encode_srgb_channel(lb.clamp(0.0, 1.0))),
            channel_to_byte(a_clamped),
        )
    } else {
        let chroma = oa.hypot(ob);
        let hue = ob.atan2(oa).to_degrees();
        ColorRgba(oklch_to_rgba8(l, chroma, hue, a_clamped))
    }
}

pub(crate) fn interpolate_fixed_px(a: FixedPx, b: FixedPx, t: f64, clamp_non_neg: bool) -> FixedPx {
    if a == b || t == 0.0 {
        return a;
    }
    if t == 1.0 {
        return b;
    }
    let v = a.to_f64_px() + (b.to_f64_px() - a.to_f64_px()) * t;
    let px = FixedPx::from_f64_px(v);
    if clamp_non_neg {
        px.clamp_non_negative()
    } else {
        px
    }
}

pub(crate) fn interpolate_fixed_percent(
    a: FixedPercent,
    b: FixedPercent,
    t: f64,
    clamp_non_neg: bool,
) -> FixedPercent {
    if a == b || t == 0.0 {
        return a;
    }
    if t == 1.0 {
        return b;
    }
    let v = a.to_f64_percent() + (b.to_f64_percent() - a.to_f64_percent()) * t;
    FixedPercent::from_f64_percent(if clamp_non_neg { v.max(0.0) } else { v })
}

pub(crate) fn interpolate_fixed_factor(a: FixedFactor, b: FixedFactor, t: f64) -> FixedFactor {
    if a == b || t == 0.0 {
        return a;
    }
    if t == 1.0 {
        return b;
    }
    FixedFactor::from_f64(a.to_f64() + (b.to_f64() - a.to_f64()) * t)
}

pub(crate) fn interpolate_fixed_deg(a: FixedDeg, b: FixedDeg, t: f64) -> FixedDeg {
    if a == b || t == 0.0 {
        return a;
    }
    if t == 1.0 {
        return b;
    }
    FixedDeg::from_f64_deg(a.to_f64_deg() + (b.to_f64_deg() - a.to_f64_deg()) * t)
}

fn decompose_lp(lp: LengthPercentage) -> Option<(FixedPercent, FixedPx)> {
    match lp {
        LengthPercentage::Px(px) => Some((FixedPercent::ZERO, px)),
        LengthPercentage::Percent(pct) => Some((pct, FixedPx::ZERO)),
        LengthPercentage::Calc { percent, px } => Some((percent, px)),
        LengthPercentage::Math(_) => None,
    }
}

/// 零池分配插值 [`LengthPercentage`]：`px <-> %` 直接产出内联 `Copy` 的 `LengthPercentage::Calc`，
/// 绝不向全局 `MATH_LENGTH_POOL` 写入；非线性 `Math` 节点返回 `None` 走离散兜底。
pub(crate) fn interpolate_length_percentage(
    a: LengthPercentage,
    b: LengthPercentage,
    t: f64,
    clamp_non_neg: bool,
) -> Option<LengthPercentage> {
    if a == b {
        return Some(a);
    }
    match (a, b) {
        (LengthPercentage::Px(pa), LengthPercentage::Px(pb)) => Some(LengthPercentage::Px(
            interpolate_fixed_px(pa, pb, t, clamp_non_neg),
        )),
        (LengthPercentage::Percent(pa), LengthPercentage::Percent(pb)) => Some(
            LengthPercentage::Percent(interpolate_fixed_percent(pa, pb, t, clamp_non_neg)),
        ),
        _ => {
            let (pct_a, px_a) = decompose_lp(a)?;
            let (pct_b, px_b) = decompose_lp(b)?;
            let pct = interpolate_fixed_percent(pct_a, pct_b, t, false);
            let px = interpolate_fixed_px(px_a, px_b, t, false);
            if pct == FixedPercent::ZERO {
                Some(LengthPercentage::Px(if clamp_non_neg {
                    px.clamp_non_negative()
                } else {
                    px
                }))
            } else if px == FixedPx::ZERO {
                Some(LengthPercentage::Percent(if clamp_non_neg {
                    FixedPercent::from_raw(pct.raw().max(0))
                } else {
                    pct
                }))
            } else {
                Some(LengthPercentage::Calc { percent: pct, px })
            }
        }
    }
}

pub(crate) fn interpolate_lp_or_auto(
    a: LengthPercentageOrAuto,
    b: LengthPercentageOrAuto,
    t: f64,
    clamp_non_neg: bool,
) -> Option<LengthPercentageOrAuto> {
    match (a, b) {
        (LengthPercentageOrAuto::Value(la), LengthPercentageOrAuto::Value(lb)) => Some(
            LengthPercentageOrAuto::Value(interpolate_length_percentage(la, lb, t, clamp_non_neg)?),
        ),
        (LengthPercentageOrAuto::Auto, LengthPercentageOrAuto::Auto) => {
            Some(LengthPercentageOrAuto::Auto)
        }
        _ => None,
    }
}

fn interpolate_size_value(a: SizeValue, b: SizeValue, t: f64) -> Option<SizeValue> {
    match (a, b) {
        (SizeValue::Length(la), SizeValue::Length(lb)) => Some(SizeValue::Length(
            interpolate_length_percentage(la, lb, t, true)?,
        )),
        (x, y) if x == y => Some(x),
        _ => None,
    }
}

fn interpolate_gap(a: GapVal, b: GapVal, t: f64) -> Option<GapVal> {
    match (a, b) {
        (GapVal::Normal, GapVal::Normal) => Some(GapVal::Normal),
        (GapVal::Length(la), GapVal::Length(lb)) => Some(GapVal::Length(
            interpolate_length_percentage(la, lb, t, true)?,
        )),
        _ => None,
    }
}

fn interpolate_line_height(
    a: ComputedLineHeight,
    b: ComputedLineHeight,
    t: f64,
) -> Option<ComputedLineHeight> {
    match (a, b) {
        (ComputedLineHeight::Normal, ComputedLineHeight::Normal) => {
            Some(ComputedLineHeight::Normal)
        }
        (ComputedLineHeight::Number(na), ComputedLineHeight::Number(nb)) => {
            let v = interpolate_fixed_factor(na, nb, t);
            Some(ComputedLineHeight::Number(FixedFactor::from_f64(
                v.to_f64().max(0.0),
            )))
        }
        (ComputedLineHeight::Px(pa), ComputedLineHeight::Px(pb)) => Some(ComputedLineHeight::Px(
            interpolate_fixed_px(pa, pb, t, true),
        )),
        _ => None,
    }
}

fn spacing_to_lp(s: SpacingVal) -> LengthPercentage {
    match s {
        SpacingVal::Normal => LengthPercentage::Px(FixedPx::ZERO),
        SpacingVal::Px(px) => LengthPercentage::Px(px),
        SpacingVal::Percent(pct) => LengthPercentage::Percent(pct),
        SpacingVal::Calc(lp) => lp,
    }
}

fn lp_to_spacing(lp: LengthPercentage) -> SpacingVal {
    match lp {
        LengthPercentage::Px(px) => SpacingVal::Px(px),
        LengthPercentage::Percent(pct) => SpacingVal::Percent(pct),
        other => SpacingVal::Calc(other),
    }
}

fn interpolate_spacing(a: SpacingVal, b: SpacingVal, t: f64) -> Option<SpacingVal> {
    if a == b {
        return Some(a);
    }
    let la = spacing_to_lp(a);
    let lb = spacing_to_lp(b);
    Some(lp_to_spacing(interpolate_length_percentage(
        la, lb, t, false,
    )?))
}

fn interpolate_aspect_ratio(
    a: AspectRatioVal,
    b: AspectRatioVal,
    t: f64,
) -> Option<AspectRatioVal> {
    let lerp_ratio = |n1: FixedFactor, d1: FixedFactor, n2: FixedFactor, d2: FixedFactor| {
        let r1 = n1.to_f64() / d1.to_f64().max(1e-9);
        let r2 = n2.to_f64() / d2.to_f64().max(1e-9);
        if r1 <= 0.0 || r2 <= 0.0 || !r1.is_finite() || !r2.is_finite() {
            return None;
        }
        let r = (r1.ln() * (1.0 - t) + r2.ln() * t).exp();
        Some((FixedFactor::from_f64(r), FixedFactor::ONE))
    };
    match (a, b) {
        (AspectRatioVal::Auto, AspectRatioVal::Auto) => Some(AspectRatioVal::Auto),
        (AspectRatioVal::Ratio(n1, d1), AspectRatioVal::Ratio(n2, d2)) => {
            let (n, d) = lerp_ratio(n1, d1, n2, d2)?;
            Some(AspectRatioVal::Ratio(n, d))
        }
        (AspectRatioVal::AutoRatio(n1, d1), AspectRatioVal::AutoRatio(n2, d2)) => {
            let (n, d) = lerp_ratio(n1, d1, n2, d2)?;
            Some(AspectRatioVal::AutoRatio(n, d))
        }
        _ => None,
    }
}

fn interpolate_z_index(a: ZIndexVal, b: ZIndexVal, t: f64) -> Option<ZIndexVal> {
    match (a, b) {
        (ZIndexVal::Auto, ZIndexVal::Auto) => Some(ZIndexVal::Auto),
        (ZIndexVal::Integer(ia), ZIndexVal::Integer(ib)) => {
            let v = f64::from(ia) + (f64::from(ib) - f64::from(ia)) * t;
            Some(ZIndexVal::Integer(
                v.round().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32,
            ))
        }
        _ => None,
    }
}

fn interpolate_text_decoration_thickness(
    a: TextDecorationThicknessVal,
    b: TextDecorationThicknessVal,
    t: f64,
) -> Option<TextDecorationThicknessVal> {
    match (a, b) {
        (TextDecorationThicknessVal::Value(la), TextDecorationThicknessVal::Value(lb)) => Some(
            TextDecorationThicknessVal::Value(interpolate_length_percentage(la, lb, t, true)?),
        ),
        (x, y) if x == y => Some(x),
        _ => None,
    }
}

fn interpolate_tab_size(a: TabSizeVal, b: TabSizeVal, t: f64) -> Option<TabSizeVal> {
    match (a, b) {
        (TabSizeVal::Number(na), TabSizeVal::Number(nb)) => Some(TabSizeVal::Number(
            FixedFactor::from_f64(interpolate_fixed_factor(na, nb, t).to_f64().max(0.0)),
        )),
        (TabSizeVal::Px(pa), TabSizeVal::Px(pb)) => {
            Some(TabSizeVal::Px(interpolate_fixed_px(pa, pb, t, true)))
        }
        _ => None,
    }
}

fn interpolate_color_opt_cont(
    a: Option<ColorRgba>,
    b: Option<ColorRgba>,
    t: f64,
) -> Option<Option<ColorRgba>> {
    match (a, b) {
        (Some(ca), Some(cb)) => Some(Some(interpolate_color_oklab(ca, cb, t))),
        (None, None) => Some(None),
        _ => None,
    }
}

#[path = "animate_props.rs"]
mod props;

use props::try_interpolate_continuous;
pub use props::{copy_property_value, property_differs};

/// 判定给定属性在 `from -> to` 间是否具备连续插值路径（含 CSS Transitions 1 `visibility` 可见优先规则）。
///
/// 与 [`interpolate_property_into`] 共享唯一真值实现，用于决定 `transition-behavior: normal` 下
/// 是否允许启动过渡计时器（不可连续插值时不得在 `normal` 模式下启动空跑过渡）。
#[must_use]
pub fn can_interpolate_continuously(
    from: &ComputedStyle,
    to: &ComputedStyle,
    prop: AnimatableProp,
) -> bool {
    let mut probe = to.clone();
    try_interpolate_continuous(from, to, prop, 0.5, &mut probe)
}

/// 按规范将单个属性在进度 `t` 处插值写入 `dst`；返回 `true` 表示属性可按当前模式动画（已写入中间态或离散翻转值），
/// 返回 `false` 表示该属性不可连续插值且 `allow_discrete == false`（`dst` 已被写入目标值 `to`）。
pub fn interpolate_property_into(
    from: &ComputedStyle,
    to: &ComputedStyle,
    prop: AnimatableProp,
    t: f64,
    allow_discrete: bool,
    dst: &mut ComputedStyle,
) -> bool {
    if t == 0.0 || t == 1.0 {
        if allow_discrete || can_interpolate_continuously(from, to, prop) {
            copy_property_value(if t == 0.0 { from } else { to }, prop, dst);
            return true;
        }
        copy_property_value(to, prop, dst);
        return false;
    }
    if try_interpolate_continuous(from, to, prop, t, dst) {
        return true;
    }
    if !allow_discrete {
        copy_property_value(to, prop, dst);
        return false;
    }
    // CSS Transitions 2 `display: none <-> non-none` 特殊离散规则：全程 `(0, 1)` 保持非 `none`。
    if prop == AnimatableProp::Standard(StandardProperty::Display) {
        let (a, b) = (from.layout.display, to.layout.display);
        dst.layout.display = if a == DisplayVal::None && b != DisplayVal::None {
            if t > 0.0 { b } else { a }
        } else if a != DisplayVal::None && b == DisplayVal::None {
            if t < 1.0 { a } else { b }
        } else if t < 0.5 {
            a
        } else {
            b
        };
        return true;
    }
    if t < 0.5 {
        copy_property_value(from, prop, dst);
    } else {
        copy_property_value(to, prop, dst);
    }
    true
}

// ============================================================================
// `currentColor` 联动重算与继承动画增量传播
// ============================================================================

/// 当 `color` 发生动画变化时，重新同步同元素上所有未显式独立动画的 `currentColor` 依赖属性
/// （含 6 个默认 `currentColor` 槽位与 `cssom.current_color_exprs` 复合模板）。
pub fn resync_animated_current_color(
    style: &mut ComputedStyle,
    env: &Environment,
    explicitly_animated: WrittenProperties,
) {
    let cur = style.text.color;
    for prop in [
        StandardProperty::BorderTopColor,
        StandardProperty::BorderRightColor,
        StandardProperty::BorderBottomColor,
        StandardProperty::BorderLeftColor,
        StandardProperty::OutlineColor,
        StandardProperty::TextDecorationColor,
    ] {
        if style.initial_current_color_mask.contains(prop) && !explicitly_animated.contains(prop) {
            match prop {
                StandardProperty::BorderTopColor => style.paint.border_color.top = cur,
                StandardProperty::BorderRightColor => style.paint.border_color.right = cur,
                StandardProperty::BorderBottomColor => style.paint.border_color.bottom = cur,
                StandardProperty::BorderLeftColor => style.paint.border_color.left = cur,
                StandardProperty::OutlineColor => style.paint.outline_color = cur,
                StandardProperty::TextDecorationColor => style.text.text_decoration_color = cur,
                _ => {}
            }
        }
    }
    let exprs: Vec<_> = style
        .cssom()
        .and_then(|c| c.current_color_exprs.as_ref())
        .map(|m| {
            m.iter()
                .filter(|(p, _)| !explicitly_animated.contains(**p))
                .map(|(&p, expr)| (p, expr.clone()))
                .collect()
        })
        .unwrap_or_default();
    if exprs.is_empty() {
        return;
    }
    let used_scheme =
        compute_used_color_scheme(style.props.color_scheme.as_deref(), env.color_scheme);
    let color_ctx = ColorEvalCtx {
        current_color: EvaluatedColor::from_rgba8(cur),
        system_colors: effective_system_colors(env, used_scheme),
        used_color_scheme: used_scheme,
        calc: calc_context_for_style(style, env),
    };
    let mut exact = BTreeMap::new();
    let mut cc_props = BTreeSet::new();
    for (prop, expr) in &exprs {
        let _ = reapply_current_color_expr(
            *prop,
            expr,
            style,
            &color_ctx,
            env,
            &mut exact,
            &mut cc_props,
        );
    }
}

/// 按 CSS Backgrounds 3 计算值不变量同步动效采样后的 `border-*-width` 与 `border-*-style`：
/// 任一侧当前样式为 `none`/`hidden` 时宽度归零；可见侧若宽度未独立动画，则按目标态归零前宽度恢复。
pub fn resync_animated_border_widths(
    style: &mut ComputedStyle,
    target: &ComputedStyle,
    explicitly_animated: WrittenProperties,
) {
    let sides = [
        (
            StandardProperty::BorderTopWidth,
            style.paint.border_style.top,
            &mut style.layout.border_width.top,
        ),
        (
            StandardProperty::BorderRightWidth,
            style.paint.border_style.right,
            &mut style.layout.border_width.right,
        ),
        (
            StandardProperty::BorderBottomWidth,
            style.paint.border_style.bottom,
            &mut style.layout.border_width.bottom,
        ),
        (
            StandardProperty::BorderLeftWidth,
            style.paint.border_style.left,
            &mut style.layout.border_width.left,
        ),
    ];
    for (w_prop, cur_style, width_slot) in sides {
        if cur_style.suppresses_border_width() {
            *width_slot = FixedPx::ZERO;
        } else if !explicitly_animated.contains(w_prop) {
            *width_slot = target.unzeroed_border_width_side(w_prop);
        }
    }
}

/// 将父节点正在动画中的继承属性增量传播到未显式覆写该属性的子节点计算样式，
/// 返回本次传播实际修改的动画类别标志（父节点无动画时 O(1) 零分配短路）。
pub fn apply_inherited_animation_deltas(
    parent_target: &ComputedStyle,
    parent_animated: &ComputedStyle,
    child_written_explicit: WrittenProperties,
    dst: &mut ComputedStyle,
    env: &Environment,
) -> AnimCategoryFlags {
    if parent_target == parent_animated {
        return AnimCategoryFlags::NONE;
    }
    let mut flags = AnimCategoryFlags::NONE;
    let mut color_changed = false;
    let mut copied_current_color_expr = false;
    for &prop in INHERITED_ANIMATABLE_PROPS {
        if child_written_explicit.contains(prop) {
            continue;
        }
        let ap = AnimatableProp::Standard(prop);
        // 若父节点该属性仅因父 `color` 动画而重算了相同的 `currentColor` 模板，不覆盖子节点的 RGBA；
        // 若子节点未覆写 `color`，下方的 `resync_animated_current_color` 会按子节点色重算；
        // 若子节点显式覆写了 `color`，其自身 `currentColor` 模板继续绑定子节点前景色。
        if prop != StandardProperty::Color
            && parent_target.has_current_color_expr(prop)
            && parent_animated.has_current_color_expr(prop)
            && parent_target.current_color_template_owned(prop)
                == parent_animated.current_color_template_owned(prop)
        {
            continue;
        }
        if property_differs(parent_target, parent_animated, ap)
            || parent_target.current_color_template_owned(prop)
                != parent_animated.current_color_template_owned(prop)
        {
            copy_property_value(parent_animated, ap, dst);
            flags = flags.union(anim_category(ap));
            if prop == StandardProperty::Color {
                color_changed = true;
            } else if parent_animated.has_current_color_expr(prop) {
                copied_current_color_expr = true;
            }
        }
    }
    if color_changed || copied_current_color_expr {
        // 子节点自身显式声明或新继承的 `currentColor` 模板必须按子节点当前 `color` 重算；
        // 若子节点独立动画了某属性，由调用方在后续本节点过渡/关键帧阶段覆写。
        resync_animated_current_color(dst, env, WrittenProperties::EMPTY);
    }
    flags
}

/// 基于元素当前计算样式与环境构造单位求值 [`CalcContext`]（供 `currentColor` 联动与 `@keyframes` 停点编译共用）。
pub(crate) fn calc_context_for_style(style: &ComputedStyle, env: &Environment) -> CalcContext {
    let elem_fs = style.text.font_size.to_f64_px();
    let elem_lh = style.resolved_line_height_px();
    let scale = env.text_scale.to_f64().max(0.1);
    let root_fs = style
        .prop_state()
        .and_then(|p| p.root_font_size_px)
        .map(|m| m.to_f64())
        .unwrap_or(env.root_font_size.to_f64_px() * scale);
    let root_lh = style
        .prop_state()
        .and_then(|p| p.root_line_height_px)
        .map(|m| m.to_f64())
        .unwrap_or(root_fs * 1.2);
    CalcContext {
        root_font_size_px: root_fs,
        elem_font_size_px: elem_fs,
        root_line_height_px: root_lh,
        elem_line_height_px: elem_lh,
        viewport_width_px: env.viewport_width.to_f64_px(),
        viewport_height_px: env.viewport_height.to_f64_px(),
        container_width_px: None,
        container_height_px: None,
        cq_w_is_viewport_fallback: false,
        cq_h_is_viewport_fallback: false,
        track_viewport_use: true,
        text_scale: scale,
        scale_absolute_lengths: false,
        percent_basis_px: None,
    }
}

impl super::Animate {
    /// 纯函数：将两个 [`ComputedStyle`] 的全部差异可动画属性按进度 `t` 插值并重算 `currentColor`。
    #[must_use]
    pub fn interpolate_styles(
        from: &ComputedStyle,
        to: &ComputedStyle,
        t: f64,
        allow_discrete: bool,
        env: &Environment,
    ) -> ComputedStyle {
        if from == to || t == 1.0 {
            return to.clone();
        }
        if t == 0.0 {
            return from.clone();
        }
        let mut out = to.clone();
        let mut animated = WrittenProperties::EMPTY;
        for &prop in ANIMATABLE_STANDARD_PROPS {
            let ap = AnimatableProp::Standard(prop);
            if property_differs(from, to, ap)
                && interpolate_property_into(from, to, ap, t, allow_discrete, &mut out)
            {
                animated.insert(prop);
            }
        }
        if from.slots.is_some() || to.slots.is_some() {
            let mut ids = BTreeSet::new();
            if let Some(s) = from.slots.as_deref() {
                ids.extend(s.values.keys().copied());
            }
            if let Some(s) = to.slots.as_deref() {
                ids.extend(s.values.keys().copied());
            }
            for id in ids {
                let ap = AnimatableProp::Custom(id);
                if property_differs(from, to, ap) {
                    interpolate_property_into(from, to, ap, t, allow_discrete, &mut out);
                }
            }
        }
        if animated.contains(StandardProperty::Color) {
            resync_animated_current_color(&mut out, env, animated);
        }
        resync_animated_border_widths(&mut out, to, animated);
        out
    }
}

#[cfg(all(test, feature = "runtime-css"))]
#[path = "animate_tests.rs"]
mod tests;
