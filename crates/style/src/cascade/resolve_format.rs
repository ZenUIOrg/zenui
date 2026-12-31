//! [`ComputedStyle`] 全部标准物理长手的规范 CSS 计算值字符串格式化。
//!
//! 严禁依赖 Rust `Debug` 输出拼装 CSS 关键字：全部枚举调用 `as_css_str()`，
//! 所有 [`StandardProperty`] 分支穷举匹配（零 `_ => String::new()` 兜底），
//! 确保未显式写入或经 `initial`/`inherit`/`unset` 落盘的属性也能通过
//! `ResolveTrace::computed_value` 返回与浏览器一致的规范文本。

use zenui_css_value_parse::value::{CssValue, ListSeparator, Unit};

use super::calc_eval::{CalcContext, EvalQty, css_clamp_f64, eval_css_qty, format_css_number};
#[cfg(any(test, feature = "cssom-trace"))]
use super::calc_eval::{format_css_px, format_length_percentage};
#[cfg(any(test, feature = "cssom-trace"))]
use super::color_eval::EvaluatedColor;
use super::computed::FontVariantNumericFlags;
#[cfg(any(test, feature = "cssom-trace"))]
use super::computed::{
    AspectRatioVal, BoxShadowLayer, ComputedLineHeight, ComputedStyle, FontStyleVal,
    LineHeightExact, SpacingVal, TabSizeVal, TextDecorationLineFlags, TextShadowLayer, ZIndexVal,
};
#[cfg(any(test, feature = "cssom-trace"))]
use super::property::StandardProperty;
use super::resolve_apply_eval::{eval_integer, format_lp_text, format_value_with_lengths};
#[cfg(any(test, feature = "cssom-trace"))]
use super::shorthand::canonical_physical_prop;
use super::shorthand::serialize_css_value_raw;
#[cfg(any(test, feature = "cssom-trace"))]
use super::types::{
    CascadeDirection, ForcedColorAdjust, GapVal, LengthPercentageOrAuto, SizeValue,
    TextDecorationThicknessVal,
};

/// 将 [`ComputedStyle`] 中某标准属性的当前值格式化为浏览器兼容的计算值字符串（优先返回无损稀疏覆盖）。
#[cfg(any(test, feature = "cssom-trace"))]
pub(crate) fn format_computed_property_default(
    prop: StandardProperty,
    style: &ComputedStyle,
    exact_color: Option<EvaluatedColor>,
) -> String {
    let prop = canonical_physical_prop(prop, style.props.direction);
    if exact_color.is_none()
        && let Some(ov) = style.computed_text_overrides().and_then(|m| m.get(&prop))
    {
        return ov.as_ref().to_owned();
    }
    format_computed_property_typed(prop, style, exact_color)
}

