//! CSS 记号流安全序列化与标识符 CSSOM 转义。
//!
//! 供 `at_rule`、`value` 与 `parser` 在 `@supports` 复解析、自定义属性值与 `var()` 回退值
//! 保真序列化时共享，保证记号邻接边界（`/**/`）与换行转义边界不发生词法合并。

use crate::lexer::{CssToken, SpannedToken};

/// 按 CSSOM 规则转义单个 CSS 标识符，供序列化与 `@supports` 复解析安全往返。
pub fn escape_css_ident(ident: &str) -> String {
    let mut out = String::with_capacity(ident.len());
    write_css_ident(&mut out, ident, true);
    out
}

fn write_css_ident(out: &mut String, ident: &str, escape_leading_digit: bool) {
    use std::fmt::Write as _;
    let first_is_dash = ident.starts_with('-');
    if escape_leading_digit && ident == "-" {
        out.push_str("\\-");
        return;
    }
    for (idx, ch) in ident.chars().enumerate() {
        if ch == '\0' {
            out.push('\u{FFFD}');
            continue;
        }
        if matches!(ch, '\x01'..='\x1F' | '\x7F')
            || (escape_leading_digit
                && ch.is_ascii_digit()
                && (idx == 0 || (idx == 1 && first_is_dash)))
        {
            let _ = write!(out, "\\{:x} ", ch as u32);
            continue;
        }
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || !ch.is_ascii() {
            out.push(ch);
        } else {
            out.push('\\');
            out.push(ch);
        }
    }
}

fn needs_comment_separator(prev: &CssToken, next: &CssToken) -> bool {
    let is_ident_like_start = |tok: &CssToken| {
        matches!(
            tok,
            CssToken::Ident(_)
                | CssToken::Function(_)
                | CssToken::Url(_)
                | CssToken::Number { .. }
                | CssToken::Percentage { .. }
                | CssToken::Dimension { .. }
        ) || matches!(tok, CssToken::Delim(c) if *c == '-' || *c == '\\' || c.is_ascii_alphanumeric() || *c == '_' || !c.is_ascii())
    };
    match prev {
        CssToken::Ident(_)
        | CssToken::AtKeyword(_)
        | CssToken::Hash { .. }
        | CssToken::Dimension { .. } => {
            is_ident_like_start(next) || matches!(next, CssToken::LeftParen)
        }
        CssToken::Number { .. } => {
            is_ident_like_start(next) || matches!(next, CssToken::Delim('%' | '.'))
        }
        CssToken::Delim('/') => matches!(next, CssToken::Delim('*')),
        CssToken::Delim('#' | '@') => is_ident_like_start(next),
        CssToken::Delim('-') => is_ident_like_start(next) || matches!(next, CssToken::Delim('.')),
        CssToken::Delim('+') => matches!(
            next,
            CssToken::Number { .. }
                | CssToken::Percentage { .. }
                | CssToken::Dimension { .. }
                | CssToken::Delim('.')
        ),
        CssToken::Delim('.') => matches!(
            next,
            CssToken::Number { .. } | CssToken::Percentage { .. } | CssToken::Dimension { .. }
        ),
        _ => false,
    }
}

fn trim_ws(tokens: &[SpannedToken]) -> &[SpannedToken] {
    let start = tokens
        .iter()
        .position(|t| !matches!(t.token, CssToken::Whitespace))
        .unwrap_or(tokens.len());
    let end = tokens
        .iter()
        .rposition(|t| !matches!(t.token, CssToken::Whitespace))
        .map_or(start, |i| i + 1);
    &tokens[start..end]
}

pub(crate) fn render_tokens(tokens: &[SpannedToken]) -> String {
    render_tokens_inner(trim_ws(tokens))
}

/// 保留首尾空白与记号邻接边界的 CSS 记号序列化，供自定义属性值与 `var()` 回退值保真使用。
pub(crate) fn render_tokens_raw(tokens: &[SpannedToken]) -> String {
    render_tokens_inner(tokens)
}

