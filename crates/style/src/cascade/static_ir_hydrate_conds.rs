//! 类型化静态级联 IR（`ZCT1`）选择器、`@media`、`@container` 与 `@property` 语法表水合器。
//!
//! 与 [`super::static_ir_hydrate_nodes`] 共用 [`HydrateBudget`] 与先计费后分配不变量，
//! 在每条 DAG 边上同时累加节点数与物化子树堆字节数（阻断大字符串/大分支复用放大 OOM），
//! 并强制后序无环、嵌套深度上限、空复合/空列表拒绝与 `CURRENT` 合法枚举约束。

use zenui_css_ir::at_rule::{
    ContainerCondition, ContainerFeature, ContainerQuery, MediaCondition, MediaFeature, MediaQuery,
    MediaQueryList,
};
use zenui_css_ir::selector::{
    AnPlusB, AttrMatcher, AttrNamespace, AttributeSelector, Combinator, ComplexSelector,
    CompoundSelector, ElementSelector, MAX_COMBINATOR_CHAIN, PseudoClass, RelativeSelector,
    SelectorList, SimpleSelector,
};
use zenui_css_ir::value::CssValue;

use super::property::MAX_INTERNED_NAME_BYTES;
use super::sheet::{PropertySyntax, SheetParseError};
use super::static_ir::{
    NONE_U32, StaticAttrMatcher, StaticCombinator, StaticContainerNode, StaticElement,
    StaticMediaNode, StaticMediaType, StaticPseudoElement, StaticSelNode, StaticSyntaxNode,
};
use super::static_ir_hydrate_nodes::{
    HydrateBudget, MAX_HYDRATED_DEPTH, MAX_HYDRATED_TREE_NODES, bad_static, opt_str_at, str_at,
    u32_slice,
};

const SIMPLE_SEL_SIZE: usize = std::mem::size_of::<SimpleSelector>();
const COMPOUND_SEL_SIZE: usize = std::mem::size_of::<CompoundSelector>();
const COMPLEX_SEL_SIZE: usize = std::mem::size_of::<ComplexSelector>();
const REL_SEL_SIZE: usize = std::mem::size_of::<RelativeSelector>();
const SEL_LIST_SIZE: usize = std::mem::size_of::<SelectorList>();
const COMB_EXTRA_SIZE: usize =
    std::mem::size_of::<(Combinator, CompoundSelector)>().saturating_sub(COMPOUND_SEL_SIZE);

const MEDIA_COND_SIZE: usize = std::mem::size_of::<MediaCondition>();
const MEDIA_FEAT_SIZE: usize = std::mem::size_of::<MediaFeature>();
const MEDIA_QUERY_SIZE: usize = std::mem::size_of::<MediaQuery>();
const MEDIA_LIST_SIZE: usize = std::mem::size_of::<MediaQueryList>();

const CONT_COND_SIZE: usize = std::mem::size_of::<ContainerCondition>();
const CONT_FEAT_SIZE: usize = std::mem::size_of::<ContainerFeature>();
const CONT_QUERY_SIZE: usize = std::mem::size_of::<ContainerQuery>();

const PROP_SYNTAX_SIZE: usize = std::mem::size_of::<PropertySyntax>();

pub(super) type HydratedTable<T> = (Vec<T>, Vec<usize>, Vec<usize>);

pub(super) enum HydratedSel {
    Simple(SimpleSelector),
    Compound(CompoundSelector),
    Complex(ComplexSelector),
    RelSel(RelativeSelector),
    List(SelectorList),
}

