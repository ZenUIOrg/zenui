//! S01 能力矩阵的 CSS Images 4 图像函数校验（`url()`、渐变、`image-set()` 与 `cross-fade()`）。
//!
//! 静态图像入口 [`is_image_value`] 服务 `@property <image>` 等编译期完整图像文法；
//! 延后入口 [`is_deferred_bg_image_value`] 服务 `background` 简写的 S03 延后分流，
//! 在复用静态文法的基础上对含顶层 `var()` 的动态渐变使用精确位掩码 NFA 追踪跨 `var()`
//! 前奏相位与色标状态，并在任意嵌套深度禁止 `image-set()` 嵌套自身。

use zenui_css::value::{ColorSpace, CssValue, HueInterpolationMethod};

use super::capability_calc::{
    CalcExpected, as_ident_lower, calc_contains_percentage, is_angle_value, is_color_value,
    is_finite_calc_expected, is_length_percentage, is_non_negative_length_percentage,
    is_non_negative_length_value, is_resolution_unit, space_items,
};
use super::capability_paint::is_valid_position;

pub(super) fn is_url_value(v: &CssValue) -> bool {
    matches!(v, CssValue::Function { name, .. } if name.eq_ignore_ascii_case("url"))
}

fn is_resolution_value_with(v: &CssValue, full_cascade: bool) -> bool {
    match v {
        CssValue::Dimension { value, unit } => {
            value.is_finite() && *value >= 0.0 && is_resolution_unit(unit)
        }
        CssValue::Calc(expr) => {
            if calc_contains_percentage(expr) {
                return false;
            }
            if full_cascade {
                super::calc_eval::eval_css_qty(v, &super::decl_validate::dummy_calc_ctx())
                    .is_some_and(|q| q.to_dppx().is_some())
            } else {
                is_finite_calc_expected(expr, CalcExpected::Resolution)
            }
        }
        _ => false,
    }
}

fn is_gradient_angle_with(v: &CssValue, full_cascade: bool) -> bool {
    if full_cascade {
        super::decl_validate::is_angle_full(v) || matches!(v, CssValue::Number(n) if *n == 0.0)
    } else {
        is_angle_value(v) || matches!(v, CssValue::Number(n) if *n == 0.0)
    }
}

fn is_gradient_angle(v: &CssValue) -> bool {
    is_gradient_angle_with(v, false)
}

fn is_angle_percentage_with(v: &CssValue, full_cascade: bool) -> bool {
    if full_cascade {
        return is_gradient_angle_with(v, true)
            || matches!(v, CssValue::Percentage(p) if p.is_finite())
            || (matches!(v, CssValue::Calc(_))
                && super::calc_eval::eval_angle_percentage_qty(
                    v,
                    &super::decl_validate::dummy_calc_ctx(),
                )
                .is_some());
    }
    is_gradient_angle_with(v, false)
        || matches!(v, CssValue::Percentage(p) if p.is_finite())
        || matches!(
            v,
            CssValue::Calc(expr) if is_finite_calc_expected(expr, CalcExpected::AnglePercentage)
        )
}

fn is_angle_percentage(v: &CssValue) -> bool {
    is_angle_percentage_with(v, false)
}

fn is_grad_lp(v: &CssValue, non_neg: bool, full_cascade: bool) -> bool {
    if full_cascade {
        super::decl_validate::is_lp(v, non_neg)
    } else if non_neg {
        is_non_negative_length_percentage(v)
    } else {
        is_length_percentage(v)
    }
}

fn is_grad_nn_len(v: &CssValue, full_cascade: bool) -> bool {
    if full_cascade {
        super::decl_validate::is_len(v, true)
    } else {
        is_non_negative_length_value(v)
    }
}

fn is_grad_color(v: &CssValue, full_cascade: bool) -> bool {
    if full_cascade {
        super::decl_validate::is_color(v)
    } else {
        is_color_value(v)
    }
}

fn color_space_of(v: &CssValue) -> Option<ColorSpace> {
    as_ident_lower(v).as_deref().and_then(ColorSpace::from_css)
}

fn is_hue_method(v: &CssValue) -> bool {
    as_ident_lower(v)
        .as_deref()
        .is_some_and(|m| HueInterpolationMethod::from_css(m).is_some())
}

