//! ZCS1 / ZCI1 二进制载荷的 zenui-css AST（选择器、条件与 CSS 值）定界解码子模块。
//!
//! - `CssValue` / `CssColor` / `CalcExpr` 全程采用显式迭代工作栈，零调用栈递归、无栈溢出风险；
//! - 选择器、条件与 `@property` 语法仅在真正递归 AST 边递增逻辑深度，严格覆盖 `zenui-css`
//!   解析器接受的全部上限；
//! - 每次字符串/集合/节点物化均向 [`BlobReader::charge_bytes`] 记账，阻断字符串表复用放大 OOM。

use std::sync::Arc;

use zenui_css::at_rule::{
    ContainerCondition, ContainerFeature, ContainerQuery, ContainerQueryList, MediaCondition,
    MediaFeature, MediaQuery, MediaQueryList, StyleCondition, StyleFeature, SupportsCondition,
};
use zenui_css::parser::RuleCondition;
use zenui_css::selector::{
    AnPlusB, AttrMatcher, AttributeSelector, ComplexSelector, CompoundSelector, ElementSelector,
    PseudoClass, PseudoElement, RelativeSelector, SelectorList, SimpleSelector,
};

use super::super::blob_codec::{
    BlobReader, MAX_BLOB_COLLECTION_LEN, MAX_CONDITION_NESTING_DEPTH, MAX_SELECTOR_NESTING_DEPTH,
    check_bounded_depth, u8_to_attr_case, u8_to_attr_ns, u8_to_combinator, u8_to_media_type,
    u8_to_range_op, u8_to_text_dir,
};
use super::super::sheet::SheetParseError;
use super::bad;
use super::val::read_css_value;

pub(super) fn read_conditions(
    r: &mut BlobReader<'_>,
    strings: &[&str],
) -> Result<Arc<[Arc<RuleCondition>]>, SheetParseError> {
    let count = r.read_count(MAX_BLOB_COLLECTION_LEN, 32)?;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let cond = match r.read_u8()? {
            0 => RuleCondition::Media(read_media_query_list(r, strings)?),
            1 => RuleCondition::Container(read_container_query_list(r, strings)?),
            2 => RuleCondition::Supports(read_supports_condition(r, strings, 0)?),
            3 => RuleCondition::StartingStyle,
            _ => return Err(bad("invalid RuleCondition tag in compiled style blob")),
        };
        out.push(Arc::new(cond));
    }
    Ok(Arc::from(out))
}

fn read_media_query_list(
    r: &mut BlobReader<'_>,
    strings: &[&str],
) -> Result<MediaQueryList, SheetParseError> {
    let count = r.read_count(zenui_css::at_rule::MAX_MEDIA_QUERIES_PER_LIST, 48)?;
    let mut queries = Vec::with_capacity(count);
    for _ in 0..count {
        let negated = r.read_bool()?;
        let media_type = match r.read_u8()? {
            0 => None,
            tag => Some(
                u8_to_media_type(tag - 1)
                    .ok_or_else(|| bad("invalid MediaType tag in compiled style blob"))?,
            ),
        };
        let condition = if r.read_bool()? {
            Some(read_media_condition(r, strings, 0)?)
        } else {
            None
        };
        // `features` 由 `condition` 前序遍历单源派生，杜绝伪造载荷让 `features` 与 `condition` 脱节。
        let features = extract_media_features(condition.as_ref(), r)?;
        queries.push(MediaQuery {
            negated,
            media_type,
            features,
            condition,
        });
    }
    Ok(MediaQueryList { queries })
}

