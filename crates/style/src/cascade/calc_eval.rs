//! CSS Values 4 数值、单位与 `calc()` / `min()` / `max()` / `clamp()` / 数学函数求值器。
//!
//! 运算期使用 `f64` 保持完整 CSS 数学精度与量纲代数（支持 `px + %` 混合线性表达式
//! 与 `±infinity` / `NaN` 退化语义），落盘到 `ComputedStyle` 时再量化为定点整数。

use zenui_css::value::{CalcExpr, CalcMathArg, CssValue, Unit};

use super::types::{FixedDeg, FixedMs, FixedPercent, FixedPx, LengthPercentage};

/// 数值与单位换算上下文。
#[derive(Clone, Copy, Debug)]
pub(crate) struct CalcContext {
    /// 内容 `rem` 使用的根字号像素值（已含系统 `text_scale`）。
    pub(crate) root_font_size_px: f64,
    /// 当前（或 `font-size` 求值时的父级）字号像素值。
    pub(crate) elem_font_size_px: f64,
    /// 视口宽度（像素）。
    pub(crate) viewport_width_px: f64,
    /// 视口高度（像素）。
    pub(crate) viewport_height_px: f64,
    /// 系统文本缩放倍数。
    pub(crate) text_scale: f64,
    /// 仅在求值 `font-size` 本身时为 `true`：只缩放绝对长度（`px`/`pt` 等），
    /// 不重复缩放已经含缩放的 `rem` / `em` / `%`。
    pub(crate) scale_absolute_lengths: bool,
}

/// 量纲求值结果。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum EvalQty {
    /// 无单位实数。
    Number(f64),
    /// 绝对像素长度。
    Px(f64),
    /// 纯百分比（`50.0` 表示 `50%`）。
    Percent(f64),
    /// 无法在 resolve 期消去百分比的线性组合 `pct% + px`。
    PxPercent { px: f64, pct: f64 },
    /// 角度（度）。
    Deg(f64),
    /// 时长（毫秒）。
    Ms(f64),
}

impl EvalQty {
    pub(crate) fn to_length_percentage(self) -> Option<LengthPercentage> {
        match self {
            Self::Px(px) => Some(LengthPercentage::Px(FixedPx::from_f64_px(px))),
            Self::Number(0.0) => Some(LengthPercentage::Px(FixedPx::ZERO)),
            Self::Percent(pct) => Some(LengthPercentage::Percent(FixedPercent::from_f64_percent(
                pct,
            ))),
            Self::PxPercent { px, pct } => {
                if pct.abs() < 1e-9 {
                    Some(LengthPercentage::Px(FixedPx::from_f64_px(px)))
                } else if px.abs() < 1e-9 {
                    Some(LengthPercentage::Percent(FixedPercent::from_f64_percent(
                        pct,
                    )))
                } else {
                    Some(LengthPercentage::Calc {
                        percent: FixedPercent::from_f64_percent(pct),
                        px: FixedPx::from_f64_px(px),
                    })
                }
            }
            _ => None,
        }
    }

    pub(crate) fn to_px(self) -> Option<f64> {
        match self {
            Self::Px(px) => Some(px),
            Self::Number(0.0) => Some(0.0),
            _ => None,
        }
    }

    pub(crate) fn to_number(self) -> Option<f64> {
        match self {
            Self::Number(v) => Some(v),
            _ => None,
        }
    }

    pub(crate) fn to_deg(self) -> Option<FixedDeg> {
        match self {
            Self::Deg(d) => Some(FixedDeg::from_f64_deg(d)),
            Self::Number(0.0) => Some(FixedDeg::ZERO),
            _ => None,
        }
    }

    pub(crate) fn to_ms(self) -> Option<FixedMs> {
        match self {
            Self::Ms(ms) => Some(FixedMs::from_f64_ms(ms)),
            Self::Number(0.0) => Some(FixedMs::ZERO),
            _ => None,
        }
    }
}

