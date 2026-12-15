//! `@media`、`@container`、`@supports` 与 `@starting-style` 条件求值。
//!
//! `@media` 与 `@container` 均严格采用 Kleene 三值逻辑（`True` / `False` / `Unknown`），
//! 使缺失查询容器或未知媒体特性在 `not (...)` 取反下保持 `Unknown` 并在顶层坍缩为 `false`；
//! `FULL_CASCADE @supports` 与预级联过滤共用 [`super::decl_validate::is_valid_full_cascade_decl`]。

use std::collections::BTreeMap;
use std::sync::Arc;

use zenui_css::at_rule::{
    ContainerCondition, ContainerFeature, ContainerQuery, MediaCondition, MediaFeature, MediaQuery,
    MediaQueryList, MediaType, RangeOp, StyleCondition, StyleFeature, SupportsCondition,
};
use zenui_css::parser::{RuleCondition, parse_inline_style_full_cascade};
use zenui_css::value::{CssValue, validate_declaration_value_str};

use super::calc_eval::computed_line_height_px;
use super::capability::{CapabilityMatrix, CapabilityProfile};
use super::computed::{
    ContainerFontMetrics, ContainerStyleSnapshot, ContainerTypeVal, Inherited,
    ResolvedContainerEntry,
};
use super::decl_validate::is_valid_full_cascade_decl;
use super::facts::{
    ContainerTypeFact, ElementTree, Environment, Facts, FactsInner, NodeId, PseudoStateFlags,
};
use super::matcher_style_query::{ContainerAttrs, StyleContainerContext, eval_style_condition};
use super::property::{CustomPropId, PropertyId, StandardProperty};
use super::sheet::RegisteredProperty;
use super::types::{
    CascadeMediaType, ColorSchemePref, ContrastPref, FixedPx, ForcedColorsPref, HoverPref, MathF64,
    PointerPref, ReducedMotionPref,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TriBool {
    True,
    False,
    Unknown,
}

impl TriBool {
    pub(crate) const fn from_bool(b: bool) -> Self {
        if b { Self::True } else { Self::False }
    }

    pub(crate) const fn not(self) -> Self {
        match self {
            Self::True => Self::False,
            Self::False => Self::True,
            Self::Unknown => Self::Unknown,
        }
    }

    pub(crate) const fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::False, _) | (_, Self::False) => Self::False,
            (Self::True, Self::True) => Self::True,
            _ => Self::Unknown,
        }
    }

    pub(crate) const fn or(self, other: Self) -> Self {
        match (self, other) {
            (Self::True, _) | (_, Self::True) => Self::True,
            (Self::False, Self::False) => Self::False,
            _ => Self::Unknown,
        }
    }

    pub(crate) const fn is_true(self) -> bool {
        matches!(self, Self::True)
    }
}

/// 判断规则的全部外层条件（`@media`、`@container`、`@supports`、`@starting-style`）是否同时成立。
pub(crate) fn conditions_active(
    conditions: &[Arc<RuleCondition>],
    facts: &Facts,
    inherited: &Inherited,
    prop_defs: &BTreeMap<CustomPropId, RegisteredProperty>,
    env: &Environment,
) -> bool {
    conditions.iter().all(|cond| match cond.as_ref() {
        RuleCondition::Media(list) => eval_media_query_list(list, env),
        RuleCondition::Container(list) => list
            .queries
            .iter()
            .any(|query| eval_container_query(query, facts, inherited, prop_defs, env)),
        RuleCondition::Supports(sup) => eval_supports_condition(sup, env.capability),
        RuleCondition::StartingStyle => facts
            .subject()
            .is_some_and(|n| n.states.contains(PseudoStateFlags::STARTING_STYLE)),
    })
}

/// 仅求值文档级条件（`@media` 与 `@supports`），用于门控 `@layer` 声明顺序与 `@property` 登记。
/// 按 CSS Cascade 5 与 Properties & Values 1，元素级 `@container` 与 `@starting-style` 不门控这两类文档级规则。
pub(crate) fn document_conditions_active(
    conditions: &[Arc<RuleCondition>],
    env: &Environment,
) -> bool {
    conditions.iter().all(|cond| match cond.as_ref() {
        RuleCondition::Media(list) => eval_media_query_list(list, env),
        RuleCondition::Supports(sup) => eval_supports_condition(sup, env.capability),
        RuleCondition::Container(_) | RuleCondition::StartingStyle => true,
    })
}

/// 在给定能力矩阵下求值 `@supports` 条件。
pub(crate) fn eval_supports_condition(cond: &SupportsCondition, matrix: CapabilityMatrix) -> bool {
    if matrix.profile() == CapabilityProfile::Current {
        return matrix.evaluate_supports(cond);
    }
    cond.evaluate(&full_cascade_supports_decl, &|sel| {
        zenui_css::selector::parse_complex_selector_unforgiving(
            sel,
            zenui_css::selector::SelectorProfile::FullCascade,
        )
        .is_ok()
    })
}