/// 仅从 [`ComputedStyle`] 强类型字段（及可选的 `exact_color`）派生物理长手的规范 CSS 串。
#[cfg(any(test, feature = "cssom-trace"))]
pub(crate) fn format_computed_property_typed(
    prop: StandardProperty,
    style: &ComputedStyle,
    exact_color: Option<EvaluatedColor>,
) -> String {
    use StandardProperty as P;
    let prop = canonical_physical_prop(prop, style.props.direction);
    match prop {
        // --- 方向 ---
        P::Direction => match style.props.direction {
            CascadeDirection::Ltr => "ltr".to_owned(),
            CascadeDirection::Rtl => "rtl".to_owned(),
        },

        // --- 布局 ---
        P::Display => style.layout.display.as_css_str().to_owned(),
        P::Position => style.layout.position.as_css_str().to_owned(),
        P::BoxSizing => style.layout.box_sizing.as_css_str().to_owned(),
        P::Visibility => style.layout.visibility.as_css_str().to_owned(),
        P::Isolation => style.layout.isolation.as_css_str().to_owned(),
        P::ZIndex => match style.layout.z_index {
            ZIndexVal::Auto => "auto".to_owned(),
            ZIndexVal::Integer(n) => n.to_string(),
        },
        P::Order => format_css_number(f64::from(style.layout.order)),
        P::Float => style.layout.float.as_css_str().to_owned(),
        P::Clear => style.layout.clear.as_css_str().to_owned(),
        P::Top => fmt_lp_auto(style.layout.insets.top),
        P::Right => fmt_lp_auto(style.layout.insets.right),
        P::Bottom => fmt_lp_auto(style.layout.insets.bottom),
        P::Left => fmt_lp_auto(style.layout.insets.left),
        P::Width => fmt_size(style.layout.width),
        P::Height => fmt_size(style.layout.height),
        P::MinWidth => fmt_size(style.layout.min_width),
        P::MaxWidth => fmt_size(style.layout.max_width),
        P::MinHeight => fmt_size(style.layout.min_height),
        P::MaxHeight => fmt_size(style.layout.max_height),
        P::AspectRatio => match style.layout.aspect_ratio {
            AspectRatioVal::Auto => "auto".to_owned(),
            AspectRatioVal::Ratio(n, d) => {
                format!(
                    "{} / {}",
                    format_css_number(n.to_f64()),
                    format_css_number(d.to_f64())
                )
            }
            AspectRatioVal::AutoRatio(n, d) => {
                format!(
                    "auto {} / {}",
                    format_css_number(n.to_f64()),
                    format_css_number(d.to_f64())
                )
            }
        },
        P::MarginTop => fmt_lp_auto(style.layout.margin.top),
        P::MarginRight => fmt_lp_auto(style.layout.margin.right),
        P::MarginBottom => fmt_lp_auto(style.layout.margin.bottom),
        P::MarginLeft => fmt_lp_auto(style.layout.margin.left),
        P::PaddingTop => format_length_percentage(style.layout.padding.top),
        P::PaddingRight => format_length_percentage(style.layout.padding.right),
        P::PaddingBottom => format_length_percentage(style.layout.padding.bottom),
        P::PaddingLeft => format_length_percentage(style.layout.padding.left),
        P::BorderTopWidth => format_css_px(style.layout.border_width.top.to_f64_px()),
        P::BorderRightWidth => format_css_px(style.layout.border_width.right.to_f64_px()),
        P::BorderBottomWidth => format_css_px(style.layout.border_width.bottom.to_f64_px()),
        P::BorderLeftWidth => format_css_px(style.layout.border_width.left.to_f64_px()),
        P::OverflowX => style.layout.overflow_x.as_css_str().to_owned(),
        P::OverflowY => style.layout.overflow_y.as_css_str().to_owned(),
        P::OverscrollBehaviorX => style.layout.overscroll_x.as_css_str().to_owned(),
        P::OverscrollBehaviorY => style.layout.overscroll_y.as_css_str().to_owned(),
        P::FlexDirection => style.layout.flex_direction.as_css_str().to_owned(),
        P::FlexWrap => style.layout.flex_wrap.as_css_str().to_owned(),
        P::FlexGrow => format_css_number(style.layout.flex_grow.to_f64()),
        P::FlexShrink => format_css_number(style.layout.flex_shrink.to_f64()),
        P::FlexBasis => fmt_size(style.layout.flex_basis),
        P::AlignContent => style.layout.align_content.as_css_str().to_owned(),
        P::AlignItems => style.layout.align_items.as_css_str().to_owned(),
        P::AlignSelf => style.layout.align_self.as_css_str().to_owned(),
        P::JustifyContent => style.layout.justify_content.as_css_str().to_owned(),
        P::JustifyItems => style
            .cssom()
            .and_then(|c| c.legacy_justify_items)
            .map_or_else(
                || style.layout.justify_items.as_css_str().to_owned(),
                |leg| leg.as_css_str().to_owned(),
            ),
        P::JustifySelf => style.layout.justify_self.as_css_str().to_owned(),
        P::RowGap => fmt_gap(style.layout.row_gap),
        P::ColumnGap => fmt_gap(style.layout.column_gap),
        P::GridAutoFlow => style.layout.grid_auto_flow.as_css_str().to_owned(),

        // --- 网格轨道 ---
        P::GridTemplateColumns => style
            .grid
            .as_ref()
            .and_then(|g| g.template_columns.as_deref())
            .unwrap_or("none")
            .to_owned(),
        P::GridTemplateRows => style
            .grid
            .as_ref()
            .and_then(|g| g.template_rows.as_deref())
            .unwrap_or("none")
            .to_owned(),
        P::GridTemplateAreas => style
            .grid
            .as_ref()
            .and_then(|g| g.template_areas.as_deref())
            .unwrap_or("none")
            .to_owned(),
        P::GridAutoColumns => style
            .grid
            .as_ref()
            .and_then(|g| g.auto_columns.as_deref())
            .unwrap_or("auto")
            .to_owned(),
        P::GridAutoRows => style
            .grid
            .as_ref()
            .and_then(|g| g.auto_rows.as_deref())
            .unwrap_or("auto")
            .to_owned(),
        P::GridColumnStart => style
            .grid
            .as_ref()
            .and_then(|g| g.column_start.as_deref())
            .unwrap_or("auto")
            .to_owned(),
        P::GridColumnEnd => style
            .grid
            .as_ref()
            .and_then(|g| g.column_end.as_deref())
            .unwrap_or("auto")
            .to_owned(),
        P::GridRowStart => style
            .grid
            .as_ref()
            .and_then(|g| g.row_start.as_deref())
            .unwrap_or("auto")
            .to_owned(),
        P::GridRowEnd => style
            .grid
            .as_ref()
            .and_then(|g| g.row_end.as_deref())
            .unwrap_or("auto")
            .to_owned(),

        // --- 文本与字体 ---
        P::Color => exact_color
            .map(EvaluatedColor::to_css_string)
            .or_else(|| style.color_css().map(|s| s.as_ref().to_owned()))
            .unwrap_or_else(|| EvaluatedColor::from_rgba8(style.text.color).to_css_string()),
        P::FontFamily => style.text.font_family.as_str().to_owned(),
        P::FontSize => format_css_px(style.text.font_size.to_f64_px()),
        P::FontWeight => style.font_weight_exact().map_or_else(
            || style.text.font_weight.to_string(),
            |w| format_css_number(w.to_f64()),
        ),
        P::FontStyle => {
            let cdeg = style.font_oblique_angle_cdeg();
            if style.text.font_style == FontStyleVal::Oblique && cdeg != 0 {
                format!("oblique {}deg", format_css_number(f64::from(cdeg) / 100.0))
            } else {
                style.text.font_style.as_css_str().to_owned()
            }
        }
        P::FontStretch => format!(
            "{}%",
            format_css_number(style.text.font_stretch.to_f64_percent())
        ),
        P::FontVariantCaps => style.text.font_variant_caps.as_css_str().to_owned(),
        P::FontVariantNumeric => fmt_font_variant_numeric(style.text.font_variant_numeric),
        P::LineHeight => {
            if let Some(exact) = style.line_height_exact() {
                let used_px = match exact {
                    LineHeightExact::Number(n) => {
                        (n.to_f64() * style.text.font_size.to_f64_px()).min(f64::from(f32::MAX))
                    }
                    LineHeightExact::Px(px) => px.to_f64(),
                };
                format!("{}px", format_css_number(used_px))
            } else {
                match style.text.line_height {
                    ComputedLineHeight::Normal => "normal".to_owned(),
                    ComputedLineHeight::Number(f) => {
                        let used_px = (f.to_f64() * style.text.font_size.to_f64_px())
                            .min(f64::from(f32::MAX));
                        format!("{}px", format_css_number(used_px))
                    }
                    ComputedLineHeight::Px(px) => format_css_px(px.to_f64_px()),
                }
            }
        }
        P::LetterSpacing => fmt_spacing(style.text.letter_spacing),
        P::WordSpacing => match style.text.word_spacing {
            SpacingVal::Normal => "0px".to_owned(),
            other => fmt_spacing(other),
        },
        P::TextAlign => style.text.text_align.as_css_str().to_owned(),
        P::TextIndent => {
            let mut s = format_length_percentage(style.text.text_indent);
            if style.text.text_indent_flags.hanging() {
                s.push_str(" hanging");
            }
            if style.text.text_indent_flags.each_line() {
                s.push_str(" each-line");
            }
            s
        }
        P::TextTransform => style.text.text_transform.as_css_str().to_owned(),
        P::TextOverflow => style.text.text_overflow.to_css_string(),
        P::TextDecorationLine => fmt_text_decoration_line(style.text.text_decoration_line),
        P::TextDecorationColor => exact_color
            .unwrap_or_else(|| EvaluatedColor::from_rgba8(style.text.text_decoration_color))
            .to_css_string(),
        P::TextDecorationStyle => style.text.text_decoration_style.as_css_str().to_owned(),
        P::TextDecorationThickness => match style.text.text_decoration_thickness {
            TextDecorationThicknessVal::Auto => "auto".to_owned(),
            TextDecorationThicknessVal::FromFont => "from-font".to_owned(),
            TextDecorationThicknessVal::Value(lp) => format_length_percentage(lp),
        },
        P::TextUnderlineOffset => fmt_lp_auto(style.text.text_underline_offset),
        P::TextWrapMode => style.text.text_wrap_mode.as_css_str().to_owned(),
        P::TextWrapStyle => style.text.text_wrap_style.as_css_str().to_owned(),
        P::WhiteSpaceCollapse => style.text.white_space_collapse.as_css_str().to_owned(),
        P::WordBreak => style.text.word_break.as_css_str().to_owned(),
        P::OverflowWrap => style.text.overflow_wrap.as_css_str().to_owned(),
        P::Hyphens => style.text.hyphens.as_css_str().to_owned(),
        P::TabSize => match style.text.tab_size {
            TabSizeVal::Number(f) => format_css_number(f.to_f64()),
            TabSizeVal::Px(px) => format_css_px(px.to_f64_px()),
        },
        P::WebkitFontSmoothing => style.text.font_smoothing.as_css_str().to_owned(),
        P::WebkitHyphens | P::MozOsxFontSmoothing | P::WebkitBackdropFilter => String::new(),
        P::WebkitLineClamp => {
            if style.text.line_clamp == 0 {
                "none".to_owned()
            } else {
                style.text.line_clamp.to_string()
            }
        }

        // --- 绘制 ---
        P::BackgroundColor => exact_color
            .unwrap_or_else(|| EvaluatedColor::from_rgba8(style.paint.background_color))
            .to_css_string(),
        P::BackgroundImage => style
            .paint
            .background_image
            .as_deref()
            .unwrap_or("none")
            .to_owned(),
        P::BackgroundSize => style
            .paint
            .background_size
            .as_deref()
            .unwrap_or("auto")
            .to_owned(),
        P::BackgroundPositionX => format_length_percentage(style.paint.background_position_x),
        P::BackgroundPositionY => format_length_percentage(style.paint.background_position_y),
        P::BackgroundRepeat => style.paint.background_repeat.as_css_str().to_owned(),
        P::BackgroundOrigin => style.paint.background_origin.as_css_str().to_owned(),
        P::BackgroundClip => style.paint.background_clip.as_css_str().to_owned(),
        P::BackgroundAttachment => style.paint.background_attachment.as_css_str().to_owned(),
        P::BackgroundBlendMode => style.paint.background_blend_mode.as_css_str().to_owned(),
        P::BorderTopColor => exact_color
            .unwrap_or_else(|| EvaluatedColor::from_rgba8(style.paint.border_color.top))
            .to_css_string(),
        P::BorderRightColor => exact_color
            .unwrap_or_else(|| EvaluatedColor::from_rgba8(style.paint.border_color.right))
            .to_css_string(),
        P::BorderBottomColor => exact_color
            .unwrap_or_else(|| EvaluatedColor::from_rgba8(style.paint.border_color.bottom))
            .to_css_string(),
        P::BorderLeftColor => exact_color
            .unwrap_or_else(|| EvaluatedColor::from_rgba8(style.paint.border_color.left))
            .to_css_string(),
        P::BorderTopStyle => style.paint.border_style.top.as_css_str().to_owned(),
        P::BorderRightStyle => style.paint.border_style.right.as_css_str().to_owned(),
        P::BorderBottomStyle => style.paint.border_style.bottom.as_css_str().to_owned(),
        P::BorderLeftStyle => style.paint.border_style.left.as_css_str().to_owned(),
        P::BorderTopLeftRadius => format_corner_radius(
            style.paint.border_radius.top_left,
            style.paint.border_radius_y.as_deref().map(|y| y.top_left),
        ),
        P::BorderTopRightRadius => format_corner_radius(
            style.paint.border_radius.top_right,
            style.paint.border_radius_y.as_deref().map(|y| y.top_right),
        ),
        P::BorderBottomRightRadius => format_corner_radius(
            style.paint.border_radius.bottom_right,
            style
                .paint
                .border_radius_y
                .as_deref()
                .map(|y| y.bottom_right),
        ),
        P::BorderBottomLeftRadius => format_corner_radius(
            style.paint.border_radius.bottom_left,
            style
                .paint
                .border_radius_y
                .as_deref()
                .map(|y| y.bottom_left),
        ),
        P::CornerTopLeftShape => style
            .paint
            .corner_shapes_or_default()
            .top_left
            .to_css_string(),
        P::CornerTopRightShape => style
            .paint
            .corner_shapes_or_default()
            .top_right
            .to_css_string(),
        P::CornerBottomRightShape => style
            .paint
            .corner_shapes_or_default()
            .bottom_right
            .to_css_string(),
        P::CornerBottomLeftShape => style
            .paint
            .corner_shapes_or_default()
            .bottom_left
            .to_css_string(),
        P::OutlineColor => exact_color
            .unwrap_or_else(|| EvaluatedColor::from_rgba8(style.paint.outline_color))
            .to_css_string(),
        P::OutlineStyle => style.paint.outline_style.as_css_str().to_owned(),
        P::OutlineWidth => format_css_px(style.paint.outline_width.to_f64_px()),
        P::OutlineOffset => format_css_px(style.paint.outline_offset.to_f64_px()),
        P::BoxShadow => match &style.paint.box_shadow {
            None => "none".to_owned(),
            Some(layers) => fmt_box_shadows(layers),
        },
        P::TextShadow => match &style.paint.text_shadow {
            None => "none".to_owned(),
            Some(layers) => fmt_text_shadows(layers),
        },
        P::Opacity => format_css_number(style.paint.opacity.to_f64()),
        P::AccentColor => match style.paint.accent_color {
            None => "auto".to_owned(),
            Some(rgba) => exact_color
                .unwrap_or_else(|| EvaluatedColor::from_rgba8(rgba))
                .to_css_string(),
        },
        P::CaretColor => match style.paint.caret_color {
            None => format_computed_property_typed(P::Color, style, None),
            Some(rgba) => exact_color
                .unwrap_or_else(|| EvaluatedColor::from_rgba8(rgba))
                .to_css_string(),
        },
        P::Fill => match style.paint.fill {
            None => "none".to_owned(),
            Some(rgba) => exact_color
                .unwrap_or_else(|| EvaluatedColor::from_rgba8(rgba))
                .to_css_string(),
        },
        P::Stroke => match style.paint.stroke {
            None => "none".to_owned(),
            Some(rgba) => exact_color
                .unwrap_or_else(|| EvaluatedColor::from_rgba8(rgba))
                .to_css_string(),
        },
        P::StrokeWidth => format_length_percentage(style.paint.stroke_width),
        P::ObjectFit => style.paint.object_fit.as_css_str().to_owned(),
        P::ObjectPosition => style
            .paint
            .object_position
            .as_deref()
            .unwrap_or("50% 50%")
            .to_owned(),

        // --- 稀疏效果 ---
        P::Transform => style
            .effects
            .as_ref()
            .and_then(|e| e.transform.as_deref())
            .unwrap_or("none")
            .to_owned(),
        P::TransformOrigin => match style.effects.as_ref().and_then(|e| e.transform_origin) {
            Some((x, y)) => format!(
                "{} {}",
                format_length_percentage(x),
                format_length_percentage(y)
            ),
            None => "50% 50%".to_owned(),
        },
        P::Translate => match style.effects.as_ref().and_then(|e| e.translate) {
            Some((x, y)) => format!(
                "{} {}",
                format_length_percentage(x),
                format_length_percentage(y)
            ),
            None => "none".to_owned(),
        },
        P::Scale => match style.effects.as_ref().and_then(|e| e.scale) {
            Some((sx, sy)) if sx == sy => format_css_number(sx.to_f64()),
            Some((sx, sy)) => format!(
                "{} {}",
                format_css_number(sx.to_f64()),
                format_css_number(sy.to_f64())
            ),
            None => "none".to_owned(),
        },
        P::Rotate => match style.effects.as_ref().and_then(|e| e.rotate) {
            Some(deg) => format!("{}deg", format_css_number(deg.to_f64_deg())),
            None => "none".to_owned(),
        },
        P::Filter => style
            .effects
            .as_ref()
            .and_then(|e| e.filter.as_deref())
            .unwrap_or("none")
            .to_owned(),
        P::BackdropFilter => style
            .effects
            .as_ref()
            .and_then(|e| e.backdrop_filter.as_deref())
            .unwrap_or("none")
            .to_owned(),
        P::MixBlendMode => style
            .effects
            .as_ref()
            .map(|e| e.mix_blend_mode)
            .unwrap_or_default()
            .as_css_str()
            .to_owned(),
        P::ClipPath => style
            .effects
            .as_ref()
            .and_then(|e| e.clip_path.as_deref())
            .unwrap_or("none")
            .to_owned(),
        P::WillChange => style
            .effects
            .as_ref()
            .and_then(|e| e.will_change.as_deref())
            .unwrap_or("auto")
            .to_owned(),
        P::TransitionProperty => style
            .effects
            .as_ref()
            .and_then(|e| e.transition_property.as_deref())
            .unwrap_or("all")
            .to_owned(),
        P::TransitionDuration => fmt_ms_as_s(
            style
                .effects
                .as_ref()
                .map(|e| e.transition_duration.millis())
                .unwrap_or(0),
        ),
        P::TransitionTimingFunction => style
            .effects
            .as_ref()
            .and_then(|e| e.transition_timing_function.as_deref())
            .unwrap_or("ease")
            .to_owned(),
        P::TransitionDelay => fmt_ms_as_s(
            style
                .effects
                .as_ref()
                .map(|e| e.transition_delay.millis())
                .unwrap_or(0),
        ),
        P::AnimationName => style
            .effects
            .as_ref()
            .and_then(|e| e.animation_name.as_deref())
            .unwrap_or("none")
            .to_owned(),
        P::AnimationDuration => fmt_ms_as_s(
            style
                .effects
                .as_ref()
                .map(|e| e.animation_duration.millis())
                .unwrap_or(0),
        ),
        P::AnimationTimingFunction => style
            .effects
            .as_ref()
            .and_then(|e| e.animation_timing_function.as_deref())
            .unwrap_or("ease")
            .to_owned(),
        P::AnimationDelay => fmt_ms_as_s(
            style
                .effects
                .as_ref()
                .map(|e| e.animation_delay.millis())
                .unwrap_or(0),
        ),
        P::AnimationIterationCount => style
            .effects
            .as_ref()
            .and_then(|e| e.animation_iteration_count.as_deref())
            .unwrap_or("1")
            .to_owned(),
        P::AnimationDirection => style
            .effects
            .as_ref()
            .and_then(|e| e.animation_direction.as_deref())
            .unwrap_or("normal")
            .to_owned(),
        P::AnimationFillMode => style
            .effects
            .as_ref()
            .and_then(|e| e.animation_fill_mode.as_deref())
            .unwrap_or("none")
            .to_owned(),
        P::AnimationPlayState => style
            .effects
            .as_ref()
            .and_then(|e| e.animation_play_state.as_deref())
            .unwrap_or("running")
            .to_owned(),

        // --- 节点属性 ---
        P::Cursor => style.props.cursor.as_css_str().to_owned(),
        P::PointerEvents => style.props.pointer_events.as_css_str().to_owned(),
        P::UserSelect | P::WebkitUserSelect => style.props.user_select.as_css_str().to_owned(),
        P::TouchAction => style
            .props
            .touch_action
            .as_deref()
            .unwrap_or("auto")
            .to_owned(),
        P::Resize => style.props.resize.as_css_str().to_owned(),
        P::ScrollMarginTop => format_css_px(style.props.scroll_margin.top.to_f64_px()),
        P::ScrollMarginRight => format_css_px(style.props.scroll_margin.right.to_f64_px()),
        P::ScrollMarginBottom => format_css_px(style.props.scroll_margin.bottom.to_f64_px()),
        P::ScrollMarginLeft => format_css_px(style.props.scroll_margin.left.to_f64_px()),
        P::ScrollPaddingTop => fmt_lp_auto(style.props.scroll_padding.top),
        P::ScrollPaddingRight => fmt_lp_auto(style.props.scroll_padding.right),
        P::ScrollPaddingBottom => fmt_lp_auto(style.props.scroll_padding.bottom),
        P::ScrollPaddingLeft => fmt_lp_auto(style.props.scroll_padding.left),
        P::ScrollSnapType => style.props.scroll_snap_type.as_css_str().to_owned(),
        P::ScrollSnapAlign => style.props.scroll_snap_align.to_css_string(),
        P::ScrollSnapStop => style.props.scroll_snap_stop.as_css_str().to_owned(),
        P::ScrollbarGutter => style.props.scrollbar_gutter.as_css_str().to_owned(),
        P::ScrollBehavior => style.props.scroll_behavior.as_css_str().to_owned(),
        P::ListStyleType => style
            .props
            .list_style_type
            .as_deref()
            .unwrap_or("disc")
            .to_owned(),
        P::ListStylePosition => style.props.list_style_position.as_css_str().to_owned(),
        P::Content => style
            .props
            .content
            .as_deref()
            .unwrap_or("normal")
            .to_owned(),
        P::ForcedColorAdjust => match style.props.forced_color_adjust {
            ForcedColorAdjust::Auto => "auto".to_owned(),
            ForcedColorAdjust::None => "none".to_owned(),
            ForcedColorAdjust::PreserveParentColor => "preserve-parent-color".to_owned(),
        },
        P::ColorScheme => style
            .props
            .color_scheme
            .as_deref()
            .unwrap_or("normal")
            .to_owned(),
        P::ImageRendering => style.props.image_rendering.as_css_str().to_owned(),
        P::ScrollbarColor => match style.props.scrollbar_color {
            None => "auto".to_owned(),
            Some((thumb, track)) => format!(
                "{} {}",
                EvaluatedColor::from_rgba8(thumb).to_css_string(),
                EvaluatedColor::from_rgba8(track).to_css_string()
            ),
        },
        P::ScrollbarWidth => style.props.scrollbar_width.as_css_str().to_owned(),
        P::ContainerType => style.props.container_type.as_css_str().to_owned(),
        P::ContainerName => style
            .props
            .container_name
            .as_deref()
            .unwrap_or("none")
            .to_owned(),
        P::FontFeatureSettings => style
            .text
            .font_features
            .as_str()
            .unwrap_or("normal")
            .to_owned(),
        P::FontVariationSettings => style
            .text
            .font_variations
            .as_str()
            .unwrap_or("normal")
            .to_owned(),

        // --- 其余未设强类型槽位的合法长手 ---
        P::FieldSizing => "fixed".to_owned(),
        P::TableLayout => "auto".to_owned(),
        P::CaptionSide => "top".to_owned(),
        P::InterpolateSize => "numeric-only".to_owned(),
        P::BorderCollapse => "separate".to_owned(),
        P::BorderSpacing => "0px".to_owned(),
        P::Zoom => "1".to_owned(),
        P::AnimationTimeline => "auto".to_owned(),
        P::AnimationRangeStart | P::AnimationRangeEnd => "normal".to_owned(),
        P::ListStyleImage => "none".to_owned(),
        P::Appearance => "none".to_owned(),
        P::ColumnCount | P::ColumnWidth | P::ColumnHeight | P::ColumnWrap => "auto".to_owned(),
        P::BreakBefore | P::BreakInside | P::BreakAfter => "auto".to_owned(),
        P::BoxDecorationBreak | P::WebkitBoxDecorationBreak => "slice".to_owned(),
        P::Perspective => "none".to_owned(),
        P::PerspectiveOrigin => "50% 50%".to_owned(),
        P::TransformStyle => "flat".to_owned(),
        P::TransformBox => style
            .effects
            .as_deref()
            .map_or(super::computed::TransformBoxVal::ViewBox, |e| {
                e.transform_box
            })
            .as_css_str()
            .to_owned(),
        P::BackfaceVisibility => "visible".to_owned(),
        P::MaskImage
        | P::MaskComposite
        | P::MaskMode
        | P::MaskSize
        | P::MaskClip
        | P::MaskOrigin
        | P::MaskPosition
        | P::MaskRepeat => super::computed_mask::format_mask_layer_prop_typed(prop, style),
        P::MaskType => "luminance".to_owned(),
        P::VerticalAlign => "baseline".to_owned(),
        P::WebkitBoxOrient => style.webkit_box_orient.as_css_str().to_owned(),
        P::TransitionBehavior => "normal".to_owned(),
        P::Contain => style.props.contain.as_css_string(),

        // --- 简写与逻辑属性（通常不直接作为独立物理槽位存储） ---
        P::All
        | P::Container
        | P::Inset
        | P::InsetInline
        | P::InsetBlock
        | P::InsetInlineStart
        | P::InsetInlineEnd
        | P::InsetBlockStart
        | P::InsetBlockEnd
        | P::GridColumn
        | P::GridRow
        | P::Margin
        | P::MarginInline
        | P::MarginBlock
        | P::MarginInlineStart
        | P::MarginInlineEnd
        | P::MarginBlockStart
        | P::MarginBlockEnd
        | P::InlineSize
        | P::BlockSize
        | P::MinInlineSize
        | P::MaxInlineSize
        | P::MinBlockSize
        | P::MaxBlockSize
        | P::Flex
        | P::FlexFlow
        | P::GridArea
        | P::Grid
        | P::GridTemplate
        | P::Animation
        | P::AnimationRange
        | P::Mask
        | P::ScrollMargin
        | P::ScrollMarginInline
        | P::ScrollMarginBlock
        | P::ScrollMarginInlineStart
        | P::ScrollMarginInlineEnd
        | P::ScrollMarginBlockStart
        | P::ScrollMarginBlockEnd
        | P::ScrollPadding
        | P::ScrollPaddingInline
        | P::ScrollPaddingBlock
        | P::ScrollPaddingInlineStart
        | P::ScrollPaddingInlineEnd
        | P::ScrollPaddingBlockStart
        | P::ScrollPaddingBlockEnd
        | P::ListStyle
        | P::Columns
        | P::PlaceContent
        | P::PlaceItems
        | P::Gap
        | P::PlaceSelf
        | P::Overflow
        | P::OverflowInline
        | P::OverflowBlock
        | P::OverscrollBehavior
        | P::OverscrollBehaviorInline
        | P::OverscrollBehaviorBlock
        | P::BorderRadius
        | P::BorderStartStartRadius
        | P::BorderStartEndRadius
        | P::BorderEndEndRadius
        | P::BorderEndStartRadius
        | P::CornerShape
        | P::CornerStartStartShape
        | P::CornerStartEndShape
        | P::CornerEndEndShape
        | P::CornerEndStartShape
        | P::Border
        | P::BorderInline
        | P::BorderBlock
        | P::BorderInlineStart
        | P::BorderInlineEnd
        | P::BorderBlockStart
        | P::BorderBlockEnd
        | P::BorderTop
        | P::BorderRight
        | P::BorderBottom
        | P::BorderLeft
        | P::BorderWidth
        | P::BorderInlineWidth
        | P::BorderBlockWidth
        | P::BorderInlineStartWidth
        | P::BorderInlineEndWidth
        | P::BorderBlockStartWidth
        | P::BorderBlockEndWidth
        | P::BorderStyle
        | P::BorderInlineStyle
        | P::BorderBlockStyle
        | P::BorderInlineStartStyle
        | P::BorderInlineEndStyle
        | P::BorderBlockStartStyle
        | P::BorderBlockEndStyle
        | P::BorderColor
        | P::BorderInlineColor
        | P::BorderBlockColor
        | P::BorderInlineStartColor
        | P::BorderInlineEndColor
        | P::BorderBlockStartColor
        | P::BorderBlockEndColor
        | P::Background
        | P::BackgroundPosition
        | P::Padding
        | P::PaddingInline
        | P::PaddingBlock
        | P::PaddingInlineStart
        | P::PaddingInlineEnd
        | P::PaddingBlockStart
        | P::PaddingBlockEnd
        | P::Font
        | P::TextWrap
        | P::WhiteSpace
        | P::TextDecoration
        | P::Outline
        | P::Transition => String::new(),
    }
}