/// 将任意标量或 `calc()` [`CssValue`] 求值为 [`EvalQty`]。
pub(crate) fn eval_css_qty(value: &CssValue, ctx: &CalcContext) -> Option<EvalQty> {
    match value {
        CssValue::Number(v) => Some(EvalQty::Number(*v)),
        CssValue::Percentage(p) => Some(EvalQty::Percent(*p)),
        CssValue::Dimension { value: v, unit } => eval_dimension(*v, unit, ctx),
        CssValue::Calc(expr) => eval_calc_expr(expr, ctx),
        _ => None,
    }
}

/// 仅将 `calc()` 表达式求值为像素（供 `@media` / `@container` 查询使用）。
pub(crate) fn eval_calc_to_px(expr: &CalcExpr, ctx: &CalcContext) -> Option<f64> {
    eval_calc_expr(expr, ctx)?.to_px()
}

/// 递归求值 CSS Values 4 数学表达式树。
pub(crate) fn eval_calc_expr(expr: &CalcExpr, ctx: &CalcContext) -> Option<EvalQty> {
    match expr {
        CalcExpr::Number(v) => Some(EvalQty::Number(*v)),
        CalcExpr::Const(c) => Some(EvalQty::Number(c.value())),
        CalcExpr::Percentage(p) => Some(EvalQty::Percent(*p)),
        CalcExpr::Dimension { value, unit } => eval_dimension(*value, unit, ctx),
        CalcExpr::Var { .. } => None,
        CalcExpr::Neg(inner) => Some(neg_qty(eval_calc_expr(inner, ctx)?)),
        CalcExpr::Add(a, b) => add_qty(eval_calc_expr(a, ctx)?, eval_calc_expr(b, ctx)?),
        CalcExpr::Sub(a, b) => add_qty(eval_calc_expr(a, ctx)?, neg_qty(eval_calc_expr(b, ctx)?)),
        CalcExpr::Mul(a, b) => mul_qty(eval_calc_expr(a, ctx)?, eval_calc_expr(b, ctx)?),
        CalcExpr::Div(a, b) => div_qty(eval_calc_expr(a, ctx)?, eval_calc_expr(b, ctx)?),
        CalcExpr::Min(items) => eval_minmax(items, ctx, true),
        CalcExpr::Max(items) => eval_minmax(items, ctx, false),
        CalcExpr::Clamp(min_e, pref_e, max_e) => {
            let min_v = eval_calc_expr(min_e, ctx)?;
            let pref_v = eval_calc_expr(pref_e, ctx)?;
            let max_v = eval_calc_expr(max_e, ctx)?;
            clamp_qty(min_v, pref_v, max_v)
        }
        CalcExpr::MathFn { name, args } => eval_math_fn(name, args, ctx),
    }
}

