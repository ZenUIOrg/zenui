//! 标准属性的 `inherit` 穷举复制（继承属性取自 `Inherited`，非继承属性取自 `parent_style`）。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::calc_eval::CalcContext;
use super::color_eval::{ColorEvalCtx, EvaluatedColor};
use super::computed::{ComputedStyle, Effects, GridTracks, Inherited};
use super::facts::{Environment, Facts};
use super::property::StandardProperty;
use super::resolve_apply::write_single_color_property;
use super::resolve_current_color::CurrentColorTemplate;
use super::resolve_format::format_computed_property_typed;
use super::resolve_reset::{
    evaluated_color_from_parts, parent_evaluated_color, reset_property_to_initial,
};
use super::types::{ForcedColorAdjust, ForcedColorsPref};

/// 按当前元素的 `color` 重新求值从父级继承的符号 `currentColor` 模板（全程零字符串解析），并保持模板向后代继续传播。
#[allow(clippy::too_many_arguments)]
pub(crate) fn reapply_current_color_expr(
    prop: StandardProperty,
    expr: &CurrentColorTemplate,
    style: &mut ComputedStyle,
    color_ctx: &ColorEvalCtx,
    env: &Environment,
    exact_colors: &mut BTreeMap<StandardProperty, EvaluatedColor>,
    current_color_props: &mut BTreeSet<StandardProperty>,
) -> bool {
    let is_current = env.capability.profile() == super::capability::CapabilityProfile::Current;
    let (color_out, css_text_opt) = match expr {
        CurrentColorTemplate::CompiledColor(compiled) => {
            let Some(c) = compiled.eval_exact(color_ctx.current_color) else {
                return false;
            };
            if !write_single_color_property(prop, c.to_rgba8(), style) {
                return false;
            }
            (Some(c), (!is_current).then(|| c.to_css_string()))
        }
        CurrentColorTemplate::Compound(compound) => {
            let Some(css_opt) = compound.apply(prop, color_ctx.current_color, style, is_current)
            else {
                return false;
            };
            (None, css_opt)
        }
    };
    if expr.is_direct_current_color() {
        current_color_props.insert(prop);
    } else {
        current_color_props.remove(&prop);
    }
    style.set_current_color_expr(prop, expr.clone());
    if let Some(c) = color_out {
        exact_colors.insert(prop, c);
        if let Some(sys) = c.system_kind() {
            style.set_system_color_prop(prop, sys);
        } else {
            style.clear_system_color_prop(prop);
        }
    } else {
        exact_colors.remove(&prop);
        style.clear_system_color_prop(prop);
    }
    if !matches!(prop, StandardProperty::Color | StandardProperty::LineHeight) {
        if let Some(css_text) = css_text_opt {
            let typed_text = format_computed_property_typed(prop, style, None);
            if css_text != typed_text {
                style.set_text_override(prop, Arc::from(css_text.as_str()));
            } else {
                style.clear_text_override(prop);
            }
        } else if style.computed_text_overrides().is_some() {
            style.clear_text_override(prop);
        }
    }
    true
}