/// 按 CSS Conditional Rules Level 3 校验引擎对单条声明的真实支持：
/// 自定义属性按 `<declaration-value>` 递归校验平衡分隔符及 `var()`/`attr()`；
/// 标准属性仅对本引擎 `StandardProperty` 中已实现且能被接受的声明返回 `true`，
/// 未实现属性（如 `view-transition-name`）与预级联丢弃行为严格一致地返回 `false`。
fn full_cascade_supports_decl(property: &str, value: &str) -> bool {
    // `property` 已由 `at_rule_supports` 解码为标识符文本（如 `--\ ` → `"-- "`），绝不可再做 `.trim_ascii()`。
    if property.is_empty() {
        return false;
    }
    // CSS Custom Properties 1: 自定义属性允许空值（如 `@supports (--x: )` / `@supports (--x:)`），
    // 统一通过 `validate_declaration_value_str` 校验分隔符平衡、尾部 `!important` 与 `var()`/`attr()` 语法。
    if PropertyId::is_valid_custom_name(property) {
        return validate_declaration_value_str(value, true, true).is_ok();
    }
    let val_trimmed = zenui_css::lexer::trim_css_ascii_ws(value);
    if val_trimmed.is_empty() || zenui_css::lexer::has_top_level_semicolon(val_trimmed) {
        return false;
    }
    let lower = property.to_ascii_lowercase();
    let Some(std_prop) = StandardProperty::from_css_name(&lower) else {
        return false;
    };
    let decl_text = format!("{property}: {val_trimmed}");
    let Ok(parsed) = parse_inline_style_full_cascade(&decl_text) else {
        return false;
    };
    let [decl] = parsed.as_slice() else {
        return false;
    };
    is_valid_full_cascade_decl(std_prop, &decl.value, Some(&decl.raw_value))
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
        Some(MediaType::Other) => TriBool::False,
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
    enum Frame<'a> {
        Eval(&'a MediaCondition),
        Not,
        And(usize),
        Or(usize),
    }
    let mut frames = vec![Frame::Eval(cond)];
    let mut vals: Vec<TriBool> = Vec::new();
    while let Some(frame) = frames.pop() {
        match frame {
            Frame::Eval(node) => match node {
                MediaCondition::Feature(feat) => vals.push(eval_media_feature(feat, env)),
                MediaCondition::GeneralEnclosed => vals.push(TriBool::Unknown),
                MediaCondition::Not(inner) => {
                    frames.push(Frame::Not);
                    frames.push(Frame::Eval(inner));
                }
                MediaCondition::And(items) => {
                    frames.push(Frame::And(items.len()));
                    for item in items.iter().rev() {
                        frames.push(Frame::Eval(item));
                    }
                }
                MediaCondition::Or(items) => {
                    frames.push(Frame::Or(items.len()));
                    for item in items.iter().rev() {
                        frames.push(Frame::Eval(item));
                    }
                }
            },
            Frame::Not => {
                if let Some(v) = vals.last_mut() {
                    *v = v.not();
                }
            }
            Frame::And(len) => {
                let start = vals.len().saturating_sub(len);
                let mut acc = TriBool::True;
                for v in vals.drain(start..) {
                    acc = acc.and(v);
                }
                vals.push(acc);
            }
            Frame::Or(len) => {
                let start = vals.len().saturating_sub(len);
                let mut acc = TriBool::False;
                for v in vals.drain(start..) {
                    acc = acc.or(v);
                }
                vals.push(acc);
            }
        }
    }
    vals.pop().unwrap_or(TriBool::Unknown)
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
        MediaFeature::AspectRatio { op, value } => {
            let base_rem = env.initial_root_font_size.to_f64_px();
            let vw = env.viewport_width.to_f64_px();
            let vh = env.viewport_height.to_f64_px();
            let Some((num, den)) = eval_aspect_ratio_value(
                value,
                (base_rem, base_rem * 1.2),
                (base_rem, base_rem * 1.2),
                (vw, vh),
                env,
            ) else {
                return TriBool::Unknown;
            };
            TriBool::from_bool(compare_aspect_ratio(vw, vh, *op, num, den))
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
        MediaFeature::Other { name, value: None } => match name.as_str() {
            "hover" => TriBool::from_bool(env.hover != HoverPref::None),
            "any-hover" => TriBool::from_bool(env.any_hover != HoverPref::None),
            "pointer" => TriBool::from_bool(env.pointer != PointerPref::None),
            "any-pointer" => TriBool::from_bool(env.any_pointer != PointerPref::None),
            "forced-colors" => TriBool::from_bool(env.forced_colors != ForcedColorsPref::None),
            "prefers-reduced-motion" => {
                TriBool::from_bool(env.reduced_motion != ReducedMotionPref::NoPreference)
            }
            "prefers-contrast" => TriBool::from_bool(env.contrast != ContrastPref::NoPreference),
            "prefers-color-scheme" => TriBool::True,
            "width" => TriBool::from_bool(env.viewport_width.to_f64_px() > 0.0),
            "height" => TriBool::from_bool(env.viewport_height.to_f64_px() > 0.0),
            "orientation" | "aspect-ratio" => TriBool::True,
            "color" | "resolution" => TriBool::True,
            "monochrome" | "grid" | "color-index" => TriBool::False,
            "update" => TriBool::from_bool(env.media_type != CascadeMediaType::Print),
            _ => TriBool::Unknown,
        },
        MediaFeature::Other { .. } => TriBool::Unknown,
    }
}

fn container_root_metrics(inherited: &Inherited, env: &Environment) -> (f64, f64) {
    if env.capability.profile() == CapabilityProfile::Current {
        // ADR-0075：`CURRENT` 档下媒体与容器查询的根相对单位均取未乘 `text_scale` 的初始根字号。
        let base = env.initial_root_font_size.to_f64_px();
        (base, base * 1.2)
    } else {
        // CSS Containment 3：`FULL_CASCADE` 档下 `@container` 根相对单位取 `:root` 计算字号与行高。
        let fs = inherited
            .root_font_size_px
            .map_or_else(|| env.scaled_root_font_size().to_f64_px(), MathF64::to_f64);
        let lh = inherited
            .root_line_height_px
            .map_or(fs * 1.2, MathF64::to_f64);
        (fs, lh)
    }
}

fn container_style_snapshot_matches(
    snap: &ContainerStyleSnapshot,
    filter: ContainerFilter<'_>,
) -> bool {
    let axis_ok = if filter.needs_block {
        snap.container_type == ContainerTypeVal::Size
    } else if filter.needs_inline {
        matches!(
            snap.container_type,
            ContainerTypeVal::InlineSize | ContainerTypeVal::Size
        )
    } else {
        snap.container_type != ContainerTypeVal::Normal
    };
    let name_ok = match filter.target_name {
        None => true,
        Some(target) => snap
            .names
            .as_deref()
            .is_some_and(|s| container_name_entry_matches(s, target)),
    };
    axis_ok && name_ok
}

fn style_condition_has_unsupported(root: &StyleCondition) -> bool {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        match node {
            StyleCondition::Feature(StyleFeature::Unsupported) => return true,
            StyleCondition::Feature(StyleFeature::CustomProp { .. }) => {}
            StyleCondition::Not(inner) => stack.push(inner),
            StyleCondition::And(items) | StyleCondition::Or(items) => {
                stack.extend(items.iter());
            }
        }
    }
    false
}

