//! `@property` 零克隆借用语法视图、单次词法化初始值事实与有界诊断摘要。
//!
//! 供 `property_syntax` 在 `CURRENT` / `FULL_CASCADE` 构表与运行期校验间复用，
//! 彻底消除多分支 `Union` 的深拷贝、急切 `Debug` 格式化放大与 `O(|Union| × |raw_init|)` 重复分词。

#[cfg(feature = "runtime-css")]
use zenui_css_ir::property_syntax::SyntaxDataType;
use zenui_css_ir::property_syntax::SyntaxMultiplier;
#[cfg(not(feature = "runtime-css"))]
use zenui_css_ir::value::{CalcExpr, CalcMathArg, CssColor, CssValue, Unit};
#[cfg(feature = "runtime-css")]
use zenui_css_value_parse::lexer::{CssToken, tokenize};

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
        #[cfg(feature = "runtime-css")]
        {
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
        #[cfg(not(feature = "runtime-css"))]
        {
            Self::from_raw_static(raw)
        }
    }

    #[cfg(not(feature = "runtime-css"))]
    fn from_raw_static(raw: &str) -> Self {
        use super::super::capability_calc::top_level_numbers_are_integers;
        use super::super::value_helpers::{
            scan_css_ident_decoded, starts_css_ident, starts_css_number,
        };

        let top_ints = top_level_numbers_are_integers(raw);
        let bytes = raw.as_bytes();
        let mut i = 0usize;
        let mut non_ws_count = 0usize;
        let mut first_ident: Option<String> = None;
        let mut all_same_ident = true;
        let mut hash_valid = true;
        let mut expect_ident = true;

        while i < bytes.len() {
            let b = bytes[i];
            if b.is_ascii_whitespace() {
                i += 1;
                continue;
            }
            if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = if i + 1 < bytes.len() {
                    i + 2
                } else {
                    bytes.len()
                };
                continue;
            }
            if b == b',' {
                all_same_ident = false;
                if expect_ident {
                    hash_valid = false;
                }
                expect_ident = true;
                non_ws_count += 1;
                i += 1;
                continue;
            }
            if !starts_css_number(bytes, i) && starts_css_ident(bytes, i) {
                let start = i;
                let mut buf = [0u8; 64];
                let (next_i, decoded_len) = scan_css_ident_decoded(bytes, i, &mut buf);
                if next_i < bytes.len() && bytes[next_i] == b'(' {
                    all_same_ident = false;
                    hash_valid = false;
                    break;
                }
                let ident_str = if let Some(n) = decoded_len
                    && let Ok(s) = std::str::from_utf8(&buf[..n])
                {
                    s.to_owned()
                } else {
                    raw[start..next_i].to_owned()
                };
                if non_ws_count == 0 {
                    first_ident = Some(ident_str);
                } else if first_ident.as_deref() != Some(ident_str.as_str()) {
                    all_same_ident = false;
                    hash_valid = false;
                }
                if !expect_ident {
                    hash_valid = false;
                }
                expect_ident = false;
                non_ws_count += 1;
                i = next_i;
                continue;
            }
            all_same_ident = false;
            hash_valid = false;
            non_ws_count += 1;
            break;
        }
        let single_ident = if non_ws_count == 1 && all_same_ident {
            first_ident.clone()
        } else {
            None
        };
        let plus_uniform_ident = if non_ws_count >= 1 && all_same_ident {
            first_ident.clone()
        } else {
            None
        };
        let hash_uniform_ident = if non_ws_count >= 1 && hash_valid && !expect_ident {
            first_ident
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

    #[cfg(not(feature = "runtime-css"))]
    pub(super) fn single_ident_ref(&self) -> Option<&str> {
        self.single_ident.as_deref()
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

pub(crate) use super::super::value_helpers::truncate_diag_text;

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
#[cfg(feature = "runtime-css")]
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
#[cfg(feature = "runtime-css")]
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
#[cfg(feature = "runtime-css")]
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
#[cfg(feature = "runtime-css")]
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
#[cfg(feature = "runtime-css")]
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

/// 纯静态模式：迭代检测 `CssValue` AST 中是否含满足谓词的单位或依赖 `color-scheme` 的节点。
#[cfg(not(feature = "runtime-css"))]
fn ast_any_unit(root: &CssValue, pred: fn(&Unit) -> bool) -> bool {
    enum Node<'a> {
        Val(&'a CssValue),
        Calc(&'a CalcExpr),
    }
    let mut stack = vec![Node::Val(root)];
    while let Some(node) = stack.pop() {
        match node {
            Node::Val(v) => match v {
                CssValue::Dimension { unit, .. } => {
                    if pred(unit) {
                        return true;
                    }
                }
                CssValue::Calc(e) => stack.push(Node::Calc(e)),
                CssValue::List { items, .. } | CssValue::Function { args: items, .. } => {
                    for it in items {
                        stack.push(Node::Val(it));
                    }
                }
                CssValue::ParenBlock(i) | CssValue::BracketBlock(i) => stack.push(Node::Val(i)),
                CssValue::Color(CssColor::Rgb { r, g, b, alpha }) => {
                    stack.push(Node::Val(r));
                    stack.push(Node::Val(g));
                    stack.push(Node::Val(b));
                    if let Some(a) = alpha.as_deref() {
                        stack.push(Node::Val(a));
                    }
                }
                CssValue::Color(CssColor::Hsl { h, s, l, alpha, .. }) => {
                    stack.push(Node::Val(h));
                    stack.push(Node::Val(s));
                    stack.push(Node::Val(l));
                    if let Some(a) = alpha.as_deref() {
                        stack.push(Node::Val(a));
                    }
                }
                CssValue::Color(CssColor::Oklch { l, c, h, alpha }) => {
                    stack.push(Node::Val(l));
                    stack.push(Node::Val(c));
                    stack.push(Node::Val(h));
                    if let Some(a) = alpha.as_deref() {
                        stack.push(Node::Val(a));
                    }
                }
                CssValue::Color(CssColor::ColorMix { left, right, .. }) => {
                    stack.push(Node::Val(&left.color));
                    stack.push(Node::Val(&right.color));
                    if let Some(p) = &left.percentage {
                        stack.push(Node::Val(p));
                    }
                    if let Some(p) = &right.percentage {
                        stack.push(Node::Val(p));
                    }
                }
                _ => {}
            },
            Node::Calc(e) => match e {
                CalcExpr::Dimension { unit, .. } => {
                    if pred(unit) {
                        return true;
                    }
                }
                CalcExpr::Neg(a) => stack.push(Node::Calc(a)),
                CalcExpr::Add(a, b)
                | CalcExpr::Sub(a, b)
                | CalcExpr::Mul(a, b)
                | CalcExpr::Div(a, b) => {
                    stack.push(Node::Calc(a));
                    stack.push(Node::Calc(b));
                }
                CalcExpr::Min(xs) | CalcExpr::Max(xs) => {
                    for x in xs {
                        stack.push(Node::Calc(x));
                    }
                }
                CalcExpr::Clamp(a, b, c) => {
                    stack.push(Node::Calc(a));
                    stack.push(Node::Calc(b));
                    stack.push(Node::Calc(c));
                }
                CalcExpr::MathFn { args, .. } => {
                    for a in args {
                        if let CalcMathArg::Expr(ex) = a {
                            stack.push(Node::Calc(ex));
                        }
                    }
                }
                _ => {}
            },
        }
    }
    false
}

#[cfg(not(feature = "runtime-css"))]
pub(crate) fn ast_contains_font_relative_unit(v: &CssValue) -> bool {
    ast_any_unit(v, |u| {
        matches!(u, Unit::Em | Unit::Ex | Unit::Ch | Unit::Cap | Unit::Ic)
    })
}

#[cfg(not(feature = "runtime-css"))]
pub(crate) fn ast_contains_root_font_relative_unit(v: &CssValue) -> bool {
    ast_any_unit(v, |u| {
        matches!(u, Unit::Rem)
            || matches!(
                u,
                Unit::Other(s) if matches!(
                    s.to_ascii_lowercase().as_str(),
                    "rex" | "rch" | "rcap" | "ric"
                )
            )
    })
}

#[cfg(not(feature = "runtime-css"))]
pub(crate) fn ast_contains_lh_unit(v: &CssValue) -> bool {
    ast_any_unit(v, |u| matches!(u, Unit::Lh))
}

#[cfg(not(feature = "runtime-css"))]
pub(crate) fn ast_contains_rlh_unit(v: &CssValue) -> bool {
    ast_any_unit(v, |u| matches!(u, Unit::Rlh))
}

#[cfg(not(feature = "runtime-css"))]
pub(crate) fn ast_contains_light_dark_fn(root: &CssValue) -> bool {
    let mut stack = vec![root];
    while let Some(v) = stack.pop() {
        match v {
            CssValue::Color(CssColor::System { .. } | CssColor::WebkitLink { .. }) => return true,
            CssValue::Function { name, args } => {
                if name.eq_ignore_ascii_case("light-dark") {
                    return true;
                }
                stack.extend(args.iter());
            }
            CssValue::List { items, .. } => stack.extend(items.iter()),
            CssValue::ParenBlock(i) | CssValue::BracketBlock(i) => stack.push(i),
            CssValue::Color(CssColor::ColorMix { left, right, .. }) => {
                stack.push(&left.color);
                stack.push(&right.color);
            }
            _ => {}
        }
    }
    false
}

/// 判定原始文本是否为单个严格 `<integer>` 记号（拒绝 `1.0`、`1e2` 等非整数词法）。
pub(crate) use super::super::value_helpers::is_strict_integer_raw;

fn is_transform_angle_arg(v: &zenui_css_ir::value::CssValue) -> bool {
    super::super::capability_calc::is_angle_value(v)
        || matches!(v, zenui_css_ir::value::CssValue::Number(n) if *n == 0.0)
}

pub(crate) fn is_s01_2d_transform_fn(v: &zenui_css_ir::value::CssValue) -> bool {
    use super::super::capability_calc::{
        is_finite_number, is_length_percentage, is_number_or_percentage,
    };
    let zenui_css_ir::value::CssValue::Function { name, args } = v else {
        return false;
    };
    let mut buf = [0u8; 16];
    let Some(lower) = ascii_lower_stack(name, &mut buf) else {
        return false;
    };
    match lower {
        "translate" => (1..=2).contains(&args.len()) && args.iter().all(is_length_percentage),
        "translatex" | "translatey" => args.len() == 1 && is_length_percentage(&args[0]),
        "scale" => (1..=2).contains(&args.len()) && args.iter().all(is_number_or_percentage),
        "scalex" | "scaley" => args.len() == 1 && is_number_or_percentage(&args[0]),
        "rotate" | "rotatez" => args.len() == 1 && is_transform_angle_arg(&args[0]),
        "skew" => (1..=2).contains(&args.len()) && args.iter().all(is_transform_angle_arg),
        "skewx" | "skewy" => args.len() == 1 && is_transform_angle_arg(&args[0]),
        "matrix" => args.len() == 6 && args.iter().all(is_finite_number),
        _ => false,
    }
}

pub(crate) fn is_3d_transform_fn(v: &zenui_css_ir::value::CssValue) -> bool {
    use super::super::capability_calc::{
        is_finite_number, is_length_percentage, is_length_value, is_non_negative_length_value,
        is_number_or_percentage,
    };
    let zenui_css_ir::value::CssValue::Function { name, args } = v else {
        return false;
    };
    let mut buf = [0u8; 16];
    let Some(lower) = ascii_lower_stack(name, &mut buf) else {
        return false;
    };
    match lower {
        "translatez" => args.len() == 1 && is_length_value(&args[0]),
        "translate3d" => {
            args.len() == 3
                && is_length_percentage(&args[0])
                && is_length_percentage(&args[1])
                && is_length_value(&args[2])
        }
        "scalez" => args.len() == 1 && is_number_or_percentage(&args[0]),
        "scale3d" => args.len() == 3 && args.iter().all(is_number_or_percentage),
        "rotatex" | "rotatey" => args.len() == 1 && is_transform_angle_arg(&args[0]),
        "rotate3d" => {
            args.len() == 4
                && args[..3].iter().all(is_finite_number)
                && is_transform_angle_arg(&args[3])
        }
        "matrix3d" => args.len() == 16 && args.iter().all(is_finite_number),
        "perspective" => {
            args.len() == 1
                && (matches!(&args[0], zenui_css_ir::value::CssValue::Ident(s) if s.eq_ignore_ascii_case("none"))
                    || is_non_negative_length_value(&args[0]))
        }
        _ => false,
    }
}

pub(crate) fn is_any_2d_transform_fn(v: &zenui_css_ir::value::CssValue) -> bool {
    is_s01_2d_transform_fn(v)
}

pub(crate) fn is_any_transform_fn(v: &zenui_css_ir::value::CssValue) -> bool {
    is_any_2d_transform_fn(v) || is_3d_transform_fn(v)
}

pub(super) fn matches_transform_component_ref(
    comp: SyntaxComponentRef<'_>,
    v: &zenui_css_ir::value::CssValue,
    pred: fn(&zenui_css_ir::value::CssValue) -> bool,
) -> bool {
    use zenui_css_ir::value::{CssValue, ListSeparator};
    let check_single = |item: &CssValue| match comp.data_type {
        SyntaxDataTypeRef::TransformFunction => pred(item),
        SyntaxDataTypeRef::TransformList => match item {
            CssValue::List {
                separator: ListSeparator::Space,
                items,
            } => !items.is_empty() && items.iter().all(pred),
            other => pred(other),
        },
        _ => false,
    };
    match comp.multiplier {
        SyntaxMultiplier::Single => check_single(v),
        SyntaxMultiplier::Plus => match v {
            CssValue::List {
                separator: ListSeparator::Space,
                items,
            } => !items.is_empty() && items.iter().all(check_single),
            CssValue::List {
                separator: ListSeparator::Comma,
                ..
            }
            | CssValue::Empty => false,
            other => check_single(other),
        },
        SyntaxMultiplier::Hash => match v {
            CssValue::List {
                separator: ListSeparator::Comma,
                items,
            } => !items.is_empty() && items.iter().all(check_single),
            CssValue::Empty => false,
            other => check_single(other),
        },
    }
}

pub(super) fn value_contains_transform_kind(
    v: &zenui_css_ir::value::CssValue,
    pred: fn(&zenui_css_ir::value::CssValue) -> bool,
) -> bool {
    let mut stack = vec![v];
    while let Some(node) = stack.pop() {
        match node {
            zenui_css_ir::value::CssValue::List { items, .. } => stack.extend(items.iter()),
            other => {
                if pred(other) {
                    return true;
                }
            }
        }
    }
    false
}
