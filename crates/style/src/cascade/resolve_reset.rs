//! 标准属性的 `initial` 重置、`inherit` 复制、配色方案判定与 used-value 修正。
//!
//! 所有属性分支均按 [`StandardProperty`] 穷举匹配（零 `_ => {}` 通配兜底），
//! 确保任何新增物理长手都完整支持 CSS-wide 关键字与 IACVT 回退。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use zenui_css::lexer::{CssToken, tokenize};
use zenui_css::parser::parse_inline_style;

use super::calc_eval::{CalcContext, computed_line_height_px};
use super::color_eval::{ColorEvalCtx, EvaluatedColor, eval_css_color};
use super::color_spaces::ExactColor;
use super::computed::{ComputedStyle, Effects, GridTracks, Inherited, OverflowVal};
use super::facts::{Environment, Facts, SystemColorPalette};
use super::property::StandardProperty;
use super::resolve::PropertyTrace;
use super::types::{
    CascadeDirection, ColorSchemePref, FixedPx, ForcedColorAdjust, ForcedColorsPref, MathF64,
};
use super::value::CascadeSystemColor;

/// 按 CSS Color Adjust 1 由元素计算 `color-scheme` 与环境偏好得出 `light-dark()` 使用的配色方案。
pub(crate) fn compute_used_color_scheme(
    color_scheme: Option<&str>,
    env_pref: ColorSchemePref,
) -> ColorSchemePref {
    let Some(raw) = color_scheme else {
        return ColorSchemePref::Light;
    };
    let mut has_light = false;
    let mut has_dark = false;
    // 带反斜杠转义时走 CSS 词法器解码单个 `<custom-ident>`，避免 `a\ dark` 或 `light\20 dark`
    // 按空白切分后误判为独立的 `light` / `dark` 关键字。
    if raw.contains('\\') {
        if let Ok(tokens) = tokenize(raw) {
            for tok in tokens {
                if let CssToken::Ident(ident) = tok.token {
                    if ident.eq_ignore_ascii_case("light") {
                        has_light = true;
                    } else if ident.eq_ignore_ascii_case("dark") {
                        has_dark = true;
                    }
                }
            }
        }
    } else {
        for tok in raw.split_ascii_whitespace() {
            if tok.eq_ignore_ascii_case("light") {
                has_light = true;
            } else if tok.eq_ignore_ascii_case("dark") {
                has_dark = true;
            }
        }
    }
    match (has_light, has_dark) {
        (true, true) => env_pref,
        (false, true) => ColorSchemePref::Dark,
        (true, false) | (false, false) => ColorSchemePref::Light,
    }
}

/// 按使用态 `color-scheme` 选取有效系统色板：保留调用方显式传入的自定义色板与 `forced-colors` 宿主色板，
/// 仅在未覆盖系统色板且使用深色方案时切换到 [`SystemColorPalette::dark`]。
pub(crate) fn effective_system_colors(
    env: &Environment,
    used_color_scheme: ColorSchemePref,
) -> SystemColorPalette {
    if env.forced_colors == ForcedColorsPref::Active
        || env.system_colors != SystemColorPalette::light()
    {
        return env.system_colors;
    }
    if used_color_scheme == ColorSchemePref::Dark {
        SystemColorPalette::dark()
    } else {
        env.system_colors
    }
}

/// 判定当前节点是否处于未覆写默认黑的根节点 `color` 上下文（用于让 `:root { color-scheme: dark }` 取深色 `CanvasText`）。
pub(crate) fn is_default_root_color_context(
    facts: &Facts,
    inherited: &Inherited,
    parent_style: Option<&ComputedStyle>,
) -> bool {
    facts.is_root()
        && !inherited.from_parent
        && parent_style.is_none()
        && inherited.color == super::types::ColorRgba::BLACK
        && inherited.color_css.is_none()
        && inherited.color_system.is_none()
        && inherited.color_exact.is_none()
}

/// 从指定颜色信息重建全精度 [`EvaluatedColor`]（优先使用无损 `ExactColor`，其次系统色与非 sRGB 文本）。
pub(crate) fn evaluated_color_from_parts(
    rgba: super::types::ColorRgba,
    css: Option<&str>,
    sys: Option<CascadeSystemColor>,
    exact: Option<ExactColor>,
    inherited: &Inherited,
    env: &Environment,
    used_color_scheme: ColorSchemePref,
) -> EvaluatedColor {
    if let Some(exact) = exact {
        return match exact {
            // 继承父级系统色保留父元素已解析的 RGBA，不随子元素切换 `color-scheme` 重新查表。
            ExactColor::System(s, resolved_rgba) => EvaluatedColor::System(s, resolved_rgba),
            other => other.to_evaluated(),
        };
    }
    if let Some(sys) = sys {
        return EvaluatedColor::System(sys, rgba);
    }
    if let Some(css) = css
        && let Ok(parsed) = parse_inline_style(&format!("color: {css}"))
        && let Some(decl) = parsed.first()
    {
        let ctx = ColorEvalCtx {
            current_color: EvaluatedColor::from_rgba8(rgba),
            system_colors: effective_system_colors(env, used_color_scheme),
            used_color_scheme,
            calc: CalcContext {
                root_font_size_px: inherited
                    .root_font_size_px
                    .map_or_else(|| env.scaled_root_font_size().to_f64_px(), MathF64::to_f64),
                elem_font_size_px: inherited.font_size.to_f64_px(),
                root_line_height_px: inherited.root_line_height_px.map_or_else(
                    || env.scaled_root_font_size().to_f64_px() * 1.2,
                    MathF64::to_f64,
                ),
                elem_line_height_px: computed_line_height_px(
                    inherited.line_height,
                    inherited.line_height_exact,
                    inherited.font_size.to_f64_px(),
                ),
                viewport_width_px: env.viewport_width.to_f64_px(),
                viewport_height_px: env.viewport_height.to_f64_px(),
                container_width_px: Some(env.viewport_width.to_f64_px()),
                container_height_px: Some(env.viewport_height.to_f64_px()),
                text_scale: env.text_scale.to_f64(),
                scale_absolute_lengths: false,
                percent_basis_px: None,
            },
        };
        if let Some(c) = eval_css_color(&decl.value, &ctx) {
            return c;
        }
    }
    EvaluatedColor::from_rgba8(rgba)
}

/// 从继承上下文重建父级全精度 `color`（优先保留无损 `ExactColor` 与系统色语义）。
pub(crate) fn parent_evaluated_color(
    inherited: &Inherited,
    env: &Environment,
    used_color_scheme: ColorSchemePref,
) -> EvaluatedColor {
    evaluated_color_from_parts(
        inherited.color,
        inherited.color_css.as_deref(),
        inherited.color_system,
        inherited.color_exact,
        inherited,
        env,
        used_color_scheme,
    )
}

