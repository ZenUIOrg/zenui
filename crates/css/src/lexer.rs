//! CSS 文本词法分析与 `css!` 过程宏 token 流重建。
//!
//! 本模块把原始 CSS 文本（`style="…"` 或样式表正文）切成结构化词法单元，同时
//! 提供把保留前导源码空白边界的 [`MacroToken`] 序列还原成 CSS 文本的 [`tokens_to_css`]
//! 入口，保证 `css!` 宏、inline `style` 文本与样式表共用同一个解析器，且无需依靠
//! 启发式猜测来区分复合选择器（`.a.b`、`.card:hover`、`button.primary`）与后代选择器
//! （`.a .b`、`.card :hover`、`button .primary`）。

use std::borrow::Cow;
use std::fmt;

pub use crate::at_rule_tokens::needs_comment_separator as needs_token_comment_separator;
use crate::syntax::Delimiter;

/// 源文本中的字节位置区间。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Span {
    /// 起始字节偏移。
    pub offset: usize,
    /// 字节长度。
    pub len: usize,
}

impl Span {
    /// 构造一个位置区间。
    pub const fn new(offset: usize, len: usize) -> Self {
        Self { offset, len }
    }
}

/// CSS 解析错误。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    message: String,
    offset: usize,
    suggestion: Option<String>,
}

impl ParseError {
    /// 构造一条解析错误。
    pub fn new(message: impl Into<String>, offset: usize) -> Self {
        Self {
            message: message.into(),
            offset,
            suggestion: None,
        }
    }

    /// 附带替代写法建议。
    #[must_use]
    pub fn with_suggestion(mut self, suggestion: impl Into<String>) -> Self {
        self.suggestion = Some(suggestion.into());
        self
    }

    /// 面向调用方的诊断文本。
    pub fn message(&self) -> &str {
        &self.message
    }

    /// 错误在输入中的字节偏移。
    pub const fn offset(&self) -> usize {
        self.offset
    }

    /// 可选的替代写法建议。
    pub fn suggestion(&self) -> Option<&str> {
        self.suggestion.as_deref()
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)?;
        if let Some(suggestion) = &self.suggestion {
            write!(f, " (hint: {suggestion})")?;
        }
        Ok(())
    }
}

impl std::error::Error for ParseError {}

/// CSS 词法单元。
#[derive(Clone, Debug, PartialEq)]
pub enum CssToken {
    /// 标识符，例如 `color`、`--brand`、`hover:p-4`（已完成反转义）。
    Ident(String),
    /// 函数头，例如 `oklch(`（不含左括号本身）。
    Function(String),
    /// `@` 规则关键字，例如 `@media` 中的 `media`。
    AtKeyword(String),
    /// `#` 哈希单元；`is_id` 表示语法上可作为 ID 选择器。
    Hash {
        /// 去掉 `#` 并完成反转义的文本。
        value: String,
        /// 是否满足 CSS ID 标识符规则。
        is_id: bool,
    },
    /// 引号字符串（已去掉外层引号并完成反转义）。
    String(String),
    /// 未加引号的 `url(...)` 词法单元（按 CSS Syntax Level 3 保留内部字面 `/*`、`;` 等字符，不剥离注释）。
    Url(String),
    /// 无单位数值。
    Number {
        /// 原始拼写。
        raw: String,
        /// 解析后的数值。
        value: f64,
        /// 是否不含小数点与指数。
        is_int: bool,
    },
    /// 百分比数值（如 `50%`）。
    Percentage {
        /// 数值部分原始拼写。
        raw: String,
        /// 解析后的数值（`50%` 存 `50.0`）。
        value: f64,
    },
    /// 带单位数值（如 `16px`、`0.25rem`）。
    Dimension {
        /// 数值部分原始拼写。
        raw: String,
        /// 解析后的数值。
        value: f64,
        /// 单位名（已反转义）。
        unit: String,
    },
    /// 单个标点字符。
    Delim(char),
    /// `:`
    Colon,
    /// `;`
    Semicolon,
    /// `,`
    Comma,
    /// 空白分隔。
    Whitespace,
    /// `(`
    LeftParen,
    /// `)`
    RightParen,
    /// `[`
    LeftBracket,
    /// `]`
    RightBracket,
    /// `{`
    LeftBrace,
    /// `}`
    RightBrace,
    /// 非法引号字符串（如未转义换行终止的字符串，供 `FullCascade` 单条声明/规则容错）。
    BadString,
    /// 非法未引号 `url(...)`（如含未转义空白、引号或左括号，供 `FullCascade` 单条声明/规则容错）。
    BadUrl,
    /// HTML 注释开始标记 `<!--`（CSS Syntax Level 3 CDO，仅在 `FullCascade` 顶层规则列表跳过）。
    Cdo,
    /// HTML 注释结束标记 `-->`（CSS Syntax Level 3 CDC，仅在 `FullCascade` 顶层规则列表跳过）。
    Cdc,
}

