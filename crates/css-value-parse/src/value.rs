//! 符号保留的 CSS 值语法解析器。

use crate::lexer::{CssToken, DelimKind, ParseError, SpannedToken, step_delim, tokenize};
pub use zenui_css_ir::value::*;

pub use crate::value_color::{
    ColorChannelSlot, check_color_legacy_comma_nfa, check_color_mix_nfa, check_color_space_nfa,
    check_relative_color_math_fn,
};
pub(crate) use crate::value_subst::{
    parse_attr_depth, parse_var_depth, tokens_contain_var_or_attr,
};
pub use crate::value_subst::{
    strip_trailing_important_tokens, validate_declaration_value_str,
    validate_declaration_value_tokens,
};

/// 解析一条 CSS 声明的值部分（不含末尾 `!important`）。
///
/// # Errors
///
/// 词法非法、括号未闭合、嵌套超限或 `var()` / `oklch()` / `color-mix()` / `calc()` 参数格式错误时
/// 返回 [`ParseError`]。
pub fn parse_value(input: &str) -> Result<CssValue, ParseError> {
    let tokens = tokenize(input)?;
    parse_value_tokens(&tokens)
}

/// 将原始 CSS 值片段规范化为保留记号邻接与空白边界的文本。
///
/// 注释与连续空白会按 CSS 词法折叠，但记号之间是否存在空白（例如 `1px+2px` 与 `1px + 2px`）
/// 以及首尾空白都会被无损保留，供自定义属性与 `var()` 回退值在 resolve 阶段代换复解析。
///
/// # Errors
///
/// 输入词法非法（如未闭合字符串或注释）时返回 [`ParseError`]。
pub fn canonicalize_raw_tokens(input: &str) -> Result<String, ParseError> {
    let tokens = tokenize(input)?;
    Ok(crate::token_fmt::render_tokens_raw(&tokens))
}

/// 直接解析词法单元序列为 [`CssValue`]。
///
/// # Errors
///
/// 同 [`parse_value`]。
pub fn parse_value_tokens(tokens: &[SpannedToken]) -> Result<CssValue, ParseError> {
    parse_value_tokens_depth(tokens, 0)
}

pub(crate) fn parse_value_tokens_depth(
    tokens: &[SpannedToken],
    depth: usize,
) -> Result<CssValue, ParseError> {
    if depth > MAX_VALUE_DEPTH {
        return Err(ParseError::new(
            "CSS value nesting exceeds maximum depth",
            tokens.first().map_or(0, |t| t.span.offset),
        ));
    }
    let trimmed = trim_ws(tokens);
    if trimmed.is_empty() {
        return Ok(CssValue::Empty);
    }
    let comma_groups = split_top_level_commas(trimmed)?;
    if comma_groups.len() > 1 {
        let mut items = Vec::with_capacity(comma_groups.len());
        for group in comma_groups {
            items.push(parse_space_list_depth(group, depth)?);
        }
        return Ok(CssValue::List {
            separator: ListSeparator::Comma,
            items,
        });
    }
    parse_space_list_depth(comma_groups[0], depth)
}

/// 尝试将十六进制字符串（不含 `#`）解码为 sRGB RGBA8。
pub fn parse_hex_color(hex: &str) -> Option<[u8; 4]> {
    let b = hex.as_bytes();
    let nibble = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    let byte = |hi: u8, lo: u8| -> Option<u8> { Some((nibble(hi)? << 4) | nibble(lo)?) };
    match b.len() {
        3 => Some([byte(b[0], b[0])?, byte(b[1], b[1])?, byte(b[2], b[2])?, 255]),
        4 => Some([
            byte(b[0], b[0])?,
            byte(b[1], b[1])?,
            byte(b[2], b[2])?,
            byte(b[3], b[3])?,
        ]),
        6 => Some([byte(b[0], b[1])?, byte(b[2], b[3])?, byte(b[4], b[5])?, 255]),
        8 => Some([
            byte(b[0], b[1])?,
            byte(b[2], b[3])?,
            byte(b[4], b[5])?,
            byte(b[6], b[7])?,
        ]),
        _ => None,
    }
}

pub(crate) fn trim_ws(tokens: &[SpannedToken]) -> &[SpannedToken] {
    crate::lexer::trim_ws_tokens(tokens)
}

pub(crate) fn split_top_level_commas(
    tokens: &[SpannedToken],
) -> Result<Vec<&[SpannedToken]>, ParseError> {
    let mut parts = Vec::new();
    let mut stack = Vec::new();
    let mut start = 0usize;
    for (idx, tok) in tokens.iter().enumerate() {
        if matches!(tok.token, CssToken::Comma) && stack.is_empty() {
            parts.push(trim_ws(&tokens[start..idx]));
            start = idx + 1;
            continue;
        }
        step_delim(&mut stack, &tok.token).map_err(|msg| ParseError::new(msg, tok.span.offset))?;
    }
    if !stack.is_empty() {
        return Err(ParseError::new(
            "unterminated delimiter in CSS value",
            tokens.first().map_or(0, |t| t.span.offset),
        ));
    }
    parts.push(trim_ws(&tokens[start..]));
    Ok(parts)
}

