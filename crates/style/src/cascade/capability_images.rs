//! S01 能力矩阵的 CSS Images 4 图像函数校验（`url()`、渐变、`image-set()` 与 `cross-fade()`）。
//!
//! 静态图像入口 [`is_image_value`] 服务 `@property <image>` 等编译期完整图像文法；
//! 延后入口 [`is_deferred_bg_image_value`] 服务 `background` 简写的 S03 延后分流，
//! 在复用静态文法的基础上对含顶层 `var()` 的动态渐变、`image-set()` 与 `cross-fade()`
//! 按连续固定片段执行闭默认结构校验。

use zenui_css::value::{ColorSpace, CssValue, HueInterpolationMethod, Unit};

use super::capability_calc::{
    CalcExpected, as_ident_lower, is_angle_value, is_color_value, is_finite_calc_expected,
    is_length_percentage, is_non_negative_length_percentage, is_non_negative_length_value,
    space_items,
};
use super::capability_paint::is_valid_position;

pub(super) fn is_url_value(v: &CssValue) -> bool {
    matches!(v, CssValue::Function { name, .. } if name.eq_ignore_ascii_case("url"))
}

fn is_resolution_value(v: &CssValue) -> bool {
    matches!(
        v,
        CssValue::Dimension { value, unit: Unit::Other(u) }
            if value.is_finite()
                && *value >= 0.0
                && matches!(u.to_ascii_lowercase().as_str(), "dpi" | "dpcm" | "dppx" | "x")
    )
}

fn is_gradient_angle(v: &CssValue) -> bool {
    is_angle_value(v) || matches!(v, CssValue::Number(n) if *n == 0.0)
}

fn is_angle_percentage(v: &CssValue) -> bool {
    is_gradient_angle(v)
        || matches!(v, CssValue::Percentage(p) if p.is_finite())
        || matches!(
            v,
            CssValue::Calc(expr) if is_finite_calc_expected(expr, CalcExpected::AnglePercentage)
        )
}

fn is_any_color_space(v: &CssValue) -> bool {
    as_ident_lower(v)
        .as_deref()
        .is_some_and(|s| ColorSpace::from_css(s).is_some())
}

fn is_polar_color_space(v: &CssValue) -> bool {
    as_ident_lower(v)
        .as_deref()
        .and_then(ColorSpace::from_css)
        .is_some_and(ColorSpace::is_polar)
}

fn is_hue_method(v: &CssValue) -> bool {
    as_ident_lower(v)
        .as_deref()
        .is_some_and(|m| HueInterpolationMethod::from_css(m).is_some())
}

fn is_gradient_color_space_tail(items: &[CssValue]) -> bool {
    match items {
        [in_kw, space] if as_ident_lower(in_kw).as_deref() == Some("in") => {
            is_any_color_space(space)
        }
        [in_kw, space, method, hue_kw]
            if as_ident_lower(in_kw).as_deref() == Some("in")
                && as_ident_lower(hue_kw).as_deref() == Some("hue") =>
        {
            is_polar_color_space(space) && is_hue_method(method)
        }
        _ => false,
    }
}