/// 判断当前 `InTree` 节点传入的 [`Inherited`] 是否连续承接自同一棵树中的直接容器祖先
/// （伪元素为宿主自身，常规元素为父节点）；成立时已解析祖先链严格优先于 `TreeIndex` 原始宿主事实。
fn is_contiguous_in_tree(facts: &Facts, inherited: &Inherited) -> bool {
    if !inherited.from_parent {
        return false;
    }
    let FactsInner::InTree { tree, node } = &facts.inner else {
        return false;
    };
    let expected_parent = if facts.pseudo_element.is_some() {
        Some(*node)
    } else {
        tree.parent(*node)
    };
    expected_parent.is_some()
        && inherited.resolved_tree_id.0 == Some(tree.instance_id())
        && inherited.resolved_parent_node_id.0 == expected_parent
}

fn has_named_tree_container_starting_at(
    tree: &ElementTree,
    start_id: NodeId,
    target_name: &str,
) -> bool {
    if let Some(start_node) = tree.node(start_id)
        && start_node
            .container_names
            .iter()
            .any(|entry| container_name_entry_matches(entry, target_name))
    {
        return true;
    }
    let index = tree.tree_index();
    let mut cursor = index.nearest_named_any_container(start_id);
    let mut hops = 0usize;
    while let Some(ancestor_id) = cursor {
        if hops >= MAX_NAMED_CONTAINER_HOPS {
            break;
        }
        hops += 1;
        if let Some(ancestor) = tree.node(ancestor_id)
            && ancestor
                .container_names
                .iter()
                .any(|entry| container_name_entry_matches(entry, target_name))
        {
            return true;
        }
        cursor = index.nearest_named_any_container(ancestor_id);
    }
    false
}

/// 判断是否存在匹配 `target_name` 的具名容器祖先（含 `container-type: normal`），供纯具名 `@container <name>` 使用。
///
/// 按 CSS Conditional Rules Level 5：伪元素可匹配其宿主元素，常规元素仅检查严格祖先；
/// 当传入连续的已解析继承链时，以 `Inherited.ancestor_style_containers` 覆盖已解析后缀（尊重 CSS
/// `container-name: none` / `container` 重置与重命名），仅在未命中时继续检索最高已解析节点之上的未解析树前缀。
fn has_named_container_ancestor(facts: &Facts, inherited: &Inherited, target_name: &str) -> bool {
    let matches_resolved = || {
        inherited
            .ancestor_style_containers
            .iter()
            .take(MAX_NAMED_CONTAINER_HOPS)
            .any(|entry| {
                entry
                    .names
                    .as_deref()
                    .is_some_and(|n| container_name_entry_matches(n, target_name))
            })
    };
    if is_contiguous_in_tree(facts, inherited) {
        if matches_resolved() {
            return true;
        }
        if let FactsInner::InTree { tree, .. } = &facts.inner
            && let Some(unres_start) = inherited
                .resolved_ancestor_root
                .0
                .and_then(|root| tree.parent(root))
        {
            return has_named_tree_container_starting_at(tree, unres_start, target_name);
        }
        return false;
    }
    if matches!(facts.inner, FactsInner::Standalone { .. }) && inherited.from_parent {
        return matches_resolved();
    }
    if facts.pseudo_element.is_some()
        && facts.subject().is_some_and(|s| {
            s.container_names
                .iter()
                .any(|entry| container_name_entry_matches(entry, target_name))
        })
    {
        return true;
    }
    if matches_resolved() {
        return true;
    }
    if let FactsInner::InTree { tree, node } = &facts.inner
        && let Some(parent_id) = tree.parent(*node)
    {
        return has_named_tree_container_starting_at(tree, parent_id, target_name);
    }
    false
}