/// 将指定物理长手重置为 CSS 规范初始值（穷举匹配，零通配兜底）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn reset_property_to_initial(
    prop: StandardProperty,
    style: &mut ComputedStyle,
    inherited: &Inherited,
    env: &Environment,
    current_color: EvaluatedColor,
    system_colors: SystemColorPalette,
    exact_colors: &mut BTreeMap<StandardProperty, EvaluatedColor>,
    current_color_props: &mut BTreeSet<StandardProperty>,
) {
    use StandardProperty as P;
    let init = ComputedStyle::initial();
    let is_current = env.capability.profile() == super::capability::CapabilityProfile::Current;
    let cur = current_color.to_rgba8();
    exact_colors.remove(&prop);
    current_color_props.remove(&prop);
    style.clear_text_override(prop);
    style.clear_layer_inherit_seed(prop);
    style.clear_system_color_prop(prop);
    style.reset_current_color_to_initial(prop);

    match prop {
        // --- 方向 ---
        P::Direction => style.props.direction = CascadeDirection::Ltr,

        // --- 布局 ---
        P::Display => {
            style.layout.display = init.layout.display;
            style.display_webkit_box = false;
        }
        P::Position => style.layout.position = init.layout.position,
        P::BoxSizing => style.layout.box_sizing = init.layout.box_sizing,
        P::Visibility => style.layout.visibility = init.layout.visibility,
        P::Isolation => style.layout.isolation = init.layout.isolation,
        P::ZIndex => style.layout.z_index = init.layout.z_index,
        P::Order => style.layout.order = init.layout.order,
        P::WebkitBoxOrient => style.webkit_box_orient = init.webkit_box_orient,
        P::Float => style.layout.float = init.layout.float,
        P::Clear => style.layout.clear = init.layout.clear,
        P::Top => style.layout.insets.top = init.layout.insets.top,
        P::Right => style.layout.insets.right = init.layout.insets.right,
        P::Bottom => style.layout.insets.bottom = init.layout.insets.bottom,
        P::Left => style.layout.insets.left = init.layout.insets.left,
        P::Width => style.layout.width = init.layout.width,
        P::Height => style.layout.height = init.layout.height,
        P::MinWidth => style.layout.min_width = init.layout.min_width,
        P::MaxWidth => style.layout.max_width = init.layout.max_width,
        P::MinHeight => style.layout.min_height = init.layout.min_height,
        P::MaxHeight => style.layout.max_height = init.layout.max_height,
        P::AspectRatio => style.layout.aspect_ratio = init.layout.aspect_ratio,
        P::MarginTop => style.layout.margin.top = init.layout.margin.top,
        P::MarginRight => style.layout.margin.right = init.layout.margin.right,
        P::MarginBottom => style.layout.margin.bottom = init.layout.margin.bottom,
        P::MarginLeft => style.layout.margin.left = init.layout.margin.left,
        P::PaddingTop => style.layout.padding.top = init.layout.padding.top,
        P::PaddingRight => style.layout.padding.right = init.layout.padding.right,
        P::PaddingBottom => style.layout.padding.bottom = init.layout.padding.bottom,
        P::PaddingLeft => style.layout.padding.left = init.layout.padding.left,
        P::BorderTopWidth => style.layout.border_width.top = FixedPx::from_px_i32(3),
        P::BorderRightWidth => style.layout.border_width.right = FixedPx::from_px_i32(3),
        P::BorderBottomWidth => style.layout.border_width.bottom = FixedPx::from_px_i32(3),
        P::BorderLeftWidth => style.layout.border_width.left = FixedPx::from_px_i32(3),
        P::OverflowX => style.layout.overflow_x = init.layout.overflow_x,
        P::OverflowY => style.layout.overflow_y = init.layout.overflow_y,
        P::OverscrollBehaviorX => style.layout.overscroll_x = init.layout.overscroll_x,
        P::OverscrollBehaviorY => style.layout.overscroll_y = init.layout.overscroll_y,
        P::FlexDirection => style.layout.flex_direction = init.layout.flex_direction,
        P::FlexWrap => style.layout.flex_wrap = init.layout.flex_wrap,
        P::FlexGrow => style.layout.flex_grow = init.layout.flex_grow,
        P::FlexShrink => style.layout.flex_shrink = init.layout.flex_shrink,
        P::FlexBasis => style.layout.flex_basis = init.layout.flex_basis,
        P::AlignContent => style.layout.align_content = init.layout.align_content,
        P::AlignItems => style.layout.align_items = init.layout.align_items,
        P::AlignSelf => style.layout.align_self = init.layout.align_self,
        P::JustifyContent => style.layout.justify_content = init.layout.justify_content,
        P::JustifyItems => {
            if let Some(leg) = inherited.legacy_justify_items {
                style.layout.justify_items = leg.to_align_val();
                style.set_legacy_justify_items(Some(leg));
            } else {
                style.layout.justify_items = init.layout.justify_items;
                style.set_legacy_justify_items(None);
            }
        }
        P::JustifySelf => style.layout.justify_self = init.layout.justify_self,
        P::RowGap => style.layout.row_gap = init.layout.row_gap,
        P::ColumnGap => style.layout.column_gap = init.layout.column_gap,
        P::GridAutoFlow => style.layout.grid_auto_flow = init.layout.grid_auto_flow,

        // --- 稀疏网格轨道 ---
        P::GridTemplateColumns => {
            if let Some(ref mut g) = style.grid {
                let g = Arc::make_mut(g);
                g.template_columns = None;
                g.template_columns_typed = None;
                g.template_column_names_typed = None;
            }
        }
        P::GridTemplateRows => {
            if let Some(ref mut g) = style.grid {
                let g = Arc::make_mut(g);
                g.template_rows = None;
                g.template_rows_typed = None;
                g.template_row_names_typed = None;
            }
        }
        P::GridTemplateAreas => {
            if let Some(ref mut g) = style.grid {
                let g = Arc::make_mut(g);
                g.template_areas = None;
                g.template_areas_typed = None;
            }
        }
        P::GridAutoColumns => {
            if let Some(ref mut g) = style.grid {
                let g = Arc::make_mut(g);
                g.auto_columns = None;
                g.auto_columns_typed = None;
            }
        }
        P::GridAutoRows => {
            if let Some(ref mut g) = style.grid {
                let g = Arc::make_mut(g);
                g.auto_rows = None;
                g.auto_rows_typed = None;
            }
        }
        P::GridColumnStart => {
            if let Some(ref mut g) = style.grid {
                let g = Arc::make_mut(g);
                g.column_start = None;
                g.column_start_typed = Default::default();
            }
        }
        P::GridColumnEnd => {
            if let Some(ref mut g) = style.grid {
                let g = Arc::make_mut(g);
                g.column_end = None;
                g.column_end_typed = Default::default();
            }
        }
        P::GridRowStart => {
            if let Some(ref mut g) = style.grid {
                let g = Arc::make_mut(g);
                g.row_start = None;
                g.row_start_typed = Default::default();
            }
        }
        P::GridRowEnd => {
            if let Some(ref mut g) = style.grid {
                let g = Arc::make_mut(g);
                g.row_end = None;
                g.row_end_typed = Default::default();
            }
        }

        // --- 文本与字体 ---
        P::Color => {
            // CSS Color 4：`color` 初始值为 `CanvasText`，按当前元素使用态配色方案解析。
            let init_color = system_colors.canvas_text;
            style.text.color = init_color;
            style.set_color_css(None);
            style.set_color_system(None);
            style.set_color_exact(None);
            exact_colors.insert(P::Color, EvaluatedColor::from_rgba8(init_color));
        }
        P::FontFamily => style.text.font_family = init.text.font_family,
        P::FontSize => style.text.font_size = env.scaled_root_font_size(),
        P::FontWeight => {
            style.text.font_weight = init.text.font_weight;
            style.set_font_weight_exact(None);
        }
        P::FontStyle => {
            style.text.font_style = init.text.font_style;
            style.set_font_oblique_angle_cdeg(0);
        }
        P::FontStretch => style.text.font_stretch = init.text.font_stretch,
        P::FontVariantCaps => style.text.font_variant_caps = init.text.font_variant_caps,
        P::FontVariantNumeric => style.text.font_variant_numeric = init.text.font_variant_numeric,
        P::LineHeight => {
            style.text.line_height = init.text.line_height;
            style.set_line_height_exact(None);
        }
        P::LetterSpacing => style.text.letter_spacing = init.text.letter_spacing,
        P::WordSpacing => style.text.word_spacing = init.text.word_spacing,
        P::TextAlign => style.text.text_align = init.text.text_align,
        P::TextIndent => style.text.text_indent = init.text.text_indent,
        P::TextTransform => style.text.text_transform = init.text.text_transform,
        P::TextOverflow => style.text.text_overflow = init.text.text_overflow,
        P::TextDecorationLine => style.text.text_decoration_line = init.text.text_decoration_line,
        P::TextDecorationColor => {
            style.text.text_decoration_color = cur;
            exact_colors.insert(prop, current_color);
            current_color_props.insert(prop);
            if !is_current && current_color.needs_exact_css_text() {
                style.set_text_override(prop, Arc::from(current_color.to_css_string().as_str()));
            }
            if let Some(sys) = current_color.system_kind() {
                style.set_system_color_prop(prop, sys);
            }
        }
        P::TextDecorationStyle => {
            style.text.text_decoration_style = init.text.text_decoration_style
        }
        P::TextDecorationThickness => {
            style.text.text_decoration_thickness = init.text.text_decoration_thickness
        }
        P::TextUnderlineOffset => {
            style.text.text_underline_offset = init.text.text_underline_offset
        }
        P::TextWrapMode => style.text.text_wrap_mode = init.text.text_wrap_mode,
        P::TextWrapStyle => style.text.text_wrap_style = init.text.text_wrap_style,
        P::WhiteSpaceCollapse => style.text.white_space_collapse = init.text.white_space_collapse,
        P::WordBreak => style.text.word_break = init.text.word_break,
        P::OverflowWrap => style.text.overflow_wrap = init.text.overflow_wrap,
        P::Hyphens => style.text.hyphens = init.text.hyphens,
        P::TabSize => style.text.tab_size = init.text.tab_size,
        P::WebkitFontSmoothing => style.text.font_smoothing = init.text.font_smoothing,
        P::WebkitHyphens | P::MozOsxFontSmoothing | P::WebkitBackdropFilter => {}
        P::WebkitLineClamp => style.text.line_clamp = init.text.line_clamp,

        // --- 绘制 ---
        P::BackgroundColor => style.paint.background_color = init.paint.background_color,
        P::BackgroundImage
        | P::BackgroundSize
        | P::BackgroundPositionX
        | P::BackgroundPositionY
        | P::BackgroundRepeat
        | P::BackgroundOrigin
        | P::BackgroundClip => super::computed_bg::reset_background_layer_prop(prop, style, &init),
        P::BackgroundAttachment => {
            style.paint.background_attachment = init.paint.background_attachment
        }
        P::BackgroundBlendMode => {
            style.paint.background_blend_mode = init.paint.background_blend_mode
        }
        P::BorderTopColor => {
            style.paint.border_color.top = cur;
            exact_colors.insert(prop, current_color);
            current_color_props.insert(prop);
            if !is_current && current_color.needs_exact_css_text() {
                style.set_text_override(prop, Arc::from(current_color.to_css_string().as_str()));
            }
            if let Some(sys) = current_color.system_kind() {
                style.set_system_color_prop(prop, sys);
            }
        }
        P::BorderRightColor => {
            style.paint.border_color.right = cur;
            exact_colors.insert(prop, current_color);
            current_color_props.insert(prop);
            if !is_current && current_color.needs_exact_css_text() {
                style.set_text_override(prop, Arc::from(current_color.to_css_string().as_str()));
            }
            if let Some(sys) = current_color.system_kind() {
                style.set_system_color_prop(prop, sys);
            }
        }
        P::BorderBottomColor => {
            style.paint.border_color.bottom = cur;
            exact_colors.insert(prop, current_color);
            current_color_props.insert(prop);
            if !is_current && current_color.needs_exact_css_text() {
                style.set_text_override(prop, Arc::from(current_color.to_css_string().as_str()));
            }
            if let Some(sys) = current_color.system_kind() {
                style.set_system_color_prop(prop, sys);
            }
        }
        P::BorderLeftColor => {
            style.paint.border_color.left = cur;
            exact_colors.insert(prop, current_color);
            current_color_props.insert(prop);
            if !is_current && current_color.needs_exact_css_text() {
                style.set_text_override(prop, Arc::from(current_color.to_css_string().as_str()));
            }
            if let Some(sys) = current_color.system_kind() {
                style.set_system_color_prop(prop, sys);
            }
        }
        P::BorderTopStyle => style.paint.border_style.top = init.paint.border_style.top,
        P::BorderRightStyle => style.paint.border_style.right = init.paint.border_style.right,
        P::BorderBottomStyle => style.paint.border_style.bottom = init.paint.border_style.bottom,
        P::BorderLeftStyle => style.paint.border_style.left = init.paint.border_style.left,
        P::BorderTopLeftRadius => {
            style.paint.border_radius.top_left = init.paint.border_radius.top_left;
            if let Some(ref mut y) = style.paint.border_radius_y {
                y.top_left = init.paint.border_radius.top_left;
                if **y == style.paint.border_radius {
                    style.paint.border_radius_y = None;
                }
            }
        }
        P::BorderTopRightRadius => {
            style.paint.border_radius.top_right = init.paint.border_radius.top_right;
            if let Some(ref mut y) = style.paint.border_radius_y {
                y.top_right = init.paint.border_radius.top_right;
                if **y == style.paint.border_radius {
                    style.paint.border_radius_y = None;
                }
            }
        }
        P::BorderBottomRightRadius => {
            style.paint.border_radius.bottom_right = init.paint.border_radius.bottom_right;
            if let Some(ref mut y) = style.paint.border_radius_y {
                y.bottom_right = init.paint.border_radius.bottom_right;
                if **y == style.paint.border_radius {
                    style.paint.border_radius_y = None;
                }
            }
        }
        P::BorderBottomLeftRadius => {
            style.paint.border_radius.bottom_left = init.paint.border_radius.bottom_left;
            if let Some(ref mut y) = style.paint.border_radius_y {
                y.bottom_left = init.paint.border_radius.bottom_left;
                if **y == style.paint.border_radius {
                    style.paint.border_radius_y = None;
                }
            }
        }
        P::OutlineColor => {
            style.paint.outline_color = cur;
            exact_colors.insert(prop, current_color);
            current_color_props.insert(prop);
            if !is_current && current_color.needs_exact_css_text() {
                style.set_text_override(prop, Arc::from(current_color.to_css_string().as_str()));
            }
            if let Some(sys) = current_color.system_kind() {
                style.set_system_color_prop(prop, sys);
            }
        }
        P::OutlineStyle => style.paint.outline_style = init.paint.outline_style,
        P::OutlineWidth => style.paint.outline_width = init.paint.outline_width,
        P::OutlineOffset => style.paint.outline_offset = init.paint.outline_offset,
        P::BoxShadow => style.paint.box_shadow = None,
        P::TextShadow => style.paint.text_shadow = None,
        P::Opacity => style.paint.opacity = init.paint.opacity,
        P::AccentColor => style.paint.accent_color = init.paint.accent_color,
        P::CaretColor => style.paint.caret_color = init.paint.caret_color,
        P::Fill => style.paint.fill = init.paint.fill,
        P::Stroke => style.paint.stroke = init.paint.stroke,
        P::StrokeWidth => style.paint.stroke_width = init.paint.stroke_width,
        P::ObjectFit => style.paint.object_fit = init.paint.object_fit,
        P::ObjectPosition => {
            style.paint.object_position = None;
            style.paint.object_position_val = Default::default();
        }

        // --- 稀疏效果 ---
        P::Transform => {
            if let Some(ref mut e) = style.effects {
                let e = Arc::make_mut(e);
                e.transform = None;
                e.transform_ops = None;
            }
        }
        P::TransformOrigin => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).transform_origin = None;
            }
        }
        P::TransformBox => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).transform_box = Default::default();
            }
        }
        P::Translate => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).translate = None;
            }
        }
        P::Scale => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).scale = None;
            }
        }
        P::Rotate => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).rotate = None;
            }
        }
        P::Filter => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).filter = None;
            }
        }
        P::BackdropFilter => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).backdrop_filter = None;
            }
        }
        P::MixBlendMode => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).mix_blend_mode = Default::default();
            }
        }
        P::ClipPath => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).clip_path = None;
            }
        }
        P::WillChange => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).will_change = None;
            }
        }
        P::TransitionProperty => {
            if let Some(ref mut e) = style.effects {
                let e = Arc::make_mut(e);
                e.transition_property = None;
                e.transition_property_mask = Default::default();
            }
        }
        P::TransitionDuration => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).transition_duration = Default::default();
            }
        }
        P::TransitionTimingFunction => {
            if let Some(ref mut e) = style.effects {
                let e = Arc::make_mut(e);
                e.transition_timing_function = None;
                e.transition_easing = None;
            }
        }
        P::TransitionDelay => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).transition_delay = Default::default();
            }
        }
        P::AnimationName => {
            if let Some(ref mut e) = style.effects {
                let e = Arc::make_mut(e);
                e.animation_name = None;
                e.builtin_animation = Default::default();
            }
        }
        P::AnimationDuration => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).animation_duration = Default::default();
            }
            if let Some(c) = style.cssom.as_deref_mut() {
                c.animation_duration_explicit = false;
                c.animation_duration_unresolved = None;
            }
        }
        P::AnimationTimingFunction => {
            if let Some(ref mut e) = style.effects {
                let e = Arc::make_mut(e);
                e.animation_timing_function = None;
                e.animation_easing = None;
            }
        }
        P::AnimationDelay => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).animation_delay = Default::default();
            }
        }
        P::AnimationIterationCount => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).animation_iteration_count = None;
            }
        }
        P::AnimationDirection => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).animation_direction = None;
            }
        }
        P::AnimationFillMode => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).animation_fill_mode = None;
            }
        }
        P::AnimationPlayState => {
            if let Some(ref mut e) = style.effects {
                Arc::make_mut(e).animation_play_state = None;
            }
        }

        // --- 节点交互/滚动/容器属性 ---
        P::Cursor => style.props.cursor = init.props.cursor,
        P::PointerEvents => style.props.pointer_events = init.props.pointer_events,
        P::UserSelect | P::WebkitUserSelect => style.props.user_select = init.props.user_select,
        P::TouchAction => style.props.touch_action = None,
        P::Resize => style.props.resize = init.props.resize,
        P::ScrollMarginTop => style.props.scroll_margin.top = init.props.scroll_margin.top,
        P::ScrollMarginRight => style.props.scroll_margin.right = init.props.scroll_margin.right,
        P::ScrollMarginBottom => style.props.scroll_margin.bottom = init.props.scroll_margin.bottom,
        P::ScrollMarginLeft => style.props.scroll_margin.left = init.props.scroll_margin.left,
        P::ScrollPaddingTop => style.props.scroll_padding.top = init.props.scroll_padding.top,
        P::ScrollPaddingRight => style.props.scroll_padding.right = init.props.scroll_padding.right,
        P::ScrollPaddingBottom => {
            style.props.scroll_padding.bottom = init.props.scroll_padding.bottom
        }
        P::ScrollPaddingLeft => style.props.scroll_padding.left = init.props.scroll_padding.left,
        P::ScrollSnapType => style.props.scroll_snap_type = None,
        P::ScrollSnapAlign => style.props.scroll_snap_align = None,
        P::ListStyleType => style.props.list_style_type = None,
        P::ListStylePosition => style.props.list_style_position = init.props.list_style_position,
        P::Content => {
            style.props.content = None;
            style.props.content_val = super::computed::ContentVal::Normal;
        }
        P::ForcedColorAdjust => style.props.forced_color_adjust = init.props.forced_color_adjust,
        P::ColorScheme => style.props.color_scheme = None,
        P::ImageRendering => style.props.image_rendering = init.props.image_rendering,
        P::ScrollbarColor => style.props.scrollbar_color = None,
        P::ScrollbarWidth => style.props.scrollbar_width = init.props.scrollbar_width,
        P::ContainerType => style.props.container_type = init.props.container_type,
        P::ContainerName => style.props.container_name = None,
        P::FontFeatureSettings => style.props.font_feature_settings = None,
        P::FontVariationSettings => style.props.font_variation_settings = None,

        // --- 尚未在 ComputedStyle 开独立强类型槽位的合法长手、简写与逻辑属性 ---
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
        | P::FieldSizing
        | P::InlineSize
        | P::BlockSize
        | P::MinInlineSize
        | P::MaxInlineSize
        | P::MinBlockSize
        | P::MaxBlockSize
        | P::Flex
        | P::TableLayout
        | P::CaptionSide
        | P::InterpolateSize
        | P::BorderCollapse
        | P::BorderSpacing
        | P::Zoom
        | P::Animation
        | P::AnimationTimeline
        | P::AnimationRangeStart
        | P::AnimationRangeEnd
        | P::ScrollSnapStop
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
        | P::ScrollbarGutter
        | P::ListStyle
        | P::ListStyleImage
        | P::Appearance
        | P::Columns
        | P::FlexFlow
        | P::GridArea
        | P::Grid
        | P::GridTemplate
        | P::AnimationRange
        | P::Mask
        | P::ColumnCount
        | P::ColumnWidth
        | P::ColumnHeight
        | P::ColumnWrap
        | P::BreakBefore
        | P::BreakInside
        | P::BreakAfter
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
        | P::ScrollBehavior
        | P::BorderRadius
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
        | P::BoxDecorationBreak
        | P::WebkitBoxDecorationBreak
        | P::Perspective
        | P::PerspectiveOrigin
        | P::TransformStyle
        | P::BackfaceVisibility
        | P::BackgroundPosition
        | P::MaskImage
        | P::MaskComposite
        | P::MaskMode
        | P::MaskType
        | P::MaskSize
        | P::MaskClip
        | P::MaskPosition
        | P::MaskRepeat
        | P::MaskOrigin
        | P::Padding
        | P::PaddingInline
        | P::PaddingBlock
        | P::PaddingInlineStart
        | P::PaddingInlineEnd
        | P::PaddingBlockStart
        | P::PaddingBlockEnd
        | P::VerticalAlign
        | P::Font
        | P::TextWrap
        | P::WhiteSpace
        | P::TextDecoration
        | P::Outline
        | P::Transition
        | P::TransitionBehavior
        | P::Contain => {}
    }
}