pub(super) fn hydrate_selectors(
    strings: &[&str],
    u32s: &[u32],
    nodes: &[StaticSelNode],
    budget: &mut HydrateBudget,
) -> Result<HydratedTable<HydratedSel>, SheetParseError> {
    if nodes.len() > MAX_HYDRATED_TREE_NODES {
        return Err(bad_static("static IR selector table exceeds node budget"));
    }
    budget.charge_bytes(
        nodes
            .len()
            .saturating_mul(std::mem::size_of::<HydratedSel>()),
    )?;
    let mut out: Vec<HydratedSel> = Vec::with_capacity(nodes.len());
    let mut sizes: Vec<usize> = Vec::with_capacity(nodes.len());
    let mut node_bytes_tbl: Vec<usize> = Vec::with_capacity(nodes.len());
    let mut depths: Vec<u16> = Vec::with_capacity(nodes.len());

    for (cur_idx, &node) in nodes.iter().enumerate() {
        let mut size = 1usize;
        let mut bytes: usize;
        let mut max_depth = 0u16;
        let built = match node {
            StaticSelNode::Class(s) => {
                let name = str_at(strings, s)?;
                if name.is_empty() {
                    return Err(bad_static("empty class selector in static IR"));
                }
                bytes = SIMPLE_SEL_SIZE.saturating_add(name.len());
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                HydratedSel::Simple(SimpleSelector::Class(name.to_owned()))
            }
            StaticSelNode::Id(s) => {
                let name = str_at(strings, s)?;
                if name.is_empty() {
                    return Err(bad_static("empty id selector in static IR"));
                }
                bytes = SIMPLE_SEL_SIZE.saturating_add(name.len());
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                HydratedSel::Simple(SimpleSelector::Id(name.to_owned()))
            }
            StaticSelNode::Attr {
                name,
                matcher,
                case,
            } => {
                let attr_name = str_at(strings, name)?;
                if attr_name.is_empty() {
                    return Err(bad_static("empty attribute selector name in static IR"));
                }
                let val_str = match matcher {
                    StaticAttrMatcher::Exists => None,
                    StaticAttrMatcher::Exact(v)
                    | StaticAttrMatcher::Includes(v)
                    | StaticAttrMatcher::Prefix(v)
                    | StaticAttrMatcher::Suffix(v)
                    | StaticAttrMatcher::Substring(v) => Some(str_at(strings, v)?),
                };
                bytes = SIMPLE_SEL_SIZE
                    .saturating_add(attr_name.len())
                    .saturating_add(val_str.map_or(0, str::len));
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                let css_matcher = match matcher {
                    StaticAttrMatcher::Exists => None,
                    StaticAttrMatcher::Exact(_) => {
                        Some(AttrMatcher::Exact(val_str.expect("validated").to_owned()))
                    }
                    StaticAttrMatcher::Includes(_) => Some(AttrMatcher::Includes(
                        val_str.expect("validated").to_owned(),
                    )),
                    StaticAttrMatcher::Prefix(_) => {
                        Some(AttrMatcher::Prefix(val_str.expect("validated").to_owned()))
                    }
                    StaticAttrMatcher::Suffix(_) => {
                        Some(AttrMatcher::Suffix(val_str.expect("validated").to_owned()))
                    }
                    StaticAttrMatcher::Substring(_) => Some(AttrMatcher::Substring(
                        val_str.expect("validated").to_owned(),
                    )),
                };
                HydratedSel::Simple(SimpleSelector::Attribute(AttributeSelector {
                    namespace: AttrNamespace::Default,
                    name: attr_name.to_owned(),
                    matcher: css_matcher,
                    case_sensitivity: case.to_css(),
                }))
            }
            StaticSelNode::Pseudo(p) => {
                bytes = SIMPLE_SEL_SIZE;
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                HydratedSel::Simple(SimpleSelector::PseudoClass(p.to_css()))
            }
            StaticSelNode::NthChild(a, b) => {
                bytes = SIMPLE_SEL_SIZE;
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                HydratedSel::Simple(SimpleSelector::PseudoClass(PseudoClass::NthChild(
                    AnPlusB { a, b },
                )))
            }
            StaticSelNode::NthLastChild(a, b) => {
                bytes = SIMPLE_SEL_SIZE;
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                HydratedSel::Simple(SimpleSelector::PseudoClass(PseudoClass::NthLastChild(
                    AnPlusB { a, b },
                )))
            }
            StaticSelNode::NthOfType(a, b) => {
                bytes = SIMPLE_SEL_SIZE;
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                HydratedSel::Simple(SimpleSelector::PseudoClass(PseudoClass::NthOfType(
                    AnPlusB { a, b },
                )))
            }
            StaticSelNode::NthLastOfType(a, b) => {
                bytes = SIMPLE_SEL_SIZE;
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                HydratedSel::Simple(SimpleSelector::PseudoClass(PseudoClass::NthLastOfType(
                    AnPlusB { a, b },
                )))
            }
            StaticSelNode::Not(s, len)
            | StaticSelNode::Is(s, len)
            | StaticSelNode::Where(s, len) => {
                let ids = u32_slice(u32s, s, len)?;
                if ids.is_empty() {
                    return Err(bad_static("empty functional pseudo-class in static IR"));
                }
                bytes = SIMPLE_SEL_SIZE;
                for &id in ids {
                    let i = id as usize;
                    if i >= cur_idx || !matches!(out[i], HydratedSel::Complex(_)) {
                        return Err(bad_static(
                            "invalid functional pseudo-class child in static IR",
                        ));
                    }
                    size = size
                        .checked_add(sizes[i])
                        .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
                    bytes = bytes
                        .checked_add(node_bytes_tbl[i])
                        .ok_or_else(|| bad_static("static IR hydrated byte budget overflow"))?;
                    budget.preview_nodes_fit(size)?;
                    budget.preview_bytes_fit(bytes)?;
                    max_depth = max_depth.max(depths[i]);
                }
                if max_depth.saturating_add(1) > MAX_HYDRATED_DEPTH {
                    return Err(bad_static("static IR selector depth exceeds limit"));
                }
                budget.charge_nodes(size)?;
                budget.charge_bytes(bytes)?;
                let mut list = Vec::with_capacity(ids.len());
                for &id in ids {
                    let HydratedSel::Complex(c) = &out[id as usize] else {
                        unreachable!()
                    };
                    list.push(c.clone());
                }
                let pc = match node {
                    StaticSelNode::Not(..) => PseudoClass::Not(list),
                    StaticSelNode::Is(..) => PseudoClass::Is(list),
                    StaticSelNode::Where(..) => PseudoClass::Where(list),
                    _ => unreachable!(),
                };
                HydratedSel::Simple(SimpleSelector::PseudoClass(pc))
            }
            StaticSelNode::Has(s, len) => {
                let ids = u32_slice(u32s, s, len)?;
                if ids.is_empty() {
                    return Err(bad_static("empty :has() in static IR"));
                }
                bytes = SIMPLE_SEL_SIZE;
                for &id in ids {
                    let i = id as usize;
                    if i >= cur_idx || !matches!(out[i], HydratedSel::RelSel(_)) {
                        return Err(bad_static("invalid :has() child in static IR"));
                    }
                    size = size
                        .checked_add(sizes[i])
                        .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
                    bytes = bytes
                        .checked_add(node_bytes_tbl[i])
                        .ok_or_else(|| bad_static("static IR hydrated byte budget overflow"))?;
                    budget.preview_nodes_fit(size)?;
                    budget.preview_bytes_fit(bytes)?;
                    max_depth = max_depth.max(depths[i]);
                }
                if max_depth.saturating_add(1) > MAX_HYDRATED_DEPTH {
                    return Err(bad_static("static IR selector depth exceeds limit"));
                }
                budget.charge_nodes(size)?;
                budget.charge_bytes(bytes)?;
                let mut rels = Vec::with_capacity(ids.len());
                for &id in ids {
                    let HydratedSel::RelSel(r) = &out[id as usize] else {
                        unreachable!()
                    };
                    rels.push(r.clone());
                }
                HydratedSel::Simple(SimpleSelector::PseudoClass(PseudoClass::Has(rels)))
            }
            StaticSelNode::Compound {
                element,
                simples_start,
                simples_len,
                pseudo_element,
            } => {
                let ids = u32_slice(u32s, simples_start, simples_len)?;
                if element.is_none() && ids.is_empty() && pseudo_element.is_none() {
                    return Err(bad_static("empty CompoundSelector in static IR"));
                }
                let tag_len = match element {
                    Some(StaticElement::Tag(t)) => t.as_str().len(),
                    _ => 0,
                };
                bytes = COMPOUND_SEL_SIZE.saturating_add(tag_len);
                for &id in ids {
                    let i = id as usize;
                    if i >= cur_idx || !matches!(out[i], HydratedSel::Simple(_)) {
                        return Err(bad_static("invalid compound selector child in static IR"));
                    }
                    size = size
                        .checked_add(sizes[i])
                        .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
                    bytes = bytes
                        .checked_add(node_bytes_tbl[i])
                        .ok_or_else(|| bad_static("static IR hydrated byte budget overflow"))?;
                    budget.preview_nodes_fit(size)?;
                    budget.preview_bytes_fit(bytes)?;
                    max_depth = max_depth.max(depths[i]);
                }
                if max_depth.saturating_add(1) > MAX_HYDRATED_DEPTH {
                    return Err(bad_static("static IR selector depth exceeds limit"));
                }
                budget.charge_nodes(size)?;
                budget.charge_bytes(bytes)?;
                let mut simples = Vec::with_capacity(ids.len());
                for &id in ids {
                    let HydratedSel::Simple(sim) = &out[id as usize] else {
                        unreachable!()
                    };
                    simples.push(sim.clone());
                }
                let el = element.map(|e| match e {
                    StaticElement::Universal => ElementSelector::Universal,
                    StaticElement::Tag(t) => ElementSelector::Tag(t.as_str().to_owned()),
                });
                HydratedSel::Compound(CompoundSelector {
                    element: el,
                    simples,
                    pseudo_element: pseudo_element.map(StaticPseudoElement::to_css),
                })
            }
            StaticSelNode::Complex {
                head,
                tail_start,
                tail_len,
            } => {
                if (tail_len as usize) > MAX_COMBINATOR_CHAIN {
                    return Err(bad_static("combinator chain exceeds CURRENT bound"));
                }
                let hi = head as usize;
                if hi >= cur_idx || !matches!(out[hi], HydratedSel::Compound(_)) {
                    return Err(bad_static("invalid complex head in static IR"));
                }
                size = size
                    .checked_add(sizes[hi])
                    .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
                bytes = COMPLEX_SEL_SIZE
                    .checked_add(node_bytes_tbl[hi])
                    .ok_or_else(|| bad_static("static IR hydrated byte budget overflow"))?;
                budget.preview_nodes_fit(size)?;
                budget.preview_bytes_fit(bytes)?;
                max_depth = max_depth.max(depths[hi]);
                let pair_len = tail_len
                    .checked_mul(2)
                    .ok_or_else(|| bad_static("complex tail overflow in static IR"))?;
                let pairs = u32_slice(u32s, tail_start, pair_len)?;
                for chunk in pairs.as_chunks::<2>().0 {
                    if StaticCombinator::from_u32(chunk[0]).is_none() {
                        return Err(bad_static("invalid combinator tag in static IR"));
                    }
                    let ci = chunk[1] as usize;
                    if ci >= cur_idx || !matches!(out[ci], HydratedSel::Compound(_)) {
                        return Err(bad_static("invalid complex tail in static IR"));
                    }
                    size = size
                        .checked_add(sizes[ci])
                        .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
                    bytes = bytes
                        .checked_add(node_bytes_tbl[ci].saturating_add(COMB_EXTRA_SIZE))
                        .ok_or_else(|| bad_static("static IR hydrated byte budget overflow"))?;
                    budget.preview_nodes_fit(size)?;
                    budget.preview_bytes_fit(bytes)?;
                    max_depth = max_depth.max(depths[ci]);
                }
                if max_depth.saturating_add(1) > MAX_HYDRATED_DEPTH {
                    return Err(bad_static("static IR selector depth exceeds limit"));
                }
                budget.charge_nodes(size)?;
                budget.charge_bytes(bytes)?;
                let HydratedSel::Compound(head_comp) = &out[hi] else {
                    unreachable!()
                };
                let mut tail = Vec::with_capacity(tail_len as usize);
                for chunk in pairs.as_chunks::<2>().0 {
                    let comb = StaticCombinator::from_u32(chunk[0])
                        .expect("validated")
                        .to_css();
                    let HydratedSel::Compound(comp) = &out[chunk[1] as usize] else {
                        unreachable!()
                    };
                    tail.push((comb, comp.clone()));
                }
                HydratedSel::Complex(ComplexSelector {
                    head: head_comp.clone(),
                    tail,
                })
            }
            StaticSelNode::RelSel { leading, selector } => {
                if matches!(leading, Some(StaticCombinator::SubsequentSibling)) {
                    return Err(bad_static(":has(~ ...) rejected in CURRENT static IR"));
                }
                let si = selector as usize;
                if si >= cur_idx || !matches!(out[si], HydratedSel::Complex(_)) {
                    return Err(bad_static("invalid RelSel child in static IR"));
                }
                size = size
                    .checked_add(sizes[si])
                    .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
                bytes = REL_SEL_SIZE
                    .checked_add(node_bytes_tbl[si])
                    .ok_or_else(|| bad_static("static IR hydrated byte budget overflow"))?;
                max_depth = max_depth.max(depths[si]);
                if max_depth.saturating_add(1) > MAX_HYDRATED_DEPTH {
                    return Err(bad_static("static IR selector depth exceeds limit"));
                }
                budget.charge_nodes(size)?;
                budget.charge_bytes(bytes)?;
                let HydratedSel::Complex(c) = &out[si] else {
                    unreachable!()
                };
                HydratedSel::RelSel(RelativeSelector {
                    leading: leading.map(StaticCombinator::to_css),
                    selector: c.clone(),
                })
            }
            StaticSelNode::List(s, len) => {
                let ids = u32_slice(u32s, s, len)?;
                if ids.is_empty() {
                    return Err(bad_static("empty selector list in static IR"));
                }
                bytes = SEL_LIST_SIZE;
                for &id in ids {
                    let i = id as usize;
                    if i >= cur_idx || !matches!(out[i], HydratedSel::Complex(_)) {
                        return Err(bad_static("invalid selector list child in static IR"));
                    }
                    size = size
                        .checked_add(sizes[i])
                        .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
                    bytes = bytes
                        .checked_add(node_bytes_tbl[i])
                        .ok_or_else(|| bad_static("static IR hydrated byte budget overflow"))?;
                    budget.preview_nodes_fit(size)?;
                    budget.preview_bytes_fit(bytes)?;
                    max_depth = max_depth.max(depths[i]);
                }
                if max_depth.saturating_add(1) > MAX_HYDRATED_DEPTH {
                    return Err(bad_static("static IR selector depth exceeds limit"));
                }
                budget.charge_nodes(size)?;
                budget.charge_bytes(bytes)?;
                let mut selectors = Vec::with_capacity(ids.len());
                for &id in ids {
                    let HydratedSel::Complex(c) = &out[id as usize] else {
                        unreachable!()
                    };
                    selectors.push(c.clone());
                }
                HydratedSel::List(SelectorList { selectors })
            }
        };
        out.push(built);
        sizes.push(size);
        node_bytes_tbl.push(bytes);
        depths.push(max_depth.saturating_add(1));
    }
    Ok((out, sizes, node_bytes_tbl))
}

