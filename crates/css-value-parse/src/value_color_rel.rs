//! CSS Color 5 相对颜色语法中含通道关键字的数学函数表达式解析与量纲校验。
//!
//! 仅在相对颜色函数（`from <origin>` 或首项为 `var()`）的通道槽位内允许通道关键字
//! （`r`/`g`/`b`/`h`/`s`/`l`/`w`/`c`/`a`/`x`/`y`/`z`/`alpha`）以 `<number>` 身份参与
//! `calc()`/`min()`/`max()`/`clamp()` 等 CSS Values 4 数学表达式，普通属性与非相对色
//! 中的 `calc()` 保持严格拒绝未定义标识符。

use crate::lexer::{CssToken, ParseError, SpannedToken, tokenize};
use crate::value::{
    CalcExpr, CalcMathArg, CssValue, ListSeparator, MAX_VALUE_DEPTH, Unit, parse_component_depth,
    split_top_level_commas, take_paren_slice, trim_ws,
};
use crate::value_calc_type::{CalcDimType, infer_calc_dim_type};
use crate::value_color::ColorChannelSlot;

pub(crate) fn starts_with_var_call(tokens: &[SpannedToken]) -> bool {
    tokens
        .iter()
        .map(|t| &t.token)
        .find(|t| !matches!(t, CssToken::Whitespace))
        .is_some_and(|t| matches!(t, CssToken::Function(f) if f.eq_ignore_ascii_case("var")))
}

