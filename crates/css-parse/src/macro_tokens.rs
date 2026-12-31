//! `css!` 过程宏 token 流保留前导空白边界的 CSS 文本重建。

use std::borrow::Cow;
use std::fmt;

use crate::lexer::ParseError;
use crate::syntax::Delimiter;

/// 保留前导源码空白边界的 `css!` 过程宏词法单元。
///
/// Rust 过程宏仅在标点上标记 `Spacing`，标识符与括号组之间的源码空白由调用方比对
/// 相邻 token 的 `Span::end()` / `Span::start()` 写入 `spaced_before`，使
/// [`tokens_to_css`] 能无歧义、无猜测地还原选择器组合符、连续负值与字符串字面量。
pub struct MacroToken {
    /// 与前一兄弟 token 之间是否存在源码空白。
    pub spaced_before: bool,
    /// 词法单元载荷。
    pub kind: MacroTokenKind,
}

impl MacroToken {
    /// 构造标识符 token。
    pub fn ident(name: impl Into<String>, spaced_before: bool) -> Self {
        Self {
            spaced_before,
            kind: MacroTokenKind::Ident(name.into()),
        }
    }

    /// 构造标点 token。
    pub const fn punct(ch: char, spaced_before: bool) -> Self {
        Self {
            spaced_before,
            kind: MacroTokenKind::Punct(ch),
        }
    }

    /// 构造字面量 token（数字、带单位后缀或 Rust 字符串/原始字符串字面量）。
    pub fn literal(raw: impl Into<String>, spaced_before: bool) -> Self {
        Self {
            spaced_before,
            kind: MacroTokenKind::Literal(raw.into()),
        }
    }

    /// 构造括号组 token。
    pub const fn group(delimiter: Delimiter, tokens: Vec<Self>, spaced_before: bool) -> Self {
        Self {
            spaced_before,
            kind: MacroTokenKind::Group { delimiter, tokens },
        }
    }
}

/// [`MacroToken`] 的载荷种类。
pub enum MacroTokenKind {
    /// 标识符或关键字。
    Ident(String),
    /// 标点符号。
    Punct(char),
    /// 字面量（数字、带单位后缀或 Rust 字符串/原始字符串字面量）。
    Literal(String),
    /// 括号组。
    Group {
        /// 括号种类。
        delimiter: Delimiter,
        /// 组内保留空白边界的词法单元。
        tokens: Vec<MacroToken>,
    },
}

impl Drop for MacroTokenKind {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        if let Self::Group { tokens, .. } = self {
            stack.append(tokens);
        }
        while let Some(mut tok) = stack.pop() {
            if let Self::Group { tokens, .. } = &mut tok.kind {
                stack.append(tokens);
            }
        }
    }
}

impl Clone for MacroToken {
    fn clone(&self) -> Self {
        Self {
            spaced_before: self.spaced_before,
            kind: self.kind.clone(),
        }
    }
}

impl Clone for MacroTokenKind {
    fn clone(&self) -> Self {
        enum Frame<'a> {
            Visit {
                spaced_before: bool,
                kind: &'a MacroTokenKind,
            },
            FinishGroup {
                spaced_before: bool,
                delimiter: Delimiter,
                len: usize,
            },
        }
        let mut frames = vec![Frame::Visit {
            spaced_before: false,
            kind: self,
        }];
        let mut out: Vec<MacroToken> = Vec::new();
        while let Some(frame) = frames.pop() {
            match frame {
                Frame::Visit {
                    spaced_before,
                    kind,
                } => match kind {
                    Self::Ident(s) => out.push(MacroToken {
                        spaced_before,
                        kind: Self::Ident(s.clone()),
                    }),
                    Self::Punct(ch) => out.push(MacroToken {
                        spaced_before,
                        kind: Self::Punct(*ch),
                    }),
                    Self::Literal(s) => out.push(MacroToken {
                        spaced_before,
                        kind: Self::Literal(s.clone()),
                    }),
                    Self::Group { delimiter, tokens } => {
                        frames.push(Frame::FinishGroup {
                            spaced_before,
                            delimiter: *delimiter,
                            len: tokens.len(),
                        });
                        for child in tokens.iter().rev() {
                            frames.push(Frame::Visit {
                                spaced_before: child.spaced_before,
                                kind: &child.kind,
                            });
                        }
                    }
                },
                Frame::FinishGroup {
                    spaced_before,
                    delimiter,
                    len,
                } => {
                    let start = out.len().saturating_sub(len);
                    let tokens = out.split_off(start);
                    out.push(MacroToken {
                        spaced_before,
                        kind: Self::Group { delimiter, tokens },
                    });
                }
            }
        }
        out.pop().map_or_else(|| Self::Punct(' '), |tok| tok.kind)
    }
}

