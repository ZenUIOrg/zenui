//! S01 能力矩阵的 CSS Color 4/5 静态、动态 `var()` 与相对颜色通道校验。

use zenui_css_ir::value::{
    ColorChannelSlot, CssColor, CssValue, ListSeparator, check_color_legacy_comma_nfa,
    check_color_mix_nfa, check_color_space_nfa,
};
#[cfg(feature = "runtime-css")]
use zenui_css_value_parse::value::check_relative_color_math_fn;

use super::capability_calc::{
    CalcExpected, as_ident_lower, calc_is_const_non_finite, is_angle_unit, is_finite_calc_expected,
    is_finite_calc_number, space_items,
};
use super::value::css_value_contains_var;

fn is_color_num_pct_channel(v: &CssValue) -> bool {
    matches!(v, CssValue::Number(n) if n.is_finite())
        || matches!(v, CssValue::Percentage(p) if p.is_finite())
        || matches!(
            v,
            CssValue::Calc(expr) if is_finite_calc_expected(expr, CalcExpected::NumberPercentage)
        )
        || matches!(v, CssValue::Var { .. })
        || as_ident_lower(v).as_deref() == Some("none")
}

fn is_color_angle_num_channel(v: &CssValue) -> bool {
    matches!(v, CssValue::Number(n) if n.is_finite())
        || matches!(v, CssValue::Dimension { value, unit } if value.is_finite() && is_angle_unit(unit))
        || matches!(
            v,
            CssValue::Calc(expr)
                if is_finite_calc_expected(expr, CalcExpected::Angle)
                    || is_finite_calc_number(expr)
        )
        || matches!(v, CssValue::Var { .. })
        || as_ident_lower(v).as_deref() == Some("none")
}

fn check_three_channel_fn(
    args: &[CssValue],
    c1: fn(&CssValue) -> bool,
    c2: fn(&CssValue) -> bool,
    c3: fn(&CssValue) -> bool,
) -> bool {
    let [single] = args else {
        return false;
    };
    let Some(items) = space_items(single) else {
        return false;
    };
    match items {
        [a, b, c] => c1(a) && c2(b) && c3(c),
        [a, b, c, CssValue::Delim('/'), alpha] => {
            c1(a) && c2(b) && c3(c) && is_color_num_pct_channel(alpha)
        }
        _ => false,
    }
}

/// 检测颜色函数直接参数中是否出现常量非有限 `calc()`（`±infinity` / `NaN`）；
/// 不深入 `var(..., fallback)` 内部，保留 `var()` fallback 作为任意合法 `<declaration-value>`。
fn value_has_non_finite_calc(root: &CssValue) -> bool {
    let mut stack = vec![root];
    while let Some(v) = stack.pop() {
        match v {
            CssValue::Var { .. } => {}
            CssValue::Calc(expr) => {
                if calc_is_const_non_finite(expr) {
                    return true;
                }
            }
            CssValue::Ident(id) => {
                if matches!(
                    id.to_ascii_lowercase().as_str(),
                    "nan" | "infinity" | "-infinity"
                ) {
                    return true;
                }
            }
            CssValue::List { items, .. } => stack.extend(items.iter()),
            CssValue::Function { args, .. } => stack.extend(args.iter()),
            CssValue::ParenBlock(inner) | CssValue::BracketBlock(inner) => stack.push(inner),
            CssValue::Color(CssColor::Rgb { r, g, b, alpha }) => {
                stack.push(r);
                stack.push(g);
                stack.push(b);
                if let Some(a) = alpha.as_deref() {
                    stack.push(a);
                }
            }
            CssValue::Color(CssColor::Hsl { h, s, l, alpha, .. }) => {
                stack.push(h);
                stack.push(s);
                stack.push(l);
                if let Some(a) = alpha.as_deref() {
                    stack.push(a);
                }
            }
            CssValue::Color(CssColor::Oklch { l, c, h, alpha }) => {
                stack.push(l);
                stack.push(c);
                stack.push(h);
                if let Some(a) = alpha.as_deref() {
                    stack.push(a);
                }
            }
            CssValue::Color(CssColor::ColorMix { left, right, .. }) => {
                stack.push(&left.color);
                stack.push(&right.color);
                if let Some(p) = left.percentage.as_ref() {
                    stack.push(p);
                }
                if let Some(p) = right.percentage.as_ref() {
                    stack.push(p);
                }
            }
            _ => {}
        }
    }
    false
}