#[cfg(any(test, feature = "cssom-trace"))]
fn fmt_lp_auto(v: LengthPercentageOrAuto) -> String {
    match v {
        LengthPercentageOrAuto::Auto => "auto".to_owned(),
        LengthPercentageOrAuto::Value(lp) => format_length_percentage(lp),
    }
}

#[cfg(any(test, feature = "cssom-trace"))]
fn fmt_size(v: SizeValue) -> String {
    match v {
        SizeValue::Auto => "auto".to_owned(),
        SizeValue::Content => "content".to_owned(),
        SizeValue::None => "none".to_owned(),
        SizeValue::MinContent => "min-content".to_owned(),
        SizeValue::MaxContent => "max-content".to_owned(),
        SizeValue::FitContent => "fit-content".to_owned(),
        SizeValue::Stretch => "stretch".to_owned(),
        SizeValue::Length(lp) => format_length_percentage(lp),
    }
}

#[cfg(any(test, feature = "cssom-trace"))]
fn fmt_gap(v: GapVal) -> String {
    match v {
        GapVal::Normal => "normal".to_owned(),
        GapVal::Length(lp) => format_length_percentage(lp),
    }
}

#[cfg(any(test, feature = "cssom-trace"))]
fn fmt_spacing(v: SpacingVal) -> String {
    match v {
        SpacingVal::Normal => "normal".to_owned(),
        SpacingVal::Px(px) => format_css_px(px.to_f64_px()),
        SpacingVal::Percent(pct) => format!("{}%", format_css_number(pct.to_f64_percent())),
        SpacingVal::Calc(lp) => format_length_percentage(lp),
    }
}