fn render_tokens_inner(tokens: &[SpannedToken]) -> String {
    let mut out = String::new();
    let mut prev: Option<&CssToken> = None;
    for tok in tokens {
        if matches!(prev, Some(CssToken::Whitespace)) && matches!(tok.token, CssToken::Whitespace) {
            continue;
        }
        if let Some(p) = prev
            && needs_comment_separator(p, &tok.token)
        {
            out.push_str("/**/");
        }
        match &tok.token {
            CssToken::Ident(s) => write_css_ident(&mut out, s, true),
            CssToken::Function(s) => {
                write_css_ident(&mut out, s, true);
                out.push('(');
            }
            CssToken::AtKeyword(s) => {
                out.push('@');
                write_css_ident(&mut out, s, true);
            }
            CssToken::Hash { value, is_id } => {
                out.push('#');
                write_css_ident(&mut out, value, *is_id);
            }
            CssToken::String(s) => {
                out.push('"');
                for ch in s.chars() {
                    match ch {
                        '\\' => out.push_str("\\\\"),
                        '"' => out.push_str("\\\""),
                        '\n' => out.push_str("\\A "),
                        '\r' => out.push_str("\\D "),
                        '\x0C' => out.push_str("\\C "),
                        c => out.push(c),
                    }
                }
                out.push('"');
            }
            CssToken::Url(s) => {
                out.push_str("url(\"");
                for ch in s.chars() {
                    match ch {
                        '\\' => out.push_str("\\\\"),
                        '"' => out.push_str("\\\""),
                        '\n' => out.push_str("\\A "),
                        '\r' => out.push_str("\\D "),
                        '\x0C' => out.push_str("\\C "),
                        c => out.push(c),
                    }
                }
                out.push_str("\")");
            }
            CssToken::Number { raw, .. } => out.push_str(raw),
            CssToken::Percentage { raw, .. } => {
                out.push_str(raw);
                out.push('%');
            }
            CssToken::Dimension { raw, unit, .. } => {
                out.push_str(raw);
                // 防止 `0\65 0` / `1\65 1px` / `1\65 -1` 等维度单位在无指数的 `raw` 后被复解析为科学计数法。
                let u = unit.as_bytes();
                let looks_like_exponent = !raw.contains(['e', 'E'])
                    && matches!(u.first(), Some(b'e' | b'E'))
                    && (u.get(1).is_some_and(u8::is_ascii_digit)
                        || (matches!(u.get(1), Some(b'+' | b'-'))
                            && u.get(2).is_some_and(u8::is_ascii_digit)));
                if looks_like_exponent {
                    out.push_str(if u[0] == b'e' { "\\65 " } else { "\\45 " });
                    write_css_ident(&mut out, &unit[1..], false);
                } else {
                    write_css_ident(&mut out, unit, true);
                }
            }
            CssToken::Delim(c) => out.push(*c),
            CssToken::Colon => out.push(':'),
            CssToken::Semicolon => out.push(';'),
            CssToken::Comma => out.push(','),
            CssToken::Whitespace => {
                // `Delim('\\')` 后紧跟空白来自 CSS 非法换行转义（`\<newline>`），
                // 必须输出 `\n` 保持非法转义边界，避免变成合法空格转义 `\ `。
                if matches!(prev, Some(CssToken::Delim('\\'))) {
                    out.push('\n');
                } else {
                    out.push(' ');
                }
            }
            CssToken::LeftParen => out.push('('),
            CssToken::RightParen => out.push(')'),
            CssToken::LeftBracket => out.push('['),
            CssToken::RightBracket => out.push(']'),
            CssToken::LeftBrace => out.push('{'),
            CssToken::RightBrace => out.push('}'),
        }
        prev = Some(&tok.token);
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::at_rule::{
        ContainerCondition, MediaCondition, parse_container_query, parse_media_query_list,
    };
    use crate::selector::SelectorProfile;

    #[test]
    fn parses_media_and_container_boolean_or_and_rejects_unparenthesized_mixing() {
        let mq_or = parse_media_query_list(
            "(width > 100px) or (height > 200px)",
            SelectorProfile::Restricted,
        )
        .unwrap();
        assert_eq!(mq_or.queries.len(), 1);
        assert_eq!(mq_or.queries[0].features.len(), 2);
        assert!(matches!(
            mq_or.queries[0].condition,
            Some(MediaCondition::Or(ref xs)) if xs.len() == 2
        ));

        let mq_nested = parse_media_query_list(
            "((width > 100px) and (height > 50px)) or (width > 800px)",
            SelectorProfile::FullCascade,
        )
        .unwrap();
        assert!(matches!(
            mq_nested.queries[0].condition,
            Some(MediaCondition::Or(ref xs))
                if matches!(xs.as_slice(), [MediaCondition::And(_), MediaCondition::Feature(_)])
        ));

        let mq_not_or = parse_media_query_list(
            "not ((width > 100px) or (height > 200px))",
            SelectorProfile::FullCascade,
        )
        .unwrap();
        assert!(mq_not_or.queries[0].negated);
        assert!(matches!(
            mq_not_or.queries[0].condition,
            Some(MediaCondition::Not(ref inner)) if matches!(**inner, MediaCondition::Or(_))
        ));

        let mq_screen_paren_or = parse_media_query_list(
            "screen and ((width > 100px) or (height > 200px))",
            SelectorProfile::FullCascade,
        )
        .unwrap();
        assert!(matches!(
            mq_screen_paren_or.queries[0].condition,
            Some(MediaCondition::Or(_))
        ));

        let mq_inner_not = parse_media_query_list(
            "(not (width > 100px)) or (height > 200px)",
            SelectorProfile::FullCascade,
        )
        .unwrap();
        assert!(matches!(
            mq_inner_not.queries[0].condition,
            Some(MediaCondition::Or(ref xs))
                if matches!(xs.as_slice(), [MediaCondition::Not(_), MediaCondition::Feature(_)])
        ));

        for bad_media in [
            "(width > 100px) and (height > 200px) or (width > 800px)",
            "screen and (width > 100px) or (height > 200px)",
            "not (width > 100px) or (height > 200px)",
            "(width > 100px) or",
        ] {
            assert!(
                parse_media_query_list(bad_media, SelectorProfile::FullCascade).is_err(),
                "`@media {bad_media}` must fail to parse"
            );
        }

        let cq_or = parse_container_query(
            "(width > 100px) or (height > 200px)",
            SelectorProfile::Restricted,
        )
        .unwrap();
        assert_eq!(cq_or.features.len(), 2);
        assert!(matches!(
            cq_or.condition,
            Some(ContainerCondition::Or(ref xs)) if xs.len() == 2
        ));

        let cq_named_or = parse_container_query(
            "sidebar (width > 100px) or (height > 200px)",
            SelectorProfile::Restricted,
        )
        .unwrap();
        assert_eq!(cq_named_or.name.as_deref(), Some("sidebar"));
        assert!(matches!(
            cq_named_or.condition,
            Some(ContainerCondition::Or(_))
        ));

        let cq_inner_not = parse_container_query(
            "(not (width > 100px)) or (height > 200px)",
            SelectorProfile::FullCascade,
        )
        .unwrap();
        assert!(matches!(
            cq_inner_not.condition,
            Some(ContainerCondition::Or(ref xs))
                if matches!(xs.as_slice(), [ContainerCondition::Not(_), ContainerCondition::Feature(_)])
        ));

        for bad_container in [
            "(width > 100px) and (height > 200px) or (width > 800px)",
            "not (width > 100px) or (height > 200px)",
            "(width > 100px) or",
        ] {
            assert!(
                parse_container_query(bad_container, SelectorProfile::FullCascade).is_err(),
                "`@container {bad_container}` must fail to parse"
            );
        }
    }
}
