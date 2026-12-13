//! CSS 替换函数（`var()` 与 CSS Values 5 `attr()`）的统一记号流校验与解析。
//!
//! 本模块作为 `<declaration-value>` 中 `var()` 与 `attr()` 语法校验的唯一真相源：
//! - 校验括号/方括号/花括号平衡、最大嵌套深度、顶层禁用 `;`/`!`；
//! - 递归校验任意位置（含未求值回退分支）的 `var(...)` 与 `attr(...)` 语法；
//! - `attr()` 仅在第一个顶层逗号处切分属性头与任意 `<declaration-value>?` 回退实参。

use crate::lexer::{CssToken, DelimKind, ParseError, SpannedToken, tokenize};
use crate::value::{
    CssValue, MAX_VALUE_DEPTH, parse_space_list_depth, parse_value_tokens_depth, take_paren_slice,
    trim_ws,
};

fn push_delim_bounded(
    stack: &mut Vec<(DelimKind, usize)>,
    tok: &SpannedToken,
    base_depth: usize,
) -> Result<bool, ParseError> {
    let open = match tok.token {
        CssToken::LeftParen | CssToken::Function(_) => Some(DelimKind::Paren),
        CssToken::LeftBracket => Some(DelimKind::Bracket),
        CssToken::LeftBrace => Some(DelimKind::Brace),
        _ => None,
    };
    if let Some(kind) = open {
        if base_depth + stack.len() >= MAX_VALUE_DEPTH {
            return Err(ParseError::new(
                "CSS declaration value nesting exceeds maximum depth",
                tok.span.offset,
            ));
        }
        stack.push((kind, tok.span.offset));
        return Ok(true);
    }
    let close = match tok.token {
        CssToken::RightParen => Some((DelimKind::Paren, ')')),
        CssToken::RightBracket => Some((DelimKind::Bracket, ']')),
        CssToken::RightBrace => Some((DelimKind::Brace, '}')),
        _ => None,
    };
    if let Some((expected, ch)) = close {
        if stack.pop().map(|(k, _)| k) != Some(expected) {
            return Err(ParseError::new(
                format!("unexpected `{ch}` in CSS declaration value"),
                tok.span.offset,
            ));
        }
        return Ok(true);
    }
    Ok(false)
}

fn is_valid_attr_type_syntax(tokens: &[SpannedToken]) -> bool {
    let trimmed = trim_ws(tokens);
    if trimmed.is_empty() {
        return false;
    }
    if matches!(
        trimmed,
        [SpannedToken {
            token: CssToken::Delim('*'),
            ..
        }]
    ) {
        return true;
    }
    for branch in trimmed.split(|t| matches!(t.token, CssToken::Delim('|'))) {
        let b = trim_ws(branch);
        if b.is_empty() {
            return false;
        }
        let ok = match b {
            [
                SpannedToken {
                    token: CssToken::Delim('<'),
                    ..
                },
                SpannedToken {
                    token: CssToken::Ident(ty),
                    ..
                },
                SpannedToken {
                    token: CssToken::Delim('>'),
                    ..
                },
            ] => is_known_attr_syntax_type(ty, false),
            [
                SpannedToken {
                    token: CssToken::Delim('<'),
                    ..
                },
                SpannedToken {
                    token: CssToken::Ident(ty),
                    ..
                },
                SpannedToken {
                    token: CssToken::Delim('>'),
                    ..
                },
                SpannedToken {
                    token: CssToken::Delim('+' | '#'),
                    ..
                },
            ] => is_known_attr_syntax_type(ty, true),
            [
                SpannedToken {
                    token: CssToken::Ident(kw),
                    ..
                },
            ]
            | [
                SpannedToken {
                    token: CssToken::Ident(kw),
                    ..
                },
                SpannedToken {
                    token: CssToken::Delim('+' | '#'),
                    ..
                },
            ] => !matches!(
                kw.to_ascii_lowercase().as_str(),
                "initial" | "inherit" | "unset" | "revert" | "revert-layer" | "default"
            ),
            _ => false,
        };
        if !ok {
            return false;
        }
    }
    true
}

fn is_known_attr_syntax_type(ty: &str, has_multiplier: bool) -> bool {
    // CSS Properties & Values Level 1 `<syntax>` 数据类型名区分大小写，仅接受小写规范名；
    // CSS Values Level 5 出于安全边界禁止在 `attr(... type(...))` 中使用 `<url>`。
    if ty == "transform-list" {
        return !has_multiplier;
    }
    matches!(
        ty,
        "length"
            | "number"
            | "percentage"
            | "length-percentage"
            | "color"
            | "image"
            | "integer"
            | "angle"
            | "time"
            | "resolution"
            | "transform-function"
            | "custom-ident"
            | "string"
    )
}

