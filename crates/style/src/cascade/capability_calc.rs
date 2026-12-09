//! S01 能力矩阵的 `calc()` / `min()` / `max()` / `clamp()` 静态量纲类型校验。
//!
//! 防止类型不匹配的数学表达式（如 `width: calc(1px * 2px)`、`width: calc(1px + 2)`、
//! `transition-duration: calc(1px)`、`opacity: calc(1px)`、`width: calc(10cqw)` 或
//! `@media (width >= calc(var(--bp)))`）借 `CssValue::Calc(_)` 绕过 S01 准入检查。

use zenui_css::lexer::{CssToken, tokenize};
use zenui_css::value::{CalcExpr, CssColor, CssValue, ListSeparator, Unit};

/// 调用点期望的 CSS 数学表达式结果类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CalcExpected {
    /// 纯长度（如 `border-width`、`outline-offset`、`@media (width >= ...)`）。
    Length,
    /// 长度或百分比（如 `width`、`padding`、`translate`、网格轨道宽度）。
    LengthPercentage,
    /// 纯无单位数值（如 `z-index`、`flex-grow`、`font-weight`、`cubic-bezier` 参数）。
    Number,
    /// 无单位数值或百分比（如 `opacity`、`scale`、颜色通道）。
    NumberPercentage,
    /// 角度（如 `rotate`、`skew`、色相角）。
    Angle,
    /// 时间（如 `transition-duration`、`transition` 简写中的时长）。
    Time,
    /// 纯百分比（如 `color-mix()` 混合比例）。
    Percentage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CalcType {
    Number,
    Percentage,
    NumberPercentage,
    Length,
    LengthPercentage,
    Angle,
    Time,
    /// 含 `var(...)`，具体单位在 resolve 阶段展开后确定。
    Dynamic,
}

/// 校验单个 `CalcExpr` 是否合法且结果类型满足 `expected`。
///
/// 当 `allow_var` 为 `false`（如 `@media` / `@container` 条件）时拒绝任何 `var(...)`。
pub(super) fn check_calc_type(expr: &CalcExpr, expected: CalcExpected, allow_var: bool) -> bool {
    let Some(ty) = infer_calc_type(expr, allow_var) else {
        return false;
    };
    matches_expected(ty, expected)
}

/// 校验 `@media` / `@container` 中的纯长度值（禁止 `var(...)` 与非法单位/类型的 `calc()`）。
pub(super) fn is_static_length_value(v: &CssValue) -> bool {
    match v {
        CssValue::Dimension { value, unit } => value.is_finite() && is_length_unit(unit),
        CssValue::Number(n) => *n == 0.0,
        CssValue::Calc(expr) => check_calc_type(expr, CalcExpected::Length, false),
        _ => false,
    }
}

fn matches_expected(ty: CalcType, expected: CalcExpected) -> bool {
    match expected {
        CalcExpected::Length => matches!(ty, CalcType::Length | CalcType::Dynamic),
        CalcExpected::LengthPercentage => matches!(
            ty,
            CalcType::Length
                | CalcType::Percentage
                | CalcType::LengthPercentage
                | CalcType::Dynamic
        ),
        CalcExpected::Number => matches!(ty, CalcType::Number | CalcType::Dynamic),
        CalcExpected::NumberPercentage => matches!(
            ty,
            CalcType::Number
                | CalcType::Percentage
                | CalcType::NumberPercentage
                | CalcType::Dynamic
        ),
        CalcExpected::Angle => matches!(ty, CalcType::Angle | CalcType::Dynamic),
        CalcExpected::Time => matches!(ty, CalcType::Time | CalcType::Dynamic),
        CalcExpected::Percentage => matches!(ty, CalcType::Percentage | CalcType::Dynamic),
    }
}