pub(crate) fn parse_space_list_depth(
    tokens: &[SpannedToken],
    depth: usize,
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
        let item = parse_component_depth(tokens, &mut pos, depth)?;
        items.push(item);
    }
    // 识别 `number / number` 比例语法（例如 `aspect-ratio: 16 / 9`）。
    if items.len() == 3
        && let (CssValue::Number(num), CssValue::Delim('/'), CssValue::Number(den)) =
            (&items[0], &items[1], &items[2])
    {
        return Ok(CssValue::Ratio {
            numerator: *num,
            denominator: *den,
        });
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

pub(crate) fn parse_component_depth(
    tokens: &[SpannedToken],
    pos: &mut usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    let tok = &tokens[*pos];
    match &tok.token {
        CssToken::Ident(name) => {
            *pos += 1;
            Ok(classify_ident(name))
        }
        CssToken::String(s) => {
            *pos += 1;
            Ok(CssValue::String(s.clone()))
        }
        CssToken::Url(s) => {
            if depth + 1 > MAX_VALUE_DEPTH {
                return Err(ParseError::new(
                    "CSS value nesting exceeds maximum depth",
                    tok.span.offset,
                ));
            }
            *pos += 1;
            Ok(CssValue::Function {
                name: "url".to_owned(),
                args: vec![CssValue::String(s.clone())],
            })
        }
        CssToken::Number { value, .. } => {
            *pos += 1;
            Ok(CssValue::Number(*value))
        }
        CssToken::Percentage { value, .. } => {
            *pos += 1;
            Ok(CssValue::Percentage(*value))
        }
        CssToken::Dimension { value, unit, .. } => {
            *pos += 1;
            Ok(CssValue::Dimension {
                value: *value,
                unit: Unit::from_css(unit),
            })
        }
        CssToken::Hash { value, .. } => {
            *pos += 1;
            if let Some(rgba) = parse_hex_color(value) {
                Ok(CssValue::Color(CssColor::Hex(rgba)))
            } else {
                Ok(CssValue::Hash(value.clone()))
            }
        }
        CssToken::Function(name) => {
            let fn_offset = tok.span.offset;
            let lower = name.to_ascii_lowercase();
            *pos += 1;
            let inner = take_paren_slice(tokens, pos, fn_offset)?;
            parse_function_depth(&lower, inner, fn_offset, depth + 1)
        }
        CssToken::Delim(ch) => {
            *pos += 1;
            Ok(CssValue::Delim(*ch))
        }
        CssToken::LeftParen => {
            let offset = tok.span.offset;
            *pos += 1;
            let inner = take_paren_slice(tokens, pos, offset)?;
            Ok(CssValue::ParenBlock(Box::new(parse_value_tokens_depth(
                inner,
                depth + 1,
            )?)))
        }
        CssToken::LeftBracket => {
            let offset = tok.span.offset;
            *pos += 1;
            let inner = take_bracket_slice(tokens, pos, offset)?;
            Ok(CssValue::BracketBlock(Box::new(parse_value_tokens_depth(
                inner,
                depth + 1,
            )?)))
        }
        other => Err(ParseError::new(
            format!("unexpected token `{other:?}` in CSS value"),
            tok.span.offset,
        )),
    }
}

fn classify_ident(name: &str) -> CssValue {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "initial" => CssValue::Wide(CssWideKeyword::Initial),
        "inherit" => CssValue::Wide(CssWideKeyword::Inherit),
        "unset" => CssValue::Wide(CssWideKeyword::Unset),
        "revert" => CssValue::Wide(CssWideKeyword::Revert),
        "revert-layer" => CssValue::Wide(CssWideKeyword::RevertLayer),
        "currentcolor" => {
            let raw = (name != "currentcolor").then(|| Box::from(name));
            CssValue::Color(CssColor::CurrentColor(raw))
        }
        "-webkit-link" => {
            let raw = (name != "-webkit-link").then(|| Box::from(name));
            CssValue::Color(CssColor::WebkitLink { active: false, raw })
        }
        "-webkit-activelink" => {
            let raw = (name != "-webkit-activelink").then(|| Box::from(name));
            CssValue::Color(CssColor::WebkitLink { active: true, raw })
        }
        _ => {
            if let Some(color) = SystemColor::from_css(&lower) {
                let raw = (name != color.canonical_lower()).then(|| Box::from(name));
                CssValue::Color(CssColor::System { color, raw })
            } else if let Some((canonical, rgba)) = lookup_named_color(&lower) {
                let raw = (name != canonical).then(|| Box::from(name));
                CssValue::Color(CssColor::Named {
                    name: canonical,
                    rgba,
                    raw,
                })
            } else {
                CssValue::Ident(name.to_owned())
            }
        }
    }
}