impl PartialEq for MacroToken {
    fn eq(&self, other: &Self) -> bool {
        self.spaced_before == other.spaced_before && self.kind == other.kind
    }
}
impl Eq for MacroToken {}

impl PartialEq for MacroTokenKind {
    fn eq(&self, other: &Self) -> bool {
        let mut stack = vec![(self, other)];
        while let Some((a, b)) = stack.pop() {
            match (a, b) {
                (Self::Ident(sa), Self::Ident(sb)) | (Self::Literal(sa), Self::Literal(sb)) => {
                    if sa != sb {
                        return false;
                    }
                }
                (Self::Punct(ca), Self::Punct(cb)) => {
                    if ca != cb {
                        return false;
                    }
                }
                (
                    Self::Group {
                        delimiter: da,
                        tokens: ta,
                    },
                    Self::Group {
                        delimiter: db,
                        tokens: tb,
                    },
                ) => {
                    if da != db || ta.len() != tb.len() {
                        return false;
                    }
                    for (xa, xb) in ta.iter().zip(tb.iter()).rev() {
                        if xa.spaced_before != xb.spaced_before {
                            return false;
                        }
                        stack.push((&xa.kind, &xb.kind));
                    }
                }
                _ => return false,
            }
        }
        true
    }
}
impl Eq for MacroTokenKind {}

impl fmt::Debug for MacroToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "MacroToken {{ spaced_before: {:?}, kind: ",
            self.spaced_before
        )?;
        fmt::Debug::fmt(&self.kind, f)?;
        f.write_str(" }")
    }
}

impl fmt::Debug for MacroTokenKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        enum Op<'a> {
            Kind(&'a MacroTokenKind),
            Text(&'static str),
            Owned(String),
        }
        let mut stack = vec![Op::Kind(self)];
        while let Some(op) = stack.pop() {
            match op {
                Op::Text(s) => f.write_str(s)?,
                Op::Owned(s) => f.write_str(&s)?,
                Op::Kind(kind) => match kind {
                    Self::Ident(s) => write!(f, "Ident({s:?})")?,
                    Self::Punct(ch) => write!(f, "Punct({ch:?})")?,
                    Self::Literal(s) => write!(f, "Literal({s:?})")?,
                    Self::Group { delimiter, tokens } => {
                        write!(f, "Group {{ delimiter: {delimiter:?}, tokens: [")?;
                        stack.push(Op::Text("] }"));
                        for (idx, tok) in tokens.iter().enumerate().rev() {
                            stack.push(Op::Text(" }"));
                            stack.push(Op::Kind(&tok.kind));
                            stack.push(Op::Owned(format!(
                                "MacroToken {{ spaced_before: {:?}, kind: ",
                                tok.spaced_before
                            )));
                            if idx > 0 {
                                stack.push(Op::Text(", "));
                            }
                        }
                    }
                },
            }
        }
        Ok(())
    }
}

const MAX_MACRO_GROUP_DEPTH: usize = 64;