/// 带位置区间的 CSS 词法单元。
#[derive(Clone, Debug, PartialEq)]
pub struct SpannedToken {
    /// 词法单元。
    pub token: CssToken,
    /// 字节区间。
    pub span: Span,
}

/// 把 CSS 文本切分成词法单元，忽略 `/* … */` 注释。
///
/// # Errors
///
/// 遇到未闭合的字符串或未闭合的块注释时返回 [`ParseError`]。
pub fn tokenize(input: &str) -> Result<Vec<SpannedToken>, ParseError> {
    let mut lexer = Lexer::new(input);
    lexer.tokenize_all()
}

/// 按 CSS Syntax Level 3 容错词法规则切分 CSS 文本（供 `FullCascade` 样式表与 inline 样式解析）：
/// 未闭合注释忽略至 EOF，未转义换行字符串产出 [`CssToken::BadString`]，畸形未引号 `url(...)`
/// 消耗残余至未转义 `)` 并产出 [`CssToken::BadUrl`]，EOF 处未闭合字符串与 `url(` 按规范自动收口。
#[must_use]
pub fn tokenize_tolerant(input: &str) -> Vec<SpannedToken> {
    tokenize_tolerant_checked(input).0
}

/// 同 [`tokenize_tolerant`]，并额外报告是否在 EOF 处遇到未闭合的注释、字符串或 `url(`，
/// 供孤立前奏解析判断在真实样式表中该前奏是否会吞掉后续 `{ … }` 块。
pub(crate) fn tokenize_tolerant_checked(input: &str) -> (Vec<SpannedToken>, bool) {
    let mut lexer = Lexer::new_tolerant(input);
    let tokens = lexer.tokenize_all().unwrap_or_default();
    (tokens, lexer.eof_unclosed)
}

/// 判断给定记号在源码切片末尾是否以悬空 EOF 反斜杠转义结束（仅检查标识符类记号且要求连续尾部 `\` 为奇数个）。
///
/// 偶数个连续 `\`（如 `foo\\`）表示完整的已转义反斜杠字面量，返回 `false`；奇数个（如 `foo\`、`foo\\\`）
/// 仅最后一枚 `\` 属于 CSS Syntax Level 3 EOF 转义，应归一为 `U+FFFD`。
#[must_use]
pub fn token_ends_with_eof_backslash_escape(src: &str, tok: &SpannedToken) -> bool {
    if !matches!(
        tok.token,
        CssToken::Ident(_)
            | CssToken::Hash { .. }
            | CssToken::AtKeyword(_)
            | CssToken::Dimension { .. }
    ) {
        return false;
    }
    let Some(slice) = src.get(tok.span.offset..tok.span.offset + tok.span.len) else {
        return false;
    };
    slice.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1
}

/// 按记号跨度提取原始源码片段（不做原始 `.trim_ascii()`，保留如 `foo\ ` 的转义空白），
/// 同步将 NUL (`\0`) 与尾部悬空 EOF 反斜杠转义归一为 `U+FFFD`。
#[must_use]
pub fn normalize_token_slice(src: &str, tokens: &[SpannedToken]) -> String {
    let (Some(first), Some(last)) = (tokens.first(), tokens.last()) else {
        return String::new();
    };
    let slice = src
        .get(first.span.offset..last.span.offset + last.span.len)
        .unwrap_or("");
    let mut out = if slice.contains('\0') {
        slice.replace('\0', "\u{FFFD}")
    } else {
        slice.to_owned()
    };
    if token_ends_with_eof_backslash_escape(src, last) && out.ends_with('\\') {
        out.pop();
        out.push('\u{FFFD}');
    }
    out
}