fn eval_container_query(
    query: &ContainerQuery,
    facts: &Facts,
    inherited: &Inherited,
    prop_defs: &BTreeMap<CustomPropId, RegisteredProperty>,
    env: &Environment,
) -> bool {
    // 含 `<general-enclosed>`、`scroll-state(...)` 或不支持的样式特征（含 `style(...)` 内嵌
    // 畸形/标准属性项）时，对齐 Blink 使当前单条容器查询分支直接不匹配，不因 `or` 旁路退化，
    // 同时不影响逗号列表中的其余合法容器查询分支。
    if query.features.iter().any(|f| match f {
        ContainerFeature::Other(_) => true,
        ContainerFeature::Boolean(name) => !matches!(
            name.as_str(),
            "width" | "inline-size" | "height" | "block-size" | "aspect-ratio" | "orientation"
        ),
        ContainerFeature::Style(sc) => style_condition_has_unsupported(sc),
        _ => false,
    }) {
        return false;
    }
    if query.condition.is_none() {
        let Some(target_name) = query.name.as_deref() else {
            return false;
        };
        return !query.negated && has_named_container_ancestor(facts, inherited, target_name);
    }
    let needs_block = query.features.iter().any(|f| {
        matches!(
            f,
            ContainerFeature::BlockSize { .. }
                | ContainerFeature::Orientation(_)
                | ContainerFeature::AspectRatio { .. }
        ) || matches!(
            f,
            ContainerFeature::Boolean(name)
                if matches!(
                    name.as_str(),
                    "height" | "block-size" | "aspect-ratio" | "orientation"
                )
        )
    });
    let needs_inline = query.features.iter().any(|f| {
        matches!(f, ContainerFeature::InlineSize { .. })
            || matches!(
                f,
                ContainerFeature::Boolean(name) if matches!(name.as_str(), "width" | "inline-size")
            )
    });
    let has_size = needs_inline || needs_block;
    let has_style = query
        .features
        .iter()
        .any(|f| matches!(f, ContainerFeature::Style(_)));

    let (size_container, style_ctx) = if !has_size && has_style {
        let (root_fs, root_lh) = container_root_metrics(inherited, env);
        let vw = env.viewport_width.to_f64_px();
        let vh = env.viewport_height.to_f64_px();
        let style_ctx = if let Some(target_name) = query.name.as_deref() {
            let Some(snap) = inherited
                .ancestor_style_containers
                .iter()
                .take(MAX_NAMED_CONTAINER_HOPS)
                .find(|e| {
                    e.names
                        .as_deref()
                        .is_some_and(|n| container_name_entry_matches(n, target_name))
                })
            else {
                return false;
            };
            let outer_cq_w = snap.outer_cq_w.map_or(vw, FixedPx::to_f64_px);
            let outer_cq_h = snap.outer_cq_h.map_or(vh, FixedPx::to_f64_px);
            StyleContainerContext::from_snapshot(snap, root_fs, root_lh, outer_cq_w, outer_cq_h)
        } else {
            if !inherited.from_parent {
                return false;
            }
            let (outer_cq_w, outer_cq_h) = if is_contiguous_in_tree(facts, inherited) {
                (
                    inherited.parent_outer_cq_w.map_or(vw, FixedPx::to_f64_px),
                    inherited.parent_outer_cq_h.map_or(vh, FixedPx::to_f64_px),
                )
            } else {
                match &facts.inner {
                    FactsInner::InTree { tree, node } => {
                        let start_parent = if facts.pseudo_element.is_some() {
                            tree.parent(*node)
                        } else {
                            tree.parent(*node).and_then(|p| tree.parent(p))
                        };
                        let (tree_w, tree_h) = find_outer_cq_basis_opt(facts, start_parent);
                        (
                            tree_w
                                .or(inherited.parent_outer_cq_w)
                                .map_or(vw, FixedPx::to_f64_px),
                            tree_h
                                .or(inherited.parent_outer_cq_h)
                                .map_or(vh, FixedPx::to_f64_px),
                        )
                    }
                    FactsInner::Standalone { .. } => (
                        inherited.parent_outer_cq_w.map_or(vw, FixedPx::to_f64_px),
                        inherited.parent_outer_cq_h.map_or(vh, FixedPx::to_f64_px),
                    ),
                }
            };
            let attrs = inherited
                .parent_attrs
                .as_deref()
                .map(ContainerAttrs::Map)
                .or_else(|| direct_parent_facts_attrs(facts));
            StyleContainerContext::from_direct_parent(
                inherited, attrs, root_fs, root_lh, outer_cq_w, outer_cq_h,
            )
        };
        (None, Some(style_ctx))
    } else {
        let Some((container, matched_is_parent)) = find_nearest_container(
            facts,
            inherited,
            query.name.as_deref(),
            needs_inline,
            needs_block,
            env,
        ) else {
            return false;
        };
        let style_ctx = if has_style {
            let filter = ContainerFilter {
                target_name: query.name.as_deref(),
                needs_inline,
                needs_block,
            };
            if matched_is_parent && inherited.from_parent {
                let attrs = inherited
                    .parent_attrs
                    .as_deref()
                    .map(ContainerAttrs::Map)
                    .or_else(|| direct_parent_facts_attrs(facts));
                Some(StyleContainerContext::from_direct_parent(
                    inherited,
                    attrs,
                    container.root_font_size_px,
                    container.root_line_height_px,
                    container.outer_cq_w_px,
                    container.outer_cq_h_px,
                ))
            } else {
                inherited
                    .ancestor_style_containers
                    .iter()
                    .take(MAX_NAMED_CONTAINER_HOPS)
                    .find(|e| container_style_snapshot_matches(e, filter))
                    .map(|snap| {
                        StyleContainerContext::from_snapshot(
                            snap,
                            container.root_font_size_px,
                            container.root_line_height_px,
                            container.outer_cq_w_px,
                            container.outer_cq_h_px,
                        )
                    })
            }
        } else {
            None
        };
        (Some(container), style_ctx)
    };

    let result = match &query.condition {
        Some(cond) => {
            eval_container_condition(cond, size_container, style_ctx, prop_defs, inherited, env)
        }
        None => TriBool::True,
    };
    let final_tri = if query.negated { result.not() } else { result };
    final_tri.is_true()
}

#[derive(Clone, Copy)]
struct ResolvedContainer {
    width_px: f64,
    height_px: f64,
    font_size_px: f64,
    line_height_px: f64,
    root_font_size_px: f64,
    root_line_height_px: f64,
    outer_cq_w_px: f64,
    outer_cq_h_px: f64,
}

fn container_name_entry_matches(entry: &str, target: &str) -> bool {
    if entry.contains('\\') {
        if let Ok(toks) = zenui_css::lexer::tokenize(entry)
            && toks.iter().all(|t| {
                matches!(
                    t.token,
                    zenui_css::lexer::CssToken::Ident(_) | zenui_css::lexer::CssToken::Whitespace
                )
            })
        {
            return toks
                .iter()
                .any(|t| matches!(&t.token, zenui_css::lexer::CssToken::Ident(n) if n == target));
        }
        return entry == target;
    }
    entry == target || entry.split_ascii_whitespace().any(|n| n == target)
}

fn match_container_node(
    node: &super::facts::NodeFacts,
    target_name: Option<&str>,
    needs_inline: bool,
    needs_block: bool,
) -> Option<Option<(f64, f64)>> {
    let axis_ok = if needs_block {
        node.container_type == ContainerTypeFact::Size
    } else if needs_inline {
        matches!(
            node.container_type,
            ContainerTypeFact::InlineSize | ContainerTypeFact::Size
        )
    } else {
        node.container_type != ContainerTypeFact::Normal
    };
    let name_ok = match target_name {
        None => true,
        Some(name) => node
            .container_names
            .iter()
            .any(|entry| container_name_entry_matches(entry, name)),
    };
    (axis_ok && name_ok).then(|| {
        node.container_size
            .map(|(w, h)| (w.to_f64_px(), h.to_f64_px()))
    })
}

#[derive(Clone, Copy)]
struct ContainerFilter<'a> {
    target_name: Option<&'a str>,
    needs_inline: bool,
    needs_block: bool,
}

fn container_font_entry_matches(entry: &ContainerFontMetrics, filter: ContainerFilter<'_>) -> bool {
    let axis_ok = if filter.needs_block {
        entry.container_type == ContainerTypeVal::Size
    } else if filter.needs_inline {
        matches!(
            entry.container_type,
            ContainerTypeVal::InlineSize | ContainerTypeVal::Size
        )
    } else {
        entry.container_type != ContainerTypeVal::Normal
    };
    let name_ok = match filter.target_name {
        None => true,
        Some(target) => entry
            .names
            .as_deref()
            .is_some_and(|s| container_name_entry_matches(s, target)),
    };
    axis_ok && name_ok
}

