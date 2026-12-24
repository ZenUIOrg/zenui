//! CSS 文本词法分析与 `css!` 过程宏 token 流重建。
//!
//! 本模块把原始 CSS 文本（`style="…"` 或样式表正文）切成结构化词法单元，同时
//! 提供把保留前导源码空白边界的 [`MacroToken`] 序列还原成 CSS 文本的 [`tokens_to_css`]
//! 入口，保证 `css!` 宏、inline `style` 文本与样式表共用同一个解析器，且无需依靠
//! 启发式猜测来区分复合选择器（`.a.b`、`.card:hover`、`button.primary`）与后代选择器
//! （`.a .b`、`.card :hover`、`button .primary`）。

use std::borrow::Cow;
use std::fmt;

pub use crate::at_rule_tokens::{
    needs_comment_separator as needs_token_comment_separator, render_tokens_raw,
};
pub use crate::macro_tokens::{MacroToken, MacroTokenKind, tokens_to_css};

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

fn leading_newline_len(ws: &str) -> usize {
    if ws.starts_with("\r\n") {
        2
    } else if ws.starts_with(['\n', '\r', '\x0C']) {
        1
    } else {
        0
    }
}

/// 剥离记号切片首尾的 [`CssToken::Whitespace`]；若末尾有效记号是 [`CssToken::Delim`] `\\`
/// （CSS Syntax Level 3 中 `\<newline>` 产生的非法转义边界）或 [`CssToken::BadString`]
/// （字符串遇未转义换行终止后将换行留在后续空白记号中），保留紧随其后的首枚空白记号，
/// 防止下游切片或重词法化把 `foo\<newline>` 误折叠为 `foo\u{FFFD}` 或把 `"bad\n` 误恢复为合法串。
#[must_use]
pub fn trim_ws_tokens(tokens: &[SpannedToken]) -> &[SpannedToken] {
    let start = tokens
        .iter()
        .position(|t| !matches!(t.token, CssToken::Whitespace))
        .unwrap_or(tokens.len());
    let mut end = tokens
        .iter()
        .rposition(|t| !matches!(t.token, CssToken::Whitespace))
        .map_or(start, |i| i + 1);
    if end > start
        && matches!(
            tokens[end - 1].token,
            CssToken::Delim('\\') | CssToken::BadString
        )
        && matches!(
            tokens.get(end).map(|t| &t.token),
            Some(CssToken::Whitespace)
        )
    {
        end += 1;
    }
    &tokens[start..end]
}

fn trimmed_slice_end(src: &str, tokens: &[SpannedToken]) -> usize {
    let Some(last) = tokens.last() else {
        return 0;
    };
    let full_end = last.span.offset + last.span.len;
    if tokens.len() >= 2
        && matches!(
            tokens[tokens.len() - 2].token,
            CssToken::Delim('\\') | CssToken::BadString
        )
        && matches!(last.token, CssToken::Whitespace)
        && let Some(ws) = src.get(last.span.offset..full_end)
    {
        let nl = leading_newline_len(ws);
        if nl > 0 {
            return last.span.offset + nl;
        }
    }
    full_end
}

/// 按 [`trim_ws_tokens`] 边界从原始源码提取零拷贝切片；当尾部保留了 `Delim('\\')` 后的换行空白时，
/// 仅截取紧随 `\` 的单个换行序列（`\r\n` / `\n` / `\r` / `\f`），剥离其后多余空格。
#[must_use]
pub fn slice_trimmed_tokens<'a>(src: &'a str, tokens: &[SpannedToken]) -> &'a str {
    let trimmed = trim_ws_tokens(tokens);
    let Some(first) = trimmed.first() else {
        return "";
    };
    let end = trimmed_slice_end(src, trimmed);
    src.get(first.span.offset..end).unwrap_or("")
}

