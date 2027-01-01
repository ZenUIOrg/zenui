//! S01 能力矩阵的 `calc()` / `min()` / `max()` / `clamp()` 静态量纲类型校验。
//!
//! 防止类型不匹配的数学表达式（如 `width: calc(1px * 2px)`、`width: calc(1px + 2)`、
//! `transition-duration: calc(1px)`、`opacity: calc(1px)`、`width: calc(10cqw)` 或
//! `@media (width >= calc(var(--bp)))`）借 `CssValue::Calc(_)` 绕过 S01 准入检查。

use zenui_css_ir::value::{CalcExpr, CssValue, ListSeparator, Unit};
#[cfg(feature = "runtime-css")]
use zenui_css_value_parse::lexer::{CssToken, tokenize};

pub(super) use super::capability_color::is_color_value;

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
    /// 角度或百分比（如 `conic-gradient()` 色标位置）。
    AnglePercentage,
    /// 时间（如 `transition-duration`、`transition` 简写中的时长）。
    Time,
    /// 分辨率（如 `@property <resolution>`、`image-set()`）。
    Resolution,
    /// 纯百分比（如 `color-mix()` 混合比例）。
    Percentage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CalcType {
    Number,
    Percentage,
    Length,
    LengthPercentage,
    Angle,
    AnglePercentage,
    Time,
    Resolution,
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
        CalcExpected::NumberPercentage => {
            matches!(
                ty,
                CalcType::Number | CalcType::Percentage | CalcType::Dynamic
            )
        }
        CalcExpected::Angle => matches!(ty, CalcType::Angle | CalcType::Dynamic),
        CalcExpected::AnglePercentage => matches!(
            ty,
            CalcType::Angle | CalcType::Percentage | CalcType::AnglePercentage | CalcType::Dynamic
        ),
        CalcExpected::Time => matches!(ty, CalcType::Time | CalcType::Dynamic),
        CalcExpected::Resolution => matches!(ty, CalcType::Resolution | CalcType::Dynamic),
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
        (T::Resolution, T::Resolution) => Some(T::Resolution),
        (T::Length, T::Percentage)
        | (T::Percentage, T::Length)
        | (T::LengthPercentage, T::Length | T::Percentage | T::LengthPercentage)
        | (T::Length | T::Percentage, T::LengthPercentage) => Some(T::LengthPercentage),
        (T::Angle, T::Percentage)
        | (T::Percentage, T::Angle)
        | (T::AnglePercentage, T::Angle | T::Percentage | T::AnglePercentage)
        | (T::Angle | T::Percentage, T::AnglePercentage) => Some(T::AnglePercentage),
        // CSS Values 4 无可加 `<number-percentage>` 类型，`number + percentage` 属于类型错误。
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Eq)]
enum ConstUnit<'a> {
    Percent,
    /// 绝对长度，统一换算至 `px`（覆盖 `px`/`pt`/`pc`/`in`/`cm`/`mm`/`q`）。
    AbsLenPx,
    /// 角度，统一换算至 `deg`（覆盖 `deg`/`rad`/`turn`/`grad`）。
    AngleDeg,
    /// 时间，统一换算至 `ms`（覆盖 `ms`/`s`）。
    TimeMs,
    /// 分辨率，统一换算至 `dppx`（覆盖 `dppx`/`x`/`dpi`/`dpcm`）。
    ResDppx,
    /// 相对长度（`rem`/`em`/`vw` 等），仅同单位之间静态折叠。
    Relative(&'a Unit),
}

impl PartialEq for ConstUnit<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Percent, Self::Percent)
            | (Self::AbsLenPx, Self::AbsLenPx)
            | (Self::AngleDeg, Self::AngleDeg)
            | (Self::TimeMs, Self::TimeMs)
            | (Self::ResDppx, Self::ResDppx) => true,
            (Self::Relative(a), Self::Relative(b)) => a.as_str().eq_ignore_ascii_case(b.as_str()),
            _ => false,
        }
    }
}

