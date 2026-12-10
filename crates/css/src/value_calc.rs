//! CSS Values 4 数学表达式（`calc()`/`min()`/`max()`/`clamp()` 及阶梯/三角/指数/符号函数）解析器。

use crate::lexer::{CssToken, ParseError, SpannedToken};
use crate::value::{
    CalcConst, CalcExpr, CalcMathArg, CssValue, MAX_CALC_OPS, MAX_VALUE_DEPTH, Unit,
    parse_var_depth, split_top_level_commas, take_paren_slice, trim_ws,
};

pub(crate) fn parse_calc_expr_depth(
    tokens: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CalcExpr, ParseError> {
    if depth > MAX_VALUE_DEPTH {
        return Err(ParseError::new(
            "CSS calc nesting exceeds maximum depth",
            offset,
        ));
    }
    let mut parser = CalcParser {
        tokens,
        pos: 0,
        depth,
        ops: 0,
    };
    let expr = parser.parse_sum(offset)?;
    parser.skip_ws();
    if let Some(tok) = parser.peek() {
        return Err(ParseError::new(
            format!("unexpected token `{:?}` in calc expression", tok.token),
            tok.span.offset,
        ));
    }
    Ok(expr)
}

struct CalcParser<'a> {
    tokens: &'a [SpannedToken],
    pos: usize,
    depth: usize,
    ops: usize,
}

impl<'a> CalcParser<'a> {
    fn bump_op(&mut self, offset: usize) -> Result<(), ParseError> {
        self.ops += 1;
        if self.ops > MAX_CALC_OPS {
            return Err(ParseError::new(
                "CSS calc expression exceeds maximum operator count",
                offset,
            ));
        }
        Ok(())
    }