fn combine_additive(a: CalcType, b: CalcType) -> Option<CalcType> {
    use CalcType as T;
    match (a, b) {
        (T::Dynamic, x) | (x, T::Dynamic) => Some(x),
        (T::Number, T::Number) => Some(T::Number),
        (T::Percentage, T::Percentage) => Some(T::Percentage),
        (T::Length, T::Length) => Some(T::Length),
        (T::Angle, T::Angle) => Some(T::Angle),
        (T::Time, T::Time) => Some(T::Time),
        (T::Length, T::Percentage)
        | (T::Percentage, T::Length)
        | (T::LengthPercentage, T::Length | T::Percentage | T::LengthPercentage)
        | (T::Length | T::Percentage, T::LengthPercentage) => Some(T::LengthPercentage),
        (T::Number, T::Percentage)
        | (T::Percentage, T::Number)
        | (T::NumberPercentage, T::Number | T::Percentage | T::NumberPercentage)
        | (T::Number | T::Percentage, T::NumberPercentage) => Some(T::NumberPercentage),
        _ => None,
    }
}

#[derive(Clone, Debug)]
enum ConstCalcVal<'a> {
    Scalar(f64),
    Dim(f64, Option<&'a Unit>),
}

impl ConstCalcVal<'_> {
    fn raw_value(&self) -> f64 {
        match *self {
            Self::Scalar(v) | Self::Dim(v, _) => v,
        }
    }
}

fn eval_const_calc_val(expr: &CalcExpr) -> Option<ConstCalcVal<'_>> {
    use ConstCalcVal as V;
    match expr {
        CalcExpr::Number(n) => Some(V::Scalar(*n)),
        CalcExpr::Percentage(p) => Some(V::Dim(*p, None)),
        CalcExpr::Dimension { value, unit } => Some(V::Dim(*value, Some(unit))),
        CalcExpr::Neg(a) => Some(match eval_const_calc_val(a)? {
            V::Scalar(v) => V::Scalar(-v),
            V::Dim(v, u) => V::Dim(-v, u),
        }),
        CalcExpr::Add(a, b) => match (eval_const_calc_val(a)?, eval_const_calc_val(b)?) {
            (V::Scalar(x), V::Scalar(y)) => Some(V::Scalar(x + y)),
            (V::Dim(x, u1), V::Dim(y, u2)) if u1 == u2 => Some(V::Dim(x + y, u1)),
            _ => None,
        },
        CalcExpr::Sub(a, b) => match (eval_const_calc_val(a)?, eval_const_calc_val(b)?) {
            (V::Scalar(x), V::Scalar(y)) => Some(V::Scalar(x - y)),
            (V::Dim(x, u1), V::Dim(y, u2)) if u1 == u2 => Some(V::Dim(x - y, u1)),
            _ => None,
        },
        CalcExpr::Mul(a, b) => match (eval_const_calc_val(a)?, eval_const_calc_val(b)?) {
            (V::Scalar(x), V::Scalar(y)) => Some(V::Scalar(x * y)),
            (V::Scalar(s), V::Dim(d, u)) | (V::Dim(d, u), V::Scalar(s)) => Some(V::Dim(s * d, u)),
            _ => None,
        },
        CalcExpr::Div(a, b) => match (eval_const_calc_val(a)?, eval_const_calc_val(b)?) {
            (V::Scalar(x), V::Scalar(y)) if y != 0.0 => Some(V::Scalar(x / y)),
            (V::Dim(d, u), V::Scalar(y)) if y != 0.0 => Some(V::Dim(d / y, u)),
            _ => None,
        },
        CalcExpr::Min(xs) => {
            let mut iter = xs.iter();
            let first = eval_const_calc_val(iter.next()?)?;
            match first {
                V::Scalar(mut acc) => {
                    for x in iter {
                        let V::Scalar(v) = eval_const_calc_val(x)? else {
                            return None;
                        };
                        acc = if acc.is_nan() || v.is_nan() {
                            f64::NAN
                        } else {
                            acc.min(v)
                        };
                    }
                    Some(V::Scalar(acc))
                }
                V::Dim(mut acc, u) => {
                    for x in iter {
                        let V::Dim(v, u2) = eval_const_calc_val(x)? else {
                            return None;
                        };
                        if u2 != u {
                            return None;
                        }
                        acc = if acc.is_nan() || v.is_nan() {
                            f64::NAN
                        } else {
                            acc.min(v)
                        };
                    }
                    Some(V::Dim(acc, u))
                }
            }
        }
        CalcExpr::Max(xs) => {
            let mut iter = xs.iter();
            let first = eval_const_calc_val(iter.next()?)?;
            match first {
                V::Scalar(mut acc) => {
                    for x in iter {
                        let V::Scalar(v) = eval_const_calc_val(x)? else {
                            return None;
                        };
                        acc = if acc.is_nan() || v.is_nan() {
                            f64::NAN
                        } else {
                            acc.max(v)
                        };
                    }
                    Some(V::Scalar(acc))
                }
                V::Dim(mut acc, u) => {
                    for x in iter {
                        let V::Dim(v, u2) = eval_const_calc_val(x)? else {
                            return None;
                        };
                        if u2 != u {
                            return None;
                        }
                        acc = if acc.is_nan() || v.is_nan() {
                            f64::NAN
                        } else {
                            acc.max(v)
                        };
                    }
                    Some(V::Dim(acc, u))
                }
            }
        }
        CalcExpr::Clamp(a, b, c) => match (
            eval_const_calc_val(a)?,
            eval_const_calc_val(b)?,
            eval_const_calc_val(c)?,
        ) {
            (V::Scalar(lo), V::Scalar(val), V::Scalar(hi)) => {
                if lo.is_nan() || val.is_nan() || hi.is_nan() {
                    Some(V::Scalar(f64::NAN))
                } else {
                    Some(V::Scalar(lo.max(val.min(hi))))
                }
            }
            (V::Dim(lo, u1), V::Dim(val, u2), V::Dim(hi, u3)) if u1 == u2 && u2 == u3 => {
                if lo.is_nan() || val.is_nan() || hi.is_nan() {
                    Some(V::Dim(f64::NAN, u1))
                } else {
                    Some(V::Dim(lo.max(val.min(hi)), u1))
                }
            }
            _ => None,
        },
        CalcExpr::Var { .. } => None,
    }
}

