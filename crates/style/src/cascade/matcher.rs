//! CSS Selectors Level 4 选择器匹配与 `@media` / `@container` / `@supports` / `@starting-style` 求值。
//!
//! `@media` 与 `@container` 均严格采用 Kleene 三值逻辑（`True` / `False` / `Unknown`），
//! 使缺失查询容器或未知媒体特性在 `not (...)` 取反下保持 `Unknown` 并在顶层坍缩为 `false`，
//! 与 CSS Media Queries 4 及 CSS Containment 3 规范一致。

use zenui_css::at_rule::{
    ContainerCondition, ContainerFeature, ContainerQuery, MediaCondition, MediaFeature, MediaQuery,
    MediaQueryList, MediaType, RangeOp, SupportsCondition,
};
use zenui_css::parser::{RuleCondition, parse_inline_style};
use zenui_css::selector::{
    AttrCaseSensitivity, AttrMatcher, AttributeSelector, Combinator, ComplexSelector,
    CompoundSelector, ElementSelector, PseudoClass, PseudoElement, RelativeSelector, SelectorList,
    SimpleSelector, TextDirection,
};
use zenui_css::value::{CssColor, CssValue, Unit};

use super::capability::{CapabilityMatrix, CapabilityProfile};
use super::facts::{
    ContainerTypeFact, ElementTree, Environment, Facts, FactsInner, NodeFacts, NodeId,
    PseudoStateFlags,
};
use super::property::{PropertyId, StandardProperty};
use super::sheet::CascadeSpecificity;
use super::types::{
    CascadeDirection, CascadeMediaType, CascadePseudoElement, ColorSchemePref, ContrastPref,
    ForcedColorsPref, HoverPref, PointerPref, ReducedMotionPref,
};
use super::value::css_value_contains_var;

/// Kleene 三值逻辑：供 `@media` 与 `@container` 布尔树求值使用。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TriBool {
    True,
    False,
    Unknown,
}

impl TriBool {
    const fn from_bool(b: bool) -> Self {
        if b { Self::True } else { Self::False }
    }

    const fn not(self) -> Self {
        match self {
            Self::True => Self::False,
            Self::False => Self::True,
            Self::Unknown => Self::Unknown,
        }
    }

    const fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::False, _) | (_, Self::False) => Self::False,
            (Self::True, Self::True) => Self::True,
            _ => Self::Unknown,
        }
    }

    const fn or(self, other: Self) -> Self {
        match (self, other) {
            (Self::True, _) | (_, Self::True) => Self::True,
            (Self::False, Self::False) => Self::False,
            _ => Self::Unknown,
        }
    }

    const fn is_true(self) -> bool {
        matches!(self, Self::True)
    }
}

/// 判断规则的全部外层条件（`@media`、`@container`、`@supports`、`@starting-style`）是否同时成立。
pub(crate) fn conditions_active(
    conditions: &[RuleCondition],
    facts: &Facts,
    env: &Environment,
) -> bool {
    conditions.iter().all(|cond| match cond {
        RuleCondition::Media(list) => eval_media_query_list(list, env),
        RuleCondition::Container(query) => eval_container_query(query, facts, env),
        RuleCondition::Supports(sup) => eval_supports_condition(sup, env.capability),
        RuleCondition::StartingStyle => facts
            .subject()
            .is_some_and(|n| n.states.contains(PseudoStateFlags::STARTING_STYLE)),
    })
}

/// 在给定能力矩阵下求值 `@supports` 条件。
///
/// - [`CapabilityProfile::Current`] 委托给 [`CapabilityMatrix::evaluate_supports`]（严格遵循 S01 能力矩阵）；
/// - [`CapabilityProfile::FullCascade`] 按标准 CSS 属性与语法校验（使 `display: unknown-prop`、
///   `display: bogus`、`margin-trim: block`、`-moz-orient: inline` 正确返回 `false`，而
///   `display: grid`、`color: color-mix(in lab, red, red)`、`color: rgb(from red r g b)` 返回 `true`）。
pub(crate) fn eval_supports_condition(cond: &SupportsCondition, matrix: CapabilityMatrix) -> bool {
    if matrix.profile() == CapabilityProfile::Current {
        return matrix.evaluate_supports(cond);
    }
    cond.evaluate(&|prop, val| full_cascade_supports_decl(prop, val), &|sel| {
        zenui_css::selector::parse_selector_list(
            sel,
            zenui_css::selector::SelectorProfile::FullCascade,
        )
        .is_ok()
    })
}

fn full_cascade_supports_decl(property: &str, value: &str) -> bool {
    let prop_trimmed = property.trim();
    let val_trimmed = value.trim();
    if prop_trimmed.is_empty() || val_trimmed.is_empty() {
        return false;
    }
    let decl_text = format!("{prop_trimmed}: {val_trimmed}");
    let Ok(parsed) = parse_inline_style(&decl_text) else {
        return false;
    };
    let [decl] = parsed.as_slice() else {
        return false;
    };
    if PropertyId::is_valid_custom_name(&decl.property) {
        return true;
    }
    let lower = decl.property.to_ascii_lowercase();
    let Some(std_prop) = StandardProperty::from_css_name(&lower) else {
        return false;
    };
    if css_value_contains_var(&decl.value) {
        return true;
    }
    full_cascade_supports_property_value(std_prop, &decl.value, val_trimmed)
}