#[derive(Clone, Copy)]
struct ColorFnSpec {
    slots: [ColorChannelSlot; 3],
    rel_keywords: &'static [&'static str],
}

const RGB_SPEC: ColorFnSpec = ColorFnSpec {
    slots: [
        ColorChannelSlot::NumPct,
        ColorChannelSlot::NumPct,
        ColorChannelSlot::NumPct,
    ],
    rel_keywords: &["r", "g", "b", "alpha"],
};
const HSL_SPEC: ColorFnSpec = ColorFnSpec {
    slots: [
        ColorChannelSlot::AngleNum,
        ColorChannelSlot::NumPct,
        ColorChannelSlot::NumPct,
    ],
    rel_keywords: &["h", "s", "l", "alpha"],
};
const HWB_SPEC: ColorFnSpec = ColorFnSpec {
    slots: [
        ColorChannelSlot::AngleNum,
        ColorChannelSlot::NumPct,
        ColorChannelSlot::NumPct,
    ],
    rel_keywords: &["h", "w", "b", "alpha"],
};
const LCH_SPEC: ColorFnSpec = ColorFnSpec {
    slots: [
        ColorChannelSlot::NumPct,
        ColorChannelSlot::NumPct,
        ColorChannelSlot::AngleNum,
    ],
    rel_keywords: &["l", "c", "h", "alpha"],
};
const LAB_SPEC: ColorFnSpec = ColorFnSpec {
    slots: [
        ColorChannelSlot::NumPct,
        ColorChannelSlot::NumPct,
        ColorChannelSlot::NumPct,
    ],
    rel_keywords: &["l", "a", "b", "alpha"],
};
const COLOR_RGB_SPEC: ColorFnSpec = ColorFnSpec {
    slots: [
        ColorChannelSlot::NumPct,
        ColorChannelSlot::NumPct,
        ColorChannelSlot::NumPct,
    ],
    rel_keywords: &["r", "g", "b", "alpha"],
};
const COLOR_XYZ_SPEC: ColorFnSpec = ColorFnSpec {
    slots: [
        ColorChannelSlot::NumPct,
        ColorChannelSlot::NumPct,
        ColorChannelSlot::NumPct,
    ],
    rel_keywords: &["x", "y", "z", "alpha"],
};
const COLOR_ANY_SPEC: ColorFnSpec = ColorFnSpec {
    slots: [
        ColorChannelSlot::NumPct,
        ColorChannelSlot::NumPct,
        ColorChannelSlot::NumPct,
    ],
    rel_keywords: &["r", "g", "b", "x", "y", "z", "alpha"],
};

fn is_valid_color_slot_token(
    v: &CssValue,
    slot: ColorChannelSlot,
    legacy_comma: bool,
    rel_keywords: Option<&[&str]>,
) -> bool {
    if matches!(v, CssValue::Var { .. }) {
        return true;
    }
    if let Some(kw) = as_ident_lower(v) {
        if !legacy_comma && kw == "none" {
            return true;
        }
        return rel_keywords.is_some_and(|kws| kws.contains(&kw.as_str()));
    }
    if let CssValue::Function { name, args } = v
        && let Some(kws) = rel_keywords
    {
        #[cfg(feature = "runtime-css")]
        {
            return check_relative_color_math_fn(name, args, slot, kws);
        }
        #[cfg(not(feature = "runtime-css"))]
        {
            return check_relative_color_math_fn_static(name, args, kws);
        }
    }
    match slot {
        ColorChannelSlot::NumPct => is_color_num_pct_channel(v),
        ColorChannelSlot::AngleNum => is_color_angle_num_channel(v),
        ColorChannelSlot::NumOnly => {
            matches!(v, CssValue::Number(n) if n.is_finite())
                || matches!(v, CssValue::Calc(expr) if is_finite_calc_number(expr))
        }
        ColorChannelSlot::PctOnly => {
            matches!(v, CssValue::Percentage(p) if p.is_finite())
                || matches!(
                    v,
                    CssValue::Calc(expr) if is_finite_calc_expected(expr, CalcExpected::Percentage)
                )
        }
    }
}

