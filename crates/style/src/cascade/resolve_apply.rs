//! 标准 CSS 长手属性求值、[`ComputedStyle`] 写入与规范计算值格式化（布局与绘制分派）。

use std::sync::Arc;

use zenui_css::value::{CssValue, ListSeparator};

use super::calc_eval::{
    CalcContext, EvalQty, css_clamp_non_neg_unbounded, eval_css_qty, format_css_number,
    format_css_px,
};
use super::color_eval::{ColorEvalCtx, EvaluatedColor, eval_css_color};
use super::computed::{
    AlignVal, ClearVal, ComputedStyle, FlexDirectionVal, FlexWrapVal, FloatVal, GridAutoFlowVal,
    GridTracks, Inherited, IsolationVal, LegacyJustifyItems, OverflowVal, OverscrollVal,
    PositionVal, VisibilityVal, ZIndexVal,
};
use super::decl_validate_fn::is_single_string_url_fn;
use super::facts::{Environment, Facts, ResolveError};
use super::property::StandardProperty;
use super::resolve_apply_eval::{
    eval_align_for_prop, eval_aspect_ratio, eval_border_style, eval_border_width, eval_integer,
    eval_lp, eval_lp_or_auto, eval_size,
};
use super::resolve_apply_text_fx::apply_typography_and_effects;
use super::resolve_current_color::{CurrentColorTemplate, compile_current_color_template};
use super::resolve_current_color_compound::{
    CompiledColorSlot, CompiledCompoundKind, CompiledCompoundTemplate,
};
use super::resolve_format::{format_grid_line_value, format_grid_tracks_value};
use super::shorthand::serialize_css_value_raw;
use super::types::{
    ColorRgba, DeferredMathNode, FixedFactor, FixedPx, GapVal, LengthPercentage, MathLengthId,
};

/// 将单个 `<color>` 物理长手求值结果直接写入 [`ComputedStyle`]（供级联与预编译 `currentColor` 继承共用）。
pub(crate) fn write_single_color_property(
    prop: StandardProperty,
    rgba: ColorRgba,
    style: &mut ComputedStyle,
) -> bool {
    use StandardProperty as P;
    match prop {
        P::BackgroundColor => style.paint.background_color = rgba,
        P::BorderTopColor => style.paint.border_color.top = rgba,
        P::BorderRightColor => style.paint.border_color.right = rgba,
        P::BorderBottomColor => style.paint.border_color.bottom = rgba,
        P::BorderLeftColor => style.paint.border_color.left = rgba,
        P::OutlineColor => style.paint.outline_color = rgba,
        P::TextDecorationColor => style.text.text_decoration_color = rgba,
        P::AccentColor => style.paint.accent_color = Some(rgba),
        P::CaretColor => style.paint.caret_color = Some(rgba),
        P::Fill => style.paint.fill = Some(rgba),
        P::Stroke => style.paint.stroke = Some(rgba),
        _ => return false,
    }
    true
}

/// 单条长手属性的应用结果（子分派内部使用）。
pub(crate) struct AppliedOutcome {
    /// 若属性带有主颜色，返回全精度 [`EvaluatedColor`]（供 `forced-colors` 与 `ResolveTrace`）。
    pub(crate) color: Option<EvaluatedColor>,
    /// 该属性的规范计算值字符串（供 `ResolveTrace` 核对）。
    pub(crate) css_text: String,
}

/// 单条长手属性的完整应用结果（附带可选 `currentColor` 符号继承模板）。
pub(crate) struct AppliedLonghand {
    /// 若属性带有主颜色，返回全精度 [`EvaluatedColor`]（供 `forced-colors` 与 `ResolveTrace`）。
    pub(crate) color: Option<EvaluatedColor>,
    /// 该属性的规范计算值字符串（供 `ResolveTrace` 核对）。
    pub(crate) css_text: String,
    /// 若属性在非 `color` 槽位上依赖 `currentColor`，保留冻结长度/`light-dark()` 后的符号模板。
    pub(crate) current_color_template: Option<CurrentColorTemplate>,
}