    fn peek(&self) -> Option<&'a SpannedToken> {
        self.tokens.get(self.pos)
    }

    fn skip_ws(&mut self) {
        while matches!(
            self.peek(),
            Some(SpannedToken {
                token: CssToken::Whitespace,
                ..
            })
        ) {
            self.pos += 1;
        }
    }

    fn parse_sum(&mut self, offset: usize) -> Result<CalcExpr, ParseError> {
        let mut lhs = self.parse_product(offset)?;
        loop {
            let before_ws = self.pos;
            self.skip_ws();
            let had_leading_ws = self.pos > before_ws;
            match self.peek().map(|t| &t.token) {
                Some(CssToken::Delim(op @ ('+' | '-'))) => {
                    let op = *op;
                    let op_offset = self.peek().map_or(offset, |t| t.span.offset);
                    // CSS Values 4：二元 `+` 与 `-` 两侧都必须有空白。
                    if !had_leading_ws {
                        return Err(ParseError::new(
                            format!("`{op}` in `calc()` requires surrounding whitespace"),
                            op_offset,
                        ));
                    }
                    self.bump_op(offset)?;
                    self.pos += 1;
                    let after_ws = self.pos;
                    self.skip_ws();
                    if self.pos == after_ws {
                        return Err(ParseError::new(
                            format!("`{op}` in `calc()` requires surrounding whitespace"),
                            op_offset,
                        ));
                    }
                    let rhs = self.parse_product(offset)?;
                    lhs = if op == '+' {
                        CalcExpr::Add(Box::new(lhs), Box::new(rhs))
                    } else {
                        CalcExpr::Sub(Box::new(lhs), Box::new(rhs))
                    };
                }
                _ => {
                    self.pos = before_ws;
                    break;
                }
            }
        }
        Ok(lhs)
    }

    fn parse_product(&mut self, offset: usize) -> Result<CalcExpr, ParseError> {
        let mut lhs = self.parse_atom(offset)?;
        loop {
            let saved = self.pos;
            self.skip_ws();
            match self.peek().map(|t| &t.token) {
                Some(CssToken::Delim('*')) => {
                    self.bump_op(offset)?;
                    self.pos += 1;
                    let rhs = self.parse_atom(offset)?;
                    lhs = CalcExpr::Mul(Box::new(lhs), Box::new(rhs));
                }
                Some(CssToken::Delim('/')) => {
                    self.bump_op(offset)?;
                    self.pos += 1;
                    let rhs = self.parse_atom(offset)?;
                    lhs = CalcExpr::Div(Box::new(lhs), Box::new(rhs));
                }
                _ => {
                    // 未匹配 `*`/`/` 时恢复到空白前，确保上层 `parse_sum` 能检测到 `+`/`-` 左侧空白。
                    self.pos = saved;
                    break;
                }
            }
        }
        Ok(lhs)
    }

    fn parse_atom(&mut self, offset: usize) -> Result<CalcExpr, ParseError> {
        self.skip_ws();
        let Some(tok) = self.peek() else {
            return Err(ParseError::new(
                "expected operand in calc expression",
                offset,
            ));
        };
        let tok_offset = tok.span.offset;
        match &tok.token {
            CssToken::Number { value, .. } => {
                let v = *value;
                self.pos += 1;
                Ok(CalcExpr::Number(v))
            }
            CssToken::Ident(name) => {
                let lower = name.to_ascii_lowercase();
                let constant = match lower.as_str() {
                    "infinity" => CalcConst::Infinity,
                    "-infinity" => CalcConst::NegInfinity,
                    "nan" => CalcConst::NaN,
                    "pi" => CalcConst::Pi,
                    "e" => CalcConst::E,
                    _ => {
                        return Err(ParseError::new(
                            format!("unexpected identifier `{name}` in calc expression"),
                            tok_offset,
                        ));
                    }
                };
                self.pos += 1;
                Ok(CalcExpr::Const(constant))
            }
            CssToken::Percentage { value, .. } => {
                let v = *value;
                self.pos += 1;
                Ok(CalcExpr::Percentage(v))
            }
            CssToken::Dimension { value, unit, .. } => {
                let v = *value;
                let u = Unit::from_css(unit);
                self.pos += 1;
                Ok(CalcExpr::Dimension { value: v, unit: u })
            }
            CssToken::LeftParen => {
                self.pos += 1;
                let inner = take_paren_slice(self.tokens, &mut self.pos, tok_offset)?;
                parse_calc_expr_depth(inner, tok_offset, self.depth + 1)
            }
            CssToken::Function(name) => {
                let lower = name.to_ascii_lowercase();
                self.pos += 1;
                let inner = take_paren_slice(self.tokens, &mut self.pos, tok_offset)?;
                if lower == "var" {
                    return match parse_var_depth(inner, tok_offset, self.depth + 1)? {
                        CssValue::Var {
                            name,
                            fallback,
                            fallback_raw,
                        } => Ok(CalcExpr::Var {
                            name,
                            fallback,
                            fallback_raw,
                        }),
                        _ => unreachable!(),
                    };
                }
                match parse_math_function_depth(&lower, inner, tok_offset, self.depth + 1) {
                    Some(res) => res,
                    None => Err(ParseError::new(
                        format!("unsupported function `{lower}()` inside calc()"),
                        tok_offset,
                    )),
                }
            }
            other => Err(ParseError::new(
                format!("unexpected token `{other:?}` in calc expression"),
                tok_offset,
            )),
        }
    }
}

fn parse_round_strategy(tokens: &[SpannedToken]) -> Option<String> {
    let trimmed = trim_ws(tokens);
    let [
        SpannedToken {
            token: CssToken::Ident(id),
            ..
        },
    ] = trimmed
    else {
        return None;
    };
    let lower = id.to_ascii_lowercase();
    matches!(lower.as_str(), "nearest" | "up" | "down" | "to-zero").then_some(lower)
}

fn calc_expr_has_var(expr: &CalcExpr) -> bool {
    match expr {
        CalcExpr::Var { .. } => true,
        CalcExpr::Number(_)
        | CalcExpr::Const(_)
        | CalcExpr::Percentage(_)
        | CalcExpr::Dimension { .. } => false,
        CalcExpr::Neg(inner) => calc_expr_has_var(inner),
        CalcExpr::Add(a, b) | CalcExpr::Sub(a, b) | CalcExpr::Mul(a, b) | CalcExpr::Div(a, b) => {
            calc_expr_has_var(a) || calc_expr_has_var(b)
        }
        CalcExpr::Min(xs) | CalcExpr::Max(xs) => xs.iter().any(calc_expr_has_var),
        CalcExpr::Clamp(a, b, c) => {
            calc_expr_has_var(a) || calc_expr_has_var(b) || calc_expr_has_var(c)
        }
        CalcExpr::MathFn { args, .. } => args.iter().any(|arg| match arg {
            CalcMathArg::Expr(e) => calc_expr_has_var(e),
            CalcMathArg::Keyword(_) => false,
        }),
    }
}