pub(super) enum HydratedMedia {
    Cond(MediaCondition, Vec<MediaFeature>),
    Query(MediaQuery),
    List(MediaQueryList),
}

#[allow(clippy::too_many_arguments)]
pub(super) fn hydrate_media_nodes(
    strings: &[&str],
    u32s: &[u32],
    vals: &[CssValue],
    val_sizes: &[usize],
    val_bytes: &[usize],
    nodes: &[StaticMediaNode],
    budget: &mut HydrateBudget,
) -> Result<HydratedTable<HydratedMedia>, SheetParseError> {
    if nodes.len() > MAX_HYDRATED_TREE_NODES {
        return Err(bad_static("static IR media table exceeds node budget"));
    }
    budget.charge_bytes(
        nodes
            .len()
            .saturating_mul(std::mem::size_of::<HydratedMedia>()),
    )?;
    let mut out: Vec<HydratedMedia> = Vec::with_capacity(nodes.len());
    let mut sizes: Vec<usize> = Vec::with_capacity(nodes.len());
    let mut node_bytes_tbl: Vec<usize> = Vec::with_capacity(nodes.len());
    let mut depths: Vec<u16> = Vec::with_capacity(nodes.len());

    for (cur_idx, &node) in nodes.iter().enumerate() {
        let mut size = 1usize;
        let mut bytes: usize;
        let mut max_depth = 0u16;
        let built = match node {
            StaticMediaNode::Width(op, vi) | StaticMediaNode::Height(op, vi) => {
                let idx = vi as usize;
                let v = vals
                    .get(idx)
                    .ok_or_else(|| bad_static("media val index out of bounds in static IR"))?;
                if !super::capability_calc::is_static_length_value(v) {
                    return Err(bad_static("@media width/height requires a static length"));
                }
                size = 1usize
                    .checked_add(val_sizes[idx].saturating_mul(2))
                    .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
                // `MediaFeature` 同时存入 `MediaCondition::Feature` 与 `Vec<MediaFeature>`（2× 副本）。
                bytes = MEDIA_COND_SIZE.saturating_add(
                    MEDIA_FEAT_SIZE
                        .saturating_add(val_bytes[idx])
                        .saturating_mul(2),
                );
                budget.charge_nodes(size)?;
                budget.charge_bytes(bytes)?;
                let f = if matches!(node, StaticMediaNode::Width(..)) {
                    MediaFeature::Width {
                        op: op.to_css(),
                        value: v.clone(),
                    }
                } else {
                    MediaFeature::Height {
                        op: op.to_css(),
                        value: v.clone(),
                    }
                };
                HydratedMedia::Cond(MediaCondition::Feature(f.clone()), vec![f])
            }
            StaticMediaNode::Orientation(s) => {
                let v = str_at(strings, s)?;
                if !v.eq_ignore_ascii_case("portrait") && !v.eq_ignore_ascii_case("landscape") {
                    return Err(bad_static("invalid @media orientation in static IR"));
                }
                bytes = MEDIA_COND_SIZE
                    .saturating_add(MEDIA_FEAT_SIZE.saturating_add(v.len()).saturating_mul(2));
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                let f = MediaFeature::Orientation(v.to_owned());
                HydratedMedia::Cond(MediaCondition::Feature(f.clone()), vec![f])
            }
            StaticMediaNode::PrefersColorScheme(s) => {
                let v = str_at(strings, s)?;
                if !v.eq_ignore_ascii_case("light") && !v.eq_ignore_ascii_case("dark") {
                    return Err(bad_static("invalid prefers-color-scheme in static IR"));
                }
                bytes = MEDIA_COND_SIZE
                    .saturating_add(MEDIA_FEAT_SIZE.saturating_add(v.len()).saturating_mul(2));
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                let f = MediaFeature::PrefersColorScheme(v.to_owned());
                HydratedMedia::Cond(MediaCondition::Feature(f.clone()), vec![f])
            }
            StaticMediaNode::PrefersReducedMotion(s) => {
                let v = str_at(strings, s)?;
                if !v.eq_ignore_ascii_case("no-preference") && !v.eq_ignore_ascii_case("reduce") {
                    return Err(bad_static("invalid prefers-reduced-motion in static IR"));
                }
                bytes = MEDIA_COND_SIZE
                    .saturating_add(MEDIA_FEAT_SIZE.saturating_add(v.len()).saturating_mul(2));
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                let f = MediaFeature::PrefersReducedMotion(v.to_owned());
                HydratedMedia::Cond(MediaCondition::Feature(f.clone()), vec![f])
            }
            StaticMediaNode::PrefersContrast(s) => {
                let v = str_at(strings, s)?;
                if !["no-preference", "more", "less", "custom"]
                    .iter()
                    .any(|k| v.eq_ignore_ascii_case(k))
                {
                    return Err(bad_static("invalid prefers-contrast in static IR"));
                }
                bytes = MEDIA_COND_SIZE
                    .saturating_add(MEDIA_FEAT_SIZE.saturating_add(v.len()).saturating_mul(2));
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                let f = MediaFeature::PrefersContrast(v.to_owned());
                HydratedMedia::Cond(MediaCondition::Feature(f.clone()), vec![f])
            }
            StaticMediaNode::ForcedColors(s) => {
                let v = str_at(strings, s)?;
                if !v.eq_ignore_ascii_case("none") && !v.eq_ignore_ascii_case("active") {
                    return Err(bad_static("invalid forced-colors in static IR"));
                }
                bytes = MEDIA_COND_SIZE
                    .saturating_add(MEDIA_FEAT_SIZE.saturating_add(v.len()).saturating_mul(2));
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                let f = MediaFeature::ForcedColors(v.to_owned());
                HydratedMedia::Cond(MediaCondition::Feature(f.clone()), vec![f])
            }
            StaticMediaNode::Pointer(s) | StaticMediaNode::AnyPointer(s) => {
                let v = str_at(strings, s)?;
                if !["none", "coarse", "fine"]
                    .iter()
                    .any(|k| v.eq_ignore_ascii_case(k))
                {
                    return Err(bad_static("invalid pointer media feature in static IR"));
                }
                bytes = MEDIA_COND_SIZE
                    .saturating_add(MEDIA_FEAT_SIZE.saturating_add(v.len()).saturating_mul(2));
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                let owned = v.to_owned();
                let f = if matches!(node, StaticMediaNode::Pointer(_)) {
                    MediaFeature::Pointer(owned)
                } else {
                    MediaFeature::AnyPointer(owned)
                };
                HydratedMedia::Cond(MediaCondition::Feature(f.clone()), vec![f])
            }
            StaticMediaNode::Hover(s) | StaticMediaNode::AnyHover(s) => {
                let v = str_at(strings, s)?;
                if !v.eq_ignore_ascii_case("none") && !v.eq_ignore_ascii_case("hover") {
                    return Err(bad_static("invalid hover media feature in static IR"));
                }
                bytes = MEDIA_COND_SIZE
                    .saturating_add(MEDIA_FEAT_SIZE.saturating_add(v.len()).saturating_mul(2));
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                let owned = v.to_owned();
                let f = if matches!(node, StaticMediaNode::Hover(_)) {
                    MediaFeature::Hover(owned)
                } else {
                    MediaFeature::AnyHover(owned)
                };
                HydratedMedia::Cond(MediaCondition::Feature(f.clone()), vec![f])
            }
            StaticMediaNode::Not(child) => {
                let ci = child as usize;
                if ci >= cur_idx || !matches!(out[ci], HydratedMedia::Cond(..)) {
                    return Err(bad_static("invalid media Not child in static IR"));
                }
                size = size
                    .checked_add(sizes[ci])
                    .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
                bytes = MEDIA_COND_SIZE
                    .checked_add(node_bytes_tbl[ci])
                    .ok_or_else(|| bad_static("static IR hydrated byte budget overflow"))?;
                max_depth = max_depth.max(depths[ci]);
                if max_depth.saturating_add(1) > MAX_HYDRATED_DEPTH {
                    return Err(bad_static("static IR media depth exceeds limit"));
                }
                budget.charge_nodes(size)?;
                budget.charge_bytes(bytes)?;
                let HydratedMedia::Cond(c, feats) = &out[ci] else {
                    unreachable!()
                };
                HydratedMedia::Cond(MediaCondition::Not(Box::new(c.clone())), feats.clone())
            }
            StaticMediaNode::And(s, len) | StaticMediaNode::Or(s, len) => {
                let ids = u32_slice(u32s, s, len)?;
                if ids.is_empty() {
                    return Err(bad_static("empty media And/Or in static IR"));
                }
                bytes = MEDIA_COND_SIZE;
                for &id in ids {
                    let ci = id as usize;
                    if ci >= cur_idx || !matches!(out[ci], HydratedMedia::Cond(..)) {
                        return Err(bad_static("invalid media And/Or child in static IR"));
                    }
                    size = size
                        .checked_add(sizes[ci])
                        .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
                    bytes = bytes
                        .checked_add(node_bytes_tbl[ci])
                        .ok_or_else(|| bad_static("static IR hydrated byte budget overflow"))?;
                    budget.preview_nodes_fit(size)?;
                    budget.preview_bytes_fit(bytes)?;
                    max_depth = max_depth.max(depths[ci]);
                }
                if max_depth.saturating_add(1) > MAX_HYDRATED_DEPTH {
                    return Err(bad_static("static IR media depth exceeds limit"));
                }
                budget.charge_nodes(size)?;
                budget.charge_bytes(bytes)?;
                let mut children = Vec::with_capacity(ids.len());
                let mut feats = Vec::new();
                for &id in ids {
                    let HydratedMedia::Cond(c, f) = &out[id as usize] else {
                        unreachable!()
                    };
                    children.push(c.clone());
                    feats.extend(f.iter().cloned());
                }
                let cond = if matches!(node, StaticMediaNode::And(..)) {
                    MediaCondition::And(children)
                } else {
                    MediaCondition::Or(children)
                };
                HydratedMedia::Cond(cond, feats)
            }
            StaticMediaNode::Query {
                negated,
                media_type,
                condition,
            } => {
                if condition == NONE_U32 {
                    if media_type.is_none() {
                        return Err(bad_static("empty media query in static IR"));
                    }
                    bytes = MEDIA_QUERY_SIZE;
                    budget.charge_nodes(1)?;
                    budget.charge_bytes(bytes)?;
                    HydratedMedia::Query(MediaQuery {
                        negated,
                        media_type: media_type.map(StaticMediaType::to_css),
                        features: Vec::new(),
                        condition: None,
                    })
                } else {
                    let ci = condition as usize;
                    if ci >= cur_idx || !matches!(out[ci], HydratedMedia::Cond(..)) {
                        return Err(bad_static("invalid media query cond in static IR"));
                    }
                    size = size
                        .checked_add(sizes[ci])
                        .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
                    bytes = MEDIA_QUERY_SIZE
                        .checked_add(node_bytes_tbl[ci])
                        .ok_or_else(|| bad_static("static IR hydrated byte budget overflow"))?;
                    max_depth = max_depth.max(depths[ci]);
                    if max_depth.saturating_add(1) > MAX_HYDRATED_DEPTH {
                        return Err(bad_static("static IR media depth exceeds limit"));
                    }
                    budget.charge_nodes(size)?;
                    budget.charge_bytes(bytes)?;
                    let HydratedMedia::Cond(c, f) = &out[ci] else {
                        unreachable!()
                    };
                    HydratedMedia::Query(MediaQuery {
                        negated,
                        media_type: media_type.map(StaticMediaType::to_css),
                        features: f.clone(),
                        condition: Some(c.clone()),
                    })
                }
            }
            StaticMediaNode::List(s, len) => {
                let ids = u32_slice(u32s, s, len)?;
                if ids.is_empty() {
                    return Err(bad_static("empty media query list in static IR"));
                }
                bytes = MEDIA_LIST_SIZE;
                for &id in ids {
                    let qi = id as usize;
                    if qi >= cur_idx || !matches!(out[qi], HydratedMedia::Query(_)) {
                        return Err(bad_static("invalid media list child in static IR"));
                    }
                    size = size
                        .checked_add(sizes[qi])
                        .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
                    bytes = bytes
                        .checked_add(node_bytes_tbl[qi])
                        .ok_or_else(|| bad_static("static IR hydrated byte budget overflow"))?;
                    budget.preview_nodes_fit(size)?;
                    budget.preview_bytes_fit(bytes)?;
                    max_depth = max_depth.max(depths[qi]);
                }
                if max_depth.saturating_add(1) > MAX_HYDRATED_DEPTH {
                    return Err(bad_static("static IR media depth exceeds limit"));
                }
                budget.charge_nodes(size)?;
                budget.charge_bytes(bytes)?;
                let mut queries = Vec::with_capacity(ids.len());
                for &id in ids {
                    let HydratedMedia::Query(q) = &out[id as usize] else {
                        unreachable!()
                    };
                    queries.push(q.clone());
                }
                HydratedMedia::List(MediaQueryList { queries })
            }
        };
        out.push(built);
        sizes.push(size);
        node_bytes_tbl.push(bytes);
        depths.push(max_depth.saturating_add(1));
    }
    Ok((out, sizes, node_bytes_tbl))
}