fn eval_const_scalar(expr: &CalcExpr, allow_percentage: bool) -> Option<f64> {
    match expr {
        CalcExpr::Number(n) if !n.is_nan() => Some(*n),
        CalcExpr::Percentage(p) if allow_percentage && !p.is_nan() => Some(*p / 100.0),
        CalcExpr::Neg(a) => Some(-eval_const_scalar(a, allow_percentage)?),
        CalcExpr::Add(a, b) => {
            Some(eval_const_scalar(a, allow_percentage)? + eval_const_scalar(b, allow_percentage)?)
        }
        CalcExpr::Sub(a, b) => {
            Some(eval_const_scalar(a, allow_percentage)? - eval_const_scalar(b, allow_percentage)?)
        }
        CalcExpr::Mul(a, b) => {
            Some(eval_const_scalar(a, allow_percentage)? * eval_const_scalar(b, allow_percentage)?)
        }
        CalcExpr::Div(a, b) => {
            let rhs = eval_const_scalar(b, allow_percentage)?;
            if rhs == 0.0 {
                None
            } else {
                Some(eval_const_scalar(a, allow_percentage)? / rhs)
            }
        }
        CalcExpr::Min(xs) => {
            let mut acc = f64::INFINITY;
            for x in xs {
                let v = eval_const_scalar(x, allow_percentage)?;
                if v.is_nan() {
                    return Some(f64::NAN);
                }
                acc = acc.min(v);
            }
            Some(acc)
        }
        CalcExpr::Max(xs) => {
            let mut acc = f64::NEG_INFINITY;
            for x in xs {
                let v = eval_const_scalar(x, allow_percentage)?;
                if v.is_nan() {
                    return Some(f64::NAN);
                }
                acc = acc.max(v);
            }
            Some(acc)
        }
        CalcExpr::Clamp(a, b, c) => {
            let lo = eval_const_scalar(a, allow_percentage)?;
            let val = eval_const_scalar(b, allow_percentage)?;
            let hi = eval_const_scalar(c, allow_percentage)?;
            if lo.is_nan() || val.is_nan() || hi.is_nan() {
                return Some(f64::NAN);
            }
            Some(lo.max(val.min(hi)))
        }
        _ => None,
    }
}