fn canonical_dim<'a>(value: f64, unit: &'a Unit) -> (f64, ConstUnit<'a>) {
    match unit {
        Unit::Px => (value, ConstUnit::AbsLenPx),
        Unit::Pt => (value * (96.0 / 72.0), ConstUnit::AbsLenPx),
        Unit::Other(u) if u.eq_ignore_ascii_case("pc") => (value * 16.0, ConstUnit::AbsLenPx),
        Unit::Other(u) if u.eq_ignore_ascii_case("in") => (value * 96.0, ConstUnit::AbsLenPx),
        Unit::Other(u) if u.eq_ignore_ascii_case("cm") => {
            (value * (96.0 / 2.54), ConstUnit::AbsLenPx)
        }
        Unit::Other(u) if u.eq_ignore_ascii_case("mm") => {
            (value * (96.0 / 25.4), ConstUnit::AbsLenPx)
        }
        Unit::Other(u) if u.eq_ignore_ascii_case("q") => {
            (value * (96.0 / 101.6), ConstUnit::AbsLenPx)
        }
        Unit::Deg => (value, ConstUnit::AngleDeg),
        Unit::Rad => (value * (180.0 / std::f64::consts::PI), ConstUnit::AngleDeg),
        Unit::Turn => (value * 360.0, ConstUnit::AngleDeg),
        Unit::Grad => (value * 0.9, ConstUnit::AngleDeg),
        Unit::Ms => (value, ConstUnit::TimeMs),
        Unit::S => (value * 1000.0, ConstUnit::TimeMs),
        Unit::Other(u) if u.eq_ignore_ascii_case("dppx") || u.eq_ignore_ascii_case("x") => {
            (value, ConstUnit::ResDppx)
        }
        Unit::Other(u) if u.eq_ignore_ascii_case("dpi") => (value / 96.0, ConstUnit::ResDppx),
        Unit::Other(u) if u.eq_ignore_ascii_case("dpcm") => {
            (value * (2.54 / 96.0), ConstUnit::ResDppx)
        }
        other => (value, ConstUnit::Relative(other)),
    }
}

#[derive(Clone, Debug)]
enum ConstCalcVal<'a> {
    Scalar(f64),
    Dim(f64, ConstUnit<'a>),
}

impl ConstCalcVal<'_> {
    fn raw_value(&self) -> f64 {
        match *self {
            Self::Scalar(v) | Self::Dim(v, _) => v,
        }
    }
}

fn combine_const_calc<'a>(
    expr: &'a CalcExpr,
    children: &[Option<ConstCalcVal<'a>>],
) -> Option<ConstCalcVal<'a>> {
    use ConstCalcVal as V;
    match expr {
        CalcExpr::Number(n) => Some(V::Scalar(*n)),
        CalcExpr::Const(c) => Some(V::Scalar(c.value())),
        CalcExpr::Percentage(p) => Some(V::Dim(*p, ConstUnit::Percent)),
        CalcExpr::Dimension { value, unit } => {
            let (canon, cu) = canonical_dim(*value, unit);
            Some(V::Dim(canon, cu))
        }
        CalcExpr::Neg(_) => match children.first()?.as_ref()? {
            V::Scalar(v) => Some(V::Scalar(-v)),
            V::Dim(v, u) => Some(V::Dim(-v, *u)),
        },
        CalcExpr::Add(_, _) => match (children.first()?.as_ref()?, children.get(1)?.as_ref()?) {
            (V::Scalar(x), V::Scalar(y)) => Some(V::Scalar(x + y)),
            (V::Dim(x, u1), V::Dim(y, u2)) if u1 == u2 => Some(V::Dim(x + y, *u1)),
            _ => None,
        },
        CalcExpr::Sub(_, _) => match (children.first()?.as_ref()?, children.get(1)?.as_ref()?) {
            (V::Scalar(x), V::Scalar(y)) => Some(V::Scalar(x - y)),
            (V::Dim(x, u1), V::Dim(y, u2)) if u1 == u2 => Some(V::Dim(x - y, *u1)),
            _ => None,
        },
        CalcExpr::Mul(_, _) => match (children.first()?.as_ref()?, children.get(1)?.as_ref()?) {
            (V::Scalar(x), V::Scalar(y)) => Some(V::Scalar(x * y)),
            (V::Scalar(s), V::Dim(d, u)) | (V::Dim(d, u), V::Scalar(s)) => Some(V::Dim(s * d, *u)),
            _ => None,
        },
        CalcExpr::Div(_, _) => match (children.first()?.as_ref()?, children.get(1)?.as_ref()?) {
            (V::Scalar(x), V::Scalar(y)) if *y != 0.0 => Some(V::Scalar(x / y)),
            (V::Dim(d, u), V::Scalar(y)) if *y != 0.0 => Some(V::Dim(d / y, *u)),
            _ => None,
        },
        CalcExpr::Min(_) | CalcExpr::Max(_) => {
            let is_min = matches!(expr, CalcExpr::Min(_));
            let first = children.first()?.as_ref()?;
            match *first {
                V::Scalar(mut acc) => {
                    for ch in &children[1..] {
                        let V::Scalar(v) = ch.as_ref()? else {
                            return None;
                        };
                        acc = if acc.is_nan() || v.is_nan() {
                            f64::NAN
                        } else if is_min {
                            acc.min(*v)
                        } else {
                            acc.max(*v)
                        };
                    }
                    Some(V::Scalar(acc))
                }
                V::Dim(mut acc, ref u) => {
                    for ch in &children[1..] {
                        let V::Dim(v, u2) = ch.as_ref()? else {
                            return None;
                        };
                        if u2 != u {
                            return None;
                        }
                        acc = if acc.is_nan() || v.is_nan() {
                            f64::NAN
                        } else if is_min {
                            acc.min(*v)
                        } else {
                            acc.max(*v)
                        };
                    }
                    Some(V::Dim(acc, *u))
                }
            }
        }
        CalcExpr::Clamp(_, _, _) => match (
            children.first()?.as_ref()?,
            children.get(1)?.as_ref()?,
            children.get(2)?.as_ref()?,
        ) {
            (V::Scalar(lo), V::Scalar(val), V::Scalar(hi)) => {
                if lo.is_nan() || val.is_nan() || hi.is_nan() {
                    Some(V::Scalar(f64::NAN))
                } else {
                    Some(V::Scalar(lo.max(val.min(*hi))))
                }
            }
            (V::Dim(lo, u1), V::Dim(val, u2), V::Dim(hi, u3)) if u1 == u2 && u2 == u3 => {
                if lo.is_nan() || val.is_nan() || hi.is_nan() {
                    Some(V::Dim(f64::NAN, *u1))
                } else {
                    Some(V::Dim(lo.max(val.min(*hi)), *u1))
                }
            }
            _ => None,
        },
        CalcExpr::Var { .. } | CalcExpr::MathFn { .. } | CalcExpr::SizeKeyword => None,
    }
}