/// 把保留前导空白边界的 [`MacroToken`] 序列还原为 CSS 文本。
///
/// 空白完全由每个 token 的 `spaced_before` 决定（空括号组或纯空白括号组因 `proc_macro::Group`
/// 内部流为空，统一还原为 `{}`/`()`/`[]`）；普通 Rust 字符串字面量按 Rust 转义规则解码后再按
/// CSS 字符串语法重新转义，原始字符串 `r"..."`/`r#"..."#` 保留内部 CSS 反斜杠转义（仅转义引号
/// 与换行），字节串/C 串字面量返回 [`ParseError`]。
///
/// # Errors
///
/// 遇到非法 Rust 字符串转义、字节串/C 串字面量或括号嵌套过深时返回 [`ParseError`]。
pub fn tokens_to_css(tokens: &[MacroToken]) -> Result<String, ParseError> {
    let mut out = String::new();
    write_macro_tokens(tokens, &mut out, 0)?;
    Ok(out)
}

fn write_macro_tokens(
    tokens: &[MacroToken],
    out: &mut String,
    depth: usize,
) -> Result<(), ParseError> {
    if depth > MAX_MACRO_GROUP_DEPTH {
        return Err(ParseError::new(
            "macro token group nesting exceeds maximum depth",
            0,
        ));
    }
    for (idx, token) in tokens.iter().enumerate() {
        if token.spaced_before && (idx > 0 || depth > 0) {
            out.push(' ');
        }
        match &token.kind {
            MacroTokenKind::Ident(ident) => out.push_str(ident),
            MacroTokenKind::Punct(ch) => out.push(*ch),
            MacroTokenKind::Literal(lit) => out.push_str(&normalize_rust_literal(lit)?),
            MacroTokenKind::Group { delimiter, tokens } => {
                let (open, close) = match delimiter {
                    Delimiter::Parenthesis => ('(', ')'),
                    Delimiter::Bracket => ('[', ']'),
                    Delimiter::Brace => ('{', '}'),
                };
                out.push(open);
                write_macro_tokens(tokens, out, depth + 1)?;
                out.push(close);
            }
        }
    }
    Ok(())
}

/// 将 Rust 字面量规范化为 CSS 文本：
/// - 字节串 `b"..."`/`br"..."` 与 C 串 `c"..."`/`cr"..."` 拒绝；
/// - 原始字符串 `r"..."`/`r#"..."#` 保留内部 CSS 反斜杠转义（如 `r"\201C"` -> `"\201C"`），仅转义 `"`、换行与尾部奇反斜杠；
/// - 普通 Rust 字符串 `"..."` 先按 Rust 字符串语法解码转义（如 `"a\nb"`），再按 CSS 字符串语法转义；
/// - 其余数字/带单位字面量（如 `0.25rem`、`8px`）原样透传。
fn normalize_rust_literal(lit: &str) -> Result<Cow<'_, str>, ParseError> {
    if lit.starts_with("b\"")
        || lit.starts_with("br\"")
        || lit.starts_with("br#")
        || lit.starts_with("c\"")
        || lit.starts_with("cr\"")
        || lit.starts_with("cr#")
    {
        return Err(ParseError::new(
            format!("byte/C string literal `{lit}` is not a valid CSS string"),
            0,
        ));
    }

    // 原始 Rust 字符串：`r"..."` / `r#"..."#`
    if let Some(rest) = lit.strip_prefix('r') {
        let hashes = rest.bytes().take_while(|&b| b == b'#').count();
        let after = &rest[hashes..];
        if let Some(body) = after.strip_prefix('"') {
            let suffix = format!("\"{}", "#".repeat(hashes));
            let Some(inner) = body.strip_suffix(&suffix) else {
                return Err(ParseError::new("unterminated raw string literal", 0));
            };
            let mut out = String::with_capacity(inner.len() + 2);
            out.push('"');
            let mut trailing_backslashes = 0usize;
            for ch in inner.chars() {
                match ch {
                    '\\' => {
                        trailing_backslashes += 1;
                        out.push('\\');
                    }
                    '"' => {
                        if trailing_backslashes & 1 == 0 {
                            out.push('\\');
                        }
                        out.push('"');
                        trailing_backslashes = 0;
                    }
                    // 原始字符串内奇数个 `\` 紧接真实换行/回车/换页时，需先补 1 个 `\` 转义字面反斜杠，
                    // 再追加 `\A ` / `\D ` / `\C `（共产生 3 个反斜杠 `\\\A `，CSS 词法器解码为 `\` + 换行）。
                    '\n' => {
                        if trailing_backslashes & 1 == 1 {
                            out.push('\\');
                        }
                        out.push_str("\\A ");
                        trailing_backslashes = 0;
                    }
                    '\r' => {
                        if trailing_backslashes & 1 == 1 {
                            out.push('\\');
                        }
                        out.push_str("\\D ");
                        trailing_backslashes = 0;
                    }
                    '\x0C' => {
                        if trailing_backslashes & 1 == 1 {
                            out.push('\\');
                        }
                        out.push_str("\\C ");
                        trailing_backslashes = 0;
                    }
                    c => {
                        out.push(c);
                        trailing_backslashes = 0;
                    }
                }
            }
            if trailing_backslashes & 1 == 1 {
                out.push('\\');
            }
            out.push('"');
            return Ok(Cow::Owned(out));
        }
    }

    // 普通 Rust 字符串：`"..."`
    if let Some(inner) = lit.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        let decoded = decode_rust_string_body(inner)?;
        let mut out = String::with_capacity(decoded.len() + 2);
        out.push('"');
        for ch in decoded.chars() {
            match ch {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                '\n' => out.push_str("\\A "),
                '\r' => out.push_str("\\D "),
                '\x0C' => out.push_str("\\C "),
                '\0' => out.push_str("\\0 "),
                c => out.push(c),
            }
        }
        out.push('"');
        return Ok(Cow::Owned(out));
    }

    Ok(Cow::Borrowed(lit))
}