pub(super) fn eval_const_number(expr: &CalcExpr) -> Option<f64> {
    eval_const_scalar(expr, false)
}

fn eval_const_number_or_percentage(expr: &CalcExpr) -> Option<f64> {
    eval_const_scalar(expr, true)
}

/// 按 CSS Values 4 整数舍入规则（半数向正无穷舍入，避免 `0.5 - 1 ULP` 偏移）将有限数值转为整数。
fn css_round_int(v: f64) -> f64 {
    if v.fract().abs() == 0.5 {
        v.ceil()
    } else {
        v.round()
    }
}

/// 校验无量纲数上下文中的 `calc()`：要求类型为无量纲数，且常量求值结果必须有限（动态 `var()` 放行）。
pub(super) fn is_finite_calc_number(expr: &CalcExpr) -> bool {
    check_calc_type(expr, CalcExpected::Number, true)
        && eval_const_number(expr).is_none_or(f64::is_finite)
}

/// 校验整数上下文中的 `calc()`：要求类型为无量纲数；若为常量表达式，则必须有限且满足调用方约束（动态 `var()` 放行）。
pub(super) fn is_valid_calc_integer(expr: &CalcExpr, predicate: impl Fn(f64) -> bool) -> bool {
    check_calc_type(expr, CalcExpected::Number, true)
        && eval_const_number(expr).is_none_or(|v| v.is_finite() && predicate(css_round_int(v)))
}

fn infer_calc_type(expr: &CalcExpr, allow_var: bool) -> Option<CalcType> {
    use CalcType as T;
    let ty = match expr {
        // 允许 `infinity` / `-infinity`（如 `rounded-full` 的 `calc(infinity * 1px)`），仅拒绝 `NaN`。
        CalcExpr::Number(n) => (!n.is_nan()).then_some(T::Number),
        CalcExpr::Percentage(p) => p.is_finite().then_some(T::Percentage),
        CalcExpr::Dimension { value, unit } => {
            if !value.is_finite() {
                return None;
            }
            if is_length_unit(unit) {
                Some(T::Length)
            } else if is_angle_unit(unit) {
                Some(T::Angle)
            } else if is_time_unit(unit) {
                Some(T::Time)
            } else {
                None
            }
        }
        CalcExpr::Var { .. } => allow_var.then_some(T::Dynamic),
        CalcExpr::Neg(inner) => infer_calc_type(inner, allow_var),
        CalcExpr::Add(a, b) | CalcExpr::Sub(a, b) => {
            let ta = infer_calc_type(a, allow_var)?;
            let tb = infer_calc_type(b, allow_var)?;
            combine_additive(ta, tb)
        }
        CalcExpr::Mul(a, b) => {
            let ta = infer_calc_type(a, allow_var)?;
            let tb = infer_calc_type(b, allow_var)?;
            match (ta, tb) {
                (T::Number, x) | (x, T::Number) => Some(x),
                (T::Dynamic, x) | (x, T::Dynamic) => Some(x),
                _ => None,
            }
        }
        CalcExpr::Div(a, b) => {
            let ta = infer_calc_type(a, allow_var)?;
            let tb = infer_calc_type(b, allow_var)?;
            if matches!(eval_const_number(b), Some(v) if v == 0.0) {
                return None;
            }
            match tb {
                T::Number | T::Dynamic => Some(ta),
                _ => None,
            }
        }
        CalcExpr::Min(items) | CalcExpr::Max(items) => {
            let mut iter = items.iter();
            let mut acc = infer_calc_type(iter.next()?, allow_var)?;
            for item in iter {
                let next = infer_calc_type(item, allow_var)?;
                acc = combine_additive(acc, next)?;
            }
            Some(acc)
        }
        CalcExpr::Clamp(a, b, c) => {
            let ta = infer_calc_type(a, allow_var)?;
            let tb = infer_calc_type(b, allow_var)?;
            let tc = infer_calc_type(c, allow_var)?;
            combine_additive(combine_additive(ta, tb)?, tc)
        }
    }?;
    // 拒绝常量算术产生的 `NaN`（如 `(infinity - infinity) * 1px` 或 `0 * infinity * 1px`），同时放行 `calc(infinity * 1px)`。
    if eval_const_calc_val(expr).is_some_and(|v| v.raw_value().is_nan()) {
        return None;
    }
    Some(ty)
}