pub(crate) fn take_paren_slice<'a>(
    tokens: &'a [SpannedToken],
    pos: &mut usize,
    open_offset: usize,
) -> Result<&'a [SpannedToken], ParseError> {
    let start = *pos;
    let mut stack = vec![DelimKind::Paren];
    while *pos < tokens.len() {
        step_delim(&mut stack, &tokens[*pos].token)
            .map_err(|msg| ParseError::new(msg, tokens[*pos].span.offset))?;
        if stack.is_empty() {
            let slice = &tokens[start..*pos];
            *pos += 1;
            return Ok(slice);
        }
        *pos += 1;
    }
    Err(ParseError::new(
        "unterminated `(` in CSS value",
        open_offset,
    ))
}

fn take_bracket_slice<'a>(
    tokens: &'a [SpannedToken],
    pos: &mut usize,
    open_offset: usize,
) -> Result<&'a [SpannedToken], ParseError> {
    let start = *pos;
    let mut stack = vec![DelimKind::Bracket];
    while *pos < tokens.len() {
        step_delim(&mut stack, &tokens[*pos].token)
            .map_err(|msg| ParseError::new(msg, tokens[*pos].span.offset))?;
        if stack.is_empty() {
            let slice = &tokens[start..*pos];
            *pos += 1;
            return Ok(slice);
        }
        *pos += 1;
    }
    Err(ParseError::new(
        "unterminated `[` in CSS value",
        open_offset,
    ))
}

fn parse_function_depth(
    lower: &str,
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    if depth > MAX_VALUE_DEPTH {
        return Err(ParseError::new(
            "CSS value nesting exceeds maximum depth",
            offset,
        ));
    }
    if let Some(math_res) =
        crate::value_calc::parse_math_function_depth(lower, inner, offset, depth)
    {
        return math_res.map(CssValue::Calc);
    }
    match lower {
        "url" => parse_url_function(inner, offset),
        "var" => parse_var_depth(inner, offset, depth),
        "attr" => parse_attr_depth(inner, offset, depth),
        "rgb" | "rgba" => crate::value_color::parse_rgb_or_var(lower, inner, offset, depth),
        "hsl" | "hsla" => crate::value_color::parse_hsl_or_var(lower, inner, offset, depth),
        "oklch" => crate::value_color::parse_oklch_or_var(inner, offset, depth),
        "hwb" | "lab" | "lch" | "oklab" | "color" => {
            crate::value_color::parse_other_color_fn(lower, inner, offset, depth)
        }
        "color-mix" => crate::value_color::parse_color_mix_or_var(inner, offset, depth),
        "calc-size" => {
            if tokens_contain_var_or_attr(inner) {
                parse_generic_function_args(lower, inner, offset, depth)
            } else {
                crate::value_calc::parse_calc_size_depth(inner, offset, depth)
            }
        }
        _ => parse_generic_function_args(lower, inner, offset, depth),
    }
}

pub(crate) fn parse_generic_function_args(
    name: &str,
    inner: &[SpannedToken],
    offset: usize,
    depth: usize,
) -> Result<CssValue, ParseError> {
    let parts = split_top_level_commas(inner)?;
    if parts.len() == 1 && trim_ws(parts[0]).is_empty() {
        return Ok(CssValue::Function {
            name: name.to_owned(),
            args: Vec::new(),
        });
    }
    let mut args = Vec::with_capacity(parts.len());
    for part in &parts {
        if trim_ws(part).is_empty() {
            return Err(ParseError::new(
                format!("empty comma-separated argument in `{name}()`"),
                offset,
            ));
        }
        args.push(parse_space_list_depth(part, depth)?);
    }
    Ok(CssValue::Function {
        name: name.to_owned(),
        args,
    })
}

/// 解析加引号的 `url("...")`（未加引号的 `url(...)` 已由词法器产出为 `CssToken::Url`）。
fn parse_url_function(inner: &[SpannedToken], offset: usize) -> Result<CssValue, ParseError> {
    let trimmed = trim_ws(inner);
    if trimmed.is_empty() {
        return Err(ParseError::new("empty `url()` argument", offset));
    }
    if let [
        SpannedToken {
            token: CssToken::String(s),
            ..
        },
    ] = trimmed
    {
        return Ok(CssValue::Function {
            name: "url".to_owned(),
            args: vec![CssValue::String(s.clone())],
        });
    }
    Err(ParseError::new(
        "invalid `url()` argument (expected a single quoted string)",
        trimmed[0].span.offset,
    ))
}

#[cfg(test)]
#[path = "value_tests.rs"]
mod tests;
