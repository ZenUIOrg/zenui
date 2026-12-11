//! `FULL_CASCADE` 复杂属性文法校验辅助（滤镜函数参数、缓动函数参数、`cursor`、阴影、对齐与位置）。

use zenui_css::value::{CssValue, ListSeparator};

use super::calc_eval::{EvalQty, eval_css_qty};
use super::capability_calc::space_items;
use super::decl_validate::{
    comma_items, dummy_calc_ctx, is_angle_full, is_color, is_int, is_len, is_lp, kw,
};
use super::shorthand_bg_font::normalize_position_1_or_2;

pub(super) fn is_align_val(
    v: &CssValue,
    allow_auto: bool,
    allow_space: bool,
    allow_lr: bool,
) -> bool {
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

fn eval_finite_number_arg(v: &CssValue) -> Option<(f64, bool)> {
    match v {
        CssValue::Number(n) if n.is_finite() => Some((*n, false)),
        CssValue::Calc(_) => {
            let ctx = dummy_calc_ctx();
            let EvalQty::Number(n) = eval_css_qty(v, &ctx)? else {
                return None;
            };
            n.is_finite().then_some((n, true))
        }
        _ => None,
    }
}

fn is_finite_pct_arg(v: &CssValue) -> bool {
    match v {
        CssValue::Percentage(p) => p.is_finite(),
        CssValue::Calc(_) => {
            let ctx = dummy_calc_ctx();
            eval_css_qty(v, &ctx).is_some_and(|q| matches!(q, EvalQty::Percent(p) if p.is_finite()))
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
                let Some((x1, x1_calc)) = eval_finite_number_arg(&args[0]) else {
                    return false;
                };
                if eval_finite_number_arg(&args[1]).is_none() {
                    return false;
                }
                let Some((x2, x2_calc)) = eval_finite_number_arg(&args[2]) else {
                    return false;
                };
                if eval_finite_number_arg(&args[3]).is_none() {
                    return false;
                }
                (x1_calc || (0.0..=1.0).contains(&x1)) && (x2_calc || (0.0..=1.0).contains(&x2))
            }
            "steps" => match args.as_slice() {
                [count] => is_int(count, Some(1), None),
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
                    let min_n = if kw(jump, &["jump-none"]) { 2 } else { 1 };
                    valid_jump && is_int(count, Some(min_n), None)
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
                            [val] => eval_finite_number_arg(val).is_some(),
                            [val, p1] => {
                                eval_finite_number_arg(val).is_some() && is_finite_pct_arg(p1)
                            }
                            [val, p1, p2] => {
                                eval_finite_number_arg(val).is_some()
                                    && is_finite_pct_arg(p1)
                                    && is_finite_pct_arg(p2)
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
                    if (name.eq_ignore_ascii_case("url")
                        || name.eq_ignore_ascii_case("image-set"))
                        && !is_empty_fn_args(args)
            )
        };
        match parts {
            [u] => is_cursor_url(u),
            [u, x, y] => {
                is_cursor_url(u)
                    && matches!(x, CssValue::Number(n) if n.is_finite())
                    && matches!(y, CssValue::Number(n) if n.is_finite())
            }
            _ => false,
        }
    })
}

pub(super) fn is_valid_font_family(v: &CssValue) -> bool {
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

pub(super) fn is_valid_color_scheme(v: &CssValue) -> bool {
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

pub(super) fn is_valid_position_value(v: &CssValue) -> bool {
    let Some(parts) = space_items(v) else {
        return false;
    };
    match parts.len() {
        1 | 2 => normalize_position_1_or_2(parts).is_some(),
        3 => {
            (kw(&parts[0], &["left", "right"])
                && is_lp(&parts[1], false)
                && kw(&parts[2], &["top", "bottom", "center"]))
                || (kw(&parts[0], &["top", "bottom"])
                    && is_lp(&parts[1], false)
                    && kw(&parts[2], &["left", "right", "center"]))
                || (kw(&parts[0], &["left", "right", "center"])
                    && kw(&parts[1], &["top", "bottom"])
                    && is_lp(&parts[2], false))
                || (kw(&parts[0], &["top", "bottom", "center"])
                    && kw(&parts[1], &["left", "right"])
                    && is_lp(&parts[2], false))
        }
        4 => {
            (kw(&parts[0], &["left", "right"])
                && is_lp(&parts[1], false)
                && kw(&parts[2], &["top", "bottom"])
                && is_lp(&parts[3], false))
                || (kw(&parts[0], &["top", "bottom"])
                    && is_lp(&parts[1], false)
                    && kw(&parts[2], &["left", "right"])
                    && is_lp(&parts[3], false))
        }
        _ => false,
    }
}