/// S01 放行绝对长度、根/元素字号（`rem`/`em`）与视口长度；依赖字体度量的单位
/// （`ch`/`ex`/`cap`/`ic`/`lh`/`rlh`）留待后续字体度量接入。
pub(super) fn is_length_unit(unit: &Unit) -> bool {
    matches!(
        unit,
        Unit::Px
            | Unit::Pt
            | Unit::Rem
            | Unit::Em
            | Unit::Vw
            | Unit::Vh
            | Unit::Dvw
            | Unit::Dvh
            | Unit::Svw
            | Unit::Svh
            | Unit::Lvw
            | Unit::Lvh
    ) || matches!(
        unit,
        Unit::Other(u)
            if matches!(
                u.as_str(),
                "cm" | "mm"
                    | "q"
                    | "in"
                    | "pc"
                    | "vmin"
                    | "vmax"
                    | "svmin"
                    | "svmax"
                    | "lvmin"
                    | "lvmax"
                    | "dvmin"
                    | "dvmax"
            )
    )
}

pub(super) fn is_angle_unit(unit: &Unit) -> bool {
    matches!(unit, Unit::Deg | Unit::Rad | Unit::Turn | Unit::Grad)
}

pub(super) fn is_time_unit(unit: &Unit) -> bool {
    matches!(unit, Unit::S | Unit::Ms)
}

pub(super) fn is_angle_value(v: &CssValue) -> bool {
    match v {
        CssValue::Dimension { value, unit } => value.is_finite() && is_angle_unit(unit),
        CssValue::Calc(expr) => check_calc_type(expr, CalcExpected::Angle, true),
        CssValue::Var { .. } => true,
        _ => false,
    }
}

pub(super) fn is_length_value(v: &CssValue) -> bool {
    match v {
        CssValue::Dimension { value, unit } => value.is_finite() && is_length_unit(unit),
        CssValue::Number(n) => *n == 0.0,
        CssValue::Calc(expr) => check_calc_type(expr, CalcExpected::Length, true),
        CssValue::Var { .. } => true,
        _ => false,
    }
}

/// 按 CSS Values & Units Level 4 范围检查规则：直接负长度在解析期非法，
/// 而数学函数（如 `calc(-1px)`）在解析期合法并在使用值阶段夹紧到 `0`。
pub(super) fn is_non_negative_length_value(v: &CssValue) -> bool {
    match v {
        CssValue::Dimension { value, unit } => {
            value.is_finite() && *value >= 0.0 && is_length_unit(unit)
        }
        CssValue::Number(n) => *n == 0.0,
        CssValue::Calc(expr) => check_calc_type(expr, CalcExpected::Length, true),
        CssValue::Var { .. } => true,
        _ => false,
    }
}

pub(super) fn is_length_percentage(v: &CssValue) -> bool {
    match v {
        CssValue::Percentage(p) => p.is_finite(),
        CssValue::Calc(expr) => check_calc_type(expr, CalcExpected::LengthPercentage, true),
        other => is_length_value(other),
    }
}

pub(super) fn is_non_negative_length_percentage(v: &CssValue) -> bool {
    match v {
        CssValue::Percentage(p) => p.is_finite() && *p >= 0.0,
        CssValue::Calc(expr) => check_calc_type(expr, CalcExpected::LengthPercentage, true),
        other => is_non_negative_length_value(other),
    }
}

