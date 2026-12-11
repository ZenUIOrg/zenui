//! `FULL_CASCADE` 共享 CSS 声明文法校验器（供预级联非法字面量过滤与 `@supports` 复用）。
//!
//! 严格区分两类无效声明：
//! - 含 `var()` / `env()` / `attr()` 代换函数的声明在解析期保留合法（仅校验 `var()` 形态），
//!   求值期失败再按 CSS Variables 1 触发 IACVT；
//! - 不含代换函数的静态字面量必须满足属性文法，否则在构表期被静默丢弃（不遮蔽低优先级合法声明），
//!   同时使 `@supports (<prop>: <val>)` 求值为 `false`。

use zenui_css::value::{CssColor, CssValue, ListSeparator, Unit};

use super::calc_eval::{CalcContext, EvalQty, eval_css_qty};
use super::capability_calc::{
    as_ident_lower, is_angle_value, is_finite_number, is_length_percentage, is_length_value,
    is_non_negative_length_percentage, is_non_negative_length_value, is_number_or_percentage,
    is_time_unit, space_items, value_contains_var,
};
use super::capability_images::is_image_value;
use super::color_eval::{ColorEvalCtx, EvaluatedColor, eval_css_color};
use super::facts::SystemColorPalette;
use super::property::StandardProperty;
use super::property_syntax::is_any_transform_fn;
use super::shorthand::{expand_concrete_shorthand, logical_to_physical};
use super::types::{CascadeDirection, ColorRgba, ColorSchemePref};

fn dummy_calc_ctx() -> CalcContext {
    CalcContext {
        root_font_size_px: 16.0,
        elem_font_size_px: 16.0,
        viewport_width_px: 1280.0,
        viewport_height_px: 800.0,
        text_scale: 1.0,
        scale_absolute_lengths: false,
        percent_basis_px: None,
    }
}

fn dummy_color_ctx() -> ColorEvalCtx {
    ColorEvalCtx {
        current_color: EvaluatedColor::from_rgba8(ColorRgba::BLACK),
        system_colors: SystemColorPalette::default(),
        used_color_scheme: ColorSchemePref::Light,
        calc: dummy_calc_ctx(),
    }
}

/// 检查值 AST 中是否包含延迟代换函数（`var()` / `env()` / `attr()`）且不含语法畸形的 `var(...)`。
pub(crate) fn value_has_substitution(value: &CssValue) -> bool {
    if value_contains_var(value) {
        return true;
    }
    match value {
        CssValue::Function { name, args } => {
            if matches!(name.to_ascii_lowercase().as_str(), "env" | "attr") {
                return true;
            }
            args.iter().any(value_has_substitution)
        }
        CssValue::List { items, .. } => items.iter().any(value_has_substitution),
        CssValue::ParenBlock(inner) | CssValue::BracketBlock(inner) => {
            value_has_substitution(inner)
        }
        CssValue::Color(CssColor::Rgb { r, g, b, alpha }) => {
            value_has_substitution(r)
                || value_has_substitution(g)
                || value_has_substitution(b)
                || alpha.as_deref().is_some_and(value_has_substitution)
        }
        CssValue::Color(CssColor::Hsl { h, s, l, alpha }) => {
            value_has_substitution(h)
                || value_has_substitution(s)
                || value_has_substitution(l)
                || alpha.as_deref().is_some_and(value_has_substitution)
        }
        CssValue::Color(CssColor::Oklch { l, c, h, alpha }) => {
            value_has_substitution(l)
                || value_has_substitution(c)
                || value_has_substitution(h)
                || alpha.as_deref().is_some_and(value_has_substitution)
        }
        CssValue::Color(CssColor::ColorMix { left, right, .. }) => {
            value_has_substitution(&left.color)
                || value_has_substitution(&right.color)
                || left.percentage.as_ref().is_some_and(value_has_substitution)
                || right
                    .percentage
                    .as_ref()
                    .is_some_and(value_has_substitution)
        }
        _ => false,
    }
}

fn contains_malformed_var_fn(value: &CssValue) -> bool {
    match value {
        CssValue::Function { name, args } => {
            name.eq_ignore_ascii_case("var") || args.iter().any(contains_malformed_var_fn)
        }
        CssValue::List { items, .. } => items.iter().any(contains_malformed_var_fn),
        CssValue::ParenBlock(inner) | CssValue::BracketBlock(inner) => {
            contains_malformed_var_fn(inner)
        }
        CssValue::Var { fallback, .. } => {
            fallback.as_deref().is_some_and(contains_malformed_var_fn)
        }
        _ => false,
    }
}

/// 校验 `FULL_CASCADE` 下的标准属性声明是否满足 CSS 语法（用于预级联过滤与 `@supports`）。
pub(crate) fn is_valid_full_cascade_decl(prop: StandardProperty, value: &CssValue) -> bool {
    if matches!(value, CssValue::Wide(_)) {
        return true;
    }
    if contains_malformed_var_fn(value) {
        return false;
    }
    if value_has_substitution(value) {
        return true;
    }
    if prop == StandardProperty::All {
        return false;
    }
    if prop.is_shorthand() {
        let Some(expanded) = expand_concrete_shorthand(prop, value, CascadeDirection::Ltr) else {
            return false;
        };
        return expanded
            .iter()
            .all(|(lh, sub)| is_valid_full_cascade_decl(*lh, sub));
    }
    let phys = if prop.is_logical() {
        logical_to_physical(prop, CascadeDirection::Ltr)
    } else {
        prop
    };
    is_valid_physical_longhand(phys, value)
}