fn resolve_container_font_metrics(
    matched_node: &super::facts::NodeFacts,
    matched_is_inherited_parent: bool,
    inherited: &Inherited,
    filter: ContainerFilter<'_>,
    env: &Environment,
) -> (f64, f64) {
    if let Some(fs) = matched_node.container_font_size {
        let fs_px = fs.to_f64_px();
        let lh_px = matched_node
            .container_line_height
            .map_or(fs_px * 1.2, |lh| lh.to_f64_px());
        return (fs_px, lh_px);
    }
    if matched_is_inherited_parent && inherited.from_parent {
        let fs_px = inherited.font_size.to_f64_px();
        let lh_px =
            computed_line_height_px(inherited.line_height, inherited.line_height_exact, fs_px);
        return (fs_px, lh_px);
    }
    if let Some(entry) = inherited
        .container_fonts
        .iter()
        .take(MAX_NAMED_CONTAINER_HOPS)
        .find(|e| container_font_entry_matches(e, filter))
    {
        return (entry.font_size.to_f64_px(), entry.line_height_px.to_f64());
    }
    let fallback_fs = env.initial_root_font_size.to_f64_px();
    (fallback_fs, fallback_fs * 1.2)
}

fn direct_parent_facts_attrs(facts: &Facts) -> Option<ContainerAttrs<'_>> {
    if facts.pseudo_element.is_some() {
        return facts
            .subject()
            .filter(|n| n.has_effective_attrs())
            .map(ContainerAttrs::Node);
    }
    if let FactsInner::InTree { tree, node } = &facts.inner {
        return tree
            .parent(*node)
            .and_then(|p| tree.node(p))
            .filter(|n| n.has_effective_attrs())
            .map(ContainerAttrs::Node);
    }
    None
}

fn find_outer_cq_basis_opt(
    facts: &Facts,
    start_parent: Option<super::facts::NodeId>,
) -> (Option<FixedPx>, Option<FixedPx>) {
    let (FactsInner::InTree { tree, .. }, Some(start_id)) = (&facts.inner, start_parent) else {
        return (None, None);
    };
    let Some(start_node) = tree.tree_node(start_id) else {
        return (None, None);
    };
    let idx = tree.tree_index();
    let inline_id = if matches!(
        start_node.facts.container_type,
        ContainerTypeFact::InlineSize | ContainerTypeFact::Size
    ) {
        Some(start_id)
    } else {
        idx.nearest_inline_container(start_id)
    };
    let block_id = if start_node.facts.container_type == ContainerTypeFact::Size {
        Some(start_id)
    } else {
        idx.nearest_block_container(start_id)
    };
    let cq_w = inline_id
        .and_then(|id| tree.node(id)?.container_size)
        .map(|(w, _)| w);
    let cq_h = block_id
        .and_then(|id| tree.node(id)?.container_size)
        .map(|(_, h)| h);
    (cq_w, cq_h)
}

/// 为 `@container` 条件表达式中的 `cqw`/`cqh`/`cqi`/`cqb`/`cqmin`/`cqmax` 解析外层容器基数（O(1) 索引查询）：
/// 从被查询容器自身的父节点向上按轴独立查找（inline 轴取最近 `inline-size`/`size`，block 轴取最近 `size`），
/// 缺失时各自回退为小视口宽高。
fn find_outer_cq_basis(
    facts: &Facts,
    start_parent: Option<super::facts::NodeId>,
    env: &Environment,
) -> (f64, f64) {
    let vw = env.viewport_width.to_f64_px();
    let vh = env.viewport_height.to_f64_px();
    let (cq_w, cq_h) = find_outer_cq_basis_opt(facts, start_parent);
    (
        cq_w.map_or(vw, FixedPx::to_f64_px),
        cq_h.map_or(vh, FixedPx::to_f64_px),
    )
}

const MAX_NAMED_CONTAINER_HOPS: usize = 4_096;

fn resolved_container_entry_matches(
    entry: &ResolvedContainerEntry,
    filter: ContainerFilter<'_>,
) -> bool {
    let axis_ok = if filter.needs_block {
        entry.container_type == ContainerTypeVal::Size
    } else if filter.needs_inline {
        matches!(
            entry.container_type,
            ContainerTypeVal::InlineSize | ContainerTypeVal::Size
        )
    } else {
        entry.container_type != ContainerTypeVal::Normal
    };
    let name_ok = match filter.target_name {
        None => true,
        Some(target) => entry
            .names
            .as_deref()
            .is_some_and(|s| container_name_entry_matches(s, target)),
    };
    axis_ok && name_ok
}

/// 在 `inherited.resolved_containers` 中检索匹配容器：
/// - 返回 `None` 表示已解析祖先链中无匹配容器（可继续向未解析树前缀回退）；
/// - 返回 `Some(None)` 表示已命中满足轴与名称的容器但尚未测量尺寸（按规范立即停止并判为不匹配）；
/// - 返回 `Some(Some((container, is_direct_parent)))` 表示命中并完成度量组装。
fn resolve_from_resolved_containers(
    inherited: &Inherited,
    filter: ContainerFilter<'_>,
    root_font_size_px: f64,
    root_line_height_px: f64,
    env: &Environment,
) -> Option<Option<(ResolvedContainer, bool)>> {
    let (idx, entry) = inherited
        .resolved_containers
        .iter()
        .take(MAX_NAMED_CONTAINER_HOPS)
        .enumerate()
        .find(|(_, e)| resolved_container_entry_matches(e, filter))?;
    let Some((w, h)) = entry.size else {
        return Some(None);
    };
    let vw = env.viewport_width.to_f64_px();
    let vh = env.viewport_height.to_f64_px();
    let is_direct_parent = idx == 0 && inherited.parent_is_resolved_container;
    Some(Some((
        ResolvedContainer {
            width_px: w.to_f64_px(),
            height_px: h.to_f64_px(),
            font_size_px: entry.font_size.to_f64_px(),
            line_height_px: entry.line_height_px.to_f64(),
            root_font_size_px,
            root_line_height_px,
            outer_cq_w_px: entry.outer_cq_w.map_or(vw, FixedPx::to_f64_px),
            outer_cq_h_px: entry.outer_cq_h.map_or(vh, FixedPx::to_f64_px),
        },
        is_direct_parent,
    )))
}

