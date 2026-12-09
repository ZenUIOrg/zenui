//! S01 能力矩阵的 `calc()` / `min()` / `max()` / `clamp()` 静态量纲类型校验。
//!
//! 防止类型不匹配的数学表达式（如 `width: calc(1px * 2px)`、`width: calc(1px + 2)`、
//! `transition-duration: calc(1px)`、`opacity: calc(1px)`、`width: calc(10cqw)` 或
//! `@media (width >= calc(var(--bp)))`）借 `CssValue::Calc(_)` 绕过 S01 准入检查。

use zenui_css::value::{CalcExpr, CssValue, Unit};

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

fn eval_const_number(expr: &CalcExpr) -> Option<f64> {
    match expr {
        CalcExpr::Number(n) if !n.is_nan() => Some(*n),
        CalcExpr::Neg(a) => Some(-eval_const_number(a)?),
        CalcExpr::Add(a, b) => Some(eval_const_number(a)? + eval_const_number(b)?),
        CalcExpr::Sub(a, b) => Some(eval_const_number(a)? - eval_const_number(b)?),
        CalcExpr::Mul(a, b) => Some(eval_const_number(a)? * eval_const_number(b)?),
        CalcExpr::Div(a, b) => {
            let rhs = eval_const_number(b)?;
            if rhs == 0.0 {
                None
            } else {
                Some(eval_const_number(a)? / rhs)
            }
        }
        _ => None,
    }
}

fn infer_calc_type(expr: &CalcExpr, allow_var: bool) -> Option<CalcType> {
    use CalcType as T;
    match expr {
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
    }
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