pub(crate) fn is_css_math_fn_name(lower: &str) -> bool {
    matches!(
        lower,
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

fn substitute_rel_tokens(tokens: &[SpannedToken], rel_kws: &[&str]) -> (Vec<SpannedToken>, bool) {
    let mut out = Vec::with_capacity(tokens.len());
    let mut found = false;
    let mut idx = 0usize;
    while idx < tokens.len() {
        let tok = &tokens[idx];
        if let CssToken::Function(f) = &tok.token
            && f.eq_ignore_ascii_case("var")
        {
            out.push(tok.clone());
            idx += 1;
            let mut paren_depth = 1usize;
            while idx < tokens.len() && paren_depth > 0 {
                let inner = &tokens[idx];
                match inner.token {
                    CssToken::LeftParen | CssToken::Function(_) => paren_depth += 1,
                    CssToken::RightParen => paren_depth -= 1,
                    _ => {}
                }
                out.push(inner.clone());
                idx += 1;
            }
            continue;
        }
        if let CssToken::Ident(id) = &tok.token
            && rel_kws.iter().any(|k| id.eq_ignore_ascii_case(k))
        {
            found = true;
            out.push(SpannedToken {
                token: CssToken::Number {
                    raw: "1".to_owned(),
                    value: 1.0,
                    is_int: true,
                },
                span: tok.span,
            });
        } else {
            out.push(tok.clone());
        }
        idx += 1;
    }
    (out, found)
}

fn parse_rel_math_space_list(
    tokens: &[SpannedToken],
    depth: usize,
    rel_kws: &[&str],
) -> Result<CssValue, ParseError> {
    if depth > MAX_VALUE_DEPTH {
        return Err(ParseError::new(
            "CSS value nesting exceeds maximum depth",
            tokens.first().map_or(0, |t| t.span.offset),
        ));
    }
    let tokens = trim_ws(tokens);
    if tokens.is_empty() {
        return Ok(CssValue::Empty);
    }
    let mut items = Vec::new();
    let mut pos = 0usize;
    while pos < tokens.len() {
        if matches!(tokens[pos].token, CssToken::Whitespace) {
            pos += 1;
            continue;
        }
        let tok = &tokens[pos];
        let item = match &tok.token {
            CssToken::Ident(name) if rel_kws.iter().any(|k| name.eq_ignore_ascii_case(k)) => {
                pos += 1;
                CssValue::Ident(name.to_ascii_lowercase())
            }
            CssToken::LeftParen => {
                let open_offset = tok.span.offset;
                pos += 1;
                let inner = take_paren_slice(tokens, &mut pos, open_offset)?;
                CssValue::ParenBlock(Box::new(parse_rel_math_space_list(
                    inner,
                    depth + 1,
                    rel_kws,
                )?))
            }
            CssToken::Function(name) if is_css_math_fn_name(&name.to_ascii_lowercase()) => {
                let fn_offset = tok.span.offset;
                let lower = name.to_ascii_lowercase();
                pos += 1;
                let inner = take_paren_slice(tokens, &mut pos, fn_offset)?;
                parse_rel_math_args(&lower, inner, fn_offset, depth + 1, rel_kws)?
            }
            _ => parse_component_depth(tokens, &mut pos, depth)?,
        };
        items.push(item);
    }
    if items.len() == 1 {
        Ok(items.into_iter().next().expect("checked length 1"))
    } else {
        Ok(CssValue::List {
            separator: ListSeparator::Space,
            items,
        })
    }
}

fn parse_rel_math_args(
    fn_lower: &str,
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
    rel_kws: &[&str],
) -> Result<CssValue, ParseError> {
    if depth > MAX_VALUE_DEPTH {
        return Err(ParseError::new(
            "CSS value nesting exceeds maximum depth",
            offset,
        ));
    }
    let normal_err =
        match crate::value_calc::parse_math_function_depth(fn_lower, inner, offset, depth) {
            Some(Ok(expr)) => return Ok(CssValue::Calc(expr)),
            Some(Err(err)) => err,
            None => ParseError::new(format!("unsupported math function `{fn_lower}()`"), offset),
        };
    let (subst, found) = substitute_rel_tokens(inner, rel_kws);
    if !found {
        return Err(normal_err);
    }
    let subst_expr =
        match crate::value_calc::parse_math_function_depth(fn_lower, &subst, offset, depth) {
            Some(Ok(expr)) => expr,
            Some(Err(err)) => return Err(err),
            None => return Err(normal_err),
        };
    if infer_calc_dim_type(&subst_expr).is_none() {
        return Err(ParseError::new(
            format!("incompatible dimensional types in relative color `{fn_lower}()`"),
            offset,
        ));
    }
    let parts = split_top_level_commas(inner)?;
    let mut args = Vec::with_capacity(parts.len());
    for part in parts {
        if trim_ws(part).is_empty() {
            return Err(ParseError::new(
                format!("empty comma-separated argument in `{fn_lower}()`"),
                offset,
            ));
        }
        args.push(parse_rel_math_space_list(part, depth, rel_kws)?);
    }
    Ok(CssValue::Function {
        name: fn_lower.to_owned(),
        args,
    })
}

fn color_fn_rel_kws_for_space(space_val: &CssValue) -> Option<&'static [&'static str]> {
    let CssValue::Ident(name) = space_val else {
        return None;
    };
    match name.to_ascii_lowercase().as_str() {
        "srgb" | "srgb-linear" | "display-p3" | "a98-rgb" | "prophoto-rgb" | "rec2020" => {
            Some(&["r", "g", "b", "alpha"])
        }
        "xyz" | "xyz-d50" | "xyz-d65" => Some(&["x", "y", "z", "alpha"]),
        _ => None,
    }
}

pub(crate) fn parse_relative_color_generic(
    name: &str,
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
    fixed_rel_kws: Option<&'static [&'static str]>,
) -> Result<CssValue, ParseError> {
    let parts = split_top_level_commas(inner)?;
    if parts.len() != 1 {
        return crate::value::parse_generic_function_args(name, inner, offset, depth);
    }
    let tokens = trim_ws(parts[0]);
    if tokens.is_empty() {
        return Ok(CssValue::Function {
            name: name.to_owned(),
            args: Vec::new(),
        });
    }
    let mut items = Vec::new();
    let mut pos = 0usize;
    while pos < tokens.len() {
        if matches!(tokens[pos].token, CssToken::Whitespace) {
            pos += 1;
            continue;
        }
        let active_kws: Option<&[&str]> = if name == "color" {
            if matches!(
                items.first(),
                Some(CssValue::Ident(kw)) if kw.eq_ignore_ascii_case("from")
            ) {
                if items.len() >= 3 {
                    if let Some(kws) = color_fn_rel_kws_for_space(&items[2]) {
                        Some(kws)
                    } else if matches!(items[1], CssValue::Var { .. })
                        || matches!(items[2], CssValue::Var { .. })
                    {
                        Some(&["r", "g", "b", "x", "y", "z", "alpha"])
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else if matches!(items.first(), Some(CssValue::Var { .. })) {
                Some(&["r", "g", "b", "x", "y", "z", "alpha"])
            } else {
                None
            }
        } else if (matches!(
            items.first(),
            Some(CssValue::Ident(kw)) if kw.eq_ignore_ascii_case("from")
        ) && items.len() >= 2)
            || matches!(items.first(), Some(CssValue::Var { .. }))
        {
            fixed_rel_kws
        } else {
            None
        };
        let tok = &tokens[pos];
        let item = if let Some(kws) = active_kws
            && let CssToken::Function(fn_name) = &tok.token
            && is_css_math_fn_name(&fn_name.to_ascii_lowercase())
        {
            let fn_offset = tok.span.offset;
            let fn_lower = fn_name.to_ascii_lowercase();
            pos += 1;
            let fn_inner = take_paren_slice(tokens, &mut pos, fn_offset)?;
            parse_rel_math_args(&fn_lower, fn_inner, fn_offset, depth + 1, kws)?
        } else {
            parse_component_depth(tokens, &mut pos, depth)?
        };
        items.push(item);
    }
    let single = if items.len() == 1 {
        items.into_iter().next().expect("checked length 1")
    } else {
        CssValue::List {
            separator: ListSeparator::Space,
            items,
        }
    };
    Ok(CssValue::Function {
        name: name.to_owned(),
        args: vec![single],
    })
}

/// 相对颜色数学函数序列化校验缓冲区上限，防止手工构造巨型 AST 触发内存放大 DoS。
const MAX_REL_MATH_SRC_BYTES: usize = 64 * 1024;

enum RelSerFrame<'a> {
    Value { val: &'a CssValue, depth: usize },
    Lit(&'static str),
}

enum CalcSerFrame<'a> {
    Expr { expr: &'a CalcExpr, depth: usize },
    Lit(&'a str),
}

fn serialize_rel_math_value(v: &CssValue, rel_kws: &[&str], out: &mut String) -> bool {
    let mut stack = vec![RelSerFrame::Value { val: v, depth: 0 }];
    while let Some(frame) = stack.pop() {
        if out.len() > MAX_REL_MATH_SRC_BYTES || stack.len() > MAX_REL_MATH_SRC_BYTES {
            return false;
        }
        match frame {
            RelSerFrame::Lit(s) => out.push_str(s),
            RelSerFrame::Value { val, depth } => match val {
                CssValue::Ident(id) => {
                    let lower = id.to_ascii_lowercase();
                    if rel_kws.iter().any(|k| lower == *k) {
                        out.push('1');
                    } else if matches!(
                        lower.as_str(),
                        "pi" | "e"
                            | "infinity"
                            | "-infinity"
                            | "nan"
                            | "none"
                            | "nearest"
                            | "up"
                            | "down"
                            | "to-zero"
                    ) {
                        out.push_str(&lower);
                    } else {
                        return false;
                    }
                }
                CssValue::Number(n) if n.is_finite() => {
                    out.push_str(&format!("{n}"));
                }
                CssValue::Percentage(p) if p.is_finite() => {
                    out.push_str(&format!("{p}%"));
                }
                CssValue::Dimension { value, unit } if value.is_finite() => {
                    out.push_str(&format!("{value}{}", unit_suffix_for_check(unit)));
                }
                CssValue::Delim(ch @ ('+' | '-' | '*' | '/')) => {
                    out.push(*ch);
                }
                CssValue::Var { name, .. } => {
                    out.push_str("var(");
                    out.push_str(name);
                    out.push(')');
                }
                CssValue::ParenBlock(inner) => {
                    if depth >= MAX_VALUE_DEPTH {
                        return false;
                    }
                    out.push('(');
                    stack.push(RelSerFrame::Lit(")"));
                    stack.push(RelSerFrame::Value {
                        val: inner,
                        depth: depth + 1,
                    });
                }
                CssValue::List {
                    separator: ListSeparator::Space,
                    items,
                } => {
                    if items.is_empty() {
                        return false;
                    }
                    for (i, item) in items.iter().enumerate().rev() {
                        stack.push(RelSerFrame::Value { val: item, depth });
                        if i > 0 {
                            stack.push(RelSerFrame::Lit(" "));
                        }
                    }
                }
                CssValue::Function { name, args } => {
                    let lower = name.to_ascii_lowercase();
                    if depth >= MAX_VALUE_DEPTH || !is_css_math_fn_name(&lower) || args.is_empty() {
                        return false;
                    }
                    out.push_str(&lower);
                    out.push('(');
                    stack.push(RelSerFrame::Lit(")"));
                    for (i, arg) in args.iter().enumerate().rev() {
                        stack.push(RelSerFrame::Value {
                            val: arg,
                            depth: depth + 1,
                        });
                        if i > 0 {
                            stack.push(RelSerFrame::Lit(", "));
                        }
                    }
                }
                CssValue::Calc(expr) => {
                    if depth >= MAX_VALUE_DEPTH || infer_calc_dim_type(expr).is_none() {
                        return false;
                    }
                    out.push('(');
                    if !serialize_calc_expr_for_check(expr, depth + 1, out) {
                        return false;
                    }
                    out.push(')');
                }
                _ => return false,
            },
        }
    }
    out.len() <= MAX_REL_MATH_SRC_BYTES
}

fn serialize_calc_expr_for_check(expr: &CalcExpr, base_depth: usize, out: &mut String) -> bool {
    let mut stack = vec![CalcSerFrame::Expr {
        expr,
        depth: base_depth,
    }];
    while let Some(frame) = stack.pop() {
        if out.len() > MAX_REL_MATH_SRC_BYTES || stack.len() > MAX_REL_MATH_SRC_BYTES {
            return false;
        }
        match frame {
            CalcSerFrame::Lit(s) => out.push_str(s),
            CalcSerFrame::Expr { expr, depth } => match expr {
                CalcExpr::Number(_) | CalcExpr::Const(_) => out.push('1'),
                CalcExpr::Percentage(_) => out.push_str("1%"),
                CalcExpr::Dimension { unit, .. } => {
                    out.push('1');
                    out.push_str(unit_suffix_for_check(unit));
                }
                CalcExpr::SizeKeyword => out.push_str("1px"),
                CalcExpr::Var { .. } => out.push_str("var(--dyn)"),
                CalcExpr::Neg(inner) => {
                    stack.push(CalcSerFrame::Expr { expr: inner, depth });
                }
                CalcExpr::Add(a, b) => {
                    if depth >= MAX_VALUE_DEPTH {
                        return false;
                    }
                    out.push('(');
                    stack.push(CalcSerFrame::Lit(")"));
                    stack.push(CalcSerFrame::Expr {
                        expr: b,
                        depth: depth + 1,
                    });
                    stack.push(CalcSerFrame::Lit(" + "));
                    stack.push(CalcSerFrame::Expr {
                        expr: a,
                        depth: depth + 1,
                    });
                }
                CalcExpr::Sub(a, b) => {
                    if depth >= MAX_VALUE_DEPTH {
                        return false;
                    }
                    out.push('(');
                    stack.push(CalcSerFrame::Lit(")"));
                    stack.push(CalcSerFrame::Expr {
                        expr: b,
                        depth: depth + 1,
                    });
                    stack.push(CalcSerFrame::Lit(" - "));
                    stack.push(CalcSerFrame::Expr {
                        expr: a,
                        depth: depth + 1,
                    });
                }
                CalcExpr::Mul(a, b) => {
                    if depth >= MAX_VALUE_DEPTH {
                        return false;
                    }
                    out.push('(');
                    stack.push(CalcSerFrame::Lit(")"));
                    stack.push(CalcSerFrame::Expr {
                        expr: b,
                        depth: depth + 1,
                    });
                    stack.push(CalcSerFrame::Lit(" * "));
                    stack.push(CalcSerFrame::Expr {
                        expr: a,
                        depth: depth + 1,
                    });
                }
                CalcExpr::Div(a, b) => {
                    if depth >= MAX_VALUE_DEPTH {
                        return false;
                    }
                    out.push('(');
                    stack.push(CalcSerFrame::Lit(")"));
                    stack.push(CalcSerFrame::Expr {
                        expr: b,
                        depth: depth + 1,
                    });
                    stack.push(CalcSerFrame::Lit(" / "));
                    stack.push(CalcSerFrame::Expr {
                        expr: a,
                        depth: depth + 1,
                    });
                }
                CalcExpr::Min(args) | CalcExpr::Max(args) => {
                    if depth >= MAX_VALUE_DEPTH {
                        return false;
                    }
                    let fn_name = if matches!(expr, CalcExpr::Min(_)) {
                        "min("
                    } else {
                        "max("
                    };
                    out.push_str(fn_name);
                    stack.push(CalcSerFrame::Lit(")"));
                    for (i, arg) in args.iter().enumerate().rev() {
                        stack.push(CalcSerFrame::Expr {
                            expr: arg,
                            depth: depth + 1,
                        });
                        if i > 0 {
                            stack.push(CalcSerFrame::Lit(", "));
                        }
                    }
                }
                CalcExpr::Clamp(lo, mid, hi) => {
                    if depth >= MAX_VALUE_DEPTH {
                        return false;
                    }
                    out.push_str("clamp(");
                    stack.push(CalcSerFrame::Lit(")"));
                    stack.push(CalcSerFrame::Expr {
                        expr: hi,
                        depth: depth + 1,
                    });
                    stack.push(CalcSerFrame::Lit(", "));
                    stack.push(CalcSerFrame::Expr {
                        expr: mid,
                        depth: depth + 1,
                    });
                    stack.push(CalcSerFrame::Lit(", "));
                    stack.push(CalcSerFrame::Expr {
                        expr: lo,
                        depth: depth + 1,
                    });
                }
                CalcExpr::MathFn { name, args } => {
                    if depth >= MAX_VALUE_DEPTH {
                        return false;
                    }
                    out.push_str(name);
                    out.push('(');
                    stack.push(CalcSerFrame::Lit(")"));
                    for (i, arg) in args.iter().enumerate().rev() {
                        match arg {
                            CalcMathArg::Keyword(kw) => stack.push(CalcSerFrame::Lit(kw.as_str())),
                            CalcMathArg::Expr(e) => stack.push(CalcSerFrame::Expr {
                                expr: e,
                                depth: depth + 1,
                            }),
                        }
                        if i > 0 {
                            stack.push(CalcSerFrame::Lit(", "));
                        }
                    }
                }
            },
        }
    }
    out.len() <= MAX_REL_MATH_SRC_BYTES
}

fn unit_suffix_for_check(unit: &Unit) -> &str {
    match unit {
        Unit::Px => "px",
        Unit::Pt => "pt",
        Unit::Rem => "rem",
        Unit::Em => "em",
        Unit::Fr => "fr",
        Unit::Vw => "vw",
        Unit::Vh => "vh",
        Unit::Svw => "svw",
        Unit::Svh => "svh",
        Unit::Lvw => "lvw",
        Unit::Lvh => "lvh",
        Unit::Dvw => "dvw",
        Unit::Dvh => "dvh",
        Unit::Cqw => "cqw",
        Unit::Cqh => "cqh",
        Unit::Cqi => "cqi",
        Unit::Cqb => "cqb",
        Unit::Cqmin => "cqmin",
        Unit::Cqmax => "cqmax",
        Unit::Ch => "ch",
        Unit::Ex => "ex",
        Unit::Cap => "cap",
        Unit::Ic => "ic",
        Unit::Lh => "lh",
        Unit::Rlh => "rlh",
        Unit::Deg => "deg",
        Unit::Rad => "rad",
        Unit::Turn => "turn",
        Unit::Grad => "grad",
        Unit::S => "s",
        Unit::Ms => "ms",
        Unit::Other(s) => s.as_str(),
    }
}

/// 校验 CSS Color 5 相对颜色中含通道关键字的数学函数表达式（如 `calc(h + 120)`、`min(c, 0.2)`）
/// 在给定通道槽位与允许通道关键字集下是否满足 CSS Values 4 量纲代数与槽位约束。
pub fn check_relative_color_math_fn(
    name: &str,
    args: &[CssValue],
    slot: ColorChannelSlot,
    rel_keywords: &[&str],
) -> bool {
    let lower = name.to_ascii_lowercase();
    if !is_css_math_fn_name(&lower) || args.is_empty() {
        return false;
    }
    let mut inner_src = String::new();
    for (i, arg) in args.iter().enumerate() {
        if i > 0 {
            inner_src.push_str(", ");
        }
        if !serialize_rel_math_value(arg, rel_keywords, &mut inner_src)
            || inner_src.len() > MAX_REL_MATH_SRC_BYTES
        {
            return false;
        }
    }
    let Ok(tokens) = tokenize(&inner_src) else {
        return false;
    };
    let Some(Ok(expr)) = crate::value_calc::parse_math_function_depth(&lower, &tokens, 0, 0) else {
        return false;
    };
    match (slot, infer_calc_dim_type(&expr)) {
        (_, Some(CalcDimType::Dynamic)) => true,
        (ColorChannelSlot::NumPct, Some(CalcDimType::Concrete(v))) => {
            v.is_number() || v.is_percentage()
        }
        (ColorChannelSlot::AngleNum, Some(CalcDimType::Concrete(v))) => {
            v.is_number() || (v.is_angle() && v.percent_hint.is_none())
        }
        (ColorChannelSlot::NumOnly, Some(CalcDimType::Concrete(v))) => v.is_number(),
        (ColorChannelSlot::PctOnly, Some(CalcDimType::Concrete(v))) => v.is_percentage(),
        _ => false,
    }
}