fn check_non_var_bounds(items: &[CssValue], max_total: usize, max_contiguous: usize) -> bool {
    let mut total = 0usize;
    let mut run = 0usize;
    for it in items {
        if matches!(it, CssValue::Var { .. }) {
            run = 0;
        } else {
            total += 1;
            run += 1;
            if total > max_total || run > max_contiguous {
                return false;
            }
        }
    }
    true
}

fn collect_color_axis_idents(root: &CssValue, saw_rgb: &mut bool, saw_xyz: &mut bool) {
    let mut stack = vec![root];
    while let Some(v) = stack.pop() {
        match v {
            CssValue::Ident(id) => match id.to_ascii_lowercase().as_str() {
                "r" | "g" | "b" => *saw_rgb = true,
                "x" | "y" | "z" => *saw_xyz = true,
                _ => {}
            },
            CssValue::Function { args, .. } | CssValue::List { items: args, .. } => {
                stack.extend(args.iter());
            }
            CssValue::ParenBlock(inner) | CssValue::BracketBlock(inner) => {
                stack.push(inner);
            }
            _ => {}
        }
    }
}

fn color_fn_space_spec(s: &CssValue) -> Option<ColorFnSpec> {
    match as_ident_lower(s).as_deref() {
        Some("srgb" | "srgb-linear" | "display-p3" | "a98-rgb" | "prophoto-rgb" | "rec2020") => {
            Some(COLOR_RGB_SPEC)
        }
        Some("xyz" | "xyz-d50" | "xyz-d65") => Some(COLOR_XYZ_SPEC),
        _ => None,
    }
}

fn is_relative_color_args(args: &[CssValue]) -> bool {
    let [single] = args else {
        return false;
    };
    space_items(single).is_some_and(|items| {
        matches!(
            items.first(),
            Some(CssValue::Ident(kw)) if kw.eq_ignore_ascii_case("from")
        )
    })
}

fn is_mix_pct_token(v: &CssValue) -> bool {
    matches!(v, CssValue::Percentage(pct) if pct.is_finite() && (0.0..=100.0).contains(pct))
        || matches!(
            v,
            CssValue::Calc(e) if is_finite_calc_expected(e, CalcExpected::Percentage)
        )
}

fn check_opt_mix_pct(p: Option<&CssValue>) -> bool {
    p.is_none_or(|v| matches!(v, CssValue::Var { .. }) || is_mix_pct_token(v))
}

fn has_multiple_slashes(args: &[CssValue]) -> bool {
    args.iter().any(|arg| {
        matches!(
            arg,
            CssValue::List {
                separator: ListSeparator::Space,
                items,
            } if items
                .iter()
                .filter(|item| matches!(item, CssValue::Delim('/')))
                .count()
                > 1
        )
    })
}

fn check_dynamic_space_channels(args: &[CssValue], spec: ColorFnSpec, depth: usize) -> bool {
    let [single] = args else {
        return false;
    };
    let Some(items) = space_items(single) else {
        return false;
    };
    let slash_positions: Vec<usize> = items
        .iter()
        .enumerate()
        .filter_map(|(idx, it)| matches!(it, CssValue::Delim('/')).then_some(idx))
        .collect();
    if slash_positions.len() > 1 {
        return false;
    }
    if matches!(
        items.first(),
        Some(CssValue::Ident(kw)) if kw.eq_ignore_ascii_case("from")
    ) {
        let Some(origin) = items.get(1) else {
            return false;
        };
        if !(matches!(origin, CssValue::Var { .. }) || is_color_value_depth(origin, depth + 1)) {
            return false;
        }
        let origin_is_var = matches!(origin, CssValue::Var { .. });
        let rest = &items[2..];
        let (channels, after_slash) = match slash_positions.first().copied() {
            Some(si) if si >= 2 => (&rest[..si - 2], Some(&rest[si - 1..])),
            Some(_) => return false,
            None => (rest, None),
        };
        return check_color_space_nfa(
            channels,
            after_slash,
            spec.slots,
            origin_is_var,
            |tok, slot| is_valid_color_slot_token(tok, slot, false, Some(spec.rel_keywords)),
        );
    }
    if !items.iter().any(|it| matches!(it, CssValue::Var { .. })) {
        return false;
    }
    let (channels, after_slash) = match slash_positions.first().copied() {
        Some(si) if si > 0 => (&items[..si], Some(&items[si + 1..])),
        Some(_) => return false,
        None => (items, None),
    };
    let rel_kws = matches!(items.first(), Some(CssValue::Var { .. })).then_some(spec.rel_keywords);
    check_color_space_nfa(channels, after_slash, spec.slots, false, |tok, slot| {
        is_valid_color_slot_token(tok, slot, false, rel_kws)
    })
}