fn full_cascade_supports_property_value(
    prop: StandardProperty,
    value: &CssValue,
    raw_value: &str,
) -> bool {
    if matches!(value, CssValue::Wide(_)) {
        return true;
    }
    match prop {
        StandardProperty::Display => matches!(
            value,
            CssValue::Ident(s)
                if matches!(
                    s.to_ascii_lowercase().as_str(),
                    "block"
                        | "inline"
                        | "inline-block"
                        | "flow-root"
                        | "flex"
                        | "inline-flex"
                        | "grid"
                        | "inline-grid"
                        | "contents"
                        | "none"
                        | "table"
                        | "inline-table"
                        | "table-row"
                        | "table-cell"
                        | "list-item"
                )
        ),
        StandardProperty::Color
        | StandardProperty::BackgroundColor
        | StandardProperty::BorderColor
        | StandardProperty::BorderTopColor
        | StandardProperty::BorderRightColor
        | StandardProperty::BorderBottomColor
        | StandardProperty::BorderLeftColor
        | StandardProperty::OutlineColor
        | StandardProperty::TextDecorationColor
        | StandardProperty::CaretColor => {
            matches!(value, CssValue::Color(_))
                || matches!(
                    value,
                    CssValue::Function { name, .. }
                        if matches!(
                            name.as_str(),
                            "rgb"
                                | "rgba"
                                | "hsl"
                                | "hsla"
                                | "hwb"
                                | "lab"
                                | "lch"
                                | "oklab"
                                | "oklch"
                                | "color"
                                | "color-mix"
                                | "light-dark"
                        )
                )
        }
        StandardProperty::BackgroundImage => {
            matches!(value, CssValue::Ident(s) if s.eq_ignore_ascii_case("none"))
                || matches!(
                    value,
                    CssValue::Function { name, .. }
                        if matches!(
                            name.as_str(),
                            "linear-gradient"
                                | "radial-gradient"
                                | "conic-gradient"
                                | "repeating-linear-gradient"
                                | "repeating-radial-gradient"
                                | "repeating-conic-gradient"
                                | "url"
                        )
                )
        }
        StandardProperty::WebkitHyphens => {
            // Chrome 158（blink）支持 `-webkit-hyphens: none/auto/manual`，与语料一致。
            matches!(
                value,
                CssValue::Ident(s)
                    if matches!(
                        s.to_ascii_lowercase().as_str(),
                        "none" | "manual" | "auto"
                    )
            )
        }
        _ => {
            // 对其余已知标准属性检查非空且未退化为无效未知函数。
            !raw_value.is_empty()
                && !matches!(value, CssValue::Color(CssColor::Named { name: "", .. }))
        }
    }
}

fn eval_media_query_list(list: &MediaQueryList, env: &Environment) -> bool {
    if list.queries.is_empty() {
        return true;
    }
    list.queries
        .iter()
        .any(|q| eval_media_query(q, env).is_true())
}

fn eval_media_query(query: &MediaQuery, env: &Environment) -> TriBool {
    let type_match = match query.media_type {
        None | Some(MediaType::All) => TriBool::True,
        Some(MediaType::Screen) => TriBool::from_bool(env.media_type == CascadeMediaType::Screen),
        Some(MediaType::Print) => TriBool::from_bool(env.media_type == CascadeMediaType::Print),
    };
    let cond_match = match &query.condition {
        Some(cond) => eval_media_condition(cond, env),
        None => TriBool::True,
    };
    let combined = type_match.and(cond_match);
    if query.negated {
        combined.not()
    } else {
        combined
    }
}

fn eval_media_condition(cond: &MediaCondition, env: &Environment) -> TriBool {
    match cond {
        MediaCondition::Feature(feat) => eval_media_feature(feat, env),
        MediaCondition::Not(inner) => eval_media_condition(inner, env).not(),
        MediaCondition::And(items) => {
            let mut acc = TriBool::True;
            for item in items {
                acc = acc.and(eval_media_condition(item, env));
            }
            acc
        }
        MediaCondition::Or(items) => {
            let mut acc = TriBool::False;
            for item in items {
                acc = acc.or(eval_media_condition(item, env));
            }
            acc
        }
    }
}