pub(super) fn as_ident_lower(v: &CssValue) -> Option<String> {
    match v {
        CssValue::Ident(s) => Some(s.to_ascii_lowercase()),
        _ => None,
    }
}

pub(super) fn space_items(v: &CssValue) -> Option<&[CssValue]> {
    match v {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        } => Some(items.as_slice()),
        CssValue::List {
            separator: ListSeparator::Comma,
            ..
        }
        | CssValue::Empty => None,
        other => Some(std::slice::from_ref(other)),
    }
}

fn is_color_num_pct_channel(v: &CssValue) -> bool {
    matches!(v, CssValue::Number(n) if n.is_finite())
        || matches!(v, CssValue::Percentage(p) if p.is_finite())
        || matches!(
            v,
            CssValue::Calc(expr)
                if check_calc_type(expr, CalcExpected::NumberPercentage, true)
                    && eval_const_number_or_percentage(expr).is_none_or(f64::is_finite)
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
                if (check_calc_type(expr, CalcExpected::Angle, true)
                    && eval_const_calc_val(expr).is_none_or(|c| c.raw_value().is_finite()))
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

pub(super) fn is_color_value(v: &CssValue) -> bool {
    let check_opt_alpha = |a: Option<&CssValue>| a.is_none_or(is_color_num_pct_channel);
    let check_opt_mix_pct = |p: Option<&CssValue>| {
        p.is_none_or(|v| {
            matches!(v, CssValue::Percentage(pct) if pct.is_finite())
                || matches!(v, CssValue::Var { .. })
                || matches!(
                    v,
                    CssValue::Calc(e)
                        if check_calc_type(e, CalcExpected::Percentage, true)
                            && eval_const_number_or_percentage(e).is_none_or(f64::is_finite)
                )
        })
    };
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
        CssValue::Function { name, args } => match name.to_ascii_lowercase().as_str() {
            "oklab" | "lab" => check_three_channel_fn(
                args,
                is_color_num_pct_channel,
                is_color_num_pct_channel,
                is_color_num_pct_channel,
            ),
            "lch" => check_three_channel_fn(
                args,
                is_color_num_pct_channel,
                is_color_num_pct_channel,
                is_color_angle_num_channel,
            ),
            "hwb" => check_three_channel_fn(
                args,
                is_color_angle_num_channel,
                is_color_num_pct_channel,
                is_color_num_pct_channel,
            ),
            "color" => {
                let [single] = args.as_slice() else {
                    return false;
                };
                let Some(items) = space_items(single) else {
                    return false;
                };
                let valid_space = |s: &CssValue| {
                    matches!(
                        as_ident_lower(s).as_deref(),
                        Some(
                            "srgb"
                                | "srgb-linear"
                                | "display-p3"
                                | "a98-rgb"
                                | "prophoto-rgb"
                                | "rec2020"
                                | "xyz"
                                | "xyz-d50"
                                | "xyz-d65"
                        )
                    )
                };
                match items {
                    [space, a, b, c] => {
                        valid_space(space)
                            && is_color_num_pct_channel(a)
                            && is_color_num_pct_channel(b)
                            && is_color_num_pct_channel(c)
                    }
                    [space, a, b, c, CssValue::Delim('/'), alpha] => {
                        valid_space(space)
                            && is_color_num_pct_channel(a)
                            && is_color_num_pct_channel(b)
                            && is_color_num_pct_channel(c)
                            && is_color_num_pct_channel(alpha)
                    }
                    _ => false,
                }
            }
            "light-dark" => args.len() == 2 && is_color_value(&args[0]) && is_color_value(&args[1]),
            _ => false,
        },
        _ => false,
    }
}

pub(super) fn is_border_width_token(v: &CssValue) -> bool {
    is_non_negative_length_value(v)
        || matches!(
            as_ident_lower(v).as_deref(),
            Some("thin" | "medium" | "thick")
        )
}

pub(super) fn is_finite_number(v: &CssValue) -> bool {
    matches!(v, CssValue::Number(n) if n.is_finite())
        || matches!(v, CssValue::Calc(expr) if is_finite_calc_number(expr))
        || matches!(v, CssValue::Var { .. })
}

pub(super) fn is_number_or_percentage(v: &CssValue) -> bool {
    matches!(v, CssValue::Number(n) if n.is_finite())
        || matches!(v, CssValue::Percentage(p) if p.is_finite())
        || matches!(
            v,
            CssValue::Calc(expr)
                if check_calc_type(expr, CalcExpected::NumberPercentage, true)
                    && eval_const_number_or_percentage(expr).is_none_or(f64::is_finite)
        )
        || matches!(v, CssValue::Var { .. })
}

pub(super) fn is_integer_value(v: &CssValue) -> bool {
    matches!(v, CssValue::Number(n) if n.is_finite() && n.fract() == 0.0)
        || matches!(v, CssValue::Calc(expr) if is_valid_calc_integer(expr, |_| true))
        || matches!(v, CssValue::Var { .. })
}

/// 校验声明原文顶层（不含 `calc(...)`/`var(...)` 内部）的所有数字词法单元均为 `<integer>`
/// （不含小数点或科学计数法，如拒绝 `2.0` / `1e2`，放行 `2` / `-1` / `calc(2.0)`）。
pub(super) fn top_level_numbers_are_integers(raw_value: &str) -> bool {
    let Ok(tokens) = tokenize(raw_value) else {
        return false;
    };
    let mut depth = 0usize;
    for tok in &tokens {
        match tok.token {
            CssToken::LeftParen
            | CssToken::Function(_)
            | CssToken::LeftBracket
            | CssToken::LeftBrace => depth += 1,
            CssToken::RightParen | CssToken::RightBracket | CssToken::RightBrace => {
                depth = depth.saturating_sub(1);
            }
            CssToken::Number { is_int: false, .. } if depth == 0 => return false,
            _ => {}
        }
    }
    true
}

/// 校验声明原文顶层所有同名函数（如 `repeat(...)`、`steps(...)`）第 1 个实参中的直接数字记号
/// 均为 CSS `<integer>`（不含小数点或科学计数法），同时放行嵌套在 `calc(...)`/`var(...)` 内部的浮点数值。
pub(super) fn function_first_arg_numbers_are_integers(raw_value: &str, fn_name: &str) -> bool {
    let Ok(tokens) = tokenize(raw_value) else {
        return false;
    };
    let mut outer_depth = 0usize;
    let mut idx = 0usize;
    while idx < tokens.len() {
        match &tokens[idx].token {
            CssToken::Function(name) if outer_depth == 0 && name.eq_ignore_ascii_case(fn_name) => {
                outer_depth = 1;
                idx += 1;
                let mut inner_depth = 0usize;
                while idx < tokens.len() {
                    match &tokens[idx].token {
                        CssToken::LeftParen
                        | CssToken::Function(_)
                        | CssToken::LeftBracket
                        | CssToken::LeftBrace => {
                            inner_depth += 1;
                            outer_depth += 1;
                        }
                        CssToken::RightParen | CssToken::RightBracket | CssToken::RightBrace => {
                            if inner_depth == 0 {
                                outer_depth = outer_depth.saturating_sub(1);
                                idx += 1;
                                break;
                            }
                            inner_depth -= 1;
                            outer_depth = outer_depth.saturating_sub(1);
                        }
                        CssToken::Comma if inner_depth == 0 => {
                            idx += 1;
                            break;
                        }
                        CssToken::Number { is_int: false, .. } if inner_depth == 0 => {
                            return false;
                        }
                        _ => {}
                    }
                    idx += 1;
                }
            }
            CssToken::LeftParen
            | CssToken::Function(_)
            | CssToken::LeftBracket
            | CssToken::LeftBrace => {
                outer_depth += 1;
                idx += 1;
            }
            CssToken::RightParen | CssToken::RightBracket | CssToken::RightBrace => {
                outer_depth = outer_depth.saturating_sub(1);
                idx += 1;
            }
            _ => {
                idx += 1;
            }
        }
    }
    true
}

/// 缓动函数在 S01 能力矩阵中的分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TimingStatus {
    /// S01 支持的连续缓动曲线（关键字、`cubic-bezier(...)` 或 `var(...)`）。
    Supported,
    /// 语法合法的阶跃缓动（`step-start`、`step-end`、`steps(...)`），延后至 S06。
    DeferredSteps,
    /// 非法缓动语法或越界参数。
    Unsupported,
}