pub(crate) use super::resolve_inherit::copy_property_from_parent;

/// CSS 盒模型 used-value 修正：任意一侧 `border-style` 为 `none` 或 `hidden` 时该侧宽度归零，
/// 同时仅当被归零侧的原始宽度偏离 CSS 初始值 `medium`(3px) 时快照归零前宽度，保证常规默认路径零差异且 `inherit` 精确对齐 Chrome 158。
pub(crate) fn apply_border_style_width_zeroing(
    style: &mut ComputedStyle,
    traces: &mut BTreeMap<String, PropertyTrace>,
    record_trace: bool,
) {
    let raw = style.layout.border_width;
    let default_medium = FixedPx::from_px_i32(3);
    let has_non_default_suppressed = (style.paint.border_style.top.suppresses_border_width()
        && raw.top != default_medium)
        || (style.paint.border_style.right.suppresses_border_width()
            && raw.right != default_medium)
        || (style.paint.border_style.bottom.suppresses_border_width()
            && raw.bottom != default_medium)
        || (style.paint.border_style.left.suppresses_border_width() && raw.left != default_medium);
    let sides = [
        (
            StandardProperty::BorderTopWidth,
            style.paint.border_style.top,
            &mut style.layout.border_width.top,
            "border-top-width",
        ),
        (
            StandardProperty::BorderRightWidth,
            style.paint.border_style.right,
            &mut style.layout.border_width.right,
            "border-right-width",
        ),
        (
            StandardProperty::BorderBottomWidth,
            style.paint.border_style.bottom,
            &mut style.layout.border_width.bottom,
            "border-bottom-width",
        ),
        (
            StandardProperty::BorderLeftWidth,
            style.paint.border_style.left,
            &mut style.layout.border_width.left,
            "border-left-width",
        ),
    ];
    let mut zeroed_props = Vec::new();
    for (prop, st, width, name) in sides {
        if st.suppresses_border_width() {
            *width = FixedPx::ZERO;
            zeroed_props.push(prop);
            if record_trace && let Some(tr) = traces.get_mut(name) {
                tr.value = "0px".to_owned();
            }
        }
    }
    for prop in zeroed_props {
        style.clear_text_override(prop);
    }
    style.set_border_width_unzeroed(has_non_default_suppressed.then_some(raw));
}