pub(super) enum HydratedContainer {
    Cond(ContainerCondition, Vec<ContainerFeature>),
    Query(ContainerQuery),
}

#[allow(clippy::too_many_arguments)]
pub(super) fn hydrate_container_nodes(
    strings: &[&str],
    u32s: &[u32],
    vals: &[CssValue],
    val_sizes: &[usize],
    val_bytes: &[usize],
    nodes: &[StaticContainerNode],
    budget: &mut HydrateBudget,
) -> Result<HydratedTable<HydratedContainer>, SheetParseError> {
    if nodes.len() > MAX_HYDRATED_TREE_NODES {
        return Err(bad_static("static IR container table exceeds node budget"));
    }
    budget.charge_bytes(
        nodes
            .len()
            .saturating_mul(std::mem::size_of::<HydratedContainer>()),
    )?;
    let mut out: Vec<HydratedContainer> = Vec::with_capacity(nodes.len());
    let mut sizes: Vec<usize> = Vec::with_capacity(nodes.len());
    let mut node_bytes_tbl: Vec<usize> = Vec::with_capacity(nodes.len());
    let mut depths: Vec<u16> = Vec::with_capacity(nodes.len());

    for (cur_idx, &node) in nodes.iter().enumerate() {
        let mut size = 1usize;
        let mut bytes: usize;
        let mut max_depth = 0u16;
        let built = match node {
            StaticContainerNode::InlineSize(op, vi) | StaticContainerNode::BlockSize(op, vi) => {
                let idx = vi as usize;
                let v = vals
                    .get(idx)
                    .ok_or_else(|| bad_static("container val index out of bounds in static IR"))?;
                if !super::capability_calc::is_static_length_value(v) {
                    return Err(bad_static(
                        "@container size condition requires a static length",
                    ));
                }
                size = 1usize
                    .checked_add(val_sizes[idx].saturating_mul(2))
                    .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
                // `ContainerFeature` 同时存入 `ContainerCondition::Feature` 与 `Vec<ContainerFeature>`（2× 副本）。
                bytes = CONT_COND_SIZE.saturating_add(
                    CONT_FEAT_SIZE
                        .saturating_add(val_bytes[idx])
                        .saturating_mul(2),
                );
                budget.charge_nodes(size)?;
                budget.charge_bytes(bytes)?;
                let f = if matches!(node, StaticContainerNode::InlineSize(..)) {
                    ContainerFeature::InlineSize {
                        op: op.to_css(),
                        value: v.clone(),
                    }
                } else {
                    ContainerFeature::BlockSize {
                        op: op.to_css(),
                        value: v.clone(),
                    }
                };
                HydratedContainer::Cond(ContainerCondition::Feature(f.clone()), vec![f])
            }
            StaticContainerNode::Not(child) => {
                let ci = child as usize;
                if ci >= cur_idx || !matches!(out[ci], HydratedContainer::Cond(..)) {
                    return Err(bad_static("invalid container Not child in static IR"));
                }
                size = size
                    .checked_add(sizes[ci])
                    .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
                bytes = CONT_COND_SIZE
                    .checked_add(node_bytes_tbl[ci])
                    .ok_or_else(|| bad_static("static IR hydrated byte budget overflow"))?;
                max_depth = max_depth.max(depths[ci]);
                if max_depth.saturating_add(1) > MAX_HYDRATED_DEPTH {
                    return Err(bad_static("static IR container depth exceeds limit"));
                }
                budget.charge_nodes(size)?;
                budget.charge_bytes(bytes)?;
                let HydratedContainer::Cond(c, f) = &out[ci] else {
                    unreachable!()
                };
                HydratedContainer::Cond(ContainerCondition::Not(Box::new(c.clone())), f.clone())
            }
            StaticContainerNode::And(s, len) | StaticContainerNode::Or(s, len) => {
                let ids = u32_slice(u32s, s, len)?;
                if ids.is_empty() {
                    return Err(bad_static("empty container And/Or in static IR"));
                }
                bytes = CONT_COND_SIZE;
                for &id in ids {
                    let ci = id as usize;
                    if ci >= cur_idx || !matches!(out[ci], HydratedContainer::Cond(..)) {
                        return Err(bad_static("invalid container And/Or child in static IR"));
                    }
                    size = size
                        .checked_add(sizes[ci])
                        .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
                    bytes = bytes
                        .checked_add(node_bytes_tbl[ci])
                        .ok_or_else(|| bad_static("static IR hydrated byte budget overflow"))?;
                    budget.preview_nodes_fit(size)?;
                    budget.preview_bytes_fit(bytes)?;
                    max_depth = max_depth.max(depths[ci]);
                }
                if max_depth.saturating_add(1) > MAX_HYDRATED_DEPTH {
                    return Err(bad_static("static IR container depth exceeds limit"));
                }
                budget.charge_nodes(size)?;
                budget.charge_bytes(bytes)?;
                let mut children = Vec::with_capacity(ids.len());
                let mut feats = Vec::new();
                for &id in ids {
                    let HydratedContainer::Cond(c, f) = &out[id as usize] else {
                        unreachable!()
                    };
                    children.push(c.clone());
                    feats.extend(f.iter().cloned());
                }
                let cond = if matches!(node, StaticContainerNode::And(..)) {
                    ContainerCondition::And(children)
                } else {
                    ContainerCondition::Or(children)
                };
                HydratedContainer::Cond(cond, feats)
            }
            StaticContainerNode::Query {
                name,
                negated,
                condition,
            } => {
                let ci = condition as usize;
                if ci >= cur_idx || !matches!(out[ci], HydratedContainer::Cond(..)) {
                    return Err(bad_static("invalid container query cond in static IR"));
                }
                let cname = opt_str_at(strings, name)?;
                if let Some(n) = cname
                    && (n.is_empty()
                        || n.len() > MAX_INTERNED_NAME_BYTES
                        || [
                            "none",
                            "and",
                            "or",
                            "not",
                            "default",
                            "initial",
                            "inherit",
                            "unset",
                            "revert",
                            "revert-layer",
                        ]
                        .iter()
                        .any(|k| n.eq_ignore_ascii_case(k)))
                {
                    return Err(bad_static(
                        "invalid or reserved @container query name in static IR",
                    ));
                }
                size = size
                    .checked_add(sizes[ci])
                    .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
                bytes = CONT_QUERY_SIZE
                    .saturating_add(cname.map_or(0, str::len))
                    .checked_add(node_bytes_tbl[ci])
                    .ok_or_else(|| bad_static("static IR hydrated byte budget overflow"))?;
                max_depth = max_depth.max(depths[ci]);
                if max_depth.saturating_add(1) > MAX_HYDRATED_DEPTH {
                    return Err(bad_static("static IR container depth exceeds limit"));
                }
                budget.charge_nodes(size)?;
                budget.charge_bytes(bytes)?;
                let HydratedContainer::Cond(c, f) = &out[ci] else {
                    unreachable!()
                };
                HydratedContainer::Query(ContainerQuery {
                    name: cname.map(str::to_owned),
                    negated,
                    features: f.clone(),
                    condition: Some(c.clone()),
                })
            }
        };
        out.push(built);
        sizes.push(size);
        node_bytes_tbl.push(bytes);
        depths.push(max_depth.saturating_add(1));
    }
    Ok((out, sizes, node_bytes_tbl))
}