/// 按记号跨度提取原始源码片段（不做原始 `.trim_ascii()`，保留如 `foo\ ` 的转义空白与 `foo\<newline>` 边界），
/// 同步将 NUL (`\0`) 与尾部悬空 EOF 反斜杠转义归一为 `U+FFFD`。
#[must_use]
pub fn normalize_token_slice(src: &str, tokens: &[SpannedToken]) -> String {
    let (Some(first), Some(last)) = (tokens.first(), tokens.last()) else {
        return String::new();
    };
    let end = trimmed_slice_end(src, tokens);
    let slice = src.get(first.span.offset..end).unwrap_or("");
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
/// 十六进制转义终止空格（如 `foo\a `、`foo\9 `）、反斜杠换行定界（`foo\\\n`）、
/// `bad-string` 终止换行（`"bad\n`）以及 EOF 未闭合字符串/URL/注释内部的尾随空白。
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
        let prev_needs_newline = tokens.len() >= 2
            && matches!(
                tokens[tokens.len() - 2].token,
                CssToken::Delim('\\') | CssToken::BadString
            );
        if !prev_needs_newline {
            return &input[..last.span.offset];
        }
        let nl = leading_newline_len(&input[last.span.offset..]);
        if nl > 0 {
            return &input[..last.span.offset + nl];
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

const F_WS: u8 = 1 << 0;
const F_DIGIT: u8 = 1 << 1;
const F_HEX: u8 = 1 << 2;
const F_IDENT_START: u8 = 1 << 3;
const F_PLAIN_NAME: u8 = 1 << 4;

const BYTE_FLAGS: [u8; 256] = {
    let mut t = [0u8; 256];
    let mut i = 0usize;
    while i < 256 {
        let b = i as u8;
        let mut f = 0u8;
        if matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0C) {
            f |= F_WS;
        }
        if b.is_ascii_digit() {
            f |= F_DIGIT | F_HEX | F_PLAIN_NAME;
        }
        if matches!(b, b'a'..=b'f' | b'A'..=b'F') {
            f |= F_HEX;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            f |= F_IDENT_START | F_PLAIN_NAME;
        }
        if b == b'-' {
            f |= F_PLAIN_NAME;
        }
        t[i] = f;
        i += 1;
    }
    t
};

#[inline]
const fn hex_val(b: u8) -> u32 {
    match b {
        b'0'..=b'9' => (b - b'0') as u32,
        b'a'..=b'f' => (b - b'a' + 10) as u32,
        b'A'..=b'F' => (b - b'A' + 10) as u32,
        _ => 0,
    }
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

    #[inline]
    fn peek(&self) -> Option<char> {
        let b = *self.bytes.get(self.pos)?;
        if b < 0x80 {
            Some(if b == 0 { '\u{FFFD}' } else { b as char })
        } else {
            self.src[self.pos..].chars().next()
        }
    }

    #[inline]
    fn peek_at(&self, offset: usize) -> Option<char> {
        if offset == 0 {
            return self.peek();
        }
        // 常见小偏移且前序均为单字节 ASCII 时直接字节索引。
        if self.pos + offset < self.bytes.len()
            && self.bytes[self.pos..=self.pos + offset]
                .iter()
                .all(|&b| b < 0x80)
        {
            let b = self.bytes[self.pos + offset];
            return Some(if b == 0 { '\u{FFFD}' } else { b as char });
        }
        self.src[self.pos..]
            .chars()
            .nth(offset)
            .map(Self::normalize_input_char)
    }

    #[inline]
    fn bump(&mut self) -> Option<char> {
        let b = *self.bytes.get(self.pos)?;
        if b < 0x80 {
            self.pos += 1;
            Some(if b == 0 { '\u{FFFD}' } else { b as char })
        } else {
            let ch = self.src[self.pos..].chars().next()?;
            self.pos += ch.len_utf8();
            Some(ch)
        }
    }

    #[inline]
    fn starts_valid_escape_at_byte(&self, byte_pos: usize) -> bool {
        if self.bytes.get(byte_pos) != Some(&b'\\') {
            return false;
        }
        !matches!(self.bytes.get(byte_pos + 1), Some(b'\n' | b'\r' | 0x0C))
    }

    fn consume_ident_or_func_or_url(&mut self, start: usize) -> Result<CssToken, ParseError> {
        let name = self.consume_name()?;
        if self.bytes.get(self.pos) == Some(&b'(') {
            self.pos += 1;
            if name.eq_ignore_ascii_case("url") {
                let mut look = self.pos;
                while self
                    .bytes
                    .get(look)
                    .is_some_and(|&b| (BYTE_FLAGS[b as usize] & F_WS) != 0)
                {
                    look += 1;
                }
                if matches!(self.bytes.get(look), Some(b'"' | b'\'')) {
                    Ok(CssToken::Function(name))
                } else {
                    self.consume_url(start)
                }
            } else {
                Ok(CssToken::Function(name))
            }
        } else {
            Ok(CssToken::Ident(name))
        }
    }

    fn tokenize_all(&mut self) -> Result<Vec<SpannedToken>, ParseError> {
        let mut out = Vec::with_capacity((self.bytes.len() / 3).min(4096));
        while let Some(&b) = self.bytes.get(self.pos) {
            let start = self.pos;
            let flags = BYTE_FLAGS[b as usize];
            if (flags & F_WS) != 0 {
                self.pos += 1;
                while self
                    .bytes
                    .get(self.pos)
                    .is_some_and(|&nb| (BYTE_FLAGS[nb as usize] & F_WS) != 0)
                {
                    self.pos += 1;
                }
                out.push(SpannedToken {
                    token: CssToken::Whitespace,
                    span: Span::new(start, self.pos - start),
                });
                continue;
            }
            if (flags & F_IDENT_START) != 0 || b == 0 || b >= 0x80 {
                let token = self.consume_ident_or_func_or_url(start)?;
                out.push(SpannedToken {
                    token,
                    span: Span::new(start, self.pos - start),
                });
                continue;
            }
            if (flags & F_DIGIT) != 0 {
                let token = self.consume_numeric(start)?;
                out.push(SpannedToken {
                    token,
                    span: Span::new(start, self.pos - start),
                });
                continue;
            }
            match b {
                b':' | b';' | b',' | b'(' | b')' | b'[' | b']' | b'{' | b'}' => {
                    self.pos += 1;
                    let token = match b {
                        b':' => CssToken::Colon,
                        b';' => CssToken::Semicolon,
                        b',' => CssToken::Comma,
                        b'(' => CssToken::LeftParen,
                        b')' => CssToken::RightParen,
                        b'[' => CssToken::LeftBracket,
                        b']' => CssToken::RightBracket,
                        b'{' => CssToken::LeftBrace,
                        _ => CssToken::RightBrace,
                    };
                    out.push(SpannedToken {
                        token,
                        span: Span::new(start, 1),
                    });
                }
                b'/' if self.bytes.get(self.pos + 1) == Some(&b'*') => {
                    self.consume_comment(start)?;
                }
                b'"' | b'\'' => {
                    let token = self.consume_string(b as char, start)?;
                    out.push(SpannedToken {
                        token,
                        span: Span::new(start, self.pos - start),
                    });
                }
                b'-' if self.bytes.get(self.pos + 1..self.pos + 3) == Some(b"->") => {
                    self.pos += 3;
                    out.push(SpannedToken {
                        token: CssToken::Cdc,
                        span: Span::new(start, 3),
                    });
                }
                b'<' if self.bytes.get(self.pos + 1..self.pos + 4) == Some(b"!--") => {
                    self.pos += 4;
                    out.push(SpannedToken {
                        token: CssToken::Cdo,
                        span: Span::new(start, 4),
                    });
                }
                b'+' | b'-' | b'.' if self.starts_number() => {
                    let token = self.consume_numeric(start)?;
                    out.push(SpannedToken {
                        token,
                        span: Span::new(start, self.pos - start),
                    });
                }
                b'-' if self.starts_ident_sequence() => {
                    let token = self.consume_ident_or_func_or_url(start)?;
                    out.push(SpannedToken {
                        token,
                        span: Span::new(start, self.pos - start),
                    });
                }
                b'\\' if self.starts_valid_escape_at_byte(self.pos) => {
                    let token = self.consume_ident_or_func_or_url(start)?;
                    out.push(SpannedToken {
                        token,
                        span: Span::new(start, self.pos - start),
                    });
                }
                b'#' => {
                    self.pos += 1;
                    let token = if self.starts_ident_sequence()
                        || self.bytes.get(self.pos).is_some_and(|&nb| {
                            (BYTE_FLAGS[nb as usize] & F_PLAIN_NAME) != 0 || nb == 0 || nb >= 0x80
                        }) {
                        let is_id = self.starts_ident_sequence();
                        CssToken::Hash {
                            value: self.consume_name()?,
                            is_id,
                        }
                    } else {
                        CssToken::Delim('#')
                    };
                    out.push(SpannedToken {
                        token,
                        span: Span::new(start, self.pos - start),
                    });
                }
                b'@' => {
                    self.pos += 1;
                    let token = if self.starts_ident_sequence() {
                        CssToken::AtKeyword(self.consume_name()?)
                    } else {
                        CssToken::Delim('@')
                    };
                    out.push(SpannedToken {
                        token,
                        span: Span::new(start, self.pos - start),
                    });
                }
                other => {
                    self.pos += 1;
                    out.push(SpannedToken {
                        token: CssToken::Delim(other as char),
                        span: Span::new(start, 1),
                    });
                }
            }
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
        while self
            .bytes
            .get(self.pos)
            .is_some_and(|&b| (BYTE_FLAGS[b as usize] & F_WS) != 0)
        {
            self.pos += 1;
        }
        let mut out = String::new();
        while let Some(ch) = self.bump() {
            if ch == ')' {
                return Ok(CssToken::Url(out));
            }
            if ch.is_ascii_whitespace() {
                while self
                    .bytes
                    .get(self.pos)
                    .is_some_and(|&b| (BYTE_FLAGS[b as usize] & F_WS) != 0)
                {
                    self.pos += 1;
                }
                if self.bytes.get(self.pos) == Some(&b')') {
                    self.pos += 1;
                    return Ok(CssToken::Url(out));
                }
                if self.pos >= self.bytes.len() {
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
                if matches!(self.bytes.get(self.pos), Some(b'\n' | b'\r' | 0x0C)) {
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
        let quote_byte = quote as u8;
        self.pos += 1;
        let plain_start = self.pos;
        while let Some(&b) = self.bytes.get(self.pos) {
            if b == quote_byte {
                let s = self.src[plain_start..self.pos].to_owned();
                self.pos += 1;
                return Ok(CssToken::String(s));
            }
            if b == b'\\' || b == 0 || matches!(b, b'\n' | b'\r' | 0x0C) {
                break;
            }
            self.pos += 1;
        }
        let mut out = String::with_capacity((self.pos - plain_start) + 16);
        out.push_str(&self.src[plain_start..self.pos]);
        while let Some(ch) = self.peek() {
            if ch == quote {
                self.pos += 1;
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
                if matches!(self.bytes.get(self.pos), Some(b'\n' | 0x0C)) {
                    self.pos += 1;
                } else if self.bytes.get(self.pos) == Some(&b'\r') {
                    self.pos += 1;
                    if self.bytes.get(self.pos) == Some(&b'\n') {
                        self.pos += 1;
                    }
                } else if self.pos < self.bytes.len() {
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
        let Some(first_b) = self.bytes.get(self.pos).copied() else {
            return Ok('\u{FFFD}');
        };
        if (BYTE_FLAGS[first_b as usize] & F_HEX) == 0 {
            return Ok(self.bump().unwrap_or('\u{FFFD}'));
        }
        self.pos += 1;
        let mut code = hex_val(first_b);
        let mut digits = 1u8;
        while digits < 6 {
            if let Some(&b) = self.bytes.get(self.pos)
                && (BYTE_FLAGS[b as usize] & F_HEX) != 0
            {
                code = (code << 4) | hex_val(b);
                self.pos += 1;
                digits += 1;
            } else {
                break;
            }
        }
        // CSS 词法规定十六进制转义后的单个空白（或 CRLF）属于转义终止符，应被消费。
        if let Some(&ws) = self.bytes.get(self.pos)
            && (BYTE_FLAGS[ws as usize] & F_WS) != 0
        {
            self.pos += 1;
            if ws == b'\r' && self.bytes.get(self.pos) == Some(&b'\n') {
                self.pos += 1;
            }
        }
        Ok(char::from_u32(code)
            .filter(|&c| c != '\0')
            .unwrap_or('\u{FFFD}'))
    }

    #[inline]
    fn starts_ident_sequence(&self) -> bool {
        let Some(&b) = self.bytes.get(self.pos) else {
            return false;
        };
        if (BYTE_FLAGS[b as usize] & F_IDENT_START) != 0 || b == 0 || b >= 0x80 {
            return true;
        }
        match b {
            b'-' => match self.bytes.get(self.pos + 1).copied() {
                Some(b'-') => true,
                Some(b2)
                    if (BYTE_FLAGS[b2 as usize] & F_IDENT_START) != 0 || b2 == 0 || b2 >= 0x80 =>
                {
                    true
                }
                Some(b'\\') => self.starts_valid_escape_at_byte(self.pos + 1),
                _ => false,
            },
            b'\\' => self.starts_valid_escape_at_byte(self.pos),
            _ => false,
        }
    }

    #[inline]
    fn starts_number(&self) -> bool {
        let Some(&b) = self.bytes.get(self.pos) else {
            return false;
        };
        if (BYTE_FLAGS[b as usize] & F_DIGIT) != 0 {
            return true;
        }
        match b {
            b'+' | b'-' => match self.bytes.get(self.pos + 1).copied() {
                Some(d) if (BYTE_FLAGS[d as usize] & F_DIGIT) != 0 => true,
                Some(b'.') => self
                    .bytes
                    .get(self.pos + 2)
                    .is_some_and(|&d| (BYTE_FLAGS[d as usize] & F_DIGIT) != 0),
                _ => false,
            },
            b'.' => self
                .bytes
                .get(self.pos + 1)
                .is_some_and(|&d| (BYTE_FLAGS[d as usize] & F_DIGIT) != 0),
            _ => false,
        }
    }

    fn consume_name(&mut self) -> Result<String, ParseError> {
        let start = self.pos;
        while let Some(&b) = self.bytes.get(self.pos) {
            if (BYTE_FLAGS[b as usize] & F_PLAIN_NAME) != 0 {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self
            .bytes
            .get(self.pos)
            .is_none_or(|&b| b < 0x80 && b != b'\\' && b != 0)
        {
            return Ok(self.src[start..self.pos].to_owned());
        }
        let mut out = String::with_capacity((self.pos - start) + 16);
        out.push_str(&self.src[start..self.pos]);
        while let Some(&b) = self.bytes.get(self.pos) {
            if (BYTE_FLAGS[b as usize] & F_PLAIN_NAME) != 0 {
                let seg_start = self.pos;
                self.pos += 1;
                while self
                    .bytes
                    .get(self.pos)
                    .is_some_and(|&nb| (BYTE_FLAGS[nb as usize] & F_PLAIN_NAME) != 0)
                {
                    self.pos += 1;
                }
                out.push_str(&self.src[seg_start..self.pos]);
            } else if b == b'\\' && self.starts_valid_escape_at_byte(self.pos) {
                self.pos += 1;
                out.push(self.consume_escape()?);
            } else if b == 0 || b >= 0x80 {
                if let Some(ch) = self.bump() {
                    out.push(ch);
                }
            } else {
                break;
            }
        }
        Ok(out)
    }

    fn consume_numeric(&mut self, start: usize) -> Result<CssToken, ParseError> {
        let mut is_int = true;
        let mut neg = false;
        if let Some(&sign) = self.bytes.get(self.pos)
            && matches!(sign, b'+' | b'-')
        {
            neg = sign == b'-';
            self.pos += 1;
        }
        let int_start = self.pos;
        while self
            .bytes
            .get(self.pos)
            .is_some_and(|&b| (BYTE_FLAGS[b as usize] & F_DIGIT) != 0)
        {
            self.pos += 1;
        }
        let int_end = self.pos;
        if self.bytes.get(self.pos) == Some(&b'.')
            && self
                .bytes
                .get(self.pos + 1)
                .is_some_and(|&b| (BYTE_FLAGS[b as usize] & F_DIGIT) != 0)
        {
            is_int = false;
            self.pos += 2;
            while self
                .bytes
                .get(self.pos)
                .is_some_and(|&b| (BYTE_FLAGS[b as usize] & F_DIGIT) != 0)
            {
                self.pos += 1;
            }
        }
        if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
            let exp_offset = match self.bytes.get(self.pos + 1) {
                Some(b'+' | b'-') => 2,
                _ => 1,
            };
            if self
                .bytes
                .get(self.pos + exp_offset)
                .is_some_and(|&b| (BYTE_FLAGS[b as usize] & F_DIGIT) != 0)
            {
                is_int = false;
                self.pos += exp_offset + 1;
                while self
                    .bytes
                    .get(self.pos)
                    .is_some_and(|&b| (BYTE_FLAGS[b as usize] & F_DIGIT) != 0)
                {
                    self.pos += 1;
                }
            }
        }
        let raw_slice = &self.src[start..self.pos];
        let parsed: f64 = if is_int && int_end > int_start && (int_end - int_start) <= 15 {
            let mut acc = 0u64;
            for &d in &self.bytes[int_start..int_end] {
                acc = acc * 10 + u64::from(d - b'0');
            }
            if neg { -(acc as f64) } else { acc as f64 }
        } else {
            raw_slice
                .parse()
                .map_err(|_| ParseError::new(format!("invalid CSS number `{raw_slice}`"), start))?
        };
        let raw = raw_slice.to_owned();
        // 词法数值字面量按单精度有限上界 `±f32::MAX` 饱和，并在该范围内保留完整 `f64` 精度与
        // 原始 `raw`/`is_int`：`f32::MAX` 既能被 `360` 整除（防止超大角度色相偏移），又为
        // `in`/`em`/`turn`/`s` 等单位换算与 `calc()` 中间值保留充足的 `f64` 有限余量。
        let max_literal = f64::from(f32::MAX);
        let value = if parsed > max_literal {
            max_literal
        } else if parsed < -max_literal {
            -max_literal
        } else {
            parsed
        };
        if self.bytes.get(self.pos) == Some(&b'%') {
            self.pos += 1;
            Ok(CssToken::Percentage { raw, value })
        } else if self.starts_ident_sequence() {
            let unit = self.consume_name()?;
            Ok(CssToken::Dimension { raw, value, unit })
        } else {
            Ok(CssToken::Number { raw, value, is_int })
        }
    }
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
