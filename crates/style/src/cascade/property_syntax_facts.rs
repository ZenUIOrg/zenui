//! `@property` 零克隆借用语法视图、单次词法化初始值事实与有界诊断摘要。
//!
//! 供 `property_syntax` 在 `CURRENT` / `FULL_CASCADE` 构表与运行期校验间复用，
//! 彻底消除多分支 `Union` 的深拷贝、急切 `Debug` 格式化放大与 `O(|Union| × |raw_init|)` 重复分词。

use std::borrow::Cow;

use zenui_css::lexer::{CssToken, tokenize};
use zenui_css::property_syntax::{SyntaxDataType, SyntaxMultiplier};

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

impl<'a> SyntaxDataTypeRef<'a> {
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
    let mut stack = vec![syntax];
    let mut count = 0usize;
    let mut matched = false;
    while let Some(node) = stack.pop() {
        match node {
            PropertySyntax::Union(branches) => {
                if branches.is_empty() {
                    return None;
                }
                for branch in branches.iter().rev() {
                    stack.push(branch);
                }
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
                if !matched
                    && on_comp(SyntaxComponentRef {
                        data_type,
                        multiplier,
                    })
                {
                    matched = true;
                }
            }
            PropertySyntax::Universal => return None,
            atom => {
                let data_type = SyntaxDataTypeRef::from_public_atom(atom)?;
                count += 1;
                if !matched
                    && on_comp(SyntaxComponentRef {
                        data_type,
                        multiplier: SyntaxMultiplier::Single,
                    })
                {
                    matched = true;
                }
            }
        }
    }
    if count == 0 { None } else { Some(matched) }
}

pub(super) fn truncate_diag_text(s: &str, max_bytes: usize) -> Cow<'_, str> {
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