/// 将已代换 `var()` 的标准长手值求值并写入 `style`；返回 `Ok(None)` 表示值对该属性语法非法（IACVT）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_standard_longhand(
    prop: StandardProperty,
    value: &CssValue,
    style: &mut ComputedStyle,
    calc_ctx: &CalcContext,
    color_ctx: &ColorEvalCtx,
    facts: &Facts,
    inherited: &Inherited,
    env: &Environment,
) -> Result<Option<AppliedLonghand>, ResolveError> {
    use StandardProperty as P;
    let mut current_color_template: Option<CurrentColorTemplate> = None;
    let out = match prop {
        // --- 布局与盒模型 ---
        P::Display => {
            let Some((val, css_text)) = super::decl_validate::canonical_display_value(value) else {
                return Ok(None);
            };
            style.layout.display = val;
            style.display_webkit_box =
                matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("-webkit-box"));
            AppliedOutcome {
                color: None,
                css_text: css_text.to_owned(),
            }
        }
        P::Position => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.layout.position = match lower.as_str() {
                "static" => PositionVal::Static,
                "relative" => PositionVal::Relative,
                "absolute" => PositionVal::Absolute,
                "fixed" => PositionVal::Fixed,
                "sticky" => PositionVal::Sticky,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::BoxSizing => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.layout.box_sizing = match lower.as_str() {
                "content-box" => super::computed::BoxSizingVal::ContentBox,
                "border-box" => super::computed::BoxSizingVal::BorderBox,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::Visibility => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.layout.visibility = match lower.as_str() {
                "visible" => VisibilityVal::Visible,
                "hidden" => VisibilityVal::Hidden,
                "collapse" => VisibilityVal::Collapse,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::Isolation => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.layout.isolation = match lower.as_str() {
                "auto" => IsolationVal::Auto,
                "isolate" => IsolationVal::Isolate,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::ZIndex => {
            if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("auto")) {
                style.layout.z_index = ZIndexVal::Auto;
                AppliedOutcome {
                    color: None,
                    css_text: "auto".to_owned(),
                }
            } else if let Some(n) = eval_integer(value, calc_ctx) {
                style.layout.z_index = ZIndexVal::Integer(n);
                AppliedOutcome {
                    color: None,
                    css_text: n.to_string(),
                }
            } else {
                return Ok(None);
            }
        }
        P::Order => {
            let Some(n) = eval_integer(value, calc_ctx) else {
                return Ok(None);
            };
            style.layout.order = n;
            AppliedOutcome {
                color: None,
                css_text: format_css_number(f64::from(n)),
            }
        }
        P::Float => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.layout.float = match lower.as_str() {
                "none" => FloatVal::None,
                "left" => FloatVal::Left,
                "right" => FloatVal::Right,
                "inline-start" => FloatVal::InlineStart,
                "inline-end" => FloatVal::InlineEnd,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::Clear => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.layout.clear = match lower.as_str() {
                "none" => ClearVal::None,
                "left" => ClearVal::Left,
                "right" => ClearVal::Right,
                "both" => ClearVal::Both,
                "inline-start" => ClearVal::InlineStart,
                "inline-end" => ClearVal::InlineEnd,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }

        // --- Padding（非负） ---
        P::PaddingTop | P::PaddingRight | P::PaddingBottom | P::PaddingLeft => {
            let Some((lp, txt)) = eval_lp(value, calc_ctx, true) else {
                return Ok(None);
            };
            match prop {
                P::PaddingTop => style.layout.padding.top = lp,
                P::PaddingRight => style.layout.padding.right = lp,
                P::PaddingBottom => style.layout.padding.bottom = lp,
                P::PaddingLeft => style.layout.padding.left = lp,
                _ => {}
            }
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }

        // --- Margin（可负、可 auto） ---
        P::MarginTop | P::MarginRight | P::MarginBottom | P::MarginLeft => {
            let Some((v, txt)) = eval_lp_or_auto(value, calc_ctx, false) else {
                return Ok(None);
            };
            match prop {
                P::MarginTop => style.layout.margin.top = v,
                P::MarginRight => style.layout.margin.right = v,
                P::MarginBottom => style.layout.margin.bottom = v,
                P::MarginLeft => style.layout.margin.left = v,
                _ => {}
            }
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }

        // --- Insets（可负、可 auto） ---
        P::Top | P::Right | P::Bottom | P::Left => {
            let Some((v, txt)) = eval_lp_or_auto(value, calc_ctx, false) else {
                return Ok(None);
            };
            match prop {
                P::Top => style.layout.insets.top = v,
                P::Right => style.layout.insets.right = v,
                P::Bottom => style.layout.insets.bottom = v,
                P::Left => style.layout.insets.left = v,
                _ => {}
            }
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }

        // --- Sizing ---
        P::Width | P::Height | P::MinWidth | P::MinHeight | P::FlexBasis => {
            let Some((sz, txt)) = eval_size(
                value,
                calc_ctx,
                false,
                prop == P::FlexBasis,
                prop != P::FlexBasis,
            ) else {
                return Ok(None);
            };
            match prop {
                P::Width => style.layout.width = sz,
                P::Height => style.layout.height = sz,
                P::MinWidth => style.layout.min_width = sz,
                P::MinHeight => style.layout.min_height = sz,
                P::FlexBasis => style.layout.flex_basis = sz,
                _ => {}
            }
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::MaxWidth | P::MaxHeight => {
            let Some((sz, txt)) = eval_size(value, calc_ctx, true, false, true) else {
                return Ok(None);
            };
            match prop {
                P::MaxWidth => style.layout.max_width = sz,
                P::MaxHeight => style.layout.max_height = sz,
                _ => {}
            }
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::AspectRatio => {
            let Some((ar, txt)) = eval_aspect_ratio(value, calc_ctx) else {
                return Ok(None);
            };
            style.layout.aspect_ratio = ar;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }

        // --- Border widths / styles / radii ---
        P::BorderTopWidth | P::BorderRightWidth | P::BorderBottomWidth | P::BorderLeftWidth => {
            let Some((px, txt)) = eval_border_width(value, calc_ctx) else {
                return Ok(None);
            };
            match prop {
                P::BorderTopWidth => style.layout.border_width.top = px,
                P::BorderRightWidth => style.layout.border_width.right = px,
                P::BorderBottomWidth => style.layout.border_width.bottom = px,
                P::BorderLeftWidth => style.layout.border_width.left = px,
                _ => {}
            }
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::BorderTopStyle | P::BorderRightStyle | P::BorderBottomStyle | P::BorderLeftStyle => {
            let Some((st, txt)) = eval_border_style(value, false) else {
                return Ok(None);
            };
            match prop {
                P::BorderTopStyle => style.paint.border_style.top = st,
                P::BorderRightStyle => style.paint.border_style.right = st,
                P::BorderBottomStyle => style.paint.border_style.bottom = st,
                P::BorderLeftStyle => style.paint.border_style.left = st,
                _ => {}
            }
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::BorderTopLeftRadius
        | P::BorderTopRightRadius
        | P::BorderBottomRightRadius
        | P::BorderBottomLeftRadius => {
            let items: &[CssValue] = match value {
                CssValue::List {
                    separator: ListSeparator::Space,
                    items,
                } => items.as_slice(),
                other => std::slice::from_ref(other),
            };
            let (rx, ry, txt) = match items {
                [x] => {
                    let Some((lp, t)) = eval_lp(x, calc_ctx, true) else {
                        return Ok(None);
                    };
                    (lp, lp, t)
                }
                [x, y] => {
                    let Some((lx, tx)) = eval_lp(x, calc_ctx, true) else {
                        return Ok(None);
                    };
                    let Some((ly, ty)) = eval_lp(y, calc_ctx, true) else {
                        return Ok(None);
                    };
                    let txt = if lx == ly { tx } else { format!("{tx} {ty}") };
                    (lx, ly, txt)
                }
                _ => return Ok(None),
            };
            let prev_x = style.paint.border_radius;
            match prop {
                P::BorderTopLeftRadius => style.paint.border_radius.top_left = rx,
                P::BorderTopRightRadius => style.paint.border_radius.top_right = rx,
                P::BorderBottomRightRadius => style.paint.border_radius.bottom_right = rx,
                P::BorderBottomLeftRadius => style.paint.border_radius.bottom_left = rx,
                _ => {}
            }
            if rx != ry || style.paint.border_radius_y.is_some() {
                let mut y_radii = style
                    .paint
                    .border_radius_y
                    .as_deref()
                    .copied()
                    .unwrap_or(prev_x);
                match prop {
                    P::BorderTopLeftRadius => y_radii.top_left = ry,
                    P::BorderTopRightRadius => y_radii.top_right = ry,
                    P::BorderBottomRightRadius => y_radii.bottom_right = ry,
                    P::BorderBottomLeftRadius => y_radii.bottom_left = ry,
                    _ => {}
                }
                style.paint.border_radius_y =
                    (y_radii != style.paint.border_radius).then(|| Box::new(y_radii));
            }
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }

        // --- Flex / Grid / Alignment / Gaps / Overflow ---
        P::FlexDirection => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.layout.flex_direction = match lower.as_str() {
                "row" => FlexDirectionVal::Row,
                "row-reverse" => FlexDirectionVal::RowReverse,
                "column" => FlexDirectionVal::Column,
                "column-reverse" => FlexDirectionVal::ColumnReverse,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::FlexWrap => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            style.layout.flex_wrap = match lower.as_str() {
                "nowrap" => FlexWrapVal::Nowrap,
                "wrap" => FlexWrapVal::Wrap,
                "wrap-reverse" => FlexWrapVal::WrapReverse,
                _ => return Ok(None),
            };
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::FlexGrow | P::FlexShrink => {
            let is_calc = matches!(value, CssValue::Calc(_));
            let Some(n) = eval_css_qty(value, calc_ctx)
                .as_ref()
                .and_then(EvalQty::to_number)
            else {
                return Ok(None);
            };
            if !is_calc && (!n.is_finite() || n < 0.0) {
                return Ok(None);
            }
            let clamped = css_clamp_non_neg_unbounded(n);
            let f = FixedFactor::from_f64(clamped);
            if prop == P::FlexGrow {
                style.layout.flex_grow = f;
            } else {
                style.layout.flex_shrink = f;
            }
            AppliedOutcome {
                color: None,
                css_text: format_css_number(clamped),
            }
        }
        P::AlignContent
        | P::AlignItems
        | P::AlignSelf
        | P::JustifyContent
        | P::JustifyItems
        | P::JustifySelf => {
            let Some((al, mut txt)) = eval_align_for_prop(prop, value) else {
                return Ok(None);
            };
            match prop {
                P::AlignContent => style.layout.align_content = al,
                P::AlignItems => style.layout.align_items = al,
                P::AlignSelf => style.layout.align_self = al,
                P::JustifyContent => style.layout.justify_content = al,
                P::JustifyItems => {
                    // CSS Box Alignment 3：`justify-items: legacy` 若父级是 `legacy <dir>` 则沿用，否则计算为 `normal`。
                    match txt.as_str() {
                        "legacy" => {
                            if let Some(leg) = inherited.legacy_justify_items {
                                style.layout.justify_items = leg.to_align_val();
                                style.set_legacy_justify_items(Some(leg));
                                txt = leg.as_css_str().to_owned();
                            } else {
                                style.layout.justify_items = AlignVal::Normal;
                                style.set_legacy_justify_items(None);
                                txt = "normal".to_owned();
                            }
                        }
                        "legacy left" => {
                            style.layout.justify_items = AlignVal::Left;
                            style.set_legacy_justify_items(Some(LegacyJustifyItems::Left));
                        }
                        "legacy center" => {
                            style.layout.justify_items = AlignVal::Center;
                            style.set_legacy_justify_items(Some(LegacyJustifyItems::Center));
                        }
                        "legacy right" => {
                            style.layout.justify_items = AlignVal::Right;
                            style.set_legacy_justify_items(Some(LegacyJustifyItems::Right));
                        }
                        _ => {
                            style.layout.justify_items = al;
                            style.set_legacy_justify_items(None);
                        }
                    }
                }
                P::JustifySelf => style.layout.justify_self = al,
                _ => {}
            }
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::RowGap | P::ColumnGap => {
            let (gap, txt) = if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("normal"))
            {
                (GapVal::Normal, "normal".to_owned())
            } else if let Some((lp, raw_txt)) = eval_lp(value, calc_ctx, true) {
                (GapVal::Length(lp), raw_txt)
            } else {
                return Ok(None);
            };
            if prop == P::RowGap {
                style.layout.row_gap = gap;
            } else {
                style.layout.column_gap = gap;
            }
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::OverflowX | P::OverflowY => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            let (v, canon) = match lower.as_str() {
                "visible" => (OverflowVal::Visible, "visible"),
                "hidden" => (OverflowVal::Hidden, "hidden"),
                "clip" => (OverflowVal::Clip, "clip"),
                "scroll" => (OverflowVal::Scroll, "scroll"),
                "auto" | "overlay" => (OverflowVal::Auto, "auto"),
                _ => return Ok(None),
            };
            if prop == P::OverflowX {
                style.layout.overflow_x = v;
            } else {
                style.layout.overflow_y = v;
            }
            AppliedOutcome {
                color: None,
                css_text: canon.to_owned(),
            }
        }
        P::OverscrollBehaviorX | P::OverscrollBehaviorY => {
            let CssValue::Ident(s) = value else {
                return Ok(None);
            };
            let lower = s.to_ascii_lowercase();
            let v = match lower.as_str() {
                "auto" => OverscrollVal::Auto,
                "contain" => OverscrollVal::Contain,
                "none" => OverscrollVal::None,
                _ => return Ok(None),
            };
            if prop == P::OverscrollBehaviorX {
                style.layout.overscroll_x = v;
            } else {
                style.layout.overscroll_y = v;
            }
            AppliedOutcome {
                color: None,
                css_text: lower,
            }
        }
        P::GridAutoFlow => {
            let txt = serialize_css_value_raw(value).to_ascii_lowercase();
            let (val, canon) = match txt.as_str() {
                "row" => (GridAutoFlowVal::Row, "row"),
                "column" => (GridAutoFlowVal::Column, "column"),
                "row dense" | "dense row" | "dense" => (GridAutoFlowVal::RowDense, "dense"),
                "column dense" | "dense column" => (GridAutoFlowVal::ColumnDense, "column dense"),
                _ => return Ok(None),
            };
            style.layout.grid_auto_flow = val;
            AppliedOutcome {
                color: None,
                css_text: canon.to_owned(),
            }
        }
        P::GridTemplateAreas => {
            let Some((txt, typed)) = super::shorthand_grid_flex::parse_grid_template_areas(value)
            else {
                return Ok(None);
            };
            let stored = (txt != "none").then(|| Arc::from(txt.as_str()));
            if stored.is_some() || style.grid.is_some() {
                let grid = Arc::make_mut(
                    style
                        .grid
                        .get_or_insert_with(|| Arc::new(GridTracks::default())),
                );
                grid.template_areas = stored;
                grid.template_areas_typed = typed.map(Arc::new);
            }
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }
        P::GridTemplateColumns
        | P::GridTemplateRows
        | P::GridAutoColumns
        | P::GridAutoRows
        | P::GridColumnStart
        | P::GridColumnEnd
        | P::GridRowStart
        | P::GridRowEnd => {
            let txt = if matches!(
                prop,
                P::GridColumnStart | P::GridColumnEnd | P::GridRowStart | P::GridRowEnd
            ) {
                format_grid_line_value(value, calc_ctx)
            } else {
                format_grid_tracks_value(value, calc_ctx)
            };
            let default_txt = if matches!(prop, P::GridTemplateColumns | P::GridTemplateRows) {
                "none"
            } else {
                "auto"
            };
            let stored = (txt != default_txt).then(|| Arc::from(txt.as_str()));
            if stored.is_some() || style.grid.is_some() {
                let grid = Arc::make_mut(
                    style
                        .grid
                        .get_or_insert_with(|| Arc::new(GridTracks::default())),
                );
                match prop {
                    P::GridTemplateColumns => {
                        grid.template_columns = stored;
                        let (tracks, names) =
                            super::computed_typed::eval_grid_template_with_names_typed(
                                value, calc_ctx,
                            );
                        grid.template_columns_typed = tracks;
                        grid.template_column_names_typed = names;
                    }
                    P::GridTemplateRows => {
                        grid.template_rows = stored;
                        let (tracks, names) =
                            super::computed_typed::eval_grid_template_with_names_typed(
                                value, calc_ctx,
                            );
                        grid.template_rows_typed = tracks;
                        grid.template_row_names_typed = names;
                    }
                    P::GridAutoColumns => {
                        grid.auto_columns = stored;
                        grid.auto_columns_typed =
                            super::computed_typed::eval_grid_auto_tracks_typed(value, calc_ctx);
                    }
                    P::GridAutoRows => {
                        grid.auto_rows = stored;
                        grid.auto_rows_typed =
                            super::computed_typed::eval_grid_auto_tracks_typed(value, calc_ctx);
                    }
                    P::GridColumnStart => {
                        grid.column_start = stored;
                        grid.column_start_typed =
                            super::computed_typed::eval_grid_line_typed(value, calc_ctx);
                    }
                    P::GridColumnEnd => {
                        grid.column_end = stored;
                        grid.column_end_typed =
                            super::computed_typed::eval_grid_line_typed(value, calc_ctx);
                    }
                    P::GridRowStart => {
                        grid.row_start = stored;
                        grid.row_start_typed =
                            super::computed_typed::eval_grid_line_typed(value, calc_ctx);
                    }
                    P::GridRowEnd => {
                        grid.row_end = stored;
                        grid.row_end_typed =
                            super::computed_typed::eval_grid_line_typed(value, calc_ctx);
                    }
                    _ => {}
                }
            }
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }

        // --- Colors ---
        P::Color => {
            let Some(c) = eval_css_color(value, color_ctx) else {
                return Ok(None);
            };
            style.text.color = c.to_rgba8();
            AppliedOutcome {
                color: Some(c),
                css_text: c.to_css_string(),
            }
        }
        P::BackgroundColor => {
            let Some(c) = eval_css_color(value, color_ctx) else {
                return Ok(None);
            };
            current_color_template = compile_current_color_template(value, color_ctx);
            style.paint.background_color = c.to_rgba8();
            AppliedOutcome {
                color: Some(c),
                css_text: c.to_css_string(),
            }
        }
        P::BorderTopColor | P::BorderRightColor | P::BorderBottomColor | P::BorderLeftColor => {
            let Some(c) = eval_css_color(value, color_ctx) else {
                return Ok(None);
            };
            current_color_template = compile_current_color_template(value, color_ctx);
            let rgba = c.to_rgba8();
            match prop {
                P::BorderTopColor => style.paint.border_color.top = rgba,
                P::BorderRightColor => style.paint.border_color.right = rgba,
                P::BorderBottomColor => style.paint.border_color.bottom = rgba,
                P::BorderLeftColor => style.paint.border_color.left = rgba,
                _ => {}
            }
            AppliedOutcome {
                color: Some(c),
                css_text: c.to_css_string(),
            }
        }
        P::OutlineColor => {
            let Some(c) = eval_css_color(value, color_ctx) else {
                return Ok(None);
            };
            current_color_template = compile_current_color_template(value, color_ctx);
            style.paint.outline_color = c.to_rgba8();
            AppliedOutcome {
                color: Some(c),
                css_text: c.to_css_string(),
            }
        }
        P::TextDecorationColor => {
            let Some(c) = eval_css_color(value, color_ctx) else {
                return Ok(None);
            };
            current_color_template = compile_current_color_template(value, color_ctx);
            style.text.text_decoration_color = c.to_rgba8();
            AppliedOutcome {
                color: Some(c),
                css_text: c.to_css_string(),
            }
        }
        P::AccentColor => {
            if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("auto")) {
                style.paint.accent_color = None;
                AppliedOutcome {
                    color: None,
                    css_text: "auto".to_owned(),
                }
            } else if let Some(c) = eval_css_color(value, color_ctx) {
                current_color_template = compile_current_color_template(value, color_ctx);
                style.paint.accent_color = Some(c.to_rgba8());
                AppliedOutcome {
                    color: Some(c),
                    css_text: c.to_css_string(),
                }
            } else {
                return Ok(None);
            }
        }
        P::CaretColor => {
            if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("auto")) {
                style.paint.caret_color = None;
                AppliedOutcome {
                    color: None,
                    css_text: super::resolve_format::format_computed_property_typed(
                        P::Color,
                        style,
                        None,
                    ),
                }
            } else if let Some(c) = eval_css_color(value, color_ctx) {
                current_color_template = compile_current_color_template(value, color_ctx);
                style.paint.caret_color = Some(c.to_rgba8());
                AppliedOutcome {
                    color: Some(c),
                    css_text: c.to_css_string(),
                }
            } else {
                return Ok(None);
            }
        }
        P::Fill | P::Stroke => {
            let clear_paint = |st: &mut ComputedStyle| {
                if prop == P::Fill {
                    st.paint.fill = None;
                } else {
                    st.paint.stroke = None;
                }
            };
            if let CssValue::Ident(s) = value
                && matches!(
                    s.to_ascii_lowercase().as_str(),
                    "none" | "context-fill" | "context-stroke"
                )
            {
                clear_paint(style);
                AppliedOutcome {
                    color: None,
                    css_text: s.to_ascii_lowercase(),
                }
            } else if is_single_string_url_fn(value) {
                clear_paint(style);
                AppliedOutcome {
                    color: None,
                    css_text: serialize_css_value_raw(value),
                }
            } else if let CssValue::List {
                separator: ListSeparator::Space,
                items,
            } = value
                && let [u, fb] = items.as_slice()
                && is_single_string_url_fn(u)
            {
                // 含 `<url>` 绘制服务器时保持 `style.paint.fill/stroke = None` 与 `outcome.color = None`，
                // 让完整计算串走 `computed_text_overrides` 与 `current_color_template`，避免破坏继承与 `forced-colors`。
                clear_paint(style);
                let url_txt = serialize_css_value_raw(u);
                if matches!(fb, CssValue::Ident(s) if s.eq_ignore_ascii_case("none")) {
                    AppliedOutcome {
                        color: None,
                        css_text: format!("{url_txt} none"),
                    }
                } else if let Some(c) = eval_css_color(fb, color_ctx) {
                    let (fallback, has_cc) = CompiledColorSlot::compile(fb, c, color_ctx);
                    if has_cc {
                        current_color_template = Some(CurrentColorTemplate::Compound(
                            CompiledCompoundTemplate::new(CompiledCompoundKind::UrlPaintFallback {
                                url_text: url_txt.clone().into_boxed_str(),
                                fallback,
                            }),
                        ));
                    }
                    AppliedOutcome {
                        color: None,
                        css_text: format!("{url_txt} {}", c.to_css_string()),
                    }
                } else {
                    return Ok(None);
                }
            } else if let Some(c) = eval_css_color(value, color_ctx) {
                current_color_template = compile_current_color_template(value, color_ctx);
                if prop == P::Fill {
                    style.paint.fill = Some(c.to_rgba8());
                } else {
                    style.paint.stroke = Some(c.to_rgba8());
                }
                AppliedOutcome {
                    color: Some(c),
                    css_text: c.to_css_string(),
                }
            } else {
                return Ok(None);
            }
        }
        P::StrokeWidth => {
            let is_calc = matches!(value, CssValue::Calc(_));
            let (lp, txt) = if let Some(q) = eval_css_qty(value, calc_ctx)
                && q.is_number_like()
            {
                if let Some(n) = q.to_number() {
                    if !is_calc && (!n.is_finite() || n < 0.0) {
                        return Ok(None);
                    }
                    let clamped = css_clamp_non_neg_unbounded(n);
                    let px = FixedPx::from_f64_px(clamped);
                    (LengthPercentage::Px(px), format_css_px(clamped))
                } else {
                    let Some(node) = q.to_deferred_node() else {
                        return Ok(None);
                    };
                    let clamped = DeferredMathNode::ClampNonNegative(Box::new(node));
                    let css = clamped.to_css_string();
                    let Some(id) = MathLengthId::try_intern(clamped) else {
                        return Ok(None);
                    };
                    (LengthPercentage::Math(id), css)
                }
            } else {
                let Some(res) = eval_lp(value, calc_ctx, true) else {
                    return Ok(None);
                };
                res
            };
            style.paint.stroke_width = lp;
            AppliedOutcome {
                color: None,
                css_text: txt,
            }
        }

        _ => {
            let Some(out) = apply_typography_and_effects(
                prop,
                value,
                style,
                calc_ctx,
                color_ctx,
                facts,
                inherited,
                env,
                &mut current_color_template,
            )?
            else {
                return Ok(None);
            };
            return Ok(Some(AppliedLonghand {
                color: out.color,
                css_text: out.css_text,
                current_color_template,
            }));
        }
    };
    Ok(Some(AppliedLonghand {
        color: out.color,
        css_text: out.css_text,
        current_color_template,
    }))
}