/// CSS Color Adjust Level 1 强制配色（`forced-colors: active`）used-value 系统色覆盖。
///
/// `inherited_only == true`（Pass 2 后代传播求值）仅处理继承色属性与未强制色回溯，
/// 保持已在主求值中完成的非继承背景、边框、轮廓与盒阴影结果原封不动。
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_forced_colors(
    style: &mut ComputedStyle,
    inherited: &Inherited,
    color_inherited_from_parent: bool,
    env: &Environment,
    exact_colors: &mut BTreeMap<StandardProperty, EvaluatedColor>,
    current_color_props: &BTreeSet<StandardProperty>,
    traces: &mut BTreeMap<String, PropertyTrace>,
    record_trace: bool,
    inherited_only: bool,
) {
    // 按 CSS Color Adjust 1：`preserve-parent-color` 仅影响继承而来的 `color`（取父级 used 颜色）
    // 且截断祖先未强制色向下传播，其余全部行为与 `none` 一致（不覆盖显式作者色、背景、边框、轮廓、阴影）。
    if env.forced_colors != ForcedColorsPref::Active
        || matches!(
            style.props.forced_color_adjust,
            ForcedColorAdjust::None | ForcedColorAdjust::PreserveParentColor
        )
    {
        return;
    }
    let palette = env.system_colors;
    let color_eval = exact_colors.get(&StandardProperty::Color).copied();
    let cur_sys = style.color_system();
    let fg_sys = color_eval
        .and_then(EvaluatedColor::system_kind)
        .or(cur_sys)
        .unwrap_or(CascadeSystemColor::CanvasText);

    if !color_eval.is_some_and(EvaluatedColor::is_system) && cur_sys.is_none() {
        let saved = (
            style.text.color,
            style.color_css().cloned(),
            cur_sys,
            style.color_exact(),
        );
        style.set_unforced_color(Some(saved));
        style.text.color = palette.canvas_text;
        style.set_color_css(None);
        style.set_color_system(Some(CascadeSystemColor::CanvasText));
        let forced = EvaluatedColor::System(CascadeSystemColor::CanvasText, palette.canvas_text);
        style.set_color_exact(Some(forced.to_exact()));
        exact_colors.insert(StandardProperty::Color, forced);
        if record_trace && let Some(tr) = traces.get_mut("color") {
            tr.value = forced.to_css_string();
        }
    } else if color_inherited_from_parent {
        // 中间 `forced-color-adjust: auto` 祖先继承父级已被强制为 `CanvasText` 的 `color` 时，
        // 必须向后代透传 `inherited.unforced_color`，确保任意深度的 `forced-color-adjust: none` 后代取到未强制色。
        style.set_unforced_color(inherited.unforced_color.clone());
    }

    let final_fg_rgba = style.text.color;
    let final_fg_eval = exact_colors
        .get(&StandardProperty::Color)
        .copied()
        .unwrap_or_else(|| EvaluatedColor::from_rgba8(final_fg_rgba));

    // CSS Color Adjust 1：`background-color` 始终配对系统背景色并保留原始 alpha 通道（含 `alpha == 0` 透明底）；
    // 显式 `currentColor` 不视作系统色关键字，即使 `color` 本身为系统色（如 `LinkText`）也须强制配对背景色，避免前背景同色。
    if !inherited_only {
        let bg_eval = exact_colors
            .get(&StandardProperty::BackgroundColor)
            .copied();
        let bg_is_system = !current_color_props.contains(&StandardProperty::BackgroundColor)
            && (bg_eval.is_some_and(EvaluatedColor::is_system)
                || style
                    .system_color_prop(StandardProperty::BackgroundColor)
                    .is_some());
        if !bg_is_system {
            let orig_alpha = style.paint.background_color.alpha();
            let bg_rgba = palette.paired_background(fg_sys).with_alpha(orig_alpha);
            style.paint.background_color = bg_rgba;
            style.clear_text_override(StandardProperty::BackgroundColor);
            style.clear_system_color_prop(StandardProperty::BackgroundColor);
            style.clear_current_color_expr(StandardProperty::BackgroundColor);
            let forced = EvaluatedColor::from_rgba8(bg_rgba);
            exact_colors.insert(StandardProperty::BackgroundColor, forced);
            if record_trace && let Some(tr) = traces.get_mut("background-color") {
                tr.value = forced.to_css_string();
            }
        }
    }

    // CSS Color Adjust 1：非背景颜色槽（边框、轮廓、文字装饰）除显式系统色外一律回退为不透明 `currentColor`
    // （同步到最终前景色 `final_fg_rgba` 与 `fg_sys`，不保留作者 alpha，确保透明边框在强制配色下仍可见）。
    let saved_sys_props = style.cssom().and_then(|c| c.system_color_props.clone());
    let has_saved_sys =
        |p: StandardProperty| saved_sys_props.as_ref().is_some_and(|m| m.contains_key(&p));
    let mut cleared_overrides = Vec::new();
    let mut sys_updates: Vec<(StandardProperty, Option<CascadeSystemColor>)> = Vec::new();
    if !inherited_only {
        let border_slots = [
            (
                StandardProperty::BorderTopColor,
                &mut style.paint.border_color.top,
            ),
            (
                StandardProperty::BorderRightColor,
                &mut style.paint.border_color.right,
            ),
            (
                StandardProperty::BorderBottomColor,
                &mut style.paint.border_color.bottom,
            ),
            (
                StandardProperty::BorderLeftColor,
                &mut style.paint.border_color.left,
            ),
            (
                StandardProperty::OutlineColor,
                &mut style.paint.outline_color,
            ),
            (
                StandardProperty::TextDecorationColor,
                &mut style.text.text_decoration_color,
            ),
        ];
        for (prop, field) in border_slots {
            let is_current_color = current_color_props.contains(&prop);
            match exact_colors.get(&prop).copied() {
                Some(eval) if !is_current_color && (eval.is_system() || has_saved_sys(prop)) => {}
                _ => {
                    *field = final_fg_rgba;
                    cleared_overrides.push(prop);
                    sys_updates.push((prop, Some(fg_sys)));
                    exact_colors.insert(prop, final_fg_eval);
                    if record_trace && let Some(tr) = traces.get_mut(prop.css_name()) {
                        tr.value = final_fg_eval.to_css_string();
                    }
                }
            }
        }
    }

    // SVG 与光标颜色（`fill`、`stroke`、`caret-color`）同样回退为不透明 `currentColor`（仅显式系统色保留）。
    let optional_color_slots = [
        (StandardProperty::Fill, &mut style.paint.fill),
        (StandardProperty::Stroke, &mut style.paint.stroke),
        (StandardProperty::CaretColor, &mut style.paint.caret_color),
    ];
    for (prop, field_opt) in optional_color_slots {
        let Some(field) = field_opt.as_mut() else {
            if prop == StandardProperty::CaretColor
                && record_trace
                && let Some(tr) = traces.get_mut(prop.css_name())
            {
                tr.value = final_fg_eval.to_css_string();
            }
            continue;
        };
        if !current_color_props.contains(&prop)
            && (exact_colors
                .get(&prop)
                .copied()
                .is_some_and(EvaluatedColor::is_system)
                || has_saved_sys(prop))
        {
            continue;
        }
        *field = final_fg_rgba;
        cleared_overrides.push(prop);
        sys_updates.push((prop, Some(fg_sys)));
        exact_colors.insert(prop, final_fg_eval);
        if record_trace && let Some(tr) = traces.get_mut(prop.css_name()) {
            tr.value = final_fg_eval.to_css_string();
        }
    }
    for prop in cleared_overrides {
        style.clear_text_override(prop);
    }
    for (prop, sys_opt) in sys_updates {
        if let Some(sys) = sys_opt {
            style.set_system_color_prop(prop, sys);
        } else {
            style.clear_system_color_prop(prop);
        }
    }

    // `accent-color` 在强制配色下（除非显式系统色；`currentColor` 不是系统色关键字）回退为 `auto`。
    let accent_is_system = !current_color_props.contains(&StandardProperty::AccentColor)
        && (exact_colors
            .get(&StandardProperty::AccentColor)
            .copied()
            .is_some_and(EvaluatedColor::is_system)
            || style
                .system_color_prop(StandardProperty::AccentColor)
                .is_some());
    if style.paint.accent_color.is_some() && !accent_is_system {
        style.paint.accent_color = None;
        style.clear_text_override(StandardProperty::AccentColor);
        style.clear_system_color_prop(StandardProperty::AccentColor);
        style.clear_current_color_expr(StandardProperty::AccentColor);
        exact_colors.remove(&StandardProperty::AccentColor);
        if record_trace && let Some(tr) = traces.get_mut("accent-color") {
            tr.value = "auto".to_owned();
        }
    }

    // `background-image` 在强制配色下（仅当顶层列表包含 `url()` 图层时保留，嵌套函数如 `image-set(url(...))` 置为 `none`）。
    if !inherited_only && let Some(ref bg_img) = style.paint.background_image {
        let has_url = tokenize(bg_img).is_ok_and(|toks| {
            let mut depth = 0usize;
            for t in &toks {
                match &t.token {
                    CssToken::Url(_) if depth == 0 => return true,
                    CssToken::Function(n) => {
                        if depth == 0 && n.eq_ignore_ascii_case("url") {
                            return true;
                        }
                        depth += 1;
                    }
                    CssToken::LeftParen => depth += 1,
                    CssToken::RightParen => depth = depth.saturating_sub(1),
                    _ => {}
                }
            }
            false
        });
        if !has_url {
            style.paint.background_image = None;
            style.paint.set_bg_layer(None, |b, v| b.images = v);
            style.clear_text_override(StandardProperty::BackgroundImage);
            style.clear_current_color_expr(StandardProperty::BackgroundImage);
            if record_trace && let Some(tr) = traces.get_mut("background-image") {
                tr.value = "none".to_owned();
            }
        }
    }

    // `color-scheme` 在强制配色下计算为 `light dark`，`scrollbar-color` 计算为 `auto`。
    style.props.color_scheme = Some(Arc::from("light dark"));
    style.clear_text_override(StandardProperty::ColorScheme);
    if record_trace && let Some(tr) = traces.get_mut("color-scheme") {
        tr.value = "light dark".to_owned();
    }
    if style.props.scrollbar_color.is_some() {
        style.props.scrollbar_color = None;
        style.clear_text_override(StandardProperty::ScrollbarColor);
        style.clear_current_color_expr(StandardProperty::ScrollbarColor);
        if record_trace && let Some(tr) = traces.get_mut("scrollbar-color") {
            tr.value = "auto".to_owned();
        }
    }

    // 强制配色下阴影置空。
    if !inherited_only && style.paint.box_shadow.is_some() {
        style.paint.box_shadow = None;
        style.clear_text_override(StandardProperty::BoxShadow);
        style.clear_current_color_expr(StandardProperty::BoxShadow);
        if record_trace && let Some(tr) = traces.get_mut("box-shadow") {
            tr.value = "none".to_owned();
        }
    }
    if style.paint.text_shadow.is_some() {
        style.paint.text_shadow = None;
        style.clear_text_override(StandardProperty::TextShadow);
        style.clear_current_color_expr(StandardProperty::TextShadow);
        if record_trace && let Some(tr) = traces.get_mut("text-shadow") {
            tr.value = "none".to_owned();
        }
    }
}

