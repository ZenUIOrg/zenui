//! `FULL_CASCADE` 复杂属性文法校验辅助（滤镜函数参数、缓动函数参数、`cursor`、阴影、对齐与位置）。

use std::sync::Arc;

use zenui_css::lexer::{CssToken, tokenize};
use zenui_css::value::{CalcExpr, CalcMathArg, CssValue, ListSeparator, Unit};

use super::calc_eval::{EvalQty, css_saturate_i32, eval_css_qty};
use super::capability_calc::{
    calc_contains_percentage, is_angle_unit, is_frequency_unit, is_resolution_unit, is_time_unit,
    space_items,
};
use super::capability_images::{is_full_cascade_image_value, is_url_value};
use super::decl_validate::{
    comma_items, dummy_calc_ctx, is_angle_full, is_color, is_int, is_len, is_lp,
    is_num_or_pct_full, kw,
};
use super::shorthand_bg_font::{is_valid_single_family_entry, normalize_position_strict};

pub(super) fn is_valid_single_shadow(layer: &CssValue, allow_inset_and_spread: bool) -> bool {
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
    (2..=max_lens).contains(&len_count)
}

pub(super) fn is_valid_shadow_list(v: &CssValue, allow_inset_and_spread: bool) -> bool {
    if kw(v, &["none"]) {
        return true;
    }
    let layers = comma_items(v);
    !layers.is_empty()
        && layers
            .into_iter()
            .all(|layer| is_valid_single_shadow(layer, allow_inset_and_spread))
}

fn is_non_neg_num_or_pct_filter(v: &CssValue) -> bool {
    match v {
        CssValue::Number(n) => n.is_finite() && *n >= 0.0,
        CssValue::Percentage(p) => p.is_finite() && *p >= 0.0,
        CssValue::Calc(_) => {
            let ctx = dummy_calc_ctx();
            eval_css_qty(v, &ctx)
                .is_some_and(|q| matches!(q, EvalQty::Number(_) | EvalQty::Percent(_)))
        }
        _ => false,
    }
}

fn is_empty_fn_args(args: &[CssValue]) -> bool {
    args.is_empty() || matches!(args, [CssValue::Empty])
}

pub(super) fn is_valid_filter_list(v: &CssValue) -> bool {
    if kw(v, &["none"]) {
        return true;
    }
    let Some(items) = space_items(v) else {
        return false;
    };
    !items.is_empty()
        && items.iter().all(|item| {
            let CssValue::Function { name, args } = item else {
                return false;
            };
            match name.to_ascii_lowercase().as_str() {
                "blur" => is_empty_fn_args(args) || (args.len() == 1 && is_len(&args[0], true)),
                "brightness" | "contrast" | "grayscale" | "invert" | "opacity" | "saturate"
                | "sepia" => {
                    is_empty_fn_args(args)
                        || (args.len() == 1 && is_non_neg_num_or_pct_filter(&args[0]))
                }
                "hue-rotate" => {
                    is_empty_fn_args(args)
                        || (args.len() == 1
                            && (is_angle_full(&args[0])
                                || matches!(&args[0], CssValue::Number(n) if *n == 0.0)))
                }
                "drop-shadow" => args.len() == 1 && is_valid_single_shadow(&args[0], false),
                "url" => {
                    args.len() == 1 && matches!(&args[0], CssValue::String(_) | CssValue::Ident(_))
                }
                _ => false,
            }
        })
}

/// 判断 `calc()` 表达式是否包含依赖元素/视口/容器的上下文相关单位（纯百分比与绝对单位/角度/时间/分辨率/频率均可在静态上下文独立折叠）。
fn calc_has_context_dependent_unit(expr: &CalcExpr) -> bool {
    match expr {
        CalcExpr::Dimension { unit, .. } => {
            let is_abs_len = matches!(unit, Unit::Px | Unit::Pt)
                || matches!(
                    unit,
                    Unit::Other(u) if matches!(
                        u.to_ascii_lowercase().as_str(),
                        "cm" | "mm" | "q" | "in" | "pc"
                    )
                );
            let is_abs_other = is_angle_unit(unit)
                || is_time_unit(unit)
                || is_resolution_unit(unit)
                || is_frequency_unit(unit);
            !is_abs_len && !is_abs_other
        }
        CalcExpr::Number(_)
        | CalcExpr::Const(_)
        | CalcExpr::Percentage(_)
        | CalcExpr::Var { .. } => false,
        CalcExpr::Neg(inner) => calc_has_context_dependent_unit(inner),
        CalcExpr::Add(a, b) | CalcExpr::Sub(a, b) | CalcExpr::Mul(a, b) | CalcExpr::Div(a, b) => {
            calc_has_context_dependent_unit(a) || calc_has_context_dependent_unit(b)
        }
        CalcExpr::Min(xs) | CalcExpr::Max(xs) => xs.iter().any(calc_has_context_dependent_unit),
        CalcExpr::Clamp(a, b, c) => {
            calc_has_context_dependent_unit(a)
                || calc_has_context_dependent_unit(b)
                || calc_has_context_dependent_unit(c)
        }
        CalcExpr::MathFn { args, .. } => args.iter().any(|arg| match arg {
            CalcMathArg::Expr(e) => calc_has_context_dependent_unit(e),
            CalcMathArg::Keyword(_) => false,
        }),
    }
}

fn eval_timing_number_arg(v: &CssValue) -> Option<f64> {
    match v {
        CssValue::Number(n) if n.is_finite() => Some(*n),
        CssValue::Calc(expr) if !calc_has_context_dependent_unit(expr) => {
            let ctx = dummy_calc_ctx();
            let EvalQty::Number(n) = eval_css_qty(v, &ctx)? else {
                return None;
            };
            Some(n)
        }
        _ => None,
    }
}