fn find_first_top_level_comma(
    inner: &[SpannedToken],
    base_depth: usize,
) -> Result<Option<usize>, ParseError> {
    let mut stack: Vec<(DelimKind, usize)> = Vec::new();
    for (idx, tok) in inner.iter().enumerate() {
        if stack.is_empty() && matches!(tok.token, CssToken::Comma) {
            return Ok(Some(idx));
        }
        push_delim_bounded(&mut stack, tok, base_depth)?;
    }
    if let Some((_, open_offset)) = stack.last() {
        return Err(ParseError::new(
            "unterminated delimiter in `attr()`",
            *open_offset,
        ));
    }
    Ok(None)
}

fn validate_attr_inner_tokens(
    inner: &[SpannedToken],
    offset: usize,
    next_depth: usize,
    allow_subst: bool,
) -> Result<(&[SpannedToken], Option<&[SpannedToken]>), ParseError> {
    if !allow_subst {
        return Err(ParseError::new(
            "`attr()` is not allowed in `@property` `initial-value`",
            offset,
        ));
    }
    if next_depth > MAX_VALUE_DEPTH {
        return Err(ParseError::new(
            "CSS declaration value nesting exceeds maximum depth",
            offset,
        ));
    }
    let comma_idx = find_first_top_level_comma(inner, next_depth)?;
    let (header_raw, fallback) = match comma_idx {
        Some(idx) => (&inner[..idx], Some(&inner[idx + 1..])),
        None => (inner, None),
    };
    let header = trim_ws(header_raw);
    let Some(SpannedToken {
        token: CssToken::Ident(_),
        ..
    }) = header.first()
    else {
        return Err(ParseError::new(
            "`attr()` expects an attribute name",
            header.first().map_or(offset, |t| t.span.offset),
        ));
    };
    let mut pos = 1usize;
    while matches!(
        header.get(pos),
        Some(SpannedToken {
            token: CssToken::Whitespace,
            ..
        })
    ) {
        pos += 1;
    }
    if let Some(tok) = header.get(pos) {
        match &tok.token {
            CssToken::Ident(_) | CssToken::Delim('%') => {
                pos += 1;
            }
            CssToken::Function(name) if name.eq_ignore_ascii_case("type") => {
                let open = tok.span.offset;
                pos += 1;
                let type_inner = take_paren_slice(header, &mut pos, open)?;
                if !is_valid_attr_type_syntax(type_inner) {
                    return Err(ParseError::new(
                        "invalid `type(...)` syntax in `attr()`",
                        open,
                    ));
                }
            }
            _ => {
                return Err(ParseError::new(
                    "invalid type specifier in `attr()`",
                    tok.span.offset,
                ));
            }
        }
        while matches!(
            header.get(pos),
            Some(SpannedToken {
                token: CssToken::Whitespace,
                ..
            })
        ) {
            pos += 1;
        }
        if let Some(extra) = header.get(pos) {
            return Err(ParseError::new(
                "unexpected token in `attr()` type specifier",
                extra.span.offset,
            ));
        }
    }
    if let Some(fb_tokens) = fallback {
        validate_declaration_value_tokens(fb_tokens, next_depth, allow_subst)?;
    }
    Ok((header, fallback))
}

/// 判断解析错误是否属于可按单条声明丢弃的畸形 `var()` / `attr()` 替换语法错误
///（与嵌套深度超限、未闭合分隔符、顶层 `!` 等硬结构错误区分）。
pub(crate) fn is_recoverable_subst_error(err: &ParseError) -> bool {
    let msg = err.message();
    msg.starts_with("`var()` expects")
        || msg.starts_with("invalid custom property name `")
        || msg.starts_with("expected `,` or `)` after custom property name in `var()`")
        || msg.starts_with("`attr()` expects")
        || msg.starts_with("invalid type specifier in `attr()`")
        || msg.starts_with("unexpected token in `attr()` type specifier")
        || msg.starts_with("invalid `type(...)` syntax in `attr()`")
        || msg.starts_with("disallowed `")
}

/// 检查记号切片中是否存在真实 `var(` 或 `attr(` 替换函数记号。
pub(crate) fn tokens_contain_var_or_attr(tokens: &[SpannedToken]) -> bool {
    tokens.iter().any(|t| {
        matches!(
            &t.token,
            CssToken::Function(f)
                if f.eq_ignore_ascii_case("var") || f.eq_ignore_ascii_case("attr")
        )
    })
}