fn eval_dimension(value: f64, unit: &Unit, ctx: &CalcContext) -> Option<EvalQty> {
    let abs_scale = if ctx.scale_absolute_lengths {
        ctx.text_scale
    } else {
        1.0
    };
    match unit {
        Unit::Px => Some(EvalQty::Px(value * abs_scale)),
        Unit::Pt => Some(EvalQty::Px(value * (96.0 / 72.0) * abs_scale)),
        Unit::Rem => Some(EvalQty::Px(value * ctx.root_font_size_px)),
        Unit::Em => Some(EvalQty::Px(value * ctx.elem_font_size_px)),
        Unit::Vw | Unit::Dvw | Unit::Svw | Unit::Lvw => {
            Some(EvalQty::Px(value * ctx.viewport_width_px / 100.0))
        }
        Unit::Vh | Unit::Dvh | Unit::Svh | Unit::Lvh => {
            Some(EvalQty::Px(value * ctx.viewport_height_px / 100.0))
        }
        Unit::Ch => Some(EvalQty::Px(value * ctx.elem_font_size_px * 0.5)),
        Unit::Ex => Some(EvalQty::Px(value * ctx.elem_font_size_px * 0.5)),
        Unit::Cap => Some(EvalQty::Px(value * ctx.elem_font_size_px * 0.7)),
        Unit::Ic => Some(EvalQty::Px(value * ctx.elem_font_size_px)),
        Unit::Lh => Some(EvalQty::Px(value * ctx.elem_font_size_px * 1.2)),
        Unit::Rlh => Some(EvalQty::Px(value * ctx.root_font_size_px * 1.2)),
        Unit::Deg => Some(EvalQty::Deg(value)),
        Unit::Rad => Some(EvalQty::Deg(value.to_degrees())),
        Unit::Turn => Some(EvalQty::Deg(value * 360.0)),
        Unit::Grad => Some(EvalQty::Deg(value * 0.9)),
        Unit::Ms => Some(EvalQty::Ms(value)),
        Unit::S => Some(EvalQty::Ms(value * 1000.0)),
        Unit::Other(u) => match u.as_str() {
            "in" => Some(EvalQty::Px(value * 96.0 * abs_scale)),
            "cm" => Some(EvalQty::Px(value * (96.0 / 2.54) * abs_scale)),
            "mm" => Some(EvalQty::Px(value * (96.0 / 25.4) * abs_scale)),
            "pc" => Some(EvalQty::Px(value * 16.0 * abs_scale)),
            "q" => Some(EvalQty::Px(value * (96.0 / 101.6) * abs_scale)),
            "vmin" => Some(EvalQty::Px(
                value * ctx.viewport_width_px.min(ctx.viewport_height_px) / 100.0,
            )),
            "vmax" => Some(EvalQty::Px(
                value * ctx.viewport_width_px.max(ctx.viewport_height_px) / 100.0,
            )),
            _ => None,
        },
        _ => None,
    }
}

fn neg_qty(q: EvalQty) -> EvalQty {
    match q {
        EvalQty::Number(v) => EvalQty::Number(-v),
        EvalQty::Px(v) => EvalQty::Px(-v),
        EvalQty::Percent(v) => EvalQty::Percent(-v),
        EvalQty::PxPercent { px, pct } => EvalQty::PxPercent { px: -px, pct: -pct },
        EvalQty::Deg(v) => EvalQty::Deg(-v),
        EvalQty::Ms(v) => EvalQty::Ms(-v),
    }
}

fn add_qty(a: EvalQty, b: EvalQty) -> Option<EvalQty> {
    match (a, b) {
        (EvalQty::Number(x), EvalQty::Number(y)) => Some(EvalQty::Number(x + y)),
        (EvalQty::Px(x), EvalQty::Px(y)) => Some(EvalQty::Px(x + y)),
        (EvalQty::Percent(x), EvalQty::Percent(y)) => Some(EvalQty::Percent(x + y)),
        (EvalQty::Px(px), EvalQty::Percent(pct)) | (EvalQty::Percent(pct), EvalQty::Px(px)) => {
            Some(EvalQty::PxPercent { px, pct })
        }
        (EvalQty::PxPercent { px, pct }, EvalQty::Px(d))
        | (EvalQty::Px(d), EvalQty::PxPercent { px, pct }) => {
            Some(EvalQty::PxPercent { px: px + d, pct })
        }
        (EvalQty::PxPercent { px, pct }, EvalQty::Percent(dp))
        | (EvalQty::Percent(dp), EvalQty::PxPercent { px, pct }) => {
            Some(EvalQty::PxPercent { px, pct: pct + dp })
        }
        (EvalQty::PxPercent { px: px1, pct: p1 }, EvalQty::PxPercent { px: px2, pct: p2 }) => {
            Some(EvalQty::PxPercent {
                px: px1 + px2,
                pct: p1 + p2,
            })
        }
        (EvalQty::Deg(x), EvalQty::Deg(y)) => Some(EvalQty::Deg(x + y)),
        (EvalQty::Ms(x), EvalQty::Ms(y)) => Some(EvalQty::Ms(x + y)),
        _ => None,
    }
}