/// 若原始 CSS 文本末尾存在标识符类记号的悬空 EOF 反斜杠转义，仅把最后一枚 `\` 归一为 `U+FFFD`；
/// 否则零拷贝借用原串返回（不改动已转义的双反斜杠 `foo\\`、字符串、URL 或注释）。
#[must_use]
pub fn normalize_eof_trailing_backslash_escape(input: &str) -> Cow<'_, str> {
    if !input.ends_with('\\') {
        return Cow::Borrowed(input);
    }
    let tokens = tokenize_tolerant(input);
    let Some(last) = tokens.last() else {
        return Cow::Borrowed(input);
    };
    if last.span.offset + last.span.len == input.len()
        && token_ends_with_eof_backslash_escape(input, last)
    {
        let mut out = String::with_capacity(input.len() + 2);
        out.push_str(&input[..input.len() - 1]);
        out.push('\u{FFFD}');
        Cow::Owned(out)
    } else {
        Cow::Borrowed(input)
    }
}

/// 剥离原始 CSS 文本末尾未转义的 ASCII 空白记号，保留转义空格（如 `foo\ `、`\ `）、
/// 十六进制转义终止空格（如 `foo\a `、`foo\9 `）、反斜杠换行定界（`foo\\\n`）
/// 以及 EOF 未闭合字符串/URL/注释内部的尾随空白。
#[must_use]
pub fn trim_end_css_ascii_ws(input: &str) -> &str {
    if !input.as_bytes().last().is_some_and(u8::is_ascii_whitespace) {
        return input;
    }
    let (tokens, eof_unclosed) = tokenize_tolerant_checked(input);
    if eof_unclosed {
        return input;
    }
    let Some(last) = tokens.last() else {
        return input;
    };
    if matches!(last.token, CssToken::Whitespace) && last.span.offset + last.span.len == input.len()
    {
        let prev_is_backslash =
            tokens.len() >= 2 && matches!(tokens[tokens.len() - 2].token, CssToken::Delim('\\'));
        if !prev_is_backslash {
            return &input[..last.span.offset];
        }
    }
    input
}

/// 剥离原始 CSS 文本首尾未转义的 ASCII 空白：前导空白永远不可能被转义，
/// 尾部通过 [`trim_end_css_ascii_ws`] 按 CSS 词法记号边界安全裁剪。
#[must_use]
pub fn trim_css_ascii_ws(input: &str) -> &str {
    trim_end_css_ascii_ws(input.trim_ascii_start())
}

/// 按 CSS Values 5 `attr(<name> number | <unit>)` 语义消费首个 CSS 记号：
/// 仅跳过前导 `/*…*/` 注释（绝不跳过前导空白），紧接首个记号须为有限 `<number-token>`
/// （拒绝 `<dimension-token>` 与 `<percentage-token>`），并立即停止解析而不校验后续任意文本。
#[must_use]
pub fn consume_first_attr_number(input: &str) -> Option<f64> {
    let mut lex = Lexer::new(input);
    while lex.peek() == Some('/') && lex.peek_at(1) == Some('*') {
        let start = lex.pos;
        lex.consume_comment(start).ok()?;
    }
    if !lex.starts_number() {
        return None;
    }
    let start = lex.pos;
    match lex.consume_numeric(start).ok()? {
        CssToken::Number { value, .. } if value.is_finite() => Some(value),
        _ => None,
    }
}

/// 检测一段原始 CSS 值文本在顶层（非括号/方括号/大括号内部）是否包含 `;` 或词法错误。
///
/// 供能力矩阵与前端共享，防止尾部或内嵌 `;` 在单声明校验路径被静默切分。
pub fn has_top_level_semicolon(input: &str) -> bool {
    let Ok(tokens) = tokenize(input) else {
        return true;
    };
    let mut depth = 0usize;
    for tok in &tokens {
        match tok.token {
            CssToken::LeftParen
            | CssToken::Function(_)
            | CssToken::LeftBracket
            | CssToken::LeftBrace => depth += 1,
            CssToken::RightParen | CssToken::RightBracket | CssToken::RightBrace => {
                depth = depth.saturating_sub(1);
            }
            CssToken::Semicolon if depth == 0 => return true,
            _ => {}
        }
    }
    false
}