/// 按 CSS Overflow 3 规范化 `overflow-x` / `overflow-y` 配对计算值：
/// 仅当一轴为 `visible` 且另一轴为 `hidden` / `scroll` / `auto` 时，`visible` 轴规范化为 `auto`；
/// `clip` 与任意轴组合均保持不变（与 Chrome 158 一致）。
pub(crate) fn apply_overflow_normalization(
    style: &mut ComputedStyle,
    traces: &mut BTreeMap<String, PropertyTrace>,
    record_trace: bool,
) {
    let is_scroll_container = |v: OverflowVal| {
        matches!(
            v,
            OverflowVal::Hidden | OverflowVal::Scroll | OverflowVal::Auto
        )
    };
    if style.layout.overflow_x == OverflowVal::Visible
        && is_scroll_container(style.layout.overflow_y)
    {
        style.layout.overflow_x = OverflowVal::Auto;
        style.clear_text_override(StandardProperty::OverflowX);
        if record_trace && let Some(tr) = traces.get_mut("overflow-x") {
            tr.value = "auto".to_owned();
        }
    } else if style.layout.overflow_y == OverflowVal::Visible
        && is_scroll_container(style.layout.overflow_x)
    {
        style.layout.overflow_y = OverflowVal::Auto;
        style.clear_text_override(StandardProperty::OverflowY);
        if record_trace && let Some(tr) = traces.get_mut("overflow-y") {
            tr.value = "auto".to_owned();
        }
    }
}