pub(super) fn classify_timing_function(v: &CssValue) -> TimingStatus {
    match v {
        CssValue::Var { .. } => TimingStatus::Supported,
        CssValue::Ident(kw) => match kw.to_ascii_lowercase().as_str() {
            "linear" | "ease" | "ease-in" | "ease-out" | "ease-in-out" => TimingStatus::Supported,
            "step-start" | "step-end" => TimingStatus::DeferredSteps,
            _ => TimingStatus::Unsupported,
        },
        CssValue::Function { name, args } => match name.to_ascii_lowercase().as_str() {
            "cubic-bezier" => {
                if args.len() != 4 || !args.iter().all(is_finite_number) {
                    return TimingStatus::Unsupported;
                }
                for x in [&args[0], &args[2]] {
                    match x {
                        CssValue::Number(n) if !(0.0..=1.0).contains(n) => {
                            return TimingStatus::Unsupported;
                        }
                        CssValue::Calc(e)
                            if eval_const_number(e).is_some_and(|n| !(0.0..=1.0).contains(&n)) =>
                        {
                            return TimingStatus::Unsupported;
                        }
                        _ => {}
                    }
                }
                TimingStatus::Supported
            }
            "linear" => {
                // CSS Easing Level 2：`linear(<stop>, <stop>, ...)`，每段为 `<number> <percentage>{0,2}`，延后至 S06。
                if args.len() < 2 {
                    return TimingStatus::Unsupported;
                }
                let is_pct_like = |v: &CssValue| {
                    matches!(v, CssValue::Percentage(p) if p.is_finite())
                        || matches!(v, CssValue::Var { .. })
                        || matches!(
                            v,
                            CssValue::Calc(e)
                                if check_calc_type(e, CalcExpected::Percentage, true)
                                    && eval_const_number_or_percentage(e).is_none_or(f64::is_finite)
                        )
                };
                let valid = args.iter().all(|arg| {
                    let Some(parts) = space_items(arg) else {
                        return false;
                    };
                    match parts {
                        [val] => is_finite_number(val),
                        [val, p1] => is_finite_number(val) && is_pct_like(p1),
                        [val, p1, p2] => {
                            is_finite_number(val) && is_pct_like(p1) && is_pct_like(p2)
                        }
                        _ => false,
                    }
                });
                if valid {
                    TimingStatus::DeferredSteps
                } else {
                    TimingStatus::Unsupported
                }
            }
            "steps" => {
                if !(1..=2).contains(&args.len()) {
                    return TimingStatus::Unsupported;
                }
                let mut min_steps = 1.0_f64;
                if let Some(pos) = args.get(1) {
                    let Some(kw) = as_ident_lower(pos) else {
                        return TimingStatus::Unsupported;
                    };
                    if !matches!(
                        kw.as_str(),
                        "jump-start" | "jump-end" | "jump-none" | "jump-both" | "start" | "end"
                    ) {
                        return TimingStatus::Unsupported;
                    }
                    if kw == "jump-none" {
                        min_steps = 2.0;
                    }
                }
                let count_ok = match &args[0] {
                    CssValue::Number(n) => n.is_finite() && n.fract() == 0.0 && *n >= min_steps,
                    CssValue::Calc(e) => is_valid_calc_integer(e, |n| n >= min_steps),
                    CssValue::Var { .. } => true,
                    _ => false,
                };
                if !count_ok {
                    return TimingStatus::Unsupported;
                }
                TimingStatus::DeferredSteps
            }
            _ => TimingStatus::Unsupported,
        },
        _ => TimingStatus::Unsupported,
    }
}