fn kw(v: &CssValue, allowed: &[&str]) -> bool {
    as_ident_lower(v).is_some_and(|s| allowed.contains(&s.as_str()))
}

fn is_lp(v: &CssValue, non_negative: bool) -> bool {
    if matches!(v, CssValue::Calc(_)) {
        let ctx = dummy_calc_ctx();
        return eval_css_qty(v, &ctx).is_some_and(|q| q.to_length_percentage().is_some());
    }
    if non_negative {
        is_non_negative_length_percentage(v)
    } else {
        is_length_percentage(v)
    }
}

fn is_len(v: &CssValue, non_negative: bool) -> bool {
    if matches!(v, CssValue::Calc(_)) {
        let ctx = dummy_calc_ctx();
        return eval_css_qty(v, &ctx).is_some_and(|q| q.to_px().is_some());
    }
    if non_negative {
        is_non_negative_length_value(v)
    } else {
        is_length_value(v)
    }
}

fn is_int(v: &CssValue, min_val: Option<i32>) -> bool {
    match v {
        CssValue::Number(n) if n.is_finite() && n.fract() == 0.0 => {
            min_val.is_none_or(|lo| *n >= f64::from(lo))
        }
        CssValue::Calc(_) => {
            let ctx = dummy_calc_ctx();
            eval_css_qty(v, &ctx).is_some_and(|q| q.to_number().is_some())
        }
        _ => false,
    }
}

fn is_non_neg_num(v: &CssValue) -> bool {
    match v {
        CssValue::Number(n) => n.is_finite() && *n >= 0.0,
        CssValue::Calc(_) => {
            let ctx = dummy_calc_ctx();
            eval_css_qty(v, &ctx).is_some_and(|q| q.to_number().is_some())
        }
        _ => false,
    }
}

fn is_num_or_pct_full(v: &CssValue) -> bool {
    if matches!(v, CssValue::Calc(_)) {
        let ctx = dummy_calc_ctx();
        return eval_css_qty(v, &ctx)
            .is_some_and(|q| matches!(q, EvalQty::Number(_) | EvalQty::Percent(_)));
    }
    is_number_or_percentage(v)
}

fn is_angle_full(v: &CssValue) -> bool {
    if matches!(v, CssValue::Calc(_)) {
        let ctx = dummy_calc_ctx();
        return eval_css_qty(v, &ctx).is_some_and(|q| matches!(q, EvalQty::Deg(_)));
    }
    is_angle_value(v)
}

fn is_size_val(v: &CssValue, allow_none: bool) -> bool {
    if kw(v, &["auto", "min-content", "max-content", "fit-content"]) {
        return true;
    }
    if allow_none && kw(v, &["none"]) {
        return true;
    }
    if let CssValue::Function { name, args } = v
        && name.eq_ignore_ascii_case("fit-content")
        && args.len() == 1
        && is_lp(&args[0], true)
    {
        return true;
    }
    is_lp(v, true)
}

fn is_border_width_val(v: &CssValue) -> bool {
    kw(v, &["thin", "medium", "thick"]) || is_len(v, true)
}

fn is_border_style_val(v: &CssValue, allow_auto: bool) -> bool {
    kw(
        v,
        &[
            "none", "hidden", "solid", "dashed", "dotted", "double", "groove", "ridge", "inset",
            "outset",
        ],
    ) || (allow_auto && kw(v, &["auto"]))
}

fn is_color(v: &CssValue) -> bool {
    eval_css_color(v, &dummy_color_ctx()).is_some()
}

fn is_time(v: &CssValue, non_negative: bool) -> bool {
    match v {
        CssValue::Dimension { value, unit } if is_time_unit(unit) => {
            value.is_finite() && (!non_negative || *value >= 0.0)
        }
        CssValue::Calc(_) => {
            let ctx = dummy_calc_ctx();
            eval_css_qty(v, &ctx).is_some_and(|q| matches!(q, EvalQty::Ms(_)))
        }
        _ => false,
    }
}

fn comma_items(v: &CssValue) -> Vec<&CssValue> {
    match v {
        CssValue::List {
            separator: ListSeparator::Comma,
            items,
        } => items.iter().collect(),
        CssValue::Empty => Vec::new(),
        other => vec![other],
    }
}

fn is_align_val(v: &CssValue, allow_auto: bool, allow_space: bool, allow_lr: bool) -> bool {
    let Some(items) = space_items(v) else {
        return false;
    };
    let tail = match items {
        [first, rest @ ..] if kw(first, &["safe", "unsafe", "legacy"]) && !rest.is_empty() => rest,
        slice => slice,
    };
    match tail {
        [single] => {
            kw(
                single,
                &[
                    "normal",
                    "stretch",
                    "center",
                    "start",
                    "end",
                    "self-start",
                    "self-end",
                    "flex-start",
                    "flex-end",
                    "baseline",
                ],
            ) || (allow_auto && kw(single, &["auto"]))
                || (allow_space && kw(single, &["space-between", "space-around", "space-evenly"]))
                || (allow_lr && kw(single, &["left", "right"]))
        }
        [first, second] => kw(first, &["first", "last"]) && kw(second, &["baseline"]),
        _ => false,
    }
}