/// 保守判定 `calc` 表达式是否静态确定带有量纲或百分比（不含 `var()`，且排除同量纲相除得到的无量纲比值）。
///
/// CSS Values 4 规定 `round(A)` / `round(<strategy>, A)` 省略步长 `B` 时默认 `B = 1`（无量纲 `<number>`），
/// 因此静态为 `<dimension>` 或 `<percentage>` 的 `A` 必然触发类型不兼容错误。
fn calc_expr_is_statically_dimensioned(expr: &CalcExpr) -> bool {
    match expr {
        CalcExpr::Dimension { .. } | CalcExpr::Percentage(_) => true,
        CalcExpr::Neg(inner) => calc_expr_is_statically_dimensioned(inner),
        CalcExpr::Add(a, b) | CalcExpr::Sub(a, b) | CalcExpr::Mul(a, b) => {
            !calc_expr_has_var(expr)
                && (calc_expr_is_statically_dimensioned(a)
                    || calc_expr_is_statically_dimensioned(b))
        }
        CalcExpr::Div(a, b) => {
            !calc_expr_has_var(expr)
                && calc_expr_is_statically_dimensioned(a)
                && !calc_expr_is_statically_dimensioned(b)
        }
        CalcExpr::Min(xs) | CalcExpr::Max(xs) => {
            !calc_expr_has_var(expr) && xs.iter().any(calc_expr_is_statically_dimensioned)
        }
        CalcExpr::Clamp(a, b, c) => {
            !calc_expr_has_var(expr)
                && (calc_expr_is_statically_dimensioned(a)
                    || calc_expr_is_statically_dimensioned(b)
                    || calc_expr_is_statically_dimensioned(c))
        }
        CalcExpr::MathFn { name, args } => !calc_expr_has_var(expr) && match name.as_str() {
            "asin" | "acos" | "atan" | "atan2" => true,
            "abs" | "round" | "mod" | "rem" | "hypot" => args.iter().any(
                |arg| matches!(arg, CalcMathArg::Expr(e) if calc_expr_is_statically_dimensioned(e)),
            ),
            _ => false,
        },
        CalcExpr::Number(_) | CalcExpr::Const(_) | CalcExpr::Var { .. } => false,
    }
}

