//! CSS Properties & Values Level 1 `<syntax>` 统一解析器。
//!
//! 同时提供两条严格对齐规范的入口：
//! - [`parse_syntax_tokens`]：用于 `attr(... type(<syntax>))`，操作已由样式表词法器剥离注释的
//!   [`SpannedToken`] 记号流（禁止 `<url>` 以满足 CSS Values Level 5 安全边界）；
//! - [`parse_syntax_string`]：用于 `@property { syntax: "..."; }`，直接按 CSS Properties &
//!   Values Level 1 码点规则解析语法字符串（不剥离注释，完整解码 CSS 转义如 `foo\|bar`、
//!   `foo\+`、`foo\#`、`\<length\>`、`\*`、十六进制转义等）。

use crate::lexer::{CssToken, SpannedToken};
use crate::value::trim_ws;

/// 语法组件乘数（单个、空白分隔 `+` 或逗号分隔 `#`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SyntaxMultiplier {
    /// 单个值。
    Single,
    /// 空白分隔列表（`+`）。
    Plus,
    /// 逗号分隔列表（`#`）。
    Hash,
}

/// 单个 `<syntax-component>` 的基础类型或字面标识符。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SyntaxDataType {
    /// `<length>`
    Length,
    /// `<number>`
    Number,
    /// `<percentage>`
    Percentage,
    /// `<length-percentage>`
    LengthPercentage,
    /// `<color>`
    Color,
    /// `<image>`
    Image,
    /// `<url>`
    Url,
    /// `<integer>`
    Integer,
    /// `<angle>`
    Angle,
    /// `<time>`
    Time,
    /// `<resolution>`
    Resolution,
    /// `<transform-function>`
    TransformFunction,
    /// `<transform-list>`
    TransformList,
    /// `<string>`
    String,
    /// `<custom-ident>`
    CustomIdent,
    /// 精确匹配的字面 `<custom-ident>` 关键字（已按 CSS 规则反转义）。
    LiteralIdent(String),
}

/// 由基础类型与乘数组成的单个 `<syntax-component>`。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SyntaxComponent {
    /// 基础数据类型或字面标识符。
    pub data_type: SyntaxDataType,
    /// 列表乘数。
    pub multiplier: SyntaxMultiplier,
}

/// 解析后的 `<syntax>` 定义（通配 `"*"` 或 `|` 分隔的组件列表）。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum CssSyntaxDef {
    /// 通配语法 `"*"`（无类型约束）。
    Universal,
    /// 一个或多个 `|` 分隔的语法组件。
    Components(Vec<SyntaxComponent>),
}

fn parse_data_type_name(name: &str, allow_url: bool) -> Option<SyntaxDataType> {
    match name {
        "length" => Some(SyntaxDataType::Length),
        "number" => Some(SyntaxDataType::Number),
        "percentage" => Some(SyntaxDataType::Percentage),
        "length-percentage" => Some(SyntaxDataType::LengthPercentage),
        "color" => Some(SyntaxDataType::Color),
        "image" => Some(SyntaxDataType::Image),
        "url" if allow_url => Some(SyntaxDataType::Url),
        "integer" => Some(SyntaxDataType::Integer),
        "angle" => Some(SyntaxDataType::Angle),
        "time" => Some(SyntaxDataType::Time),
        "resolution" => Some(SyntaxDataType::Resolution),
        "transform-function" => Some(SyntaxDataType::TransformFunction),
        "transform-list" => Some(SyntaxDataType::TransformList),
        "string" => Some(SyntaxDataType::String),
        "custom-ident" => Some(SyntaxDataType::CustomIdent),
        _ => None,
    }
}

fn is_forbidden_syntax_ident(ident: &str) -> bool {
    matches!(
        ident.to_ascii_lowercase().as_str(),
        "initial" | "inherit" | "unset" | "revert" | "revert-layer" | "default"
    )
}

