//! `@property` 零克隆借用语法视图、单次词法化初始值事实与有界诊断摘要。
//!
//! 供 `property_syntax` 在 `CURRENT` / `FULL_CASCADE` 构表与运行期校验间复用，
//! 彻底消除多分支 `Union` 的深拷贝、急切 `Debug` 格式化放大与 `O(|Union| × |raw_init|)` 重复分词。

use std::borrow::Cow;

use zenui_css_value_parse::lexer::{CssToken, tokenize};
#[cfg(feature = "runtime-css")]
use zenui_css_value_parse::property_syntax::SyntaxDataType;
use zenui_css_value_parse::property_syntax::SyntaxMultiplier;

use super::super::sheet::PropertySyntax;

/// 零克隆借用视图：同时覆盖 `ParsedPropertySyntax` 与 `PropertySyntax`，消除校验期深拷贝。
#[derive(Clone, Copy)]
pub(super) enum SyntaxDataTypeRef<'a> {
    Length,
    Percentage,
    LengthPercentage,
    Color,
    Number,
    Integer,
    Angle,
    Time,
    Resolution,
    CustomIdent,
    String,
    Url,
    Image,
    TransformFunction,
    TransformList,
    LiteralIdent(&'a str),
}

#[derive(Clone, Copy)]
pub(super) struct SyntaxComponentRef<'a> {
    pub(super) data_type: SyntaxDataTypeRef<'a>,
    pub(super) multiplier: SyntaxMultiplier,
}

impl SyntaxComponentRef<'_> {
    /// 为 45 种内置 `(type, multiplier)` 组合分配 `0..45` 唯一位掩码，供多分支 `Union` 去重，
    /// 保证每个内置组合在单次校验中最多求值一次（`LiteralIdent` 走 O(1) `RawInitFacts`）。
    #[inline]
    pub(super) const fn typed_dedup_bit(self) -> Option<u64> {
        let dt_idx: u32 = match self.data_type {
            SyntaxDataTypeRef::Length => 0,
            SyntaxDataTypeRef::Percentage => 1,
            SyntaxDataTypeRef::LengthPercentage => 2,
            SyntaxDataTypeRef::Color => 3,
            SyntaxDataTypeRef::Number => 4,
            SyntaxDataTypeRef::Integer => 5,
            SyntaxDataTypeRef::Angle => 6,
            SyntaxDataTypeRef::Time => 7,
            SyntaxDataTypeRef::Resolution => 8,
            SyntaxDataTypeRef::CustomIdent => 9,
            SyntaxDataTypeRef::String => 10,
            SyntaxDataTypeRef::Url => 11,
            SyntaxDataTypeRef::Image => 12,
            SyntaxDataTypeRef::TransformFunction => 13,
            SyntaxDataTypeRef::TransformList => 14,
            SyntaxDataTypeRef::LiteralIdent(_) => return None,
        };
        let mult_idx: u32 = match self.multiplier {
            SyntaxMultiplier::Single => 0,
            SyntaxMultiplier::Plus => 1,
            SyntaxMultiplier::Hash => 2,
        };
        Some(1u64 << (dt_idx * 3 + mult_idx))
    }
}

/// 零堆分配栈上 ASCII 小写折叠：仅接受长度 `<= N` 的纯 ASCII 标识符，供热路径函数名匹配复用。
#[inline]
pub(crate) fn ascii_lower_stack<'b, const N: usize>(
    s: &str,
    buf: &'b mut [u8; N],
) -> Option<&'b str> {
    if s.len() > N || !s.is_ascii() {
        return None;
    }
    for (dst, &b) in buf.iter_mut().zip(s.as_bytes()) {
        *dst = b.to_ascii_lowercase();
    }
    std::str::from_utf8(&buf[..s.len()]).ok()
}