fn extract_media_features(
    root: Option<&MediaCondition>,
    r: &mut BlobReader<'_>,
) -> Result<Vec<MediaFeature>, SheetParseError> {
    let Some(cond) = root else {
        return Ok(Vec::new());
    };
    let mut features = Vec::new();
    let mut stack = vec![cond];
    while let Some(node) = stack.pop() {
        match node {
            MediaCondition::Feature(feat) => {
                r.charge_bytes(48)?;
                features.push(feat.clone());
            }
            MediaCondition::GeneralEnclosed => {}
            MediaCondition::Not(inner) => stack.push(inner.as_ref()),
            MediaCondition::And(items) | MediaCondition::Or(items) => {
                for item in items.iter().rev() {
                    stack.push(item);
                }
            }
        }
    }
    Ok(features)
}

fn read_media_condition(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<MediaCondition, SheetParseError> {
    match r.read_u8()? {
        0 => Ok(MediaCondition::Feature(read_media_feature(r, strings)?)),
        1 => Ok(MediaCondition::GeneralEnclosed),
        2 => {
            let next = check_bounded_depth(depth, MAX_CONDITION_NESTING_DEPTH)?;
            Ok(MediaCondition::Not(Box::new(read_media_condition(
                r, strings, next,
            )?)))
        }
        3 => {
            let next = check_bounded_depth(depth, MAX_CONDITION_NESTING_DEPTH)?;
            let n = r.read_count(MAX_BLOB_COLLECTION_LEN, 32)?;
            if n == 0 {
                return Err(bad("empty MediaCondition::And in compiled style blob"));
            }
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                items.push(read_media_condition(r, strings, next)?);
            }
            Ok(MediaCondition::And(items))
        }
        4 => {
            let next = check_bounded_depth(depth, MAX_CONDITION_NESTING_DEPTH)?;
            let n = r.read_count(MAX_BLOB_COLLECTION_LEN, 32)?;
            if n == 0 {
                return Err(bad("empty MediaCondition::Or in compiled style blob"));
            }
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                items.push(read_media_condition(r, strings, next)?);
            }
            Ok(MediaCondition::Or(items))
        }
        _ => Err(bad("invalid MediaCondition tag in compiled style blob")),
    }
}

fn read_media_feature(
    r: &mut BlobReader<'_>,
    strings: &[&str],
) -> Result<MediaFeature, SheetParseError> {
    let tag = r.read_u8()?;
    let read_op = |r: &mut BlobReader<'_>| {
        u8_to_range_op(r.read_u8()?).ok_or_else(|| bad("invalid RangeOp tag"))
    };
    match tag {
        0 => Ok(MediaFeature::Width {
            op: read_op(r)?,
            value: read_css_value(r, strings)?,
        }),
        1 => Ok(MediaFeature::Height {
            op: read_op(r)?,
            value: read_css_value(r, strings)?,
        }),
        2 => Ok(MediaFeature::AspectRatio {
            op: read_op(r)?,
            value: read_css_value(r, strings)?,
        }),
        3 => Ok(MediaFeature::Resolution {
            op: read_op(r)?,
            value: read_css_value(r, strings)?,
        }),
        4 => Ok(MediaFeature::Color {
            op: read_op(r)?,
            value: read_css_value(r, strings)?,
        }),
        5 => Ok(MediaFeature::Monochrome {
            op: read_op(r)?,
            value: read_css_value(r, strings)?,
        }),
        6 => Ok(MediaFeature::ColorIndex {
            op: read_op(r)?,
            value: read_css_value(r, strings)?,
        }),
        7 => Ok(MediaFeature::DevicePixelRatio {
            op: read_op(r)?,
            value: read_css_value(r, strings)?,
        }),
        8 => Ok(MediaFeature::Orientation(r.read_owned_str(strings)?)),
        9 => Ok(MediaFeature::PrefersColorScheme(r.read_owned_str(strings)?)),
        10 => Ok(MediaFeature::PrefersReducedMotion(
            r.read_owned_str(strings)?,
        )),
        11 => Ok(MediaFeature::PrefersContrast(r.read_owned_str(strings)?)),
        12 => Ok(MediaFeature::ForcedColors(r.read_owned_str(strings)?)),
        13 => Ok(MediaFeature::Pointer(r.read_owned_str(strings)?)),
        14 => Ok(MediaFeature::AnyPointer(r.read_owned_str(strings)?)),
        15 => Ok(MediaFeature::Hover(r.read_owned_str(strings)?)),
        16 => Ok(MediaFeature::AnyHover(r.read_owned_str(strings)?)),
        17 => {
            let name = r.read_owned_str(strings)?;
            let value = if r.read_bool()? {
                Some(read_css_value(r, strings)?)
            } else {
                None
            };
            Ok(MediaFeature::Other { name, value })
        }
        _ => Err(bad("invalid MediaFeature tag in compiled style blob")),
    }
}