/// 从已词法化的 [`SpannedToken`] 切片解析 `<syntax>`（供 `attr(... type(<syntax>))` 使用）。
///
/// 词法化阶段已剥离 CSS 注释并解码标识符转义（如 `foo\|bar`、`foo\+`、`\<length\>`），
/// 因此 `<length>/*c*/+` 合法，而 `<length> +` 因中间存在空白记号而被拒绝。
pub fn parse_syntax_tokens(tokens: &[SpannedToken], allow_url: bool) -> Option<CssSyntaxDef> {
    let trimmed = trim_ws(tokens);
    if trimmed.is_empty() {
        return None;
    }
    if matches!(
        trimmed,
        [SpannedToken {
            token: CssToken::Delim('*'),
            ..
        }]
    ) {
        return Some(CssSyntaxDef::Universal);
    }
    let mut components = Vec::new();
    for branch in trimmed.split(|t| matches!(t.token, CssToken::Delim('|'))) {
        let b = trim_ws(branch);
        if b.is_empty() {
            return None;
        }
        let comp = match b {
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
            ] => SyntaxComponent {
                data_type: parse_data_type_name(ty, allow_url)?,
                multiplier: SyntaxMultiplier::Single,
            },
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
                    token: CssToken::Delim(m @ ('+' | '#')),
                    ..
                },
            ] => {
                let data_type = parse_data_type_name(ty, allow_url)?;
                if data_type == SyntaxDataType::TransformList {
                    return None;
                }
                SyntaxComponent {
                    data_type,
                    multiplier: if *m == '+' {
                        SyntaxMultiplier::Plus
                    } else {
                        SyntaxMultiplier::Hash
                    },
                }
            }
            [
                SpannedToken {
                    token: CssToken::Ident(kw),
                    ..
                },
            ] => {
                if is_forbidden_syntax_ident(kw) {
                    return None;
                }
                SyntaxComponent {
                    data_type: SyntaxDataType::LiteralIdent(kw.clone()),
                    multiplier: SyntaxMultiplier::Single,
                }
            }
            [
                SpannedToken {
                    token: CssToken::Ident(kw),
                    ..
                },
                SpannedToken {
                    token: CssToken::Delim(m @ ('+' | '#')),
                    ..
                },
            ] => {
                if is_forbidden_syntax_ident(kw) {
                    return None;
                }
                SyntaxComponent {
                    data_type: SyntaxDataType::LiteralIdent(kw.clone()),
                    multiplier: if *m == '+' {
                        SyntaxMultiplier::Plus
                    } else {
                        SyntaxMultiplier::Hash
                    },
                }
            }
            _ => return None,
        };
        components.push(comp);
    }
    if components.is_empty() {
        None
    } else {
        Some(CssSyntaxDef::Components(components))
    }
}

#[inline]
fn is_css_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0C)
}

#[inline]
fn is_ident_start_char(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_' || !ch.is_ascii()
}

#[inline]
fn is_ident_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || !ch.is_ascii()
}

