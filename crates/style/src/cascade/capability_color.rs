//! S01 能力矩阵的 CSS Color 4/5 静态、动态 `var()` 与相对颜色通道校验。

use zenui_css::value::{ColorSpace, CssColor, CssValue, HueInterpolationMethod, ListSeparator};

use super::capability_calc::{
    CalcExpected, as_ident_lower, calc_is_const_non_finite, is_angle_unit, is_finite_calc_expected,
    is_finite_calc_number, space_items, value_contains_var,
};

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
fn value_has_non_finite_calc(v: &CssValue) -> bool {
    match v {
        CssValue::Var { .. } => false,
        CssValue::Calc(expr) => calc_is_const_non_finite(expr),
        CssValue::List { items, .. } => items.iter().any(value_has_non_finite_calc),
        CssValue::Function { args, .. } => args.iter().any(value_has_non_finite_calc),
        CssValue::ParenBlock(inner) | CssValue::BracketBlock(inner) => {
            value_has_non_finite_calc(inner)
        }
        CssValue::Color(CssColor::Rgb { r, g, b, alpha }) => {
            value_has_non_finite_calc(r)
                || value_has_non_finite_calc(g)
                || value_has_non_finite_calc(b)
                || alpha.as_deref().is_some_and(value_has_non_finite_calc)
        }
        CssValue::Color(CssColor::Hsl { h, s, l, alpha }) => {
            value_has_non_finite_calc(h)
                || value_has_non_finite_calc(s)
                || value_has_non_finite_calc(l)
                || alpha.as_deref().is_some_and(value_has_non_finite_calc)
        }
        CssValue::Color(CssColor::Oklch { l, c, h, alpha }) => {
            value_has_non_finite_calc(l)
                || value_has_non_finite_calc(c)
                || value_has_non_finite_calc(h)
                || alpha.as_deref().is_some_and(value_has_non_finite_calc)
        }
        CssValue::Color(CssColor::ColorMix { left, right, .. }) => {
            value_has_non_finite_calc(&left.color)
                || value_has_non_finite_calc(&right.color)
                || left
                    .percentage
                    .as_ref()
                    .is_some_and(value_has_non_finite_calc)
                || right
                    .percentage
                    .as_ref()
                    .is_some_and(value_has_non_finite_calc)
        }
        _ => false,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ColorSlot {
    NumPct,
    AngleNum,
}

#[derive(Clone, Copy)]
struct ColorFnSpec {
    slots: [ColorSlot; 3],
    rel_keywords: &'static [&'static str],
}

const RGB_SPEC: ColorFnSpec = ColorFnSpec {
    slots: [ColorSlot::NumPct, ColorSlot::NumPct, ColorSlot::NumPct],
    rel_keywords: &["r", "g", "b", "alpha"],
};
const HSL_SPEC: ColorFnSpec = ColorFnSpec {
    slots: [ColorSlot::AngleNum, ColorSlot::NumPct, ColorSlot::NumPct],
    rel_keywords: &["h", "s", "l", "alpha"],
};
const HWB_SPEC: ColorFnSpec = ColorFnSpec {
    slots: [ColorSlot::AngleNum, ColorSlot::NumPct, ColorSlot::NumPct],
    rel_keywords: &["h", "w", "b", "alpha"],
};
const LCH_SPEC: ColorFnSpec = ColorFnSpec {
    slots: [ColorSlot::NumPct, ColorSlot::NumPct, ColorSlot::AngleNum],
    rel_keywords: &["l", "c", "h", "alpha"],
};
const LAB_SPEC: ColorFnSpec = ColorFnSpec {
    slots: [ColorSlot::NumPct, ColorSlot::NumPct, ColorSlot::NumPct],
    rel_keywords: &["l", "a", "b", "alpha"],
};
const COLOR_RGB_SPEC: ColorFnSpec = ColorFnSpec {
    slots: [ColorSlot::NumPct, ColorSlot::NumPct, ColorSlot::NumPct],
    rel_keywords: &["r", "g", "b", "alpha"],
};
const COLOR_XYZ_SPEC: ColorFnSpec = ColorFnSpec {
    slots: [ColorSlot::NumPct, ColorSlot::NumPct, ColorSlot::NumPct],
    rel_keywords: &["x", "y", "z", "alpha"],
};
const COLOR_ANY_SPEC: ColorFnSpec = ColorFnSpec {
    slots: [ColorSlot::NumPct, ColorSlot::NumPct, ColorSlot::NumPct],
    rel_keywords: &["r", "g", "b", "x", "y", "z", "alpha"],
};

fn is_valid_color_slot_token(
    v: &CssValue,
    slot: ColorSlot,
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
    match slot {
        ColorSlot::NumPct => is_color_num_pct_channel(v),
        ColorSlot::AngleNum => is_color_angle_num_channel(v),
    }
}

fn is_valid_any_color_channel_token(
    v: &CssValue,
    spec: ColorFnSpec,
    legacy_comma: bool,
    rel_keywords: Option<&[&str]>,
) -> bool {
    let has_angle = spec.slots.contains(&ColorSlot::AngleNum);
    is_valid_color_slot_token(v, ColorSlot::NumPct, legacy_comma, rel_keywords)
        || (has_angle
            && is_valid_color_slot_token(v, ColorSlot::AngleNum, legacy_comma, rel_keywords))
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

fn is_angle_only_token(v: &CssValue) -> bool {
    match v {
        CssValue::Dimension { value, unit } => value.is_finite() && is_angle_unit(unit),
        CssValue::Calc(expr) => {
            is_finite_calc_expected(expr, CalcExpected::Angle) && !is_finite_calc_number(expr)
        }
        _ => false,
    }
}

fn is_legacy_hsl_percent_token(v: &CssValue) -> bool {
    matches!(v, CssValue::Percentage(p) if p.is_finite())
        || matches!(
            v,
            CssValue::Calc(expr) if is_finite_calc_expected(expr, CalcExpected::Percentage)
        )
}

fn check_color_channel_sequence(
    channels: &[CssValue],
    spec: ColorFnSpec,
    prefix_has_var: bool,
    rel_keywords: Option<&[&str]>,
) -> bool {
    let mut saw_var = prefix_has_var;
    let mut leading_fixed = 0usize;
    let mut non_var_seen = 0usize;
    let mut angle_only_seen = false;
    let mut after_last_slot_angle = false;
    let mut saw_var_after_last_slot_angle = false;
    let mut non_var_after_last_slot_angle = 0usize;
    for (idx, tok) in channels.iter().enumerate() {
        if matches!(tok, CssValue::Var { .. }) {
            saw_var = true;
            if after_last_slot_angle {
                saw_var_after_last_slot_angle = true;
            }
            continue;
        }
        if after_last_slot_angle {
            non_var_after_last_slot_angle += 1;
            if !saw_var_after_last_slot_angle
                || non_var_after_last_slot_angle > 1
                || !is_valid_color_slot_token(tok, ColorSlot::NumPct, false, rel_keywords)
            {
                return false;
            }
        }
        if is_angle_only_token(tok) {
            if angle_only_seen || (spec.slots[0] == ColorSlot::AngleNum && non_var_seen >= 1) {
                return false;
            }
            angle_only_seen = true;
            if spec.slots[2] == ColorSlot::AngleNum {
                after_last_slot_angle = true;
            }
        }
        if !saw_var {
            let Some(&slot) = spec.slots.get(idx) else {
                return false;
            };
            if !is_valid_color_slot_token(tok, slot, false, rel_keywords) {
                return false;
            }
            leading_fixed += 1;
        } else if leading_fixed == 3 {
            if !is_valid_color_slot_token(tok, ColorSlot::NumPct, false, rel_keywords) {
                return false;
            }
        } else if !is_valid_any_color_channel_token(tok, spec, false, rel_keywords) {
            return false;
        }
        non_var_seen += 1;
    }
    true
}

fn validate_color_space_body(
    channels: &[CssValue],
    after_slash: Option<&[CssValue]>,
    spec: ColorFnSpec,
    prefix_has_var: bool,
    rel_keywords: Option<&[&str]>,
) -> bool {
    let is_var = |v: &CssValue| matches!(v, CssValue::Var { .. });
    if let Some(after) = after_slash {
        if after.is_empty()
            || !check_non_var_bounds(channels, 3, 3)
            || !check_non_var_bounds(after, 1, 1)
        {
            return false;
        }
        let channels_has_var = prefix_has_var || channels.iter().any(is_var);
        if (!channels_has_var && channels.len() != 3)
            || !check_color_channel_sequence(channels, spec, prefix_has_var, rel_keywords)
        {
            return false;
        }
        for (rev_idx, tok) in channels.iter().rev().enumerate() {
            if matches!(tok, CssValue::Var { .. }) {
                break;
            }
            let Some(slot_idx) = 2usize.checked_sub(rev_idx) else {
                return false;
            };
            if !is_valid_color_slot_token(tok, spec.slots[slot_idx], false, rel_keywords) {
                return false;
            }
        }
        after
            .iter()
            .all(|it| is_valid_color_slot_token(it, ColorSlot::NumPct, false, rel_keywords))
    } else {
        if !check_non_var_bounds(channels, 4, 3) {
            return false;
        }
        let channels_has_var = prefix_has_var || channels.iter().any(is_var);
        if !channels_has_var && channels.len() != 3 {
            return false;
        }
        let non_var_indices: Vec<usize> = channels
            .iter()
            .enumerate()
            .filter_map(|(i, it)| (!is_var(it)).then_some(i))
            .collect();
        if non_var_indices.len() == 4 {
            if non_var_indices[3] <= non_var_indices[2] + 1 {
                return false;
            }
            return is_valid_color_slot_token(
                &channels[non_var_indices[0]],
                spec.slots[0],
                false,
                rel_keywords,
            ) && is_valid_color_slot_token(
                &channels[non_var_indices[1]],
                spec.slots[1],
                false,
                rel_keywords,
            ) && is_valid_color_slot_token(
                &channels[non_var_indices[2]],
                spec.slots[2],
                false,
                rel_keywords,
            ) && is_valid_color_slot_token(
                &channels[non_var_indices[3]],
                ColorSlot::NumPct,
                false,
                rel_keywords,
            );
        }
        check_color_channel_sequence(channels, spec, prefix_has_var, rel_keywords)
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

fn check_opt_mix_pct(p: Option<&CssValue>) -> bool {
    p.is_none_or(|v| {
        matches!(v, CssValue::Percentage(pct) if pct.is_finite())
            || matches!(v, CssValue::Var { .. })
            || matches!(
                v,
                CssValue::Calc(e) if is_finite_calc_expected(e, CalcExpected::Percentage)
            )
    })
}

fn check_mix_stop_val(stop: &CssValue) -> bool {
    match stop {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => match items.as_slice() {
            [first, second] => {
                (is_color_value(first) && check_opt_mix_pct(Some(second)))
                    || (check_opt_mix_pct(Some(first)) && is_color_value(second))
            }
            _ => false,
        },
        other => is_color_value(other),
    }
}

fn arg_has_slash(arg: &CssValue) -> bool {
    match arg {
        CssValue::Delim('/') => true,
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => items
            .iter()
            .any(|item| matches!(item, CssValue::Delim('/'))),
        _ => false,
    }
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

fn is_mix_method_keyword(v: &CssValue) -> bool {
    as_ident_lower(v).is_some_and(|kw| {
        kw == "in"
            || kw == "hue"
            || ColorSpace::from_css(&kw).is_some()
            || HueInterpolationMethod::from_css(&kw).is_some()
    })
}

fn is_valid_static_mix_method(v: &CssValue) -> bool {
    let Some(items) = space_items(v) else {
        return false;
    };
    match items {
        [in_kw, space] if as_ident_lower(in_kw).as_deref() == Some("in") => as_ident_lower(space)
            .as_deref()
            .and_then(ColorSpace::from_css)
            .is_some(),
        [in_kw, space, method, hue_kw]
            if as_ident_lower(in_kw).as_deref() == Some("in")
                && as_ident_lower(hue_kw).as_deref() == Some("hue") =>
        {
            as_ident_lower(space)
                .as_deref()
                .and_then(ColorSpace::from_css)
                .is_some_and(ColorSpace::is_polar)
                && as_ident_lower(method)
                    .as_deref()
                    .and_then(HueInterpolationMethod::from_css)
                    .is_some()
        }
        _ => false,
    }
}

fn is_valid_var_mix_method(v: &CssValue) -> bool {
    let Some(items) = space_items(v) else {
        return false;
    };
    let has_direct = items.iter().any(|it| matches!(it, CssValue::Var { .. }));
    let first_ok = matches!(items.first(), Some(CssValue::Var { .. }))
        || matches!(items.first(), Some(CssValue::Ident(kw)) if kw.eq_ignore_ascii_case("in"));
    has_direct
        && first_ok
        && items
            .iter()
            .all(|it| matches!(it, CssValue::Var { .. }) || is_mix_method_keyword(it))
}

fn is_mix_stop_token(it: &CssValue) -> bool {
    is_color_value(it) || check_opt_mix_pct(Some(it))
}

fn is_valid_var_mix_stop(v: &CssValue) -> bool {
    space_items(v).is_some_and(|items| {
        items.iter().any(|it| matches!(it, CssValue::Var { .. }))
            && items.iter().all(is_mix_stop_token)
    })
}

fn is_valid_var_mix_head(v: &CssValue) -> bool {
    space_items(v).is_some_and(|items| {
        items.iter().any(|it| matches!(it, CssValue::Var { .. }))
            && items
                .iter()
                .all(|it| is_mix_method_keyword(it) || is_mix_stop_token(it))
    })
}

fn check_dynamic_space_channels(args: &[CssValue], spec: ColorFnSpec) -> bool {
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
        if !(matches!(origin, CssValue::Var { .. }) || is_color_value(origin)) {
            return false;
        }
        let origin_is_var = matches!(origin, CssValue::Var { .. });
        let rest = &items[2..];
        let (channels, after_slash) = match slash_positions.first().copied() {
            Some(si) if si >= 2 => (&rest[..si - 2], Some(&rest[si - 1..])),
            Some(_) => return false,
            None => (rest, None),
        };
        return validate_color_space_body(
            channels,
            after_slash,
            spec,
            origin_is_var,
            Some(spec.rel_keywords),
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
    validate_color_space_body(channels, after_slash, spec, false, None)
}

fn check_legacy_two_arg_comma(args: &[CssValue], is_hsl: bool, spec: ColorFnSpec) -> bool {
    let any_direct_var = args.iter().any(|arg| {
        space_items(arg).is_some_and(|its| its.iter().any(|it| matches!(it, CssValue::Var { .. })))
    });
    if args.iter().any(arg_has_slash) || !any_direct_var {
        return false;
    }
    let (Some(items0), Some(items1)) = (space_items(&args[0]), space_items(&args[1])) else {
        return false;
    };
    if !check_non_var_bounds(items0, 4, 1) || !check_non_var_bounds(items1, 4, 1) {
        return false;
    }
    let total_non_var = items0
        .iter()
        .chain(items1.iter())
        .filter(|it| !matches!(it, CssValue::Var { .. }))
        .count();
    if total_non_var > 4 {
        return false;
    }
    let mut saw_var = false;
    let mut non_var_seen = 0usize;
    let mut angle_only_seen = false;
    for it in items0 {
        if matches!(it, CssValue::Var { .. }) {
            saw_var = true;
            continue;
        }
        if is_angle_only_token(it) {
            if angle_only_seen || non_var_seen >= 1 {
                return false;
            }
            angle_only_seen = true;
        }
        let ok = if is_hsl {
            if !saw_var {
                is_valid_color_slot_token(it, ColorSlot::AngleNum, true, None)
            } else {
                is_valid_any_color_channel_token(it, spec, true, None)
            }
        } else {
            is_valid_color_slot_token(it, ColorSlot::NumPct, true, None)
        };
        if !ok {
            return false;
        }
        non_var_seen += 1;
    }
    if is_hsl
        && !saw_var
        && let Some(first1) = items1.first()
        && !matches!(first1, CssValue::Var { .. })
        && !is_legacy_hsl_percent_token(first1)
    {
        return false;
    }
    items1
        .iter()
        .all(|it| is_valid_color_slot_token(it, ColorSlot::NumPct, true, None))
}

fn check_color_fn(args: &[CssValue], has_var: bool, no_non_finite_calc: bool) -> bool {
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
        if !(matches!(origin, CssValue::Var { .. }) || is_color_value(origin)) {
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
                match as_ident_lower(tok).as_deref() {
                    Some("r" | "g" | "b") => saw_rgb = true,
                    Some("x" | "y" | "z") => saw_xyz = true,
                    _ => {}
                }
            }
            if saw_rgb && saw_xyz {
                return false;
            }
        }
        return validate_color_space_body(
            channels,
            after_slash,
            spec,
            prefix_has_var,
            Some(spec.rel_keywords),
        );
    }
    match items {
        [space, a, b, c] => {
            (color_fn_space_spec(space).is_some() || matches!(space, CssValue::Var { .. }))
                && is_color_num_pct_channel(a)
                && is_color_num_pct_channel(b)
                && is_color_num_pct_channel(c)
        }
        [space, a, b, c, CssValue::Delim('/'), alpha] => {
            (color_fn_space_spec(space).is_some() || matches!(space, CssValue::Var { .. }))
                && is_color_num_pct_channel(a)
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
            validate_color_space_body(channels, after_slash, COLOR_ANY_SPEC, first_is_var, None)
        }
    }
}

pub(super) fn is_color_value(v: &CssValue) -> bool {
    let check_opt_alpha = |a: Option<&CssValue>| a.is_none_or(is_color_num_pct_channel);
    match v {
        CssValue::Color(CssColor::ColorMix { left, right, .. }) => {
            is_color_value(&left.color)
                && is_color_value(&right.color)
                && check_opt_mix_pct(left.percentage.as_ref())
                && check_opt_mix_pct(right.percentage.as_ref())
        }
        CssValue::Color(CssColor::Rgb { r, g, b, alpha }) => {
            is_color_num_pct_channel(r)
                && is_color_num_pct_channel(g)
                && is_color_num_pct_channel(b)
                && check_opt_alpha(alpha.as_deref())
        }
        CssValue::Color(CssColor::Hsl { h, s, l, alpha }) => {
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
        CssValue::Color(_) | CssValue::Var { .. } => true,
        CssValue::Function { name, args } => {
            let lower = name.to_ascii_lowercase();
            let has_var = args.iter().any(value_contains_var);
            let no_non_finite_calc = !args.iter().any(value_has_non_finite_calc);
            match lower.as_str() {
                "rgb" | "rgba" | "hsl" | "hsla" => {
                    let is_hsl = matches!(lower.as_str(), "hsl" | "hsla");
                    let spec = if is_hsl { HSL_SPEC } else { RGB_SPEC };
                    if !no_non_finite_calc || has_multiple_slashes(args) {
                        false
                    } else if is_relative_color_args(args) {
                        check_dynamic_space_channels(args, spec)
                    } else if !has_var {
                        false
                    } else if args.len() == 1 {
                        check_dynamic_space_channels(args, spec)
                    } else if args.len() == 2 {
                        check_legacy_two_arg_comma(args, is_hsl, spec)
                    } else {
                        false
                    }
                }
                "oklch" => {
                    (is_relative_color_args(args) || has_var)
                        && no_non_finite_calc
                        && check_dynamic_space_channels(args, LCH_SPEC)
                }
                "color-mix" => match args.as_slice() {
                    [method, left, right] => {
                        no_non_finite_calc
                            && is_valid_var_mix_method(method)
                            && check_mix_stop_val(left)
                            && check_mix_stop_val(right)
                    }
                    [single] => no_non_finite_calc && is_valid_var_mix_head(single),
                    [first, second] => {
                        no_non_finite_calc
                            && (((is_valid_static_mix_method(first)
                                || is_valid_var_mix_method(first))
                                && is_valid_var_mix_stop(second))
                                || (is_valid_var_mix_head(first) && check_mix_stop_val(second))
                                || (check_mix_stop_val(first) && is_valid_var_mix_stop(second)))
                    }
                    _ => false,
                },
                "oklab" | "lab" => {
                    if is_relative_color_args(args) {
                        no_non_finite_calc && check_dynamic_space_channels(args, LAB_SPEC)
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
                            && check_dynamic_space_channels(args, LAB_SPEC)
                    }
                }
                "lch" => {
                    if is_relative_color_args(args) {
                        no_non_finite_calc && check_dynamic_space_channels(args, LCH_SPEC)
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
                            && check_dynamic_space_channels(args, LCH_SPEC)
                    }
                }
                "hwb" => {
                    if is_relative_color_args(args) {
                        no_non_finite_calc && check_dynamic_space_channels(args, HWB_SPEC)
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
                            && check_dynamic_space_channels(args, HWB_SPEC)
                    }
                }
                "color" => check_color_fn(args, has_var, no_non_finite_calc),
                "light-dark" => {
                    (args.len() == 2 && is_color_value(&args[0]) && is_color_value(&args[1]))
                        || (args.len() == 1
                            && no_non_finite_calc
                            && space_items(&args[0]).is_some_and(|its| {
                                its.iter().any(|it| matches!(it, CssValue::Var { .. }))
                                    && check_non_var_bounds(its, 2, 1)
                                    && its.iter().all(is_color_value)
                            }))
                }
                _ => false,
            }
        }
        _ => false,
    }
}