fn mul_qty(a: EvalQty, b: EvalQty) -> Option<EvalQty> {
    match (a, b) {
        (EvalQty::Number(x), EvalQty::Number(y)) => Some(EvalQty::Number(x * y)),
        (EvalQty::Number(s), other) | (other, EvalQty::Number(s)) => Some(scale_qty(other, s)),
        _ => None,
    }
}

fn scale_qty(q: EvalQty, s: f64) -> EvalQty {
    match q {
        EvalQty::Number(v) => EvalQty::Number(v * s),
        EvalQty::Px(v) => EvalQty::Px(v * s),
        EvalQty::Percent(v) => EvalQty::Percent(v * s),
        EvalQty::PxPercent { px, pct } => EvalQty::PxPercent {
            px: px * s,
            pct: pct * s,
        },
        EvalQty::Deg(v) => EvalQty::Deg(v * s),
        EvalQty::Ms(v) => EvalQty::Ms(v * s),
    }
}

fn div_qty(a: EvalQty, b: EvalQty) -> Option<EvalQty> {
    match b {
        EvalQty::Number(d) => Some(scale_qty(a, 1.0 / d)),
        _ => None,
    }
}

fn eval_minmax(items: &[CalcExpr], ctx: &CalcContext, is_min: bool) -> Option<EvalQty> {
    let mut best = eval_calc_expr(items.first()?, ctx)?;
    for item in &items[1..] {
        let next = eval_calc_expr(item, ctx)?;
        best = match (best, next) {
            (EvalQty::Number(a), EvalQty::Number(b)) => EvalQty::Number(if is_min {
                f64_min_css(a, b)
            } else {
                f64_max_css(a, b)
            }),
            (EvalQty::Px(a), EvalQty::Px(b)) => EvalQty::Px(if is_min {
                f64_min_css(a, b)
            } else {
                f64_max_css(a, b)
            }),
            (EvalQty::Percent(a), EvalQty::Percent(b)) => EvalQty::Percent(if is_min {
                f64_min_css(a, b)
            } else {
                f64_max_css(a, b)
            }),
            (EvalQty::Deg(a), EvalQty::Deg(b)) => EvalQty::Deg(if is_min {
                f64_min_css(a, b)
            } else {
                f64_max_css(a, b)
            }),
            (EvalQty::Ms(a), EvalQty::Ms(b)) => EvalQty::Ms(if is_min {
                f64_min_css(a, b)
            } else {
                f64_max_css(a, b)
            }),
            _ => return None,
        };
    }
    Some(best)
}

fn clamp_qty(min_v: EvalQty, pref_v: EvalQty, max_v: EvalQty) -> Option<EvalQty> {
    match (min_v, pref_v, max_v) {
        (EvalQty::Number(lo), EvalQty::Number(v), EvalQty::Number(hi)) => {
            Some(EvalQty::Number(f64_max_css(lo, f64_min_css(v, hi))))
        }
        (EvalQty::Px(lo), EvalQty::Px(v), EvalQty::Px(hi)) => {
            Some(EvalQty::Px(f64_max_css(lo, f64_min_css(v, hi))))
        }
        (EvalQty::Percent(lo), EvalQty::Percent(v), EvalQty::Percent(hi)) => {
            Some(EvalQty::Percent(f64_max_css(lo, f64_min_css(v, hi))))
        }
        (EvalQty::Deg(lo), EvalQty::Deg(v), EvalQty::Deg(hi)) => {
            Some(EvalQty::Deg(f64_max_css(lo, f64_min_css(v, hi))))
        }
        (EvalQty::Ms(lo), EvalQty::Ms(v), EvalQty::Ms(hi)) => {
            Some(EvalQty::Ms(f64_max_css(lo, f64_min_css(v, hi))))
        }
        _ => None,
    }
}

fn f64_min_css(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a < b {
        a
    } else {
        b
    }
}

fn f64_max_css(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a > b {
        a
    } else {
        b
    }
}