/// 按 CSS Animations 2 结合最终 `animation-timeline` 规范化 `animation-duration` 中的 `auto`：
/// 仅当 `animation-timeline` 为单一关键字 `auto` 时，`auto` 折叠为 `0s`；
/// 其余时间线（`scroll()`、`view()`、`none`、`--*` 或多图层如 `auto, auto`）均保留 `auto`，
/// 而显式声明的 `0s` 永不反转为 `auto`。
pub(crate) fn apply_animation_duration_resolution(
    style: &mut ComputedStyle,
    traces: &mut BTreeMap<String, PropertyTrace>,
    record_trace: bool,
) {
    let timeline_is_single_auto = style
        .computed_text_overrides()
        .and_then(|m| m.get(&StandardProperty::AnimationTimeline))
        .is_none_or(|v| v.as_ref() == "auto");
    let anim_explicit = style.cssom().is_some_and(|c| c.animation_duration_explicit);
    if !anim_explicit {
        if timeline_is_single_auto {
            style.clear_text_override(StandardProperty::AnimationDuration);
            if record_trace && let Some(tr) = traces.get_mut("animation-duration") {
                tr.value = "0s".to_owned();
            }
        } else {
            style.set_text_override(StandardProperty::AnimationDuration, Arc::from("auto"));
            if record_trace && let Some(tr) = traces.get_mut("animation-duration") {
                tr.value = "auto".to_owned();
            }
        }
        return;
    }
    let raw_unres = style
        .cssom()
        .and_then(|c| c.animation_duration_unresolved.clone());
    if let Some(raw) = raw_unres {
        let resolved = if timeline_is_single_auto {
            raw.split(", ")
                .map(|part| if part == "auto" { "0s" } else { part })
                .collect::<Vec<_>>()
                .join(", ")
        } else {
            raw.to_string()
        };
        let typed = super::resolve_format::format_computed_property_typed(
            StandardProperty::AnimationDuration,
            style,
            None,
        );
        if resolved == typed {
            style.clear_text_override(StandardProperty::AnimationDuration);
        } else {
            style.set_text_override(
                StandardProperty::AnimationDuration,
                Arc::from(resolved.as_str()),
            );
        }
        if record_trace && let Some(tr) = traces.get_mut("animation-duration") {
            tr.value = resolved;
        }
    }
}