fn is_gradient_color_space_tail(items: &[CssValue]) -> bool {
    match items {
        [in_kw, space] if as_ident_lower(in_kw).as_deref() == Some("in") => {
            color_space_of(space).is_some()
        }
        [in_kw, space, method, hue_kw]
            if as_ident_lower(in_kw).as_deref() == Some("in")
                && as_ident_lower(hue_kw).as_deref() == Some("hue") =>
        {
            color_space_of(space).is_some_and(ColorSpace::is_polar) && is_hue_method(method)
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

fn classify_gradient_stop(v: &CssValue, angular: bool, full_cascade: bool) -> GradientStopKind {
    let Some(items) = space_items(v) else {
        return GradientStopKind::Invalid;
    };
    let is_pos = |p: &CssValue| {
        if angular {
            is_angle_percentage_with(p, full_cascade)
        } else {
            is_grad_lp(p, false, full_cascade)
        }
    };
    match items {
        [only] if is_grad_color(only, full_cascade) => GradientStopKind::ColorStop,
        [only] if is_pos(only) => GradientStopKind::Hint,
        [c, p1] if is_grad_color(c, full_cascade) && is_pos(p1) => GradientStopKind::ColorStop,
        [c, p1, p2] if is_grad_color(c, full_cascade) && is_pos(p1) && is_pos(p2) => {
            GradientStopKind::ColorStop
        }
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

pub(crate) fn is_valid_linear_gradient_prelude(v: &CssValue, full_cascade: bool) -> bool {
    let Some(items) = space_items(v) else {
        return false;
    };
    let Some((has_space, dir_items)) = strip_gradient_color_space(items) else {
        return false;
    };
    match dir_items {
        [] => has_space,
        [ang] => is_gradient_angle_with(ang, full_cascade),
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

fn is_valid_radial_shape_and_size(items: &[CssValue], full_cascade: bool) -> bool {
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
        (Some("circle"), [s]) => is_radial_extent(s) || is_grad_nn_len(s, full_cascade),
        (Some("ellipse"), []) => true,
        (Some("ellipse"), [s]) => is_radial_extent(s),
        (Some("ellipse"), [a, b]) => {
            is_grad_lp(a, true, full_cascade) && is_grad_lp(b, true, full_cascade)
        }
        (None, [s]) => is_radial_extent(s) || is_grad_nn_len(s, full_cascade),
        (None, [a, b]) => is_grad_lp(a, true, full_cascade) && is_grad_lp(b, true, full_cascade),
        _ => false,
    }
}

fn is_valid_gradient_position(pos: &[CssValue], full_cascade: bool) -> bool {
    if pos.is_empty() {
        return false;
    }
    if full_cascade {
        return super::shorthand_bg_font::normalize_position_strict(pos).is_some();
    }
    let refs: Vec<&CssValue> = pos.iter().collect();
    is_valid_position(&refs, false)
}

pub(crate) fn is_valid_radial_gradient_prelude(v: &CssValue, full_cascade: bool) -> bool {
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
        && !is_valid_gradient_position(pos, full_cascade)
    {
        return false;
    }
    if shape_part.is_empty() {
        return has_space || pos_part.is_some();
    }
    is_valid_radial_shape_and_size(shape_part, full_cascade)
}

pub(crate) fn is_valid_conic_gradient_prelude(v: &CssValue, full_cascade: bool) -> bool {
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
        && !is_valid_gradient_position(pos, full_cascade)
    {
        return false;
    }
    match from_part {
        [] => has_space || pos_part.is_some(),
        [from_kw, ang] if as_ident_lower(from_kw).as_deref() == Some("from") => {
            is_gradient_angle_with(ang, full_cascade)
        }
        _ => false,
    }
}

fn is_valid_gradient_stops(stops: &[CssValue], angular: bool, full_cascade: bool) -> bool {
    // CSS Images 4（与参考 Chrome 158 `CSS.supports('background-image', 'linear-gradient(red)') === true`）
    // 允许单色标渐变，仅拒绝空色标列表与非法位置的裸过渡提示。
    if stops.is_empty() {
        return false;
    }
    let mut prev_was_hint = false;
    for (idx, stop) in stops.iter().enumerate() {
        match classify_gradient_stop(stop, angular, full_cascade) {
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

fn is_valid_image_set_option_with(
    opt: &CssValue,
    allow_deferred_src: bool,
    full_cascade: bool,
) -> bool {
    let Some(items) = space_items(opt) else {
        return false;
    };
    let Some((src, rest)) = items.split_first() else {
        return false;
    };
    let src_ok = if allow_deferred_src {
        is_image_set_source_value(src)
    } else {
        is_url_value(src)
            || matches!(src, CssValue::String(_))
            || is_gradient_image_value_with(src, full_cascade)
    };
    if !src_ok || rest.len() > 2 {
        return false;
    }
    let mut saw_res = false;
    let mut saw_type = false;
    for extra in rest {
        if is_resolution_value_with(extra, full_cascade) && !saw_res {
            saw_res = true;
        } else if is_image_set_type_fn(extra, allow_deferred_src) && !saw_type {
            saw_type = true;
        } else {
            return false;
        }
    }
    true
}

fn is_gradient_image_value_with(v: &CssValue, full_cascade: bool) -> bool {
    let CssValue::Function { name, args } = v else {
        return false;
    };
    if args.is_empty() {
        return false;
    }
    match name.to_ascii_lowercase().as_str() {
        "linear-gradient" | "repeating-linear-gradient" => {
            if args.len() >= 2 && is_valid_linear_gradient_prelude(&args[0], full_cascade) {
                is_valid_gradient_stops(&args[1..], false, full_cascade)
            } else {
                is_valid_gradient_stops(args, false, full_cascade)
            }
        }
        "radial-gradient" | "repeating-radial-gradient" => {
            if args.len() >= 2 && is_valid_radial_gradient_prelude(&args[0], full_cascade) {
                is_valid_gradient_stops(&args[1..], false, full_cascade)
            } else {
                is_valid_gradient_stops(args, false, full_cascade)
            }
        }
        "conic-gradient" | "repeating-conic-gradient" => {
            if args.len() >= 2 && is_valid_conic_gradient_prelude(&args[0], full_cascade) {
                is_valid_gradient_stops(&args[1..], true, full_cascade)
            } else {
                is_valid_gradient_stops(args, true, full_cascade)
            }
        }
        _ => false,
    }
}

fn is_image_value_with(v: &CssValue, full_cascade: bool) -> bool {
    is_url_value(v)
        || is_gradient_image_value_with(v, full_cascade)
        || matches!(
            v,
            CssValue::Function { name, args }
                if name.eq_ignore_ascii_case("image-set")
                    && !args.is_empty()
                    && args
                        .iter()
                        .all(|arg| is_valid_image_set_option_with(arg, false, full_cascade))
        )
}

pub(super) fn is_image_value(v: &CssValue) -> bool {
    is_image_value_with(v, false)
}

/// `FULL_CASCADE` 专用图像文法校验（在完整渐变前奏/`image-set()` 结构之上支持 CSS Values 4 单位与数学函数）。
pub(crate) fn is_full_cascade_image_value(v: &CssValue) -> bool {
    is_image_value_with(v, true)
}

/// 校验 CSS UI 4 `cursor` 中允许的 `image-set(...)` 图像源（仅允许 `url()` 或 `<string>`，禁止渐变与嵌套 `image-set()`）。
pub(crate) fn is_valid_cursor_image_set(v: &CssValue) -> bool {
    let CssValue::Function { name, args } = v else {
        return false;
    };
    if !name.eq_ignore_ascii_case("image-set") || args.is_empty() {
        return false;
    }
    args.iter().all(|opt| {
        let Some(items) = space_items(opt) else {
            return false;
        };
        let Some((src, rest)) = items.split_first() else {
            return false;
        };
        if !(is_url_value(src) || matches!(src, CssValue::String(_))) || rest.len() > 2 {
            return false;
        }
        let mut saw_res = false;
        let mut saw_type = false;
        for extra in rest {
            if is_resolution_value_with(extra, true) && !saw_res {
                saw_res = true;
            } else if is_image_set_type_fn(extra, false) && !saw_type {
                saw_type = true;
            } else {
                return false;
            }
        }
        true
    })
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

fn is_valid_cross_fade_arg(arg: &CssValue, in_image_set: bool) -> bool {
    let Some(items) = space_items(arg) else {
        return false;
    };
    let is_src =
        |v: &CssValue| is_deferred_bg_image_value_inner(v, in_image_set) || is_color_value(v);
    match items {
        [only] => is_src(only),
        [a, b] => {
            (is_src(a) && is_cross_fade_percentage(b)) || (is_cross_fade_percentage(a) && is_src(b))
        }
        _ => false,
    }
}

/// 精确 29 位（`u32`）位掩码 NFA 校验含顶层 `var()` 的渐变首段参数，同时跟踪
/// 跨 `var()` 的前奏相位（`<interp>` 色域极性与完成态、线性方向/双轴、径向形状与半径兼容性、
/// 圆锥 `from` 与 `at <position>` 顺序）及经逗号进入后的色标/过渡提示状态。
///
/// 返回 `Some(can_end_with_stop)`；若对任意 `var()` 展开均不可达完整前奏或完整色标则返回 `None`。
fn check_var_gradient_first_arg(items: &[CssValue], kind: GradientKind) -> Option<bool> {
    const START: u32 = 1 << 0;
    // `<color-interpolation-method>`: `in <rect> | in <polar> [<hue-method> hue]?`
    const I_IN: u32 = 1 << 1;
    const I_POLAR: u32 = 1 << 2;
    const I_METHOD: u32 = 1 << 3;
    const I_DONE: u32 = 1 << 4;
    const INTERP_COMPLETE: u32 = I_POLAR | I_DONE;

    // 逗号后的色标与过渡提示状态（`S_FIRST_E` 禁裸提示，`S_NEXT_E` 允许提示）
    const S_FIRST_E: u32 = 1 << 5;
    const S_C: u32 = 1 << 6;
    const S_P1: u32 = 1 << 7;
    const S_P2: u32 = 1 << 8;
    const S_NEXT_E: u32 = 1 << 9;
    const S_HINT: u32 = 1 << 10;
    const STOP_COMPLETE: u32 = S_C | S_P1 | S_P2;

    // Linear 主前奏（位 11..=14）
    const L_TO: u32 = 1 << 11;
    const L_TO_H: u32 = 1 << 12;
    const L_TO_V: u32 = 1 << 13;
    const L_DONE: u32 = 1 << 14;
    const LINEAR_COMPLETE: u32 = L_TO_H | L_TO_V | L_DONE;

    // Conic `from <angle>`（位 11..=12）
    const C_FROM: u32 = 1 << 11;
    const C_AFTER_FROM: u32 = 1 << 12;

    // Radial 形状与尺寸（位 11..=18）
    const R_CIRCLE: u32 = 1 << 11;
    const R_ELLIPSE: u32 = 1 << 12;
    const R_ELLIPSE_1: u32 = 1 << 13;
    const R_EXTENT: u32 = 1 << 14;
    const R_LEN1: u32 = 1 << 15;
    const R_PCT1: u32 = 1 << 16;
    const R_LP2: u32 = 1 << 17;
    const R_DONE: u32 = 1 << 18;
    const RADIAL_SHAPE_COMPLETE: u32 = R_CIRCLE | R_ELLIPSE | R_EXTENT | R_LEN1 | R_LP2 | R_DONE;

    // 共享 2D `<position>`（1/2/4 值，与 `is_valid_position(..., false)` 严格等价，位 19..=28）
    const P_AT: u32 = 1 << 19;
    const P_C1: u32 = 1 << 20;
    const P_H1: u32 = 1 << 21;
    const P_V1: u32 = 1 << 22;
    const P_L1: u32 = 1 << 23;
    const P_H1_L: u32 = 1 << 24;
    const P_V1_L: u32 = 1 << 25;
    const P_H1_L_V: u32 = 1 << 26;
    const P_V1_L_H: u32 = 1 << 27;
    const P_DONE: u32 = 1 << 28;
    const POS_COMPLETE: u32 = P_C1 | P_H1 | P_V1 | P_L1 | P_H1_L | P_DONE;

    let main_complete = match kind {
        GradientKind::Linear => LINEAR_COMPLETE,
        GradientKind::Radial => RADIAL_SHAPE_COMPLETE | POS_COMPLETE,
        GradientKind::Conic => C_AFTER_FROM | POS_COMPLETE,
    };

    let run_order = |interp_first: bool| -> (bool, bool) {
        let interp_entry = if interp_first { START } else { main_complete };
        let main_entry = if interp_first {
            START | INTERP_COMPLETE
        } else {
            START
        };
        let prelude_complete = if interp_first {
            INTERP_COMPLETE | main_complete
        } else {
            INTERP_COMPLETE
        };
        let at_entry = match kind {
            GradientKind::Linear => 0,
            GradientKind::Radial => main_entry | RADIAL_SHAPE_COMPLETE,
            GradientKind::Conic => main_entry | C_AFTER_FROM,
        };

        let step_any = |m: u32| -> u32 {
            let mut out = 0u32;
            // Interp 边
            if m & interp_entry != 0 {
                out |= I_IN;
            }
            if m & I_IN != 0 {
                out |= I_POLAR | I_DONE;
            }
            if m & I_POLAR != 0 {
                out |= I_METHOD;
            }
            if m & I_METHOD != 0 {
                out |= I_DONE;
            }
            // Kind 主前奏边
            match kind {
                GradientKind::Linear => {
                    if m & main_entry != 0 {
                        out |= L_TO | L_DONE;
                    }
                    if m & L_TO != 0 {
                        out |= L_TO_H | L_TO_V;
                    }
                    if m & (L_TO_H | L_TO_V) != 0 {
                        out |= L_DONE;
                    }
                }
                GradientKind::Radial => {
                    if m & main_entry != 0 {
                        out |= R_CIRCLE | R_ELLIPSE | R_EXTENT | R_LEN1 | R_PCT1;
                    }
                    if m & R_CIRCLE != 0 {
                        out |= R_DONE;
                    }
                    if m & R_ELLIPSE != 0 {
                        out |= R_DONE | R_ELLIPSE_1;
                    }
                    if m & R_ELLIPSE_1 != 0 {
                        out |= R_DONE;
                    }
                    if m & R_EXTENT != 0 {
                        out |= R_DONE;
                    }
                    if m & R_LEN1 != 0 {
                        out |= R_DONE | R_LP2;
                    }
                    if m & R_PCT1 != 0 {
                        out |= R_LP2;
                    }
                    if m & R_LP2 != 0 {
                        out |= R_DONE;
                    }
                }
                GradientKind::Conic => {
                    if m & main_entry != 0 {
                        out |= C_FROM;
                    }
                    if m & C_FROM != 0 {
                        out |= C_AFTER_FROM;
                    }
                }
            }
            // 共享 `at <position>` 边（仅 Radial / Conic）
            if at_entry != 0 {
                if m & at_entry != 0 {
                    out |= P_AT;
                }
                if m & P_AT != 0 {
                    out |= P_C1 | P_H1 | P_V1 | P_L1;
                }
                if m & (P_C1 | P_L1) != 0 {
                    out |= P_DONE;
                }
                if m & P_H1 != 0 {
                    out |= P_DONE | P_H1_L;
                }
                if m & P_V1 != 0 {
                    out |= P_DONE | P_V1_L;
                }
                if m & P_H1_L != 0 {
                    out |= P_H1_L_V;
                }
                if m & P_V1_L != 0 {
                    out |= P_V1_L_H;
                }
                if m & (P_H1_L_V | P_V1_L_H) != 0 {
                    out |= P_DONE;
                }
            }
            // 经 `var()` 注入逗号转入色标态及色标内推进边
            if m & prelude_complete != 0 {
                out |= S_FIRST_E;
            }
            if m & S_FIRST_E != 0 {
                out |= S_C;
            }
            if m & S_NEXT_E != 0 {
                out |= S_C | S_HINT;
            }
            if m & S_C != 0 {
                out |= S_P1 | S_NEXT_E;
            }
            if m & S_P1 != 0 {
                out |= S_P2 | S_NEXT_E;
            }
            if m & S_P2 != 0 {
                out |= S_NEXT_E;
            }
            if m & S_HINT != 0 {
                out |= S_FIRST_E;
            }
            out
        };

        let var_closure = |mut m: u32| -> u32 {
            loop {
                let next = m | step_any(m);
                if next == m {
                    return m;
                }
                m = next;
            }
        };

        let mut state: u32 = if interp_first {
            START | S_FIRST_E
        } else {
            START
        };
        for tok in items {
            if matches!(tok, CssValue::Var { .. }) {
                state = var_closure(state);
                continue;
            }
            let ident = as_ident_lower(tok);
            let kw = ident.as_deref();
            let mut next = 0u32;

            // 1. Interp 词法推进
            if state & interp_entry != 0 && kw == Some("in") {
                next |= I_IN;
            }
            if state & I_IN != 0
                && let Some(cs) = color_space_of(tok)
            {
                next |= if cs.is_polar() { I_POLAR } else { I_DONE };
            }
            if state & I_POLAR != 0 && is_hue_method(tok) {
                next |= I_METHOD;
            }
            if state & I_METHOD != 0 && kw == Some("hue") {
                next |= I_DONE;
            }

            // 2. Kind 主前奏推进
            match kind {
                GradientKind::Linear => {
                    if state & main_entry != 0 {
                        if kw == Some("to") {
                            next |= L_TO;
                        }
                        if is_gradient_angle(tok) {
                            next |= L_DONE;
                        }
                    }
                    if state & L_TO != 0 {
                        if is_horiz_side(tok) {
                            next |= L_TO_H;
                        }
                        if is_vert_side(tok) {
                            next |= L_TO_V;
                        }
                    }
                    if state & L_TO_H != 0 && is_vert_side(tok) {
                        next |= L_DONE;
                    }
                    if state & L_TO_V != 0 && is_horiz_side(tok) {
                        next |= L_DONE;
                    }
                }
                GradientKind::Radial => {
                    let is_ext = is_radial_extent(tok);
                    let is_nn_len = is_non_negative_length_value(tok);
                    let is_nn_lp = is_non_negative_length_percentage(tok);
                    if state & main_entry != 0 {
                        if kw == Some("circle") {
                            next |= R_CIRCLE;
                        }
                        if kw == Some("ellipse") {
                            next |= R_ELLIPSE;
                        }
                        if is_ext {
                            next |= R_EXTENT;
                        }
                        if is_nn_len {
                            next |= R_LEN1;
                        } else if is_nn_lp {
                            next |= R_PCT1;
                        }
                    }
                    if state & R_CIRCLE != 0 && (is_ext || is_nn_len) {
                        next |= R_DONE;
                    }
                    if state & R_ELLIPSE != 0 {
                        if is_ext {
                            next |= R_DONE;
                        }
                        if is_nn_lp {
                            next |= R_ELLIPSE_1;
                        }
                    }
                    if state & R_ELLIPSE_1 != 0 && is_nn_lp {
                        next |= R_DONE;
                    }
                    if state & R_EXTENT != 0 && matches!(kw, Some("circle" | "ellipse")) {
                        next |= R_DONE;
                    }
                    if state & R_LEN1 != 0 {
                        if kw == Some("circle") {
                            next |= R_DONE;
                        }
                        if is_nn_lp {
                            next |= R_LP2;
                        }
                    }
                    if state & R_PCT1 != 0 && is_nn_lp {
                        next |= R_LP2;
                    }
                    if state & R_LP2 != 0 && kw == Some("ellipse") {
                        next |= R_DONE;
                    }
                }
                GradientKind::Conic => {
                    if state & main_entry != 0 && kw == Some("from") {
                        next |= C_FROM;
                    }
                    if state & C_FROM != 0 && is_gradient_angle(tok) {
                        next |= C_AFTER_FROM;
                    }
                }
            }

            // 3. 共享 `at <position>` 推进
            if at_entry != 0 {
                if state & at_entry != 0 && kw == Some("at") {
                    next |= P_AT;
                }
                let is_center = kw == Some("center");
                let is_h = is_horiz_side(tok);
                let is_v = is_vert_side(tok);
                let is_lp = is_length_percentage(tok);
                if state & P_AT != 0 {
                    if is_center {
                        next |= P_C1;
                    }
                    if is_h {
                        next |= P_H1;
                    }
                    if is_v {
                        next |= P_V1;
                    }
                    if is_lp {
                        next |= P_L1;
                    }
                }
                if state & P_C1 != 0 && (is_center || is_h || is_v || is_lp) {
                    next |= P_DONE;
                }
                if state & P_H1 != 0 {
                    if is_center || is_v {
                        next |= P_DONE;
                    }
                    if is_lp {
                        next |= P_H1_L;
                    }
                }
                if state & P_V1 != 0 {
                    if is_center || is_h {
                        next |= P_DONE;
                    }
                    if is_lp {
                        next |= P_V1_L;
                    }
                }
                if state & P_L1 != 0 && (is_center || is_v || is_lp) {
                    next |= P_DONE;
                }
                if state & P_H1_L != 0 && is_v {
                    next |= P_H1_L_V;
                }
                if state & P_V1_L != 0 && is_h {
                    next |= P_V1_L_H;
                }
                if state & (P_H1_L_V | P_V1_L_H) != 0 && is_lp {
                    next |= P_DONE;
                }
            }

            // 4. 色标与过渡提示推进
            if is_color_value(tok) && state & (S_FIRST_E | S_NEXT_E) != 0 {
                next |= S_C;
            }
            if is_gradient_stop_pos(tok, kind) {
                if state & S_NEXT_E != 0 {
                    next |= S_HINT;
                }
                if state & S_C != 0 {
                    next |= S_P1;
                }
                if state & S_P1 != 0 {
                    next |= S_P2;
                }
            }

            state = next;
            if state == 0 {
                return (false, false);
            }
        }
        (state & prelude_complete != 0, state & STOP_COMPLETE != 0)
    };

    let (p1, s1) = run_order(true);
    let (p2, s2) = run_order(false);
    let prelude_ok = p1 || p2;
    let stop_ok = s1 || s2;
    (prelude_ok || stop_ok).then_some(stop_ok)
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

/// 校验含顶层 `var()` 的渐变参数段并返回 `Some(can_end_with_stop)`：
/// - 首段（`is_first == true`）使用精确 29 位 NFA 联合校验前奏与色标可达性；
/// - 后续色标段（`is_first == false`）按 `var()` 切分连续固定片段执行色标/提示校验。
fn check_var_gradient_arg(
    arg: &CssValue,
    kind: GradientKind,
    is_first: bool,
    can_start_with_hint: bool,
) -> Option<bool> {
    let items = space_items(arg)?;
    if is_first {
        return check_var_gradient_first_arg(items, kind);
    }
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
        if !is_valid_stop_run(
            &items[start..idx],
            kind,
            preceded_by_var,
            can_start_with_hint,
        ) {
            return None;
        }
    }
    Some(true)
}

fn is_image_set_source_value(v: &CssValue) -> bool {
    if is_url_value(v) || matches!(v, CssValue::String(_)) {
        return true;
    }
    // CSS Images 4 禁止 `image-set()` 在任意深度嵌套自身（包括经 `cross-fade()` 间接嵌套）。
    is_deferred_bg_image_value_inner(v, true)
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
            } else if is_resolution_value_with(tok, false) {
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

fn is_deferred_bg_image_value_inner(v: &CssValue, in_image_set: bool) -> bool {
    if in_image_set
        && matches!(
            v,
            CssValue::Function { name, .. } if name.eq_ignore_ascii_case("image-set")
        )
    {
        return false;
    }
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
                GradientKind::Linear => is_valid_linear_gradient_prelude(arg, false),
                GradientKind::Radial => is_valid_radial_gradient_prelude(arg, false),
                GradientKind::Conic => is_valid_conic_gradient_prelude(arg, false),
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
                match classify_gradient_stop(arg, angular, false) {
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
                is_valid_image_set_option_with(arg, true, false)
            }
        }),
        "cross-fade" => args
            .iter()
            .all(|arg| is_valid_cross_fade_arg(arg, in_image_set)),
        _ => false,
    }
}

/// 校验 S03 生产档位允许的 CSS 渐变图像函数（`linear`/`radial`/`conic` 及其 `repeating-*` 变体，
/// 含顶层 `var()` 展开场景），拒绝 `url()`、`image-set()` 与 `cross-fade()`。
pub(super) fn is_supported_gradient_image_value(v: &CssValue) -> bool {
    let CssValue::Function { name, .. } = v else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    if !matches!(
        lower.as_str(),
        "linear-gradient"
            | "repeating-linear-gradient"
            | "radial-gradient"
            | "repeating-radial-gradient"
            | "conic-gradient"
            | "repeating-conic-gradient"
    ) {
        return false;
    }
    is_gradient_image_value_with(v, false) || is_deferred_bg_image_value_inner(v, false)
}

#[allow(dead_code)]
pub(super) fn is_deferred_bg_image_value(v: &CssValue) -> bool {
    is_deferred_bg_image_value_inner(v, false)
}