fn is_timing_pct_arg(v: &CssValue) -> bool {
    match v {
        CssValue::Percentage(p) => p.is_finite(),
        CssValue::Calc(expr) if !calc_has_context_dependent_unit(expr) => {
            let ctx = dummy_calc_ctx();
            eval_css_qty(v, &ctx).is_some_and(|q| matches!(q, EvalQty::Percent(_)))
        }
        _ => false,
    }
}

fn is_steps_count_arg(v: &CssValue, jump_none: bool) -> bool {
    let min_n = if jump_none { 2 } else { 1 };
    match v {
        CssValue::Number(n) => n.is_finite() && n.fract() == 0.0 && *n >= f64::from(min_n),
        CssValue::Calc(expr) => {
            let ctx = dummy_calc_ctx();
            let Some(n) = eval_css_qty(v, &ctx).and_then(|q| q.to_number()) else {
                return false;
            };
            if !jump_none {
                true
            } else {
                calc_has_context_dependent_unit(expr)
                    || (n.is_infinite() && n.is_sign_positive())
                    || (n.is_finite() && css_saturate_i32(n) >= 2)
            }
        }
        _ => false,
    }
}

pub(crate) fn is_valid_timing_fn(v: &CssValue) -> bool {
    let items = comma_items(v);
    if items.is_empty() {
        return false;
    }
    items.into_iter().all(|item| {
        if kw(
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
        ) {
            return true;
        }
        let CssValue::Function { name, args } = item else {
            return false;
        };
        match name.to_ascii_lowercase().as_str() {
            "cubic-bezier" => {
                if args.len() != 4 {
                    return false;
                }
                let Some(x1) = eval_timing_number_arg(&args[0]) else {
                    return false;
                };
                if eval_timing_number_arg(&args[1]).is_none() {
                    return false;
                }
                let Some(x2) = eval_timing_number_arg(&args[2]) else {
                    return false;
                };
                if eval_timing_number_arg(&args[3]).is_none() {
                    return false;
                }
                // `x1`/`x2` 仅允许 `[0, 1]` 或 `NaN`（计算值钳制为 0）；越界常数与 `±infinity` 均拒绝。
                let x1_ok = x1.is_nan() || (0.0..=1.0).contains(&x1);
                let x2_ok = x2.is_nan() || (0.0..=1.0).contains(&x2);
                x1_ok && x2_ok
            }
            "steps" => match args.as_slice() {
                [count] => is_steps_count_arg(count, false),
                [count, jump] => {
                    let valid_jump = kw(
                        jump,
                        &[
                            "jump-start",
                            "jump-end",
                            "jump-none",
                            "jump-both",
                            "start",
                            "end",
                        ],
                    );
                    valid_jump && is_steps_count_arg(count, kw(jump, &["jump-none"]))
                }
                _ => false,
            },
            "linear" => {
                args.len() >= 2
                    && args.iter().all(|stop| {
                        let Some(parts) = space_items(stop) else {
                            return false;
                        };
                        match parts {
                            [val] => eval_timing_number_arg(val).is_some(),
                            [a, b] => {
                                (eval_timing_number_arg(a).is_some() && is_timing_pct_arg(b))
                                    || (is_timing_pct_arg(a) && eval_timing_number_arg(b).is_some())
                            }
                            [a, b, c] => {
                                (eval_timing_number_arg(a).is_some()
                                    && is_timing_pct_arg(b)
                                    && is_timing_pct_arg(c))
                                    || (is_timing_pct_arg(a)
                                        && is_timing_pct_arg(b)
                                        && eval_timing_number_arg(c).is_some())
                            }
                            _ => false,
                        }
                    })
            }
            _ => false,
        }
    })
}

pub(crate) fn is_valid_cursor(v: &CssValue) -> bool {
    let entries = comma_items(v);
    let Some((last, prefix)) = entries.split_last() else {
        return false;
    };
    let valid_last = kw(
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
    );
    if !valid_last {
        return false;
    }
    prefix.iter().all(|entry| {
        let Some(parts) = space_items(entry) else {
            return false;
        };
        let is_cursor_url = |u: &CssValue| {
            matches!(
                u,
                CssValue::Function { name, args }
                    if name.eq_ignore_ascii_case("url") && !is_empty_fn_args(args)
            ) || super::capability_images::is_valid_cursor_image_set(u)
        };
        let is_hotspot = |h: &CssValue| {
            matches!(h, CssValue::Number(n) if n.is_finite())
                || matches!(
                    h,
                    CssValue::Calc(e)
                        if !calc_contains_percentage(e)
                            && eval_css_qty(h, &dummy_calc_ctx())
                                .is_some_and(|q| q.to_number().is_some())
                )
        };
        match parts {
            [u] => is_cursor_url(u),
            [u, x, y] => is_cursor_url(u) && is_hotspot(x) && is_hotspot(y),
            _ => false,
        }
    })
}

pub(super) fn is_valid_font_family(v: &CssValue) -> bool {
    let entries = comma_items(v);
    !entries.is_empty() && entries.into_iter().all(is_valid_single_family_entry)
}

/// 校验原始声明文本中所有 `steps(...)` 首参字面数字均为严格 `<integer>`（拒绝 `steps(1.0)`，允许 `steps(calc(1.5 + 0.5))`）。
pub(crate) fn steps_args_have_strict_ints(raw: &str) -> bool {
    let Ok(tokens) = tokenize(raw) else {
        return true;
    };
    let mut i = 0usize;
    while i < tokens.len() {
        if let CssToken::Function(name) = &tokens[i].token
            && name.eq_ignore_ascii_case("steps")
        {
            let mut depth = 1usize;
            i += 1;
            let mut in_first_arg = true;
            while i < tokens.len() && depth > 0 {
                match &tokens[i].token {
                    CssToken::Function(_) | CssToken::LeftParen => depth += 1,
                    CssToken::RightParen => depth -= 1,
                    CssToken::Comma if depth == 1 => in_first_arg = false,
                    CssToken::Number { is_int: false, .. } if depth == 1 && in_first_arg => {
                        return false;
                    }
                    _ => {}
                }
                i += 1;
            }
            continue;
        }
        i += 1;
    }
    true
}