fn eval_const_calc_val(expr: &CalcExpr) -> Option<ConstCalcVal<'_>> {
    enum Step<'a> {
        Visit(&'a CalcExpr),
        Apply(&'a CalcExpr, usize),
    }
    let mut stack = vec![Step::Visit(expr)];
    let mut vals: Vec<Option<ConstCalcVal<'_>>> = Vec::new();
    while let Some(step) = stack.pop() {
        match step {
            Step::Visit(node) => match node {
                CalcExpr::Neg(a) => {
                    stack.push(Step::Apply(node, 1));
                    stack.push(Step::Visit(a));
                }
                CalcExpr::Add(a, b)
                | CalcExpr::Sub(a, b)
                | CalcExpr::Mul(a, b)
                | CalcExpr::Div(a, b) => {
                    stack.push(Step::Apply(node, 2));
                    stack.push(Step::Visit(b));
                    stack.push(Step::Visit(a));
                }
                CalcExpr::Min(xs) | CalcExpr::Max(xs) => {
                    stack.push(Step::Apply(node, xs.len()));
                    for x in xs.iter().rev() {
                        stack.push(Step::Visit(x));
                    }
                }
                CalcExpr::Clamp(a, b, c) => {
                    stack.push(Step::Apply(node, 3));
                    stack.push(Step::Visit(c));
                    stack.push(Step::Visit(b));
                    stack.push(Step::Visit(a));
                }
                leaf => vals.push(combine_const_calc(leaf, &[])),
            },
            Step::Apply(node, arity) => {
                let start = vals.len() - arity;
                let res = combine_const_calc(node, &vals[start..]);
                vals.truncate(start);
                vals.push(res);
            }
        }
    }
    vals.pop().flatten()
}

pub(super) fn eval_const_number(expr: &CalcExpr) -> Option<f64> {
    match eval_const_calc_val(expr)? {
        ConstCalcVal::Scalar(v) => Some(v),
        ConstCalcVal::Dim(_, _) => None,
    }
}

pub(super) fn calc_is_const_non_finite(expr: &CalcExpr) -> bool {
    eval_const_calc_val(expr).is_some_and(|c| !c.raw_value().is_finite())
}