/// 按 CSS Content 3 与 Chrome 158 规则按目标元素/伪元素规范化 `content` 计算值：
/// - `::before` / `::after` 上未声明、`normal`、初始态或 IACVT 回退均规范为 `"none"`；
/// - 普通元素及 `::placeholder` / `::selection` 上显式 `none` 规范为 `"normal"`（`None`）。
pub(crate) fn apply_content_normalization(
    style: &mut ComputedStyle,
    pseudo: Option<super::types::CascadePseudoElement>,
    traces: &mut BTreeMap<String, PropertyTrace>,
    record_trace: bool,
) {
    let is_generated_pseudo = matches!(
        pseudo,
        Some(
            super::types::CascadePseudoElement::Before | super::types::CascadePseudoElement::After
        )
    );
    if is_generated_pseudo {
        if style.props.content.is_none() {
            style.props.content = Some(Arc::from("none"));
            style.props.content_val = super::computed::ContentVal::None;
            style.clear_text_override(StandardProperty::Content);
            if record_trace && let Some(tr) = traces.get_mut("content") {
                tr.value = "none".to_owned();
            }
        }
    } else if style.props.content.as_deref() == Some("none") {
        style.props.content = None;
        style.props.content_val = super::computed::ContentVal::Normal;
        style.clear_text_override(StandardProperty::Content);
        if record_trace && let Some(tr) = traces.get_mut("content") {
            tr.value = "normal".to_owned();
        }
    }
}

/// CSS 初始值：`border-color`、`text-decoration-color` 与 `outline-color` 默认取 `currentColor`。
pub(crate) fn apply_default_current_color_slots(
    style: &mut ComputedStyle,
    resolved_color: EvaluatedColor,
    is_current: bool,
) {
    let cur_rgba = resolved_color.to_rgba8();
    style.paint.border_color = super::types::BoxEdges::all(cur_rgba);
    style.text.text_decoration_color = cur_rgba;
    style.paint.outline_color = cur_rgba;
    let props = [
        StandardProperty::BorderTopColor,
        StandardProperty::BorderRightColor,
        StandardProperty::BorderBottomColor,
        StandardProperty::BorderLeftColor,
        StandardProperty::OutlineColor,
        StandardProperty::TextDecorationColor,
    ];
    if !is_current && let Some(ccss) = style.color_css().cloned() {
        for p in props {
            style.set_text_override(p, Arc::clone(&ccss));
        }
    }
    if let Some(sys) = style.color_system() {
        for p in props {
            style.set_system_color_prop(p, sys);
        }
    }
}

/// 将全默认值的稀疏块折叠回 `None`，保证 `ComputedStyle` 对等价 CSS 初始值满足结构 `Eq`。
pub(crate) fn canonicalize_sparse_blocks(style: &mut ComputedStyle) {
    if style.grid.as_deref() == Some(&GridTracks::default()) {
        style.grid = None;
    }
    if style.effects.as_deref() == Some(&Effects::default()) {
        style.effects = None;
    }
    style.collapse_default_cssom();
}