impl<'a> SyntaxDataTypeRef<'a> {
    #[cfg(feature = "runtime-css")]
    pub(super) fn from_owned(dt: &'a SyntaxDataType) -> Self {
        match dt {
            SyntaxDataType::Length => Self::Length,
            SyntaxDataType::Percentage => Self::Percentage,
            SyntaxDataType::LengthPercentage => Self::LengthPercentage,
            SyntaxDataType::Color => Self::Color,
            SyntaxDataType::Number => Self::Number,
            SyntaxDataType::Integer => Self::Integer,
            SyntaxDataType::Angle => Self::Angle,
            SyntaxDataType::Time => Self::Time,
            SyntaxDataType::Resolution => Self::Resolution,
            SyntaxDataType::CustomIdent => Self::CustomIdent,
            SyntaxDataType::String => Self::String,
            SyntaxDataType::Url => Self::Url,
            SyntaxDataType::Image => Self::Image,
            SyntaxDataType::TransformFunction => Self::TransformFunction,
            SyntaxDataType::TransformList => Self::TransformList,
            SyntaxDataType::LiteralIdent(s) => Self::LiteralIdent(s.as_str()),
        }
    }

    pub(super) fn from_public_atom(atom: &'a PropertySyntax) -> Option<Self> {
        Some(match atom {
            PropertySyntax::Length => Self::Length,
            PropertySyntax::Percentage => Self::Percentage,
            PropertySyntax::LengthPercentage => Self::LengthPercentage,
            PropertySyntax::Color => Self::Color,
            PropertySyntax::Number => Self::Number,
            PropertySyntax::Integer => Self::Integer,
            PropertySyntax::Angle => Self::Angle,
            PropertySyntax::Time => Self::Time,
            PropertySyntax::Resolution => Self::Resolution,
            PropertySyntax::CustomIdent => Self::CustomIdent,
            PropertySyntax::StringVal => Self::String,
            PropertySyntax::Url => Self::Url,
            PropertySyntax::Image => Self::Image,
            PropertySyntax::TransformFunction => Self::TransformFunction,
            PropertySyntax::TransformList => Self::TransformList,
            PropertySyntax::Ident(s) => {
                if s.is_empty()
                    || (s.len() <= 16
                        && matches!(
                            s.to_ascii_lowercase().as_str(),
                            "initial" | "inherit" | "unset" | "revert" | "revert-layer" | "default"
                        ))
                {
                    return None;
                }
                Self::LiteralIdent(s.as_str())
            }
            PropertySyntax::Universal
            | PropertySyntax::Union(_)
            | PropertySyntax::Multiplier(_, _) => return None,
        })
    }
}

/// 单次词法化 `raw_init` 产出的只读词法事实，供多分支 `Union` O(1) 复用，
/// 彻底消除 `O(|Union| × |raw_init|)` 重复分词放大。
pub(super) struct RawInitFacts {
    pub(super) top_level_numbers_are_ints: bool,
    single_ident: Option<String>,
    plus_uniform_ident: Option<String>,
    hash_uniform_ident: Option<String>,
}

impl RawInitFacts {
    pub(super) fn from_raw(raw: &str) -> Self {
        let Ok(tokens) = tokenize(raw) else {
            return Self {
                top_level_numbers_are_ints: false,
                single_ident: None,
                plus_uniform_ident: None,
                hash_uniform_ident: None,
            };
        };
        let mut depth = 0usize;
        let mut top_ints = true;
        let mut non_ws_count = 0usize;
        let mut first_ident: Option<&str> = None;
        let mut all_same_ident = true;
        let mut hash_valid = true;
        let mut expect_ident = true;

        for tok in &tokens {
            match &tok.token {
                CssToken::Whitespace => continue,
                CssToken::LeftParen
                | CssToken::Function(_)
                | CssToken::LeftBracket
                | CssToken::LeftBrace => {
                    depth += 1;
                    all_same_ident = false;
                    hash_valid = false;
                }
                CssToken::RightParen | CssToken::RightBracket | CssToken::RightBrace => {
                    depth = depth.saturating_sub(1);
                    all_same_ident = false;
                    hash_valid = false;
                }
                CssToken::Number { is_int: false, .. } if depth == 0 => {
                    top_ints = false;
                    all_same_ident = false;
                    hash_valid = false;
                }
                CssToken::Ident(s) => {
                    if non_ws_count == 0 {
                        first_ident = Some(s.as_str());
                    } else if first_ident != Some(s.as_str()) {
                        all_same_ident = false;
                        hash_valid = false;
                    }
                    if !expect_ident {
                        hash_valid = false;
                    }
                    expect_ident = false;
                }
                CssToken::Comma => {
                    all_same_ident = false;
                    if expect_ident {
                        hash_valid = false;
                    }
                    expect_ident = true;
                }
                _ => {
                    all_same_ident = false;
                    hash_valid = false;
                }
            }
            non_ws_count += 1;
        }
        let single_ident = if non_ws_count == 1 && all_same_ident {
            first_ident.map(str::to_owned)
        } else {
            None
        };
        let plus_uniform_ident = if non_ws_count >= 1 && all_same_ident {
            first_ident.map(str::to_owned)
        } else {
            None
        };
        let hash_uniform_ident = if non_ws_count >= 1 && hash_valid && !expect_ident {
            first_ident.map(str::to_owned)
        } else {
            None
        };
        Self {
            top_level_numbers_are_ints: top_ints,
            single_ident,
            plus_uniform_ident,
            hash_uniform_ident,
        }
    }