/// 校验任意 `<declaration-value>` 记号流（用于自定义属性、`var()`/`attr()` 回退值、
/// `@supports` 与 `@property initial-value`）：要求 `()`/`[]`/`{}` 严格平衡且不超过最大深度、
/// 顶层不含 `;` 或 `!`，并且内部任意嵌套（含未求值回退分支）的 `var(...)` 与 `attr(...)` 均符合语法。
pub(crate) fn validate_declaration_value_tokens(
    tokens: &[SpannedToken],
    initial_depth: usize,
    allow_subst: bool,
) -> Result<(), ParseError> {
    let mut stack: Vec<(DelimKind, usize)> = Vec::new();
    let mut idx = 0usize;
    while idx < tokens.len() {
        let tok = &tokens[idx];
        if let CssToken::Function(name) = &tok.token
            && (name.eq_ignore_ascii_case("var") || name.eq_ignore_ascii_case("attr"))
        {
            let is_var = name.eq_ignore_ascii_case("var");
            if !allow_subst {
                return Err(ParseError::new(
                    if is_var {
                        "`var()` is not allowed in `@property` `initial-value`"
                    } else {
                        "`attr()` is not allowed in `@property` `initial-value`"
                    },
                    tok.span.offset,
                ));
            }
            let next_depth = initial_depth + stack.len() + 1;
            if next_depth > MAX_VALUE_DEPTH {
                return Err(ParseError::new(
                    "CSS declaration value nesting exceeds maximum depth",
                    tok.span.offset,
                ));
            }
            let mut inner_stack = vec![(DelimKind::Paren, tok.span.offset)];
            let mut scan = idx + 1;
            while scan < tokens.len() && !inner_stack.is_empty() {
                push_delim_bounded(&mut inner_stack, &tokens[scan], initial_depth + stack.len())?;
                scan += 1;
            }
            if let Some((_, open_offset)) = inner_stack.last() {
                return Err(ParseError::new(
                    if is_var {
                        "unterminated `var(`"
                    } else {
                        "unterminated `attr(`"
                    },
                    *open_offset,
                ));
            }
            let inner = &tokens[idx + 1..scan - 1];
            if is_var {
                let Some(name_idx) = inner
                    .iter()
                    .position(|t| !matches!(t.token, CssToken::Whitespace))
                else {
                    return Err(ParseError::new(
                        "`var()` expects a custom property name",
                        tok.span.offset,
                    ));
                };
                let SpannedToken {
                    token: CssToken::Ident(var_name),
                    span: var_span,
                } = &inner[name_idx]
                else {
                    return Err(ParseError::new(
                        "`var()` expects a custom property name",
                        inner[name_idx].span.offset,
                    ));
                };
                if !var_name.starts_with("--") || var_name.len() < 3 {
                    return Err(ParseError::new(
                        format!("invalid custom property name `{var_name}` in `var()`"),
                        var_span.offset,
                    ));
                }
                let after_name = &inner[name_idx + 1..];
                if let Some(rel_comma) = after_name
                    .iter()
                    .position(|t| !matches!(t.token, CssToken::Whitespace))
                {
                    if !matches!(after_name[rel_comma].token, CssToken::Comma) {
                        return Err(ParseError::new(
                            "expected `,` or `)` after custom property name in `var()`",
                            after_name[rel_comma].span.offset,
                        ));
                    }
                    validate_declaration_value_tokens(
                        &after_name[rel_comma + 1..],
                        next_depth,
                        allow_subst,
                    )?;
                }
            } else {
                let _ =
                    validate_attr_inner_tokens(inner, tok.span.offset, next_depth, allow_subst)?;
            }
            idx = scan;
            continue;
        }
        if !push_delim_bounded(&mut stack, tok, initial_depth)? {
            match tok.token {
                CssToken::BadString => {
                    return Err(ParseError::new(
                        "invalid CSS string token in declaration value",
                        tok.span.offset,
                    ));
                }
                CssToken::BadUrl => {
                    return Err(ParseError::new(
                        "invalid CSS `url()` token in declaration value",
                        tok.span.offset,
                    ));
                }
                CssToken::Semicolon if stack.is_empty() => {
                    return Err(ParseError::new(
                        if initial_depth > 0 {
                            "disallowed `;` inside substitution fallback"
                        } else {
                            "unexpected top-level `;` in CSS declaration value"
                        },
                        tok.span.offset,
                    ));
                }
                CssToken::Delim('!') if stack.is_empty() => {
                    return Err(ParseError::new(
                        if initial_depth > 0 {
                            "disallowed `!` inside substitution fallback"
                        } else {
                            "unexpected top-level `!` in CSS declaration value"
                        },
                        tok.span.offset,
                    ));
                }
                _ => {}
            }
        }
        idx += 1;
    }
    if let Some((_, open_offset)) = stack.last() {
        return Err(ParseError::new(
            "unterminated delimiter in CSS declaration value",
            *open_offset,
        ));
    }
    Ok(())
}