fn read_container_query_list(
    r: &mut BlobReader<'_>,
    strings: &[&str],
) -> Result<ContainerQueryList, SheetParseError> {
    let count = r.read_count(zenui_css::at_rule::MAX_MEDIA_QUERIES_PER_LIST, 48)?;
    let mut queries = Vec::with_capacity(count);
    for _ in 0..count {
        let name = r.read_opt_owned_str(strings)?;
        let negated = r.read_bool()?;
        let condition = if r.read_bool()? {
            Some(read_container_condition(r, strings, 0)?)
        } else {
            None
        };
        let features = extract_container_features(condition.as_ref(), r)?;
        if condition.is_some() && features.is_empty() {
            return Err(bad(
                "ContainerQuery condition must contain at least one feature",
            ));
        }
        queries.push(ContainerQuery {
            name,
            negated,
            features,
            condition,
        });
    }
    Ok(ContainerQueryList { queries })
}

fn extract_container_features(
    root: Option<&ContainerCondition>,
    r: &mut BlobReader<'_>,
) -> Result<Vec<ContainerFeature>, SheetParseError> {
    let Some(cond) = root else {
        return Ok(Vec::new());
    };
    let mut features = Vec::new();
    let mut stack = vec![cond];
    while let Some(node) = stack.pop() {
        match node {
            ContainerCondition::Feature(feat) => {
                r.charge_bytes(48)?;
                features.push(feat.clone());
            }
            ContainerCondition::Not(inner) => stack.push(inner.as_ref()),
            ContainerCondition::And(items) | ContainerCondition::Or(items) => {
                for item in items.iter().rev() {
                    stack.push(item);
                }
            }
        }
    }
    Ok(features)
}

fn read_container_condition(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<ContainerCondition, SheetParseError> {
    match r.read_u8()? {
        0 => Ok(ContainerCondition::Feature(read_container_feature(
            r, strings, depth,
        )?)),
        1 => {
            let next = check_bounded_depth(depth, MAX_CONDITION_NESTING_DEPTH)?;
            Ok(ContainerCondition::Not(Box::new(read_container_condition(
                r, strings, next,
            )?)))
        }
        2 => {
            let next = check_bounded_depth(depth, MAX_CONDITION_NESTING_DEPTH)?;
            let n = r.read_count(MAX_BLOB_COLLECTION_LEN, 32)?;
            if n == 0 {
                return Err(bad("empty ContainerCondition::And in compiled style blob"));
            }
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                items.push(read_container_condition(r, strings, next)?);
            }
            Ok(ContainerCondition::And(items))
        }
        3 => {
            let next = check_bounded_depth(depth, MAX_CONDITION_NESTING_DEPTH)?;
            let n = r.read_count(MAX_BLOB_COLLECTION_LEN, 32)?;
            if n == 0 {
                return Err(bad("empty ContainerCondition::Or in compiled style blob"));
            }
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                items.push(read_container_condition(r, strings, next)?);
            }
            Ok(ContainerCondition::Or(items))
        }
        _ => Err(bad("invalid ContainerCondition tag in compiled style blob")),
    }
}

