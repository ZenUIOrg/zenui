//! CSS Values 4 数学表达式（`calc()`/`min()`/`max()`/`clamp()` 及阶梯/三角/指数/符号函数）解析器。

use crate::lexer::{CssToken, ParseError, SpannedToken};
use crate::value::{
    CalcConst, CalcExpr, CalcMathArg, CssValue, MAX_CALC_OPS, MAX_VALUE_DEPTH, Unit,
    parse_var_depth, split_top_level_commas, take_paren_slice, trim_ws,
};
use zenui_css_ir::value_calc_type::{CalcDimType, expr_contains_var, infer_calc_dim_type};

/// 单次可变参数学函数（`min()`/`max()`/`hypot()`）允许的最大参数个数，防止超大 AST 放大内存与栈深度。
pub(crate) const MAX_MATH_FN_ARGS: usize = 64;

fn bump_calc_op(ops: &mut usize, offset: usize) -> Result<(), ParseError> {
    *ops += 1;
    if *ops > MAX_CALC_OPS {
        return Err(ParseError::new(
            "CSS calc expression exceeds maximum operator count",
            offset,
        ));
    }
    Ok(())
}

fn parse_calc_expr_with_ops(
    tokens: &[SpannedToken],
    offset: usize,
    depth: usize,
    ops: &mut usize,
    allow_size: bool,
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
        ops,
        allow_size,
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

struct CalcParser<'a, 'b> {
    tokens: &'a [SpannedToken],
    pos: usize,
    depth: usize,
    ops: &'b mut usize,
    allow_size: bool,
}

impl<'a> CalcParser<'a, '_> {
    fn bump_op(&mut self, offset: usize) -> Result<(), ParseError> {
        bump_calc_op(self.ops, offset)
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
                if self.allow_size && lower == "size" {
                    self.pos += 1;
                    return Ok(CalcExpr::SizeKeyword);
                }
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
                parse_calc_expr_with_ops(
                    inner,
                    tok_offset,
                    self.depth + 1,
                    self.ops,
                    self.allow_size,
                )
            }
            CssToken::Function(name) => {
                let lower = name.to_ascii_lowercase();
                self.pos += 1;
                let inner = take_paren_slice(self.tokens, &mut self.pos, tok_offset)?;
                if lower == "var" {
                    let mut parsed = parse_var_depth(inner, tok_offset, self.depth + 1)?;
                    return match &mut parsed {
                        CssValue::Var {
                            name,
                            fallback,
                            fallback_raw,
                        } => Ok(CalcExpr::Var {
                            name: std::mem::take(name),
                            fallback: fallback.take(),
                            fallback_raw: fallback_raw.take(),
                        }),
                        _ => unreachable!(),
                    };
                }
                match parse_math_function_with_ops(
                    &lower,
                    inner,
                    tok_offset,
                    self.depth + 1,
                    self.ops,
                    self.allow_size,
                ) {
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

fn is_clamp_none_keyword(tokens: &[SpannedToken]) -> bool {
    matches!(
        trim_ws(tokens),
        [SpannedToken {
            token: CssToken::Ident(id),
            ..
        }] if id.eq_ignore_ascii_case("none")
    )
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

/// 统一解析顶层与嵌套于 `calc()` 内部的 CSS Values 4 数学函数，并按函数签名校验参数个数、策略关键字与量纲代数。
pub(crate) fn parse_math_function_depth(
    lower: &str,
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Option<Result<CalcExpr, ParseError>> {
    let mut ops = 0usize;
    parse_math_function_with_ops(lower, inner, offset, depth, &mut ops, false)
}

/// 解析 CSS Values 5 `calc-size(<calc-size-basis>, <calc-sum>)`。
pub(crate) fn parse_calc_size_depth(
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    let mut ops = 0usize;
    parse_calc_size_with_ops(inner, offset, depth, &mut ops)
}

fn is_length_percentage_calc_dim(expr: &CalcExpr) -> bool {
    match infer_calc_dim_type(expr) {
        Some(CalcDimType::Dynamic) => true,
        Some(CalcDimType::Concrete(v)) => v
            .resolve_to_valid_final()
            .is_some_and(|r| r.is_length() || r.is_percentage()),
        None => false,
    }
}

fn parse_calc_size_basis(
    tokens: &[SpannedToken],
    offset: usize,
    depth: usize,
    ops: &mut usize,
) -> Result<(CssValue, bool), ParseError> {
    if let [
        SpannedToken {
            token: CssToken::Ident(id),
            ..
        },
    ] = tokens
    {
        let lower = id.to_ascii_lowercase();
        return match lower.as_str() {
            "any" => Ok((CssValue::Ident(lower), true)),
            "auto"
            | "min-content"
            | "max-content"
            | "fit-content"
            | "stretch"
            | "content"
            | "-webkit-fill-available" => Ok((CssValue::Ident(lower), false)),
            _ => Err(ParseError::new(
                format!("invalid basis keyword `{id}` in `calc-size()`"),
                offset,
            )),
        };
    }
    if let Some(SpannedToken {
        token: CssToken::Function(name),
        span,
    }) = tokens.first()
        && name.eq_ignore_ascii_case("calc-size")
    {
        let mut pos = 1usize;
        let inner = take_paren_slice(tokens, &mut pos, span.offset)?;
        if trim_ws(&tokens[pos..]).is_empty() {
            let nested = parse_calc_size_with_ops(inner, span.offset, depth + 1, ops)?;
            return Ok((nested, false));
        }
        return Err(ParseError::new(
            "unexpected trailing tokens after nested `calc-size()` basis",
            tokens[pos].span.offset,
        ));
    }
    let basis_expr = parse_calc_expr_with_ops(tokens, offset, depth, ops, false)?;
    if !is_length_percentage_calc_dim(&basis_expr) {
        return Err(ParseError::new(
            "`calc-size()` basis must be a sizing keyword, nested `calc-size()`, or <length-percentage>",
            offset,
        ));
    }
    Ok((CssValue::Calc(basis_expr), false))
}

fn parse_calc_size_with_ops(
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
    ops: &mut usize,
) -> Result<CssValue, ParseError> {
    if depth > MAX_VALUE_DEPTH {
        return Err(ParseError::new(
            "CSS `calc-size()` nesting exceeds maximum depth",
            offset,
        ));
    }
    let parts = split_top_level_commas(inner)?;
    if parts.len() != 2 {
        return Err(ParseError::new(
            "`calc-size()` expects exactly 2 arguments",
            offset,
        ));
    }
    let basis_tokens = trim_ws(parts[0]);
    let expr_tokens = trim_ws(parts[1]);
    if basis_tokens.is_empty() || expr_tokens.is_empty() {
        return Err(ParseError::new("empty argument in `calc-size()`", offset));
    }
    bump_calc_op(ops, offset)?;
    let (basis, is_any_basis) = parse_calc_size_basis(basis_tokens, offset, depth, ops)?;
    let expr = parse_calc_expr_with_ops(expr_tokens, offset, depth, ops, !is_any_basis)?;
    if !is_length_percentage_calc_dim(&expr) {
        return Err(ParseError::new(
            "`calc-size()` calculation must resolve to a <length-percentage>",
            offset,
        ));
    }
    Ok(CssValue::Function {
        name: "calc-size".to_owned(),
        args: vec![basis, CssValue::Calc(expr)],
    })
}

fn parse_math_function_with_ops(
    lower: &str,
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
    ops: &mut usize,
    allow_size: bool,
) -> Option<Result<CalcExpr, ParseError>> {
    let parsed = match lower {
        "calc" => parse_calc_expr_with_ops(inner, offset, depth, ops, allow_size),
        "min" | "max" => (|| {
            let parts = split_top_level_commas(inner)?;
            if parts.len() > MAX_MATH_FN_ARGS {
                return Err(ParseError::new(
                    format!("`{lower}()` exceeds maximum argument count ({MAX_MATH_FN_ARGS})"),
                    offset,
                ));
            }
            let mut exprs = Vec::with_capacity(parts.len());
            for part in parts {
                bump_calc_op(ops, offset)?;
                exprs.push(parse_calc_expr_with_ops(
                    part, offset, depth, ops, allow_size,
                )?);
            }
            let expr = if lower == "min" {
                CalcExpr::Min(exprs)
            } else {
                CalcExpr::Max(exprs)
            };
            if infer_calc_dim_type(&expr).is_none() {
                return Err(ParseError::new(
                    format!("`{lower}()` arguments have incompatible or invalid dimensional types"),
                    offset,
                ));
            }
            Ok(expr)
        })(),
        "clamp" => (|| {
            let parts = split_top_level_commas(inner)?;
            if parts.len() == 3 {
                bump_calc_op(ops, offset)?;
                // CSS Values 4 允许 `clamp()` 的最小/最大上界单独或同时写作 `none`（无该侧夹紧），
                // 解析期直接去糖为等价的 `min()`、`max()` 或中间表达式本身，天然保持量纲代数、
                // `percent_hint` 语义与规范序列化一致。
                let min_expr = if is_clamp_none_keyword(parts[0]) {
                    None
                } else {
                    Some(parse_calc_expr_with_ops(
                        parts[0], offset, depth, ops, allow_size,
                    )?)
                };
                let val_expr = parse_calc_expr_with_ops(parts[1], offset, depth, ops, allow_size)?;
                let max_expr = if is_clamp_none_keyword(parts[2]) {
                    None
                } else {
                    Some(parse_calc_expr_with_ops(
                        parts[2], offset, depth, ops, allow_size,
                    )?)
                };
                let expr = match (min_expr, max_expr) {
                    (Some(min_e), Some(max_e)) => {
                        CalcExpr::Clamp(Box::new(min_e), Box::new(val_expr), Box::new(max_e))
                    }
                    (None, Some(max_e)) => CalcExpr::Min(vec![val_expr, max_e]),
                    (Some(min_e), None) => CalcExpr::Max(vec![min_e, val_expr]),
                    (None, None) => val_expr,
                };
                if infer_calc_dim_type(&expr).is_none() {
                    return Err(ParseError::new(
                        "`clamp()` arguments have incompatible or invalid dimensional types",
                        offset,
                    ));
                }
                return Ok(expr);
            }
            if (1..3).contains(&parts.len()) {
                bump_calc_op(ops, offset)?;
                let mut args = Vec::with_capacity(parts.len());
                let mut has_var = false;
                for part in &parts {
                    if parts.len() == 2 && is_clamp_none_keyword(part) {
                        args.push(CalcMathArg::Keyword("none".to_owned()));
                        continue;
                    }
                    let expr = parse_calc_expr_with_ops(part, offset, depth, ops, allow_size)?;
                    has_var |= expr_contains_var(&expr);
                    args.push(CalcMathArg::Expr(expr));
                }
                if has_var {
                    return Ok(CalcExpr::MathFn {
                        name: "clamp".to_owned(),
                        args,
                    });
                }
            }
            Err(ParseError::new(
                "`clamp()` expects exactly 3 arguments",
                offset,
            ))
        })(),
        "round" => (|| {
            let parts = split_top_level_commas(inner)?;
            bump_calc_op(ops, offset)?;
            let args = match parts.as_slice() {
                [a] => vec![CalcMathArg::Expr(parse_calc_expr_with_ops(
                    a, offset, depth, ops, allow_size,
                )?)],
                [a, b] => {
                    if let Some(kw) = parse_round_strategy(a) {
                        vec![
                            CalcMathArg::Keyword(kw),
                            CalcMathArg::Expr(parse_calc_expr_with_ops(
                                b, offset, depth, ops, allow_size,
                            )?),
                        ]
                    } else {
                        vec![
                            CalcMathArg::Expr(parse_calc_expr_with_ops(
                                a, offset, depth, ops, allow_size,
                            )?),
                            CalcMathArg::Expr(parse_calc_expr_with_ops(
                                b, offset, depth, ops, allow_size,
                            )?),
                        ]
                    }
                }
                [a, b, c] => {
                    let first = if let Some(kw) = parse_round_strategy(a) {
                        CalcMathArg::Keyword(kw)
                    } else if let Ok(expr @ CalcExpr::Var { .. }) =
                        parse_calc_expr_with_ops(a, offset, depth, ops, allow_size)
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
                        CalcMathArg::Expr(parse_calc_expr_with_ops(
                            b, offset, depth, ops, allow_size,
                        )?),
                        CalcMathArg::Expr(parse_calc_expr_with_ops(
                            c, offset, depth, ops, allow_size,
                        )?),
                    ]
                }
                _ => {
                    return Err(ParseError::new(
                        "`round()` expects 1 to 3 arguments",
                        offset,
                    ));
                }
            };
            let expr = CalcExpr::MathFn {
                name: "round".to_owned(),
                args,
            };
            if infer_calc_dim_type(&expr).is_none() {
                return Err(ParseError::new(
                    "`round()` arguments have incompatible or invalid dimensional types",
                    offset,
                ));
            }
            Ok(expr)
        })(),
        "mod" | "rem" | "atan2" | "pow" | "sin" | "cos" | "tan" | "asin" | "acos" | "atan"
        | "sqrt" | "exp" | "abs" | "sign" | "log" | "hypot" => (|| {
            let parts = split_top_level_commas(inner)?;
            let (min_arity, max_arity) = match lower {
                "mod" | "rem" | "atan2" | "pow" => (2, 2),
                "log" => (1, 2),
                "hypot" => (1, MAX_MATH_FN_ARGS),
                _ => (1, 1),
            };
            if lower == "hypot" && parts.len() > MAX_MATH_FN_ARGS {
                return Err(ParseError::new(
                    format!("`hypot()` exceeds maximum argument count ({MAX_MATH_FN_ARGS})"),
                    offset,
                ));
            }
            let allow_var_short = parts.len() < min_arity && parts.len() == 1;
            if (parts.len() < min_arity && !allow_var_short) || parts.len() > max_arity {
                return Err(ParseError::new(
                    format!("`{lower}()` argument count out of range"),
                    offset,
                ));
            }
            let mut args = Vec::with_capacity(parts.len());
            let mut has_var = false;
            for part in &parts {
                bump_calc_op(ops, offset)?;
                let expr = parse_calc_expr_with_ops(part, offset, depth, ops, allow_size)?;
                has_var |= expr_contains_var(&expr);
                args.push(CalcMathArg::Expr(expr));
            }
            if parts.len() < min_arity && !has_var {
                return Err(ParseError::new(
                    format!("`{lower}()` argument count out of range"),
                    offset,
                ));
            }
            let expr = CalcExpr::MathFn {
                name: lower.to_owned(),
                args,
            };
            if infer_calc_dim_type(&expr).is_none() {
                return Err(ParseError::new(
                    format!("`{lower}()` arguments have incompatible or invalid dimensional types"),
                    offset,
                ));
            }
            Ok(expr)
        })(),
        _ => return None,
    };
    Some(parsed)
}

#[cfg(test)]
mod tests {
    use crate::decls::parse_inline_style;

    #[test]
    fn css_values_4_dimensional_algebra_matches_chrome_158() {
        for ok in [
            "line-height: round(1.5)",
            "line-height: round(up, 1.5)",
            "line-height: round(to-zero, 10px / 2px)",
            "line-height: round(10px * (1 / 2px))",
            "line-height: round((1 / 2px) * 10px)",
            "line-height: round(up, 10px * (1 / 2px))",
            "line-height: round((10px * 2px) / (5px * 4px))",
            "line-height: round(10px * (1 / 2em))",
            "line-height: round((10px + 20%) / 1px)",
            "line-height: round(sin(30deg))",
            "line-height: round(sign(10px))",
            "width: round(var(--x))",
            "width: round(up, var(--x))",
            "width: round(10px, 2px)",
            "width: round(up, 10px, 2px)",
            "width: round(50%, 10%)",
            "color: rgb(calc(10px * (1 / 2px)) 0 0)",
            "color: rgb(calc((10px * 2deg) / (5deg * 4px)) 0 0)",
            "color: rgb(calc((10% * 2%) / 1%) 0 0)",
            "color: rgb(calc((10px + 20%) / 1px) 0 0)",
            "color: rgb(calc(10hz / 2khz) 0 0)",
            "color: rgb(calc(10dpi / 2dppx) 0 0)",
            "color: hsl(calc((10deg * 2px) / 1px) 50% 50%)",
            "color: rgb(calc(10px * var(--x)) 0 0)",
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
            "line-height: round(1 / 2px)",
            "line-height: round(2 / 10px)",
            "line-height: round(10px / 2deg)",
            "line-height: round(10px / 2px / 2px)",
            "line-height: round((10px * 2px) / 5px)",
            "width: round((10px * 2px) / 5px)",
            "line-height: round(pow(2px, 3))",
            "line-height: round(10fr / 2fr)",
            "line-height: round(10foo / 2foo)",
            "width: abs(10px * 2px)",
            "line-height: sign(10px * 2px)",
            "width: atan2(10px, 5%)",
            "color: rgb(calc(10% * 2%) 0 0)",
            "color: hsl(calc(10deg + 20%) 50% 50%)",
            "color: hsl(atan2(10%, 5%) 50% 50%)",
        ] {
            assert!(
                parse_inline_style(bad).is_err(),
                "`{bad}` must be rejected by CSS Values 4 dimensional algebra"
            );
        }
    }

    #[test]
    fn css_values_4_percent_hint_trig_atan2_color_and_var_matrix() {
        for ok in [
            // 多量纲与双侧百分比归约提示合成
            "line-height: round((10px * 2deg + 5% * 3deg) / (1deg * 1px))",
            "line-height: round((10px * 2% + 5% * 3%) / (1px * 1px))",
            "line-height: round(10px / 1% + 5% / 1px)",
            "line-height: round(10px / 1% + 5)",
            "color: rgb(calc((10px * 2deg + 5% * 3deg) / (1deg * 1px)) 0 0)",
            // `sin`/`cos`/`tan` 允许带 `percent_hint` 的 `<number>`
            "line-height: sin((10px + 20%) / 1px)",
            "color: rgb(sin(calc((10px + 20%) / 1px)) 0 0)",
            "line-height: sin(10deg * sign(10px + 20%))",
            // `atan2` 非最终复合量纲与 `asin`/`acos`/`atan` 清空输出 `percent_hint`
            "rotate: atan2(10px * 2px, 5px * 4px)",
            "rotate: atan2(1 / 2px, 1 / 4px)",
            "rotate: atan2(10px / 2deg, 5px / 4deg)",
            "color: hsl(atan2(10px * 2px, 5px * 4px) 50% 50%)",
            "line-height: sin(atan2(10px * 2%, 5px * 1%))",
            "color: hsl(from red atan2(10%, 5%) 50% 50%)",
            "color: hsl(from red atan2(10px * 2%, 5px * 1%) 50% 50%)",
            "color: hsl(from red atan((10px + 20%) / 1px) 50% 50%)",
            "line-height: sin(atan((10px + 20%) / 1px))",
            "color: hsl(atan2(var(--x), 10%) 50% 50%)",
            // 全量产出 `<number>` 的数学函数清空 `percent_hint`（允许后续乘 `1%` 进入 `<percentage>` 槽）
            "color: color-mix(in oklab, red calc(sign(10px + 20%) * 1%), blue)",
            "color: color-mix(in oklab, red calc(round((10px + 20%) / 1px) * 1%), blue)",
            "color: color-mix(in oklab, red calc(round((10px + 20%) / 1px, 2) * 1%), blue)",
            "color: color-mix(in oklab, red calc(mod((10px + 20%) / 1px, 2) * 1%), blue)",
            "color: color-mix(in oklab, red calc(rem((10px + 20%) / 1px, 2) * 1%), blue)",
            "color: color-mix(in oklab, red calc(hypot((10px + 20%) / 1px, 2) * 1%), blue)",
            "color: color-mix(in oklab, red calc(abs((10px + 20%) / 1px) * 1%), blue)",
            "color: color-mix(in oklab, red calc(min((10px + 20%) / 1px, 5) * 1%), blue)",
            "color: color-mix(in oklab, red calc(max((10px + 20%) / 1px, 5) * 1%), blue)",
            "color: color-mix(in oklab, red calc(clamp(0, (10px + 20%) / 1px, 100) * 1%), blue)",
            "color: color-mix(in oklab, red calc(pow((10px + 20%) / 1px, 2) * 1%), blue)",
            "color: color-mix(in oklab, red calc(sqrt((10px + 20%) / 1px) * 1%), blue)",
            "color: color-mix(in oklab, red calc(log((10px + 20%) / 1px) * 1%), blue)",
            "color: color-mix(in oklab, red calc(exp((10px + 20%) / 1px) * 1%), blue)",
            "color: color-mix(in oklab, red calc(sin((10px + 20%) / 1px) * 1%), blue)",
            "line-height: log((10px + 20%) / 1px, (10deg + 20%) / 1deg)",
            // 非相对色色相槽接受已抵消 `%` 的 `<number>`
            "color: hsl(calc(10% / 5%) 50% 50%)",
            "color: hsl(calc((10px + 20%) / 1px) 50% 50%)",
            "color: hsl(sign(10%) 50% 50%)",
            "color: oklch(0.5 0.1 calc(10% / 5%))",
            // 含 `var()` 的算术与动态展开实参数量
            "width: round(10px + var(--rest))",
            "width: round(up, 10px + var(--rest))",
            "width: round(10px + var(--x), 2deg)",
            "line-height: sin(10px + var(--x))",
            "width: mod(10px + var(--rest))",
            "width: rem(10px + var(--rest))",
            "rotate: atan2(10px + var(--rest))",
            "line-height: pow(10px + var(--x), 2)",
            "line-height: pow(2 + var(--rest))",
            "width: clamp(10px, var(--rest2))",
            // `atan2` 同源或单侧 `percent_hint` 合法，且 `Time`/`Frequency`/`Resolution` 仅在
            // 归约到无量纲 `<number>` 或中间复合量纲时合法（不经非法 `<time-percentage>` 节点）
            "line-height: sin(atan2((10px + 20%) / 1px, 2))",
            "line-height: sin(atan2((10px + 20%) / 1px, (5px + 10%) / 1px))",
            "color: hsl(from red atan2((10px + 20%) / 1px, 2) 50% 50%)",
            "line-height: round(10s / 1% + 5)",
            "line-height: round(10hz / 1% + 5)",
            "line-height: round(10dpi / 1% + 5)",
            "line-height: round((10s * 2px + 5% * 3px) / (1px * 1s))",
            "line-height: round((10s * 2px + 5% * 3px) / 1s / 1px)",
            "line-height: round((10s * 2% / 2%) / 1s)",
            "line-height: sin(atan2(10px * (10s / 1% + 5), 5px * (10s / 1% + 5)))",
            // 未绑定 `percent_hint` 且携带 `%` 的唯一可归约比率与复合量纲
            "width: calc(abs(20% / 1px) * 1px)",
            "width: calc((abs(20% / 1px) * 1s) / 1s * 1px)",
            "width: calc(abs(20% * 20% / 1px))",
            "width: calc(min(20% / 1px, 50) * 1px)",
            "width: calc(min(20% * 20% / 1px, 50%))",
            "width: calc(pow(20% / 1px, 2) * 1px)",
            "width: calc(round(20% / 1px) * 1px)",
            "content: attr(data-missing, )",
            "content: attr(data-a, , \"fb\")",
            "content: attr(data-a, \"a\", \"b\")",
            "width: attr(data-w px, 30px)",
            "width: attr(data-w type(<length>), 10px)",
            "width: attr(data-w %, 50%)",
            // CSS Values 4 `clamp()` 开放单侧或双侧 `none` 边界（含大小写与 `var()` 动态参数个数）
            "width: clamp(none, 10px, 20px)",
            "width: clamp(NONE, 10px, 20px)",
            "width: clamp(10px, 20px, none)",
            "width: clamp(none, 10px, none)",
            "width: clamp(none, 50%, 20px)",
            "width: clamp(10px, 50%, none)",
            "width: clamp(none, calc(10px + 50%), none)",
            "width: calc(clamp(none, 10px * 10px, none) / 1px)",
            "color: color-mix(in oklab, red calc(clamp(none, (10px + 20%) / 1px, 100) * 1%), blue)",
            "color: rgb(from red clamp(none, r, 100) g b)",
            "width: clamp(none, var(--rest))",
            "width: clamp(var(--head), none)",
        ] {
            assert!(
                parse_inline_style(ok).is_ok(),
                "`{ok}` must parse cleanly under CSS Values 4"
            );
        }

        for bad in [
            // 非法百分比归约提示合成与冲突
            "line-height: round((10px * 2% + 5deg * 3%) / (1px * 1%))",
            "line-height: round(10px / 1% + 5deg / 1%)",
            "line-height: pow((10px + 20%) / 1px, (10deg + 20%) / 1deg)",
            "color: color-mix(in oklab, red calc(((10px + 20%) / 1px) * 1%), blue)",
            "color: color-mix(in oklab, red calc(min(10px + 20%, 30px) / 1px * 1%), blue)",
            // `sin` 拒绝带 `percent_hint` 的 `<angle>`
            "line-height: sin(10deg + 20%)",
            "line-height: sin(10deg * ((10px + 20%) / 1px))",
            // `atan2` 遗留分类精确匹配、冲突 `percent_hint` 及非相对色 `<angle>` 拒绝 `uses_percent`
            "line-height: sin(atan2(10px + 5%, 5px))",
            "line-height: sin(atan2((10px + 20%) / 1px, (10deg + 20%) / 1deg))",
            "color: hsl(from red atan2((10px + 20%) / 1px, (10deg + 20%) / 1deg) 50% 50%)",
            "line-height: sin(atan2(10px * (10px + 20%), 10px * (10deg + 20%) / 1deg * 1px))",
            "rotate: atan2(10s + 5%, 5s + 1%)",
            "color: hsl(atan2(10px * 2%, 5px * 1%) 50% 50%)",
            "color: hsl(from red calc(10deg + 20%) 50% 50%)",
            // 不存在 `<time-percentage>`/`<frequency-percentage>`/`<resolution-percentage>` 节点分类
            "line-height: round((10s + 5%) / 1s)",
            "line-height: round((10ms + 5%) / 1ms)",
            "line-height: round((10hz + 5%) / 1hz)",
            "line-height: round((10khz + 5%) / 1khz)",
            "line-height: round((10dpi + 5%) / 1dpi)",
            "line-height: round((10dppx + 5%) / 1dppx)",
            "color: hsl(calc((10s + 5%) / 1s) 50% 50%)",
            "color: rgb(calc(sin((10s + 5%) / 1s)) 0 0)",
            "line-height: round((10s * ((10px + 20%) / 1px)) / 1s)",
            "line-height: round((10hz * ((10px + 20%) / 1px)) / 1hz)",
            "line-height: round((10dpi * ((10px + 20%) / 1px)) / 1dpi)",
            "line-height: round((10s * 2px + 5% * 3px) / 1px / 1s)",
            "line-height: round((10s / 1% + 5) * 1s / 1s)",
            "line-height: round(10s, 5%)",
            // CSS Values 4 严格要求 `sqrt`/`exp` 入参为 `<number>`，故意拒绝百分比与长度百分比
            "opacity: sqrt(10%)",
            "opacity: exp(10%)",
            "width: sqrt(10px + 20%)",
            "opacity: exp(10px + 20%)",
            // 冲突 `percent_hint` 与非法 `attr()` 空首参
            "width: calc(min(20% / 1px, 10deg / 20%) * 1px)",
            "width: calc(pow(20% / 1px, 20% / 1deg) * 1px)",
            "width: calc(abs(20% * 2px) / 1px)",
            "content: attr(, \"fb\")",
            "content: attr()",
            "content: attr(123, \"fb\")",
            "content: attr(data-a a b, \"fb\")",
            "content: attr(data-a type(<bogus>), \"fb\")",
            "content: attr(data-a, var())",
            "content: attr(data-a, attr())",
            // `clamp()` 拒绝非法 `none` 位置、包裹形式与不兼容量纲
            "width: clamp(10px, none, 20px)",
            "width: clamp(none + 1px, 10px, 20px)",
            "width: clamp((none), 10px, 20px)",
            "width: clamp(calc(none), 10px, 20px)",
            "width: min(none, 10px)",
            "width: max(none, 10px)",
            "width: clamp(none, 10px, 20s)",
            "width: calc(clamp(none, 10px * 10px, 200px * 1px) / 1px)",
            "color: color-mix(in oklab, red calc(clamp(none, (10px + 20%) / 1px, none) * 1%), blue)",
            "width: clamp(none, none)",
            "width: clamp(none, 10px)",
        ] {
            assert!(
                parse_inline_style(bad).is_err(),
                "`{bad}` must be rejected under CSS Values 4"
            );
        }
    }
}