/// 按 CSS Syntax 3 剥离记号切片尾部至多一个 `!important`（允许 `!` 与 `important` 之间存在空白或注释）。
pub(crate) fn strip_trailing_important_tokens(tokens: &[SpannedToken]) -> &[SpannedToken] {
    let mut value_tokens = trim_ws(tokens);
    if value_tokens.len() >= 2 {
        let len = value_tokens.len();
        if let CssToken::Ident(kw) = &value_tokens[len - 1].token
            && kw.eq_ignore_ascii_case("important")
        {
            let mut bang_idx = len - 2;
            while bang_idx > 0 && matches!(value_tokens[bang_idx].token, CssToken::Whitespace) {
                bang_idx -= 1;
            }
            if matches!(value_tokens[bang_idx].token, CssToken::Delim('!')) {
                value_tokens = trim_ws(&value_tokens[..bang_idx]);
            }
        }
    }
    value_tokens
}

/// 校验原始 CSS `<declaration-value>` 文本（供 `@supports`、自定义属性与 `ThemeVars` 统一复用）。
///
/// 当 `allow_trailing_important` 为 `true` 时，按 CSS Syntax 3 剥离尾部 `!important` 后再检验。
///
/// # Errors
///
/// 词法非法、括号不匹配、嵌套超限、顶层出现 `;`/`!` 或包含畸形 `var()`/`attr()` 时返回 [`ParseError`]。
pub fn validate_declaration_value_str(
    raw: &str,
    allow_trailing_important: bool,
    allow_subst: bool,
) -> Result<(), ParseError> {
    let tokens = tokenize(raw)?;
    let value_tokens = if allow_trailing_important {
        strip_trailing_important_tokens(&tokens)
    } else {
        trim_ws(&tokens)
    };
    validate_declaration_value_tokens(value_tokens, 0, allow_subst)
}

pub(crate) fn parse_attr_depth(
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    let (header, fallback) = validate_attr_inner_tokens(inner, offset, depth + 1, true)?;
    let header_val = match parse_space_list_depth(header, depth) {
        Ok(v) => v,
        Err(_) => CssValue::RawTokens(crate::at_rule::render_tokens_raw(header)),
    };
    let mut args = vec![header_val];
    if let Some(fb_tokens) = fallback {
        if trim_ws(fb_tokens).is_empty() {
            args.push(CssValue::Empty);
        } else {
            let fb_val = match parse_value_tokens_depth(fb_tokens, depth + 1) {
                Ok(v) => v,
                Err(_) => CssValue::RawTokens(crate::at_rule::render_tokens_raw(fb_tokens)),
            };
            args.push(fb_val);
        }
    }
    Ok(CssValue::Function {
        name: "attr".to_owned(),
        args,
    })
}

pub(crate) fn parse_var_depth(
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    let Some(name_idx) = inner
        .iter()
        .position(|t| !matches!(t.token, CssToken::Whitespace))
    else {
        return Err(ParseError::new(
            "`var()` expects a custom property name",
            offset,
        ));
    };
    let SpannedToken {
        token: CssToken::Ident(name),
        span,
    } = &inner[name_idx]
    else {
        return Err(ParseError::new(
            "`var()` expects a custom property name",
            inner[name_idx].span.offset,
        ));
    };
    if !name.starts_with("--") || name.len() < 3 {
        return Err(ParseError::new(
            format!("invalid custom property name `{name}` in `var()`"),
            span.offset,
        ));
    }
    let after_name = &inner[name_idx + 1..];
    let Some(rel_comma) = after_name
        .iter()
        .position(|t| !matches!(t.token, CssToken::Whitespace))
    else {
        return Ok(CssValue::Var {
            name: name.clone(),
            fallback: None,
            fallback_raw: None,
        });
    };
    if !matches!(after_name[rel_comma].token, CssToken::Comma) {
        return Err(ParseError::new(
            "expected `,` or `)` after custom property name in `var()`",
            after_name[rel_comma].span.offset,
        ));
    }
    let fb_tokens = &after_name[rel_comma + 1..];
    // `var()` 回退值在 CSS Custom Properties 中是任意 `<declaration-value>?`：
    // 先校验无顶层 `;`/`!`、分组平衡且内部嵌套 `var()`/`attr()` 同样合法，再优先结构化解析，无法归类为常规值 AST 时保留为 `RawTokens`。
    validate_declaration_value_tokens(fb_tokens, depth + 1, true)?;
    let fallback_raw = crate::at_rule::render_tokens_raw(fb_tokens);
    let fallback = match parse_value_tokens_depth(fb_tokens, depth + 1) {
        Ok(v) => v,
        Err(_) => CssValue::RawTokens(fallback_raw.clone()),
    };
    Ok(CssValue::Var {
        name: name.clone(),
        fallback: Some(Box::new(fallback)),
        fallback_raw: Some(fallback_raw),
    })
}