fn decode_rust_string_body(inner: &str) -> Result<String, ParseError> {
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        let Some(esc) = chars.next() else {
            return Err(ParseError::new("unterminated escape in string literal", 0));
        };
        match esc {
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            '\\' => out.push('\\'),
            '"' => out.push('"'),
            '\'' => out.push('\''),
            '0' => out.push('\0'),
            '\n' => {
                while matches!(chars.peek(), Some(' ' | '\t' | '\n' | '\r')) {
                    chars.next();
                }
            }
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                while matches!(chars.peek(), Some(' ' | '\t' | '\n' | '\r')) {
                    chars.next();
                }
            }
            'x' => {
                let Some(h1) = chars.next() else {
                    return Err(ParseError::new("incomplete `\\x` escape in string", 0));
                };
                let Some(h2) = chars.next() else {
                    return Err(ParseError::new("incomplete `\\x` escape in string", 0));
                };
                let hex = format!("{h1}{h2}");
                let val = u8::from_str_radix(&hex, 16)
                    .map_err(|_| ParseError::new(format!("invalid `\\x{hex}` escape"), 0))?;
                if val > 0x7f {
                    return Err(ParseError::new(
                        format!("non-ASCII `\\x{hex}` escape in Rust string"),
                        0,
                    ));
                }
                out.push(char::from(val));
            }
            'u' => {
                if chars.next() != Some('{') {
                    return Err(ParseError::new("expected `{` after `\\u` in string", 0));
                }
                let mut hex = String::new();
                let mut closed = false;
                for c in chars.by_ref() {
                    if c == '}' {
                        closed = true;
                        break;
                    }
                    if c != '_' {
                        hex.push(c);
                    }
                }
                if !closed || hex.is_empty() || hex.len() > 6 {
                    return Err(ParseError::new("invalid `\\u{...}` escape in string", 0));
                }
                let cp = u32::from_str_radix(&hex, 16)
                    .map_err(|_| ParseError::new(format!("invalid `\\u{{{hex}}}` escape"), 0))?;
                let decoded = char::from_u32(cp)
                    .ok_or_else(|| ParseError::new("invalid Unicode scalar in `\\u{...}`", 0))?;
                out.push(decoded);
            }
            other => {
                return Err(ParseError::new(
                    format!("unsupported Rust string escape `\\{other}`"),
                    0,
                ));
            }
        }
    }
    Ok(out)
}