/// 容错检测一段原始 CSS 文本在顶层（非括号/方括号/大括号内部）是否包含 `;`、顶层 `{`/`}` 或 EOF 未闭合词法单元。
///
/// 与 [`has_top_level_semicolon`] 不同，本函数允许已闭合的 `<bad-url>` / `<bad-string>` 留待下游
/// `FullCascade` 容错选择器（`:is()`/`:where()`）或 `@media` 逗号列表按逐分支降级规则处理，
/// 同时阻止未闭合注释/字符串/URL 及顶层分号/花括号注入。
pub fn has_top_level_semicolon_or_unclosed(input: &str) -> bool {
    let (tokens, eof_unclosed) = tokenize_tolerant_checked(input);
    if eof_unclosed {
        return true;
    }
    let mut stack: Vec<DelimKind> = Vec::new();
    for tok in &tokens {
        match tok.token {
            CssToken::LeftParen | CssToken::Function(_) => stack.push(DelimKind::Paren),
            CssToken::LeftBracket => stack.push(DelimKind::Bracket),
            CssToken::LeftBrace => {
                if stack.is_empty() {
                    return true;
                }
                stack.push(DelimKind::Brace);
            }
            CssToken::RightParen if stack.last() == Some(&DelimKind::Paren) => {
                stack.pop();
            }
            CssToken::RightBracket if stack.last() == Some(&DelimKind::Bracket) => {
                stack.pop();
            }
            CssToken::RightBrace => {
                if stack.is_empty() {
                    return true;
                }
                if stack.last() == Some(&DelimKind::Brace) {
                    stack.pop();
                }
            }
            CssToken::Semicolon if stack.is_empty() => return true,
            _ => {}
        }
    }
    false
}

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
    /// 字面量（数字、带单位后缀或 Rust 字符串字面量）。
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