fn check_color_fn(
    args: &[CssValue],
    has_var: bool,
    no_non_finite_calc: bool,
    depth: usize,
) -> bool {
    let [single] = args else {
        return false;
    };
    let Some(items) = space_items(single) else {
        return false;
    };
    if matches!(
        items.first(),
        Some(CssValue::Ident(kw)) if kw.eq_ignore_ascii_case("from")
    ) {
        if !no_non_finite_calc || has_multiple_slashes(args) {
            return false;
        }
        let Some(origin) = items.get(1) else {
            return false;
        };
        if !(matches!(origin, CssValue::Var { .. }) || is_color_value_depth(origin, depth + 1)) {
            return false;
        }
        let origin_is_var = matches!(origin, CssValue::Var { .. });
        let rest = &items[2..];
        let slash_pos = rest
            .iter()
            .position(|it| matches!(it, CssValue::Delim('/')));
        let (pre, after_slash) = match slash_pos {
            Some(si) => (&rest[..si], Some(&rest[si + 1..])),
            None => (rest, None),
        };
        let (spec, channels, prefix_has_var) = match pre.split_first() {
            None => {
                if !origin_is_var {
                    return false;
                }
                (COLOR_ANY_SPEC, &[][..], true)
            }
            Some((first, tail)) => {
                if let Some(known_spec) = color_fn_space_spec(first) {
                    (known_spec, tail, false)
                } else if matches!(first, CssValue::Var { .. }) {
                    (COLOR_ANY_SPEC, tail, true)
                } else if origin_is_var {
                    (COLOR_ANY_SPEC, pre, true)
                } else {
                    return false;
                }
            }
        };
        if spec.rel_keywords.len() == COLOR_ANY_SPEC.rel_keywords.len() {
            // 预定义 RGB 空间（`r/g/b`）与 XYZ 空间（`x/y/z`）通道关键字互斥，禁止同式混用。
            let mut saw_rgb = false;
            let mut saw_xyz = false;
            for tok in channels.iter().chain(after_slash.into_iter().flatten()) {
                collect_color_axis_idents(tok, &mut saw_rgb, &mut saw_xyz);
            }
            if saw_rgb && saw_xyz {
                return false;
            }
        }
        return check_color_space_nfa(
            channels,
            after_slash,
            spec.slots,
            prefix_has_var,
            |tok, slot| is_valid_color_slot_token(tok, slot, false, Some(spec.rel_keywords)),
        );
    }
    match items {
        [space, a, b, c] if color_fn_space_spec(space).is_some() => {
            is_color_num_pct_channel(a)
                && is_color_num_pct_channel(b)
                && is_color_num_pct_channel(c)
        }
        [space, a, b, c, CssValue::Delim('/'), alpha] if color_fn_space_spec(space).is_some() => {
            is_color_num_pct_channel(a)
                && is_color_num_pct_channel(b)
                && is_color_num_pct_channel(c)
                && is_color_num_pct_channel(alpha)
        }
        _ => {
            if !has_var || !no_non_finite_calc || has_multiple_slashes(args) {
                return false;
            }
            let Some((first, rest)) = items.split_first() else {
                return false;
            };
            let first_is_var = matches!(first, CssValue::Var { .. });
            if color_fn_space_spec(first).is_none() && !first_is_var {
                return false;
            }
            if !items.iter().any(|it| matches!(it, CssValue::Var { .. })) {
                return false;
            }
            let slash_pos = rest
                .iter()
                .position(|it| matches!(it, CssValue::Delim('/')));
            let (channels, after_slash) = match slash_pos {
                Some(si) => (&rest[..si], Some(&rest[si + 1..])),
                None => (rest, None),
            };
            let rel_kws = if first_is_var {
                let mut saw_rgb = false;
                let mut saw_xyz = false;
                for tok in channels.iter().chain(after_slash.into_iter().flatten()) {
                    collect_color_axis_idents(tok, &mut saw_rgb, &mut saw_xyz);
                }
                if saw_rgb && saw_xyz {
                    return false;
                }
                Some(COLOR_ANY_SPEC.rel_keywords)
            } else {
                None
            };
            check_color_space_nfa(
                channels,
                after_slash,
                COLOR_ANY_SPEC.slots,
                first_is_var,
                |tok, slot| is_valid_color_slot_token(tok, slot, false, rel_kws),
            )
        }
    }
}