/// 校验顶层（非括号内）数字字面量均为严格 `<integer>`；当 `allow_zero_float` 为真时允许 `0.0`（用于 `columns: 0.0` 长度零值）。
pub(crate) fn top_level_non_zero_numbers_are_ints(raw: &str, allow_zero_float: bool) -> bool {
    let Ok(tokens) = tokenize(raw) else {
        return false;
    };
    let mut depth = 0usize;
    for tok in &tokens {
        match &tok.token {
            CssToken::Function(_) | CssToken::LeftParen | CssToken::LeftBracket => depth += 1,
            CssToken::RightParen | CssToken::RightBracket => depth = depth.saturating_sub(1),
            CssToken::Number {
                value,
                is_int: false,
                ..
            } if depth == 0 && !(allow_zero_float && *value == 0.0) => {
                return false;
            }
            _ => {}
        }
    }
    true
}

/// 单一真源 `color-scheme` 解析器（CSS Color Adjust 1：`normal` 仅允许独项，`only` 仅允许首项或末项且至少含一个配色方案标识）。
pub(crate) fn eval_color_scheme(value: &CssValue) -> Option<Option<Arc<str>>> {
    if matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("normal")) {
        return Some(None);
    }
    let items = space_items(value)?;
    if items.is_empty() {
        return None;
    }
    let mut seen_only = false;
    let mut seen_scheme = false;
    let mut out = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        let CssValue::Ident(s) = item else {
            return None;
        };
        let lower = s.to_ascii_lowercase();
        match lower.as_str() {
            "normal" | "default" | "initial" | "inherit" | "unset" | "revert" | "revert-layer" => {
                return None;
            }
            "only" => {
                if seen_only || (idx != 0 && idx + 1 != items.len()) {
                    return None;
                }
                seen_only = true;
            }
            "light" | "dark" => {
                seen_scheme = true;
                out.push(lower);
            }
            _ => {
                seen_scheme = true;
                out.push(s.clone());
            }
        }
    }
    if !seen_scheme {
        return None;
    }
    if seen_only {
        out.push("only".to_owned());
    }
    Some(Some(Arc::from(out.join(" ").as_str())))
}

pub(super) fn is_valid_color_scheme(v: &CssValue) -> bool {
    eval_color_scheme(v).is_some()
}

/// 校验 `<custom-ident>`（拒绝 CSS 全局关键字、`default` 及属性特定保留字）。
pub(super) fn is_valid_custom_ident_excluding(v: &CssValue, extra_forbidden: &[&str]) -> bool {
    let CssValue::Ident(s) = v else {
        return false;
    };
    let lower = s.to_ascii_lowercase();
    !matches!(
        lower.as_str(),
        "initial" | "inherit" | "unset" | "revert" | "revert-layer" | "default"
    ) && !extra_forbidden.contains(&lower.as_str())
}

fn is_grid_line_int(v: &CssValue, require_positive: bool) -> bool {
    match v {
        CssValue::Number(n) => {
            n.is_finite()
                && n.fract() == 0.0
                && if require_positive {
                    *n >= 1.0
                } else {
                    *n != 0.0
                }
        }
        CssValue::Calc(expr) => {
            let ctx = dummy_calc_ctx();
            let Some(n) = eval_css_qty(v, &ctx).and_then(|q| q.to_number()) else {
                return false;
            };
            if require_positive {
                true
            } else {
                calc_has_context_dependent_unit(expr)
                    || n.is_infinite()
                    || (n.is_finite() && css_saturate_i32(n) != 0)
            }
        }
        _ => false,
    }
}

fn is_grid_line_ident(v: &CssValue) -> bool {
    is_valid_custom_ident_excluding(v, &["auto", "span"])
}

/// CSS Grid 2 `<grid-line>` 精确文法校验（`auto | <custom-ident> | [non-zero <int> && <custom-ident>?] | [span && (<int >= 1> || <custom-ident>)]`）。
pub(super) fn is_valid_grid_line(v: &CssValue, raw_value: Option<&str>) -> bool {
    if let Some(raw) = raw_value
        && !top_level_non_zero_numbers_are_ints(raw, false)
    {
        return false;
    }
    let Some(items) = space_items(v) else {
        return false;
    };
    match items {
        [a] => kw(a, &["auto"]) || is_grid_line_ident(a) || is_grid_line_int(a, false),
        [a, b] => {
            (is_grid_line_int(a, false) && is_grid_line_ident(b))
                || (is_grid_line_ident(a) && is_grid_line_int(b, false))
                || (kw(a, &["span"]) && (is_grid_line_int(b, true) || is_grid_line_ident(b)))
                || ((is_grid_line_int(a, true) || is_grid_line_ident(a)) && kw(b, &["span"]))
        }
        [a, b, c] => {
            let pair_ok = |x: &CssValue, y: &CssValue| {
                (is_grid_line_int(x, true) && is_grid_line_ident(y))
                    || (is_grid_line_ident(x) && is_grid_line_int(y, true))
            };
            (kw(a, &["span"]) && pair_ok(b, c)) || (pair_ok(a, b) && kw(c, &["span"]))
        }
        _ => false,
    }
}

fn is_valid_line_names_block(v: &CssValue) -> bool {
    let CssValue::BracketBlock(inner) = v else {
        return false;
    };
    if matches!(inner.as_ref(), CssValue::Empty) {
        return true;
    }
    space_items(inner)
        .is_some_and(|items| !items.is_empty() && items.iter().all(is_grid_line_ident))
}