/// 将父级继承字段、写掩码与祖先传播链写入目标样式（由初态构造与 Pass 2 共用，单源防漂移）。
fn apply_inherited_fields(
    style: &mut ComputedStyle,
    inherited: &Inherited,
    dir: CascadeDirection,
    is_current: bool,
) {
    style.props.direction = dir;
    style.text.color = inherited.color;
    style.set_color_css(inherited.color_css.clone());
    style.set_color_system(inherited.color_system);
    style.set_color_exact(inherited.color_exact);
    style.set_written_inherited(inherited.written_inherited);
    let needs_prop_state = inherited.root_font_size_px.is_some()
        || inherited.root_line_height_px.is_some()
        || inherited.container_fonts.iter().next().is_some()
        || inherited.ancestor_style_containers.iter().next().is_some()
        || inherited.resolved_containers.iter().next().is_some()
        || (!is_current
            && (inherited.custom_props.is_some()
                || inherited.parent_slots.is_some()
                || inherited.from_parent));
    if needs_prop_state {
        let p = style.prop_state_mut();
        p.root_font_size_px = inherited.root_font_size_px;
        p.root_line_height_px = inherited.root_line_height_px;
        p.ancestor_container_fonts = inherited.container_fonts.clone();
        p.ancestor_style_containers = inherited.ancestor_style_containers.clone();
        p.ancestor_resolved_containers = inherited.resolved_containers.clone();
        if !is_current {
            p.parent_custom_props_snapshot = inherited.custom_props.clone();
            p.parent_slots_snapshot = inherited.parent_slots.clone();
            p.has_parent = inherited.from_parent;
        }
    }
    style.text.font_family = inherited.font_family;
    style.text.font_size = inherited.font_size;
    style.text.font_weight = inherited.font_weight;
    style.set_font_weight_exact(inherited.font_weight_exact);
    style.text.font_style = inherited.font_style;
    style.set_font_oblique_angle_cdeg(inherited.font_oblique_angle_cdeg);
    style.text.font_stretch = inherited.font_stretch;
    style.text.font_variant_caps = inherited.font_variant_caps;
    style.text.font_variant_numeric = inherited.font_variant_numeric;
    style.text.line_height = inherited.line_height;
    style.set_line_height_exact(inherited.line_height_exact);
    style.text.letter_spacing = inherited.letter_spacing;
    style.text.word_spacing = inherited.word_spacing;
    style.text.text_align = inherited.text_align;
    style.text.text_indent = inherited.text_indent;
    style.text.text_transform = inherited.text_transform;
    style.text.text_wrap_mode = inherited.text_wrap_mode;
    style.text.text_wrap_style = inherited.text_wrap_style;
    style.text.white_space_collapse = inherited.white_space_collapse;
    style.text.word_break = inherited.word_break;
    style.text.overflow_wrap = inherited.overflow_wrap;
    style.text.hyphens = inherited.hyphens;
    style.text.tab_size = inherited.tab_size;
    style.text.font_smoothing = inherited.font_smoothing;
    style.text.text_underline_offset = inherited.text_underline_offset;
    style.paint.text_shadow = inherited.text_shadow.clone();
    style.paint.accent_color = inherited.accent_color;
    style.paint.caret_color = inherited.caret_color;
    style.paint.fill = inherited.fill;
    style.paint.stroke = inherited.stroke;
    style.paint.stroke_width = inherited.stroke_width;
    style.layout.visibility = inherited.visibility;
    style.props.cursor = inherited.cursor;
    style.props.pointer_events = inherited.pointer_events;
    style.props.forced_color_adjust = inherited.forced_color_adjust;
    style.props.color_scheme = inherited.color_scheme.clone();
    style.props.image_rendering = inherited.image_rendering;
    style.props.scrollbar_color = inherited.scrollbar_color;
    style.props.list_style_type = inherited.list_style_type.clone();
    style.props.list_style_position = inherited.list_style_position;
    style.props.user_select = inherited.user_select;
    style.props.font_feature_settings = inherited.font_feature_settings.clone();
    style.props.font_variation_settings = inherited.font_variation_settings.clone();
}

fn retain_non_inherited_and_merge<V: Clone>(
    slot: &mut Option<Arc<BTreeMap<StandardProperty, V>>>,
    from_inherited: Option<&Arc<BTreeMap<StandardProperty, V>>>,
) {
    let mut kept: BTreeMap<StandardProperty, V> = slot
        .as_ref()
        .map(|map| {
            map.iter()
                .filter(|(p, _)| !p.is_inherited())
                .map(|(&p, v)| (p, v.clone()))
                .collect()
        })
        .unwrap_or_default();
    if let Some(inherited_map) = from_inherited {
        for (&p, v) in inherited_map.as_ref() {
            kept.insert(p, v.clone());
        }
    }
    *slot = (!kept.is_empty()).then(|| Arc::new(kept));
}

/// 由父级继承状态构造级联初态样式（边框宽度从 CSS 初始值 `medium`(3px) 起步，
/// 随后由 `apply_border_style_width_zeroing` 对 `border-style: none|hidden` 侧归零）。
pub(crate) fn initial_style_from_inherited(
    inherited: &Inherited,
    dir: CascadeDirection,
    is_current: bool,
) -> ComputedStyle {
    let mut style = ComputedStyle::initial();
    style.layout.border_width = super::types::BoxEdges::all(FixedPx::from_px_i32(3));
    if inherited.inherited_text_overrides.is_some() {
        style.cssom_mut().computed_text_overrides = inherited.inherited_text_overrides.clone();
    }
    if inherited.inherited_system_colors.is_some() {
        style.cssom_mut().system_color_props = inherited.inherited_system_colors.clone();
    }
    apply_inherited_fields(&mut style, inherited, dir, is_current);
    if let Some(leg) = inherited.legacy_justify_items {
        style.layout.justify_items = leg.to_align_val();
        style.set_legacy_justify_items(Some(leg));
    }
    style
}

/// 由主求值结果构造 Pass 2 初态样式：完整保留全部非继承计算字段与非继承 CSSOM 辅助表，
/// 仅将继承字段、继承 CSSOM 辅助表与传播状态重置为父级继承初态，确保后代传播样式与主样式在非继承属性上零漂移。
pub(crate) fn init_pass2_style_from_primary(
    primary: &ComputedStyle,
    inherited: &Inherited,
    dir: CascadeDirection,
    is_current: bool,
) -> ComputedStyle {
    let mut style = primary.clone();
    style.slots = None;
    style.custom = None;
    style.propagation.0 = None;
    if let Some(cssom) = style.cssom.as_deref_mut() {
        cssom.inherited_registered = None;
        cssom.font_size_custom_unscaled = None;
        cssom.unforced_color = None;
        cssom.attr_tainted_custom = None;
        cssom.missing_theme_causes = None;
        retain_non_inherited_and_merge(
            &mut cssom.computed_text_overrides,
            inherited.inherited_text_overrides.as_ref(),
        );
        retain_non_inherited_and_merge(
            &mut cssom.system_color_props,
            inherited.inherited_system_colors.as_ref(),
        );
        retain_non_inherited_and_merge(&mut cssom.current_color_exprs, None);
    } else {
        if inherited.inherited_text_overrides.is_some() {
            style.cssom_mut().computed_text_overrides = inherited.inherited_text_overrides.clone();
        }
        if inherited.inherited_system_colors.is_some() {
            style.cssom_mut().system_color_props = inherited.inherited_system_colors.clone();
        }
    }
    apply_inherited_fields(&mut style, inherited, dir, is_current);
    style.collapse_default_cssom();
    style
}