#[cfg(any(test, feature = "cssom-trace"))]
fn fmt_ms_as_s(ms: i32) -> String {
    format!("{}s", format_css_number(f64::from(ms) / 1000.0))
}

pub(crate) fn fmt_font_variant_numeric(flags: FontVariantNumericFlags) -> String {
    if flags == FontVariantNumericFlags::NORMAL {
        return "normal".to_owned();
    }
    let mut parts = Vec::new();
    for (bit, name) in [
        (FontVariantNumericFlags::LINING_NUMS, "lining-nums"),
        (FontVariantNumericFlags::OLDSTYLE_NUMS, "oldstyle-nums"),
        (
            FontVariantNumericFlags::PROPORTIONAL_NUMS,
            "proportional-nums",
        ),
        (FontVariantNumericFlags::TABULAR_NUMS, "tabular-nums"),
        (
            FontVariantNumericFlags::DIAGONAL_FRACTIONS,
            "diagonal-fractions",
        ),
        (
            FontVariantNumericFlags::STACKED_FRACTIONS,
            "stacked-fractions",
        ),
        (FontVariantNumericFlags::ORDINAL, "ordinal"),
        (FontVariantNumericFlags::SLASHED_ZERO, "slashed-zero"),
    ] {
        if flags.contains(bit) {
            parts.push(name);
        }
    }
    parts.join(" ")
}