fn is_inflexible_breadth(v: &CssValue) -> bool {
    kw(v, &["auto", "min-content", "max-content"]) || is_lp(v, true)
}

fn is_track_breadth(v: &CssValue) -> bool {
    is_inflexible_breadth(v)
        || matches!(
            v,
            CssValue::Dimension {
                unit: Unit::Fr,
                value
            } if value.is_finite() && *value >= 0.0
        )
}

fn is_track_size(v: &CssValue) -> bool {
    if is_track_breadth(v) {
        return true;
    }
    let CssValue::Function { name, args } = v else {
        return false;
    };
    match name.to_ascii_lowercase().as_str() {
        "minmax" => {
            args.len() == 2 && is_inflexible_breadth(&args[0]) && is_track_breadth(&args[1])
        }
        "fit-content" => args.len() == 1 && is_lp(&args[0], true),
        _ => false,
    }
}

fn is_fixed_breadth(v: &CssValue) -> bool {
    is_lp(v, true)
}

fn is_fixed_size(v: &CssValue) -> bool {
    if is_fixed_breadth(v) {
        return true;
    }
    let CssValue::Function { name, args } = v else {
        return false;
    };
    name.eq_ignore_ascii_case("minmax")
        && args.len() == 2
        && ((is_fixed_breadth(&args[0]) && is_track_breadth(&args[1]))
            || (is_inflexible_breadth(&args[0]) && is_fixed_breadth(&args[1])))
}

/// 校验原始声明文本中所有 `repeat(...)` 首参字面数字均为严格 `<integer>`（拒绝 `repeat(1.0, 1fr)`）。
fn repeat_counts_have_strict_ints(raw: &str) -> bool {
    let Ok(tokens) = tokenize(raw) else {
        return true;
    };
    let mut i = 0usize;
    while i < tokens.len() {
        if let CssToken::Function(name) = &tokens[i].token
            && name.eq_ignore_ascii_case("repeat")
        {
            let mut j = i + 1;
            while j < tokens.len() && matches!(tokens[j].token, CssToken::Whitespace) {
                j += 1;
            }
            if let Some(tok) = tokens.get(j)
                && matches!(tok.token, CssToken::Number { is_int: false, .. })
            {
                return false;
            }
        }
        i += 1;
    }
    true
}

fn classify_repeat_fn(v: &CssValue) -> Option<(bool, bool)> {
    let CssValue::Function { name, args } = v else {
        return None;
    };
    if !name.eq_ignore_ascii_case("repeat") || args.len() != 2 {
        return None;
    }
    let is_auto = kw(&args[0], &["auto-fill", "auto-fit"]);
    if !is_auto && !is_int(&args[0], Some(1), None) {
        return None;
    }
    let items = space_items(&args[1])?;
    let mut track_count = 0usize;
    let mut all_fixed = true;
    let mut prev_bracket = false;
    for item in items {
        if is_valid_line_names_block(item) {
            if prev_bracket {
                return None;
            }
            prev_bracket = true;
        } else if is_track_size(item) {
            if !is_fixed_size(item) {
                all_fixed = false;
            }
            track_count += 1;
            prev_bracket = false;
        } else {
            return None;
        }
    }
    if track_count == 0 || (is_auto && !all_fixed) {
        return None;
    }
    Some((is_auto, all_fixed))
}

/// 校验网格轨道列表：区分 `grid-template-*`（支持 `none`/`subgrid`/`repeat()`/`[line-names]`，
/// 并强制 CSS Grid 2 的 `auto-repeat` 固定尺寸与唯一性约束）与 `grid-auto-*`（仅 `<track-size>+`）。
pub(super) fn is_valid_grid_tracks(
    v: &CssValue,
    is_template: bool,
    raw_value: Option<&str>,
) -> bool {
    if !is_template {
        return space_items(v)
            .is_some_and(|items| !items.is_empty() && items.iter().all(is_track_size));
    }
    if let Some(raw) = raw_value
        && !repeat_counts_have_strict_ints(raw)
    {
        return false;
    }
    if kw(v, &["none", "subgrid", "masonry"]) {
        return true;
    }
    let Some(items) = space_items(v) else {
        return false;
    };
    if items.is_empty() {
        return false;
    }
    if kw(&items[0], &["subgrid"]) {
        return items[1..].iter().all(|item| {
            is_valid_line_names_block(item)
                || matches!(
                    item,
                    CssValue::Function { name, args }
                        if name.eq_ignore_ascii_case("repeat")
                            && args.len() == 2
                            && (kw(&args[0], &["auto-fill"]) || is_int(&args[0], Some(1), None))
                            && space_items(&args[1]).is_some_and(|sub| {
                                !sub.is_empty() && sub.iter().all(is_valid_line_names_block)
                            })
                )
        });
    }
    let mut track_or_repeat = 0usize;
    let mut auto_repeat_count = 0usize;
    let mut all_tracks_fixed = true;
    let mut prev_bracket = false;
    for item in items {
        if is_valid_line_names_block(item) {
            if prev_bracket {
                return false;
            }
            prev_bracket = true;
        } else if let Some((is_auto, fixed)) = classify_repeat_fn(item) {
            if is_auto {
                auto_repeat_count += 1;
            }
            if !fixed {
                all_tracks_fixed = false;
            }
            track_or_repeat += 1;
            prev_bracket = false;
        } else if is_track_size(item) {
            if !is_fixed_size(item) {
                all_tracks_fixed = false;
            }
            track_or_repeat += 1;
            prev_bracket = false;
        } else {
            return false;
        }
    }
    track_or_repeat >= 1 && auto_repeat_count <= 1 && (auto_repeat_count == 0 || all_tracks_fixed)
}