fn read_container_feature(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<ContainerFeature, SheetParseError> {
    let read_op = |r: &mut BlobReader<'_>| {
        u8_to_range_op(r.read_u8()?).ok_or_else(|| bad("invalid RangeOp tag"))
    };
    match r.read_u8()? {
        0 => Ok(ContainerFeature::InlineSize {
            op: read_op(r)?,
            value: read_css_value(r, strings)?,
        }),
        1 => Ok(ContainerFeature::BlockSize {
            op: read_op(r)?,
            value: read_css_value(r, strings)?,
        }),
        2 => Ok(ContainerFeature::Orientation(r.read_owned_str(strings)?)),
        3 => Ok(ContainerFeature::AspectRatio {
            op: read_op(r)?,
            value: read_css_value(r, strings)?,
        }),
        4 => Ok(ContainerFeature::Boolean(r.read_owned_str(strings)?)),
        5 => {
            let next = check_bounded_depth(depth, MAX_CONDITION_NESTING_DEPTH)?;
            Ok(ContainerFeature::Style(read_style_condition(
                r, strings, next,
            )?))
        }
        6 => Ok(ContainerFeature::Other(r.read_owned_str(strings)?)),
        _ => Err(bad("invalid ContainerFeature tag in compiled style blob")),
    }
}

fn read_style_condition(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<StyleCondition, SheetParseError> {
    match r.read_u8()? {
        0 => {
            let name = r.read_owned_str(strings)?;
            let value = r.read_opt_owned_str(strings)?;
            Ok(StyleCondition::Feature(StyleFeature::CustomProp {
                name,
                value,
            }))
        }
        1 => Ok(StyleCondition::Feature(StyleFeature::Unsupported)),
        2 => {
            let next = check_bounded_depth(depth, MAX_CONDITION_NESTING_DEPTH)?;
            Ok(StyleCondition::Not(Box::new(read_style_condition(
                r, strings, next,
            )?)))
        }
        3 => {
            let next = check_bounded_depth(depth, MAX_CONDITION_NESTING_DEPTH)?;
            let n = r.read_count(MAX_BLOB_COLLECTION_LEN, 32)?;
            if n == 0 {
                return Err(bad("empty StyleCondition::And in compiled style blob"));
            }
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                items.push(read_style_condition(r, strings, next)?);
            }
            Ok(StyleCondition::And(items))
        }
        4 => {
            let next = check_bounded_depth(depth, MAX_CONDITION_NESTING_DEPTH)?;
            let n = r.read_count(MAX_BLOB_COLLECTION_LEN, 32)?;
            if n == 0 {
                return Err(bad("empty StyleCondition::Or in compiled style blob"));
            }
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                items.push(read_style_condition(r, strings, next)?);
            }
            Ok(StyleCondition::Or(items))
        }
        _ => Err(bad("invalid StyleCondition tag in compiled style blob")),
    }
}