    pub(super) fn matches_literal_ident(
        &self,
        expected: &str,
        multiplier: SyntaxMultiplier,
    ) -> bool {
        match multiplier {
            SyntaxMultiplier::Single => self.single_ident.as_deref() == Some(expected),
            SyntaxMultiplier::Plus => self.plus_uniform_ident.as_deref() == Some(expected),
            SyntaxMultiplier::Hash => self.hash_uniform_ident.as_deref() == Some(expected),
        }
    }
}

pub(super) fn visit_public_syntax_components<'a>(
    syntax: &'a PropertySyntax,
    mut on_comp: impl FnMut(SyntaxComponentRef<'a>) -> bool,
) -> Option<bool> {
    let mut stack = vec![std::slice::from_ref(syntax)];
    let mut count = 0usize;
    let mut matched = false;
    let mut seen_typed: u64 = 0;
    while let Some(slice) = stack.pop() {
        let Some((node, rest)) = slice.split_first() else {
            continue;
        };
        if !rest.is_empty() {
            stack.push(rest);
        }
        match node {
            PropertySyntax::Union(branches) => {
                if branches.is_empty() {
                    return None;
                }
                stack.push(branches.as_slice());
            }
            PropertySyntax::Multiplier(inner, sep) => {
                let multiplier = match sep {
                    '+' => SyntaxMultiplier::Plus,
                    '#' => SyntaxMultiplier::Hash,
                    _ => return None,
                };
                let data_type = SyntaxDataTypeRef::from_public_atom(inner)?;
                if matches!(data_type, SyntaxDataTypeRef::TransformList) {
                    return None;
                }
                count += 1;
                let comp = SyntaxComponentRef {
                    data_type,
                    multiplier,
                };
                if !matched {
                    let should_eval = comp.typed_dedup_bit().is_none_or(|bit| {
                        let fresh = (seen_typed & bit) == 0;
                        seen_typed |= bit;
                        fresh
                    });
                    if should_eval && on_comp(comp) {
                        matched = true;
                    }
                }
            }
            PropertySyntax::Universal => return None,
            atom => {
                let data_type = SyntaxDataTypeRef::from_public_atom(atom)?;
                count += 1;
                let comp = SyntaxComponentRef {
                    data_type,
                    multiplier: SyntaxMultiplier::Single,
                };
                if !matched {
                    let should_eval = comp.typed_dedup_bit().is_none_or(|bit| {
                        let fresh = (seen_typed & bit) == 0;
                        seen_typed |= bit;
                        fresh
                    });
                    if should_eval && on_comp(comp) {
                        matched = true;
                    }
                }
            }
        }
    }
    if count == 0 { None } else { Some(matched) }
}

pub(crate) fn truncate_diag_text(s: &str, max_bytes: usize) -> Cow<'_, str> {
    if s.len() <= max_bytes {
        Cow::Borrowed(s)
    } else {
        let mut end = max_bytes;
        while end > 0 && !s.is_char_boundary(end) {
            end -= 1;
        }
        Cow::Owned(format!("{}...", &s[..end]))
    }
}

