//! [`ComputedStyle`] 全部标准物理长手的规范 CSS 计算值字符串格式化。
//!
//! 严禁依赖 Rust `Debug` 输出拼装 CSS 关键字：全部枚举调用 `as_css_str()`，
//! 所有 [`StandardProperty`] 分支穷举匹配（零 `_ => String::new()` 兜底），
//! 确保未显式写入或经 `initial`/`inherit`/`unset` 落盘的属性也能通过
//! `ResolveTrace::computed_value` 返回与浏览器一致的规范文本。

use super::calc_eval::{format_css_number, format_css_px, format_length_percentage};
use super::color_eval::EvaluatedColor;
use super::computed::{
    AspectRatioVal, BoxShadowLayer, ComputedLineHeight, ComputedStyle, FontVariantNumericFlags,
    SpacingVal, TabSizeVal, TextDecorationLineFlags, TextShadowLayer, ZIndexVal,
};
use super::property::StandardProperty;
use super::types::{CascadeDirection, ForcedColorAdjust, LengthPercentageOrAuto, SizeValue};

/// 将 [`ComputedStyle`] 中某标准属性的当前值格式化为浏览器兼容的计算值字符串。
pub(crate) fn format_computed_property_default(
    prop: StandardProperty,
    style: &ComputedStyle,
    exact_color: Option<EvaluatedColor>,
) -> String {
    use StandardProperty as P;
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
        P::Order => style.layout.order.to_string(),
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
        P::JustifyItems => style.layout.justify_items.as_css_str().to_owned(),
        P::JustifySelf => style.layout.justify_self.as_css_str().to_owned(),
        P::RowGap => format_length_percentage(style.layout.row_gap),
        P::ColumnGap => format_length_percentage(style.layout.column_gap),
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
            .or_else(|| style.color_css.as_deref().map(str::to_owned))
            .unwrap_or_else(|| EvaluatedColor::from_rgba8(style.text.color).to_css_string()),
        P::FontFamily => style.text.font_family.as_str().to_owned(),
        P::FontSize => format_css_px(style.text.font_size.to_f64_px()),
        P::FontWeight => style.text.font_weight.to_string(),
        P::FontStyle => style.text.font_style.as_css_str().to_owned(),
        P::FontStretch => format!(
            "{}%",
            format_css_number(style.text.font_stretch.to_f64_percent())
        ),
        P::FontVariantNumeric => fmt_font_variant_numeric(style.text.font_variant_numeric),
        P::LineHeight => match style.text.line_height {
            ComputedLineHeight::Normal => "normal".to_owned(),
            ComputedLineHeight::Number(f) => {
                format_css_px(f.to_f64() * style.text.font_size.to_f64_px())
            }
            ComputedLineHeight::Px(px) => format_css_px(px.to_f64_px()),
        },
        P::LetterSpacing => fmt_spacing(style.text.letter_spacing),
        P::WordSpacing => fmt_spacing(style.text.word_spacing),
        P::TextAlign => style.text.text_align.as_css_str().to_owned(),
        P::TextIndent => format_length_percentage(style.text.text_indent),
        P::TextTransform => style.text.text_transform.as_css_str().to_owned(),
        P::TextOverflow => style.text.text_overflow.as_css_str().to_owned(),
        P::TextDecorationLine => fmt_text_decoration_line(style.text.text_decoration_line),
        P::TextDecorationColor => exact_color
            .unwrap_or_else(|| EvaluatedColor::from_rgba8(style.text.text_decoration_color))
            .to_css_string(),
        P::TextDecorationStyle => style.text.text_decoration_style.as_css_str().to_owned(),
        P::TextDecorationThickness => fmt_lp_auto(style.text.text_decoration_thickness),
        P::TextUnderlineOffset => fmt_lp_auto(style.text.text_underline_offset),
        P::TextWrapMode => style.text.text_wrap_mode.as_css_str().to_owned(),
        P::TextWrapStyle => style.text.text_wrap_style.as_css_str().to_owned(),
        P::WhiteSpaceCollapse => style.text.white_space_collapse.as_css_str().to_owned(),
        P::WordBreak => style.text.word_break.as_css_str().to_owned(),
        P::OverflowWrap => style.text.overflow_wrap.as_css_str().to_owned(),
        P::Hyphens | P::WebkitHyphens => style.text.hyphens.as_css_str().to_owned(),
        P::TabSize => match style.text.tab_size {
            TabSizeVal::Number(f) => format_css_number(f.to_f64()),
            TabSizeVal::Px(px) => format_css_px(px.to_f64_px()),
        },
        P::WebkitFontSmoothing | P::MozOsxFontSmoothing => {
            style.text.font_smoothing.as_css_str().to_owned()
        }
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
            style.paint.border_radius_y.map(|y| y.top_left),
        ),
        P::BorderTopRightRadius => format_corner_radius(
            style.paint.border_radius.top_right,
            style.paint.border_radius_y.map(|y| y.top_right),
        ),
        P::BorderBottomRightRadius => format_corner_radius(
            style.paint.border_radius.bottom_right,
            style.paint.border_radius_y.map(|y| y.bottom_right),
        ),
        P::BorderBottomLeftRadius => format_corner_radius(
            style.paint.border_radius.bottom_left,
            style.paint.border_radius_y.map(|y| y.bottom_left),
        ),
        P::OutlineColor => {
            if style.paint.outline_color_auto {
                "auto".to_owned()
            } else {
                exact_color
                    .unwrap_or_else(|| EvaluatedColor::from_rgba8(style.paint.outline_color))
                    .to_css_string()
            }
        }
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
            None => "auto".to_owned(),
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
        P::BackdropFilter | P::WebkitBackdropFilter => style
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
        P::ScrollSnapType => style
            .props
            .scroll_snap_type
            .as_deref()
            .unwrap_or("none")
            .to_owned(),
        P::ScrollSnapAlign => style
            .props
            .scroll_snap_align
            .as_deref()
            .unwrap_or("none")
            .to_owned(),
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
            .props
            .font_feature_settings
            .as_deref()
            .unwrap_or("normal")
            .to_owned(),
        P::FontVariationSettings => style
            .props
            .font_variation_settings
            .as_deref()
            .unwrap_or("normal")
            .to_owned(),

        // --- 其余未设强类型槽位的合法长手 ---
        P::FieldSizing => "fixed".to_owned(),
        P::TableLayout => "auto".to_owned(),
        P::CaptionSide => "top".to_owned(),
        P::BorderCollapse => "separate".to_owned(),
        P::BorderSpacing => "0px 0px".to_owned(),
        P::Zoom => "1".to_owned(),
        P::AnimationTimeline => "auto".to_owned(),
        P::AnimationRangeStart | P::AnimationRangeEnd => "normal".to_owned(),
        P::ScrollSnapStop => "normal".to_owned(),
        P::ScrollbarGutter => "auto".to_owned(),
        P::ListStyleImage => "none".to_owned(),
        P::Appearance => "none".to_owned(),
        P::ColumnCount | P::ColumnWidth | P::ColumnHeight | P::ColumnWrap => "auto".to_owned(),
        P::BreakBefore | P::BreakInside | P::BreakAfter => "auto".to_owned(),
        P::ScrollBehavior => "auto".to_owned(),
        P::BoxDecorationBreak => "slice".to_owned(),
        P::MaskImage => "none".to_owned(),
        P::MaskComposite => "add".to_owned(),
        P::MaskMode => "match-source".to_owned(),
        P::MaskType => "luminance".to_owned(),
        P::MaskSize => "auto".to_owned(),
        P::MaskClip | P::MaskOrigin => "border-box".to_owned(),
        P::MaskPosition => "0% 0%".to_owned(),
        P::MaskRepeat => "repeat".to_owned(),
        P::VerticalAlign => "baseline".to_owned(),
        P::WebkitBoxOrient => "horizontal".to_owned(),
        P::TransitionBehavior => "normal".to_owned(),
        P::Contain => "none".to_owned(),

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
        | P::Animation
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
        | P::BorderStartRadius
        | P::BorderEndRadius
        | P::BorderTopRadius
        | P::BorderRightRadius
        | P::BorderBottomRadius
        | P::BorderLeftRadius
        | P::BorderStartStartRadius
        | P::BorderStartEndRadius
        | P::BorderEndEndRadius
        | P::BorderEndStartRadius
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