fn is_shape_radius(v: &CssValue) -> bool {
    kw(v, &["closest-side", "farthest-side"]) || is_lp(v, true)
}

fn is_valid_shape_round_radius(items: &[CssValue]) -> bool {
    if items.is_empty() {
        return false;
    }
    if let Some(slash) = items.iter().position(|t| matches!(t, CssValue::Delim('/'))) {
        let lhs = &items[..slash];
        let rhs = &items[slash + 1..];
        (1..=4).contains(&lhs.len())
            && (1..=4).contains(&rhs.len())
            && lhs.iter().all(|v| is_lp(v, true))
            && rhs.iter().all(|v| is_lp(v, true))
    } else {
        (1..=4).contains(&items.len()) && items.iter().all(|v| is_lp(v, true))
    }
}

fn split_shape_round(items: &[CssValue]) -> Option<(&[CssValue], Option<&[CssValue]>)> {
    if let Some(idx) = items.iter().position(|t| kw(t, &["round"])) {
        let after = &items[idx + 1..];
        if after.is_empty() || after.iter().any(|t| kw(t, &["round"])) {
            return None;
        }
        Some((&items[..idx], Some(after)))
    } else {
        Some((items, None))
    }
}

fn is_basic_shape_fn(v: &CssValue) -> bool {
    let CssValue::Function { name, args } = v else {
        return false;
    };
    match name.to_ascii_lowercase().as_str() {
        "circle" | "ellipse" => {
            if is_empty_fn_args(args) {
                return true;
            }
            if args.len() != 1 {
                return false;
            }
            let Some(parts) = space_items(&args[0]) else {
                return false;
            };
            let is_ellipse = name.eq_ignore_ascii_case("ellipse");
            let at_idx = parts.iter().position(|t| kw(t, &["at"]));
            let (radii, pos) = match at_idx {
                Some(idx) => (&parts[..idx], Some(&parts[idx + 1..])),
                None => (parts, None),
            };
            if let Some(pos_items) = pos
                && (pos_items.is_empty() || normalize_position_strict(pos_items).is_none())
            {
                return false;
            }
            if is_ellipse {
                (radii.is_empty() || (radii.len() == 2 && radii.iter().all(is_shape_radius)))
                    && (!radii.is_empty() || pos.is_some())
            } else {
                (radii.is_empty() || (radii.len() == 1 && is_shape_radius(&radii[0])))
                    && (!radii.is_empty() || pos.is_some())
            }
        }
        "inset" | "xywh" | "rect" => {
            if args.len() != 1 || is_empty_fn_args(args) {
                return false;
            }
            let Some(parts) = space_items(&args[0]) else {
                return false;
            };
            let Some((head, round_part)) = split_shape_round(parts) else {
                return false;
            };
            if let Some(r) = round_part
                && !is_valid_shape_round_radius(r)
            {
                return false;
            }
            match name.to_ascii_lowercase().as_str() {
                "inset" => (1..=4).contains(&head.len()) && head.iter().all(|t| is_lp(t, false)),
                "xywh" => {
                    head.len() == 4
                        && is_lp(&head[0], false)
                        && is_lp(&head[1], false)
                        && is_lp(&head[2], true)
                        && is_lp(&head[3], true)
                }
                "rect" => {
                    head.len() == 4 && head.iter().all(|t| kw(t, &["auto"]) || is_lp(t, false))
                }
                _ => false,
            }
        }
        "polygon" => {
            if is_empty_fn_args(args) {
                return false;
            }
            let pts = if args.len() >= 2 && kw(&args[0], &["nonzero", "evenodd"]) {
                &args[1..]
            } else {
                args.as_slice()
            };
            !pts.is_empty()
                && pts.iter().all(|p| {
                    space_items(p).is_some_and(|xy| {
                        xy.len() == 2 && is_lp(&xy[0], false) && is_lp(&xy[1], false)
                    })
                })
        }
        "path" => match args.as_slice() {
            [CssValue::String(d)] => is_valid_svg_path_data(d),
            [rule, CssValue::String(d)] => {
                kw(rule, &["nonzero", "evenodd"]) && is_valid_svg_path_data(d)
            }
            _ => false,
        },
        "shape" => {
            if args.len() < 2 {
                return false;
            }
            let Some(first) = space_items(&args[0]) else {
                return false;
            };
            let rest = if first
                .first()
                .is_some_and(|t| kw(t, &["nonzero", "evenodd"]))
            {
                &first[1..]
            } else {
                first
            };
            if rest.len() < 2 || !kw(&rest[0], &["from"]) {
                return false;
            }
            if normalize_position_strict(&rest[1..]).is_none() {
                return false;
            }
            args[1..]
                .iter()
                .all(|cmd| space_items(cmd).is_some_and(is_valid_shape_command))
        }
        _ => false,
    }
}

