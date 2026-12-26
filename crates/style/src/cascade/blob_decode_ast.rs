//! ZCS1 / ZCI1 二进制载荷的 zenui-css AST（选择器、条件与 CSS 值）定界解码子模块。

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
use zenui_css::value::{
    CalcExpr, CalcMathArg, ColorMixStop, CssColor, CssValue, Unit, named_color_by_index,
};

use super::super::blob_codec::{
    BlobReader, UNIT_OTHER_TAG, check_depth, tag_to_fixed_unit, u8_to_attr_case, u8_to_attr_ns,
    u8_to_calc_const, u8_to_color_space, u8_to_combinator, u8_to_css_sys_color, u8_to_css_wide_kw,
    u8_to_hue_method, u8_to_list_sep, u8_to_media_type, u8_to_range_op, u8_to_text_dir,
};
use super::super::sheet::SheetParseError;
use super::{bad, opt_str_at, str_at};

pub(super) fn read_conditions(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<Arc<[Arc<RuleCondition>]>, SheetParseError> {
    let next = check_depth(depth)?;
    let count = r.read_count(128)?;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let cond = match r.read_u8()? {
            0 => RuleCondition::Media(read_media_query_list(r, strings, next)?),
            1 => RuleCondition::Container(read_container_query_list(r, strings, next)?),
            2 => RuleCondition::Supports(read_supports_condition(r, strings, next)?),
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
    depth: usize,
) -> Result<MediaQueryList, SheetParseError> {
    let next = check_depth(depth)?;
    let count = r.read_count(zenui_css::at_rule::MAX_MEDIA_QUERIES_PER_LIST)?;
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
        let feat_count = r.read_count(1024)?;
        let mut features = Vec::with_capacity(feat_count);
        for _ in 0..feat_count {
            features.push(read_media_feature(r, strings, next)?);
        }
        let condition = if r.read_bool()? {
            Some(read_media_condition(r, strings, next)?)
        } else {
            None
        };
        queries.push(MediaQuery {
            negated,
            media_type,
            features,
            condition,
        });
    }
    Ok(MediaQueryList { queries })
}

fn read_media_condition(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<MediaCondition, SheetParseError> {
    let next = check_depth(depth)?;
    match r.read_u8()? {
        0 => Ok(MediaCondition::Feature(read_media_feature(
            r, strings, next,
        )?)),
        1 => Ok(MediaCondition::GeneralEnclosed),
        2 => Ok(MediaCondition::Not(Box::new(read_media_condition(
            r, strings, next,
        )?))),
        3 => {
            let n = r.read_count(1024)?;
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                items.push(read_media_condition(r, strings, next)?);
            }
            Ok(MediaCondition::And(items))
        }
        4 => {
            let n = r.read_count(1024)?;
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
    depth: usize,
) -> Result<MediaFeature, SheetParseError> {
    let next = check_depth(depth)?;
    let tag = r.read_u8()?;
    let read_op = |r: &mut BlobReader<'_>| {
        u8_to_range_op(r.read_u8()?).ok_or_else(|| bad("invalid RangeOp tag"))
    };
    match tag {
        0 => Ok(MediaFeature::Width {
            op: read_op(r)?,
            value: read_css_value(r, strings, next)?,
        }),
        1 => Ok(MediaFeature::Height {
            op: read_op(r)?,
            value: read_css_value(r, strings, next)?,
        }),
        2 => Ok(MediaFeature::AspectRatio {
            op: read_op(r)?,
            value: read_css_value(r, strings, next)?,
        }),
        3 => Ok(MediaFeature::Resolution {
            op: read_op(r)?,
            value: read_css_value(r, strings, next)?,
        }),
        4 => Ok(MediaFeature::Color {
            op: read_op(r)?,
            value: read_css_value(r, strings, next)?,
        }),
        5 => Ok(MediaFeature::Monochrome {
            op: read_op(r)?,
            value: read_css_value(r, strings, next)?,
        }),
        6 => Ok(MediaFeature::ColorIndex {
            op: read_op(r)?,
            value: read_css_value(r, strings, next)?,
        }),
        7 => Ok(MediaFeature::DevicePixelRatio {
            op: read_op(r)?,
            value: read_css_value(r, strings, next)?,
        }),
        8 => Ok(MediaFeature::Orientation(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        9 => Ok(MediaFeature::PrefersColorScheme(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        10 => Ok(MediaFeature::PrefersReducedMotion(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        11 => Ok(MediaFeature::PrefersContrast(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        12 => Ok(MediaFeature::ForcedColors(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        13 => Ok(MediaFeature::Pointer(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        14 => Ok(MediaFeature::AnyPointer(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        15 => Ok(MediaFeature::Hover(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        16 => Ok(MediaFeature::AnyHover(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        17 => {
            let name = str_at(strings, r.read_varint()?)?.to_owned();
            let value = if r.read_bool()? {
                Some(read_css_value(r, strings, next)?)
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
    depth: usize,
) -> Result<ContainerQueryList, SheetParseError> {
    let next = check_depth(depth)?;
    let count = r.read_count(zenui_css::at_rule::MAX_MEDIA_QUERIES_PER_LIST)?;
    let mut queries = Vec::with_capacity(count);
    for _ in 0..count {
        let name = opt_str_at(strings, r.read_opt_varint()?)?.map(str::to_owned);
        let negated = r.read_bool()?;
        let feat_count = r.read_count(1024)?;
        let mut features = Vec::with_capacity(feat_count);
        for _ in 0..feat_count {
            features.push(read_container_feature(r, strings, next)?);
        }
        let condition = if r.read_bool()? {
            Some(read_container_condition(r, strings, next)?)
        } else {
            None
        };
        queries.push(ContainerQuery {
            name,
            negated,
            features,
            condition,
        });
    }
    Ok(ContainerQueryList { queries })
}

fn read_container_condition(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<ContainerCondition, SheetParseError> {
    let next = check_depth(depth)?;
    match r.read_u8()? {
        0 => Ok(ContainerCondition::Feature(read_container_feature(
            r, strings, next,
        )?)),
        1 => Ok(ContainerCondition::Not(Box::new(read_container_condition(
            r, strings, next,
        )?))),
        2 => {
            let n = r.read_count(1024)?;
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                items.push(read_container_condition(r, strings, next)?);
            }
            Ok(ContainerCondition::And(items))
        }
        3 => {
            let n = r.read_count(1024)?;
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
    let next = check_depth(depth)?;
    let read_op = |r: &mut BlobReader<'_>| {
        u8_to_range_op(r.read_u8()?).ok_or_else(|| bad("invalid RangeOp tag"))
    };
    match r.read_u8()? {
        0 => Ok(ContainerFeature::InlineSize {
            op: read_op(r)?,
            value: read_css_value(r, strings, next)?,
        }),
        1 => Ok(ContainerFeature::BlockSize {
            op: read_op(r)?,
            value: read_css_value(r, strings, next)?,
        }),
        2 => Ok(ContainerFeature::Orientation(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        3 => Ok(ContainerFeature::AspectRatio {
            op: read_op(r)?,
            value: read_css_value(r, strings, next)?,
        }),
        4 => Ok(ContainerFeature::Boolean(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        5 => Ok(ContainerFeature::Style(read_style_condition(
            r, strings, next,
        )?)),
        6 => Ok(ContainerFeature::Other(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        _ => Err(bad("invalid ContainerFeature tag in compiled style blob")),
    }
}

fn read_style_condition(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<StyleCondition, SheetParseError> {
    let next = check_depth(depth)?;
    match r.read_u8()? {
        0 => {
            let name = str_at(strings, r.read_varint()?)?.to_owned();
            let value = opt_str_at(strings, r.read_opt_varint()?)?.map(str::to_owned);
            Ok(StyleCondition::Feature(StyleFeature::CustomProp {
                name,
                value,
            }))
        }
        1 => Ok(StyleCondition::Feature(StyleFeature::Unsupported)),
        2 => Ok(StyleCondition::Not(Box::new(read_style_condition(
            r, strings, next,
        )?))),
        3 => {
            let n = r.read_count(1024)?;
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                items.push(read_style_condition(r, strings, next)?);
            }
            Ok(StyleCondition::And(items))
        }
        4 => {
            let n = r.read_count(1024)?;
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
    let next = check_depth(depth)?;
    match r.read_u8()? {
        0 => {
            let property = str_at(strings, r.read_varint()?)?.to_owned();
            let value = str_at(strings, r.read_varint()?)?.to_owned();
            Ok(SupportsCondition::Declaration { property, value })
        }
        1 => Ok(SupportsCondition::Selector(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        2 => Ok(SupportsCondition::FontTech(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        3 => Ok(SupportsCondition::FontFormat(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        4 => Ok(SupportsCondition::GeneralEnclosed),
        5 => Ok(SupportsCondition::Not(Box::new(read_supports_condition(
            r, strings, next,
        )?))),
        6 => Ok(SupportsCondition::And(
            Box::new(read_supports_condition(r, strings, next)?),
            Box::new(read_supports_condition(r, strings, next)?),
        )),
        7 => Ok(SupportsCondition::Or(
            Box::new(read_supports_condition(r, strings, next)?),
            Box::new(read_supports_condition(r, strings, next)?),
        )),
        _ => Err(bad("invalid SupportsCondition tag in compiled style blob")),
    }
}

pub(super) fn read_selector_list(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<SelectorList, SheetParseError> {
    let next = check_depth(depth)?;
    let count = r.read_count(4096)?;
    let mut selectors = Vec::with_capacity(count);
    for _ in 0..count {
        selectors.push(read_complex_selector(r, strings, next)?);
    }
    Ok(SelectorList { selectors })
}

fn read_complex_selector(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<ComplexSelector, SheetParseError> {
    let next = check_depth(depth)?;
    let head = read_compound_selector(r, strings, next)?;
    let tail_len = r.read_count(zenui_css::selector::MAX_COMBINATOR_CHAIN + 1)?;
    let mut tail = Vec::with_capacity(tail_len);
    for _ in 0..tail_len {
        let comb = u8_to_combinator(r.read_u8()?)
            .ok_or_else(|| bad("invalid Combinator tag in compiled style blob"))?;
        let comp = read_compound_selector(r, strings, next)?;
        tail.push((comb, comp));
    }
    Ok(ComplexSelector { head, tail })
}

pub(super) fn read_compound_selector(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<CompoundSelector, SheetParseError> {
    let next = check_depth(depth)?;
    let element = match r.read_u8()? {
        0 => None,
        1 => Some(ElementSelector::Universal),
        2 => Some(ElementSelector::Tag(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        3 => Some(ElementSelector::AnyNamespaceUniversal),
        4 => Some(ElementSelector::AnyNamespaceTag(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        5 => Some(ElementSelector::NoNamespaceUniversal),
        6 => Some(ElementSelector::NoNamespaceTag(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        _ => return Err(bad("invalid ElementSelector tag in compiled style blob")),
    };
    let simple_count = r.read_count(1024)?;
    let mut simples = Vec::with_capacity(simple_count);
    for _ in 0..simple_count {
        simples.push(read_simple_selector(r, strings, next)?);
    }
    let pseudo_element = if r.read_bool()? {
        Some(read_pseudo_element(r, strings, next)?)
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
    let next = check_depth(depth)?;
    match r.read_u8()? {
        0 => Ok(SimpleSelector::Nesting),
        1 => Ok(SimpleSelector::Class(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        2 => Ok(SimpleSelector::Id(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        3 => {
            let namespace =
                u8_to_attr_ns(r.read_u8()?).ok_or_else(|| bad("invalid AttrNamespace tag"))?;
            let case_sensitivity = u8_to_attr_case(r.read_u8()?)
                .ok_or_else(|| bad("invalid AttrCaseSensitivity tag"))?;
            let name = str_at(strings, r.read_varint()?)?.to_owned();
            let matcher = match r.read_u8()? {
                0 => None,
                1 => Some(AttrMatcher::Exact(
                    str_at(strings, r.read_varint()?)?.to_owned(),
                )),
                2 => Some(AttrMatcher::Includes(
                    str_at(strings, r.read_varint()?)?.to_owned(),
                )),
                3 => Some(AttrMatcher::Prefix(
                    str_at(strings, r.read_varint()?)?.to_owned(),
                )),
                4 => Some(AttrMatcher::Suffix(
                    str_at(strings, r.read_varint()?)?.to_owned(),
                )),
                5 => Some(AttrMatcher::Substring(
                    str_at(strings, r.read_varint()?)?.to_owned(),
                )),
                6 => Some(AttrMatcher::DashMatch(
                    str_at(strings, r.read_varint()?)?.to_owned(),
                )),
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
            r, strings, next,
        )?)),
        _ => Err(bad("invalid SimpleSelector tag in compiled style blob")),
    }
}

fn read_complex_list(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<Vec<ComplexSelector>, SheetParseError> {
    let next = check_depth(depth)?;
    let n = r.read_count(4096)?;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        out.push(read_complex_selector(r, strings, next)?);
    }
    Ok(out)
}

fn read_pseudo_class(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<PseudoClass, SheetParseError> {
    let next = check_depth(depth)?;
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
        32 => Ok(PseudoClass::Vendor(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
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
        44 => Ok(PseudoClass::NthChildOf(
            AnPlusB {
                a: r.read_i32()?,
                b: r.read_i32()?,
            },
            read_complex_list(r, strings, next)?,
        )),
        45 => Ok(PseudoClass::NthLastChild(AnPlusB {
            a: r.read_i32()?,
            b: r.read_i32()?,
        })),
        46 => Ok(PseudoClass::NthLastChildOf(
            AnPlusB {
                a: r.read_i32()?,
                b: r.read_i32()?,
            },
            read_complex_list(r, strings, next)?,
        )),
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
            let n = r.read_count(256)?;
            let mut langs = Vec::with_capacity(n);
            for _ in 0..n {
                langs.push(str_at(strings, r.read_varint()?)?.to_owned());
            }
            Ok(PseudoClass::Lang(langs))
        }
        51 => Ok(PseudoClass::Not(read_complex_list(r, strings, next)?)),
        52 => Ok(PseudoClass::Is(read_complex_list(r, strings, next)?)),
        53 => Ok(PseudoClass::Where(read_complex_list(r, strings, next)?)),
        54 => {
            let n = r.read_count(1024)?;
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
        55 => Ok(PseudoClass::HostSelector(Box::new(read_compound_selector(
            r, strings, next,
        )?))),
        56 => Ok(PseudoClass::HostContext(Box::new(read_compound_selector(
            r, strings, next,
        )?))),
        _ => Err(bad("invalid PseudoClass tag in compiled style blob")),
    }
}

fn read_pseudo_element(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<PseudoElement, SheetParseError> {
    let next = check_depth(depth)?;
    match r.read_u8()? {
        0 => Ok(PseudoElement::Before),
        1 => Ok(PseudoElement::After),
        2 => Ok(PseudoElement::Placeholder),
        3 => Ok(PseudoElement::Selection),
        4 => Ok(PseudoElement::Other(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        5 => Ok(PseudoElement::Slotted(Box::new(read_compound_selector(
            r, strings, next,
        )?))),
        6 => Ok(PseudoElement::Chained(
            Box::new(read_pseudo_element(r, strings, next)?),
            Box::new(read_pseudo_element(r, strings, next)?),
        )),
        _ => Err(bad("invalid PseudoElement tag in compiled style blob")),
    }
}

fn read_unit(r: &mut BlobReader<'_>, strings: &[&str]) -> Result<Unit, SheetParseError> {
    let tag = r.read_u8()?;
    if tag == UNIT_OTHER_TAG {
        Ok(Unit::Other(str_at(strings, r.read_varint()?)?.to_owned()))
    } else {
        tag_to_fixed_unit(tag).ok_or_else(|| bad("invalid Unit tag in compiled style blob"))
    }
}

fn read_opt_css_value(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<Option<CssValue>, SheetParseError> {
    if r.read_bool()? {
        Ok(Some(read_css_value(r, strings, depth)?))
    } else {
        Ok(None)
    }
}

pub(super) fn read_css_value(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<CssValue, SheetParseError> {
    let next = check_depth(depth)?;
    match r.read_u8()? {
        0 => Ok(CssValue::Empty),
        1 => Ok(CssValue::Wide(
            u8_to_css_wide_kw(r.read_u8()?).ok_or_else(|| bad("invalid CssWideKeyword tag"))?,
        )),
        2 => Ok(CssValue::Ident(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        3 => Ok(CssValue::String(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        4 => Ok(CssValue::Number(r.read_f64()?)),
        5 => Ok(CssValue::Percentage(r.read_f64()?)),
        6 => Ok(CssValue::Dimension {
            value: r.read_f64()?,
            unit: read_unit(r, strings)?,
        }),
        7 => Ok(CssValue::Color(read_css_color(r, strings, next)?)),
        8 => {
            let name = str_at(strings, r.read_varint()?)?.to_owned();
            let fallback = read_opt_css_value(r, strings, next)?.map(Box::new);
            let fallback_raw = opt_str_at(strings, r.read_opt_varint()?)?.map(str::to_owned);
            Ok(CssValue::Var {
                name,
                fallback,
                fallback_raw,
            })
        }
        9 => Ok(CssValue::Calc(read_calc_expr(r, strings, next)?)),
        10 => Ok(CssValue::Ratio {
            numerator: r.read_f64()?,
            denominator: r.read_f64()?,
        }),
        11 => {
            let name = str_at(strings, r.read_varint()?)?.to_owned();
            let n = r.read_count(4096)?;
            let mut args = Vec::with_capacity(n);
            for _ in 0..n {
                args.push(read_css_value(r, strings, next)?);
            }
            Ok(CssValue::Function { name, args })
        }
        12 => {
            let separator =
                u8_to_list_sep(r.read_u8()?).ok_or_else(|| bad("invalid ListSeparator tag"))?;
            let n = r.read_count(4096)?;
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                items.push(read_css_value(r, strings, next)?);
            }
            Ok(CssValue::List { separator, items })
        }
        13 => {
            let code = r.read_u32()?;
            let ch = char::from_u32(code).ok_or_else(|| bad("invalid Delim char"))?;
            Ok(CssValue::Delim(ch))
        }
        14 => Ok(CssValue::Hash(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        15 => Ok(CssValue::ParenBlock(Box::new(read_css_value(
            r, strings, next,
        )?))),
        16 => Ok(CssValue::BracketBlock(Box::new(read_css_value(
            r, strings, next,
        )?))),
        17 => Ok(CssValue::RawTokens(
            str_at(strings, r.read_varint()?)?.to_owned(),
        )),
        _ => Err(bad("invalid CssValue tag in compiled style blob")),
    }
}

fn read_css_color(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<CssColor, SheetParseError> {
    let next = check_depth(depth)?;
    match r.read_u8()? {
        0 => {
            let b = r.read_bytes(4)?;
            Ok(CssColor::Hex([b[0], b[1], b[2], b[3]]))
        }
        1 => {
            let idx = r.read_u8()?;
            let (name, rgba) = named_color_by_index(idx)
                .ok_or_else(|| bad("invalid CssColor::Named index in compiled style blob"))?;
            let raw = opt_str_at(strings, r.read_opt_varint()?)?.map(Box::<str>::from);
            Ok(CssColor::Named { name, rgba, raw })
        }
        2 => {
            let raw = opt_str_at(strings, r.read_opt_varint()?)?.map(Box::<str>::from);
            Ok(CssColor::CurrentColor(raw))
        }
        3 => {
            let color = u8_to_css_sys_color(r.read_u8()?)
                .ok_or_else(|| bad("invalid CssColor::System tag"))?;
            let raw = opt_str_at(strings, r.read_opt_varint()?)?.map(Box::<str>::from);
            Ok(CssColor::System { color, raw })
        }
        4 => {
            let active = r.read_bool()?;
            let raw = opt_str_at(strings, r.read_opt_varint()?)?.map(Box::<str>::from);
            Ok(CssColor::WebkitLink { active, raw })
        }
        5 => Ok(CssColor::Rgb {
            r: Box::new(read_css_value(r, strings, next)?),
            g: Box::new(read_css_value(r, strings, next)?),
            b: Box::new(read_css_value(r, strings, next)?),
            alpha: read_opt_css_value(r, strings, next)?.map(Box::new),
        }),
        6 => {
            let legacy_comma = r.read_bool()?;
            Ok(CssColor::Hsl {
                h: Box::new(read_css_value(r, strings, next)?),
                s: Box::new(read_css_value(r, strings, next)?),
                l: Box::new(read_css_value(r, strings, next)?),
                alpha: read_opt_css_value(r, strings, next)?.map(Box::new),
                legacy_comma,
            })
        }
        7 => Ok(CssColor::Oklch {
            l: Box::new(read_css_value(r, strings, next)?),
            c: Box::new(read_css_value(r, strings, next)?),
            h: Box::new(read_css_value(r, strings, next)?),
            alpha: read_opt_css_value(r, strings, next)?.map(Box::new),
        }),
        8 => {
            let space =
                u8_to_color_space(r.read_u8()?).ok_or_else(|| bad("invalid ColorSpace tag"))?;
            let hue_method = match r.read_u8()? {
                0 => None,
                tag => Some(
                    u8_to_hue_method(tag - 1)
                        .ok_or_else(|| bad("invalid HueInterpolationMethod tag"))?,
                ),
            };
            let left = Box::new(ColorMixStop {
                color: read_css_value(r, strings, next)?,
                percentage: read_opt_css_value(r, strings, next)?,
            });
            let right = Box::new(ColorMixStop {
                color: read_css_value(r, strings, next)?,
                percentage: read_opt_css_value(r, strings, next)?,
            });
            Ok(CssColor::ColorMix {
                space,
                hue_method,
                left,
                right,
            })
        }
        _ => Err(bad("invalid CssColor tag in compiled style blob")),
    }
}

fn read_calc_expr(
    r: &mut BlobReader<'_>,
    strings: &[&str],
    depth: usize,
) -> Result<CalcExpr, SheetParseError> {
    let next = check_depth(depth)?;
    match r.read_u8()? {
        0 => Ok(CalcExpr::Number(r.read_f64()?)),
        1 => Ok(CalcExpr::Const(
            u8_to_calc_const(r.read_u8()?).ok_or_else(|| bad("invalid CalcConst tag"))?,
        )),
        2 => Ok(CalcExpr::Percentage(r.read_f64()?)),
        3 => Ok(CalcExpr::Dimension {
            value: r.read_f64()?,
            unit: read_unit(r, strings)?,
        }),
        4 => Ok(CalcExpr::SizeKeyword),
        5 => {
            let name = str_at(strings, r.read_varint()?)?.to_owned();
            let fallback = read_opt_css_value(r, strings, next)?.map(Box::new);
            let fallback_raw = opt_str_at(strings, r.read_opt_varint()?)?.map(str::to_owned);
            Ok(CalcExpr::Var {
                name,
                fallback,
                fallback_raw,
            })
        }
        6 => Ok(CalcExpr::Neg(Box::new(read_calc_expr(r, strings, next)?))),
        7 => Ok(CalcExpr::Add(
            Box::new(read_calc_expr(r, strings, next)?),
            Box::new(read_calc_expr(r, strings, next)?),
        )),
        8 => Ok(CalcExpr::Sub(
            Box::new(read_calc_expr(r, strings, next)?),
            Box::new(read_calc_expr(r, strings, next)?),
        )),
        9 => Ok(CalcExpr::Mul(
            Box::new(read_calc_expr(r, strings, next)?),
            Box::new(read_calc_expr(r, strings, next)?),
        )),
        10 => Ok(CalcExpr::Div(
            Box::new(read_calc_expr(r, strings, next)?),
            Box::new(read_calc_expr(r, strings, next)?),
        )),
        11 => {
            let n = r.read_count(1024)?;
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                items.push(read_calc_expr(r, strings, next)?);
            }
            Ok(CalcExpr::Min(items))
        }
        12 => {
            let n = r.read_count(1024)?;
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                items.push(read_calc_expr(r, strings, next)?);
            }
            Ok(CalcExpr::Max(items))
        }
        13 => Ok(CalcExpr::Clamp(
            Box::new(read_calc_expr(r, strings, next)?),
            Box::new(read_calc_expr(r, strings, next)?),
            Box::new(read_calc_expr(r, strings, next)?),
        )),
        14 => {
            let name = str_at(strings, r.read_varint()?)?.to_owned();
            let n = r.read_count(256)?;
            let mut args = Vec::with_capacity(n);
            for _ in 0..n {
                match r.read_u8()? {
                    0 => args.push(CalcMathArg::Keyword(
                        str_at(strings, r.read_varint()?)?.to_owned(),
                    )),
                    1 => args.push(CalcMathArg::Expr(read_calc_expr(r, strings, next)?)),
                    _ => return Err(bad("invalid CalcMathArg tag in compiled style blob")),
                }
            }
            Ok(CalcExpr::MathFn { name, args })
        }
        _ => Err(bad("invalid CalcExpr tag in compiled style blob")),
    }
}
