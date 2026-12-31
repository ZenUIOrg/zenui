//! CSS 记号流安全序列化与标识符 CSSOM 转义。

use zenui_css_ir::lexer::{CssToken, SpannedToken};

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

/// 按 CSS Syntax Level 3 记号序列化规范判断两个相邻词法记号直接拼接时是否必须插入 `/**/` 分隔。
pub fn needs_comment_separator(prev: &CssToken, next: &CssToken) -> bool {
    if matches!(prev, CssToken::Whitespace) || matches!(next, CssToken::Whitespace) {
        return false;
    }
    let right_ident_url_cdc_dash = matches!(
        next,
        CssToken::Ident(_)
            | CssToken::Function(_)
            | CssToken::Url(_)
            | CssToken::BadUrl
            | CssToken::Cdc
            | CssToken::Delim('-')
    );
    let right_numeric = matches!(
        next,
        CssToken::Number { .. } | CssToken::Percentage { .. } | CssToken::Dimension { .. }
    );
    match prev {
        CssToken::Ident(_) => {
            right_ident_url_cdc_dash || right_numeric || matches!(next, CssToken::LeftParen)
        }
        CssToken::AtKeyword(_)
        | CssToken::Hash { .. }
        | CssToken::Dimension { .. }
        | CssToken::Delim('#' | '-') => right_ident_url_cdc_dash || right_numeric,
        CssToken::Number { .. } => {
            matches!(
                next,
                CssToken::Ident(_)
                    | CssToken::Function(_)
                    | CssToken::Url(_)
                    | CssToken::BadUrl
                    | CssToken::Number { .. }
                    | CssToken::Percentage { .. }
                    | CssToken::Dimension { .. }
                    | CssToken::Cdc
                    | CssToken::Delim('%')
            )
        }
        CssToken::Delim('@') => right_ident_url_cdc_dash,
        CssToken::Delim('.' | '+') => right_numeric,
        CssToken::Delim('/') => matches!(next, CssToken::Delim('*')),
        _ => false,
    }
}

/// 保留首尾空白与记号邻接边界的 CSS 记号序列化，供自定义属性值与 `var()` 回退值保真使用。
pub fn render_tokens_raw(tokens: &[SpannedToken]) -> String {
    render_tokens_inner(tokens)
}

fn render_tokens_inner(tokens: &[SpannedToken]) -> String {
    let mut out = String::new();
    let mut prev_prev: Option<&CssToken> = None;
    let mut prev: Option<&CssToken> = None;
    for tok in tokens {
        if matches!(prev, Some(CssToken::Whitespace)) && matches!(tok.token, CssToken::Whitespace) {
            continue;
        }
        if let Some(p) = prev {
            let prevents_cdc = matches!(p, CssToken::Ident(s) if s == "--")
                && matches!(tok.token, CssToken::Delim('>'));
            let prevents_cdo = matches!(prev_prev, Some(CssToken::Delim('<')))
                && matches!(p, CssToken::Delim('!'))
                && matches!(
                    &tok.token,
                    CssToken::Cdc
                        | CssToken::Ident(_)
                        | CssToken::Function(_)
                        if match &tok.token {
                            CssToken::Cdc => true,
                            CssToken::Ident(s) | CssToken::Function(s) => s.starts_with("--"),
                            _ => false,
                        }
                );
            if needs_comment_separator(p, &tok.token) || prevents_cdc || prevents_cdo {
                out.push_str("/**/");
            }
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
            CssToken::Cdo => out.push_str("<!--"),
            CssToken::Cdc => out.push_str("-->"),
            CssToken::BadString => out.push_str("\"\n"),
            CssToken::BadUrl => out.push_str("url(bad url)"),
        }
        prev_prev = prev;
        prev = Some(&tok.token);
    }
    out
}