/// SVG 2 路径数据精确语法校验（要求以 `M`/`m` 起始、参数个数/弧标志位 `0`/`1` 与逗号分隔合规）。
fn is_valid_svg_path_data(d: &str) -> bool {
    let bytes = d.as_bytes();
    let len = bytes.len();
    let mut pos = 0usize;

    let skip_wsp = |p: &mut usize| {
        while *p < len && matches!(bytes[*p], b' ' | b'\t' | b'\n' | b'\r' | b'\x0C') {
            *p += 1;
        }
    };
    let skip_comma_wsp = |p: &mut usize| -> bool {
        skip_wsp(p);
        if *p < len && bytes[*p] == b',' {
            *p += 1;
            skip_wsp(p);
            true
        } else {
            false
        }
    };
    let read_flag = |p: &mut usize| -> bool {
        if *p < len && matches!(bytes[*p], b'0' | b'1') {
            *p += 1;
            true
        } else {
            false
        }
    };
    let read_number = |p: &mut usize| -> bool {
        let start = *p;
        if *p < len && matches!(bytes[*p], b'+' | b'-') {
            *p += 1;
        }
        let mut digits = 0usize;
        while *p < len && bytes[*p].is_ascii_digit() {
            *p += 1;
            digits += 1;
        }
        if *p < len && bytes[*p] == b'.' {
            *p += 1;
            while *p < len && bytes[*p].is_ascii_digit() {
                *p += 1;
                digits += 1;
            }
        }
        if digits == 0 {
            *p = start;
            return false;
        }
        if *p < len && matches!(bytes[*p], b'e' | b'E') {
            let exp_pos = *p;
            *p += 1;
            if *p < len && matches!(bytes[*p], b'+' | b'-') {
                *p += 1;
            }
            let mut exp_digits = 0usize;
            while *p < len && bytes[*p].is_ascii_digit() {
                *p += 1;
                exp_digits += 1;
            }
            if exp_digits == 0 {
                *p = exp_pos;
                return false;
            }
        }
        d[start..*p].parse::<f64>().is_ok_and(|n| n.is_finite())
    };
    let is_cmd = |b: u8| {
        matches!(
            b,
            b'M' | b'm'
                | b'L'
                | b'l'
                | b'H'
                | b'h'
                | b'V'
                | b'v'
                | b'C'
                | b'c'
                | b'S'
                | b's'
                | b'Q'
                | b'q'
                | b'T'
                | b't'
                | b'A'
                | b'a'
                | b'Z'
                | b'z'
        )
    };

    skip_wsp(&mut pos);
    if pos >= len || !matches!(bytes[pos], b'M' | b'm') {
        return false;
    }
    while pos < len {
        let cmd = bytes[pos];
        if !is_cmd(cmd) {
            return false;
        }
        pos += 1;
        skip_wsp(&mut pos);
        let arity = match cmd {
            b'Z' | b'z' => 0usize,
            b'H' | b'h' | b'V' | b'v' => 1,
            b'M' | b'm' | b'L' | b'l' | b'T' | b't' => 2,
            b'S' | b's' | b'Q' | b'q' => 4,
            b'C' | b'c' => 6,
            b'A' | b'a' => 7,
            _ => return false,
        };
        if arity == 0 {
            continue;
        }
        let mut groups = 0usize;
        loop {
            if groups > 0 {
                let had_comma = skip_comma_wsp(&mut pos);
                if pos >= len || is_cmd(bytes[pos]) {
                    break;
                }
                if had_comma && pos < len && bytes[pos] == b',' {
                    return false;
                }
            }
            for arg_idx in 0..arity {
                if arg_idx > 0 {
                    let had_comma = skip_comma_wsp(&mut pos);
                    if had_comma && (pos >= len || bytes[pos] == b',') {
                        return false;
                    }
                }
                let ok = if arity == 7 && (arg_idx == 3 || arg_idx == 4) {
                    read_flag(&mut pos)
                } else {
                    read_number(&mut pos)
                };
                if !ok {
                    return false;
                }
            }
            groups += 1;
            if pos >= len {
                break;
            }
        }
        if groups == 0 {
            return false;
        }
    }
    true
}

fn parse_shape_by_to_target(slice: &[CssValue]) -> Option<(bool, usize)> {
    let first = slice.first()?;
    if kw(first, &["by"]) {
        if slice.len() >= 3 && is_lp(&slice[1], false) && is_lp(&slice[2], false) {
            return Some((false, 3));
        }
        return None;
    }
    if kw(first, &["to"]) {
        let stop = slice[1..]
            .iter()
            .position(|v| kw(v, &["with", "of"]))
            .unwrap_or(slice.len() - 1);
        let max_len = stop.min(4);
        for len in (1..=max_len).rev() {
            if normalize_position_strict(&slice[1..1 + len]).is_some() {
                return Some((true, 1 + len));
            }
        }
    }
    None
}

fn is_shape_control_point(cp: &[CssValue], is_to: bool) -> bool {
    if cp.is_empty() {
        return false;
    }
    let (coord, has_from) = if cp.len() >= 2 && kw(&cp[cp.len() - 2], &["from"]) {
        if !kw(&cp[cp.len() - 1], &["start", "end", "origin"]) {
            return false;
        }
        (&cp[..cp.len() - 2], true)
    } else {
        (cp, false)
    };
    if coord.len() == 2 && is_lp(&coord[0], false) && is_lp(&coord[1], false) {
        return true;
    }
    is_to && !has_from && normalize_position_strict(coord).is_some()
}