/// 校验满足 `expected` 量纲且常量求值结果有限的 `calc()`（含 `var()` 的动态表达式放行）。
pub(super) fn is_finite_calc_expected(expr: &CalcExpr, expected: CalcExpected) -> bool {
    check_calc_type(expr, expected, true)
        && eval_const_calc_val(expr).is_none_or(|v| v.raw_value().is_finite())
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
    is_finite_calc_expected(expr, CalcExpected::Number)
}

/// 校验时间上下文中的 `calc()`：要求类型为时间，且常量求值结果必须有限（动态 `var()` 放行）。
pub(super) fn is_finite_calc_time(expr: &CalcExpr) -> bool {
    is_finite_calc_expected(expr, CalcExpected::Time)
}

/// 校验整数上下文中的 `calc()`：要求类型为无量纲数；若为常量表达式，则必须有限且满足调用方约束（动态 `var()` 放行）。
pub(super) fn is_valid_calc_integer(expr: &CalcExpr, predicate: impl Fn(f64) -> bool) -> bool {
    check_calc_type(expr, CalcExpected::Number, true)
        && eval_const_number(expr).is_none_or(|v| v.is_finite() && predicate(css_round_int(v)))
}

fn infer_calc_type(expr: &CalcExpr, allow_var: bool) -> Option<CalcType> {
    use CalcType as T;
    enum Step<'a> {
        Visit(&'a CalcExpr),
        Apply(&'a CalcExpr, usize),
    }
    let mut stack = vec![Step::Visit(expr)];
    let mut types: Vec<CalcType> = Vec::new();
    let mut consts: Vec<Option<ConstCalcVal<'_>>> = Vec::new();
    while let Some(step) = stack.pop() {
        match step {
            Step::Visit(node) => match node {
                CalcExpr::Neg(inner) => {
                    stack.push(Step::Apply(node, 1));
                    stack.push(Step::Visit(inner));
                }
                CalcExpr::Add(a, b)
                | CalcExpr::Sub(a, b)
                | CalcExpr::Mul(a, b)
                | CalcExpr::Div(a, b) => {
                    stack.push(Step::Apply(node, 2));
                    stack.push(Step::Visit(b));
                    stack.push(Step::Visit(a));
                }
                CalcExpr::Min(items) | CalcExpr::Max(items) => {
                    if items.is_empty() {
                        return None;
                    }
                    stack.push(Step::Apply(node, items.len()));
                    for item in items.iter().rev() {
                        stack.push(Step::Visit(item));
                    }
                }
                CalcExpr::Clamp(a, b, c) => {
                    stack.push(Step::Apply(node, 3));
                    stack.push(Step::Visit(c));
                    stack.push(Step::Visit(b));
                    stack.push(Step::Visit(a));
                }
                CalcExpr::Number(n) => {
                    if !n.is_finite() {
                        return None;
                    }
                    types.push(T::Number);
                    consts.push(Some(ConstCalcVal::Scalar(*n)));
                }
                CalcExpr::Const(c) => {
                    if matches!(c, zenui_css_ir::value::CalcConst::NaN) {
                        return None;
                    }
                    types.push(T::Number);
                    consts.push(Some(ConstCalcVal::Scalar(c.value())));
                }
                CalcExpr::Percentage(p) => {
                    if !p.is_finite() {
                        return None;
                    }
                    types.push(T::Percentage);
                    consts.push(Some(ConstCalcVal::Dim(*p, ConstUnit::Percent)));
                }
                CalcExpr::Dimension { value, unit } => {
                    if !value.is_finite() {
                        return None;
                    }
                    let ty = if is_length_unit(unit) {
                        T::Length
                    } else if is_angle_unit(unit) {
                        T::Angle
                    } else if is_time_unit(unit) {
                        T::Time
                    } else if is_resolution_unit(unit) {
                        T::Resolution
                    } else {
                        return None;
                    };
                    let (canon, cu) = canonical_dim(*value, unit);
                    types.push(ty);
                    consts.push(Some(ConstCalcVal::Dim(canon, cu)));
                }
                CalcExpr::Var { .. } => {
                    if !allow_var {
                        return None;
                    }
                    types.push(T::Dynamic);
                    consts.push(None);
                }
                // S01 仅支持 `calc`/`min`/`max`/`clamp` 四类数学函数，CSS Values 4 阶梯/三角/指数函数闭默认拒绝。
                CalcExpr::MathFn { .. } | CalcExpr::SizeKeyword => return None,
            },
            Step::Apply(node, arity) => {
                let t_start = types.len() - arity;
                let c_start = consts.len() - arity;
                let ty = match node {
                    CalcExpr::Neg(_) => types[t_start],
                    CalcExpr::Add(_, _) | CalcExpr::Sub(_, _) => {
                        combine_additive(types[t_start], types[t_start + 1])?
                    }
                    CalcExpr::Mul(_, _) => match (types[t_start], types[t_start + 1]) {
                        (T::Number, x) | (x, T::Number) => x,
                        (T::Dynamic, x) | (x, T::Dynamic) => x,
                        _ => return None,
                    },
                    CalcExpr::Div(_, _) => {
                        if matches!(
                            consts[c_start + 1],
                            Some(ConstCalcVal::Scalar(v)) if v == 0.0
                        ) {
                            return None;
                        }
                        match types[t_start + 1] {
                            T::Number | T::Dynamic => types[t_start],
                            _ => return None,
                        }
                    }
                    CalcExpr::Min(_) | CalcExpr::Max(_) => {
                        let mut acc = types[t_start];
                        for &next in &types[t_start + 1..] {
                            acc = combine_additive(acc, next)?;
                        }
                        acc
                    }
                    CalcExpr::Clamp(_, _, _) => combine_additive(
                        combine_additive(types[t_start], types[t_start + 1])?,
                        types[t_start + 2],
                    )?,
                    _ => unreachable!(),
                };
                let cval = combine_const_calc(node, &consts[c_start..]);
                if cval.as_ref().is_some_and(|v| v.raw_value().is_nan()) {
                    return None;
                }
                types.truncate(t_start);
                consts.truncate(c_start);
                types.push(ty);
                consts.push(cval);
            }
        }
    }
    types.pop()
}

/// `CURRENT` 放行绝对长度、根/元素字号与行高/字符度量（`rem`/`em`/`ch`/`lh`/`rlh`）以及视口长度；
/// 其余字体度量与容器查询长度单位在 `FULL_CASCADE` 下经 [`is_full_cascade_length_unit`] 放行。
pub(super) fn is_length_unit(unit: &Unit) -> bool {
    matches!(
        unit,
        Unit::Px
            | Unit::Pt
            | Unit::Rem
            | Unit::Em
            | Unit::Ch
            | Unit::Lh
            | Unit::Rlh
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
                u.to_ascii_lowercase().as_str(),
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
                    | "vi"
                    | "svi"
                    | "lvi"
                    | "dvi"
                    | "vb"
                    | "svb"
                    | "lvb"
                    | "dvb"
            )
    )
}