pub(super) fn hydrate_syntax_nodes(
    strings: &[&str],
    u32s: &[u32],
    nodes: &[StaticSyntaxNode],
    budget: &mut HydrateBudget,
) -> Result<HydratedTable<PropertySyntax>, SheetParseError> {
    if nodes.len() > MAX_HYDRATED_TREE_NODES {
        return Err(bad_static("static IR syntax table exceeds node budget"));
    }
    budget.charge_bytes(nodes.len().saturating_mul(PROP_SYNTAX_SIZE))?;
    let mut out: Vec<PropertySyntax> = Vec::with_capacity(nodes.len());
    let mut sizes: Vec<usize> = Vec::with_capacity(nodes.len());
    let mut node_bytes_tbl: Vec<usize> = Vec::with_capacity(nodes.len());
    let mut depths: Vec<u16> = Vec::with_capacity(nodes.len());

    for (cur_idx, &node) in nodes.iter().enumerate() {
        let mut size = 1usize;
        let mut bytes: usize;
        let mut max_depth = 0u16;
        let built = match node {
            StaticSyntaxNode::Universal => {
                bytes = PROP_SYNTAX_SIZE;
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                PropertySyntax::Universal
            }
            StaticSyntaxNode::Length => {
                bytes = PROP_SYNTAX_SIZE;
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                PropertySyntax::Length
            }
            StaticSyntaxNode::Percentage => {
                bytes = PROP_SYNTAX_SIZE;
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                PropertySyntax::Percentage
            }
            StaticSyntaxNode::LengthPercentage => {
                bytes = PROP_SYNTAX_SIZE;
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                PropertySyntax::LengthPercentage
            }
            StaticSyntaxNode::Color => {
                bytes = PROP_SYNTAX_SIZE;
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                PropertySyntax::Color
            }
            StaticSyntaxNode::Number => {
                bytes = PROP_SYNTAX_SIZE;
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                PropertySyntax::Number
            }
            StaticSyntaxNode::Integer => {
                bytes = PROP_SYNTAX_SIZE;
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                PropertySyntax::Integer
            }
            StaticSyntaxNode::Angle => {
                bytes = PROP_SYNTAX_SIZE;
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                PropertySyntax::Angle
            }
            StaticSyntaxNode::Time => {
                bytes = PROP_SYNTAX_SIZE;
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                PropertySyntax::Time
            }
            StaticSyntaxNode::Resolution => {
                bytes = PROP_SYNTAX_SIZE;
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                PropertySyntax::Resolution
            }
            StaticSyntaxNode::CustomIdent => {
                bytes = PROP_SYNTAX_SIZE;
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                PropertySyntax::CustomIdent
            }
            StaticSyntaxNode::StringVal => {
                bytes = PROP_SYNTAX_SIZE;
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                PropertySyntax::StringVal
            }
            StaticSyntaxNode::Url => {
                bytes = PROP_SYNTAX_SIZE;
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                PropertySyntax::Url
            }
            StaticSyntaxNode::Image => {
                bytes = PROP_SYNTAX_SIZE;
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                PropertySyntax::Image
            }
            StaticSyntaxNode::TransformFunction => {
                bytes = PROP_SYNTAX_SIZE;
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                PropertySyntax::TransformFunction
            }
            StaticSyntaxNode::TransformList => {
                bytes = PROP_SYNTAX_SIZE;
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                PropertySyntax::TransformList
            }
            StaticSyntaxNode::Ident(s) => {
                let txt = str_at(strings, s)?;
                if txt.is_empty()
                    || txt.len() > MAX_INTERNED_NAME_BYTES
                    || [
                        "initial",
                        "inherit",
                        "unset",
                        "revert",
                        "revert-layer",
                        "default",
                    ]
                    .iter()
                    .any(|kw| txt.eq_ignore_ascii_case(kw))
                {
                    return Err(bad_static("invalid @property syntax Ident in static IR"));
                }
                bytes = PROP_SYNTAX_SIZE.saturating_add(txt.len());
                budget.charge_nodes(1)?;
                budget.charge_bytes(bytes)?;
                PropertySyntax::Ident(txt.to_owned())
            }
            StaticSyntaxNode::Union(s, len) => {
                let ids = u32_slice(u32s, s, len)?;
                if ids.len() < 2 {
                    return Err(bad_static(
                        "@property syntax Union requires at least two branches in static IR",
                    ));
                }
                bytes = PROP_SYNTAX_SIZE;
                for &id in ids {
                    let i = id as usize;
                    if i >= cur_idx {
                        return Err(bad_static("non-post-order syntax union in static IR"));
                    }
                    if matches!(out[i], PropertySyntax::Universal | PropertySyntax::Union(_)) {
                        return Err(bad_static(
                            "Universal or nested Union syntax cannot appear in Union",
                        ));
                    }
                    size = size
                        .checked_add(sizes[i])
                        .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
                    bytes = bytes
                        .checked_add(node_bytes_tbl[i])
                        .ok_or_else(|| bad_static("static IR hydrated byte budget overflow"))?;
                    budget.preview_nodes_fit(size)?;
                    budget.preview_bytes_fit(bytes)?;
                    max_depth = max_depth.max(depths[i]);
                }
                if max_depth.saturating_add(1) > MAX_HYDRATED_DEPTH {
                    return Err(bad_static("static IR syntax depth exceeds limit"));
                }
                budget.charge_nodes(size)?;
                budget.charge_bytes(bytes)?;
                let mut items = Vec::with_capacity(ids.len());
                for &id in ids {
                    items.push(out[id as usize].clone());
                }
                PropertySyntax::Union(items)
            }
            StaticSyntaxNode::Multiplier(child, is_comma) => {
                let i = child as usize;
                if i >= cur_idx {
                    return Err(bad_static("non-post-order syntax multiplier in static IR"));
                }
                if matches!(
                    out[i],
                    PropertySyntax::Universal
                        | PropertySyntax::Union(_)
                        | PropertySyntax::Multiplier(_, _)
                        | PropertySyntax::TransformList
                ) {
                    return Err(bad_static("invalid @property syntax multiplier target"));
                }
                size = size
                    .checked_add(sizes[i])
                    .ok_or_else(|| bad_static("static IR hydrated AST node budget overflow"))?;
                bytes = PROP_SYNTAX_SIZE
                    .checked_add(node_bytes_tbl[i])
                    .ok_or_else(|| bad_static("static IR hydrated byte budget overflow"))?;
                max_depth = max_depth.max(depths[i]);
                if max_depth.saturating_add(1) > MAX_HYDRATED_DEPTH {
                    return Err(bad_static("static IR syntax depth exceeds limit"));
                }
                budget.charge_nodes(size)?;
                budget.charge_bytes(bytes)?;
                PropertySyntax::Multiplier(
                    Box::new(out[i].clone()),
                    if is_comma { '#' } else { '+' },
                )
            }
        };
        out.push(built);
        sizes.push(size);
        node_bytes_tbl.push(bytes);
        depths.push(max_depth.saturating_add(1));
    }
    Ok((out, sizes, node_bytes_tbl))
}