/// 将指定物理长手从父级继承（继承属性来自 `inherited`，非继承属性来自 `parent_style`，
/// 根节点无父级时回落至 CSS 初始值；穷举匹配，零通配兜底）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn copy_property_from_parent(
    prop: StandardProperty,
    style: &mut ComputedStyle,
    inherited: &Inherited,
    parent_style: Option<&ComputedStyle>,
    _calc_ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
    _facts: &Facts,
    env: &Environment,
    exact_colors: &mut BTreeMap<StandardProperty, EvaluatedColor>,
    current_color_props: &mut BTreeSet<StandardProperty>,
) {
    use StandardProperty as P;
    let used_color_scheme = color_ctx.used_color_scheme;
    let current_color = color_ctx.current_color;
    exact_colors.remove(&prop);
    current_color_props.remove(&prop);
    if prop != P::Color {
        let parent_cc = if prop.is_inherited() {
            inherited
                .inherited_current_color_exprs
                .as_ref()
                .and_then(|m| m.get(&prop).cloned())
        } else {
            parent_style.and_then(|p| p.current_color_template_owned(prop))
        };
        if let Some(ref expr) = parent_cc
            && reapply_current_color_expr(
                prop,
                expr,
                style,
                color_ctx,
                env,
                exact_colors,
                current_color_props,
            )
        {
            return;
        }
        style.clear_current_color_expr(prop);
    }
    style.clear_layer_inherit_seed(prop);
    let parent_override = if prop.is_inherited() {
        inherited
            .inherited_text_overrides
            .as_ref()
            .and_then(|m| m.get(&prop).cloned())
    } else if prop != P::BackgroundSize {
        parent_style.and_then(|p| {
            p.layer_inherit_seed(prop).cloned().or_else(|| {
                p.computed_text_overrides()
                    .and_then(|m| m.get(&prop).cloned())
            })
        })
    } else {
        None
    };
    let parent_sys = if prop.is_inherited() {
        inherited
            .inherited_system_colors
            .as_ref()
            .and_then(|m| m.get(&prop).copied())
    } else {
        parent_style.and_then(|p| p.system_color_prop(prop))
    };
    let is_current = env.capability.profile() == super::capability::CapabilityProfile::Current;
    let override_str = parent_override.as_deref().map(str::to_owned);
    if !is_current {
        if let Some(ov) = parent_override {
            style.set_text_override(prop, ov);
        } else {
            style.clear_text_override(prop);
        }
    } else if style.computed_text_overrides().is_some() {
        style.clear_text_override(prop);
    }
    if prop != P::Color {
        if let Some(sys) = parent_sys {
            style.set_system_color_prop(prop, sys);
        } else {
            style.clear_system_color_prop(prop);
        }
    }

    // 继承属性直接从 `Inherited` 复制（无论 `parent_style` 是否提供）。
    match prop {
        P::Color => {
            current_color_props.insert(P::Color);
            if env.forced_colors == ForcedColorsPref::Active
                && style.props.forced_color_adjust == ForcedColorAdjust::None
                && let Some((uc, ref ucss, usys, uexact)) = inherited.unforced_color
            {
                style.text.color = uc;
                style.set_color_css(ucss.clone());
                style.set_color_system(usys);
                style.set_color_exact(uexact);
                exact_colors.insert(
                    P::Color,
                    evaluated_color_from_parts(
                        uc,
                        ucss.as_deref(),
                        usys,
                        uexact,
                        inherited,
                        env,
                        used_color_scheme,
                    ),
                );
                return;
            }
            style.text.color = inherited.color;
            style.set_color_css(inherited.color_css.clone());
            style.set_color_system(inherited.color_system);
            style.set_color_exact(inherited.color_exact);
            exact_colors.insert(
                P::Color,
                parent_evaluated_color(inherited, env, used_color_scheme),
            );
            return;
        }
        P::Direction => {
            style.props.direction = inherited.direction;
            return;
        }
        P::FontFamily => {
            style.text.font_family = inherited.font_family;
            return;
        }
        P::FontSize => {
            style.text.font_size = inherited.font_size;
            return;
        }
        P::FontWeight => {
            style.text.font_weight = inherited.font_weight;
            style.set_font_weight_exact(inherited.font_weight_exact);
            return;
        }
        P::FontStyle => {
            style.text.font_style = inherited.font_style;
            style.set_font_oblique_angle_cdeg(inherited.font_oblique_angle_cdeg);
            return;
        }
        P::FontStretch => {
            style.text.font_stretch = inherited.font_stretch;
            return;
        }
        P::FontVariantCaps => {
            style.text.font_variant_caps = inherited.font_variant_caps;
            return;
        }
        P::FontVariantNumeric => {
            style.text.font_variant_numeric = inherited.font_variant_numeric;
            return;
        }
        P::FontFeatureSettings => {
            style.props.font_feature_settings = inherited.font_feature_settings.clone();
            return;
        }
        P::FontVariationSettings => {
            style.props.font_variation_settings = inherited.font_variation_settings.clone();
            return;
        }
        P::LineHeight => {
            style.text.line_height = inherited.line_height;
            style.set_line_height_exact(inherited.line_height_exact);
            return;
        }
        P::LetterSpacing => {
            style.text.letter_spacing = inherited.letter_spacing;
            return;
        }
        P::WordSpacing => {
            style.text.word_spacing = inherited.word_spacing;
            return;
        }
        P::TextAlign => {
            style.text.text_align = inherited.text_align;
            return;
        }
        P::TextIndent => {
            style.text.text_indent = inherited.text_indent;
            return;
        }
        P::TextTransform => {
            style.text.text_transform = inherited.text_transform;
            return;
        }
        P::TextShadow => {
            style.paint.text_shadow = inherited.text_shadow.clone();
            return;
        }
        P::TextWrapMode => {
            style.text.text_wrap_mode = inherited.text_wrap_mode;
            return;
        }
        P::TextWrapStyle => {
            style.text.text_wrap_style = inherited.text_wrap_style;
            return;
        }
        P::WhiteSpaceCollapse => {
            style.text.white_space_collapse = inherited.white_space_collapse;
            return;
        }
        P::WordBreak => {
            style.text.word_break = inherited.word_break;
            return;
        }
        P::OverflowWrap => {
            style.text.overflow_wrap = inherited.overflow_wrap;
            return;
        }
        P::Hyphens => {
            style.text.hyphens = inherited.hyphens;
            return;
        }
        P::TabSize => {
            style.text.tab_size = inherited.tab_size;
            return;
        }
        P::WebkitFontSmoothing => {
            style.text.font_smoothing = inherited.font_smoothing;
            return;
        }
        P::UserSelect | P::WebkitUserSelect => {
            style.props.user_select = inherited.user_select;
            return;
        }
        P::WebkitHyphens | P::MozOsxFontSmoothing | P::WebkitBackdropFilter => return,
        P::TextUnderlineOffset => {
            style.text.text_underline_offset = inherited.text_underline_offset;
            return;
        }
        P::Visibility => {
            style.layout.visibility = inherited.visibility;
            return;
        }
        P::Cursor => {
            style.props.cursor = inherited.cursor;
            return;
        }
        P::PointerEvents => {
            style.props.pointer_events = inherited.pointer_events;
            return;
        }
        P::ForcedColorAdjust => {
            style.props.forced_color_adjust = inherited.forced_color_adjust;
            return;
        }
        P::ColorScheme => {
            style.props.color_scheme = inherited.color_scheme.clone();
            return;
        }
        P::AccentColor => {
            style.paint.accent_color = inherited.accent_color;
            if let Some(rgba) = inherited.accent_color {
                exact_colors.insert(
                    prop,
                    evaluated_color_from_parts(
                        rgba,
                        override_str.as_deref(),
                        parent_sys,
                        None,
                        inherited,
                        env,
                        used_color_scheme,
                    ),
                );
            }
            return;
        }
        P::CaretColor => {
            style.paint.caret_color = inherited.caret_color;
            if let Some(rgba) = inherited.caret_color {
                exact_colors.insert(
                    prop,
                    evaluated_color_from_parts(
                        rgba,
                        override_str.as_deref(),
                        parent_sys,
                        None,
                        inherited,
                        env,
                        used_color_scheme,
                    ),
                );
            }
            return;
        }
        P::Fill => {
            style.paint.fill = inherited.fill;
            if let Some(rgba) = inherited.fill {
                exact_colors.insert(
                    prop,
                    evaluated_color_from_parts(
                        rgba,
                        override_str.as_deref(),
                        parent_sys,
                        None,
                        inherited,
                        env,
                        used_color_scheme,
                    ),
                );
            }
            return;
        }
        P::Stroke => {
            style.paint.stroke = inherited.stroke;
            if let Some(rgba) = inherited.stroke {
                exact_colors.insert(
                    prop,
                    evaluated_color_from_parts(
                        rgba,
                        override_str.as_deref(),
                        parent_sys,
                        None,
                        inherited,
                        env,
                        used_color_scheme,
                    ),
                );
            }
            return;
        }
        P::StrokeWidth => {
            style.paint.stroke_width = inherited.stroke_width;
            return;
        }
        P::ImageRendering => {
            style.props.image_rendering = inherited.image_rendering;
            return;
        }
        P::ScrollbarColor => {
            style.props.scrollbar_color = inherited.scrollbar_color;
            return;
        }
        P::ListStyleType => {
            style.props.list_style_type = inherited.list_style_type.clone();
            return;
        }
        P::ListStylePosition => {
            style.props.list_style_position = inherited.list_style_position;
            return;
        }
        // 仅依赖 `inherited_text_overrides` 携带计算值的继承长手已在入口完成复制，
        // 严禁落入下方 `parent_style == None` 的非继承重置分支。
        P::CaptionSide
        | P::InterpolateSize
        | P::BorderCollapse
        | P::BorderSpacing
        | P::ListStyleImage => {
            return;
        }
        _ => {}
    }

    // 非继承属性：根节点（`parent_style == None`）按 CSS Cascade 5 取初始值。
    let Some(parent) = parent_style else {
        reset_property_to_initial(
            prop,
            style,
            inherited,
            env,
            current_color,
            color_ctx.system_colors,
            exact_colors,
            current_color_props,
        );
        return;
    };

    match prop {
        // --- 布局 ---
        P::Display => {
            style.layout.display = parent.layout.display;
            style.display_webkit_box = parent.display_webkit_box;
        }
        P::Position => style.layout.position = parent.layout.position,
        P::BoxSizing => style.layout.box_sizing = parent.layout.box_sizing,
        P::Isolation => style.layout.isolation = parent.layout.isolation,
        P::ZIndex => style.layout.z_index = parent.layout.z_index,
        P::Order => style.layout.order = parent.layout.order,
        P::WebkitBoxOrient => style.webkit_box_orient = parent.webkit_box_orient,
        P::Float => style.layout.float = parent.layout.float,
        P::Clear => style.layout.clear = parent.layout.clear,
        P::Top => style.layout.insets.top = parent.layout.insets.top,
        P::Right => style.layout.insets.right = parent.layout.insets.right,
        P::Bottom => style.layout.insets.bottom = parent.layout.insets.bottom,
        P::Left => style.layout.insets.left = parent.layout.insets.left,
        P::Width => style.layout.width = parent.layout.width,
        P::Height => style.layout.height = parent.layout.height,
        P::MinWidth => style.layout.min_width = parent.layout.min_width,
        P::MaxWidth => style.layout.max_width = parent.layout.max_width,
        P::MinHeight => style.layout.min_height = parent.layout.min_height,
        P::MaxHeight => style.layout.max_height = parent.layout.max_height,
        P::AspectRatio => style.layout.aspect_ratio = parent.layout.aspect_ratio,
        P::MarginTop => style.layout.margin.top = parent.layout.margin.top,
        P::MarginRight => style.layout.margin.right = parent.layout.margin.right,
        P::MarginBottom => style.layout.margin.bottom = parent.layout.margin.bottom,
        P::MarginLeft => style.layout.margin.left = parent.layout.margin.left,
        P::PaddingTop => style.layout.padding.top = parent.layout.padding.top,
        P::PaddingRight => style.layout.padding.right = parent.layout.padding.right,
        P::PaddingBottom => style.layout.padding.bottom = parent.layout.padding.bottom,
        P::PaddingLeft => style.layout.padding.left = parent.layout.padding.left,
        P::BorderTopWidth => {
            style.layout.border_width.top = parent.unzeroed_border_width_side(P::BorderTopWidth)
        }
        P::BorderRightWidth => {
            style.layout.border_width.right = parent.unzeroed_border_width_side(P::BorderRightWidth)
        }
        P::BorderBottomWidth => {
            style.layout.border_width.bottom =
                parent.unzeroed_border_width_side(P::BorderBottomWidth)
        }
        P::BorderLeftWidth => {
            style.layout.border_width.left = parent.unzeroed_border_width_side(P::BorderLeftWidth)
        }
        P::OverflowX => style.layout.overflow_x = parent.layout.overflow_x,
        P::OverflowY => style.layout.overflow_y = parent.layout.overflow_y,
        P::OverscrollBehaviorX => style.layout.overscroll_x = parent.layout.overscroll_x,
        P::OverscrollBehaviorY => style.layout.overscroll_y = parent.layout.overscroll_y,
        P::FlexDirection => style.layout.flex_direction = parent.layout.flex_direction,
        P::FlexWrap => style.layout.flex_wrap = parent.layout.flex_wrap,
        P::FlexGrow => style.layout.flex_grow = parent.layout.flex_grow,
        P::FlexShrink => style.layout.flex_shrink = parent.layout.flex_shrink,
        P::FlexBasis => style.layout.flex_basis = parent.layout.flex_basis,
        P::AlignContent => style.layout.align_content = parent.layout.align_content,
        P::AlignItems => style.layout.align_items = parent.layout.align_items,
        P::AlignSelf => style.layout.align_self = parent.layout.align_self,
        P::JustifyContent => style.layout.justify_content = parent.layout.justify_content,
        P::JustifyItems => {
            style.layout.justify_items = parent.layout.justify_items;
            style.set_legacy_justify_items(parent.cssom().and_then(|c| c.legacy_justify_items));
        }
        P::JustifySelf => style.layout.justify_self = parent.layout.justify_self,
        P::RowGap => style.layout.row_gap = parent.layout.row_gap,
        P::ColumnGap => style.layout.column_gap = parent.layout.column_gap,
        P::GridAutoFlow => style.layout.grid_auto_flow = parent.layout.grid_auto_flow,

        // --- 网格轨道 ---
        P::GridTemplateColumns => {
            copy_grid_field(
                style,
                parent,
                |g| &g.template_columns,
                |g, v| g.template_columns = v,
            );
            let typed = parent
                .grid
                .as_ref()
                .and_then(|g| g.template_columns_typed.clone());
            let names = parent
                .grid
                .as_ref()
                .and_then(|g| g.template_column_names_typed.clone());
            if typed.is_some() || names.is_some() || style.grid.is_some() {
                let g = Arc::make_mut(
                    style
                        .grid
                        .get_or_insert_with(|| Arc::new(GridTracks::default())),
                );
                g.template_columns_typed = typed;
                g.template_column_names_typed = names;
            }
        }
        P::GridTemplateRows => {
            copy_grid_field(
                style,
                parent,
                |g| &g.template_rows,
                |g, v| g.template_rows = v,
            );
            let typed = parent
                .grid
                .as_ref()
                .and_then(|g| g.template_rows_typed.clone());
            let names = parent
                .grid
                .as_ref()
                .and_then(|g| g.template_row_names_typed.clone());
            if typed.is_some() || names.is_some() || style.grid.is_some() {
                let g = Arc::make_mut(
                    style
                        .grid
                        .get_or_insert_with(|| Arc::new(GridTracks::default())),
                );
                g.template_rows_typed = typed;
                g.template_row_names_typed = names;
            }
        }
        P::GridTemplateAreas => {
            copy_grid_field(
                style,
                parent,
                |g| &g.template_areas,
                |g, v| g.template_areas = v,
            );
            let typed = parent
                .grid
                .as_ref()
                .and_then(|g| g.template_areas_typed.clone());
            if typed.is_some() || style.grid.is_some() {
                Arc::make_mut(
                    style
                        .grid
                        .get_or_insert_with(|| Arc::new(GridTracks::default())),
                )
                .template_areas_typed = typed;
            }
        }
        P::GridAutoColumns => {
            copy_grid_field(
                style,
                parent,
                |g| &g.auto_columns,
                |g, v| g.auto_columns = v,
            );
            let typed = parent
                .grid
                .as_ref()
                .and_then(|g| g.auto_columns_typed.clone());
            if typed.is_some() || style.grid.is_some() {
                Arc::make_mut(
                    style
                        .grid
                        .get_or_insert_with(|| Arc::new(GridTracks::default())),
                )
                .auto_columns_typed = typed;
            }
        }
        P::GridAutoRows => {
            copy_grid_field(style, parent, |g| &g.auto_rows, |g, v| g.auto_rows = v);
            let typed = parent.grid.as_ref().and_then(|g| g.auto_rows_typed.clone());
            if typed.is_some() || style.grid.is_some() {
                Arc::make_mut(
                    style
                        .grid
                        .get_or_insert_with(|| Arc::new(GridTracks::default())),
                )
                .auto_rows_typed = typed;
            }
        }
        P::GridColumnStart => {
            copy_grid_field(
                style,
                parent,
                |g| &g.column_start,
                |g, v| g.column_start = v,
            );
            let typed = parent
                .grid
                .as_ref()
                .map_or_else(Default::default, |g| g.column_start_typed.clone());
            if typed != Default::default() || style.grid.is_some() {
                Arc::make_mut(
                    style
                        .grid
                        .get_or_insert_with(|| Arc::new(GridTracks::default())),
                )
                .column_start_typed = typed;
            }
        }
        P::GridColumnEnd => {
            copy_grid_field(style, parent, |g| &g.column_end, |g, v| g.column_end = v);
            let typed = parent
                .grid
                .as_ref()
                .map_or_else(Default::default, |g| g.column_end_typed.clone());
            if typed != Default::default() || style.grid.is_some() {
                Arc::make_mut(
                    style
                        .grid
                        .get_or_insert_with(|| Arc::new(GridTracks::default())),
                )
                .column_end_typed = typed;
            }
        }
        P::GridRowStart => {
            copy_grid_field(style, parent, |g| &g.row_start, |g, v| g.row_start = v);
            let typed = parent
                .grid
                .as_ref()
                .map_or_else(Default::default, |g| g.row_start_typed.clone());
            if typed != Default::default() || style.grid.is_some() {
                Arc::make_mut(
                    style
                        .grid
                        .get_or_insert_with(|| Arc::new(GridTracks::default())),
                )
                .row_start_typed = typed;
            }
        }
        P::GridRowEnd => {
            copy_grid_field(style, parent, |g| &g.row_end, |g, v| g.row_end = v);
            let typed = parent
                .grid
                .as_ref()
                .map_or_else(Default::default, |g| g.row_end_typed.clone());
            if typed != Default::default() || style.grid.is_some() {
                Arc::make_mut(
                    style
                        .grid
                        .get_or_insert_with(|| Arc::new(GridTracks::default())),
                )
                .row_end_typed = typed;
            }
        }

        // --- 非继承文本 ---
        P::TextOverflow => style.text.text_overflow = parent.text.text_overflow,
        P::TextDecorationLine => style.text.text_decoration_line = parent.text.text_decoration_line,
        P::TextDecorationColor => {
            style.text.text_decoration_color = parent.text.text_decoration_color;
            exact_colors.insert(
                prop,
                evaluated_color_from_parts(
                    parent.text.text_decoration_color,
                    override_str.as_deref(),
                    parent_sys,
                    None,
                    inherited,
                    env,
                    used_color_scheme,
                ),
            );
        }
        P::TextDecorationStyle => {
            style.text.text_decoration_style = parent.text.text_decoration_style
        }
        P::TextDecorationThickness => {
            style.text.text_decoration_thickness = parent.text.text_decoration_thickness
        }
        P::WebkitLineClamp => style.text.line_clamp = parent.text.line_clamp,

        // --- 绘制 ---
        P::BackgroundColor => {
            style.paint.background_color = parent.paint.background_color;
            exact_colors.insert(
                prop,
                evaluated_color_from_parts(
                    parent.paint.background_color,
                    override_str.as_deref(),
                    parent_sys,
                    None,
                    inherited,
                    env,
                    used_color_scheme,
                ),
            );
        }
        P::BackgroundImage => {
            style.paint.background_image = parent.paint.background_image.clone();
            let imgs = parent
                .paint
                .bg_layers
                .as_deref()
                .and_then(|b| b.images.clone());
            style.paint.set_bg_layer(imgs, |b, v| b.images = v);
        }
        P::BackgroundSize => {
            style.paint.background_size = parent
                .layer_inherit_seed(P::BackgroundSize)
                .map(|seed| (seed.as_ref() != "auto").then(|| Arc::clone(seed)))
                .unwrap_or_else(|| parent.paint.background_size.clone());
            let sizes = parent
                .paint
                .bg_layers
                .as_deref()
                .and_then(|b| b.sizes.clone());
            style.paint.set_bg_layer(sizes, |b, v| b.sizes = v);
        }
        P::BackgroundPositionX => {
            style.paint.background_position_x = parent.paint.background_position_x;
            let xs = parent
                .paint
                .bg_layers
                .as_deref()
                .and_then(|b| b.positions_x.clone());
            style.paint.set_bg_layer(xs, |b, v| b.positions_x = v);
        }
        P::BackgroundPositionY => {
            style.paint.background_position_y = parent.paint.background_position_y;
            let ys = parent
                .paint
                .bg_layers
                .as_deref()
                .and_then(|b| b.positions_y.clone());
            style.paint.set_bg_layer(ys, |b, v| b.positions_y = v);
        }
        P::BackgroundRepeat => {
            style.paint.background_repeat = parent.paint.background_repeat;
            let reps = parent
                .paint
                .bg_layers
                .as_deref()
                .and_then(|b| b.repeats.clone());
            style.paint.set_bg_layer(reps, |b, v| b.repeats = v);
        }
        P::BackgroundOrigin => {
            style.paint.background_origin = parent.paint.background_origin;
            let orig = parent
                .paint
                .bg_layers
                .as_deref()
                .and_then(|b| b.origins.clone());
            style.paint.set_bg_layer(orig, |b, v| b.origins = v);
        }
        P::BackgroundClip => {
            style.paint.background_clip = parent.paint.background_clip;
            let clips = parent
                .paint
                .bg_layers
                .as_deref()
                .and_then(|b| b.clips.clone());
            style.paint.set_bg_layer(clips, |b, v| b.clips = v);
        }
        P::BackgroundAttachment => {
            style.paint.background_attachment = parent.paint.background_attachment
        }
        P::BackgroundBlendMode => {
            style.paint.background_blend_mode = parent.paint.background_blend_mode;
            let modes = parent
                .paint
                .bg_layers
                .as_deref()
                .and_then(|b| b.blend_modes.clone());
            style.paint.set_bg_layer(modes, |b, v| b.blend_modes = v);
        }
        P::BorderTopColor => {
            style.paint.border_color.top = parent.paint.border_color.top;
            exact_colors.insert(
                prop,
                evaluated_color_from_parts(
                    parent.paint.border_color.top,
                    override_str.as_deref(),
                    parent_sys,
                    None,
                    inherited,
                    env,
                    used_color_scheme,
                ),
            );
        }
        P::BorderRightColor => {
            style.paint.border_color.right = parent.paint.border_color.right;
            exact_colors.insert(
                prop,
                evaluated_color_from_parts(
                    parent.paint.border_color.right,
                    override_str.as_deref(),
                    parent_sys,
                    None,
                    inherited,
                    env,
                    used_color_scheme,
                ),
            );
        }
        P::BorderBottomColor => {
            style.paint.border_color.bottom = parent.paint.border_color.bottom;
            exact_colors.insert(
                prop,
                evaluated_color_from_parts(
                    parent.paint.border_color.bottom,
                    override_str.as_deref(),
                    parent_sys,
                    None,
                    inherited,
                    env,
                    used_color_scheme,
                ),
            );
        }
        P::BorderLeftColor => {
            style.paint.border_color.left = parent.paint.border_color.left;
            exact_colors.insert(
                prop,
                evaluated_color_from_parts(
                    parent.paint.border_color.left,
                    override_str.as_deref(),
                    parent_sys,
                    None,
                    inherited,
                    env,
                    used_color_scheme,
                ),
            );
        }
        P::BorderTopStyle => style.paint.border_style.top = parent.paint.border_style.top,
        P::BorderRightStyle => style.paint.border_style.right = parent.paint.border_style.right,
        P::BorderBottomStyle => style.paint.border_style.bottom = parent.paint.border_style.bottom,
        P::BorderLeftStyle => style.paint.border_style.left = parent.paint.border_style.left,
        P::BorderTopLeftRadius => {
            let rx = parent.paint.border_radius.top_left;
            let ry = parent
                .paint
                .border_radius_y
                .as_deref()
                .map_or(rx, |y| y.top_left);
            let prev = style.paint.border_radius;
            style.paint.border_radius.top_left = rx;
            if rx != ry || style.paint.border_radius_y.is_some() {
                let mut y = style
                    .paint
                    .border_radius_y
                    .as_deref()
                    .copied()
                    .unwrap_or(prev);
                y.top_left = ry;
                style.paint.border_radius_y = (y != style.paint.border_radius).then(|| Box::new(y));
            }
        }
        P::BorderTopRightRadius => {
            let rx = parent.paint.border_radius.top_right;
            let ry = parent
                .paint
                .border_radius_y
                .as_deref()
                .map_or(rx, |y| y.top_right);
            let prev = style.paint.border_radius;
            style.paint.border_radius.top_right = rx;
            if rx != ry || style.paint.border_radius_y.is_some() {
                let mut y = style
                    .paint
                    .border_radius_y
                    .as_deref()
                    .copied()
                    .unwrap_or(prev);
                y.top_right = ry;
                style.paint.border_radius_y = (y != style.paint.border_radius).then(|| Box::new(y));
            }
        }
        P::BorderBottomRightRadius => {
            let rx = parent.paint.border_radius.bottom_right;
            let ry = parent
                .paint
                .border_radius_y
                .as_deref()
                .map_or(rx, |y| y.bottom_right);
            let prev = style.paint.border_radius;
            style.paint.border_radius.bottom_right = rx;
            if rx != ry || style.paint.border_radius_y.is_some() {
                let mut y = style
                    .paint
                    .border_radius_y
                    .as_deref()
                    .copied()
                    .unwrap_or(prev);
                y.bottom_right = ry;
                style.paint.border_radius_y = (y != style.paint.border_radius).then(|| Box::new(y));
            }
        }
        P::BorderBottomLeftRadius => {
            let rx = parent.paint.border_radius.bottom_left;
            let ry = parent
                .paint
                .border_radius_y
                .as_deref()
                .map_or(rx, |y| y.bottom_left);
            let prev = style.paint.border_radius;
            style.paint.border_radius.bottom_left = rx;
            if rx != ry || style.paint.border_radius_y.is_some() {
                let mut y = style
                    .paint
                    .border_radius_y
                    .as_deref()
                    .copied()
                    .unwrap_or(prev);
                y.bottom_left = ry;
                style.paint.border_radius_y = (y != style.paint.border_radius).then(|| Box::new(y));
            }
        }
        P::OutlineColor => {
            style.paint.outline_color = parent.paint.outline_color;
            exact_colors.insert(
                prop,
                evaluated_color_from_parts(
                    parent.paint.outline_color,
                    override_str.as_deref(),
                    parent_sys,
                    None,
                    inherited,
                    env,
                    used_color_scheme,
                ),
            );
        }
        P::OutlineStyle => style.paint.outline_style = parent.paint.outline_style,
        P::OutlineWidth => style.paint.outline_width = parent.paint.outline_width,
        P::OutlineOffset => style.paint.outline_offset = parent.paint.outline_offset,
        P::BoxShadow => style.paint.box_shadow = parent.paint.box_shadow.clone(),
        P::Opacity => style.paint.opacity = parent.paint.opacity,
        P::ObjectFit => style.paint.object_fit = parent.paint.object_fit,
        P::ObjectPosition => {
            style.paint.object_position = parent.paint.object_position.clone();
            style.paint.object_position_val = parent.paint.object_position_val;
        }

        // --- 稀疏效果 ---
        P::Transform => {
            copy_eff_opt(
                style,
                parent,
                |e| e.transform.clone(),
                |e, v| e.transform = v,
            );
            copy_eff_opt(
                style,
                parent,
                |e| e.transform_ops.clone(),
                |e, v| e.transform_ops = v,
            );
        }
        P::TransformOrigin => copy_eff_opt(
            style,
            parent,
            |e| e.transform_origin,
            |e, v| e.transform_origin = v,
        ),
        P::TransformBox => copy_eff_val(
            style,
            parent,
            |e| e.transform_box,
            |e, v| e.transform_box = v,
        ),
        P::Translate => copy_eff_opt(style, parent, |e| e.translate, |e, v| e.translate = v),
        P::Scale => copy_eff_opt(style, parent, |e| e.scale, |e, v| e.scale = v),
        P::Rotate => copy_eff_opt(style, parent, |e| e.rotate, |e, v| e.rotate = v),
        P::Filter => {
            copy_eff_opt(style, parent, |e| e.filter.clone(), |e, v| e.filter = v);
            copy_eff_opt(
                style,
                parent,
                |e| e.filter_ops.clone(),
                |e, v| e.filter_ops = v,
            );
        }
        P::BackdropFilter => copy_eff_opt(
            style,
            parent,
            |e| e.backdrop_filter.clone(),
            |e, v| e.backdrop_filter = v,
        ),
        P::MixBlendMode => {
            let val = parent
                .effects
                .as_ref()
                .map(|e| e.mix_blend_mode)
                .unwrap_or_default();
            if val != Default::default() || style.effects.is_some() {
                Arc::make_mut(
                    style
                        .effects
                        .get_or_insert_with(|| Arc::new(Effects::default())),
                )
                .mix_blend_mode = val;
            }
        }
        P::ClipPath => {
            copy_eff_opt(
                style,
                parent,
                |e| e.clip_path.clone(),
                |e, v| e.clip_path = v,
            );
            copy_eff_opt(
                style,
                parent,
                |e| e.clip_path_val.clone(),
                |e, v| e.clip_path_val = v,
            );
        }
        P::WillChange => copy_eff_opt(
            style,
            parent,
            |e| e.will_change.clone(),
            |e, v| e.will_change = v,
        ),
        P::TransitionProperty => {
            copy_eff_opt(
                style,
                parent,
                |e| e.transition_property.clone(),
                |e, v| e.transition_property = v,
            );
            copy_eff_val(
                style,
                parent,
                |e| e.transition_property_mask,
                |e, v| e.transition_property_mask = v,
            );
        }
        P::TransitionDuration => copy_eff_val(
            style,
            parent,
            |e| e.transition_duration,
            |e, v| e.transition_duration = v,
        ),
        P::TransitionTimingFunction => {
            copy_eff_opt(
                style,
                parent,
                |e| e.transition_timing_function.clone(),
                |e, v| e.transition_timing_function = v,
            );
            copy_eff_opt(
                style,
                parent,
                |e| e.transition_easing,
                |e, v| e.transition_easing = v,
            );
        }
        P::TransitionDelay => copy_eff_val(
            style,
            parent,
            |e| e.transition_delay,
            |e, v| e.transition_delay = v,
        ),
        P::AnimationName => {
            copy_eff_opt(
                style,
                parent,
                |e| e.animation_name.clone(),
                |e, v| e.animation_name = v,
            );
            copy_eff_val(
                style,
                parent,
                |e| e.builtin_animation,
                |e, v| e.builtin_animation = v,
            );
        }
        P::AnimationDuration => {
            copy_eff_val(
                style,
                parent,
                |e| e.animation_duration,
                |e, v| e.animation_duration = v,
            );
            if !is_current {
                let p_exp = parent
                    .cssom()
                    .is_some_and(|c| c.animation_duration_explicit);
                let p_unres = parent
                    .cssom()
                    .and_then(|c| c.animation_duration_unresolved.clone());
                if p_exp || p_unres.is_some() || style.cssom.is_some() {
                    let c = style.cssom_mut();
                    c.animation_duration_explicit = p_exp;
                    c.animation_duration_unresolved = p_unres.clone();
                }
                if let Some(raw) = &p_unres {
                    style.set_text_override(P::AnimationDuration, Arc::clone(raw));
                }
            }
        }
        P::AnimationTimingFunction => {
            copy_eff_opt(
                style,
                parent,
                |e| e.animation_timing_function.clone(),
                |e, v| e.animation_timing_function = v,
            );
            copy_eff_opt(
                style,
                parent,
                |e| e.animation_easing,
                |e, v| e.animation_easing = v,
            );
        }
        P::AnimationDelay => copy_eff_val(
            style,
            parent,
            |e| e.animation_delay,
            |e, v| e.animation_delay = v,
        ),
        P::AnimationIterationCount => copy_eff_opt(
            style,
            parent,
            |e| e.animation_iteration_count.clone(),
            |e, v| e.animation_iteration_count = v,
        ),
        P::AnimationDirection => copy_eff_opt(
            style,
            parent,
            |e| e.animation_direction.clone(),
            |e, v| e.animation_direction = v,
        ),
        P::AnimationFillMode => copy_eff_opt(
            style,
            parent,
            |e| e.animation_fill_mode.clone(),
            |e, v| e.animation_fill_mode = v,
        ),
        P::AnimationPlayState => copy_eff_opt(
            style,
            parent,
            |e| e.animation_play_state.clone(),
            |e, v| e.animation_play_state = v,
        ),

        // --- 节点属性 ---
        P::TouchAction => style.props.touch_action = parent.props.touch_action.clone(),
        P::Resize => style.props.resize = parent.props.resize,
        P::ScrollMarginTop => style.props.scroll_margin.top = parent.props.scroll_margin.top,
        P::ScrollMarginRight => style.props.scroll_margin.right = parent.props.scroll_margin.right,
        P::ScrollMarginBottom => {
            style.props.scroll_margin.bottom = parent.props.scroll_margin.bottom
        }
        P::ScrollMarginLeft => style.props.scroll_margin.left = parent.props.scroll_margin.left,
        P::ScrollPaddingTop => style.props.scroll_padding.top = parent.props.scroll_padding.top,
        P::ScrollPaddingRight => {
            style.props.scroll_padding.right = parent.props.scroll_padding.right
        }
        P::ScrollPaddingBottom => {
            style.props.scroll_padding.bottom = parent.props.scroll_padding.bottom
        }
        P::ScrollPaddingLeft => style.props.scroll_padding.left = parent.props.scroll_padding.left,
        P::ScrollSnapType => style.props.scroll_snap_type = parent.props.scroll_snap_type.clone(),
        P::ScrollSnapAlign => {
            style.props.scroll_snap_align = parent.props.scroll_snap_align.clone()
        }
        P::Content => {
            style.props.content = parent.props.content.clone();
            style.props.content_val = parent.props.content_val.clone();
        }
        P::ScrollbarWidth => style.props.scrollbar_width = parent.props.scrollbar_width,
        P::ContainerType => style.props.container_type = parent.props.container_type,
        P::ContainerName => style.props.container_name = parent.props.container_name.clone(),

        // --- 上文已返回的继承属性、简写、逻辑属性与未开独立槽位属性 ---
        P::Color
        | P::Direction
        | P::FontFamily
        | P::FontSize
        | P::FontWeight
        | P::FontStyle
        | P::FontStretch
        | P::FontVariantCaps
        | P::FontVariantNumeric
        | P::FontFeatureSettings
        | P::FontVariationSettings
        | P::LineHeight
        | P::LetterSpacing
        | P::WordSpacing
        | P::TextAlign
        | P::TextIndent
        | P::TextTransform
        | P::TextShadow
        | P::TextWrapMode
        | P::TextWrapStyle
        | P::WhiteSpaceCollapse
        | P::WordBreak
        | P::OverflowWrap
        | P::Hyphens
        | P::WebkitHyphens
        | P::TabSize
        | P::WebkitFontSmoothing
        | P::MozOsxFontSmoothing
        | P::WebkitBackdropFilter
        | P::UserSelect
        | P::WebkitUserSelect
        | P::TextUnderlineOffset
        | P::Visibility
        | P::Cursor
        | P::PointerEvents
        | P::ForcedColorAdjust
        | P::ColorScheme
        | P::AccentColor
        | P::CaretColor
        | P::Fill
        | P::Stroke
        | P::StrokeWidth
        | P::ImageRendering
        | P::ScrollbarColor
        | P::ListStyleType
        | P::ListStylePosition
        | P::All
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

fn copy_grid_field(
    style: &mut ComputedStyle,
    parent: &ComputedStyle,
    get: impl Fn(&GridTracks) -> &Option<Arc<str>>,
    set: impl Fn(&mut GridTracks, Option<Arc<str>>),
) {
    let val = parent.grid.as_ref().and_then(|g| get(g).clone());
    if val.is_some() || style.grid.is_some() {
        let g = Arc::make_mut(
            style
                .grid
                .get_or_insert_with(|| Arc::new(GridTracks::default())),
        );
        set(g, val);
    }
}

fn copy_eff_opt<T>(
    style: &mut ComputedStyle,
    parent: &ComputedStyle,
    get: impl Fn(&Effects) -> Option<T>,
    set: impl Fn(&mut Effects, Option<T>),
) {
    let val = parent.effects.as_ref().and_then(|e| get(e.as_ref()));
    if val.is_some() || style.effects.is_some() {
        let e = Arc::make_mut(
            style
                .effects
                .get_or_insert_with(|| Arc::new(Effects::default())),
        );
        set(e, val);
    }
}

fn copy_eff_val<T: Default + PartialEq + Copy>(
    style: &mut ComputedStyle,
    parent: &ComputedStyle,
    get: impl Fn(&Effects) -> T,
    set: impl Fn(&mut Effects, T),
) {
    let val = parent
        .effects
        .as_ref()
        .map(|e| get(e.as_ref()))
        .unwrap_or_default();
    if val != T::default() || style.effects.is_some() {
        let e = Arc::make_mut(
            style
                .effects
                .get_or_insert_with(|| Arc::new(Effects::default())),
        );
        set(e, val);
    }
}