fn find_tree_container_starting_at(
    tree: &ElementTree,
    start_id: NodeId,
    target_name: Option<&str>,
    needs_inline: bool,
    needs_block: bool,
) -> Option<NodeId> {
    if let Some(start_node) = tree.tree_node(start_id)
        && match_container_node(&start_node.facts, target_name, needs_inline, needs_block).is_some()
    {
        return Some(start_id);
    }
    let idx = tree.tree_index();
    if target_name.is_none() {
        if needs_block {
            idx.nearest_block_container(start_id)
        } else if needs_inline {
            idx.nearest_inline_container(start_id)
        } else {
            idx.nearest_any_container(start_id)
        }
    } else {
        let mut cursor = idx.nearest_named_container(start_id);
        let mut hops = 0usize;
        while let Some(ancestor_id) = cursor {
            if hops >= MAX_NAMED_CONTAINER_HOPS {
                break;
            }
            hops += 1;
            let ancestor = tree.tree_node(ancestor_id)?;
            if match_container_node(&ancestor.facts, target_name, needs_inline, needs_block)
                .is_some()
            {
                return Some(ancestor_id);
            }
            cursor = idx.nearest_named_container(ancestor_id);
        }
        None
    }
}

fn find_nearest_container(
    facts: &Facts,
    inherited: &Inherited,
    target_name: Option<&str>,
    needs_inline: bool,
    needs_block: bool,
    env: &Environment,
) -> Option<(ResolvedContainer, bool)> {
    let filter = ContainerFilter {
        target_name,
        needs_inline,
        needs_block,
    };
    let (root_font_size_px, root_line_height_px) = container_root_metrics(inherited, env);
    if is_contiguous_in_tree(facts, inherited) {
        if let Some(hit) = resolve_from_resolved_containers(
            inherited,
            filter,
            root_font_size_px,
            root_line_height_px,
            env,
        ) {
            return hit;
        }
        let FactsInner::InTree { tree, .. } = &facts.inner else {
            return None;
        };
        let unres_start = inherited
            .resolved_ancestor_root
            .0
            .and_then(|root| tree.parent(root))?;
        let matched_id = find_tree_container_starting_at(
            tree,
            unres_start,
            target_name,
            needs_inline,
            needs_block,
        )?;
        let ancestor = tree.tree_node(matched_id)?;
        let (w, h) = ancestor.facts.container_size?;
        let (font_size_px, line_height_px) =
            resolve_container_font_metrics(&ancestor.facts, false, inherited, filter, env);
        let (outer_cq_w_px, outer_cq_h_px) = find_outer_cq_basis(facts, ancestor.parent, env);
        return Some((
            ResolvedContainer {
                width_px: w.to_f64_px(),
                height_px: h.to_f64_px(),
                font_size_px,
                line_height_px,
                root_font_size_px,
                root_line_height_px,
                outer_cq_w_px,
                outer_cq_h_px,
            },
            false,
        ));
    }
    if matches!(facts.inner, FactsInner::Standalone { .. }) && inherited.from_parent {
        return resolve_from_resolved_containers(
            inherited,
            filter,
            root_font_size_px,
            root_line_height_px,
            env,
        )
        .flatten();
    }
    // CSS Containment 3：伪元素的宿主元素位于其容器祖先链之首；若宿主不满足轴或容器名，继续沿祖先链向上回退。
    if facts.pseudo_element.is_some()
        && let Some(subject) = facts.subject()
        && let Some(size) = match_container_node(subject, target_name, needs_inline, needs_block)
    {
        let (width_px, height_px) = size?;
        let (font_size_px, line_height_px) =
            resolve_container_font_metrics(subject, true, inherited, filter, env);
        let start_parent = match &facts.inner {
            FactsInner::InTree { tree, node } => tree.parent(*node),
            FactsInner::Standalone { .. } => None,
        };
        let (outer_cq_w_px, outer_cq_h_px) = find_outer_cq_basis(facts, start_parent, env);
        return Some((
            ResolvedContainer {
                width_px,
                height_px,
                font_size_px,
                line_height_px,
                root_font_size_px,
                root_line_height_px,
                outer_cq_w_px,
                outer_cq_h_px,
            },
            true,
        ));
    }
    let FactsInner::InTree { tree, node } = &facts.inner else {
        return None;
    };
    let parent_id = tree.parent(*node)?;
    let matched_id =
        find_tree_container_starting_at(tree, parent_id, target_name, needs_inline, needs_block)?;
    let ancestor = tree.tree_node(matched_id)?;
    let (w, h) = ancestor.facts.container_size?;
    let is_inherited_parent = facts.pseudo_element.is_none() && parent_id == matched_id;
    let (font_size_px, line_height_px) = resolve_container_font_metrics(
        &ancestor.facts,
        is_inherited_parent,
        inherited,
        filter,
        env,
    );
    let (outer_cq_w_px, outer_cq_h_px) = find_outer_cq_basis(facts, ancestor.parent, env);
    Some((
        ResolvedContainer {
            width_px: w.to_f64_px(),
            height_px: h.to_f64_px(),
            font_size_px,
            line_height_px,
            root_font_size_px,
            root_line_height_px,
            outer_cq_w_px,
            outer_cq_h_px,
        },
        is_inherited_parent,
    ))
}