fn eval_math_fn(name: &str, args: &[CalcMathArg], ctx: &CalcContext) -> Option<EvalQty> {
    let expr_arg = |idx: usize| -> Option<EvalQty> {
        match args.get(idx)? {
            CalcMathArg::Expr(e) => eval_calc_expr(e, ctx),
            CalcMathArg::Keyword(_) => None,
        }
    };
    let angle_rad = |q: EvalQty| -> Option<f64> {
        match q {
            EvalQty::Number(r) => Some(r),
            EvalQty::Deg(d) => Some(d.to_radians()),
            _ => None,
        }
    };
    match name {
        "abs" => {
            let v = expr_arg(0)?;
            Some(match v {
                EvalQty::Number(x) => EvalQty::Number(x.abs()),
                EvalQty::Px(x) => EvalQty::Px(x.abs()),
                EvalQty::Percent(x) => EvalQty::Percent(x.abs()),
                EvalQty::Deg(x) => EvalQty::Deg(x.abs()),
                EvalQty::Ms(x) => EvalQty::Ms(x.abs()),
                EvalQty::PxPercent { .. } => return None,
            })
        }
        "sign" => {
            let x = qty_scalar(expr_arg(0)?)?;
            let s = if x.is_nan() {
                f64::NAN
            } else if x > 0.0 {
                1.0
            } else if x < 0.0 {
                -1.0
            } else {
                x
            };
            Some(EvalQty::Number(s))
        }
        "sin" => Some(EvalQty::Number(angle_rad(expr_arg(0)?)?.sin())),
        "cos" => Some(EvalQty::Number(angle_rad(expr_arg(0)?)?.cos())),
        "tan" => Some(EvalQty::Number(angle_rad(expr_arg(0)?)?.tan())),
        "asin" => Some(EvalQty::Deg(expr_arg(0)?.to_number()?.asin().to_degrees())),
        "acos" => Some(EvalQty::Deg(expr_arg(0)?.to_number()?.acos().to_degrees())),
        "atan" => Some(EvalQty::Deg(expr_arg(0)?.to_number()?.atan().to_degrees())),
        "atan2" => {
            let (y, x) = same_unit_pair(expr_arg(0)?, expr_arg(1)?)?;
            Some(EvalQty::Deg(y.atan2(x).to_degrees()))
        }
        "pow" => {
            let a = expr_arg(0)?.to_number()?;
            let b = expr_arg(1)?.to_number()?;
            Some(EvalQty::Number(a.powf(b)))
        }
        "sqrt" => Some(EvalQty::Number(expr_arg(0)?.to_number()?.sqrt())),
        "exp" => Some(EvalQty::Number(expr_arg(0)?.to_number()?.exp())),
        "log" => {
            let a = expr_arg(0)?.to_number()?;
            let res = if let Some(b_qty) = expr_arg(1) {
                a.log(b_qty.to_number()?)
            } else {
                a.ln()
            };
            Some(EvalQty::Number(res))
        }
        "hypot" => {
            let first = expr_arg(0)?;
            let mut sum_sq = 0.0;
            for i in 0..args.len() {
                let q = expr_arg(i)?;
                let (_, v) = same_unit_pair(first, q)?;
                sum_sq += v * v;
            }
            let h = sum_sq.sqrt();
            Some(replace_scalar(first, h))
        }
        "mod" | "rem" => {
            let lhs = expr_arg(0)?;
            let rhs = expr_arg(1)?;
            let (a, b) = same_unit_pair(lhs, rhs)?;
            let r = if b == 0.0 || a.is_infinite() || a.is_nan() || b.is_nan() {
                f64::NAN
            } else if name == "rem" {
                a % b
            } else {
                a - b * (a / b).floor()
            };
            Some(replace_scalar(lhs, r))
        }
        "round" => {
            let (strategy, val_idx, step_idx) = match args.first()? {
                CalcMathArg::Keyword(kw) => (kw.as_str(), 1, 2),
                CalcMathArg::Expr(_) => ("nearest", 0, 1),
            };
            let lhs = expr_arg(val_idx)?;
            let rhs = if step_idx < args.len() {
                expr_arg(step_idx)?
            } else {
                replace_scalar(lhs, 1.0)
            };
            let (a, b) = same_unit_pair(lhs, rhs)?;
            let step = b.abs();
            let q = a / step;
            let rounded = match strategy {
                "up" => q.ceil() * step,
                "down" => q.floor() * step,
                "to-zero" => q.trunc() * step,
                _ => {
                    // CSS Values 4 `nearest`: 中点向正无穷舍入。
                    (q + 0.5).floor() * step
                }
            };
            Some(replace_scalar(lhs, rounded))
        }
        _ => None,
    }
}

