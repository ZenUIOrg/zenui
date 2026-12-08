//! CSS 文本词法分析与 `css!` token 流重建。
//!
//! 本模块把原始 CSS 文本（`style="…"` 或样式表正文）切成结构化词法单元，同时
//! 提供把 [`crate::syntax::Token`] 还原成 CSS 文本的入口，保证 `css!` 宏、
//! inline `style` 文本与样式表共用同一个解析器，不维护第二套词法路径。
//!
//! 注意：[`crate::syntax::Token`] 当前不携带字符偏移（空白已被过程宏词法器丢弃），
//! 因此 [`tokens_to_css`] 依据 CSS 词法规则重建空格（例如把 `.card` + `:` + `hover`
//! 拼成 `.card:hover`，把 `@property` + `--sheen` 保持空格分隔）；需要区分后代
//! `.a :hover` 与复合 `.a:hover` 的场景由调用方保留源文本。

use std::fmt;

use crate::syntax::{Delimiter, Spacing, Token};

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

/// 把 [`crate::syntax::Token`] 序列还原为 CSS 文本。
///
/// Rust 过程宏只在连续标点之间标记 [`Spacing::Joint`]，把 `font-size`、`50%`、
/// `.card:hover`、`var(--accent)` 拆成独立 token。这里按 CSS 词法规则把它们重新
/// 拼回单套解析器可消费的文本，保证 `css!` 宏与原始 CSS 文本走同一解析路径。
pub fn tokens_to_css(tokens: &[Token]) -> String {
    let mut out = String::new();
    write_syntax_tokens(tokens, &mut out, false, false);
    out
}

fn write_syntax_tokens(tokens: &[Token], out: &mut String, in_math: bool, in_at_prelude: bool) {
    let mut at_prelude = in_at_prelude;
    for (idx, token) in tokens.iter().enumerate() {
        let prev = idx.checked_sub(1).map(|i| &tokens[i]);
        let prev2 = idx.checked_sub(2).map(|i| &tokens[i]);

        if matches!(token, Token::Punct { ch: '@', .. }) {
            at_prelude = true;
        } else if matches!(
            token,
            Token::Group {
                delimiter: Delimiter::Brace,
                ..
            } | Token::Punct { ch: ';', .. }
        ) {
            at_prelude = false;
        }

        if idx > 0 && needs_space_between(prev, prev2, token, in_math, at_prelude) {
            out.push(' ');
        }

        match token {
            Token::Ident(ident) => out.push_str(ident),
            Token::Literal(lit) => out.push_str(&normalize_rust_literal(lit)),
            Token::Punct { ch, .. } => out.push(*ch),
            Token::Group { delimiter, tokens } => {
                let (open, close) = match delimiter {
                    Delimiter::Parenthesis => ('(', ')'),
                    Delimiter::Bracket => ('[', ']'),
                    Delimiter::Brace => ('{', '}'),
                };
                let (child_math, child_at_prelude) = match delimiter {
                    Delimiter::Parenthesis => {
                        let fn_name = match prev {
                            Some(Token::Ident(name)) => Some(name.as_str()),
                            _ => None,
                        };
                        let next_math = match fn_name {
                            Some(n)
                                if n.eq_ignore_ascii_case("calc")
                                    || n.eq_ignore_ascii_case("min")
                                    || n.eq_ignore_ascii_case("max")
                                    || n.eq_ignore_ascii_case("clamp") =>
                            {
                                true
                            }
                            Some(n) if n.eq_ignore_ascii_case("var") => false,
                            _ => in_math,
                        };
                        // 括号内的 `and`/`or`/`not (...)` 由 `is_logic_kw` 处理；
                        // 关闭 `at_prelude`，避免 `@supports (color: oklch(...))` 在函数名与 `(` 间插空白。
                        (next_math, false)
                    }
                    Delimiter::Bracket | Delimiter::Brace => (false, false),
                };
                out.push(open);
                write_syntax_tokens(tokens, out, child_math, child_at_prelude);
                out.push(close);
            }
        }
    }
}