pub(super) fn is_color_value(v: &CssValue) -> bool {
    is_color_value_depth(v, 0)
}

fn is_color_value_depth(v: &CssValue, depth: usize) -> bool {
    if depth > zenui_css_ir::value::MAX_VALUE_DEPTH {
        return false;
    }
    let check_opt_alpha = |a: Option<&CssValue>| a.is_none_or(is_color_num_pct_channel);
    match v {
        CssValue::Color(CssColor::ColorMix { left, right, .. }) => {
            is_color_value_depth(&left.color, depth + 1)
                && is_color_value_depth(&right.color, depth + 1)
                && check_opt_mix_pct(left.percentage.as_ref())
                && check_opt_mix_pct(right.percentage.as_ref())
        }
        CssValue::Color(CssColor::Rgb { r, g, b, alpha }) => {
            is_color_num_pct_channel(r)
                && is_color_num_pct_channel(g)
                && is_color_num_pct_channel(b)
                && check_opt_alpha(alpha.as_deref())
        }
        CssValue::Color(CssColor::Hsl { h, s, l, alpha, .. }) => {
            is_color_angle_num_channel(h)
                && is_color_num_pct_channel(s)
                && is_color_num_pct_channel(l)
                && check_opt_alpha(alpha.as_deref())
        }
        CssValue::Color(CssColor::Oklch { l, c, h, alpha }) => {
            is_color_num_pct_channel(l)
                && is_color_num_pct_channel(c)
                && is_color_angle_num_channel(h)
                && check_opt_alpha(alpha.as_deref())
        }
        CssValue::Color(CssColor::WebkitLink { .. }) => false,
        CssValue::Color(CssColor::System { color, raw })
            if color.is_deprecated_css_name(raw.as_deref()) =>
        {
            false
        }
        CssValue::Color(_) | CssValue::Var { .. } => true,
        CssValue::Function { name, args } => {
            let lower = name.to_ascii_lowercase();
            let has_var = args.iter().any(css_value_contains_var);
            let no_non_finite_calc = !args.iter().any(value_has_non_finite_calc);
            match lower.as_str() {
                "rgb" | "rgba" | "hsl" | "hsla" => {
                    let is_hsl = matches!(lower.as_str(), "hsl" | "hsla");
                    let spec = if is_hsl { HSL_SPEC } else { RGB_SPEC };
                    if !no_non_finite_calc || has_multiple_slashes(args) {
                        false
                    } else if is_relative_color_args(args) {
                        check_dynamic_space_channels(args, spec, depth)
                    } else if !has_var {
                        false
                    } else if args.len() == 1 {
                        check_dynamic_space_channels(args, spec, depth)
                    } else {
                        check_color_legacy_comma_nfa(args, is_hsl, |tok, slot| {
                            is_valid_color_slot_token(tok, slot, true, None)
                        })
                    }
                }
                "oklch" => {
                    (is_relative_color_args(args) || has_var)
                        && no_non_finite_calc
                        && check_dynamic_space_channels(args, LCH_SPEC, depth)
                }
                "color-mix" => {
                    no_non_finite_calc
                        && check_color_mix_nfa(
                            args,
                            |c| is_color_value_depth(c, depth + 1),
                            is_mix_pct_token,
                        )
                }
                "oklab" | "lab" => {
                    if is_relative_color_args(args) {
                        no_non_finite_calc && check_dynamic_space_channels(args, LAB_SPEC, depth)
                    } else if check_three_channel_fn(
                        args,
                        is_color_num_pct_channel,
                        is_color_num_pct_channel,
                        is_color_num_pct_channel,
                    ) {
                        true
                    } else {
                        has_var
                            && no_non_finite_calc
                            && check_dynamic_space_channels(args, LAB_SPEC, depth)
                    }
                }
                "lch" => {
                    if is_relative_color_args(args) {
                        no_non_finite_calc && check_dynamic_space_channels(args, LCH_SPEC, depth)
                    } else if check_three_channel_fn(
                        args,
                        is_color_num_pct_channel,
                        is_color_num_pct_channel,
                        is_color_angle_num_channel,
                    ) {
                        true
                    } else {
                        has_var
                            && no_non_finite_calc
                            && check_dynamic_space_channels(args, LCH_SPEC, depth)
                    }
                }
                "hwb" => {
                    if is_relative_color_args(args) {
                        no_non_finite_calc && check_dynamic_space_channels(args, HWB_SPEC, depth)
                    } else if check_three_channel_fn(
                        args,
                        is_color_angle_num_channel,
                        is_color_num_pct_channel,
                        is_color_num_pct_channel,
                    ) {
                        true
                    } else {
                        has_var
                            && no_non_finite_calc
                            && check_dynamic_space_channels(args, HWB_SPEC, depth)
                    }
                }
                "color" => check_color_fn(args, has_var, no_non_finite_calc, depth),
                "light-dark" => {
                    (args.len() == 2
                        && is_color_value_depth(&args[0], depth + 1)
                        && is_color_value_depth(&args[1], depth + 1))
                        || (args.len() == 1
                            && no_non_finite_calc
                            && space_items(&args[0]).is_some_and(|its| {
                                its.iter().any(|it| matches!(it, CssValue::Var { .. }))
                                    && check_non_var_bounds(its, 2, 1)
                                    && its.iter().all(|c| is_color_value_depth(c, depth + 1))
                            }))
                }
                _ => false,
            }
        }
        _ => false,
    }
}