fn qty_scalar(q: EvalQty) -> Option<f64> {
    match q {
        EvalQty::Number(v)
        | EvalQty::Px(v)
        | EvalQty::Percent(v)
        | EvalQty::Deg(v)
        | EvalQty::Ms(v) => Some(v),
        EvalQty::PxPercent { .. } => None,
    }
}

fn same_unit_pair(a: EvalQty, b: EvalQty) -> Option<(f64, f64)> {
    match (a, b) {
        (EvalQty::Number(x), EvalQty::Number(y))
        | (EvalQty::Px(x), EvalQty::Px(y))
        | (EvalQty::Percent(x), EvalQty::Percent(y))
        | (EvalQty::Deg(x), EvalQty::Deg(y))
        | (EvalQty::Ms(x), EvalQty::Ms(y)) => Some((x, y)),
        _ => None,
    }
}

fn replace_scalar(template: EvalQty, val: f64) -> EvalQty {
    match template {
        EvalQty::Number(_) => EvalQty::Number(val),
        EvalQty::Px(_) => EvalQty::Px(val),
        EvalQty::Percent(_) => EvalQty::Percent(val),
        EvalQty::Deg(_) => EvalQty::Deg(val),
        EvalQty::Ms(_) => EvalQty::Ms(val),
        EvalQty::PxPercent { .. } => EvalQty::Px(val),
    }
}

/// 将计算像素值按浏览器规范格式化（例如 `16px`、`0.4px`、`3.35544e+07px`）。
pub(crate) fn format_css_px(px: f64) -> String {
    let clamped = if px.is_nan() {
        0.0
    } else if px.is_infinite() {
        if px.is_sign_positive() {
            f64::from(super::types::MAX_CSS_PX_VALUE)
        } else {
            -f64::from(super::types::MAX_CSS_PX_VALUE)
        }
    } else {
        px.clamp(
            -f64::from(super::types::MAX_CSS_PX_VALUE),
            f64::from(super::types::MAX_CSS_PX_VALUE),
        )
    };
    if clamped.abs() >= 1e7 {
        let exp = clamped.abs().log10().floor() as i32;
        let mantissa = clamped / 10.0_f64.powi(exp);
        return format!("{mantissa:.5}e+{exp:02}px");
    }
    format!("{}px", format_css_number(clamped))
}

/// 将有限浮点数规范格式化为无尾随零的小数串（`-0` 归零，保留最多 4 位有效小数）。
pub(crate) fn format_css_number(v: f64) -> String {
    let clean = if v.abs() < 1e-9 { 0.0 } else { v };
    let rounded = (clean * 10_000.0).round() / 10_000.0;
    if (rounded - rounded.round()).abs() < 1e-6 {
        format!("{}", rounded.round() as i64)
    } else {
        let s = format!("{rounded:.4}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

/// 格式化 `LengthPercentage` 为 CSS 计算值字符串。
pub(crate) fn format_length_percentage(lp: LengthPercentage) -> String {
    match lp {
        LengthPercentage::Px(px) => format_css_px(px.to_f64_px()),
        LengthPercentage::Percent(pct) => format!("{}%", format_css_number(pct.to_f64_percent())),
        LengthPercentage::Calc { percent, px } => {
            let p = format!("{}%", format_css_number(percent.to_f64_percent()));
            let l = px.to_f64_px();
            if l < 0.0 {
                format!("calc({p} - {})", format_css_px(-l))
            } else {
                format!("calc({p} + {})", format_css_px(l))
            }
        }
    }
}