struct Lexer<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    strict: bool,
    eof_unclosed: bool,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
            strict: true,
            eof_unclosed: false,
        }
    }

    fn new_tolerant(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
            strict: false,
            eof_unclosed: false,
        }
    }

    /// CSS Syntax Level 3 预处理：输入流中的所有 U+0000（NUL）在词法化前统一替换为 U+FFFD，
    /// 同时保持原始字节偏移 `Span` 精确对应源切片。
    #[inline]
    fn normalize_input_char(ch: char) -> char {
        if ch == '\0' { '\u{FFFD}' } else { ch }
    }

    fn peek(&self) -> Option<char> {
        self.src[self.pos..]
            .chars()
            .next()
            .map(Self::normalize_input_char)
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.src[self.pos..]
            .chars()
            .nth(offset)
            .map(Self::normalize_input_char)
    }

    fn bump(&mut self) -> Option<char> {
        let raw = self.src[self.pos..].chars().next()?;
        self.pos += raw.len_utf8();
        Some(Self::normalize_input_char(raw))
    }

    fn tokenize_all(&mut self) -> Result<Vec<SpannedToken>, ParseError> {
        let mut out = Vec::new();
        while let Some(ch) = self.peek() {
            let start = self.pos;
            if ch == '/' && self.peek_at(1) == Some('*') {
                self.consume_comment(start)?;
                continue;
            }
            if ch.is_ascii_whitespace() {
                while self.peek().is_some_and(|c| c.is_ascii_whitespace()) {
                    self.bump();
                }
                out.push(SpannedToken {
                    token: CssToken::Whitespace,
                    span: Span::new(start, self.pos - start),
                });
                continue;
            }
            if ch == '"' || ch == '\'' {
                let token = self.consume_string(ch, start)?;
                out.push(SpannedToken {
                    token,
                    span: Span::new(start, self.pos - start),
                });
                continue;
            }
            if ch == '<'
                && self.peek_at(1) == Some('!')
                && self.peek_at(2) == Some('-')
                && self.peek_at(3) == Some('-')
            {
                self.pos += 4;
                out.push(SpannedToken {
                    token: CssToken::Cdo,
                    span: Span::new(start, 4),
                });
                continue;
            }
            if ch == '-' && self.peek_at(1) == Some('-') && self.peek_at(2) == Some('>') {
                self.pos += 3;
                out.push(SpannedToken {
                    token: CssToken::Cdc,
                    span: Span::new(start, 3),
                });
                continue;
            }
            if ch == '#' {
                self.bump();
                if self.starts_ident_sequence() || self.peek().is_some_and(is_name_char) {
                    let is_id = self.starts_ident_sequence();
                    let value = self.consume_name()?;
                    out.push(SpannedToken {
                        token: CssToken::Hash { value, is_id },
                        span: Span::new(start, self.pos - start),
                    });
                } else {
                    out.push(SpannedToken {
                        token: CssToken::Delim('#'),
                        span: Span::new(start, 1),
                    });
                }
                continue;
            }
            if ch == '@' {
                self.bump();
                if self.starts_ident_sequence() {
                    let name = self.consume_name()?;
                    out.push(SpannedToken {
                        token: CssToken::AtKeyword(name),
                        span: Span::new(start, self.pos - start),
                    });
                } else {
                    out.push(SpannedToken {
                        token: CssToken::Delim('@'),
                        span: Span::new(start, 1),
                    });
                }
                continue;
            }
            if self.starts_number() {
                let token = self.consume_numeric(start)?;
                out.push(SpannedToken {
                    token,
                    span: Span::new(start, self.pos - start),
                });
                continue;
            }
            if self.starts_ident_sequence() {
                let name = self.consume_name()?;
                let token = if self.peek() == Some('(') {
                    self.bump();
                    if name.eq_ignore_ascii_case("url") {
                        let mut look = self.pos;
                        while self.bytes.get(look).is_some_and(u8::is_ascii_whitespace) {
                            look += 1;
                        }
                        if matches!(self.bytes.get(look), Some(b'"' | b'\'')) {
                            CssToken::Function(name)
                        } else {
                            self.consume_url(start)?
                        }
                    } else {
                        CssToken::Function(name)
                    }
                } else {
                    CssToken::Ident(name)
                };
                out.push(SpannedToken {
                    token,
                    span: Span::new(start, self.pos - start),
                });
                continue;
            }
            self.bump();
            let token = match ch {
                ':' => CssToken::Colon,
                ';' => CssToken::Semicolon,
                ',' => CssToken::Comma,
                '(' => CssToken::LeftParen,
                ')' => CssToken::RightParen,
                '[' => CssToken::LeftBracket,
                ']' => CssToken::RightBracket,
                '{' => CssToken::LeftBrace,
                '}' => CssToken::RightBrace,
                other => CssToken::Delim(other),
            };
            out.push(SpannedToken {
                token,
                span: Span::new(start, self.pos - start),
            });
        }
        Ok(out)
    }

    fn consume_comment(&mut self, start: usize) -> Result<(), ParseError> {
        self.pos += 2;
        while self.pos + 1 < self.bytes.len() {
            if self.bytes[self.pos] == b'*' && self.bytes[self.pos + 1] == b'/' {
                self.pos += 2;
                return Ok(());
            }
            self.pos += 1;
        }
        if self.strict {
            return Err(ParseError::new("unterminated CSS comment", start));
        }
        self.eof_unclosed = true;
        self.pos = self.bytes.len();
        Ok(())
    }

    fn consume_bad_url_remnants(&mut self) {
        while let Some(ch) = self.bump() {
            if ch == ')' {
                return;
            }
            if ch == '\\' && !matches!(self.peek(), None | Some('\n' | '\r' | '\x0C')) {
                let _ = self.consume_escape();
            }
        }
        self.eof_unclosed = true;
    }

    fn consume_url(&mut self, start: usize) -> Result<CssToken, ParseError> {
        while self.peek().is_some_and(|c| c.is_ascii_whitespace()) {
            self.bump();
        }
        let mut out = String::new();
        while let Some(ch) = self.bump() {
            if ch == ')' {
                return Ok(CssToken::Url(out));
            }
            if ch.is_ascii_whitespace() {
                while self.peek().is_some_and(|c| c.is_ascii_whitespace()) {
                    self.bump();
                }
                if self.peek() == Some(')') {
                    self.bump();
                    return Ok(CssToken::Url(out));
                }
                if self.peek().is_none() {
                    if self.strict {
                        return Err(ParseError::new("unterminated `url()`", start));
                    }
                    self.eof_unclosed = true;
                    return Ok(CssToken::Url(out));
                }
                if self.strict {
                    return Err(ParseError::new(
                        "invalid unquoted `url()` token (quote the URL if it contains spaces)",
                        start,
                    ));
                }
                self.consume_bad_url_remnants();
                return Ok(CssToken::BadUrl);
            }
            if matches!(ch, '"' | '\'' | '(')
                || ch <= '\x08'
                || ch == '\x0B'
                || ('\x0E'..='\x1F').contains(&ch)
                || ch == '\x7F'
            {
                if self.strict {
                    return Err(ParseError::new(
                        "invalid character in unquoted `url()` (quote the URL instead)",
                        start,
                    ));
                }
                self.consume_bad_url_remnants();
                return Ok(CssToken::BadUrl);
            }
            if ch == '\\' {
                if matches!(self.peek(), Some('\n' | '\r' | '\x0C')) {
                    if self.strict {
                        return Err(ParseError::new("invalid escape in unquoted `url()`", start));
                    }
                    self.consume_bad_url_remnants();
                    return Ok(CssToken::BadUrl);
                }
                out.push(self.consume_escape()?);
            } else {
                out.push(ch);
            }
        }
        if self.strict {
            Err(ParseError::new("unterminated `url()`", start))
        } else {
            self.eof_unclosed = true;
            Ok(CssToken::Url(out))
        }
    }

    fn consume_string(&mut self, quote: char, start: usize) -> Result<CssToken, ParseError> {
        self.bump();
        let mut out = String::new();
        while let Some(ch) = self.peek() {
            if ch == quote {
                self.bump();
                return Ok(CssToken::String(out));
            }
            if matches!(ch, '\n' | '\r' | '\x0C') {
                if self.strict {
                    return Err(ParseError::new("unterminated CSS string literal", start));
                }
                // CSS Syntax 3：未转义换行终止字符串为 `bad-string` 且不消费该换行符，使其作为后续空白被重新词法化。
                return Ok(CssToken::BadString);
            }
            self.bump();
            if ch == '\\' {
                if matches!(self.peek(), Some('\n' | '\x0C')) {
                    self.bump();
                } else if self.peek() == Some('\r') {
                    self.bump();
                    if self.peek() == Some('\n') {
                        self.bump();
                    }
                } else if self.peek().is_some() {
                    out.push(self.consume_escape()?);
                }
            } else {
                out.push(ch);
            }
        }
        if self.strict {
            Err(ParseError::new("unterminated CSS string literal", start))
        } else {
            self.eof_unclosed = true;
            Ok(CssToken::String(out))
        }
    }

    fn consume_escape(&mut self) -> Result<char, ParseError> {
        let Some(first) = self.bump() else {
            return Ok('\u{FFFD}');
        };
        if !first.is_ascii_hexdigit() {
            return Ok(first);
        }
        let mut hex = String::with_capacity(6);
        hex.push(first);
        while hex.len() < 6 {
            if let Some(ch) = self.peek()
                && ch.is_ascii_hexdigit()
            {
                hex.push(ch);
                self.bump();
            } else {
                break;
            }
        }
        // CSS 词法规定十六进制转义后的单个空白（或 CRLF）属于转义终止符，应被消费。
        if let Some(ws) = self.peek()
            && ws.is_ascii_whitespace()
        {
            self.bump();
            if ws == '\r' && self.peek() == Some('\n') {
                self.bump();
            }
        }
        let code = u32::from_str_radix(&hex, 16).unwrap_or(0xFFFD);
        Ok(char::from_u32(code)
            .filter(|&c| c != '\0')
            .unwrap_or('\u{FFFD}'))
    }

    fn starts_valid_escape_at(&self, offset: usize) -> bool {
        let Some('\\') = self.peek_at(offset) else {
            return false;
        };
        !matches!(self.peek_at(offset + 1), Some('\n' | '\r' | '\x0C'))
    }

    fn starts_ident_sequence(&self) -> bool {
        match self.peek() {
            Some('-') => match self.peek_at(1) {
                Some('-') => true,
                Some(ch) if is_ident_start(ch) => true,
                Some('\\') => self.starts_valid_escape_at(1),
                _ => false,
            },
            Some('\\') => self.starts_valid_escape_at(0),
            Some(ch) => is_ident_start(ch),
            None => false,
        }
    }

    fn starts_number(&self) -> bool {
        match self.peek() {
            Some(ch) if ch.is_ascii_digit() => true,
            Some('+' | '-') => match self.peek_at(1) {
                Some(d) if d.is_ascii_digit() => true,
                Some('.') => self.peek_at(2).is_some_and(|d| d.is_ascii_digit()),
                _ => false,
            },
            Some('.') => self.peek_at(1).is_some_and(|d| d.is_ascii_digit()),
            _ => false,
        }
    }

    fn consume_name(&mut self) -> Result<String, ParseError> {
        let mut out = String::new();
        while let Some(ch) = self.peek() {
            if is_name_char(ch) {
                out.push(ch);
                self.bump();
            } else if ch == '\\' && self.starts_valid_escape_at(0) {
                self.bump();
                out.push(self.consume_escape()?);
            } else {
                break;
            }
        }
        Ok(out)
    }

    fn consume_numeric(&mut self, start: usize) -> Result<CssToken, ParseError> {
        let mut is_int = true;
        if matches!(self.peek(), Some('+' | '-')) {
            self.bump();
        }
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.bump();
        }
        if self.peek() == Some('.') && self.peek_at(1).is_some_and(|c| c.is_ascii_digit()) {
            is_int = false;
            self.bump();
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.bump();
            }
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            let exp_offset = match self.peek_at(1) {
                Some('+' | '-') => 2,
                _ => 1,
            };
            if self.peek_at(exp_offset).is_some_and(|c| c.is_ascii_digit()) {
                is_int = false;
                self.bump();
                if exp_offset == 2 {
                    self.bump();
                }
                while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                    self.bump();
                }
            }
        }
        let raw = self.src[start..self.pos].to_owned();
        let value: f64 = raw
            .parse()
            .map_err(|_| ParseError::new(format!("invalid CSS number `{raw}`"), start))?;
        if self.peek() == Some('%') {
            self.bump();
            Ok(CssToken::Percentage { raw, value })
        } else if self.starts_ident_sequence() {
            let unit = self.consume_name()?;
            Ok(CssToken::Dimension { raw, value, unit })
        } else {
            Ok(CssToken::Number { raw, value, is_int })
        }
    }
}