#[cfg(not(feature = "runtime-css"))]
fn is_css_math_fn_name_static(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "calc"
            | "min"
            | "max"
            | "clamp"
            | "round"
            | "mod"
            | "rem"
            | "sin"
            | "cos"
            | "tan"
            | "asin"
            | "acos"
            | "atan"
            | "atan2"
            | "pow"
            | "sqrt"
            | "hypot"
            | "log"
            | "exp"
            | "abs"
            | "sign"
    )
}

#[cfg(not(feature = "runtime-css"))]
fn check_relative_color_math_fn_static(
    name: &str,
    args: &[CssValue],
    rel_keywords: &[&str],
) -> bool {
    if !is_css_math_fn_name_static(name) || args.is_empty() {
        return false;
    }
    let mut stack: Vec<&CssValue> = args.iter().collect();
    while let Some(v) = stack.pop() {
        match v {
            CssValue::Number(n) | CssValue::Percentage(n) => {
                if !n.is_finite() {
                    return false;
                }
            }
            CssValue::Dimension { value, unit } => {
                if !value.is_finite() || !is_angle_unit(unit) {
                    return false;
                }
            }
            CssValue::Ident(kw) => {
                let l = kw.to_ascii_lowercase();
                if !rel_keywords.contains(&l.as_str())
                    && !matches!(
                        l.as_str(),
                        "e" | "pi" | "nearest" | "up" | "down" | "to-zero"
                    )
                {
                    return false;
                }
            }
            CssValue::Delim('+' | '-' | '*' | '/') => {}
            CssValue::Var { .. } => {}
            CssValue::Calc(expr) => {
                if calc_is_const_non_finite(expr) {
                    return false;
                }
            }
            CssValue::List { items, .. } => stack.extend(items.iter()),
            CssValue::ParenBlock(inner) => stack.push(inner),
            CssValue::Function { name, args } => {
                if !is_css_math_fn_name_static(name) || args.is_empty() {
                    return false;
                }
                stack.extend(args.iter());
            }
            _ => return false,
        }
    }
    true
}