fn eval_media_feature(feat: &MediaFeature, env: &Environment) -> TriBool {
    match feat {
        MediaFeature::Width { op, value } => {
            let Some(rhs) = eval_query_length_px(value, env) else {
                return TriBool::Unknown;
            };
            TriBool::from_bool(compare_range(env.viewport_width.to_f64_px(), *op, rhs))
        }
        MediaFeature::Height { op, value } => {
            let Some(rhs) = eval_query_length_px(value, env) else {
                return TriBool::Unknown;
            };
            TriBool::from_bool(compare_range(env.viewport_height.to_f64_px(), *op, rhs))
        }
        MediaFeature::Orientation(val) => {
            let is_portrait = env.viewport_height >= env.viewport_width;
            match val.to_ascii_lowercase().as_str() {
                "portrait" => TriBool::from_bool(is_portrait),
                "landscape" => TriBool::from_bool(!is_portrait),
                _ => TriBool::Unknown,
            }
        }
        MediaFeature::PrefersColorScheme(val) => match val.to_ascii_lowercase().as_str() {
            "light" => TriBool::from_bool(env.color_scheme == ColorSchemePref::Light),
            "dark" => TriBool::from_bool(env.color_scheme == ColorSchemePref::Dark),
            _ => TriBool::Unknown,
        },
        MediaFeature::PrefersReducedMotion(val) => match val.to_ascii_lowercase().as_str() {
            "no-preference" => {
                TriBool::from_bool(env.reduced_motion == ReducedMotionPref::NoPreference)
            }
            "reduce" => TriBool::from_bool(env.reduced_motion == ReducedMotionPref::Reduce),
            _ => TriBool::Unknown,
        },
        MediaFeature::PrefersContrast(val) => match val.to_ascii_lowercase().as_str() {
            "no-preference" => TriBool::from_bool(env.contrast == ContrastPref::NoPreference),
            "more" => TriBool::from_bool(env.contrast == ContrastPref::More),
            "less" => TriBool::from_bool(env.contrast == ContrastPref::Less),
            "custom" => TriBool::from_bool(env.contrast == ContrastPref::Custom),
            _ => TriBool::Unknown,
        },
        MediaFeature::ForcedColors(val) => match val.to_ascii_lowercase().as_str() {
            "none" => TriBool::from_bool(env.forced_colors == ForcedColorsPref::None),
            "active" => TriBool::from_bool(env.forced_colors == ForcedColorsPref::Active),
            _ => TriBool::Unknown,
        },
        MediaFeature::Pointer(val) => match val.to_ascii_lowercase().as_str() {
            "none" => TriBool::from_bool(env.pointer == PointerPref::None),
            "coarse" => TriBool::from_bool(env.pointer == PointerPref::Coarse),
            "fine" => TriBool::from_bool(env.pointer == PointerPref::Fine),
            _ => TriBool::Unknown,
        },
        MediaFeature::AnyPointer(val) => match val.to_ascii_lowercase().as_str() {
            "none" => TriBool::from_bool(env.any_pointer == PointerPref::None),
            "coarse" => TriBool::from_bool(env.any_pointer == PointerPref::Coarse),
            "fine" => TriBool::from_bool(env.any_pointer == PointerPref::Fine),
            _ => TriBool::Unknown,
        },
        MediaFeature::Hover(val) => match val.to_ascii_lowercase().as_str() {
            "none" => TriBool::from_bool(env.hover == HoverPref::None),
            "hover" => TriBool::from_bool(env.hover == HoverPref::Hover),
            _ => TriBool::Unknown,
        },
        MediaFeature::AnyHover(val) => match val.to_ascii_lowercase().as_str() {
            "none" => TriBool::from_bool(env.any_hover == HoverPref::None),
            "hover" => TriBool::from_bool(env.any_hover == HoverPref::Hover),
            _ => TriBool::Unknown,
        },
        MediaFeature::Other { .. } => TriBool::Unknown,
    }
}

fn eval_container_query(query: &ContainerQuery, facts: &Facts, env: &Environment) -> bool {
    let needs_block = query
        .features
        .iter()
        .any(|f| matches!(f, ContainerFeature::BlockSize { .. }));
    let needs_inline = query
        .features
        .iter()
        .any(|f| matches!(f, ContainerFeature::InlineSize { .. }));
    let Some((width_px, height_px)) =
        find_nearest_container(facts, query.name.as_deref(), needs_inline, needs_block)
    else {
        // CSS Containment 3: 没有匹配的祖先尺寸容器时整条查询为 Unknown（即使顶层带 `not` 也不命中）。
        return false;
    };
    let result = match &query.condition {
        Some(cond) => eval_container_condition(cond, width_px, height_px, env),
        None => TriBool::True,
    };
    let final_tri = if query.negated { result.not() } else { result };
    final_tri.is_true()
}

fn find_nearest_container(
    facts: &Facts,
    target_name: Option<&str>,
    needs_inline: bool,
    needs_block: bool,
) -> Option<(f64, f64)> {
    let FactsInner::InTree { tree, node } = &facts.inner else {
        return None;
    };
    let mut cursor = tree.parent(*node);
    while let Some(ancestor_id) = cursor {
        let ancestor = tree.tree_node(ancestor_id)?;
        let axis_ok = if needs_block {
            ancestor.facts.container_type == ContainerTypeFact::Size
        } else if needs_inline {
            matches!(
                ancestor.facts.container_type,
                ContainerTypeFact::InlineSize | ContainerTypeFact::Size
            )
        } else {
            ancestor.facts.container_type != ContainerTypeFact::Normal
        };
        let name_ok = match target_name {
            None => true,
            Some(name) => ancestor.facts.container_names.iter().any(|n| n == name),
        };
        if axis_ok && name_ok {
            return ancestor
                .facts
                .container_size
                .map(|(w, h)| (w.to_f64_px(), h.to_f64_px()));
        }
        cursor = ancestor.parent;
    }
    None
}

