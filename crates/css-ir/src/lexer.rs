//! CSS 词法单元、位置区间与解析错误数据结构。

use std::fmt;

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

/// 词法分组分隔符类型（供前奏、括号切片与声明流校验配对平衡）。
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DelimKind {
    /// `(...)` 圆括号分组。
    Paren,
    /// `[...]` 方括号分组。
    Bracket,
    /// `{...}` 花括号分组。
    Brace,
}

/// 按 CSSOM 规则转义单个 CSS 标识符，供序列化与 `@supports` 复解析安全往返。
pub fn escape_css_ident(ident: &str) -> String {
    let mut out = String::with_capacity(ident.len());
    write_css_ident(&mut out, ident, true);
    out
}

/// 将转义后的 CSS 标识符写入目标字符串缓冲。
#[doc(hidden)]
pub fn write_css_ident(out: &mut String, ident: &str, escape_leading_digit: bool) {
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