fn is_ident_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_' || !ch.is_ascii()
}

fn is_name_char(ch: char) -> bool {
    is_ident_start(ch) || ch.is_ascii_digit() || ch == '-'
}

/// 词法分组分隔符类型（供前奏、括号切片与声明流校验配对平衡）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DelimKind {
    Paren,
    Bracket,
    Brace,
}

/// 按单个词法单元推进分组栈；遇到未配对或错配的闭合分隔符时返回错误说明。
pub(crate) fn step_delim(stack: &mut Vec<DelimKind>, token: &CssToken) -> Result<(), &'static str> {
    match token {
        CssToken::LeftParen | CssToken::Function(_) => stack.push(DelimKind::Paren),
        CssToken::LeftBracket => stack.push(DelimKind::Bracket),
        CssToken::LeftBrace => stack.push(DelimKind::Brace),
        CssToken::RightParen if stack.pop() != Some(DelimKind::Paren) => {
            return Err("unexpected or mismatched `)`");
        }
        CssToken::RightBracket if stack.pop() != Some(DelimKind::Bracket) => {
            return Err("unexpected or mismatched `]`");
        }
        CssToken::RightBrace if stack.pop() != Some(DelimKind::Brace) => {
            return Err("unexpected or mismatched `}`");
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_tailwind_escaped_class_and_dimensions() {
        let tokens = tokenize(".hover\\:p-4:hover { padding: calc(var(--spacing) * 4); }").unwrap();
        assert!(matches!(&tokens[0].token, CssToken::Delim('.')));
        assert!(matches!(&tokens[1].token, CssToken::Ident(s) if s == "hover:p-4"));
        assert!(matches!(&tokens[2].token, CssToken::Colon));
        assert!(matches!(&tokens[3].token, CssToken::Ident(s) if s == "hover"));
    }

    #[test]
    fn decodes_hex_escape_and_consumes_trailing_space() {
        let tokens = tokenize(".\\32 xl\\:p-4").unwrap();
        assert!(matches!(&tokens[1].token, CssToken::Ident(s) if s == "2xl:p-4"));
    }

    #[test]
    fn rejects_unterminated_string_and_comment() {
        assert!(tokenize("\"unterminated").is_err());
        assert!(tokenize("/* unterminated").is_err());
    }

    #[test]
    fn tokenizes_non_ascii_identifiers_and_rejects_form_feed_escape() {
        let dash = tokenize(".-é").unwrap();
        assert!(matches!(&dash[0].token, CssToken::Delim('.')));
        assert!(matches!(&dash[1].token, CssToken::Ident(s) if s == "-é"));

        let escaped = tokenize(r"\é").unwrap();
        assert!(matches!(&escaped[0].token, CssToken::Ident(s) if s == "é"));

        let dash_escaped = tokenize(r"-\é").unwrap();
        assert!(matches!(&dash_escaped[0].token, CssToken::Ident(s) if s == "-é"));

        let ff = tokenize("\\\x0Ca").unwrap();
        assert!(matches!(&ff[0].token, CssToken::Delim('\\')));

        // CSS Syntax 3 强制将输入中的 NUL（`\0`）预处理为 U+FFFD，并保持精确原始字节 Span。
        let nul_ident = tokenize("\0").unwrap();
        assert_eq!(nul_ident.len(), 1);
        assert_eq!(nul_ident[0].token, CssToken::Ident("\u{FFFD}".to_owned()));
        assert_eq!(nul_ident[0].span, Span::new(0, 1));

        let nul_str = tokenize("\"a\0b\"").unwrap();
        assert_eq!(nul_str[0].token, CssToken::String("a\u{FFFD}b".to_owned()));
        assert_eq!(nul_str[0].span, Span::new(0, 5));

        let nul_url = tokenize("url(a\0b)").unwrap();
        assert_eq!(nul_url[0].token, CssToken::Url("a\u{FFFD}b".to_owned()));
        assert_eq!(nul_url[0].span, Span::new(0, 8));

        let nul_esc = tokenize("\\\0").unwrap();
        assert_eq!(nul_esc[0].token, CssToken::Ident("\u{FFFD}".to_owned()));
        assert_eq!(nul_esc[0].span, Span::new(0, 2));
    }

    #[test]
    fn unquoted_url_escapes_and_hex_newline_boundaries_match_css_syntax_3() {
        for (input, expected) in [
            (r"url(foo\ bar)", "foo bar"),
            ("url(foo\\\tbar)", "foo\tbar"),
            (r"url(foo\ )", "foo "),
            ("url(foo )", "foo"),
            (r"url(foo\  )", "foo "),
            (r"url(\ foo)", " foo"),
            (r"url(foo\20 bar)", "foo bar"),
            ("url(foo\\20\r\nbar)", "foo bar"),
            ("url(foo\\20\x0cbar)", "foo bar"),
            (r"url(foo\)bar)", "foo)bar"),
            (r#"url(foo\"bar)"#, "foo\"bar"),
            (r#"url(\"foo\")"#, "\"foo\""),
            (r"u\72 l(foo\ bar)", "foo bar"),
            (r"u\72 l(a/*c*/b.png)", "a/*c*/b.png"),
            ("url(foo\\\x0bbar)", "foo\x0bbar"),
        ] {
            let tokens = tokenize(input).unwrap_or_else(|e| panic!("`{input:?}` failed: {e}"));
            assert_eq!(tokens.len(), 1, "`{input:?}`");
            assert_eq!(
                tokens[0].token,
                CssToken::Url(expected.to_owned()),
                "`{input:?}`"
            );
        }
        for invalid in [
            "url(foo\\20  bar)",
            "url(foo\\\nbar)",
            "url(foo\\\rbar)",
            "url(foo\\\r\nbar)",
            "url(foo\\\x0cbar)",
            "url(foo\x01bar)",
            "url(foo\x0bbar)",
            "url(foo\x7fbar)",
        ] {
            assert!(tokenize(invalid).is_err(), "`{invalid:?}` must fail");
        }
        // 十六进制转义后的 `\r\n` 按单个空白吞并，而 `\r\x0c` 仅吞并 `\r` 并保留 `\x0c` 空白 token。
        let crlf = tokenize(".\\61\r\nb").unwrap();
        assert_eq!(crlf.len(), 2);
        assert_eq!(crlf[1].token, CssToken::Ident("ab".to_owned()));
        let crff = tokenize(".\\61\r\x0cb").unwrap();
        assert_eq!(crff.len(), 4);
        assert_eq!(crff[1].token, CssToken::Ident("a".to_owned()));
        assert_eq!(crff[2].token, CssToken::Whitespace);
        assert_eq!(crff[3].token, CssToken::Ident("b".to_owned()));
    }
}