/// 解析当前元素的 CSS Containment 3 容器查询长度单位基数（按轴返回可选定点像素，`None` 表示回退小视口）。
pub(crate) fn resolve_container_unit_basis_opt(
    facts: &Facts,
    inherited: &Inherited,
) -> (Option<FixedPx>, Option<FixedPx>) {
    if is_contiguous_in_tree(facts, inherited)
        || (matches!(facts.inner, FactsInner::Standalone { .. }) && inherited.from_parent)
    {
        return (inherited.nearest_inline_cq_w, inherited.nearest_block_cq_h);
    }
    let mut cq_w: Option<FixedPx> = None;
    let mut cq_h: Option<FixedPx> = None;
    let mut inline_matched = false;
    let mut block_matched = false;
    if facts.pseudo_element.is_some()
        && let Some(subject) = facts.subject()
    {
        if matches!(
            subject.container_type,
            ContainerTypeFact::InlineSize | ContainerTypeFact::Size
        ) {
            cq_w = subject.container_size.map(|(w, _)| w);
            inline_matched = true;
        }
        if subject.container_type == ContainerTypeFact::Size {
            cq_h = subject.container_size.map(|(_, h)| h);
            block_matched = true;
        }
    }
    match &facts.inner {
        FactsInner::InTree { tree, node } => {
            let idx = tree.tree_index();
            if !inline_matched {
                cq_w = idx
                    .nearest_inline_container(*node)
                    .and_then(|id| tree.node(id)?.container_size)
                    .map(|(w, _)| w);
            }
            if !block_matched {
                cq_h = idx
                    .nearest_block_container(*node)
                    .and_then(|id| tree.node(id)?.container_size)
                    .map(|(_, h)| h);
            }
        }
        FactsInner::Standalone { .. } => {
            if !inline_matched {
                cq_w = inherited.nearest_inline_cq_w;
            }
            if !block_matched {
                cq_h = inherited.nearest_block_cq_h;
            }
        }
    }
    (cq_w, cq_h)
}

/// 解析当前元素的 CSS Containment 3 容器查询长度单位基数（O(1) 索引查询，`cqw`/`cqi` 与 `cqh`/`cqb` 独立按轴查找，
/// 找不到对应查询容器时回退为小视口宽高）。
pub(crate) fn resolve_container_unit_basis(
    facts: &Facts,
    inherited: &Inherited,
    env: &Environment,
) -> (f64, f64) {
    let vw = env.viewport_width.to_f64_px();
    let vh = env.viewport_height.to_f64_px();
    let (cq_w, cq_h) = resolve_container_unit_basis_opt(facts, inherited);
    (
        cq_w.map_or(vw, FixedPx::to_f64_px),
        cq_h.map_or(vh, FixedPx::to_f64_px),
    )
}

fn eval_container_feature(
    feat: &ContainerFeature,
    size_container: Option<ResolvedContainer>,
    style_ctx: Option<StyleContainerContext<'_>>,
    prop_defs: &BTreeMap<CustomPropId, RegisteredProperty>,
    inherited: &Inherited,
    env: &Environment,
) -> TriBool {
    match feat {
        ContainerFeature::Style(style_cond) => match style_ctx {
            Some(ctx) => eval_style_condition(style_cond, &ctx, prop_defs, inherited, env),
            None => TriBool::Unknown,
        },
        ContainerFeature::Other(_) => TriBool::Unknown,
        other => {
            let Some(container) = size_container else {
                return TriBool::Unknown;
            };
            match other {
                ContainerFeature::InlineSize { op, value } => {
                    let Some(rhs) = eval_container_length_px(value, container, env) else {
                        return TriBool::Unknown;
                    };
                    TriBool::from_bool(compare_range(container.width_px, *op, rhs))
                }
                ContainerFeature::BlockSize { op, value } => {
                    let Some(rhs) = eval_container_length_px(value, container, env) else {
                        return TriBool::Unknown;
                    };
                    TriBool::from_bool(compare_range(container.height_px, *op, rhs))
                }
                ContainerFeature::Orientation(val) => {
                    let is_portrait = container.height_px >= container.width_px;
                    match val.to_ascii_lowercase().as_str() {
                        "portrait" => TriBool::from_bool(is_portrait),
                        "landscape" => TriBool::from_bool(!is_portrait),
                        _ => TriBool::Unknown,
                    }
                }
                ContainerFeature::AspectRatio { op, value } => {
                    let Some((num, den)) = eval_aspect_ratio_value(
                        value,
                        (container.root_font_size_px, container.root_line_height_px),
                        (container.font_size_px, container.line_height_px),
                        (container.outer_cq_w_px, container.outer_cq_h_px),
                        env,
                    ) else {
                        return TriBool::Unknown;
                    };
                    TriBool::from_bool(compare_aspect_ratio(
                        container.width_px,
                        container.height_px,
                        *op,
                        num,
                        den,
                    ))
                }
                ContainerFeature::Boolean(name) => match name.as_str() {
                    "width" | "inline-size" => TriBool::from_bool(container.width_px > 0.0),
                    "height" | "block-size" => TriBool::from_bool(container.height_px > 0.0),
                    // 仅在查询容器满足 `container-type: size`（`needs_block == true`）时可达此处。
                    "aspect-ratio" | "orientation" => TriBool::True,
                    _ => TriBool::Unknown,
                },
                ContainerFeature::Style(_) | ContainerFeature::Other(_) => TriBool::Unknown,
            }
        }
    }
}

fn eval_container_condition(
    cond: &ContainerCondition,
    size_container: Option<ResolvedContainer>,
    style_ctx: Option<StyleContainerContext<'_>>,
    prop_defs: &BTreeMap<CustomPropId, RegisteredProperty>,
    inherited: &Inherited,
    env: &Environment,
) -> TriBool {
    enum Frame<'a> {
        Eval(&'a ContainerCondition),
        Not,
        And(usize),
        Or(usize),
    }
    let mut frames = vec![Frame::Eval(cond)];
    let mut vals: Vec<TriBool> = Vec::new();
    while let Some(frame) = frames.pop() {
        match frame {
            Frame::Eval(node) => match node {
                ContainerCondition::Feature(feat) => {
                    vals.push(eval_container_feature(
                        feat,
                        size_container,
                        style_ctx,
                        prop_defs,
                        inherited,
                        env,
                    ));
                }
                ContainerCondition::Not(inner) => {
                    frames.push(Frame::Not);
                    frames.push(Frame::Eval(inner));
                }
                ContainerCondition::And(items) => {
                    frames.push(Frame::And(items.len()));
                    for item in items.iter().rev() {
                        frames.push(Frame::Eval(item));
                    }
                }
                ContainerCondition::Or(items) => {
                    frames.push(Frame::Or(items.len()));
                    for item in items.iter().rev() {
                        frames.push(Frame::Eval(item));
                    }
                }
            },
            Frame::Not => {
                if let Some(v) = vals.last_mut() {
                    *v = v.not();
                }
            }
            Frame::And(len) => {
                let start = vals.len().saturating_sub(len);
                let mut acc = TriBool::True;
                for v in vals.drain(start..) {
                    acc = acc.and(v);
                }
                vals.push(acc);
            }
            Frame::Or(len) => {
                let start = vals.len().saturating_sub(len);
                let mut acc = TriBool::False;
                for v in vals.drain(start..) {
                    acc = acc.or(v);
                }
                vals.push(acc);
            }
        }
    }
    vals.pop().unwrap_or(TriBool::Unknown)
}