fn needs_space_between(
    prev: Option<&Token>,
    prev2: Option<&Token>,
    curr: &Token,
    in_math: bool,
    at_prelude: bool,
) -> bool {
    let Some(prev) = prev else {
        return false;
    };
    if matches!(
        prev,
        Token::Punct {
            spacing: Spacing::Joint,
            ..
        }
    ) {
        return false;
    }
    // `;`、`,`、`:`、`%` 不在前置插空白（例如 `50%`、`.card:hover`、`color:red;`）。
    if matches!(
        curr,
        Token::Punct {
            ch: ';' | ',' | ':' | '%',
            ..
        }
    ) {
        return false;
    }
    // `@`、`.`、`#`、`!`、`:` 紧接标识符、字面量或连字符（`@media`、`.card`、`#fff`、`!important`、`:hover`）。
    if matches!(
        prev,
        Token::Punct {
            ch: '@' | '.' | '#' | '!' | ':',
            ..
        }
    ) && !matches!(
        curr,
        Token::Group {
            delimiter: Delimiter::Brace,
            ..
        }
    ) {
        return false;
    }
    // 复合属性选择器 `.card[data-open]` / `[a][b]` 不插空白。
    if matches!(
        curr,
        Token::Group {
            delimiter: Delimiter::Bracket,
            ..
        }
    ) && matches!(
        prev,
        Token::Ident(_)
            | Token::Literal(_)
            | Token::Group {
                delimiter: Delimiter::Bracket,
                ..
            }
    ) {
        return false;
    }
    // 函数调用 `var(...)`、`oklch(...)`、`:not(...)` 紧接 `(`；at-rule 条件关键字除外。
    if matches!(
        curr,
        Token::Group {
            delimiter: Delimiter::Parenthesis,
            ..
        }
    ) && let Token::Ident(name) = prev
    {
        let preceded_by_colon = matches!(prev2, Some(Token::Punct { ch: ':', .. }));
        let is_logic_kw = name.eq_ignore_ascii_case("and")
            || name.eq_ignore_ascii_case("or")
            || name.eq_ignore_ascii_case("only")
            || (name.eq_ignore_ascii_case("not") && !preceded_by_colon);
        let is_selector_fn = name.eq_ignore_ascii_case("selector");
        return is_logic_kw || (at_prelude && !is_selector_fn && !preceded_by_colon);
    }
    // 连字符拼接：非数学上下文里的 `foo-bar` / `my-2xl-card` / `--accent` / `-4px`，
    // 以及数学表达式里的一元负号 `calc(-1 * 8px)`。
    // 注意 `@property --name` / `@keyframes -name` 处不能把 at-rule 名和后续 `-` 粘连。
    if matches!(curr, Token::Punct { ch: '-', .. }) {
        if !in_math {
            let is_at_keyword = matches!(prev2, Some(Token::Punct { ch: '@', .. }))
                && matches!(
                    prev,
                    Token::Ident(kw)
                        if kw.eq_ignore_ascii_case("property")
                            || kw.eq_ignore_ascii_case("keyframes")
                            || kw.eq_ignore_ascii_case("media")
                            || kw.eq_ignore_ascii_case("container")
                            || kw.eq_ignore_ascii_case("supports")
                );
            if is_at_keyword {
                return true;
            }
            let prev_is_ident = matches!(prev, Token::Ident(_));
            let prev_is_dashed_lit = matches!(prev, Token::Literal(_))
                && matches!(prev2, Some(Token::Punct { ch: '-', .. }));
            if prev_is_ident || prev_is_dashed_lit {
                return false;
            }
        }
        return true;
    }
    if matches!(prev, Token::Punct { ch: '-', .. }) {
        if !in_math {
            return !matches!(curr, Token::Ident(_) | Token::Literal(_));
        }
        // `calc(...)` 里仅当前一个是运算符或开头时视为一元负号。
        let unary = prev2.is_none()
            || matches!(
                prev2,
                Some(Token::Punct {
                    ch: '+' | '-' | '*' | '/' | ',',
                    ..
                })
            );
        return !unary;
    }
    true
}

/// 把 Rust 原始字符串字面量（如 `r"foo"` / `r#"a"b"#`）规范化为标准 CSS 双引号字符串；
/// 其余字面量（数字、带单位后缀如 `0.25rem`/`8px`、普通字符串）原样返回。
fn normalize_rust_literal(lit: &str) -> std::borrow::Cow<'_, str> {
    let Some(rest) = lit.strip_prefix('r') else {
        return std::borrow::Cow::Borrowed(lit);
    };
    let hashes = rest.bytes().take_while(|&b| b == b'#').count();
    let after = &rest[hashes..];
    let Some(body) = after.strip_prefix('"') else {
        return std::borrow::Cow::Borrowed(lit);
    };
    let suffix = format!("\"{}", "#".repeat(hashes));
    let Some(inner) = body.strip_suffix(&suffix) else {
        return std::borrow::Cow::Borrowed(lit);
    };
    let mut escaped = String::with_capacity(inner.len() + 2);
    escaped.push('"');
    for ch in inner.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\A "),
            c => escaped.push(c),
        }
    }
    escaped.push('"');
    std::borrow::Cow::Owned(escaped)
}

struct Lexer<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn peek(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.src.get(self.pos + offset..)?.chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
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
                let text = self.consume_string(ch, start)?;
                out.push(SpannedToken {
                    token: CssToken::String(text),
                    span: Span::new(start, self.pos - start),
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
                    CssToken::Function(name)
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
        Err(ParseError::new("unterminated CSS comment", start))
    }

    fn consume_string(&mut self, quote: char, start: usize) -> Result<String, ParseError> {
        self.bump();
        let mut out = String::new();
        while let Some(ch) = self.bump() {
            if ch == quote {
                return Ok(out);
            }
            if ch == '\n' {
                return Err(ParseError::new("unterminated CSS string literal", start));
            }
            if ch == '\\' {
                if self.peek() == Some('\n') {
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
        Err(ParseError::new("unterminated CSS string literal", start))
    }

    fn consume_escape(&mut self) -> Result<char, ParseError> {
        let start = self.pos;
        let Some(first) = self.bump() else {
            return Err(ParseError::new("unexpected EOF after `\\`", start));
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
        !matches!(self.peek_at(offset + 1), None | Some('\n' | '\r'))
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
}