fn eval_container_condition(
    cond: &ContainerCondition,
    width_px: f64,
    height_px: f64,
    env: &Environment,
) -> TriBool {
    match cond {
        ContainerCondition::Feature(feat) => match feat {
            ContainerFeature::InlineSize { op, value } => {
                let Some(rhs) = eval_query_length_px(value, env) else {
                    return TriBool::Unknown;
                };
                TriBool::from_bool(compare_range(width_px, *op, rhs))
            }
            ContainerFeature::BlockSize { op, value } => {
                let Some(rhs) = eval_query_length_px(value, env) else {
                    return TriBool::Unknown;
                };
                TriBool::from_bool(compare_range(height_px, *op, rhs))
            }
            ContainerFeature::Other(_) => TriBool::Unknown,
        },
        ContainerCondition::Not(inner) => {
            eval_container_condition(inner, width_px, height_px, env).not()
        }
        ContainerCondition::And(items) => {
            let mut acc = TriBool::True;
            for item in items {
                acc = acc.and(eval_container_condition(item, width_px, height_px, env));
            }
            acc
        }
        ContainerCondition::Or(items) => {
            let mut acc = TriBool::False;
            for item in items {
                acc = acc.or(eval_container_condition(item, width_px, height_px, env));
            }
            acc
        }
    }
}

/// 媒体/容器查询中的长度换算：`rem`/`em` 始终按未乘 `text_scale` 的初始根字号计算（ADR-0075）。
fn eval_query_length_px(value: &CssValue, env: &Environment) -> Option<f64> {
    let base_rem = env.initial_root_font_size.to_f64_px();
    match value {
        CssValue::Number(v) if *v == 0.0 => Some(0.0),
        CssValue::Dimension { value: v, unit } => match unit {
            Unit::Px => Some(*v),
            Unit::Pt => Some(*v * (96.0 / 72.0)),
            Unit::Rem | Unit::Em => Some(*v * base_rem),
            Unit::Vw | Unit::Dvw | Unit::Svw | Unit::Lvw => {
                Some(*v * env.viewport_width.to_f64_px() / 100.0)
            }
            Unit::Vh | Unit::Dvh | Unit::Svh | Unit::Lvh => {
                Some(*v * env.viewport_height.to_f64_px() / 100.0)
            }
            Unit::Other(u) => match u.as_str() {
                "in" => Some(*v * 96.0),
                "cm" => Some(*v * (96.0 / 2.54)),
                "mm" => Some(*v * (96.0 / 25.4)),
                "pc" => Some(*v * 16.0),
                "q" => Some(*v * (96.0 / 101.6)),
                _ => None,
            },
            _ => None,
        },
        CssValue::Calc(expr) => {
            let ctx = super::calc_eval::CalcContext {
                root_font_size_px: base_rem,
                elem_font_size_px: base_rem,
                viewport_width_px: env.viewport_width.to_f64_px(),
                viewport_height_px: env.viewport_height.to_f64_px(),
                text_scale: 1.0,
                scale_absolute_lengths: false,
            };
            super::calc_eval::eval_calc_to_px(expr, &ctx)
        }
        _ => None,
    }
}

fn compare_range(lhs: f64, op: RangeOp, rhs: f64) -> bool {
    const EPS: f64 = 1e-6;
    match op {
        RangeOp::Lt => lhs < rhs - EPS,
        RangeOp::Le => lhs <= rhs + EPS,
        RangeOp::Gt => lhs > rhs + EPS,
        RangeOp::Ge => lhs >= rhs - EPS,
        RangeOp::Eq => (lhs - rhs).abs() <= EPS,
    }
}

/// 匹配选择器列表，返回所有实际命中分支中的最高特异性（未命中返回 `None`）。
pub(crate) fn match_selector_list(
    list: &SelectorList,
    facts: &Facts,
    env: &Environment,
) -> Option<CascadeSpecificity> {
    let mut best: Option<CascadeSpecificity> = None;
    for sel in &list.selectors {
        if match_complex_for_subject(sel, facts, env) {
            let spec = CascadeSpecificity::from_css(sel.specificity());
            best = Some(best.map_or(spec, |prev| prev.max(spec)));
        }
    }
    best
}

fn match_complex_for_subject(sel: &ComplexSelector, facts: &Facts, env: &Environment) -> bool {
    let subject = sel.subject();
    if !pseudo_element_matches(subject.pseudo_element.as_ref(), facts.pseudo_element) {
        return false;
    }
    match &facts.inner {
        FactsInner::Standalone(node) => {
            if !sel.tail.is_empty() {
                return false;
            }
            match_compound_standalone(&sel.head, node, env)
        }
        FactsInner::InTree { tree, node } => match_complex_in_tree(sel, tree, *node, env, true),
    }
}

fn pseudo_element_matches(
    sel_pe: Option<&PseudoElement>,
    target_pe: Option<CascadePseudoElement>,
) -> bool {
    matches!(
        (sel_pe, target_pe),
        (None, None)
            | (
                Some(PseudoElement::Before),
                Some(CascadePseudoElement::Before)
            )
            | (
                Some(PseudoElement::After),
                Some(CascadePseudoElement::After)
            )
            | (
                Some(PseudoElement::Placeholder),
                Some(CascadePseudoElement::Placeholder)
            )
            | (
                Some(PseudoElement::Selection),
                Some(CascadePseudoElement::Selection)
            )
    )
}

