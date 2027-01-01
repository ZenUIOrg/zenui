//! CSS Color 5 相对颜色语法中含通道关键字的数学函数表达式解析与量纲校验。
//!
//! 仅在相对颜色函数（`from <origin>` 或首项为 `var()`）的通道槽位内允许通道关键字
//! （`r`/`g`/`b`/`h`/`s`/`l`/`w`/`c`/`a`/`x`/`y`/`z`/`alpha`）以 `<number>` 身份参与
//! `calc()`/`min()`/`max()`/`clamp()` 等 CSS Values 4 数学表达式，普通属性与非相对色
//! 中的 `calc()` 保持严格拒绝未定义标识符。

use crate::lexer::{CssToken, ParseError, SpannedToken};
use crate::value::{
    CssValue, ListSeparator, MAX_VALUE_DEPTH, parse_component_depth, split_top_level_commas,
    take_paren_slice, trim_ws,
};
use zenui_css_ir::value::is_css_math_fn_name;
use zenui_css_ir::value_calc_type::infer_calc_dim_type;

pub(crate) fn starts_with_var_call(tokens: &[SpannedToken]) -> bool {
    tokens
        .iter()
        .map(|t| &t.token)
        .find(|t| !matches!(t, CssToken::Whitespace))
        .is_some_and(|t| matches!(t, CssToken::Function(f) if f.eq_ignore_ascii_case("var")))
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