/// `FULL_CASCADE` 统一长度单位表：在 [`is_length_unit`] 基础上纳入字体度量单位
/// （`ch`/`ex`/`cap`/`ic`/`lh`/`rlh`/`rex`/`rch`/`rcap`/`ric`）与容器查询长度单位
/// （`cqw`/`cqh`/`cqi`/`cqb`/`cqmin`/`cqmax`），与 `calc_eval::eval_dimension` 共享同一权威。
pub(super) fn is_full_cascade_length_unit(unit: &Unit) -> bool {
    is_length_unit(unit)
        || matches!(
            unit,
            Unit::Ch
                | Unit::Ex
                | Unit::Cap
                | Unit::Ic
                | Unit::Lh
                | Unit::Rlh
                | Unit::Cqw
                | Unit::Cqh
                | Unit::Cqi
                | Unit::Cqb
                | Unit::Cqmin
                | Unit::Cqmax
        )
        || matches!(
            unit,
            Unit::Other(u)
                if matches!(u.to_ascii_lowercase().as_str(), "rex" | "rch" | "rcap" | "ric")
        )
}

pub(super) fn is_angle_unit(unit: &Unit) -> bool {
    matches!(unit, Unit::Deg | Unit::Rad | Unit::Turn | Unit::Grad)
}

pub(super) fn is_time_unit(unit: &Unit) -> bool {
    matches!(unit, Unit::S | Unit::Ms)
}

pub(super) fn is_resolution_unit(unit: &Unit) -> bool {
    matches!(
        unit,
        Unit::Other(u) if matches!(u.to_ascii_lowercase().as_str(), "dpi" | "dpcm" | "dppx" | "x")
    )
}

pub(super) fn is_frequency_unit(unit: &Unit) -> bool {
    matches!(
        unit,
        Unit::Other(u) if matches!(u.to_ascii_lowercase().as_str(), "hz" | "khz")
    )
}