#[cfg(any(test, feature = "cssom-trace"))]
fn fmt_text_decoration_line(flags: TextDecorationLineFlags) -> String {
    if flags == TextDecorationLineFlags::NONE {
        return "none".to_owned();
    }
    let mut parts = Vec::new();
    if flags.contains(TextDecorationLineFlags::UNDERLINE) {
        parts.push("underline");
    }
    if flags.contains(TextDecorationLineFlags::OVERLINE) {
        parts.push("overline");
    }
    if flags.contains(TextDecorationLineFlags::LINE_THROUGH) {
        parts.push("line-through");
    }
    parts.join(" ")
}

#[cfg(any(test, feature = "cssom-trace"))]
fn fmt_box_shadows(layers: &[BoxShadowLayer]) -> String {
    if layers.is_empty() {
        return "none".to_owned();
    }
    layers
        .iter()
        .map(|l| {
            let mut s = format!(
                "{} {} {} {} {}",
                EvaluatedColor::from_rgba8(l.color).to_css_string(),
                format_css_px(l.offset_x.to_f64_px()),
                format_css_px(l.offset_y.to_f64_px()),
                format_css_px(l.blur_radius.to_f64_px()),
                format_css_px(l.spread_radius.to_f64_px()),
            );
            if l.inset {
                s.push_str(" inset");
            }
            s
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(any(test, feature = "cssom-trace"))]
fn format_corner_radius(
    x: super::types::LengthPercentage,
    y_opt: Option<super::types::LengthPercentage>,
) -> String {
    let tx = format_length_percentage(x);
    match y_opt {
        Some(y) if y != x => format!("{tx} {}", format_length_percentage(y)),
        _ => tx,
    }
}

#[cfg(any(test, feature = "cssom-trace"))]
fn fmt_text_shadows(layers: &[TextShadowLayer]) -> String {
    if layers.is_empty() {
        return "none".to_owned();
    }
    layers
        .iter()
        .map(|l| {
            format!(
                "{} {} {} {}",
                EvaluatedColor::from_rgba8(l.color).to_css_string(),
                format_css_px(l.offset_x.to_f64_px()),
                format_css_px(l.offset_y.to_f64_px()),
                format_css_px(l.blur_radius.to_f64_px()),
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// 规范化格式化 `transition-timing-function` / `animation-timing-function`（支持逗号列表、
/// `cubic-bezier()` / `steps()` 钳制求值以及 CSS Easing 2 `linear()` 停止点规范化）。
pub(crate) fn format_timing_fn(value: &CssValue, ctx: &CalcContext) -> String {
    if let CssValue::List {
        separator: ListSeparator::Comma,
        items,
    } = value
    {
        return items
            .iter()
            .map(|item| format_single_timing_fn(item, ctx))
            .collect::<Vec<_>>()
            .join(", ");
    }
    format_single_timing_fn(value, ctx)
}

fn format_single_timing_fn(value: &CssValue, ctx: &CalcContext) -> String {
    match value {
        CssValue::Function { name, args } if name.eq_ignore_ascii_case("cubic-bezier") => {
            if args.len() == 4 {
                let eval_num = |v: &CssValue, clamp_unit: bool| -> String {
                    if let Some(n) = eval_css_qty(v, ctx).and_then(|q| q.to_number()) {
                        let out = if clamp_unit {
                            css_clamp_f64(n, 0.0, 1.0)
                        } else {
                            n
                        };
                        format_css_number(out)
                    } else {
                        serialize_css_value_raw(v)
                    }
                };
                return format!(
                    "cubic-bezier({}, {}, {}, {})",
                    eval_num(&args[0], true),
                    eval_num(&args[1], false),
                    eval_num(&args[2], true),
                    eval_num(&args[3], false),
                );
            }
            serialize_css_value_raw(value).to_ascii_lowercase()
        }
        CssValue::Function { name, args } if name.eq_ignore_ascii_case("steps") => {
            let jump_lower = args.get(1).and_then(|v| match v {
                CssValue::Ident(s) => Some(s.to_ascii_lowercase()),
                _ => None,
            });
            let min_steps = if jump_lower.as_deref() == Some("jump-none") {
                2
            } else {
                1
            };
            let count = args
                .first()
                .and_then(|v| eval_integer(v, ctx))
                .map_or(min_steps, |n| n.max(min_steps));
            match jump_lower.as_deref() {
                None | Some("end" | "jump-end") => format!("steps({count})"),
                Some(j) => format!("steps({count}, {j})"),
            }
        }
        CssValue::Function { name, args } if name.eq_ignore_ascii_case("linear") => {
            if let Some(canon) = format_canonical_linear_fn(args, ctx) {
                canon
            } else {
                serialize_css_value_raw(value).to_ascii_lowercase()
            }
        }
        CssValue::Ident(s) if s.eq_ignore_ascii_case("step-start") => "steps(1, start)".to_owned(),
        CssValue::Ident(s) if s.eq_ignore_ascii_case("step-end") => "steps(1)".to_owned(),
        other => serialize_css_value_raw(other).to_ascii_lowercase(),
    }
}

fn eval_linear_num(v: &CssValue, ctx: &CalcContext) -> Option<f64> {
    let EvalQty::Number(n) = eval_css_qty(v, ctx)? else {
        return None;
    };
    Some(n)
}

fn eval_linear_pct(v: &CssValue, ctx: &CalcContext) -> Option<f64> {
    let EvalQty::Percent(p) = eval_css_qty(v, ctx)? else {
        return None;
    };
    Some(if p.is_nan() {
        0.0
    } else if p.is_infinite() {
        if p.is_sign_positive() {
            f64::MAX
        } else {
            -f64::MAX
        }
    } else {
        p
    })
}

fn format_canonical_linear_fn(args: &[CssValue], ctx: &CalcContext) -> Option<String> {
    if args.len() < 2 {
        return None;
    }
    let mut stops: Vec<(f64, Option<f64>)> = Vec::with_capacity(args.len());
    for stop in args {
        let parts: &[CssValue] = match stop {
            CssValue::List {
                separator: ListSeparator::Space,
                items,
            } => items.as_slice(),
            other => std::slice::from_ref(other),
        };
        match parts {
            [v] => stops.push((eval_linear_num(v, ctx)?, None)),
            [a, b] => {
                if let (Some(y), Some(p)) = (eval_linear_num(a, ctx), eval_linear_pct(b, ctx)) {
                    stops.push((y, Some(p)));
                } else if let (Some(p), Some(y)) =
                    (eval_linear_pct(a, ctx), eval_linear_num(b, ctx))
                {
                    stops.push((y, Some(p)));
                } else {
                    return None;
                }
            }
            [a, b, c] => {
                if let (Some(y), Some(p1), Some(p2)) = (
                    eval_linear_num(a, ctx),
                    eval_linear_pct(b, ctx),
                    eval_linear_pct(c, ctx),
                ) {
                    stops.push((y, Some(p1)));
                    stops.push((y, Some(p2)));
                } else if let (Some(p1), Some(p2), Some(y)) = (
                    eval_linear_pct(a, ctx),
                    eval_linear_pct(b, ctx),
                    eval_linear_num(c, ctx),
                ) {
                    stops.push((y, Some(p1)));
                    stops.push((y, Some(p2)));
                } else {
                    return None;
                }
            }
            _ => return None,
        }
    }
    if let Some(first) = stops.first_mut()
        && first.1.is_none()
    {
        first.1 = Some(0.0);
    }
    if let Some(last) = stops.last_mut()
        && last.1.is_none()
    {
        last.1 = Some(100.0);
    }
    let mut max_seen = f64::NEG_INFINITY;
    for (_, pct) in &mut stops {
        if let Some(p) = pct {
            if *p < max_seen {
                *p = max_seen;
            } else {
                max_seen = *p;
            }
        }
    }
    let mut i = 0usize;
    while i < stops.len() {
        if stops[i].1.is_none() {
            let start = i - 1;
            let mut end = i + 1;
            while end < stops.len() && stops[end].1.is_none() {
                end += 1;
            }
            let p_start = stops[start].1?;
            let p_end = stops[end].1?;
            let span = (end - start) as f64;
            for (offset, entry) in stops[start + 1..end].iter_mut().enumerate() {
                let t = (offset + 1) as f64 / span;
                entry.1 = Some(if p_start == p_end {
                    p_start
                } else {
                    p_start * (1.0 - t) + p_end * t
                });
            }
            i = end + 1;
        } else {
            i += 1;
        }
    }
    let rendered: Vec<String> = stops
        .into_iter()
        .map(|(y, pct)| {
            format!(
                "{} {}%",
                format_css_number(y),
                format_css_number(pct.unwrap_or(0.0))
            )
        })
        .collect();
    Some(format!("linear({})", rendered.join(", ")))
}

/// 格式化网格轨道列表（确保多轨道、`repeat()`、`minmax()` 与 `fit-content()` 中的无单位 `0` 统一输出 `0px`，
/// 非 `subgrid` 轨道列表省略空 `<line-names>` `[]`，而 `subgrid` 中保留空 `[]` 占位）。
pub(crate) fn format_grid_tracks_value(value: &CssValue, ctx: &CalcContext) -> String {
    let is_subgrid = match value {
        CssValue::Ident(s) => s.eq_ignore_ascii_case("subgrid"),
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.first().is_some_and(
            |first| matches!(first, CssValue::Ident(s) if s.eq_ignore_ascii_case("subgrid")),
        ),
        _ => false,
    };
    format_grid_tracks_inner(value, ctx, is_subgrid)
}

fn format_grid_tracks_inner(value: &CssValue, ctx: &CalcContext, is_subgrid: bool) -> String {
    match value {
        CssValue::Function { name, args } if name.eq_ignore_ascii_case("repeat") => {
            let mut rendered = Vec::with_capacity(args.len());
            for (idx, a) in args.iter().enumerate() {
                if idx == 0
                    && matches!(a, CssValue::Number(_) | CssValue::Calc(_))
                    && let Some(n) = eval_integer(a, ctx)
                {
                    rendered.push(n.max(1).to_string());
                } else {
                    rendered.push(format_grid_tracks_inner(a, ctx, is_subgrid));
                }
            }
            format!("repeat({})", rendered.join(", "))
        }
        CssValue::Function { name, args }
            if name.eq_ignore_ascii_case("minmax") || name.eq_ignore_ascii_case("fit-content") =>
        {
            let rendered: Vec<String> = args
                .iter()
                .map(|a| format_grid_tracks_inner(a, ctx, is_subgrid))
                .collect();
            format!("{}({})", name.to_ascii_lowercase(), rendered.join(", "))
        }
        CssValue::Ident(s) => s.to_ascii_lowercase(),
        CssValue::BracketBlock(inner) => {
            if !is_subgrid && matches!(inner.as_ref(), CssValue::Empty) {
                String::new()
            } else {
                format!("[{}]", serialize_css_value_raw(inner))
            }
        }
        CssValue::Number(n) if *n == 0.0 => "0px".to_owned(),
        CssValue::Number(n) => format_css_number(*n),
        CssValue::Dimension {
            value: v,
            unit: Unit::Fr,
        } => format!("{}fr", format_css_number(v.max(0.0))),
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items
            .iter()
            .filter(|i| {
                is_subgrid
                    || !matches!(i, CssValue::BracketBlock(inner) if matches!(inner.as_ref(), CssValue::Empty))
            })
            .map(|i| format_grid_tracks_inner(i, ctx, is_subgrid))
            .collect::<Vec<_>>()
            .join(" "),
        other => format_lp_text(other, ctx, true)
            .unwrap_or_else(|| format_value_with_lengths(other, ctx)),
    }
}

/// 格式化 `<grid-line>` 计算值（规范输出顺序 `[span] [<integer>] [<custom-ident>]`，`span` 下限 1，非 `span` 运行时零值钳制为 `1`）。
pub(crate) fn format_grid_line_value(value: &CssValue, ctx: &CalcContext) -> String {
    let items: &[CssValue] = match value {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items.as_slice(),
        other => std::slice::from_ref(other),
    };
    if let [CssValue::Ident(s)] = items
        && s.eq_ignore_ascii_case("auto")
    {
        return "auto".to_owned();
    }
    let has_span = items
        .iter()
        .any(|i| matches!(i, CssValue::Ident(s) if s.eq_ignore_ascii_case("span")));
    let mut num_val: Option<i32> = None;
    let mut num_part: Option<String> = None;
    let mut ident_part: Option<String> = None;
    let mut extra_parts: Vec<String> = Vec::new();
    for item in items {
        match item {
            CssValue::Ident(s) if s.eq_ignore_ascii_case("span") => {}
            CssValue::Number(_) | CssValue::Calc(_) => {
                let (val, s) = match eval_integer(item, ctx) {
                    Some(n) => {
                        const MAX_GRID_LINE: i32 = 10_000_000;
                        let clamped = if has_span {
                            n.clamp(1, MAX_GRID_LINE)
                        } else if n == 0 {
                            1
                        } else {
                            n.clamp(-MAX_GRID_LINE, MAX_GRID_LINE)
                        };
                        (Some(clamped), format_css_number(f64::from(clamped)))
                    }
                    None => (None, format_value_with_lengths(item, ctx)),
                };
                if num_part.is_none() {
                    num_val = val;
                    num_part = Some(s);
                } else {
                    extra_parts.push(s);
                }
            }
            CssValue::Ident(s) if s.eq_ignore_ascii_case("auto") => {
                extra_parts.push("auto".to_owned());
            }
            other => {
                if let Some(s) = super::value::extract_ident_text(other) {
                    let escaped = zenui_css_value_parse::at_rule::escape_css_ident(&s);
                    if ident_part.is_none() {
                        ident_part = Some(escaped);
                    } else {
                        extra_parts.push(escaped);
                    }
                } else {
                    extra_parts.push(format_value_with_lengths(other, ctx));
                }
            }
        }
    }
    let mut out = Vec::with_capacity(3);
    if has_span {
        out.push("span".to_owned());
    }
    if let Some(n) = num_part
        && !(has_span && ident_part.is_some() && num_val == Some(1))
    {
        out.push(n);
    }
    if let Some(id) = ident_part {
        out.push(id);
    }
    out.extend(extra_parts);
    out.join(" ")
}