/// 统一解析顶层与嵌套于 `calc()` 内部的 CSS Values 4 数学函数，并按函数签名校验参数个数与策略关键字。
pub(crate) fn parse_math_function_depth(
    lower: &str,
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Option<Result<CalcExpr, ParseError>> {
    let parsed = match lower {
        "calc" => parse_calc_expr_depth(inner, offset, depth),
        "min" | "max" => (|| {
            let parts = split_top_level_commas(inner)?;
            let mut exprs = Vec::with_capacity(parts.len());
            for part in parts {
                exprs.push(parse_calc_expr_depth(part, offset, depth)?);
            }
            Ok(if lower == "min" {
                CalcExpr::Min(exprs)
            } else {
                CalcExpr::Max(exprs)
            })
        })(),
        "clamp" => (|| {
            let parts = split_top_level_commas(inner)?;
            if parts.len() != 3 {
                return Err(ParseError::new(
                    "`clamp()` expects exactly 3 arguments",
                    offset,
                ));
            }
            Ok(CalcExpr::Clamp(
                Box::new(parse_calc_expr_depth(parts[0], offset, depth)?),
                Box::new(parse_calc_expr_depth(parts[1], offset, depth)?),
                Box::new(parse_calc_expr_depth(parts[2], offset, depth)?),
            ))
        })(),
        "round" => (|| {
            let parts = split_top_level_commas(inner)?;
            let args = match parts.as_slice() {
                [a] => {
                    let expr = parse_calc_expr_depth(a, offset, depth)?;
                    if calc_expr_is_statically_dimensioned(&expr) {
                        return Err(ParseError::new(
                            "`round()` with omitted interval requires a unitless `<number>` argument",
                            offset,
                        ));
                    }
                    vec![CalcMathArg::Expr(expr)]
                }
                [a, b] => {
                    if let Some(kw) = parse_round_strategy(a) {
                        let expr = parse_calc_expr_depth(b, offset, depth)?;
                        if calc_expr_is_statically_dimensioned(&expr) {
                            return Err(ParseError::new(
                                "`round()` with omitted interval requires a unitless `<number>` argument",
                                offset,
                            ));
                        }
                        vec![CalcMathArg::Keyword(kw), CalcMathArg::Expr(expr)]
                    } else {
                        vec![
                            CalcMathArg::Expr(parse_calc_expr_depth(a, offset, depth)?),
                            CalcMathArg::Expr(parse_calc_expr_depth(b, offset, depth)?),
                        ]
                    }
                }
                [a, b, c] => {
                    let first = if let Some(kw) = parse_round_strategy(a) {
                        CalcMathArg::Keyword(kw)
                    } else if let Ok(expr @ CalcExpr::Var { .. }) =
                        parse_calc_expr_depth(a, offset, depth)
                    {
                        CalcMathArg::Expr(expr)
                    } else {
                        return Err(ParseError::new(
                            "`round()` with 3 arguments requires a rounding strategy keyword",
                            offset,
                        ));
                    };
                    vec![
                        first,
                        CalcMathArg::Expr(parse_calc_expr_depth(b, offset, depth)?),
                        CalcMathArg::Expr(parse_calc_expr_depth(c, offset, depth)?),
                    ]
                }
                _ => {
                    return Err(ParseError::new(
                        "`round()` expects 1 to 3 arguments",
                        offset,
                    ));
                }
            };
            Ok(CalcExpr::MathFn {
                name: "round".to_owned(),
                args,
            })
        })(),
        "mod" | "rem" | "atan2" | "pow" | "sin" | "cos" | "tan" | "asin" | "acos" | "atan"
        | "sqrt" | "exp" | "abs" | "sign" | "log" | "hypot" => (|| {
            let parts = split_top_level_commas(inner)?;
            let (min_arity, max_arity) = match lower {
                "mod" | "rem" | "atan2" | "pow" => (2, 2),
                "log" => (1, 2),
                "hypot" => (1, usize::MAX),
                _ => (1, 1),
            };
            if parts.len() < min_arity || parts.len() > max_arity {
                return Err(ParseError::new(
                    format!("`{lower}()` argument count out of range"),
                    offset,
                ));
            }
            let mut args = Vec::with_capacity(parts.len());
            for part in parts {
                args.push(CalcMathArg::Expr(parse_calc_expr_depth(
                    part, offset, depth,
                )?));
            }
            Ok(CalcExpr::MathFn {
                name: lower.to_owned(),
                args,
            })
        })(),
        _ => return None,
    };
    Some(parsed)
}

#[cfg(test)]
mod tests {
    use crate::parser::parse_inline_style;

    #[test]
    fn round_with_omitted_interval_rejects_static_dimensions_and_allows_numbers_or_var() {
        for ok in [
            "line-height: round(1.5)",
            "line-height: round(up, 1.5)",
            "line-height: round(to-zero, 10px / 2px)",
            "line-height: round(sin(30deg))",
            "line-height: round(sign(10px))",
            "width: round(var(--x))",
            "width: round(up, var(--x))",
            "width: round(10px, 2px)",
            "width: round(up, 10px, 2px)",
            "width: round(50%, 10%)",
        ] {
            assert!(
                parse_inline_style(ok).is_ok(),
                "`{ok}` must parse cleanly under CSS Values 4"
            );
        }
        for bad in [
            "width: round(10px)",
            "width: round(up, 10px)",
            "width: round(nearest, 50%)",
            "width: round(10px + 5px)",
            "width: round(10px / 2)",
            "width: round(abs(10px))",
            "width: round(asin(0.5))",
        ] {
            assert!(
                parse_inline_style(bad).is_err(),
                "`{bad}` must be rejected because omitted interval B defaults to unitless 1"
            );
        }
    }
}