pub(super) fn is_angle_value(v: &CssValue) -> bool {
    match v {
        CssValue::Dimension { value, unit } => value.is_finite() && is_angle_unit(unit),
        CssValue::Calc(expr) => is_finite_calc_expected(expr, CalcExpected::Angle),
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

/// 迭代判断 `calc()` 表达式树中是否包含任意 `<percentage>` 节点（用于禁止非百分比属性/语法在 `calc()` 中出现 `% / %` 等百分比词法）。
pub(crate) fn calc_contains_percentage(expr: &CalcExpr) -> bool {
    let mut stack = vec![expr];
    while let Some(node) = stack.pop() {
        match node {
            CalcExpr::Percentage(_) => return true,
            CalcExpr::Number(_)
            | CalcExpr::Const(_)
            | CalcExpr::Dimension { .. }
            | CalcExpr::SizeKeyword
            | CalcExpr::Var { .. } => {}
            CalcExpr::Neg(inner) => stack.push(inner),
            CalcExpr::Add(a, b)
            | CalcExpr::Sub(a, b)
            | CalcExpr::Mul(a, b)
            | CalcExpr::Div(a, b) => {
                stack.push(a);
                stack.push(b);
            }
            CalcExpr::Min(xs) | CalcExpr::Max(xs) => stack.extend(xs.iter()),
            CalcExpr::Clamp(a, b, c) => {
                stack.push(a);
                stack.push(b);
                stack.push(c);
            }
            CalcExpr::MathFn { args, .. } => {
                for arg in args {
                    if let zenui_css_ir::value::CalcMathArg::Expr(e) = arg {
                        stack.push(e);
                    }
                }
            }
        }
    }
    false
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
            CssValue::Calc(expr) if is_finite_calc_expected(expr, CalcExpected::NumberPercentage)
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
    #[cfg(feature = "runtime-css")]
    {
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
    #[cfg(not(feature = "runtime-css"))]
    {
        static_top_level_numbers_are_integers(raw_value)
    }
}

/// 校验声明原文顶层所有同名函数（如 `repeat(...)`、`steps(...)`）第 1 个实参中的直接数字记号
/// 均为 CSS `<integer>`（不含小数点或科学计数法），同时放行嵌套在 `calc(...)`/`var(...)` 内部的浮点数值。
pub(super) fn function_first_arg_numbers_are_integers(raw_value: &str, fn_name: &str) -> bool {
    #[cfg(feature = "runtime-css")]
    {
        let Ok(tokens) = tokenize(raw_value) else {
            return false;
        };
        let mut outer_depth = 0usize;
        let mut idx = 0usize;
        while idx < tokens.len() {
            match &tokens[idx].token {
                CssToken::Function(name)
                    if outer_depth == 0 && name.eq_ignore_ascii_case(fn_name) =>
                {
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
                            CssToken::RightParen
                            | CssToken::RightBracket
                            | CssToken::RightBrace => {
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
    #[cfg(not(feature = "runtime-css"))]
    {
        static_function_first_arg_numbers_are_integers(raw_value, fn_name)
    }
}

#[cfg(not(feature = "runtime-css"))]
fn scan_static_number_info(bytes: &[u8], i: usize) -> Option<(usize, bool, bool)> {
    let mut j = i;
    if j < bytes.len() && matches!(bytes[j], b'+' | b'-') {
        j += 1;
    }
    let start_digits = j;
    let mut all_zero = true;
    while j < bytes.len() && bytes[j].is_ascii_digit() {
        if bytes[j] != b'0' {
            all_zero = false;
        }
        j += 1;
    }
    let mut non_int = false;
    if j < bytes.len() && bytes[j] == b'.' && j + 1 < bytes.len() && bytes[j + 1].is_ascii_digit() {
        non_int = true;
        j += 1;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            if bytes[j] != b'0' {
                all_zero = false;
            }
            j += 1;
        }
    }
    if j == start_digits {
        return None;
    }
    if j < bytes.len() && matches!(bytes[j], b'e' | b'E') {
        let mut k = j + 1;
        if k < bytes.len() && matches!(bytes[k], b'+' | b'-') {
            k += 1;
        }
        let exp_start = k;
        while k < bytes.len() && bytes[k].is_ascii_digit() {
            k += 1;
        }
        if k > exp_start {
            non_int = true;
            j = k;
        }
    }
    // 紧跟 `%` 或标识符起点为百分比/维度，不作为纯 `<number>` 拒绝。
    if j < bytes.len() && (bytes[j] == b'%' || super::value_helpers::starts_css_ident(bytes, j)) {
        if bytes[j] == b'%' {
            j += 1;
        } else {
            let mut sink = [0u8; 4];
            let (next, _) = super::value_helpers::scan_css_ident_decoded(bytes, j, &mut sink);
            j = next;
        }
        return Some((j, false, false));
    }
    Some((j, non_int, all_zero))
}

#[cfg(not(feature = "runtime-css"))]
fn skip_static_comment(bytes: &[u8], i: usize) -> Option<usize> {
    if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
        let mut j = i + 2;
        while j + 1 < bytes.len() && !(bytes[j] == b'*' && bytes[j + 1] == b'/') {
            j += 1;
        }
        return Some(if j + 1 < bytes.len() {
            j + 2
        } else {
            bytes.len()
        });
    }
    None
}

#[cfg(not(feature = "runtime-css"))]
fn skip_static_quoted(bytes: &[u8], i: usize) -> usize {
    let q = bytes[i];
    let mut j = i + 1;
    while j < bytes.len() && bytes[j] != q {
        if bytes[j] == b'\\' {
            j = (j + 2).min(bytes.len());
        } else if matches!(bytes[j], b'\n' | b'\r' | 0x0C) {
            break;
        } else {
            j += 1;
        }
    }
    if j < bytes.len() && bytes[j] == q {
        j + 1
    } else {
        j
    }
}

#[cfg(not(feature = "runtime-css"))]
pub(super) fn top_level_non_zero_numbers_are_ints_static(
    raw: &str,
    allow_zero_float: bool,
) -> bool {
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    let mut depth = 0usize;
    while i < bytes.len() {
        if let Some(next) = skip_static_comment(bytes, i) {
            i = next;
            continue;
        }
        match bytes[i] {
            b'"' | b'\'' => {
                i = skip_static_quoted(bytes, i);
            }
            b'(' | b'[' | b'{' => {
                depth += 1;
                i += 1;
            }
            b')' | b']' | b'}' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            b'#' | b'@' => {
                i += 1;
                while i < bytes.len() && super::value_helpers::is_css_ident_continue_byte(bytes[i])
                {
                    i += 1;
                }
            }
            _ if depth == 0 && super::value_helpers::starts_css_number(bytes, i) => {
                if let Some((next, non_int, all_zero)) = scan_static_number_info(bytes, i) {
                    if non_int && !(allow_zero_float && all_zero) {
                        return false;
                    }
                    i = next;
                } else {
                    i += 1;
                }
            }
            _ if super::value_helpers::starts_css_ident(bytes, i) => {
                let mut sink = [0u8; 4];
                let (next, _) = super::value_helpers::scan_css_ident_decoded(bytes, i, &mut sink);
                i = next;
            }
            _ => i += 1,
        }
    }
    true
}

#[cfg(not(feature = "runtime-css"))]
fn static_top_level_numbers_are_integers(raw: &str) -> bool {
    top_level_non_zero_numbers_are_ints_static(raw, false)
}

#[cfg(not(feature = "runtime-css"))]
fn static_function_first_arg_numbers_are_integers(raw: &str, fn_name: &str) -> bool {
    let bytes = raw.as_bytes();
    let fn_bytes = fn_name.as_bytes();
    let mut i = 0usize;
    let mut outer_depth = 0usize;
    while i < bytes.len() {
        if let Some(next) = skip_static_comment(bytes, i) {
            i = next;
            continue;
        }
        match bytes[i] {
            b'"' | b'\'' => {
                i = skip_static_quoted(bytes, i);
            }
            b'(' | b'[' | b'{' => {
                outer_depth += 1;
                i += 1;
            }
            b')' | b']' | b'}' => {
                outer_depth = outer_depth.saturating_sub(1);
                i += 1;
            }
            b'#' | b'@' => {
                i += 1;
                while i < bytes.len() && super::value_helpers::is_css_ident_continue_byte(bytes[i])
                {
                    i += 1;
                }
            }
            _ if super::value_helpers::starts_css_number(bytes, i) => {
                i = super::value_helpers::skip_css_numeric_token(bytes, i);
            }
            _ if super::value_helpers::starts_css_ident(bytes, i) => {
                let mut buf = [0u8; 32];
                let (next_i, len_opt) =
                    super::value_helpers::scan_css_ident_decoded(bytes, i, &mut buf);
                i = next_i;
                if i < bytes.len() && bytes[i] == b'(' {
                    let is_target = outer_depth == 0
                        && len_opt.is_some_and(|n| buf[..n].eq_ignore_ascii_case(fn_bytes));
                    i += 1;
                    outer_depth += 1;
                    if is_target {
                        let arg_start = i;
                        let mut inner_depth = 0usize;
                        let mut first_arg_end = bytes.len();
                        while i < bytes.len() {
                            if let Some(next) = skip_static_comment(bytes, i) {
                                i = next;
                                continue;
                            }
                            match bytes[i] {
                                b'"' | b'\'' => {
                                    i = skip_static_quoted(bytes, i);
                                }
                                b'(' | b'[' | b'{' => {
                                    inner_depth += 1;
                                    outer_depth += 1;
                                    i += 1;
                                }
                                b')' | b']' | b'}' => {
                                    if inner_depth == 0 {
                                        first_arg_end = i;
                                        outer_depth = outer_depth.saturating_sub(1);
                                        i += 1;
                                        break;
                                    }
                                    inner_depth -= 1;
                                    outer_depth = outer_depth.saturating_sub(1);
                                    i += 1;
                                }
                                b',' if inner_depth == 0 => {
                                    first_arg_end = i;
                                    i += 1;
                                    break;
                                }
                                _ => i += 1,
                            }
                        }
                        if !static_top_level_numbers_are_integers(&raw[arg_start..first_arg_end]) {
                            return false;
                        }
                    }
                }
            }
            _ => i += 1,
        }
    }
    true
}

/// 缓动函数在能力矩阵中的分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TimingStatus {
    /// 语法合法且受支持的缓动函数（关键字、`cubic-bezier(...)`、`steps(...)`、`linear(...)` 或 `var(...)`）。
    Supported,
    /// 非法缓动语法或越界参数。
    Unsupported,
}

pub(super) fn classify_timing_function(v: &CssValue) -> TimingStatus {
    match v {
        CssValue::Var { .. } => TimingStatus::Supported,
        CssValue::Ident(kw) => match kw.to_ascii_lowercase().as_str() {
            "linear" | "ease" | "ease-in" | "ease-out" | "ease-in-out" | "step-start"
            | "step-end" => TimingStatus::Supported,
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
                // CSS Easing Level 2：`linear( [ <number> && <percentage>{0,2} ]# )`，
                // `<percentage>{0,2}` 必须连续出现在 `<number>` 之前或之后，延后至 S06。
                if args.len() < 2 {
                    return TimingStatus::Unsupported;
                }
                let is_pct_like = |v: &CssValue| {
                    matches!(v, CssValue::Percentage(p) if p.is_finite())
                        || matches!(v, CssValue::Var { .. })
                        || matches!(
                            v,
                            CssValue::Calc(e)
                                if is_finite_calc_expected(e, CalcExpected::Percentage)
                        )
                };
                let valid = args.iter().all(|arg| {
                    let Some(parts) = space_items(arg) else {
                        return false;
                    };
                    match parts {
                        [val] => is_finite_number(val),
                        [a, b] => {
                            (is_finite_number(a) && is_pct_like(b))
                                || (is_pct_like(a) && is_finite_number(b))
                        }
                        [a, b, c] => {
                            (is_finite_number(a) && is_pct_like(b) && is_pct_like(c))
                                || (is_pct_like(a) && is_pct_like(b) && is_finite_number(c))
                        }
                        _ => false,
                    }
                });
                if valid {
                    TimingStatus::Supported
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
                TimingStatus::Supported
            }
            _ => TimingStatus::Unsupported,
        },
        _ => TimingStatus::Unsupported,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zenui_css_ir::value::CalcConst;

    #[test]
    fn const_unit_relative_folds_case_insensitive_other_units_to_nan() {
        let expr = CalcExpr::Sub(
            Box::new(CalcExpr::Mul(
                Box::new(CalcExpr::Const(CalcConst::Infinity)),
                Box::new(CalcExpr::Dimension {
                    value: 1.0,
                    unit: Unit::Other("VMIN".to_owned()),
                }),
            )),
            Box::new(CalcExpr::Mul(
                Box::new(CalcExpr::Const(CalcConst::Infinity)),
                Box::new(CalcExpr::Dimension {
                    value: 1.0,
                    unit: Unit::Other("vmin".to_owned()),
                }),
            )),
        );
        assert!(
            !check_calc_type(&expr, CalcExpected::Length, true),
            "`infinity * 1VMIN - infinity * 1vmin` must fold to NaN and be rejected"
        );
    }
}
