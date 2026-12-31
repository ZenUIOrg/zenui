//! 内部值驻留池使用的确定性结构化键编码器。
//!
//! `encode_calc` 使用显式堆工作栈迭代编码并在每步检查最大键长上限，
//! 防止深层嵌套 `calc()` 触发栈溢出或在返回前产生无界临时字符串分配。

use std::fmt::Write as _;

use zenui_css_value_parse::value::{
    CalcExpr, CalcMathArg, ColorMixStop, CssColor, CssValue, ListSeparator,
};

use super::value::{DeclInternError, MAX_ENCODED_KEY_BYTES};

fn check_out_cap(out: &str) -> Result<(), DeclInternError> {
    if out.len() > MAX_ENCODED_KEY_BYTES {
        return Err(DeclInternError::ValueCapacity);
    }
    Ok(())
}

/// 在写入任意可变长字符串前预检拼接后长度，杜绝巨型串在截断报错前先触发越界堆分配。
fn preflight_cap(out: &str, add_bytes: usize) -> Result<(), DeclInternError> {
    let projected = out
        .len()
        .checked_add(add_bytes)
        .ok_or(DeclInternError::ValueCapacity)?;
    if projected > MAX_ENCODED_KEY_BYTES {
        return Err(DeclInternError::ValueCapacity);
    }
    Ok(())
}

fn write_finite_f64_key(v: f64, out: &mut String) -> Result<(), DeclInternError> {
    if !v.is_finite() {
        return Err(DeclInternError::NonFiniteNumber);
    }
    let canon = if v == 0.0 { 0.0_f64 } else { v };
    let _ = write!(out, "{:016x}", canon.to_bits());
    Ok(())
}

/// `calc()` 内部数字保留 IEEE 754 符号位，确保 `-0` 与 `+0` 在 `atan2()`/`min()`/`round()` 中不被池化混淆。
fn write_calc_f64_key(v: f64, out: &mut String) -> Result<(), DeclInternError> {
    if !v.is_finite() {
        return Err(DeclInternError::NonFiniteNumber);
    }
    let _ = write!(out, "{:016x}", v.to_bits());
    Ok(())
}