struct SyntaxStrCursor<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> SyntaxStrCursor<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn peek(&self) -> Option<char> {
        self.src[self.pos..]
            .chars()
            .next()
            .map(|c| if c == '\0' { '\u{FFFD}' } else { c })
    }

    fn peek_at(&self, n: usize) -> Option<char> {
        self.src[self.pos..]
            .chars()
            .nth(n)
            .map(|c| if c == '\0' { '\u{FFFD}' } else { c })
    }

    fn bump(&mut self) -> Option<char> {
        let raw = self.src[self.pos..].chars().next()?;
        self.pos += raw.len_utf8();
        Some(if raw == '\0' { '\u{FFFD}' } else { raw })
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && is_css_ws(self.bytes[self.pos]) {
            self.pos += 1;
        }
    }

    fn is_valid_escape_at(&self, offset: usize) -> bool {
        let rest = &self.src[offset..];
        let mut chars = rest.chars();
        if chars.next() != Some('\\') {
            return false;
        }
        !matches!(chars.next(), None | Some('\n' | '\r' | '\x0C'))
    }

    fn starts_ident(&self) -> bool {
        match self.peek() {
            Some('-') => match self.peek_at(1) {
                Some('-') => true,
                Some(c) if is_ident_start_char(c) => true,
                Some('\\') => self.is_valid_escape_at(self.pos + 1),
                _ => false,
            },
            Some('\\') => self.is_valid_escape_at(self.pos),
            Some(c) => is_ident_start_char(c),
            None => false,
        }
    }

    fn consume_escape(&mut self) -> Option<char> {
        let first = self.bump()?;
        if matches!(first, '\n' | '\r' | '\x0C') {
            return None;
        }
        if first.is_ascii_hexdigit() {
            let mut val: u32 = first.to_digit(16)?;
            for _ in 0..5 {
                let Some(next) = self.peek() else {
                    break;
                };
                if let Some(d) = next.to_digit(16) {
                    val = val * 16 + d;
                    self.bump();
                } else {
                    break;
                }
            }
            // CSS Syntax 3：十六进制转义后的单个空白（含 CRLF）被消费。
            if let Some(ws) = self.peek()
                && matches!(ws, ' ' | '\t' | '\n' | '\r' | '\x0C')
            {
                self.bump();
                if ws == '\r' && self.peek() == Some('\n') {
                    self.bump();
                }
            }
            if val == 0 || (0xD800..=0xDFFF).contains(&val) || val > 0x10_FFFF {
                Some('\u{FFFD}')
            } else {
                Some(char::from_u32(val).unwrap_or('\u{FFFD}'))
            }
        } else {
            Some(first)
        }
    }

    fn consume_ident(&mut self) -> Option<String> {
        if !self.starts_ident() {
            return None;
        }
        let mut out = String::new();
        while let Some(ch) = self.peek() {
            if ch == '\\' {
                if !self.is_valid_escape_at(self.pos) {
                    return None;
                }
                self.bump();
                out.push(self.consume_escape()?);
            } else if is_ident_char(ch) {
                self.bump();
                out.push(ch);
            } else {
                break;
            }
        }
        if out.is_empty() { None } else { Some(out) }
    }
}

/// 按 CSS Properties & Values Level 1 码点规则解析 `@property` `syntax` 描述符字符串。
///
/// 不剥离 CSS 注释（因此 `"/*c*/ <length>"` 与 `"<length>/*c*/+"` 均返回 `None`），
/// 同时按 CSS 标识符转义规则正确解码 `foo\|bar`、`foo\+`、`foo\#`、`\<length\>`、`\*`、
/// `foo\61 ` 与 `foo\ bar`，且要求乘数 `+`/`#` 紧接组件之后不得间隔空白。
pub fn parse_syntax_string(raw: &str, allow_url: bool) -> Option<CssSyntaxDef> {
    let mut cur = SyntaxStrCursor::new(raw);
    cur.skip_ws();
    cur.peek()?;
    if cur.peek() == Some('*') {
        cur.bump();
        cur.skip_ws();
        return cur.peek().is_none().then_some(CssSyntaxDef::Universal);
    }

    let mut components = Vec::new();
    loop {
        cur.skip_ws();
        let data_type = match cur.peek()? {
            '<' => {
                cur.bump();
                let start = cur.pos;
                while let Some(b) = cur.bytes.get(cur.pos).copied() {
                    if b.is_ascii_lowercase() || b == b'-' {
                        cur.pos += 1;
                    } else {
                        break;
                    }
                }
                let name = &cur.src[start..cur.pos];
                if cur.bump() != Some('>') {
                    return None;
                }
                parse_data_type_name(name, allow_url)?
            }
            _ => {
                let ident = cur.consume_ident()?;
                if is_forbidden_syntax_ident(&ident) {
                    return None;
                }
                SyntaxDataType::LiteralIdent(ident)
            }
        };

        let multiplier = match cur.peek() {
            Some('+') => {
                cur.bump();
                SyntaxMultiplier::Plus
            }
            Some('#') => {
                cur.bump();
                SyntaxMultiplier::Hash
            }
            _ => SyntaxMultiplier::Single,
        };
        if data_type == SyntaxDataType::TransformList && multiplier != SyntaxMultiplier::Single {
            return None;
        }
        components.push(SyntaxComponent {
            data_type,
            multiplier,
        });

        cur.skip_ws();
        match cur.peek() {
            None => break,
            Some('|') => {
                cur.bump();
            }
            Some(_) => return None,
        }
    }

    if components.is_empty() {
        None
    } else {
        Some(CssSyntaxDef::Components(components))
    }
}