/// CSS Shapes 1 `shape()` 单条命令精确校验（`move`/`line`/`hline`/`vline`/`curve`/`smooth`/`arc`/`close`）。
fn is_valid_shape_command(parts: &[CssValue]) -> bool {
    let Some(CssValue::Ident(cmd)) = parts.first() else {
        return false;
    };
    let lower = cmd.to_ascii_lowercase();
    match lower.as_str() {
        "close" => parts.len() == 1,
        "move" | "line" => {
            parse_shape_by_to_target(&parts[1..]).is_some_and(|(_, used)| 1 + used == parts.len())
        }
        "hline" | "vline" => {
            if parts.len() != 3 {
                return false;
            }
            if kw(&parts[1], &["by"]) {
                is_lp(&parts[2], false)
            } else if kw(&parts[1], &["to"]) {
                let axis_kws: &[&str] = if lower == "hline" {
                    &["left", "right", "center", "x-start", "x-end"]
                } else {
                    &["top", "bottom", "center", "y-start", "y-end"]
                };
                is_lp(&parts[2], false) || kw(&parts[2], axis_kws)
            } else {
                false
            }
        }
        "curve" => {
            let Some((is_to, used)) = parse_shape_by_to_target(&parts[1..]) else {
                return false;
            };
            let rest = &parts[1 + used..];
            if rest.len() < 2 || !kw(&rest[0], &["with"]) {
                return false;
            }
            let cps = &rest[1..];
            let slash_positions: Vec<usize> = cps
                .iter()
                .enumerate()
                .filter_map(|(i, v)| matches!(v, CssValue::Delim('/')).then_some(i))
                .collect();
            match slash_positions.as_slice() {
                [] => is_shape_control_point(cps, is_to),
                [slash] => {
                    is_shape_control_point(&cps[..*slash], is_to)
                        && is_shape_control_point(&cps[*slash + 1..], is_to)
                }
                _ => false,
            }
        }
        "smooth" => {
            let Some((is_to, used)) = parse_shape_by_to_target(&parts[1..]) else {
                return false;
            };
            let rest = &parts[1 + used..];
            if rest.is_empty() {
                return true;
            }
            rest.len() >= 2 && kw(&rest[0], &["with"]) && is_shape_control_point(&rest[1..], is_to)
        }
        "arc" => {
            let Some((_, used)) = parse_shape_by_to_target(&parts[1..]) else {
                return false;
            };
            let rest = &parts[1 + used..];
            if rest.len() < 2 || !kw(&rest[0], &["of"]) {
                return false;
            }
            let mut idx = 1usize;
            let mut radii = 0usize;
            while idx < rest.len() && radii < 2 && is_lp(&rest[idx], false) {
                idx += 1;
                radii += 1;
            }
            if radii == 0 {
                return false;
            }
            let mut seen_sweep = false;
            let mut seen_size = false;
            let mut seen_rotate = false;
            while idx < rest.len() {
                if kw(&rest[idx], &["cw", "ccw"]) {
                    if seen_sweep {
                        return false;
                    }
                    seen_sweep = true;
                    idx += 1;
                } else if kw(&rest[idx], &["large", "small"]) {
                    if seen_size {
                        return false;
                    }
                    seen_size = true;
                    idx += 1;
                } else if kw(&rest[idx], &["rotate"]) {
                    if seen_rotate || idx + 1 >= rest.len() || !is_angle_full(&rest[idx + 1]) {
                        return false;
                    }
                    seen_rotate = true;
                    idx += 2;
                } else {
                    return false;
                }
            }
            true
        }
        _ => false,
    }
}

/// CSS Masking 1 `clip-path`: `none | <url> | [<basic-shape> || <geometry-box>]`（每类至多一项）。
pub(super) fn is_valid_clip_path(v: &CssValue) -> bool {
    if kw(v, &["none"]) || is_url_value(v) {
        return true;
    }
    let Some(items) = space_items(v) else {
        return false;
    };
    if items.is_empty() || items.len() > 2 {
        return false;
    }
    let mut saw_shape = false;
    let mut saw_box = false;
    for item in items {
        if is_basic_shape_fn(item) {
            if saw_shape {
                return false;
            }
            saw_shape = true;
        } else if kw(
            item,
            &[
                "margin-box",
                "border-box",
                "padding-box",
                "content-box",
                "fill-box",
                "stroke-box",
                "view-box",
            ],
        ) {
            if saw_box {
                return false;
            }
            saw_box = true;
        } else {
            return false;
        }
    }
    saw_shape || saw_box
}

fn is_valid_content_attr_fn(v: &CssValue) -> bool {
    let CssValue::Function { name, args } = v else {
        return false;
    };
    if !name.eq_ignore_ascii_case("attr") || args.is_empty() || args.len() > 2 {
        return false;
    }
    let first_ok = match &args[0] {
        CssValue::Ident(_) => true,
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => matches!(
            items.as_slice(),
            [CssValue::Ident(_), CssValue::Ident(ty)] if ty.eq_ignore_ascii_case("string")
        ),
        _ => false,
    };
    let second_ok = args
        .get(1)
        .is_none_or(|fb| matches!(fb, CssValue::String(_) | CssValue::Empty));
    first_ok && second_ok
}

fn is_valid_counter_fn(v: &CssValue) -> bool {
    let CssValue::Function { name, args } = v else {
        return false;
    };
    match name.to_ascii_lowercase().as_str() {
        "counter" => match args.as_slice() {
            [ident] => is_valid_custom_ident_excluding(ident, &["none"]),
            [ident, style] => {
                is_valid_custom_ident_excluding(ident, &["none"])
                    && (kw(style, &["none"])
                        || matches!(style, CssValue::String(_))
                        || is_valid_custom_ident_excluding(style, &[]))
            }
            _ => false,
        },
        "counters" => match args.as_slice() {
            [ident, CssValue::String(_)] => is_valid_custom_ident_excluding(ident, &["none"]),
            [ident, CssValue::String(_), style] => {
                is_valid_custom_ident_excluding(ident, &["none"])
                    && (kw(style, &["none"])
                        || matches!(style, CssValue::String(_))
                        || is_valid_custom_ident_excluding(style, &[]))
            }
            _ => false,
        },
        _ => false,
    }
}