fn is_valid_shadow_list(v: &CssValue, allow_inset_and_spread: bool) -> bool {
    if kw(v, &["none"]) {
        return true;
    }
    let layers = comma_items(v);
    if layers.is_empty() {
        return false;
    }
    for layer in layers {
        let Some(items) = space_items(layer) else {
            return false;
        };
        let mut len_count = 0usize;
        let mut has_inset = false;
        let mut has_color = false;
        let mut len_ended = false;
        for item in items {
            if allow_inset_and_spread && kw(item, &["inset"]) {
                if has_inset {
                    return false;
                }
                has_inset = true;
                if len_count > 0 {
                    len_ended = true;
                }
            } else if is_len(item, false) {
                if len_ended {
                    return false;
                }
                // 第 3 个长度为 blur-radius，字面量不得为负。
                if len_count == 2 && !is_len(item, true) {
                    return false;
                }
                len_count += 1;
            } else if is_color(item) {
                if has_color {
                    return false;
                }
                has_color = true;
                if len_count > 0 {
                    len_ended = true;
                }
            } else {
                return false;
            }
        }
        let max_lens = if allow_inset_and_spread { 4 } else { 3 };
        if len_count < 2 || len_count > max_lens {
            return false;
        }
    }
    true
}

fn is_valid_filter_list(v: &CssValue) -> bool {
    if kw(v, &["none"]) {
        return true;
    }
    let Some(items) = space_items(v) else {
        return false;
    };
    !items.is_empty()
        && items.iter().all(|item| match item {
            CssValue::Function { name, .. } => matches!(
                name.to_ascii_lowercase().as_str(),
                "blur"
                    | "brightness"
                    | "contrast"
                    | "drop-shadow"
                    | "grayscale"
                    | "hue-rotate"
                    | "invert"
                    | "opacity"
                    | "saturate"
                    | "sepia"
                    | "url"
            ),
            _ => false,
        })
}

fn is_valid_timing_fn(v: &CssValue) -> bool {
    comma_items(v).into_iter().all(|item| {
        kw(
            item,
            &[
                "linear",
                "ease",
                "ease-in",
                "ease-out",
                "ease-in-out",
                "step-start",
                "step-end",
            ],
        ) || matches!(
            item,
            CssValue::Function { name, .. }
                if matches!(
                    name.to_ascii_lowercase().as_str(),
                    "cubic-bezier" | "steps" | "linear"
                )
        )
    })
}

fn is_valid_font_family(v: &CssValue) -> bool {
    let entries = comma_items(v);
    if entries.is_empty() {
        return false;
    }
    entries.into_iter().all(|entry| match entry {
        CssValue::String(_) | CssValue::Ident(_) => true,
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => !items.is_empty() && items.iter().all(|i| matches!(i, CssValue::Ident(_))),
        _ => false,
    })
}

fn is_valid_color_scheme(v: &CssValue) -> bool {
    if kw(v, &["normal"]) {
        return true;
    }
    let Some(items) = space_items(v) else {
        return false;
    };
    if items.is_empty() {
        return false;
    }
    let mut only_count = 0usize;
    let mut scheme_count = 0usize;
    for item in items {
        if kw(item, &["only"]) {
            only_count += 1;
        } else if matches!(item, CssValue::Ident(_)) {
            scheme_count += 1;
        } else {
            return false;
        }
    }
    only_count <= 1 && scheme_count >= 1
}