pub(super) fn summarize_public_syntax_for_diag(syntax: &PropertySyntax) -> String {
    match syntax {
        PropertySyntax::Universal => "*".to_owned(),
        PropertySyntax::Union(branches) => format!("Union({} branches)", branches.len()),
        PropertySyntax::Ident(s) => format!("Ident({:?})", truncate_diag_text(s, 64)),
        PropertySyntax::Multiplier(inner, m) => match inner.as_ref() {
            PropertySyntax::Ident(s) => format!("Ident({:?}){m}", truncate_diag_text(s, 64)),
            other => format!("{other:?}{m}"),
        },
        other => format!("{other:?}"),
    }
}

/// 检测记号流中是否含仅依赖本元素 `font-size` 的字体相对长度单位（`em`/`ex`/`ch`/`cap`/`ic`）。
pub(crate) fn contains_font_relative_unit(raw: &str) -> bool {
    let Ok(tokens) = tokenize(raw) else {
        return false;
    };
    tokens.iter().any(|t| {
        matches!(
            &t.token,
            CssToken::Dimension { unit, .. }
                if ["em", "ex", "ch", "cap", "ic"]
                    .iter()
                    .any(|u| unit.eq_ignore_ascii_case(u))
        )
    })
}

/// 检测记号流中是否含依赖 `:root` 计算 `font-size` 的根字体相对长度单位（`rem`/`rex`/`rch`/`rcap`/`ric`）。
pub(crate) fn contains_root_font_relative_unit(raw: &str) -> bool {
    let Ok(tokens) = tokenize(raw) else {
        return false;
    };
    tokens.iter().any(|t| {
        matches!(
            &t.token,
            CssToken::Dimension { unit, .. }
                if ["rem", "rex", "rch", "rcap", "ric"]
                    .iter()
                    .any(|u| unit.eq_ignore_ascii_case(u))
        )
    })
}

/// 检测记号流中是否含依赖本元素计算 `line-height` 的 `lh` 单位。
pub(crate) fn contains_lh_unit(raw: &str) -> bool {
    let Ok(tokens) = tokenize(raw) else {
        return false;
    };
    tokens.iter().any(|t| {
        matches!(
            &t.token,
            CssToken::Dimension { unit, .. } if unit.eq_ignore_ascii_case("lh")
        )
    })
}

/// 检测记号流中是否含依赖根元素计算 `line-height` 的 `rlh` 单位。
pub(crate) fn contains_rlh_unit(raw: &str) -> bool {
    let Ok(tokens) = tokenize(raw) else {
        return false;
    };
    tokens.iter().any(|t| {
        matches!(
            &t.token,
            CssToken::Dimension { unit, .. } if unit.eq_ignore_ascii_case("rlh")
        )
    })
}

/// 检测记号流中是否包含依赖使用态 `color-scheme` 的表达式（`light-dark(` 或系统色关键字）。
pub(crate) fn contains_light_dark_fn(raw: &str) -> bool {
    let Ok(tokens) = tokenize(raw) else {
        return false;
    };
    tokens.iter().any(|t| match &t.token {
        CssToken::Function(name) => name.eq_ignore_ascii_case("light-dark"),
        CssToken::Ident(name) => {
            zenui_css_value_parse::value::SystemColor::from_css(name).is_some()
                || name.eq_ignore_ascii_case("-webkit-link")
                || name.eq_ignore_ascii_case("-webkit-activelink")
        }
        _ => false,
    })
}

/// 判定原始文本是否为单个严格 `<integer>` 记号（拒绝 `1.0`、`1e2` 等非整数词法）。
pub(crate) fn is_strict_integer_raw(raw: &str) -> bool {
    let Ok(tokens) = tokenize(raw) else {
        return false;
    };
    let mut non_ws = tokens
        .iter()
        .filter(|t| !matches!(t.token, CssToken::Whitespace));
    let Some(first) = non_ws.next() else {
        return false;
    };
    if non_ws.next().is_some() {
        return false;
    }
    matches!(first.token, CssToken::Number { is_int: true, .. })
}