fn match_complex_in_tree(
    sel: &ComplexSelector,
    tree: &ElementTree,
    node: NodeId,
    env: &Environment,
    allow_subject_pseudo_element: bool,
) -> bool {
    if sel.tail.is_empty() {
        if !allow_subject_pseudo_element && sel.head.pseudo_element.is_some() {
            return false;
        }
        return match_compound_in_tree(&sel.head, tree, node, env);
    }
    let last_idx = sel.tail.len() - 1;
    let (_, last_compound) = &sel.tail[last_idx];
    if !allow_subject_pseudo_element && last_compound.pseudo_element.is_some() {
        return false;
    }
    if !match_compound_in_tree(last_compound, tree, node, env) {
        return false;
    }
    match_combinator_chain(sel, last_idx, tree, node, env)
}

fn match_combinator_chain(
    sel: &ComplexSelector,
    tail_idx: usize,
    tree: &ElementTree,
    right_node: NodeId,
    env: &Environment,
) -> bool {
    let combinator = sel.tail[tail_idx].0;
    let left_compound = if tail_idx == 0 {
        &sel.head
    } else {
        &sel.tail[tail_idx - 1].1
    };
    if left_compound.pseudo_element.is_some() {
        return false;
    }
    let check_left = |candidate: NodeId| -> bool {
        if !match_compound_in_tree(left_compound, tree, candidate, env) {
            return false;
        }
        if tail_idx == 0 {
            true
        } else {
            match_combinator_chain(sel, tail_idx - 1, tree, candidate, env)
        }
    };
    match combinator {
        Combinator::Child => tree.parent(right_node).is_some_and(check_left),
        Combinator::Descendant => {
            let mut cursor = tree.parent(right_node);
            while let Some(ancestor) = cursor {
                if check_left(ancestor) {
                    return true;
                }
                cursor = tree.parent(ancestor);
            }
            false
        }
        Combinator::NextSibling => tree
            .tree_node(right_node)
            .and_then(|n| n.prev_sibling)
            .is_some_and(check_left),
        Combinator::SubsequentSibling => {
            let mut cursor = tree.tree_node(right_node).and_then(|n| n.prev_sibling);
            while let Some(sib) = cursor {
                if check_left(sib) {
                    return true;
                }
                cursor = tree.tree_node(sib).and_then(|n| n.prev_sibling);
            }
            false
        }
    }
}

fn match_compound_standalone(
    compound: &CompoundSelector,
    node: &NodeFacts,
    env: &Environment,
) -> bool {
    if !element_matches(compound.element.as_ref(), &node.tag) {
        return false;
    }
    compound
        .simples
        .iter()
        .all(|s| match_simple_standalone(s, node, env))
}

fn match_simple_standalone(simple: &SimpleSelector, node: &NodeFacts, env: &Environment) -> bool {
    match simple {
        SimpleSelector::Nesting => false,
        SimpleSelector::Class(c) => node.has_class(c),
        SimpleSelector::Id(id) => node.id.as_deref() == Some(id.as_str()),
        SimpleSelector::Attribute(attr) => attr_matches(attr, node),
        SimpleSelector::PseudoClass(pc) => match pc {
            PseudoClass::Dir(dir) => dir_matches(*dir, node.direction.unwrap_or(env.direction)),
            PseudoClass::Not(list) => !list
                .iter()
                .any(|c| c.tail.is_empty() && match_compound_standalone(&c.head, node, env)),
            PseudoClass::Is(list) | PseudoClass::Where(list) => list
                .iter()
                .any(|c| c.tail.is_empty() && match_compound_standalone(&c.head, node, env)),
            PseudoClass::Has(_) => false,
            PseudoClass::Empty => !node.has_text_content,
            PseudoClass::FirstChild
            | PseudoClass::LastChild
            | PseudoClass::OnlyChild
            | PseudoClass::FirstOfType
            | PseudoClass::LastOfType
            | PseudoClass::OnlyOfType => true,
            PseudoClass::NthChild(ab)
            | PseudoClass::NthLastChild(ab)
            | PseudoClass::NthOfType(ab)
            | PseudoClass::NthLastOfType(ab) => ab.matches(1),
            PseudoClass::Vendor(_) => false,
            other => state_flag_for_pseudo(other).is_some_and(|flag| node.states.contains(flag)),
        },
    }
}

fn match_compound_in_tree(
    compound: &CompoundSelector,
    tree: &ElementTree,
    node_id: NodeId,
    env: &Environment,
) -> bool {
    let Some(t_node) = tree.tree_node(node_id) else {
        return false;
    };
    if !element_matches(compound.element.as_ref(), &t_node.facts.tag) {
        return false;
    }
    compound
        .simples
        .iter()
        .all(|s| match_simple_in_tree(s, tree, node_id, env))
}