fn fmt_lp_auto(v: LengthPercentageOrAuto) -> String {
    match v {
        LengthPercentageOrAuto::Auto => "auto".to_owned(),
        LengthPercentageOrAuto::Value(lp) => format_length_percentage(lp),
    }
}

fn fmt_size(v: SizeValue) -> String {
    match v {
        SizeValue::Auto => "auto".to_owned(),
        SizeValue::None => "none".to_owned(),
        SizeValue::MinContent => "min-content".to_owned(),
        SizeValue::MaxContent => "max-content".to_owned(),
        SizeValue::FitContent => "fit-content".to_owned(),
        SizeValue::Length(lp) => format_length_percentage(lp),
    }
}

fn fmt_spacing(v: SpacingVal) -> String {
    match v {
        SpacingVal::Normal => "normal".to_owned(),
        SpacingVal::Px(px) => format_css_px(px.to_f64_px()),
        SpacingVal::Percent(pct) => format!("{}%", format_css_number(pct.to_f64_percent())),
        SpacingVal::Calc(lp) => format_length_percentage(lp),
    }
}

fn fmt_ms_as_s(ms: i32) -> String {
    format!("{}s", format_css_number(f64::from(ms) / 1000.0))
}

fn fmt_font_variant_numeric(flags: FontVariantNumericFlags) -> String {
    if flags == FontVariantNumericFlags::NORMAL {
        return "normal".to_owned();
    }
    let mut parts = Vec::new();
    for (bit, name) in [
        (FontVariantNumericFlags::ORDINAL, "ordinal"),
        (FontVariantNumericFlags::SLASHED_ZERO, "slashed-zero"),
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
    ] {
        if flags.contains(bit) {
            parts.push(name);
        }
    }
    parts.join(" ")
}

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