enum EncodeTask<'a> {
    Value(&'a CssValue),
    ValueSlice(&'a [CssValue]),
    Calc(&'a CalcExpr),
    CalcCommaSlice(&'a [CalcExpr]),
    MathArgSlice(&'a [CalcMathArg]),
    OptValue(Option<&'a CssValue>),
    Char(char),
    RawSuffix(Option<&'a str>),
}

pub(crate) fn encode_css_value(val: &CssValue, out: &mut String) -> Result<(), DeclInternError> {
    let mut stack = vec![EncodeTask::Value(val)];
    while let Some(task) = stack.pop() {
        check_out_cap(out)?;
        match task {
            EncodeTask::Char(c) => out.push(c),
            EncodeTask::RawSuffix(raw) => {
                if let Some(r) = raw {
                    preflight_cap(out, r.len().saturating_add(3))?;
                    let _ = write!(out, "|R{}:{r}", r.len());
                } else {
                    out.push_str("|R0");
                }
            }
            EncodeTask::OptValue(opt) => {
                if let Some(v) = opt {
                    out.push('1');
                    stack.push(EncodeTask::Value(v));
                } else {
                    out.push('0');
                }
            }
            EncodeTask::Value(v) => encode_value_step(v, out, &mut stack)?,
            EncodeTask::ValueSlice(slice) => {
                if let Some((first, rest)) = slice.split_first() {
                    if !rest.is_empty() {
                        stack.push(EncodeTask::ValueSlice(rest));
                    }
                    encode_value_step(first, out, &mut stack)?;
                }
            }
            EncodeTask::Calc(e) => encode_calc_step(e, out, &mut stack)?,
            EncodeTask::CalcCommaSlice(slice) => {
                if let Some((first, rest)) = slice.split_first() {
                    if !rest.is_empty() {
                        stack.push(EncodeTask::CalcCommaSlice(rest));
                    }
                    out.push(',');
                    encode_calc_step(first, out, &mut stack)?;
                }
            }
            EncodeTask::MathArgSlice(slice) => {
                if let Some((first, rest)) = slice.split_first() {
                    if !rest.is_empty() {
                        stack.push(EncodeTask::MathArgSlice(rest));
                    }
                    out.push(',');
                    match first {
                        CalcMathArg::Keyword(kw) => {
                            preflight_cap(out, kw.len().saturating_add(2))?;
                            let _ = write!(out, "k{}:{kw}", kw.len());
                        }
                        CalcMathArg::Expr(e) => {
                            out.push('e');
                            encode_calc_step(e, out, &mut stack)?;
                        }
                    }
                }
            }
        }
        check_out_cap(out)?;
    }
    Ok(())
}

fn encode_value_step<'a>(
    val: &'a CssValue,
    out: &mut String,
    stack: &mut Vec<EncodeTask<'a>>,
) -> Result<(), DeclInternError> {
    match val {
        CssValue::Empty => out.push_str("E;"),
        CssValue::Wide(w) => {
            let _ = write!(out, "W{w:?};");
        }
        CssValue::Ident(s) => {
            preflight_cap(out, s.len().saturating_add(3))?;
            let _ = write!(out, "I{}:{s};", s.len());
        }
        CssValue::String(s) => {
            preflight_cap(out, s.len().saturating_add(3))?;
            let _ = write!(out, "S{}:{s};", s.len());
        }
        CssValue::Number(v) => {
            out.push('N');
            write_finite_f64_key(*v, out)?;
            out.push(';');
        }
        CssValue::Percentage(v) => {
            out.push('P');
            write_finite_f64_key(*v, out)?;
            out.push(';');
        }
        CssValue::Dimension { value, unit } => {
            let u = unit.as_str();
            preflight_cap(out, u.len().saturating_add(20))?;
            out.push('D');
            write_finite_f64_key(*value, out)?;
            let _ = write!(out, ":{}:{u};", u.len());
        }
        CssValue::Color(c) => encode_color_step(c, out, stack)?,
        CssValue::Var {
            name,
            fallback,
            fallback_raw,
        } => {
            preflight_cap(out, name.len().saturating_add(3))?;
            let _ = write!(out, "V{}:{name}(", name.len());
            stack.push(EncodeTask::Char(')'));
            stack.push(EncodeTask::RawSuffix(fallback_raw.as_deref()));
            stack.push(EncodeTask::OptValue(fallback.as_deref()));
        }
        CssValue::Calc(expr) => {
            out.push_str("C(");
            stack.push(EncodeTask::Char(')'));
            stack.push(EncodeTask::Calc(expr));
        }
        CssValue::Ratio {
            numerator,
            denominator,
        } => {
            out.push('R');
            write_finite_f64_key(*numerator, out)?;
            out.push('/');
            write_finite_f64_key(*denominator, out)?;
            out.push(';');
        }
        CssValue::Function { name, args } => {
            preflight_cap(out, name.len().saturating_add(4))?;
            let _ = write!(out, "F{}:{name}[{}:", name.len(), args.len());
            stack.push(EncodeTask::Char(']'));
            if !args.is_empty() {
                stack.push(EncodeTask::ValueSlice(args));
            }
        }
        CssValue::ParenBlock(inner) => {
            out.push_str("BP(");
            stack.push(EncodeTask::Char(')'));
            stack.push(EncodeTask::Value(inner));
        }
        CssValue::BracketBlock(inner) => {
            out.push_str("BB[");
            stack.push(EncodeTask::Char(']'));
            stack.push(EncodeTask::Value(inner));
        }
        CssValue::RawTokens(raw) => {
            preflight_cap(out, raw.len().saturating_add(3))?;
            let _ = write!(out, "T{}:{raw};", raw.len());
        }
        CssValue::List { separator, items } => {
            let sep = match separator {
                ListSeparator::Space => ' ',
                ListSeparator::Comma => ',',
            };
            let _ = write!(out, "L{sep}[{}:", items.len());
            stack.push(EncodeTask::Char(']'));
            if !items.is_empty() {
                stack.push(EncodeTask::ValueSlice(items));
            }
        }
        CssValue::Delim(ch) => {
            let _ = write!(out, "X{ch};");
        }
        CssValue::Hash(h) => {
            preflight_cap(out, h.len().saturating_add(3))?;
            let _ = write!(out, "H{}:{h};", h.len());
        }
    }
    Ok(())
}

fn encode_color_step<'a>(
    color: &'a CssColor,
    out: &mut String,
    stack: &mut Vec<EncodeTask<'a>>,
) -> Result<(), DeclInternError> {
    match color {
        CssColor::Hex(rgba) => {
            let _ = write!(
                out,
                "KH{:02x}{:02x}{:02x}{:02x};",
                rgba[0], rgba[1], rgba[2], rgba[3]
            );
        }
        CssColor::Named { name, raw, .. } => {
            preflight_cap(
                out,
                name.len()
                    .saturating_add(raw.as_deref().map_or(0, str::len))
                    .saturating_add(6),
            )?;
            let _ = write!(out, "KN{}:{name}", name.len());
            if let Some(r) = raw {
                let _ = write!(out, "~{}:{r}", r.len());
            }
            out.push(';');
        }
        CssColor::CurrentColor(raw) => {
            preflight_cap(out, raw.as_deref().map_or(0, str::len).saturating_add(5))?;
            out.push_str("KC");
            if let Some(r) = raw {
                let _ = write!(out, "~{}:{r}", r.len());
            }
            out.push(';');
        }
        CssColor::System { color, raw } => {
            preflight_cap(out, raw.as_deref().map_or(0, str::len).saturating_add(32))?;
            let _ = write!(out, "KS{color:?}");
            if let Some(r) = raw {
                let _ = write!(out, "~{}:{r}", r.len());
            }
            out.push(';');
        }
        CssColor::WebkitLink { active, raw } => {
            preflight_cap(out, raw.as_deref().map_or(0, str::len).saturating_add(7))?;
            out.push_str(if *active { "KWL1" } else { "KWL0" });
            if let Some(r) = raw {
                let _ = write!(out, "~{}:{r}", r.len());
            }
            out.push(';');
        }
        CssColor::Rgb { r, g, b, alpha } => {
            out.push_str("KR(");
            stack.push(EncodeTask::Char(')'));
            stack.push(EncodeTask::OptValue(alpha.as_deref()));
            stack.push(EncodeTask::Value(b));
            stack.push(EncodeTask::Value(g));
            stack.push(EncodeTask::Value(r));
        }
        CssColor::Hsl {
            h,
            s,
            l,
            alpha,
            legacy_comma,
        } => {
            out.push_str(if *legacy_comma { "KLC(" } else { "KL(" });
            stack.push(EncodeTask::Char(')'));
            stack.push(EncodeTask::OptValue(alpha.as_deref()));
            stack.push(EncodeTask::Value(l));
            stack.push(EncodeTask::Value(s));
            stack.push(EncodeTask::Value(h));
        }
        CssColor::Oklch { l, c, h, alpha } => {
            out.push_str("KO(");
            stack.push(EncodeTask::Char(')'));
            stack.push(EncodeTask::OptValue(alpha.as_deref()));
            stack.push(EncodeTask::Value(h));
            stack.push(EncodeTask::Value(c));
            stack.push(EncodeTask::Value(l));
        }
        CssColor::ColorMix {
            space,
            hue_method,
            left,
            right,
        } => {
            let _ = write!(out, "KM{space:?}:{hue_method:?}(");
            stack.push(EncodeTask::Char(')'));
            push_mix_stop(right, stack);
            push_mix_stop(left, stack);
        }
    }
    Ok(())
}

fn push_mix_stop<'a>(stop: &'a ColorMixStop, stack: &mut Vec<EncodeTask<'a>>) {
    stack.push(EncodeTask::OptValue(stop.percentage.as_ref()));
    stack.push(EncodeTask::Value(&stop.color));
}

fn encode_calc_step<'a>(
    expr: &'a CalcExpr,
    out: &mut String,
    stack: &mut Vec<EncodeTask<'a>>,
) -> Result<(), DeclInternError> {
    match expr {
        CalcExpr::Number(v) => {
            out.push('n');
            write_calc_f64_key(*v, out)?;
            out.push(';');
        }
        CalcExpr::Const(c) => {
            let _ = write!(out, "k{c:?};");
        }
        CalcExpr::Percentage(v) => {
            out.push('p');
            write_calc_f64_key(*v, out)?;
        }
        CalcExpr::Dimension { value, unit } => {
            let u = unit.as_str();
            preflight_cap(out, u.len().saturating_add(20))?;
            out.push('d');
            write_calc_f64_key(*value, out)?;
            let _ = write!(out, ":{}:{u};", u.len());
        }
        CalcExpr::SizeKeyword => out.push_str("sz;"),
        CalcExpr::Var {
            name,
            fallback,
            fallback_raw,
        } => {
            preflight_cap(out, name.len().saturating_add(3))?;
            let _ = write!(out, "v{}:{name}(", name.len());
            stack.push(EncodeTask::Char(')'));
            stack.push(EncodeTask::RawSuffix(fallback_raw.as_deref()));
            stack.push(EncodeTask::OptValue(fallback.as_deref()));
        }
        CalcExpr::Neg(a) => {
            out.push_str("neg(");
            stack.push(EncodeTask::Char(')'));
            stack.push(EncodeTask::Calc(a));
        }
        CalcExpr::Add(a, b) => {
            out.push_str("add(");
            stack.push(EncodeTask::Char(')'));
            stack.push(EncodeTask::Calc(b));
            stack.push(EncodeTask::Char(','));
            stack.push(EncodeTask::Calc(a));
        }
        CalcExpr::Sub(a, b) => {
            out.push_str("sub(");
            stack.push(EncodeTask::Char(')'));
            stack.push(EncodeTask::Calc(b));
            stack.push(EncodeTask::Char(','));
            stack.push(EncodeTask::Calc(a));
        }
        CalcExpr::Mul(a, b) => {
            out.push_str("mul(");
            stack.push(EncodeTask::Char(')'));
            stack.push(EncodeTask::Calc(b));
            stack.push(EncodeTask::Char(','));
            stack.push(EncodeTask::Calc(a));
        }
        CalcExpr::Div(a, b) => {
            out.push_str("div(");
            stack.push(EncodeTask::Char(')'));
            stack.push(EncodeTask::Calc(b));
            stack.push(EncodeTask::Char(','));
            stack.push(EncodeTask::Calc(a));
        }
        CalcExpr::Min(xs) => {
            let _ = write!(out, "min[{}", xs.len());
            stack.push(EncodeTask::Char(']'));
            if !xs.is_empty() {
                stack.push(EncodeTask::CalcCommaSlice(xs));
            }
        }
        CalcExpr::Max(xs) => {
            let _ = write!(out, "max[{}", xs.len());
            stack.push(EncodeTask::Char(']'));
            if !xs.is_empty() {
                stack.push(EncodeTask::CalcCommaSlice(xs));
            }
        }
        CalcExpr::Clamp(a, b, c) => {
            out.push_str("clamp(");
            stack.push(EncodeTask::Char(')'));
            stack.push(EncodeTask::Calc(c));
            stack.push(EncodeTask::Char(','));
            stack.push(EncodeTask::Calc(b));
            stack.push(EncodeTask::Char(','));
            stack.push(EncodeTask::Calc(a));
        }
        CalcExpr::MathFn { name, args } => {
            preflight_cap(out, name.len().saturating_add(6))?;
            let _ = write!(out, "mfn{}:{name}[{}", name.len(), args.len());
            stack.push(EncodeTask::Char(']'));
            if !args.is_empty() {
                stack.push(EncodeTask::MathArgSlice(args));
            }
        }
    }
    Ok(())
}