fn match_simple_in_tree(
    simple: &SimpleSelector,
    tree: &ElementTree,
    node_id: NodeId,
    env: &Environment,
) -> bool {
    let Some(t_node) = tree.tree_node(node_id) else {
        return false;
    };
    let node = &t_node.facts;
    match simple {
        SimpleSelector::Nesting => false,
        SimpleSelector::Class(c) => node.has_class(c),
        SimpleSelector::Id(id) => node.id.as_deref() == Some(id.as_str()),
        SimpleSelector::Attribute(attr) => attr_matches(attr, node),
        SimpleSelector::PseudoClass(pc) => match pc {
            PseudoClass::Dir(dir) => {
                let resolved = resolve_node_direction(tree, node_id, env.direction);
                dir_matches(*dir, resolved)
            }
            PseudoClass::Not(list) => !list
                .iter()
                .any(|c| match_complex_in_tree(c, tree, node_id, env, false)),
            PseudoClass::Is(list) | PseudoClass::Where(list) => list
                .iter()
                .any(|c| match_complex_in_tree(c, tree, node_id, env, false)),
            PseudoClass::Has(rels) => rels
                .iter()
                .any(|rel| match_relative_has(rel, tree, node_id, env)),
            PseudoClass::Empty => t_node.children.is_empty() && !node.has_text_content,
            PseudoClass::FirstChild => child_index_1based(tree, node_id) == Some(1),
            PseudoClass::LastChild => {
                let Some((idx, total)) = child_position(tree, node_id) else {
                    return false;
                };
                idx == total
            }
            PseudoClass::OnlyChild => {
                let Some((_, total)) = child_position(tree, node_id) else {
                    return false;
                };
                total == 1
            }
            PseudoClass::FirstOfType => {
                type_position(tree, node_id).is_some_and(|(idx, _)| idx == 1)
            }
            PseudoClass::LastOfType => {
                type_position(tree, node_id).is_some_and(|(idx, total)| idx == total)
            }
            PseudoClass::OnlyOfType => {
                type_position(tree, node_id).is_some_and(|(_, total)| total == 1)
            }
            PseudoClass::NthChild(ab) => {
                child_index_1based(tree, node_id).is_some_and(|idx| ab.matches(idx))
            }
            PseudoClass::NthLastChild(ab) => child_position(tree, node_id)
                .is_some_and(|(idx, total)| ab.matches(total - idx + 1)),
            PseudoClass::NthOfType(ab) => {
                type_position(tree, node_id).is_some_and(|(idx, _)| ab.matches(idx))
            }
            PseudoClass::NthLastOfType(ab) => {
                type_position(tree, node_id).is_some_and(|(idx, total)| ab.matches(total - idx + 1))
            }
            PseudoClass::Root => {
                t_node.parent.is_none() || node.states.contains(PseudoStateFlags::ROOT)
            }
            PseudoClass::Vendor(_) => false,
            other => state_flag_for_pseudo(other).is_some_and(|flag| node.states.contains(flag)),
        },
    }
}

/// 锚定 `:has(rel)` 为 `[:scope] <leading_or_descendant> <rel.selector>`，
/// 确保 `:has(div > span)` 绝不会把锚点自身当作 `div` 误匹配。
fn match_relative_has(
    rel: &RelativeSelector,
    tree: &ElementTree,
    anchor: NodeId,
    env: &Environment,
) -> bool {
    let leading = rel.leading.unwrap_or(Combinator::Descendant);
    let mut candidates = Vec::new();
    match leading {
        Combinator::Child => {
            for &child in tree.children(anchor) {
                collect_chain_targets(&rel.selector, tree, child, env, &mut candidates);
            }
        }
        Combinator::Descendant => {
            collect_descendants(tree, anchor, &mut candidates);
            return candidates.into_iter().any(|desc| {
                match_complex_anchored_at(&rel.selector, leading, anchor, tree, desc, env)
            });
        }
        Combinator::NextSibling => {
            if let Some(next) = tree.tree_node(anchor).and_then(|n| n.next_sibling) {
                collect_chain_targets(&rel.selector, tree, next, env, &mut candidates);
            }
        }
        Combinator::SubsequentSibling => {
            let mut sib = tree.tree_node(anchor).and_then(|n| n.next_sibling);
            while let Some(s) = sib {
                collect_chain_targets(&rel.selector, tree, s, env, &mut candidates);
                sib = tree.tree_node(s).and_then(|n| n.next_sibling);
            }
        }
    }
    !candidates.is_empty()
}

fn collect_descendants(tree: &ElementTree, parent: NodeId, out: &mut Vec<NodeId>) {
    for &child in tree.children(parent) {
        out.push(child);
        collect_descendants(tree, child, out);
    }
}

/// 从左到右沿 `rel.selector` 的 `head` -> `tail` 推进，将命中的终节点加入 `out`。
fn collect_chain_targets(
    sel: &ComplexSelector,
    tree: &ElementTree,
    head_candidate: NodeId,
    env: &Environment,
    out: &mut Vec<NodeId>,
) {
    if !match_compound_in_tree(&sel.head, tree, head_candidate, env) {
        return;
    }
    if sel.tail.is_empty() {
        out.push(head_candidate);
        return;
    }
    advance_forward(sel, 0, tree, head_candidate, env, out);
}