fn read_supports_condition(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<SupportsCondition, SheetParseError> {
    match r.read_u8()? {
        0 => {
            let property = r.read_owned_str(strings)?;
            let value = r.read_owned_str(strings)?;
            Ok(SupportsCondition::Declaration { property, value })
        }
        1 => Ok(SupportsCondition::Selector(r.read_owned_str(strings)?)),
        2 => Ok(SupportsCondition::FontTech(r.read_owned_str(strings)?)),
        3 => Ok(SupportsCondition::FontFormat(r.read_owned_str(strings)?)),
        4 => Ok(SupportsCondition::GeneralEnclosed),
        5 => {
            let next = check_bounded_depth(depth, MAX_CONDITION_NESTING_DEPTH)?;
            Ok(SupportsCondition::Not(Box::new(read_supports_condition(
                r, strings, next,
            )?)))
        }
        6 => {
            let next = check_bounded_depth(depth, MAX_CONDITION_NESTING_DEPTH)?;
            Ok(SupportsCondition::And(
                Box::new(read_supports_condition(r, strings, next)?),
                Box::new(read_supports_condition(r, strings, next)?),
            ))
        }
        7 => {
            let next = check_bounded_depth(depth, MAX_CONDITION_NESTING_DEPTH)?;
            Ok(SupportsCondition::Or(
                Box::new(read_supports_condition(r, strings, next)?),
                Box::new(read_supports_condition(r, strings, next)?),
            ))
        }
        _ => Err(bad("invalid SupportsCondition tag in compiled style blob")),
    }
}

pub(super) fn read_selector_list(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<SelectorList, SheetParseError> {
    let count = r.read_count(MAX_BLOB_COLLECTION_LEN, 48)?;
    let mut selectors = Vec::with_capacity(count);
    for _ in 0..count {
        selectors.push(read_complex_selector(r, strings, depth)?);
    }
    Ok(SelectorList { selectors })
}

fn read_complex_selector(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<ComplexSelector, SheetParseError> {
    let head = read_compound_selector(r, strings, depth)?;
    let tail_len = r.read_count(zenui_css::selector::MAX_COMBINATOR_CHAIN + 1, 40)?;
    let mut tail = Vec::with_capacity(tail_len);
    for _ in 0..tail_len {
        let comb = u8_to_combinator(r.read_u8()?)
            .ok_or_else(|| bad("invalid Combinator tag in compiled style blob"))?;
        let comp = read_compound_selector(r, strings, depth)?;
        tail.push((comb, comp));
    }
    Ok(ComplexSelector { head, tail })
}

fn read_compound_selector(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<CompoundSelector, SheetParseError> {
    let element = match r.read_u8()? {
        0 => None,
        1 => Some(ElementSelector::Universal),
        2 => Some(ElementSelector::Tag(r.read_owned_str(strings)?)),
        3 => Some(ElementSelector::AnyNamespaceUniversal),
        4 => Some(ElementSelector::AnyNamespaceTag(r.read_owned_str(strings)?)),
        5 => Some(ElementSelector::NoNamespaceUniversal),
        6 => Some(ElementSelector::NoNamespaceTag(r.read_owned_str(strings)?)),
        _ => return Err(bad("invalid ElementSelector tag in compiled style blob")),
    };
    let simple_count = r.read_count(MAX_BLOB_COLLECTION_LEN, 32)?;
    let mut simples = Vec::with_capacity(simple_count);
    for _ in 0..simple_count {
        simples.push(read_simple_selector(r, strings, depth)?);
    }
    let pseudo_element = if r.read_bool()? {
        Some(read_pseudo_element(r, strings, depth)?)
    } else {
        None
    };
    Ok(CompoundSelector {
        element,
        simples,
        pseudo_element,
    })
}

fn read_simple_selector(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<SimpleSelector, SheetParseError> {
    match r.read_u8()? {
        0 => Ok(SimpleSelector::Nesting),
        1 => Ok(SimpleSelector::Class(r.read_owned_str(strings)?)),
        2 => Ok(SimpleSelector::Id(r.read_owned_str(strings)?)),
        3 => {
            let namespace =
                u8_to_attr_ns(r.read_u8()?).ok_or_else(|| bad("invalid AttrNamespace tag"))?;
            let case_sensitivity = u8_to_attr_case(r.read_u8()?)
                .ok_or_else(|| bad("invalid AttrCaseSensitivity tag"))?;
            let name = r.read_owned_str(strings)?;
            let matcher = match r.read_u8()? {
                0 => None,
                1 => Some(AttrMatcher::Exact(r.read_owned_str(strings)?)),
                2 => Some(AttrMatcher::Includes(r.read_owned_str(strings)?)),
                3 => Some(AttrMatcher::Prefix(r.read_owned_str(strings)?)),
                4 => Some(AttrMatcher::Suffix(r.read_owned_str(strings)?)),
                5 => Some(AttrMatcher::Substring(r.read_owned_str(strings)?)),
                6 => Some(AttrMatcher::DashMatch(r.read_owned_str(strings)?)),
                _ => return Err(bad("invalid AttrMatcher tag in compiled style blob")),
            };
            Ok(SimpleSelector::Attribute(AttributeSelector {
                namespace,
                name,
                matcher,
                case_sensitivity,
            }))
        }
        4 => Ok(SimpleSelector::PseudoClass(read_pseudo_class(
            r, strings, depth,
        )?)),
        _ => Err(bad("invalid SimpleSelector tag in compiled style blob")),
    }
}

fn read_complex_list(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<Vec<ComplexSelector>, SheetParseError> {
    let n = r.read_count(MAX_BLOB_COLLECTION_LEN, 48)?;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        out.push(read_complex_selector(r, strings, depth)?);
    }
    Ok(out)
}

fn read_pseudo_class(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<PseudoClass, SheetParseError> {
    match r.read_u8()? {
        0 => Ok(PseudoClass::Hover),
        1 => Ok(PseudoClass::Focus),
        2 => Ok(PseudoClass::FocusVisible),
        3 => Ok(PseudoClass::FocusWithin),
        4 => Ok(PseudoClass::Active),
        5 => Ok(PseudoClass::Disabled),
        6 => Ok(PseudoClass::Enabled),
        7 => Ok(PseudoClass::Checked),
        8 => Ok(PseudoClass::Indeterminate),
        9 => Ok(PseudoClass::PlaceholderShown),
        10 => Ok(PseudoClass::Autofill),
        11 => Ok(PseudoClass::Optional),
        12 => Ok(PseudoClass::Required),
        13 => Ok(PseudoClass::Valid),
        14 => Ok(PseudoClass::Invalid),
        15 => Ok(PseudoClass::UserValid),
        16 => Ok(PseudoClass::UserInvalid),
        17 => Ok(PseudoClass::InRange),
        18 => Ok(PseudoClass::OutOfRange),
        19 => Ok(PseudoClass::ReadOnly),
        20 => Ok(PseudoClass::ReadWrite),
        21 => Ok(PseudoClass::Empty),
        22 => Ok(PseudoClass::Target),
        23 => Ok(PseudoClass::AnyLink),
        24 => Ok(PseudoClass::Link),
        25 => Ok(PseudoClass::Visited),
        26 => Ok(PseudoClass::Inert),
        27 => Ok(PseudoClass::Open),
        28 => Ok(PseudoClass::PopoverOpen),
        29 => Ok(PseudoClass::Defined),
        30 => Ok(PseudoClass::Modal),
        31 => Ok(PseudoClass::Fullscreen),
        32 => Ok(PseudoClass::Vendor(r.read_owned_str(strings)?)),
        33 => Ok(PseudoClass::Default),
        34 => Ok(PseudoClass::Scope),
        35 => Ok(PseudoClass::Root),
        36 => Ok(PseudoClass::Host),
        37 => Ok(PseudoClass::FirstChild),
        38 => Ok(PseudoClass::LastChild),
        39 => Ok(PseudoClass::OnlyChild),
        40 => Ok(PseudoClass::FirstOfType),
        41 => Ok(PseudoClass::LastOfType),
        42 => Ok(PseudoClass::OnlyOfType),
        43 => Ok(PseudoClass::NthChild(AnPlusB {
            a: r.read_i32()?,
            b: r.read_i32()?,
        })),
        44 => {
            let next = check_bounded_depth(depth, MAX_SELECTOR_NESTING_DEPTH)?;
            Ok(PseudoClass::NthChildOf(
                AnPlusB {
                    a: r.read_i32()?,
                    b: r.read_i32()?,
                },
                read_complex_list(r, strings, next)?,
            ))
        }
        45 => Ok(PseudoClass::NthLastChild(AnPlusB {
            a: r.read_i32()?,
            b: r.read_i32()?,
        })),
        46 => {
            let next = check_bounded_depth(depth, MAX_SELECTOR_NESTING_DEPTH)?;
            Ok(PseudoClass::NthLastChildOf(
                AnPlusB {
                    a: r.read_i32()?,
                    b: r.read_i32()?,
                },
                read_complex_list(r, strings, next)?,
            ))
        }
        47 => Ok(PseudoClass::NthOfType(AnPlusB {
            a: r.read_i32()?,
            b: r.read_i32()?,
        })),
        48 => Ok(PseudoClass::NthLastOfType(AnPlusB {
            a: r.read_i32()?,
            b: r.read_i32()?,
        })),
        49 => Ok(PseudoClass::Dir(
            u8_to_text_dir(r.read_u8()?).ok_or_else(|| bad("invalid TextDirection tag"))?,
        )),
        50 => {
            let n = r.read_count(MAX_BLOB_COLLECTION_LEN, 24)?;
            let mut langs = Vec::with_capacity(n);
            for _ in 0..n {
                langs.push(r.read_owned_str(strings)?);
            }
            Ok(PseudoClass::Lang(langs))
        }
        51 => {
            let next = check_bounded_depth(depth, MAX_SELECTOR_NESTING_DEPTH)?;
            Ok(PseudoClass::Not(read_complex_list(r, strings, next)?))
        }
        52 => {
            let next = check_bounded_depth(depth, MAX_SELECTOR_NESTING_DEPTH)?;
            Ok(PseudoClass::Is(read_complex_list(r, strings, next)?))
        }
        53 => {
            let next = check_bounded_depth(depth, MAX_SELECTOR_NESTING_DEPTH)?;
            Ok(PseudoClass::Where(read_complex_list(r, strings, next)?))
        }
        54 => {
            let next = check_bounded_depth(depth, MAX_SELECTOR_NESTING_DEPTH)?;
            let n = r.read_count(MAX_BLOB_COLLECTION_LEN, 48)?;
            let mut rels = Vec::with_capacity(n);
            for _ in 0..n {
                let leading = match r.read_u8()? {
                    0 => None,
                    tag => Some(
                        u8_to_combinator(tag - 1)
                            .ok_or_else(|| bad("invalid RelativeSelector leading combinator"))?,
                    ),
                };
                let selector = read_complex_selector(r, strings, next)?;
                rels.push(RelativeSelector { leading, selector });
            }
            Ok(PseudoClass::Has(rels))
        }
        55 => {
            let next = check_bounded_depth(depth, MAX_SELECTOR_NESTING_DEPTH)?;
            Ok(PseudoClass::HostSelector(Box::new(read_compound_selector(
                r, strings, next,
            )?)))
        }
        56 => {
            let next = check_bounded_depth(depth, MAX_SELECTOR_NESTING_DEPTH)?;
            Ok(PseudoClass::HostContext(Box::new(read_compound_selector(
                r, strings, next,
            )?)))
        }
        _ => Err(bad("invalid PseudoClass tag in compiled style blob")),
    }
}

fn read_pseudo_element(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<PseudoElement, SheetParseError> {
    match r.read_u8()? {
        0 => Ok(PseudoElement::Before),
        1 => Ok(PseudoElement::After),
        2 => Ok(PseudoElement::Placeholder),
        3 => Ok(PseudoElement::Selection),
        4 => Ok(PseudoElement::Other(r.read_owned_str(strings)?)),
        5 => {
            let next = check_bounded_depth(depth, MAX_SELECTOR_NESTING_DEPTH)?;
            Ok(PseudoElement::Slotted(Box::new(read_compound_selector(
                r, strings, next,
            )?)))
        }
        6 => {
            let next = check_bounded_depth(depth, MAX_SELECTOR_NESTING_DEPTH)?;
            Ok(PseudoElement::Chained(
                Box::new(read_pseudo_element(r, strings, next)?),
                Box::new(read_pseudo_element(r, strings, next)?),
            ))
        }
        _ => Err(bad("invalid PseudoElement tag in compiled style blob")),
    }
}