/// 从渐变前奏的首部或尾部剥离可选的 `in <color-space> [<hue-interpolation> hue]`（遵循 CSS Images 4 的 `||` 文法）。
///
/// 返回 `(has_color_space, remaining_items)`；若 `in` 位于非法位置、重复出现或色域/色相插值不合法则返回 `None`。
fn strip_gradient_color_space(items: &[CssValue]) -> Option<(bool, &[CssValue])> {
    if items
        .first()
        .is_some_and(|it| as_ident_lower(it).as_deref() == Some("in"))
    {
        let rest = if items.len() >= 4 && is_gradient_color_space_tail(&items[..4]) {
            &items[4..]
        } else if items.len() >= 2 && is_gradient_color_space_tail(&items[..2]) {
            &items[2..]
        } else {
            return None;
        };
        if rest
            .iter()
            .any(|it| as_ident_lower(it).as_deref() == Some("in"))
        {
            return None;
        }
        return Some((true, rest));
    }
    let Some(in_idx) = items
        .iter()
        .position(|it| as_ident_lower(it).as_deref() == Some("in"))
    else {
        return Some((false, items));
    };
    is_gradient_color_space_tail(&items[in_idx..]).then_some((true, &items[..in_idx]))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GradientKind {
    Linear,
    Radial,
    Conic,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GradientStopKind {
    ColorStop,
    Hint,
    Invalid,
}

fn is_gradient_stop_pos(v: &CssValue, kind: GradientKind) -> bool {
    match kind {
        GradientKind::Linear | GradientKind::Radial => is_length_percentage(v),
        GradientKind::Conic => is_angle_percentage(v),
    }
}

fn classify_gradient_stop(v: &CssValue, angular: bool) -> GradientStopKind {
    let Some(items) = space_items(v) else {
        return GradientStopKind::Invalid;
    };
    let is_pos = |p: &CssValue| {
        if angular {
            is_angle_percentage(p)
        } else {
            is_length_percentage(p)
        }
    };
    match items {
        [only] if is_color_value(only) => GradientStopKind::ColorStop,
        [only] if is_pos(only) => GradientStopKind::Hint,
        [c, p1] if is_color_value(c) && is_pos(p1) => GradientStopKind::ColorStop,
        [c, p1, p2] if is_color_value(c) && is_pos(p1) && is_pos(p2) => GradientStopKind::ColorStop,
        _ => GradientStopKind::Invalid,
    }
}

fn is_horiz_side(v: &CssValue) -> bool {
    matches!(as_ident_lower(v).as_deref(), Some("left" | "right"))
}

fn is_vert_side(v: &CssValue) -> bool {
    matches!(as_ident_lower(v).as_deref(), Some("top" | "bottom"))
}

fn is_edge_side(v: &CssValue) -> bool {
    is_horiz_side(v) || is_vert_side(v)
}

fn is_valid_linear_gradient_prelude(v: &CssValue) -> bool {
    let Some(items) = space_items(v) else {
        return false;
    };
    let Some((has_space, dir_items)) = strip_gradient_color_space(items) else {
        return false;
    };
    match dir_items {
        [] => has_space,
        [ang] => is_gradient_angle(ang),
        [to_kw, side] if as_ident_lower(to_kw).as_deref() == Some("to") => is_edge_side(side),
        [to_kw, s1, s2] if as_ident_lower(to_kw).as_deref() == Some("to") => {
            (is_horiz_side(s1) && is_vert_side(s2)) || (is_vert_side(s1) && is_horiz_side(s2))
        }
        _ => false,
    }
}

fn is_radial_extent(v: &CssValue) -> bool {
    matches!(
        as_ident_lower(v).as_deref(),
        Some("closest-side" | "farthest-side" | "closest-corner" | "farthest-corner")
    )
}

fn is_valid_radial_shape_and_size(items: &[CssValue]) -> bool {
    let as_shape = |v: &CssValue| match as_ident_lower(v).as_deref() {
        Some("circle") => Some("circle"),
        Some("ellipse") => Some("ellipse"),
        _ => None,
    };
    let (shape, size) = if let Some(s) = items.first().and_then(as_shape) {
        (Some(s), &items[1..])
    } else if let Some(s) = items.last().and_then(as_shape) {
        (Some(s), &items[..items.len() - 1])
    } else {
        (None, items)
    };
    match (shape, size) {
        (Some("circle"), []) => true,
        (Some("circle"), [s]) => is_radial_extent(s) || is_non_negative_length_value(s),
        (Some("ellipse"), []) => true,
        (Some("ellipse"), [s]) => is_radial_extent(s),
        (Some("ellipse"), [a, b]) => {
            is_non_negative_length_percentage(a) && is_non_negative_length_percentage(b)
        }
        (None, [s]) => is_radial_extent(s) || is_non_negative_length_value(s),
        (None, [a, b]) => {
            is_non_negative_length_percentage(a) && is_non_negative_length_percentage(b)
        }
        _ => false,
    }
}

fn is_valid_gradient_position(pos: &[CssValue]) -> bool {
    if pos.is_empty() {
        return false;
    }
    let refs: Vec<&CssValue> = pos.iter().collect();
    is_valid_position(&refs, false)
}

fn is_valid_radial_gradient_prelude(v: &CssValue) -> bool {
    let Some(items) = space_items(v) else {
        return false;
    };
    let Some((has_space, head)) = strip_gradient_color_space(items) else {
        return false;
    };
    let at_idx = head
        .iter()
        .position(|it| as_ident_lower(it).as_deref() == Some("at"));
    let (shape_part, pos_part) = match at_idx {
        Some(idx) => (&head[..idx], Some(&head[idx + 1..])),
        None => (head, None),
    };
    if let Some(pos) = pos_part
        && !is_valid_gradient_position(pos)
    {
        return false;
    }
    if shape_part.is_empty() {
        return has_space || pos_part.is_some();
    }
    is_valid_radial_shape_and_size(shape_part)
}

fn is_valid_conic_gradient_prelude(v: &CssValue) -> bool {
    let Some(items) = space_items(v) else {
        return false;
    };
    let Some((has_space, head)) = strip_gradient_color_space(items) else {
        return false;
    };
    let at_idx = head
        .iter()
        .position(|it| as_ident_lower(it).as_deref() == Some("at"));
    let (from_part, pos_part) = match at_idx {
        Some(idx) => (&head[..idx], Some(&head[idx + 1..])),
        None => (head, None),
    };
    if let Some(pos) = pos_part
        && !is_valid_gradient_position(pos)
    {
        return false;
    }
    match from_part {
        [] => has_space || pos_part.is_some(),
        [from_kw, ang] if as_ident_lower(from_kw).as_deref() == Some("from") => {
            is_gradient_angle(ang)
        }
        _ => false,
    }
}

fn is_valid_gradient_stops(stops: &[CssValue], angular: bool) -> bool {
    if stops.is_empty() {
        return false;
    }
    let mut prev_was_hint = false;
    for (idx, stop) in stops.iter().enumerate() {
        match classify_gradient_stop(stop, angular) {
            GradientStopKind::ColorStop => {
                prev_was_hint = false;
            }
            GradientStopKind::Hint => {
                // CSS Images 4 过渡提示必须夹在两个色标之间：禁止首项、末项或连续多个裸提示。
                if idx == 0 || idx + 1 == stops.len() || prev_was_hint {
                    return false;
                }
                prev_was_hint = true;
            }
            GradientStopKind::Invalid => return false,
        }
    }
    true
}

fn is_image_set_type_fn(v: &CssValue, allow_var: bool) -> bool {
    matches!(
        v,
        CssValue::Function { name, args }
            if name.eq_ignore_ascii_case("type")
                && match args.as_slice() {
                    [CssValue::String(_)] => true,
                    [CssValue::Var { .. }] => allow_var,
                    _ => false,
                }
    )
}

fn is_valid_image_set_option_with(opt: &CssValue, allow_deferred_src: bool) -> bool {
    let Some(items) = space_items(opt) else {
        return false;
    };
    let Some((src, rest)) = items.split_first() else {
        return false;
    };
    let src_ok = if allow_deferred_src {
        is_image_set_source_value(src)
    } else {
        is_url_value(src) || matches!(src, CssValue::String(_)) || is_gradient_image_value(src)
    };
    if !src_ok || rest.len() > 2 {
        return false;
    }
    let mut saw_res = false;
    let mut saw_type = false;
    for extra in rest {
        if is_resolution_value(extra) && !saw_res {
            saw_res = true;
        } else if is_image_set_type_fn(extra, allow_deferred_src) && !saw_type {
            saw_type = true;
        } else {
            return false;
        }
    }
    true
}

fn is_gradient_image_value(v: &CssValue) -> bool {
    let CssValue::Function { name, args } = v else {
        return false;
    };
    if args.is_empty() {
        return false;
    }
    match name.to_ascii_lowercase().as_str() {
        "linear-gradient" | "repeating-linear-gradient" => {
            if args.len() >= 2 && is_valid_linear_gradient_prelude(&args[0]) {
                is_valid_gradient_stops(&args[1..], false)
            } else {
                is_valid_gradient_stops(args, false)
            }
        }
        "radial-gradient" | "repeating-radial-gradient" => {
            if args.len() >= 2 && is_valid_radial_gradient_prelude(&args[0]) {
                is_valid_gradient_stops(&args[1..], false)
            } else {
                is_valid_gradient_stops(args, false)
            }
        }
        "conic-gradient" | "repeating-conic-gradient" => {
            if args.len() >= 2 && is_valid_conic_gradient_prelude(&args[0]) {
                is_valid_gradient_stops(&args[1..], true)
            } else {
                is_valid_gradient_stops(args, true)
            }
        }
        _ => false,
    }
}

pub(super) fn is_image_value(v: &CssValue) -> bool {
    is_url_value(v)
        || is_gradient_image_value(v)
        || matches!(
            v,
            CssValue::Function { name, args }
                if name.eq_ignore_ascii_case("image-set")
                    && !args.is_empty()
                    && args
                        .iter()
                        .all(|arg| is_valid_image_set_option_with(arg, false))
        )
}

fn has_direct_top_level_var(v: &CssValue) -> bool {
    space_items(v).is_some_and(|items| items.iter().any(|it| matches!(it, CssValue::Var { .. })))
}

fn is_cross_fade_percentage(v: &CssValue) -> bool {
    matches!(v, CssValue::Percentage(p) if p.is_finite() && (0.0..=100.0).contains(p))
        || matches!(v, CssValue::Var { .. })
        || matches!(
            v,
            CssValue::Calc(expr) if is_finite_calc_expected(expr, CalcExpected::Percentage)
        )
}

fn is_valid_cross_fade_arg(arg: &CssValue) -> bool {
    let Some(items) = space_items(arg) else {
        return false;
    };
    let is_src = |v: &CssValue| is_deferred_bg_image_value(v) || is_color_value(v);
    match items {
        [only] => is_src(only),
        [a, b] => {
            (is_src(a) && is_cross_fade_percentage(b)) || (is_cross_fade_percentage(a) && is_src(b))
        }
        _ => false,
    }
}

fn is_interp_prefix(items: &[CssValue], followed_by_var: bool) -> bool {
    if is_gradient_color_space_tail(items) {
        return true;
    }
    if !followed_by_var {
        return false;
    }
    match items {
        [in_kw] if as_ident_lower(in_kw).as_deref() == Some("in") => true,
        [in_kw, space, method]
            if as_ident_lower(in_kw).as_deref() == Some("in")
                && is_polar_color_space(space)
                && is_hue_method(method) =>
        {
            true
        }
        _ => false,
    }
}

fn strip_interp_suffix(run: &[CssValue], followed_by_var: bool) -> Option<&[CssValue]> {
    match run {
        [space, method, hue, rest @ ..]
            if is_polar_color_space(space)
                && is_hue_method(method)
                && as_ident_lower(hue).as_deref() == Some("hue") =>
        {
            Some(rest)
        }
        [method, hue, rest @ ..]
            if is_hue_method(method) && as_ident_lower(hue).as_deref() == Some("hue") =>
        {
            Some(rest)
        }
        [hue, rest @ ..] if as_ident_lower(hue).as_deref() == Some("hue") => Some(rest),
        [space, method]
            if followed_by_var && is_polar_color_space(space) && is_hue_method(method) =>
        {
            Some(&[])
        }
        [method] if followed_by_var && is_hue_method(method) => Some(&[]),
        [space, rest @ ..] if is_any_color_space(space) => Some(rest),
        _ => None,
    }
}

fn is_linear_main_fragment(
    items: &[CssValue],
    preceded_by_var: bool,
    followed_by_var: bool,
) -> bool {
    match items {
        [ang] if is_gradient_angle(ang) => true,
        [to_kw, side] if as_ident_lower(to_kw).as_deref() == Some("to") => is_edge_side(side),
        [to_kw, s1, s2] if as_ident_lower(to_kw).as_deref() == Some("to") => {
            (is_horiz_side(s1) && is_vert_side(s2)) || (is_vert_side(s1) && is_horiz_side(s2))
        }
        [to_kw] if followed_by_var && as_ident_lower(to_kw).as_deref() == Some("to") => true,
        [side] if preceded_by_var => is_edge_side(side),
        [s1, s2] if preceded_by_var => {
            (is_horiz_side(s1) && is_vert_side(s2)) || (is_vert_side(s1) && is_horiz_side(s2))
        }
        _ => false,
    }
}

fn is_position_fragment(items: &[CssValue], preceded_by_var: bool, followed_by_var: bool) -> bool {
    if items.is_empty() {
        return false;
    }
    if is_valid_gradient_position(items) {
        return true;
    }
    if followed_by_var {
        match items {
            [edge, len] if is_edge_side(edge) && is_length_percentage(len) => return true,
            [e1, len, e2]
                if ((is_horiz_side(e1) && is_vert_side(e2))
                    || (is_vert_side(e1) && is_horiz_side(e2)))
                    && is_length_percentage(len) =>
            {
                return true;
            }
            _ => {}
        }
    }
    if preceded_by_var {
        match items {
            [edge, len] if is_edge_side(edge) && is_length_percentage(len) => return true,
            [len, edge] if followed_by_var && is_length_percentage(len) && is_edge_side(edge) => {
                return true;
            }
            [len1, edge, len2]
                if is_length_percentage(len1)
                    && is_edge_side(edge)
                    && is_length_percentage(len2) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

fn is_radial_shape_size_fragment(
    items: &[CssValue],
    preceded_by_var: bool,
    followed_by_var: bool,
) -> bool {
    if items.is_empty() {
        return false;
    }
    if is_valid_radial_shape_and_size(items) {
        return true;
    }
    match items {
        [lp] if (preceded_by_var || followed_by_var) && is_non_negative_length_percentage(lp) => {
            true
        }
        [shape, lp]
            if followed_by_var
                && as_ident_lower(shape).as_deref() == Some("ellipse")
                && is_non_negative_length_percentage(lp) =>
        {
            true
        }
        [lp, shape]
            if preceded_by_var
                && is_non_negative_length_percentage(lp)
                && as_ident_lower(shape).as_deref() == Some("ellipse") =>
        {
            true
        }
        _ => false,
    }
}

fn is_radial_main_fragment(
    items: &[CssValue],
    preceded_by_var: bool,
    followed_by_var: bool,
) -> bool {
    let at_count = items
        .iter()
        .filter(|it| as_ident_lower(it).as_deref() == Some("at"))
        .count();
    if at_count > 1 {
        return false;
    }
    if let Some(at_idx) = items
        .iter()
        .position(|it| as_ident_lower(it).as_deref() == Some("at"))
    {
        let before = &items[..at_idx];
        let after = &items[at_idx + 1..];
        let before_ok =
            before.is_empty() || is_radial_shape_size_fragment(before, preceded_by_var, false);
        let after_ok = if after.is_empty() {
            followed_by_var
        } else {
            is_position_fragment(after, false, followed_by_var)
        };
        return before_ok && after_ok;
    }
    is_radial_shape_size_fragment(items, preceded_by_var, followed_by_var)
        || (preceded_by_var && is_position_fragment(items, true, followed_by_var))
}

fn is_conic_main_fragment(
    items: &[CssValue],
    preceded_by_var: bool,
    followed_by_var: bool,
) -> bool {
    let at_count = items
        .iter()
        .filter(|it| as_ident_lower(it).as_deref() == Some("at"))
        .count();
    if at_count > 1 {
        return false;
    }
    if let Some(at_idx) = items
        .iter()
        .position(|it| as_ident_lower(it).as_deref() == Some("at"))
    {
        let before = &items[..at_idx];
        let after = &items[at_idx + 1..];
        let before_ok = match before {
            [] => true,
            [from_kw, ang] if as_ident_lower(from_kw).as_deref() == Some("from") => {
                is_gradient_angle(ang)
            }
            [ang] if preceded_by_var => is_gradient_angle(ang),
            _ => false,
        };
        let after_ok = if after.is_empty() {
            followed_by_var
        } else {
            is_position_fragment(after, false, followed_by_var)
        };
        return before_ok && after_ok;
    }
    match items {
        [from_kw, ang] if as_ident_lower(from_kw).as_deref() == Some("from") => {
            is_gradient_angle(ang)
        }
        [from_kw] if followed_by_var && as_ident_lower(from_kw).as_deref() == Some("from") => true,
        [ang] if preceded_by_var && is_gradient_angle(ang) => true,
        other if preceded_by_var => is_position_fragment(other, true, followed_by_var),
        _ => false,
    }
}

/// 校验一段不含 `var()` 的连续固定 token 是否属于 `kind` 对应渐变前奏的合法连续片段
/// （结合两端是否相邻 `var()` 区分前缀/后缀/中段/完整前奏）。
fn is_valid_prelude_run(
    run: &[CssValue],
    kind: GradientKind,
    preceded_by_var: bool,
    followed_by_var: bool,
) -> bool {
    if run.is_empty() {
        return false;
    }
    let main_ok = |slice: &[CssValue], pre: bool, fol: bool| match kind {
        GradientKind::Linear => is_linear_main_fragment(slice, pre, fol),
        GradientKind::Radial => is_radial_main_fragment(slice, pre, fol),
        GradientKind::Conic => is_conic_main_fragment(slice, pre, fol),
    };
    let in_count = run
        .iter()
        .filter(|it| as_ident_lower(it).as_deref() == Some("in"))
        .count();
    if in_count > 1 {
        return false;
    }
    if let Some(in_idx) = run
        .iter()
        .position(|it| as_ident_lower(it).as_deref() == Some("in"))
    {
        if in_idx == 0 {
            if is_interp_prefix(run, followed_by_var) {
                return true;
            }
            let tail = if run.len() > 4 && is_gradient_color_space_tail(&run[..4]) {
                &run[4..]
            } else if run.len() > 2 && is_gradient_color_space_tail(&run[..2]) {
                &run[2..]
            } else {
                return false;
            };
            return main_ok(tail, false, followed_by_var);
        }
        return main_ok(&run[..in_idx], preceded_by_var, false)
            && is_interp_prefix(&run[in_idx..], followed_by_var);
    }
    if preceded_by_var
        && let Some(rest) = strip_interp_suffix(run, followed_by_var)
        && (rest.is_empty() || main_ok(rest, false, followed_by_var))
    {
        return true;
    }
    main_ok(run, preceded_by_var, followed_by_var)
}

fn is_valid_stop_run(
    run: &[CssValue],
    kind: GradientKind,
    preceded_by_var: bool,
    can_start_with_hint: bool,
) -> bool {
    let is_pos = |v: &CssValue| is_gradient_stop_pos(v, kind);
    match run {
        [a] if is_color_value(a) => true,
        [a] if is_pos(a) => preceded_by_var || can_start_with_hint,
        [a, b] if is_color_value(a) && is_pos(b) => true,
        [a, b] if is_pos(a) && is_pos(b) => preceded_by_var,
        [a, b, c] if is_color_value(a) && is_pos(b) && is_pos(c) => true,
        _ => false,
    }
}

fn has_duplicate_prelude_keywords(items: &[CssValue]) -> bool {
    let mut in_count = 0usize;
    let mut to_count = 0usize;
    let mut from_count = 0usize;
    let mut at_count = 0usize;
    let mut shape_count = 0usize;
    for it in items {
        match as_ident_lower(it).as_deref() {
            Some("in") => in_count += 1,
            Some("to") => to_count += 1,
            Some("from") => from_count += 1,
            Some("at") => at_count += 1,
            Some("circle" | "ellipse") => shape_count += 1,
            _ => {}
        }
    }
    in_count > 1 || to_count > 1 || from_count > 1 || at_count > 1 || shape_count > 1
}

/// 校验含顶层 `var()` 的渐变参数段并返回 `Some(can_end_with_stop)`：
/// - 若为首段（`is_first == true`）且以非 `var()` 颜色开头，则整个参数段按色标模式做连续固定片段校验；
/// - 否则按 `var()` 切分连续固定片段，分别以严格前奏片段与色标片段校验，一旦进入色标模式不再回退到前奏；
/// - 若末段是纯前奏片段（无尾随 `var()` 且非合法色标），返回 `Some(false)` 以阻止后续裸提示或无色标渐变通过。
fn check_var_gradient_arg(
    arg: &CssValue,
    kind: GradientKind,
    is_first: bool,
    can_start_with_hint: bool,
) -> Option<bool> {
    let items = space_items(arg)?;
    if is_first && has_duplicate_prelude_keywords(items) {
        return None;
    }
    let mut in_stop_mode = !is_first
        || items
            .first()
            .is_some_and(|first| !matches!(first, CssValue::Var { .. }) && is_color_value(first));
    let mut idx = 0usize;
    let mut preceded_by_var = false;
    let mut last_can_be_stop = false;
    while idx < items.len() {
        if matches!(items[idx], CssValue::Var { .. }) {
            preceded_by_var = true;
            last_can_be_stop = true;
            idx += 1;
            continue;
        }
        let start = idx;
        while idx < items.len() && !matches!(items[idx], CssValue::Var { .. }) {
            idx += 1;
        }
        let run = &items[start..idx];
        let followed_by_var = idx < items.len();
        if in_stop_mode {
            if !is_valid_stop_run(run, kind, preceded_by_var, can_start_with_hint) {
                return None;
            }
            last_can_be_stop = true;
        } else {
            let prelude_ok = is_valid_prelude_run(run, kind, preceded_by_var, followed_by_var);
            let stop_ok = preceded_by_var && is_valid_stop_run(run, kind, true, false);
            if !prelude_ok && !stop_ok {
                return None;
            }
            if !prelude_ok {
                in_stop_mode = true;
            }
            last_can_be_stop = stop_ok;
        }
    }
    Some(last_can_be_stop)
}

fn is_image_set_source_value(v: &CssValue) -> bool {
    if is_url_value(v) || matches!(v, CssValue::String(_)) {
        return true;
    }
    // CSS Images 4 禁止 `image-set()` 嵌套自身，允许静态/动态渐变与 `cross-fade()`。
    if matches!(
        v,
        CssValue::Function { name, .. } if name.eq_ignore_ascii_case("image-set")
    ) {
        return false;
    }
    is_deferred_bg_image_value(v)
}

/// 校验含顶层 `var()` 的 `image-set()` 选项：拒绝无效固定兄弟 token，并按 `var()` 切分连续
/// 固定片段，确保每个片段内源图像在前、`<resolution>` 与 `type(<string>)` 各至多一次且无首部无源修饰。
fn is_valid_var_image_set_option(arg: &CssValue) -> bool {
    let Some(items) = space_items(arg) else {
        return false;
    };
    let mut idx = 0usize;
    let mut preceded_by_var = false;
    while idx < items.len() {
        if matches!(items[idx], CssValue::Var { .. }) {
            preceded_by_var = true;
            idx += 1;
            continue;
        }
        let start = idx;
        while idx < items.len() && !matches!(items[idx], CssValue::Var { .. }) {
            idx += 1;
        }
        let run = &items[start..idx];
        let mut saw_src = false;
        let mut saw_res = false;
        let mut saw_type = false;
        for (pos, tok) in run.iter().enumerate() {
            if is_image_set_source_value(tok) {
                if saw_src || saw_res || saw_type {
                    return false;
                }
                saw_src = true;
            } else if is_resolution_value(tok) {
                if saw_res || (!preceded_by_var && pos == 0) {
                    return false;
                }
                saw_res = true;
            } else if is_image_set_type_fn(tok, true) {
                if saw_type || (!preceded_by_var && pos == 0) {
                    return false;
                }
                saw_type = true;
            } else {
                return false;
            }
        }
    }
    true
}

/// 校验延后至 S03 的 `background` 图像函数：静态形式完全复用 [`is_image_value`]，
/// 动态渐变、`image-set()`（含内嵌动态渐变或 `cross-fade()` 源）与 `cross-fade()` 均经结构化校验后放行。
pub(super) fn is_deferred_bg_image_value(v: &CssValue) -> bool {
    if is_image_value(v) {
        return true;
    }
    let CssValue::Function { name, args } = v else {
        return false;
    };
    if args.is_empty() {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "linear-gradient"
        | "repeating-linear-gradient"
        | "radial-gradient"
        | "repeating-radial-gradient"
        | "conic-gradient"
        | "repeating-conic-gradient" => {
            if !args.iter().any(has_direct_top_level_var) {
                return false;
            }
            let kind = match lower.as_str() {
                "linear-gradient" | "repeating-linear-gradient" => GradientKind::Linear,
                "radial-gradient" | "repeating-radial-gradient" => GradientKind::Radial,
                _ => GradientKind::Conic,
            };
            let angular = kind == GradientKind::Conic;
            let valid_prelude = |arg: &CssValue| match kind {
                GradientKind::Linear => is_valid_linear_gradient_prelude(arg),
                GradientKind::Radial => is_valid_radial_gradient_prelude(arg),
                GradientKind::Conic => is_valid_conic_gradient_prelude(arg),
            };
            let mut has_stop = false;
            let mut prev_was_hint = false;
            for (idx, arg) in args.iter().enumerate() {
                if has_direct_top_level_var(arg) {
                    let can_start_with_hint = has_stop && !prev_was_hint;
                    let Some(can_end_with_stop) =
                        check_var_gradient_arg(arg, kind, idx == 0, can_start_with_hint)
                    else {
                        return false;
                    };
                    if can_end_with_stop {
                        has_stop = true;
                    }
                    prev_was_hint = false;
                    continue;
                }
                if idx == 0 && valid_prelude(arg) {
                    continue;
                }
                match classify_gradient_stop(arg, angular) {
                    GradientStopKind::ColorStop => {
                        has_stop = true;
                        prev_was_hint = false;
                    }
                    GradientStopKind::Hint => {
                        if !has_stop || prev_was_hint || idx + 1 == args.len() {
                            return false;
                        }
                        prev_was_hint = true;
                    }
                    GradientStopKind::Invalid => return false,
                }
            }
            has_stop
        }
        "image-set" => args.iter().all(|arg| {
            if has_direct_top_level_var(arg) {
                is_valid_var_image_set_option(arg)
            } else {
                is_valid_image_set_option_with(arg, true)
            }
        }),
        "cross-fade" => args.iter().all(is_valid_cross_fade_arg),
        _ => false,
    }
}