fn advance_forward(
    sel: &ComplexSelector,
    tail_idx: usize,
    tree: &ElementTree,
    current: NodeId,
    env: &Environment,
    out: &mut Vec<NodeId>,
) {
    let (comb, compound) = &sel.tail[tail_idx];
    let mut next_nodes = Vec::new();
    match comb {
        Combinator::Child => next_nodes.extend_from_slice(tree.children(current)),
        Combinator::Descendant => collect_descendants(tree, current, &mut next_nodes),
        Combinator::NextSibling => {
            if let Some(n) = tree.tree_node(current).and_then(|t| t.next_sibling) {
                next_nodes.push(n);
            }
        }
        Combinator::SubsequentSibling => {
            let mut s = tree.tree_node(current).and_then(|t| t.next_sibling);
            while let Some(id) = s {
                next_nodes.push(id);
                s = tree.tree_node(id).and_then(|t| t.next_sibling);
            }
        }
    }
    for cand in next_nodes {
        if !match_compound_in_tree(compound, tree, cand, env) {
            continue;
        }
        if tail_idx + 1 == sel.tail.len() {
            out.push(cand);
            return;
        }
        advance_forward(sel, tail_idx + 1, tree, cand, env, out);
        if !out.is_empty() {
            return;
        }
    }
}

fn match_complex_anchored_at(
    sel: &ComplexSelector,
    leading: Combinator,
    anchor: NodeId,
    tree: &ElementTree,
    subject: NodeId,
    env: &Environment,
) -> bool {
    if !match_compound_in_tree(sel.subject(), tree, subject, env) {
        return false;
    }
    if sel.tail.is_empty() {
        return is_related_to_anchor(leading, anchor, tree, subject);
    }
    match_chain_to_anchor(sel, sel.tail.len() - 1, leading, anchor, tree, subject, env)
}

fn match_chain_to_anchor(
    sel: &ComplexSelector,
    tail_idx: usize,
    leading: Combinator,
    anchor: NodeId,
    tree: &ElementTree,
    right_node: NodeId,
    env: &Environment,
) -> bool {
    let combinator = sel.tail[tail_idx].0;
    let left_compound = if tail_idx == 0 {
        &sel.head
    } else {
        &sel.tail[tail_idx - 1].1
    };
    let check_left = |candidate: NodeId| -> bool {
        if !match_compound_in_tree(left_compound, tree, candidate, env) {
            return false;
        }
        if tail_idx == 0 {
            is_related_to_anchor(leading, anchor, tree, candidate)
        } else {
            match_chain_to_anchor(sel, tail_idx - 1, leading, anchor, tree, candidate, env)
        }
    };
    match combinator {
        Combinator::Child => tree.parent(right_node).is_some_and(check_left),
        Combinator::Descendant => {
            let mut c = tree.parent(right_node);
            while let Some(ancestor) = c {
                if ancestor == anchor {
                    // 严格禁止把锚点自身当作后代选择器左侧节点。
                    break;
                }
                if check_left(ancestor) {
                    return true;
                }
                c = tree.parent(ancestor);
            }
            false
        }
        Combinator::NextSibling => tree
            .tree_node(right_node)
            .and_then(|n| n.prev_sibling)
            .is_some_and(check_left),
        Combinator::SubsequentSibling => {
            let mut c = tree.tree_node(right_node).and_then(|n| n.prev_sibling);
            while let Some(sib) = c {
                if check_left(sib) {
                    return true;
                }
                c = tree.tree_node(sib).and_then(|n| n.prev_sibling);
            }
            false
        }
    }
}

fn is_related_to_anchor(
    leading: Combinator,
    anchor: NodeId,
    tree: &ElementTree,
    node: NodeId,
) -> bool {
    match leading {
        Combinator::Child => tree.parent(node) == Some(anchor),
        Combinator::Descendant => {
            let mut c = tree.parent(node);
            while let Some(ancestor) = c {
                if ancestor == anchor {
                    return true;
                }
                c = tree.parent(ancestor);
            }
            false
        }
        Combinator::NextSibling => {
            tree.tree_node(anchor).and_then(|n| n.next_sibling) == Some(node)
        }
        Combinator::SubsequentSibling => {
            let mut s = tree.tree_node(anchor).and_then(|n| n.next_sibling);
            while let Some(sib) = s {
                if sib == node {
                    return true;
                }
                s = tree.tree_node(sib).and_then(|n| n.next_sibling);
            }
            false
        }
    }
}

fn element_matches(sel: Option<&ElementSelector>, tag: &str) -> bool {
    match sel {
        None | Some(ElementSelector::Universal) => true,
        Some(ElementSelector::Tag(t)) => t.eq_ignore_ascii_case(tag),
    }
}