/// `@media` 查询中的长度换算：`rem`/`em` 均按未乘 `text_scale` 的初始根字号计算（ADR-0075），
/// `cqw`..`cqmax` 按小视口宽高解析，直接复用 `calc_eval::eval_css_qty` 单一长度单位表。
fn eval_query_length_px(value: &CssValue, env: &Environment) -> Option<f64> {
    let base_rem = env.initial_root_font_size.to_f64_px();
    let vw = env.viewport_width.to_f64_px();
    let vh = env.viewport_height.to_f64_px();
    let ctx = super::calc_eval::CalcContext {
        root_font_size_px: base_rem,
        elem_font_size_px: base_rem,
        root_line_height_px: base_rem * 1.2,
        elem_line_height_px: base_rem * 1.2,
        viewport_width_px: vw,
        viewport_height_px: vh,
        container_width_px: Some(vw),
        container_height_px: Some(vh),
        text_scale: 1.0,
        scale_absolute_lengths: false,
        percent_basis_px: None,
    };
    super::calc_eval::eval_length_px(value, &ctx).map(|px| if px.is_nan() { 0.0 } else { px })
}

/// `@container` 查询中的长度换算：根相对字体单位（`rem`/`rlh`/`rex`/`rch`/`rcap`/`ric`）按
/// 根元素计算字号与行高换算，`em`/`ex`/`ch`/`cap`/`ic`/`lh` 按命中的查询容器自身计算字号与行高换算，
/// `cqw`..`cqmax` 按该查询容器的外层查询容器（缺失轴各自回退至小视口）换算。
fn eval_container_length_px(
    value: &CssValue,
    container: ResolvedContainer,
    env: &Environment,
) -> Option<f64> {
    let ctx = super::calc_eval::CalcContext {
        root_font_size_px: container.root_font_size_px,
        elem_font_size_px: container.font_size_px,
        root_line_height_px: container.root_line_height_px,
        elem_line_height_px: container.line_height_px,
        viewport_width_px: env.viewport_width.to_f64_px(),
        viewport_height_px: env.viewport_height.to_f64_px(),
        container_width_px: Some(container.outer_cq_w_px),
        container_height_px: Some(container.outer_cq_h_px),
        text_scale: 1.0,
        scale_absolute_lengths: false,
        percent_basis_px: None,
    };
    super::calc_eval::eval_length_px(value, &ctx).map(|px| if px.is_nan() { 0.0 } else { px })
}

fn eval_aspect_ratio_value(
    value: &CssValue,
    root_font_metrics: (f64, f64),
    elem_font_metrics: (f64, f64),
    cq_basis_px: (f64, f64),
    env: &Environment,
) -> Option<(f64, f64)> {
    let ctx = super::calc_eval::CalcContext {
        root_font_size_px: root_font_metrics.0,
        elem_font_size_px: elem_font_metrics.0,
        root_line_height_px: root_font_metrics.1,
        elem_line_height_px: elem_font_metrics.1,
        viewport_width_px: env.viewport_width.to_f64_px(),
        viewport_height_px: env.viewport_height.to_f64_px(),
        container_width_px: Some(cq_basis_px.0),
        container_height_px: Some(cq_basis_px.1),
        text_scale: 1.0,
        scale_absolute_lengths: false,
        percent_basis_px: None,
    };
    let censor_non_neg = |raw: f64| -> Option<f64> {
        let n = if raw.is_nan() { 0.0 } else { raw };
        (n >= 0.0).then_some(n)
    };
    let eval_part = |v: &CssValue| -> Option<f64> {
        let raw = super::calc_eval::eval_css_qty(v, &ctx)?.to_number()?;
        censor_non_neg(raw)
    };
    let (num, den) = match value {
        CssValue::Ratio {
            numerator,
            denominator,
        } => (censor_non_neg(*numerator)?, censor_non_neg(*denominator)?),
        CssValue::List {
            separator: zenui_css::value::ListSeparator::Space,
            items,
        } => match items.as_slice() {
            [a, CssValue::Delim('/'), b] => (eval_part(a)?, eval_part(b)?),
            _ => return None,
        },
        other => (eval_part(other)?, 1.0),
    };
    Some((num, den))
}

fn compare_aspect_ratio(w: f64, h: f64, op: RangeOp, mut num: f64, den: f64) -> bool {
    if num.is_infinite() && den.is_infinite() {
        return false;
    }
    // 退化比例 `0/0` 按 CSS Media Queries / Containment 规范归约为 `1/0`（正无穷），
    // 再经 IEEE 754 交叉相乘 `w * den` vs `h * num` 精确覆盖 `0x0`、`200x0`、`0x100` 与 `infinity`。
    if num == 0.0 && den == 0.0 {
        num = 1.0;
    }
    let lhs = w * den;
    let rhs = h * num;
    // 当正有限操作数交叉相乘同时溢出 `+inf`（例如 `calc()` 中间值接近 `f64::MAX`）时，
    // 退回比值比较以保留精确不等关系。
    if lhs.is_infinite()
        && rhs.is_infinite()
        && w.is_finite()
        && h.is_finite()
        && num.is_finite()
        && den.is_finite()
        && h > 0.0
        && den > 0.0
    {
        return compare_range(w / h, op, num / den);
    }
    compare_range(lhs, op, rhs)
}

fn compare_range(lhs: f64, op: RangeOp, rhs: f64) -> bool {
    match op {
        RangeOp::Lt => lhs < rhs,
        RangeOp::Le => lhs <= rhs,
        RangeOp::Gt => lhs > rhs,
        RangeOp::Ge => lhs >= rhs,
        RangeOp::Eq => lhs == rhs,
    }
}