/// CSS Content 3 `content` 严格校验：`normal | none | [<content-item>+ [/ <alt-text>]?]`。
pub(super) fn is_valid_content(v: &CssValue) -> bool {
    if kw(v, &["normal", "none"]) {
        return true;
    }
    let Some(items) = space_items(v) else {
        return false;
    };
    if items.is_empty() {
        return false;
    }
    let slash_pos = items.iter().position(|i| matches!(i, CssValue::Delim('/')));
    let (main_items, alt_items) = if let Some(pos) = slash_pos {
        if pos == 0 || pos + 1 >= items.len() {
            return false;
        }
        if items[pos + 1..]
            .iter()
            .any(|i| matches!(i, CssValue::Delim('/')))
        {
            return false;
        }
        (&items[..pos], Some(&items[pos + 1..]))
    } else {
        (items, None)
    };
    let main_ok = main_items.iter().all(|i| {
        matches!(i, CssValue::String(_))
            || kw(
                i,
                &[
                    "open-quote",
                    "close-quote",
                    "no-open-quote",
                    "no-close-quote",
                ],
            )
            || is_valid_content_attr_fn(i)
            || is_valid_counter_fn(i)
            || is_full_cascade_image_value(i)
    });
    if !main_ok {
        return false;
    }
    alt_items.is_none_or(|alts| {
        alts.iter().all(|i| {
            matches!(i, CssValue::String(_))
                || is_valid_content_attr_fn(i)
                || is_valid_counter_fn(i)
        })
    })
}

/// CSS Scroll-driven Animations 1 `animation-timeline`: `auto | none | <dashed-ident> | scroll(...) | view(...)`。
pub(super) fn is_valid_animation_timeline(v: &CssValue) -> bool {
    let items = comma_items(v);
    !items.is_empty()
        && items.into_iter().all(|item| {
            if kw(item, &["auto", "none"]) {
                return true;
            }
            if let CssValue::Ident(s) = item {
                return s.starts_with("--") && s.len() > 2;
            }
            let CssValue::Function { name, args } = item else {
                return false;
            };
            match name.to_ascii_lowercase().as_str() {
                "scroll" => {
                    if is_empty_fn_args(args) {
                        return true;
                    }
                    if args.len() != 1 {
                        return false;
                    }
                    let Some(parts) = space_items(&args[0]) else {
                        return false;
                    };
                    let mut saw_scroller = false;
                    let mut saw_axis = false;
                    for p in parts {
                        if kw(p, &["nearest", "root", "self"]) {
                            if saw_scroller {
                                return false;
                            }
                            saw_scroller = true;
                        } else if kw(p, &["block", "inline", "x", "y"]) {
                            if saw_axis {
                                return false;
                            }
                            saw_axis = true;
                        } else {
                            return false;
                        }
                    }
                    saw_scroller || saw_axis
                }
                "view" => {
                    if is_empty_fn_args(args) {
                        return true;
                    }
                    if args.len() != 1 {
                        return false;
                    }
                    let Some(parts) = space_items(&args[0]) else {
                        return false;
                    };
                    let mut saw_axis = false;
                    let mut inset_count = 0usize;
                    let mut insets_ended = false;
                    for p in parts {
                        if kw(p, &["block", "inline", "x", "y"]) {
                            if saw_axis {
                                return false;
                            }
                            if inset_count > 0 {
                                insets_ended = true;
                            }
                            saw_axis = true;
                        } else if kw(p, &["auto"]) || is_lp(p, false) {
                            if insets_ended || inset_count >= 2 {
                                return false;
                            }
                            inset_count += 1;
                        } else {
                            return false;
                        }
                    }
                    saw_axis || inset_count > 0
                }
                _ => false,
            }
        })
}

pub(super) fn is_valid_position_value(v: &CssValue) -> bool {
    let Some(parts) = space_items(v) else {
        return false;
    };
    normalize_position_strict(parts).is_some()
}

/// `FULL_CASCADE` 数值判定：字面量须有限，数学表达式（含 `calc(100px / 25px)` 与 `calc(1 / 0)`）求值为无单位数即合法。
pub(crate) fn is_full_number(v: &CssValue) -> bool {
    match v {
        CssValue::Number(n) => n.is_finite(),
        CssValue::Calc(_) => {
            let ctx = dummy_calc_ctx();
            eval_css_qty(v, &ctx).is_some_and(|q| q.to_number().is_some())
        }
        _ => false,
    }
}

fn is_full_transform_angle(v: &CssValue) -> bool {
    is_angle_full(v) || matches!(v, CssValue::Number(n) if *n == 0.0)
}

/// `FULL_CASCADE` 完整变换函数校验（2D + 3D，使用 CSS Values 4 单位与数学函数求值器）。
pub(crate) fn is_full_cascade_transform_fn(v: &CssValue) -> bool {
    let CssValue::Function { name, args } = v else {
        return false;
    };
    match name.to_ascii_lowercase().as_str() {
        "translate" => (1..=2).contains(&args.len()) && args.iter().all(|a| is_lp(a, false)),
        "translatex" | "translatey" => args.len() == 1 && is_lp(&args[0], false),
        "translatez" => args.len() == 1 && is_len(&args[0], false),
        "translate3d" => {
            args.len() == 3
                && is_lp(&args[0], false)
                && is_lp(&args[1], false)
                && is_len(&args[2], false)
        }
        "scale" => (1..=2).contains(&args.len()) && args.iter().all(is_num_or_pct_full),
        "scalex" | "scaley" | "scalez" => args.len() == 1 && is_num_or_pct_full(&args[0]),
        "scale3d" => args.len() == 3 && args.iter().all(is_num_or_pct_full),
        "rotate" | "rotatex" | "rotatey" | "rotatez" => {
            args.len() == 1 && is_full_transform_angle(&args[0])
        }
        "rotate3d" => {
            args.len() == 4
                && args[..3].iter().all(is_full_number)
                && is_full_transform_angle(&args[3])
        }
        "skew" => (1..=2).contains(&args.len()) && args.iter().all(is_full_transform_angle),
        "skewx" | "skewy" => args.len() == 1 && is_full_transform_angle(&args[0]),
        "matrix" => args.len() == 6 && args.iter().all(is_full_number),
        "matrix3d" => args.len() == 16 && args.iter().all(is_full_number),
        "perspective" => args.len() == 1 && (kw(&args[0], &["none"]) || is_len(&args[0], true)),
        _ => false,
    }
}