fn attr_matches(attr: &AttributeSelector, node: &NodeFacts) -> bool {
    let Some(actual) = node.attr(&attr.name) else {
        return false;
    };
    let Some(ref matcher) = attr.matcher else {
        return true;
    };
    let case_insensitive = matches!(attr.case_sensitivity, AttrCaseSensitivity::Insensitive);
    match matcher {
        AttrMatcher::Exact(expected) => {
            if case_insensitive {
                actual.eq_ignore_ascii_case(expected)
            } else {
                actual == expected
            }
        }
        AttrMatcher::Includes(word) => {
            if word.is_empty() || word.chars().any(char::is_whitespace) {
                return false;
            }
            actual.split_ascii_whitespace().any(|tok| {
                if case_insensitive {
                    tok.eq_ignore_ascii_case(word)
                } else {
                    tok == word
                }
            })
        }
        AttrMatcher::Prefix(prefix) => {
            if prefix.is_empty() {
                return false;
            }
            if case_insensitive {
                actual
                    .get(..prefix.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
            } else {
                actual.starts_with(prefix.as_str())
            }
        }
        AttrMatcher::Suffix(suffix) => {
            if suffix.is_empty() {
                return false;
            }
            if case_insensitive {
                actual.len() >= suffix.len()
                    && actual
                        .get(actual.len() - suffix.len()..)
                        .is_some_and(|s| s.eq_ignore_ascii_case(suffix))
            } else {
                actual.ends_with(suffix.as_str())
            }
        }
        AttrMatcher::Substring(sub) => {
            if sub.is_empty() {
                return false;
            }
            if case_insensitive {
                actual
                    .to_ascii_lowercase()
                    .contains(&sub.to_ascii_lowercase())
            } else {
                actual.contains(sub.as_str())
            }
        }
    }
}

fn dir_matches(expected: TextDirection, actual: CascadeDirection) -> bool {
    matches!(
        (expected, actual),
        (TextDirection::Ltr, CascadeDirection::Ltr) | (TextDirection::Rtl, CascadeDirection::Rtl)
    )
}

fn resolve_node_direction(
    tree: &ElementTree,
    node_id: NodeId,
    default_dir: CascadeDirection,
) -> CascadeDirection {
    let mut cursor = Some(node_id);
    while let Some(id) = cursor {
        let Some(node) = tree.tree_node(id) else {
            break;
        };
        if let Some(dir) = node.facts.direction {
            return dir;
        }
        if let Some(attr_dir) = node.facts.attr("dir") {
            if attr_dir.eq_ignore_ascii_case("rtl") {
                return CascadeDirection::Rtl;
            }
            if attr_dir.eq_ignore_ascii_case("ltr") {
                return CascadeDirection::Ltr;
            }
        }
        cursor = node.parent;
    }
    default_dir
}

fn child_index_1based(tree: &ElementTree, node_id: NodeId) -> Option<usize> {
    child_position(tree, node_id).map(|(idx, _)| idx)
}

fn child_position(tree: &ElementTree, node_id: NodeId) -> Option<(usize, usize)> {
    let parent = tree.parent(node_id)?;
    let siblings = tree.children(parent);
    let idx = siblings.iter().position(|&id| id == node_id)?;
    Some((idx + 1, siblings.len()))
}

fn type_position(tree: &ElementTree, node_id: NodeId) -> Option<(usize, usize)> {
    let parent = tree.parent(node_id)?;
    let my_tag = &tree.node(node_id)?.tag;
    let mut idx = 0usize;
    let mut total = 0usize;
    for &sib in tree.children(parent) {
        if let Some(s) = tree.node(sib)
            && s.tag.eq_ignore_ascii_case(my_tag)
        {
            total += 1;
            if sib == node_id {
                idx = total;
            }
        }
    }
    (idx > 0).then_some((idx, total))
}

fn state_flag_for_pseudo(pc: &PseudoClass) -> Option<PseudoStateFlags> {
    match pc {
        PseudoClass::Hover => Some(PseudoStateFlags::HOVER),
        PseudoClass::Focus => Some(PseudoStateFlags::FOCUS),
        PseudoClass::FocusVisible => Some(PseudoStateFlags::FOCUS_VISIBLE),
        PseudoClass::FocusWithin => Some(PseudoStateFlags::FOCUS_WITHIN),
        PseudoClass::Active => Some(PseudoStateFlags::ACTIVE),
        PseudoClass::Disabled => Some(PseudoStateFlags::DISABLED),
        PseudoClass::Enabled => Some(PseudoStateFlags::ENABLED),
        PseudoClass::Checked => Some(PseudoStateFlags::CHECKED),
        PseudoClass::Indeterminate => Some(PseudoStateFlags::INDETERMINATE),
        PseudoClass::PlaceholderShown => Some(PseudoStateFlags::PLACEHOLDER_SHOWN),
        PseudoClass::Autofill => Some(PseudoStateFlags::AUTOFILL),
        PseudoClass::Optional => Some(PseudoStateFlags::OPTIONAL),
        PseudoClass::Required => Some(PseudoStateFlags::REQUIRED),
        PseudoClass::Valid => Some(PseudoStateFlags::VALID),
        PseudoClass::Invalid => Some(PseudoStateFlags::INVALID),
        PseudoClass::UserValid => Some(PseudoStateFlags::USER_VALID),
        PseudoClass::UserInvalid => Some(PseudoStateFlags::USER_INVALID),
        PseudoClass::InRange => Some(PseudoStateFlags::IN_RANGE),
        PseudoClass::OutOfRange => Some(PseudoStateFlags::OUT_OF_RANGE),
        PseudoClass::ReadOnly => Some(PseudoStateFlags::READ_ONLY),
        PseudoClass::Target => Some(PseudoStateFlags::TARGET),
        PseudoClass::Visited => Some(PseudoStateFlags::VISITED),
        PseudoClass::Inert => Some(PseudoStateFlags::INERT),
        PseudoClass::Open => Some(PseudoStateFlags::OPEN),
        PseudoClass::PopoverOpen => Some(PseudoStateFlags::POPOVER_OPEN),
        PseudoClass::Default => Some(PseudoStateFlags::DEFAULT_STATE),
        PseudoClass::Host => Some(PseudoStateFlags::HOST),
        PseudoClass::Scope => Some(PseudoStateFlags::SCOPE),
        _ => None,
    }
}