fn is_valid_physical_longhand(prop: StandardProperty, v: &CssValue) -> bool {
    use StandardProperty as P;
    match prop {
        P::Direction => kw(v, &["ltr", "rtl"]),
        P::ContainerType => kw(v, &["normal", "size", "inline-size"]),
        P::ContainerName => {
            if kw(v, &["none"]) {
                return true;
            }
            space_items(v).is_some_and(|items| {
                !items.is_empty()
                    && items.iter().all(|item| {
                        matches!(item, CssValue::Ident(s) if !matches!(
                            s.to_ascii_lowercase().as_str(),
                            "none" | "and" | "or" | "not" | "default"
                        ))
                    })
            })
        }
        P::PointerEvents => kw(
            v,
            &[
                "auto",
                "none",
                "visiblepainted",
                "visiblefill",
                "visiblestroke",
                "visible",
                "painted",
                "fill",
                "stroke",
                "all",
                "bounding-box",
            ],
        ),
        P::Visibility => kw(v, &["visible", "hidden", "collapse"]),
        P::Position => kw(v, &["static", "relative", "absolute", "fixed", "sticky"]),
        P::Top | P::Right | P::Bottom | P::Left => kw(v, &["auto"]) || is_lp(v, false),
        P::Isolation => kw(v, &["auto", "isolate"]),
        P::ZIndex => kw(v, &["auto"]) || is_int(v, None),
        P::Order => is_int(v, None),
        P::GridColumnStart | P::GridColumnEnd | P::GridRowStart | P::GridRowEnd => {
            if kw(v, &["auto"]) || is_int(v, None) || matches!(v, CssValue::Ident(_)) {
                return true;
            }
            space_items(v).is_some_and(|items| {
                !items.is_empty()
                    && items.len() <= 3
                    && items.iter().all(|i| {
                        kw(i, &["span"]) || is_int(i, None) || matches!(i, CssValue::Ident(_))
                    })
            })
        }
        P::Float => kw(v, &["none", "left", "right", "inline-start", "inline-end"]),
        P::Clear => kw(
            v,
            &[
                "none",
                "left",
                "right",
                "both",
                "inline-start",
                "inline-end",
            ],
        ),
        P::MarginTop | P::MarginRight | P::MarginBottom | P::MarginLeft => {
            kw(v, &["auto"]) || is_lp(v, false)
        }
        P::BoxSizing => kw(v, &["content-box", "border-box"]),
        P::Display => kw(
            v,
            &[
                "block",
                "inline",
                "inline-block",
                "flow-root",
                "flex",
                "inline-flex",
                "grid",
                "inline-grid",
                "contents",
                "none",
                "table",
                "inline-table",
                "table-row",
                "table-cell",
                "table-row-group",
                "table-header-group",
                "table-footer-group",
                "table-column",
                "table-column-group",
                "table-caption",
                "list-item",
                "-webkit-box",
            ],
        ),
        P::FieldSizing => kw(v, &["fixed", "content"]),
        P::AspectRatio => {
            if kw(v, &["auto"]) {
                return true;
            }
            if let CssValue::Ratio {
                numerator,
                denominator,
            } = v
            {
                return numerator.is_finite()
                    && *numerator > 0.0
                    && denominator.is_finite()
                    && *denominator > 0.0;
            }
            let Some(items) = space_items(v) else {
                return false;
            };
            let rest: Vec<&CssValue> = items.iter().filter(|i| !kw(i, &["auto"])).collect();
            match rest.as_slice() {
                [
                    CssValue::Ratio {
                        numerator,
                        denominator,
                    },
                ] => {
                    numerator.is_finite()
                        && *numerator > 0.0
                        && denominator.is_finite()
                        && *denominator > 0.0
                }
                [a] => is_non_neg_num(a),
                [a, CssValue::Delim('/'), b] => is_non_neg_num(a) && is_non_neg_num(b),
                _ => false,
            }
        }
        P::Width | P::Height | P::MinWidth | P::MinHeight => is_size_val(v, false),
        P::MaxWidth | P::MaxHeight => is_size_val(v, true),
        P::FlexGrow | P::FlexShrink => is_non_neg_num(v),
        P::FlexBasis => kw(v, &["content"]) || is_size_val(v, false),
        P::TableLayout => kw(v, &["auto", "fixed"]),
        P::CaptionSide => kw(v, &["top", "bottom"]),
        P::BorderCollapse => kw(v, &["separate", "collapse"]),
        P::BorderSpacing => space_items(v).is_some_and(|items| {
            (1..=2).contains(&items.len()) && items.iter().all(|i| is_len(i, true))
        }),
        P::TransformOrigin => space_items(v).is_some_and(|items| {
            (1..=3).contains(&items.len())
                && items.iter().enumerate().all(|(idx, i)| {
                    if idx == 2 {
                        is_len(i, false)
                    } else {
                        kw(i, &["left", "right", "top", "bottom", "center"]) || is_lp(i, false)
                    }
                })
        }),
        P::Translate => {
            kw(v, &["none"])
                || space_items(v).is_some_and(|items| {
                    (1..=3).contains(&items.len())
                        && items.iter().enumerate().all(|(idx, i)| {
                            if idx == 2 {
                                is_len(i, false)
                            } else {
                                is_lp(i, false)
                            }
                        })
                })
        }
        P::Scale => {
            kw(v, &["none"])
                || space_items(v).is_some_and(|items| {
                    (1..=3).contains(&items.len()) && items.iter().all(is_num_or_pct_full)
                })
        }
        P::Rotate => {
            if kw(v, &["none"]) || is_angle_full(v) {
                return true;
            }
            space_items(v).is_some_and(|items| match items {
                [axis, ang] => kw(axis, &["x", "y", "z"]) && is_angle_full(ang),
                [x, y, z, ang] => {
                    is_finite_number(x)
                        && is_finite_number(y)
                        && is_finite_number(z)
                        && is_angle_full(ang)
                }
                _ => false,
            })
        }
        P::Transform => {
            kw(v, &["none"])
                || space_items(v)
                    .is_some_and(|items| !items.is_empty() && items.iter().all(is_any_transform_fn))
        }
        P::Zoom => {
            kw(v, &["normal"])
                || matches!(v, CssValue::Number(n) if n.is_finite() && *n >= 0.0)
                || matches!(v, CssValue::Percentage(p) if p.is_finite() && *p >= 0.0)
                || matches!(v, CssValue::Calc(_))
        }
        P::AnimationName => {
            let items = comma_items(v);
            !items.is_empty()
                && items
                    .into_iter()
                    .all(|i| matches!(i, CssValue::Ident(_) | CssValue::String(_)))
        }
        P::AnimationDuration | P::TransitionDuration => {
            let items = comma_items(v);
            !items.is_empty() && items.into_iter().all(|i| is_time(i, true))
        }
        P::AnimationDelay | P::TransitionDelay => {
            let items = comma_items(v);
            !items.is_empty() && items.into_iter().all(|i| is_time(i, false))
        }
        P::AnimationTimingFunction | P::TransitionTimingFunction => is_valid_timing_fn(v),
        P::AnimationIterationCount => {
            let items = comma_items(v);
            !items.is_empty()
                && items
                    .into_iter()
                    .all(|i| kw(i, &["infinite"]) || is_non_neg_num(i))
        }
        P::AnimationDirection => {
            let items = comma_items(v);
            !items.is_empty()
                && items
                    .into_iter()
                    .all(|i| kw(i, &["normal", "reverse", "alternate", "alternate-reverse"]))
        }
        P::AnimationFillMode => {
            let items = comma_items(v);
            !items.is_empty()
                && items
                    .into_iter()
                    .all(|i| kw(i, &["none", "forwards", "backwards", "both"]))
        }
        P::AnimationPlayState => {
            let items = comma_items(v);
            !items.is_empty() && items.into_iter().all(|i| kw(i, &["running", "paused"]))
        }
        P::AnimationTimeline => {
            let items = comma_items(v);
            !items.is_empty()
                && items.into_iter().all(|i| {
                    matches!(i, CssValue::Ident(_))
                        || matches!(i, CssValue::Function { name, .. } if matches!(name.to_ascii_lowercase().as_str(), "scroll" | "view"))
                })
        }
        P::AnimationRangeStart | P::AnimationRangeEnd => {
            kw(v, &["normal"])
                || is_lp(v, false)
                || space_items(v).is_some_and(|items| {
                    (1..=2).contains(&items.len())
                        && items.iter().all(|i| {
                            kw(
                                i,
                                &[
                                    "cover",
                                    "contain",
                                    "entry",
                                    "exit",
                                    "entry-crossing",
                                    "exit-crossing",
                                ],
                            ) || is_lp(i, false)
                        })
                })
        }
        P::Cursor => {
            let entries = comma_items(v);
            let Some(last) = entries.last() else {
                return false;
            };
            kw(
                last,
                &[
                    "auto",
                    "default",
                    "none",
                    "context-menu",
                    "help",
                    "pointer",
                    "progress",
                    "wait",
                    "cell",
                    "crosshair",
                    "text",
                    "vertical-text",
                    "alias",
                    "copy",
                    "move",
                    "no-drop",
                    "not-allowed",
                    "grab",
                    "grabbing",
                    "all-scroll",
                    "col-resize",
                    "row-resize",
                    "n-resize",
                    "e-resize",
                    "s-resize",
                    "w-resize",
                    "ne-resize",
                    "nw-resize",
                    "se-resize",
                    "sw-resize",
                    "ew-resize",
                    "ns-resize",
                    "nesw-resize",
                    "nwse-resize",
                    "zoom-in",
                    "zoom-out",
                ],
            )
        }
        P::TouchAction => {
            kw(v, &["auto", "none", "manipulation"])
                || space_items(v).is_some_and(|items| {
                    !items.is_empty()
                        && items.iter().all(|i| {
                            kw(
                                i,
                                &[
                                    "pan-x",
                                    "pan-left",
                                    "pan-right",
                                    "pan-y",
                                    "pan-up",
                                    "pan-down",
                                    "pinch-zoom",
                                ],
                            )
                        })
                })
        }
        P::Resize => kw(
            v,
            &["none", "both", "horizontal", "vertical", "block", "inline"],
        ),
        P::ScrollSnapType => {
            kw(v, &["none"])
                || space_items(v).is_some_and(|items| match items {
                    [axis] => kw(axis, &["x", "y", "block", "inline", "both"]),
                    [axis, strict] => {
                        kw(axis, &["x", "y", "block", "inline", "both"])
                            && kw(strict, &["mandatory", "proximity"])
                    }
                    _ => false,
                })
        }
        P::ScrollSnapAlign => space_items(v).is_some_and(|items| {
            (1..=2).contains(&items.len())
                && items
                    .iter()
                    .all(|i| kw(i, &["none", "start", "end", "center"]))
        }),
        P::ScrollSnapStop => kw(v, &["normal", "always"]),
        P::ScrollMarginTop | P::ScrollMarginRight | P::ScrollMarginBottom | P::ScrollMarginLeft => {
            is_len(v, false)
        }
        P::ScrollPaddingTop
        | P::ScrollPaddingRight
        | P::ScrollPaddingBottom
        | P::ScrollPaddingLeft => kw(v, &["auto"]) || is_lp(v, true),
        P::ScrollbarWidth => kw(v, &["auto", "thin", "none"]),
        P::ScrollbarColor => {
            kw(v, &["auto"])
                || space_items(v).is_some_and(|items| {
                    items.len() == 2 && is_color(&items[0]) && is_color(&items[1])
                })
        }
        P::ScrollbarGutter => {
            kw(v, &["auto"])
                || space_items(v).is_some_and(|items| match items {
                    [a] => kw(a, &["stable"]),
                    [a, b] => {
                        (kw(a, &["stable"]) && kw(b, &["both-edges"]))
                            || (kw(a, &["both-edges"]) && kw(b, &["stable"]))
                    }
                    _ => false,
                })
        }
        P::ListStylePosition => kw(v, &["inside", "outside"]),
        P::ListStyleType => matches!(v, CssValue::Ident(_) | CssValue::String(_)),
        P::ListStyleImage => kw(v, &["none"]) || is_image_value(v),
        P::Appearance => matches!(v, CssValue::Ident(_)),
        P::ColumnCount => kw(v, &["auto"]) || is_int(v, Some(1)),
        P::ColumnWidth | P::ColumnHeight => kw(v, &["auto"]) || is_len(v, true),
        P::ColumnWrap => kw(v, &["auto", "nowrap", "wrap"]),
        P::BreakBefore | P::BreakAfter => kw(
            v,
            &[
                "auto",
                "avoid",
                "all",
                "avoid-page",
                "page",
                "left",
                "right",
                "recto",
                "verso",
                "avoid-column",
                "column",
            ],
        ),
        P::BreakInside => kw(v, &["auto", "avoid", "avoid-page", "avoid-column"]),
        P::GridAutoColumns | P::GridAutoRows | P::GridTemplateColumns | P::GridTemplateRows => {
            if kw(v, &["none", "subgrid", "masonry"]) {
                return true;
            }
            space_items(v).is_some_and(|items| {
                !items.is_empty()
                    && items.iter().all(|i| {
                        kw(i, &["auto", "min-content", "max-content"])
                            || is_lp(i, true)
                            || matches!(i, CssValue::Dimension { unit: Unit::Fr, value } if value.is_finite() && *value >= 0.0)
                            || matches!(i, CssValue::BracketBlock(_))
                            || matches!(
                                i,
                                CssValue::Function { name, .. }
                                    if matches!(name.to_ascii_lowercase().as_str(), "minmax" | "repeat" | "fit-content")
                            )
                    })
            })
        }
        P::GridAutoFlow => space_items(v).is_some_and(|items| match items {
            [a] => kw(a, &["row", "column", "dense"]),
            [a, b] => {
                (kw(a, &["row", "column"]) && kw(b, &["dense"]))
                    || (kw(a, &["dense"]) && kw(b, &["row", "column"]))
            }
            _ => false,
        }),
        P::FlexDirection => kw(v, &["row", "row-reverse", "column", "column-reverse"]),
        P::FlexWrap => kw(v, &["nowrap", "wrap", "wrap-reverse"]),
        P::AlignContent => is_align_val(v, false, true, false),
        P::JustifyContent => is_align_val(v, false, true, true),
        P::AlignItems => is_align_val(v, false, false, false),
        P::JustifyItems => is_align_val(v, false, false, true),
        P::AlignSelf => is_align_val(v, true, false, false),
        P::JustifySelf => is_align_val(v, true, false, true),
        P::ColumnGap | P::RowGap => kw(v, &["normal"]) || is_lp(v, true),
        P::OverflowX | P::OverflowY => kw(v, &["visible", "hidden", "clip", "scroll", "auto"]),
        P::OverscrollBehaviorX | P::OverscrollBehaviorY => kw(v, &["auto", "contain", "none"]),
        P::ScrollBehavior => kw(v, &["auto", "smooth"]),
        P::BorderTopLeftRadius
        | P::BorderTopRightRadius
        | P::BorderBottomRightRadius
        | P::BorderBottomLeftRadius => space_items(v).is_some_and(|items| {
            (1..=2).contains(&items.len()) && items.iter().all(|i| is_lp(i, true))
        }),
        P::BorderTopWidth
        | P::BorderRightWidth
        | P::BorderBottomWidth
        | P::BorderLeftWidth
        | P::OutlineWidth => is_border_width_val(v),
        P::BorderTopStyle | P::BorderRightStyle | P::BorderBottomStyle | P::BorderLeftStyle => {
            is_border_style_val(v, false)
        }
        P::OutlineStyle => is_border_style_val(v, true),
        P::BorderTopColor
        | P::BorderRightColor
        | P::BorderBottomColor
        | P::BorderLeftColor
        | P::BackgroundColor
        | P::Color
        | P::TextDecorationColor => is_color(v),
        P::OutlineColor => kw(v, &["auto", "invert"]) || is_color(v),
        P::BackgroundImage | P::MaskImage => {
            let items = comma_items(v);
            !items.is_empty()
                && items
                    .into_iter()
                    .all(|i| kw(i, &["none"]) || is_image_value(i))
        }
        P::BoxDecorationBreak => kw(v, &["slice", "clone"]),
        P::BackgroundSize | P::MaskSize => {
            let layers = comma_items(v);
            !layers.is_empty()
                && layers.into_iter().all(|layer| {
                    kw(layer, &["auto", "cover", "contain"])
                        || space_items(layer).is_some_and(|items| {
                            (1..=2).contains(&items.len())
                                && items.iter().all(|i| kw(i, &["auto"]) || is_lp(i, true))
                        })
                })
        }
        P::BackgroundAttachment => {
            let items = comma_items(v);
            !items.is_empty()
                && items
                    .into_iter()
                    .all(|i| kw(i, &["scroll", "fixed", "local"]))
        }
        P::BackgroundClip | P::MaskClip => {
            let items = comma_items(v);
            !items.is_empty()
                && items.into_iter().all(|i| {
                    kw(
                        i,
                        &[
                            "border-box",
                            "padding-box",
                            "content-box",
                            "text",
                            "no-clip",
                            "fill-box",
                            "stroke-box",
                            "view-box",
                        ],
                    )
                })
        }
        P::BackgroundOrigin | P::MaskOrigin => {
            let items = comma_items(v);
            !items.is_empty()
                && items.into_iter().all(|i| {
                    kw(
                        i,
                        &[
                            "border-box",
                            "padding-box",
                            "content-box",
                            "fill-box",
                            "stroke-box",
                            "view-box",
                        ],
                    )
                })
        }
        P::BackgroundPositionX | P::BackgroundPositionY => {
            let items = comma_items(v);
            !items.is_empty()
                && items.into_iter().all(|layer| {
                    space_items(layer).is_some_and(|parts| {
                        (1..=2).contains(&parts.len())
                            && parts.iter().all(|i| {
                                kw(
                                    i,
                                    &[
                                        "left", "right", "top", "bottom", "center", "x-start",
                                        "x-end", "y-start", "y-end",
                                    ],
                                ) || is_lp(i, false)
                            })
                    })
                })
        }
        P::BackgroundRepeat | P::MaskRepeat => {
            let items = comma_items(v);
            !items.is_empty()
                && items.into_iter().all(|layer| {
                    space_items(layer).is_some_and(|parts| {
                        (1..=2).contains(&parts.len())
                            && parts.iter().all(|i| {
                                kw(
                                    i,
                                    &[
                                        "repeat",
                                        "no-repeat",
                                        "repeat-x",
                                        "repeat-y",
                                        "round",
                                        "space",
                                    ],
                                )
                            })
                    })
                })
        }
        P::MaskComposite => {
            let items = comma_items(v);
            !items.is_empty()
                && items
                    .into_iter()
                    .all(|i| kw(i, &["add", "subtract", "intersect", "exclude"]))
        }
        P::MaskMode => {
            let items = comma_items(v);
            !items.is_empty()
                && items
                    .into_iter()
                    .all(|i| kw(i, &["alpha", "luminance", "match-source"]))
        }
        P::MaskType => kw(v, &["luminance", "alpha"]),
        P::MaskPosition | P::ObjectPosition => space_items(v).is_some_and(|parts| {
            (1..=4).contains(&parts.len())
                && parts.iter().all(|i| {
                    kw(i, &["left", "right", "top", "bottom", "center"]) || is_lp(i, false)
                })
        }),
        P::ClipPath => {
            kw(
                v,
                &[
                    "none",
                    "margin-box",
                    "border-box",
                    "padding-box",
                    "content-box",
                    "fill-box",
                    "stroke-box",
                    "view-box",
                ],
            ) || matches!(
                v,
                CssValue::Function { .. }
                    | CssValue::List {
                        separator: ListSeparator::Space,
                        ..
                    }
            )
        }
        P::Fill | P::Stroke => {
            kw(v, &["none", "context-fill", "context-stroke"])
                || matches!(v, CssValue::Function { name, .. } if name.eq_ignore_ascii_case("url"))
                || is_color(v)
        }
        P::StrokeWidth => is_non_neg_num(v) || is_lp(v, true),
        P::ObjectFit => kw(v, &["fill", "contain", "cover", "none", "scale-down"]),
        P::ImageRendering => kw(
            v,
            &[
                "auto",
                "smooth",
                "high-quality",
                "crisp-edges",
                "pixelated",
                "-webkit-optimize-contrast",
            ],
        ),
        P::PaddingTop | P::PaddingRight | P::PaddingBottom | P::PaddingLeft => is_lp(v, true),
        P::TextAlign => kw(
            v,
            &[
                "start",
                "end",
                "left",
                "right",
                "center",
                "justify",
                "match-parent",
            ],
        ),
        P::TextIndent => is_lp(v, false),
        P::VerticalAlign => {
            kw(
                v,
                &[
                    "baseline",
                    "sub",
                    "super",
                    "text-top",
                    "text-bottom",
                    "middle",
                    "top",
                    "bottom",
                ],
            ) || is_lp(v, false)
        }
        P::FontFamily => is_valid_font_family(v),
        P::FontFeatureSettings => {
            kw(v, &["normal"])
                || comma_items(v).into_iter().all(|entry| {
                    space_items(entry).is_some_and(|parts| match parts {
                        [CssValue::String(tag)] => tag.len() == 4,
                        [CssValue::String(tag), flag] => {
                            tag.len() == 4 && (kw(flag, &["on", "off"]) || is_int(flag, Some(0)))
                        }
                        _ => false,
                    })
                })
        }
        P::FontVariationSettings => {
            kw(v, &["normal"])
                || comma_items(v).into_iter().all(|entry| {
                    space_items(entry).is_some_and(|parts| match parts {
                        [CssValue::String(tag), num] => tag.len() == 4 && is_finite_number(num),
                        _ => false,
                    })
                })
        }
        P::FontSize => {
            kw(
                v,
                &[
                    "xx-small",
                    "x-small",
                    "small",
                    "medium",
                    "large",
                    "x-large",
                    "xx-large",
                    "xxx-large",
                    "smaller",
                    "larger",
                ],
            ) || is_lp(v, true)
        }
        P::LineHeight => kw(v, &["normal"]) || is_non_neg_num(v) || is_lp(v, true),
        P::FontWeight => {
            kw(v, &["normal", "bold", "bolder", "lighter"])
                || matches!(v, CssValue::Number(n) if n.is_finite() && (1.0..=1000.0).contains(n))
                || matches!(v, CssValue::Calc(_))
        }
        P::LetterSpacing | P::WordSpacing => kw(v, &["normal"]) || is_len(v, false),
        P::TextWrapMode => kw(v, &["wrap", "nowrap"]),
        P::TextWrapStyle => kw(v, &["auto", "balance", "pretty", "stable"]),
        P::OverflowWrap => kw(v, &["normal", "break-word", "anywhere"]),
        P::WordBreak => kw(
            v,
            &[
                "normal",
                "break-all",
                "keep-all",
                "auto-phrase",
                "break-word",
            ],
        ),
        P::TextOverflow => kw(v, &["clip", "ellipsis"]),
        P::Hyphens | P::WebkitHyphens => kw(v, &["none", "manual", "auto"]),
        P::WhiteSpaceCollapse => kw(
            v,
            &[
                "collapse",
                "preserve",
                "preserve-breaks",
                "preserve-spaces",
                "break-spaces",
            ],
        ),
        P::TabSize => is_non_neg_num(v) || is_len(v, true),
        P::TextTransform => kw(
            v,
            &[
                "none",
                "capitalize",
                "uppercase",
                "lowercase",
                "full-width",
                "full-size-kana",
            ],
        ),
        P::TextShadow => is_valid_shadow_list(v, false),
        P::FontStyle => {
            kw(v, &["normal", "italic", "oblique"])
                || space_items(v).is_some_and(|parts| match parts {
                    [a, b] => kw(a, &["oblique"]) && is_angle_full(b),
                    _ => false,
                })
        }
        P::FontStretch => {
            kw(
                v,
                &[
                    "normal",
                    "ultra-condensed",
                    "extra-condensed",
                    "condensed",
                    "semi-condensed",
                    "semi-expanded",
                    "expanded",
                    "extra-expanded",
                    "ultra-expanded",
                ],
            ) || matches!(v, CssValue::Percentage(p) if p.is_finite() && *p >= 0.0)
                || matches!(v, CssValue::Calc(_))
        }
        P::FontVariantNumeric => {
            kw(v, &["normal"])
                || space_items(v).is_some_and(|items| {
                    !items.is_empty()
                        && items.iter().all(|i| {
                            kw(
                                i,
                                &[
                                    "ordinal",
                                    "slashed-zero",
                                    "lining-nums",
                                    "oldstyle-nums",
                                    "proportional-nums",
                                    "tabular-nums",
                                    "diagonal-fractions",
                                    "stacked-fractions",
                                ],
                            )
                        })
                })
        }
        P::TextDecorationLine => {
            kw(v, &["none"])
                || space_items(v).is_some_and(|items| {
                    !items.is_empty()
                        && items
                            .iter()
                            .all(|i| kw(i, &["underline", "overline", "line-through", "blink"]))
                })
        }
        P::TextDecorationStyle => kw(v, &["solid", "double", "dotted", "dashed", "wavy"]),
        P::TextDecorationThickness => kw(v, &["auto", "from-font"]) || is_lp(v, false),
        P::TextUnderlineOffset => kw(v, &["auto"]) || is_lp(v, false),
        P::WebkitFontSmoothing => kw(v, &["auto", "antialiased", "subpixel-antialiased", "none"]),
        P::MozOsxFontSmoothing => kw(v, &["auto", "grayscale"]),
        P::WebkitLineClamp => kw(v, &["none"]) || is_int(v, Some(1)),
        P::WebkitBoxOrient => kw(v, &["horizontal", "vertical", "inline-axis", "block-axis"]),
        P::UserSelect | P::WebkitUserSelect => kw(v, &["auto", "none", "text", "all", "contain"]),
        P::CaretColor | P::AccentColor => kw(v, &["auto"]) || is_color(v),
        P::ColorScheme => is_valid_color_scheme(v),
        P::Opacity => is_num_or_pct_full(v),
        P::BackgroundBlendMode | P::MixBlendMode => {
            let items = comma_items(v);
            !items.is_empty()
                && items.into_iter().all(|i| {
                    kw(
                        i,
                        &[
                            "normal",
                            "multiply",
                            "screen",
                            "overlay",
                            "darken",
                            "lighten",
                            "color-dodge",
                            "color-burn",
                            "hard-light",
                            "soft-light",
                            "difference",
                            "exclusion",
                            "hue",
                            "saturation",
                            "color",
                            "luminosity",
                            "plus-darker",
                            "plus-lighter",
                        ],
                    )
                })
        }
        P::BoxShadow => is_valid_shadow_list(v, true),
        P::OutlineOffset => is_len(v, false),
        P::Filter | P::BackdropFilter | P::WebkitBackdropFilter => is_valid_filter_list(v),
        P::TransitionProperty => {
            let items = comma_items(v);
            !items.is_empty() && items.into_iter().all(|i| matches!(i, CssValue::Ident(_)))
        }
        P::TransitionBehavior => {
            let items = comma_items(v);
            !items.is_empty()
                && items
                    .into_iter()
                    .all(|i| kw(i, &["normal", "allow-discrete"]))
        }
        P::WillChange => {
            kw(v, &["auto"])
                || comma_items(v)
                    .into_iter()
                    .all(|i| matches!(i, CssValue::Ident(_)))
        }
        P::Contain => {
            kw(v, &["none", "strict", "content"])
                || space_items(v).is_some_and(|items| {
                    !items.is_empty()
                        && items
                            .iter()
                            .all(|i| kw(i, &["size", "inline-size", "layout", "style", "paint"]))
                })
        }
        P::Content => {
            if kw(
                v,
                &[
                    "normal",
                    "none",
                    "open-quote",
                    "close-quote",
                    "no-open-quote",
                    "no-close-quote",
                ],
            ) {
                return true;
            }
            space_items(v).is_some_and(|items| {
                !items.is_empty()
                    && items.iter().all(|i| {
                        matches!(
                            i,
                            CssValue::String(_) | CssValue::Delim('/') | CssValue::Function { .. }
                        ) || kw(
                            i,
                            &[
                                "open-quote",
                                "close-quote",
                                "no-open-quote",
                                "no-close-quote",
                            ],
                        )
                    })
            })
        }
        P::ForcedColorAdjust => kw(v, &["auto", "none", "preserve-parent-color"]),
        // 简写与逻辑属性均已在上层分派完，此处显式穷举确保未来新增物理属性时编译器强制要求校验分支。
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
        | P::Transition => false,
    }
}
