//! 选择器内的微语法辅助解析（`:dir(...)`、`:nth-*(An+B)` 与顶层逗号切分）。

use crate::lexer::{CssToken, ParseError, SpannedToken};
use crate::selector::{AnPlusB, TextDirection};

pub(crate) fn parse_dir(
    tokens: &[SpannedToken],
    offset: usize,
) -> Result<TextDirection, ParseError> {
    let non_ws: Vec<&CssToken> = tokens
        .iter()
        .map(|t| &t.token)
        .filter(|t| !matches!(t, CssToken::Whitespace))
        .collect();
    match non_ws.as_slice() {
        [CssToken::Ident(dir)] if dir.eq_ignore_ascii_case("ltr") => Ok(TextDirection::Ltr),
        [CssToken::Ident(dir)] if dir.eq_ignore_ascii_case("rtl") => Ok(TextDirection::Rtl),
        _ => Err(ParseError::new("`:dir(…)` expects `ltr` or `rtl`", offset)),
    }
}

pub(crate) fn parse_an_plus_b(
    tokens: &[SpannedToken],
    offset: usize,
) -> Result<AnPlusB, ParseError> {
    // 按 CSS Syntax Level 3 `An+B` 词法产生式逐 token 匹配，避免拼接相邻数字/标识符或接受
    // 注释拆开的负号（如 `n-1 2`、`2n-1 2`、`2/*c*/n`、`-/*c*/3`、`-/*c*/n`）。
    let start = tokens
        .iter()
        .position(|t| !matches!(t.token, CssToken::Whitespace))
        .unwrap_or(tokens.len());
    let end = tokens
        .iter()
        .rposition(|t| !matches!(t.token, CssToken::Whitespace))
        .map_or(start, |i| i + 1);
    let slice = &tokens[start..end];
    if slice.is_empty() {
        return Err(ParseError::new("empty `An+B` expression", offset));
    }

    let parse_int_raw = |raw: &str| -> Option<i32> {
        if raw.contains(['.', 'e', 'E']) {
            return None;
        }
        raw.parse::<i32>().ok()
    };
    let parse_signed_int = |tok: &CssToken| -> Option<i32> {
        match tok {
            CssToken::Number {
                raw, is_int: true, ..
            } if raw.starts_with(['+', '-']) => raw.parse::<i32>().ok(),
            _ => None,
        }
    };
    let parse_signless_int = |tok: &CssToken| -> Option<i32> {
        match tok {
            CssToken::Number {
                raw, is_int: true, ..
            } if !raw.starts_with(['+', '-']) => raw.parse::<i32>().ok(),
            _ => None,
        }
    };
    let parse_ndashdigit = |digits: &str| -> Result<i32, ParseError> {
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ParseError::new("invalid `An+B` offset digits", offset));
        }
        digits
            .parse::<i32>()
            .ok()
            .and_then(i32::checked_neg)
            .ok_or_else(|| ParseError::new("`An+B` offset out of range", offset))
    };
    let parse_tail_b = |rest: &[SpannedToken]| -> Result<i32, ParseError> {
        let non_ws: Vec<&CssToken> = rest
            .iter()
            .map(|t| &t.token)
            .filter(|t| !matches!(t, CssToken::Whitespace))
            .collect();
        match non_ws.as_slice() {
            [] => Ok(0),
            [tok] => parse_signed_int(tok)
                .ok_or_else(|| ParseError::new("invalid signed offset in `An+B`", offset)),
            [CssToken::Delim('+'), tok] => parse_signless_int(tok)
                .ok_or_else(|| ParseError::new("expected signless integer after `+`", offset)),
            [CssToken::Delim('-'), tok] => parse_signless_int(tok)
                .and_then(i32::checked_neg)
                .ok_or_else(|| ParseError::new("expected signless integer after `-`", offset)),
            _ => Err(ParseError::new("invalid trailing tokens in `An+B`", offset)),
        }
    };
    let parse_ndash_tail = |rest: &[SpannedToken]| -> Result<i32, ParseError> {
        let non_ws: Vec<&CssToken> = rest
            .iter()
            .map(|t| &t.token)
            .filter(|t| !matches!(t, CssToken::Whitespace))
            .collect();
        match non_ws.as_slice() {
            [tok] => parse_signless_int(tok)
                .and_then(i32::checked_neg)
                .ok_or_else(|| ParseError::new("expected signless integer after `n-`", offset)),
            _ => Err(ParseError::new(
                "expected signless integer after `n-`",
                offset,
            )),
        }
    };

    if slice.len() == 1 {
        match &slice[0].token {
            CssToken::Ident(s) if s.eq_ignore_ascii_case("odd") => {
                return Ok(AnPlusB { a: 2, b: 1 });
            }
            CssToken::Ident(s) if s.eq_ignore_ascii_case("even") => {
                return Ok(AnPlusB { a: 2, b: 0 });
            }
            CssToken::Number {
                raw, is_int: true, ..
            } => {
                let b = raw
                    .parse::<i32>()
                    .map_err(|_| ParseError::new("`An+B` integer out of range", offset))?;
                return Ok(AnPlusB { a: 0, b });
            }
            _ => {}
        }
    }

    match &slice[0].token {
        CssToken::Dimension { raw, unit, .. } => {
            let a = parse_int_raw(raw)
                .ok_or_else(|| ParseError::new("`An+B` coefficient must be an integer", offset))?;
            let u = unit.to_ascii_lowercase();
            let rest = &slice[1..];
            if u == "n" {
                return Ok(AnPlusB {
                    a,
                    b: parse_tail_b(rest)?,
                });
            }
            if u == "n-" {
                return Ok(AnPlusB {
                    a,
                    b: parse_ndash_tail(rest)?,
                });
            }
            if let Some(digits) = u.strip_prefix("n-")
                && rest.is_empty()
            {
                return Ok(AnPlusB {
                    a,
                    b: parse_ndashdigit(digits)?,
                });
            }
            Err(ParseError::new("invalid `An+B` dimension syntax", offset))
        }
        CssToken::Delim('+') => {
            // `+` 后不得隔空白，只允许紧接无前导负号的 `n` / `n-` / `n-<digits>` 标识符。
            let Some(SpannedToken {
                token: CssToken::Ident(s),
                ..
            }) = slice.get(1)
            else {
                return Err(ParseError::new("invalid `+` prefix in `An+B`", offset));
            };
            let lower = s.to_ascii_lowercase();
            let rest = &slice[2..];
            if lower == "n" {
                return Ok(AnPlusB {
                    a: 1,
                    b: parse_tail_b(rest)?,
                });
            }
            if lower == "n-" {
                return Ok(AnPlusB {
                    a: 1,
                    b: parse_ndash_tail(rest)?,
                });
            }
            if let Some(digits) = lower.strip_prefix("n-")
                && rest.is_empty()
            {
                return Ok(AnPlusB {
                    a: 1,
                    b: parse_ndashdigit(digits)?,
                });
            }
            Err(ParseError::new("invalid `+n` syntax in `An+B`", offset))
        }
        CssToken::Ident(s) => {
            let lower = s.to_ascii_lowercase();
            let (a, body) = if let Some(stripped) = lower.strip_prefix('-') {
                (-1, stripped)
            } else {
                (1, lower.as_str())
            };
            let rest = &slice[1..];
            if body == "n" {
                return Ok(AnPlusB {
                    a,
                    b: parse_tail_b(rest)?,
                });
            }
            if body == "n-" {
                return Ok(AnPlusB {
                    a,
                    b: parse_ndash_tail(rest)?,
                });
            }
            if let Some(digits) = body.strip_prefix("n-")
                && rest.is_empty()
            {
                return Ok(AnPlusB {
                    a,
                    b: parse_ndashdigit(digits)?,
                });
            }
            Err(ParseError::new(
                format!("invalid `An+B` expression `{s}`"),
                offset,
            ))
        }
        _ => Err(ParseError::new(
            "invalid `An+B` syntax in `:nth-*()`",
            offset,
        )),
    }
}

pub(crate) fn split_top_level_commas(tokens: &[SpannedToken]) -> Vec<&[SpannedToken]> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut depth = 0usize;
    for (i, tok) in tokens.iter().enumerate() {
        match tok.token {
            CssToken::Function(_)
            | CssToken::LeftParen
            | CssToken::LeftBracket
            | CssToken::LeftBrace => depth += 1,
            CssToken::RightParen | CssToken::RightBracket | CssToken::RightBrace => {
                depth = depth.saturating_sub(1);
            }
            CssToken::Comma if depth == 0 => {
                parts.push(&tokens[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&tokens[start..]);
    parts
}
