//! Tailwind 4.3.5 候选类名到 `zenui-style::cascade::CompiledSheet` 的下沉桥接层。
//!
//! 职责严格单向（`zenui-tailwind` → `zenui-style`）：
//! 1. 经 [`DesignSystem`] 完成变体排位、主题函数展开与可选 [`CapabilityMatrix`] 门禁；
//! 2. 按 Tailwind 4.3.5 `applyVariant` 语义，自顶向下（由外向内）展开每条 [`OrderedEmission`] 的变体链，
//!    在每一步即时剪枝无效展平选择器并强制分支/字节硬上限，精确保留 `before:`/`after:` 的 `content` 归属层级、
//!    `not-*-hover:` De Morgan 双分支、`marker:` 4 规则与相对任意选择器 `& -> *` 替换，
//!    仅按浏览器容错丢弃单条非法展平选择器分支，剥离 `--tw-sort` 并按需提升 `AtRoot` `@property`；
//! 3. 经 [`SheetBuilder::for_lowered_rules`] 写入单调递增的 `rule_order` 与源类名标签，
//!    产出对 `zenui-style` 完全透明的 [`CompiledSheet`]；
//! 4. 委托 `lower_conflicts` 在规范化后的真实选择器模式与排序 `@` 条件下检出确定性的
//!    [`ClassConflictWarning`]（展开同轴简写并静默 `--tw-*` 组合模板、自回退与逻辑/物理对）。

use std::collections::HashMap;
use std::fmt;

use zenui_css::parser::{ParsedRule, parse_stylesheet};
use zenui_css::selector::{SelectorProfile, parse_selector_list};
use zenui_style::cascade::{
    CapabilityError, CapabilityMatrix, CompiledSheet, SheetBuilder, SheetParseError,
};

use crate::compile_util::ThemeLookup;
use crate::lower_conflicts::{NormalizedConflictRule, detect_class_conflicts_from_rules};
use crate::order::{AstNode, Variant, VariantRegistry};
use crate::utility::{DesignSystem, OrderedEmission};
use crate::utility_capability::{
    ResolvedVariantThresholds, VariantThresholdLookup, format_data_or_aria_attr_selector,
    lower_variant_at_rule,
};
use crate::utility_capability_slots::toggle_not_at_rule_prelude;

/// Tailwind 候选下沉到 [`CompiledSheet`] 时的错误类型（Tier-1 稳定错误枚举）。
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LowerError {
    /// 候选变体或声明被 [`CapabilityMatrix`] 拒绝。
    Capability(CapabilityError),
    /// 下沉后的 CSS 规则解析或声明驻留失败。
    Parse(SheetParseError),
}

impl From<CapabilityError> for LowerError {
    fn from(err: CapabilityError) -> Self {
        Self::Capability(err)
    }
}

impl From<SheetParseError> for LowerError {
    fn from(err: SheetParseError) -> Self {
        Self::Parse(err)
    }
}

impl fmt::Display for LowerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Capability(err) => write!(f, "{err}"),
            Self::Parse(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for LowerError {}

/// 同元素相同变体集合下的类冲突告警。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassConflictWarning {
    /// 发生冲突的标准 CSS 属性或自定义属性名。
    pub property: String,
    /// 在级联顺序中胜出的类名。
    pub winner: String,
    /// 被覆盖的较早类名。
    pub overridden: String,
    /// 双方共同携带的规范变体列表（空表示无变体基态）。
    pub variants: Vec<String>,
    /// `overridden` 发射的全部有效声明是否均被其他类覆盖。
    pub completely_shadowed: bool,
}

/// [`DesignSystem::lower_candidates`] / [`DesignSystem::lower_candidates_checked`] 的下沉输出。
#[derive(Clone, Debug)]
pub struct LoweredSheet {
    /// 已排序并携带 `@property` 登记的样式表，可直接交给 `Resolve` 或驻留为 `&'static Sheet`。
    pub sheet: CompiledSheet,
    /// 同变体集合下的类冲突告警（按确定性字典序排列）。
    pub conflicts: Vec<ClassConflictWarning>,
    /// 无法识别为合法 Tailwind 工具的输入类名（如用户自定义 class hook）。
    pub unknown: Vec<String>,
}

/// W3C CSSOM `CSS.escape`（序列化标识符），与 Tailwind 4.3.5 `utils/escape.ts` 完全同构。
pub fn css_escape_ident(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    let first_is_dash = raw.starts_with('-');
    let total_chars = raw.chars().count();
    for (idx, ch) in raw.chars().enumerate() {
        match ch {
            '\0' => out.push('\u{FFFD}'),
            '\x01'..='\x1F' | '\x7F' => {
                use std::fmt::Write;
                let _ = write!(out, "\\{:x} ", ch as u32);
            }
            c if (idx == 0 && c.is_ascii_digit())
                || (idx == 1 && first_is_dash && c.is_ascii_digit()) =>
            {
                use std::fmt::Write;
                let _ = write!(out, "\\{:x} ", c as u32);
            }
            '-' if idx == 0 && total_chars == 1 => out.push_str("\\-"),
            c if !c.is_ascii() || c == '-' || c == '_' || c.is_ascii_alphanumeric() => {
                out.push(c);
            }
            other => {
                out.push('\\');
                out.push(other);
            }
        }
    }
    out
}

impl DesignSystem {
    /// 将一组候选类名下沉为 [`LoweredSheet`]（全量 Tailwind 4.3.5 语义，不施加 `CURRENT` 限制）。
    ///
    /// # Errors
    ///
    /// 下沉后的 CSS 规则解析或值驻留失败时返回 [`SheetParseError`]。
    pub fn lower_candidates(&mut self, classes: &[&str]) -> Result<LoweredSheet, SheetParseError> {
        let collected = self
            .collect_sorted_emissions_with_thresholds(classes, None)
            .expect("unchecked compilation never returns CapabilityError");
        let (sheet, conflict_rules) = lower_ordered_emissions(
            &collected.ordered,
            &collected.injected_pseudo_content,
            &collected.thresholds,
            self.variants(),
            self.theme_lookup(),
        )?;
        let conflicts = detect_class_conflicts_from_rules(&conflict_rules);
        Ok(LoweredSheet {
            sheet,
            conflicts,
            unknown: collected.unknown,
        })
    }

    /// 先按 [`CapabilityMatrix`] 校验并静态裁剪死 `@supports` 分支，再下沉为 [`LoweredSheet`]。
    ///
    /// 未知类名（如 `card`、`group` 等 class hook）记录在 [`LoweredSheet::unknown`] 中而不报错；
    /// 任一活动候选违反能力矩阵时返回 [`LowerError::Capability`]。
    ///
    /// # Errors
    ///
    /// 候选违反能力矩阵时返回 [`LowerError::Capability`]；样式表构建失败时返回
    /// [`LowerError::Parse`]。
    pub fn lower_candidates_checked(
        &mut self,
        classes: &[&str],
        matrix: CapabilityMatrix,
    ) -> Result<LoweredSheet, LowerError> {
        let collected = self.collect_sorted_emissions_with_thresholds(classes, Some(matrix))?;
        let (sheet, conflict_rules) = lower_ordered_emissions(
            &collected.ordered,
            &collected.injected_pseudo_content,
            &collected.thresholds,
            self.variants(),
            self.theme_lookup(),
        )?;
        let conflicts = detect_class_conflicts_from_rules(&conflict_rules);
        Ok(LoweredSheet {
            sheet,
            conflicts,
            unknown: collected.unknown,
        })
    }
}

#[derive(Clone, Debug)]
struct RuleWrapper {
    selector: String,
    at_rules: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
enum LowerNode {
    Decl {
        property: String,
        value: String,
        important: bool,
    },
    Rule {
        selector: String,
        children: Vec<LowerNode>,
    },
    AtRule {
        name: String,
        params: String,
        children: Vec<LowerNode>,
    },
}

#[derive(Clone, Debug)]
struct FlattenedCssRule {
    selector: String,
    selector_pattern: String,
    at_rules: Vec<(String, String)>,
    decls: Vec<(String, String, bool)>,
}

/// 单次下沉允许产出的 CSS 规则总上限（防止跨大量候选与变体分支线性放大耗尽内存）。
const MAX_LOWERED_RULES_TOTAL: usize = 65_536;

fn lower_ordered_emissions(
    ordered: &[OrderedEmission],
    injected_flags: &[bool],
    thresholds: &HashMap<String, ResolvedVariantThresholds>,
    registry: &VariantRegistry,
    theme: &ThemeLookup,
) -> Result<(CompiledSheet, Vec<NormalizedConflictRule>), SheetParseError> {
    let mut builder = SheetBuilder::for_lowered_rules();
    let mut hoisted_properties: Vec<(String, String)> = Vec::new();
    let mut hoisted_positions: HashMap<String, usize> = HashMap::new();
    let mut conflict_rules: Vec<NormalizedConflictRule> = Vec::new();
    let mut next_rule_order = 0u32;

    for (emission_idx, emission) in ordered.iter().enumerate() {
        let injected_content = injected_flags.get(emission_idx).copied().unwrap_or(false);
        let mut strip_once = injected_content;
        let base_nodes = convert_ast_nodes(
            &emission.nodes,
            &mut strip_once,
            &mut hoisted_properties,
            &mut hoisted_positions,
        );
        let snap = thresholds.get(&emission.raw);
        let base_selector = format!(".{}", css_escape_ident(&emission.raw));
        let flat_rules = lower_candidate_top_down(
            &emission.raw,
            base_nodes,
            &emission.variants,
            &base_selector,
            snap,
            registry,
            theme,
        )?;
        if flat_rules.is_empty() {
            continue;
        }

        for rule in flat_rules {
            if rule.decls.is_empty() {
                continue;
            }
            // 按浏览器 CSS Nesting 容错：若某个展平后的具体分支选择器本身非法（例如
            // `before:hover:p-4` 的 `::before:hover` 或 `before:group-hover:` 的 `:is(...::before)`），
            // 仅丢弃该非法分支，保留其余合法分支（如 `before:` 顶层 `content: var(--tw-content)`）。
            if parse_selector_list(&rule.selector, SelectorProfile::FullCascade).is_err() {
                continue;
            }
            if next_rule_order as usize >= MAX_LOWERED_RULES_TOTAL {
                return Err(SheetParseError::Parse(format!(
                    "lowered stylesheet exceeds maximum total rule limit ({MAX_LOWERED_RULES_TOTAL})"
                )));
            }
            let css_text = render_css_rule(&rule);
            builder.push_css_rule(next_rule_order, &css_text, Some(&emission.raw))?;
            next_rule_order = next_rule_order.saturating_add(1);

            let mut sorted_at = rule.at_rules;
            sorted_at.sort();
            conflict_rules.push(NormalizedConflictRule {
                class_raw: emission.raw.clone(),
                emission_order: emission_idx,
                selector_pattern: rule.selector_pattern,
                sorted_at_rules: sorted_at,
                decls: rule.decls,
                skip_synthetic_tw_content: injected_content,
            });
        }
    }

    for (_, prop_css) in hoisted_properties {
        builder.push_property_css(&prop_css)?;
    }

    Ok((builder.build(), conflict_rules))
}

fn convert_ast_nodes(
    nodes: &[AstNode],
    strip_injected_content: &mut bool,
    hoisted_props: &mut Vec<(String, String)>,
    hoisted_positions: &mut HashMap<String, usize>,
) -> Vec<LowerNode> {
    let mut out = Vec::with_capacity(nodes.len());
    for node in nodes {
        match node {
            AstNode::Declaration {
                property,
                value: Some(val),
                important,
            } => {
                if property == "--tw-sort" {
                    continue;
                }
                if *strip_injected_content
                    && !*important
                    && property == "content"
                    && val == "var(--tw-content)"
                {
                    *strip_injected_content = false;
                    continue;
                }
                out.push(LowerNode::Decl {
                    property: property.clone(),
                    value: val.clone(),
                    important: *important,
                });
            }
            AstNode::Declaration { value: None, .. } => {}
            AstNode::AtRoot { nodes: root_nodes } => {
                for rn in root_nodes {
                    collect_hoisted_at_root(rn, hoisted_props, hoisted_positions);
                }
            }
            AstNode::Rule {
                selector,
                nodes: nested_nodes,
            } => {
                let children = convert_ast_nodes(
                    nested_nodes,
                    strip_injected_content,
                    hoisted_props,
                    hoisted_positions,
                );
                out.push(LowerNode::Rule {
                    selector: selector.clone(),
                    children,
                });
            }
            AstNode::AtRule {
                name,
                params,
                nodes: nested_nodes,
            } => {
                let children = convert_ast_nodes(
                    nested_nodes,
                    strip_injected_content,
                    hoisted_props,
                    hoisted_positions,
                );
                out.push(LowerNode::AtRule {
                    name: name.clone(),
                    params: params.clone(),
                    children,
                });
            }
        }
    }
    out
}

/// 单个候选下沉阶段允许展开的最大存活分支规则数上限。
const MAX_LOWERED_BRANCHES_PER_CANDIDATE: usize = 256;

/// 单个下沉选择器文本允许的最大字节上限，防止重复多 `&` 任意变体（如 `[&&&&]:` 叠加）造成指数内存爆炸。
const MAX_LOWERED_SELECTOR_BYTES: usize = 16_384;

#[derive(Clone, Debug)]
struct LoweringState {
    selector: String,
    selector_pattern: String,
    at_rules: Vec<(String, String)>,
    nested_under_pseudo_element: bool,
}

/// 自顶向下（最外层变体到最内层变体）下沉候选变体栈：
/// 每层立即裁剪产生非法 CSS 选择器的死分支（如 `::marker::marker`、`::before:hover`），
/// 并在存活分支数超 [`MAX_LOWERED_BRANCHES_PER_CANDIDATE`] 或选择器长度超 [`MAX_LOWERED_SELECTOR_BYTES`]
/// 时显式返回 [`SheetParseError`]，避免静默丢失或 OOM。
fn lower_candidate_top_down(
    raw_candidate: &str,
    mut base_nodes: Vec<LowerNode>,
    variants: &[Variant],
    base_selector: &str,
    snap: Option<&ResolvedVariantThresholds>,
    registry: &VariantRegistry,
    theme: &ThemeLookup,
) -> Result<Vec<FlattenedCssRule>, SheetParseError> {
    if base_selector.len() > MAX_LOWERED_SELECTOR_BYTES {
        return Err(SheetParseError::Parse(format!(
            "lowered selector for `{raw_candidate}` exceeds maximum length ({MAX_LOWERED_SELECTOR_BYTES} bytes)"
        )));
    }
    let mut states = vec![LoweringState {
        selector: base_selector.to_owned(),
        selector_pattern: "&".to_owned(),
        at_rules: Vec::new(),
        nested_under_pseudo_element: false,
    }];
    let mut out_rules: Vec<FlattenedCssRule> = Vec::new();

    for (idx, variant) in variants.iter().enumerate() {
        let is_last = idx + 1 == variants.len();
        if let Variant::Static { root } = variant
            && (root == "before" || root == "after")
            && registry.is_builtin_static(root)
        {
            let tpl = if root == "before" {
                "&::before"
            } else {
                "&::after"
            };
            let mut next_states = Vec::with_capacity(states.len());
            for st in states {
                let next_sel = substitute_amp_checked(tpl, &st.selector)?;
                if parse_selector_list(&next_sel, SelectorProfile::FullCascade).is_err() {
                    continue;
                }
                let next_pat = substitute_amp_checked(tpl, &st.selector_pattern)?;
                if !is_last {
                    if out_rules.len() >= MAX_LOWERED_BRANCHES_PER_CANDIDATE {
                        return Err(SheetParseError::Parse(format!(
                            "candidate `{raw_candidate}` exceeds maximum lowered branch limit ({MAX_LOWERED_BRANCHES_PER_CANDIDATE})"
                        )));
                    }
                    out_rules.push(FlattenedCssRule {
                        selector: next_sel.clone(),
                        selector_pattern: next_pat.clone(),
                        at_rules: st.at_rules.clone(),
                        decls: vec![("content".to_owned(), "var(--tw-content)".to_owned(), false)],
                    });
                }
                next_states.push(LoweringState {
                    selector: next_sel,
                    selector_pattern: next_pat,
                    at_rules: st.at_rules,
                    nested_under_pseudo_element: !is_last,
                });
            }
            if is_last && !next_states.is_empty() {
                let mut with_content = Vec::with_capacity(base_nodes.len() + 1);
                with_content.push(LowerNode::Decl {
                    property: "content".to_owned(),
                    value: "var(--tw-content)".to_owned(),
                    important: false,
                });
                with_content.extend(base_nodes);
                base_nodes = with_content;
            }
            states = next_states;
            if states.is_empty() {
                return Ok(out_rules);
            }
            continue;
        }

        let wrappers = apply_single_variant(
            RuleWrapper {
                selector: "&".to_owned(),
                at_rules: Vec::new(),
            },
            variant,
            snap,
            registry,
            theme,
        )?;
        if wrappers.is_empty() {
            return Ok(out_rules);
        }

        let mut next_states = Vec::new();
        for st in &states {
            for w in &wrappers {
                let (next_sel, next_pat, next_nested_pe) = if w.selector == "&" {
                    (
                        st.selector.clone(),
                        st.selector_pattern.clone(),
                        st.nested_under_pseudo_element,
                    )
                } else if st.nested_under_pseudo_element {
                    // Tailwind 4.3.5 在 `before:`/`after:` 含外层 `content` 声明时把后续变体嵌套在
                    // `::before { <w.selector> { ... } }` 内，按 CSS Nesting 1 `:is()` 过滤伪元素父选择器。
                    let probe = format!("{} {{ {} {{ color: red; }} }}", st.selector, w.selector);
                    let live = parse_stylesheet(&probe, SelectorProfile::FullCascade).is_ok_and(
                        |parsed| {
                            parsed.rules.iter().any(|r| {
                                matches!(r, ParsedRule::Style { declarations, .. } if !declarations.is_empty())
                            })
                        },
                    );
                    if !live {
                        continue;
                    }
                    let desugared = substitute_amp_checked(&w.selector, ":is()")?;
                    if parse_selector_list(&desugared, SelectorProfile::FullCascade).is_err() {
                        continue;
                    }
                    (desugared.clone(), desugared, false)
                } else {
                    let sel = combine_nested_selector(&st.selector, &w.selector)?;
                    if parse_selector_list(&sel, SelectorProfile::FullCascade).is_err() {
                        continue;
                    }
                    let pat = combine_nested_selector(&st.selector_pattern, &w.selector)?;
                    (sel, pat, false)
                };
                if next_states.len() >= MAX_LOWERED_BRANCHES_PER_CANDIDATE {
                    return Err(SheetParseError::Parse(format!(
                        "candidate `{raw_candidate}` exceeds maximum lowered branch limit ({MAX_LOWERED_BRANCHES_PER_CANDIDATE})"
                    )));
                }
                let mut at_rules = st.at_rules.clone();
                at_rules.extend(w.at_rules.iter().cloned());
                next_states.push(LoweringState {
                    selector: next_sel,
                    selector_pattern: next_pat,
                    at_rules,
                    nested_under_pseudo_element: next_nested_pe,
                });
            }
        }
        states = next_states;
        if states.is_empty() {
            return Ok(out_rules);
        }
    }

    for st in states {
        flatten_lower_nodes(
            raw_candidate,
            &base_nodes,
            &st.selector,
            &st.selector_pattern,
            &st.at_rules,
            &mut out_rules,
        )?;
    }
    Ok(out_rules)
}

fn combine_nested_selector(outer: &str, nested: &str) -> Result<String, SheetParseError> {
    if crate::candidate::has_unquoted_amp(nested) {
        substitute_amp_checked(nested, outer)
    } else if has_top_level_comma(outer) {
        let needed = outer.len() + nested.len() + 6;
        if needed > MAX_LOWERED_SELECTOR_BYTES {
            return Err(SheetParseError::Parse(format!(
                "lowered selector exceeds maximum length ({MAX_LOWERED_SELECTOR_BYTES} bytes)"
            )));
        }
        Ok(format!(":is({outer}) {nested}"))
    } else {
        let needed = outer.len() + nested.len() + 1;
        if needed > MAX_LOWERED_SELECTOR_BYTES {
            return Err(SheetParseError::Parse(format!(
                "lowered selector exceeds maximum length ({MAX_LOWERED_SELECTOR_BYTES} bytes)"
            )));
        }
        Ok(format!("{outer} {nested}"))
    }
}

fn flatten_lower_nodes(
    raw_candidate: &str,
    nodes: &[LowerNode],
    selector: &str,
    selector_pattern: &str,
    at_rules: &[(String, String)],
    out_rules: &mut Vec<FlattenedCssRule>,
) -> Result<(), SheetParseError> {
    let mut pending_decls: Vec<(String, String, bool)> = Vec::new();
    let flush_pending = |pending: &mut Vec<(String, String, bool)>,
                         out: &mut Vec<FlattenedCssRule>|
     -> Result<(), SheetParseError> {
        if !pending.is_empty() {
            if out.len() >= MAX_LOWERED_BRANCHES_PER_CANDIDATE {
                return Err(SheetParseError::Parse(format!(
                    "candidate `{raw_candidate}` exceeds maximum lowered branch limit ({MAX_LOWERED_BRANCHES_PER_CANDIDATE})"
                )));
            }
            out.push(FlattenedCssRule {
                selector: selector.to_owned(),
                selector_pattern: selector_pattern.to_owned(),
                at_rules: at_rules.to_vec(),
                decls: std::mem::take(pending),
            });
        }
        Ok(())
    };

    for node in nodes {
        match node {
            LowerNode::Decl {
                property,
                value,
                important,
            } => {
                pending_decls.push((property.clone(), value.clone(), *important));
            }
            LowerNode::Rule {
                selector: nested_sel,
                children,
            } => {
                flush_pending(&mut pending_decls, out_rules)?;
                let combined_sel = combine_nested_selector(selector, nested_sel)?;
                let combined_pat = combine_nested_selector(selector_pattern, nested_sel)?;
                flatten_lower_nodes(
                    raw_candidate,
                    children,
                    &combined_sel,
                    &combined_pat,
                    at_rules,
                    out_rules,
                )?;
            }
            LowerNode::AtRule {
                name,
                params,
                children,
            } => {
                flush_pending(&mut pending_decls, out_rules)?;
                let mut child_at = at_rules.to_vec();
                child_at.push((name.clone(), params.clone()));
                flatten_lower_nodes(
                    raw_candidate,
                    children,
                    selector,
                    selector_pattern,
                    &child_at,
                    out_rules,
                )?;
            }
        }
    }
    flush_pending(&mut pending_decls, out_rules)?;
    Ok(())
}

fn apply_single_variant(
    mut wrapper: RuleWrapper,
    variant: &Variant,
    snap: Option<&ResolvedVariantThresholds>,
    registry: &VariantRegistry,
    theme: &ThemeLookup,
) -> Result<Vec<RuleWrapper>, SheetParseError> {
    if let Some(at) = snap.and_then(|s| s.lowered_at_rule(variant)) {
        wrapper.at_rules.push((at.name.clone(), at.params.clone()));
        return Ok(vec![wrapper]);
    }
    let lookup = VariantThresholdLookup::Registry(registry);
    match lower_variant_at_rule(variant, lookup, Some(theme)) {
        Ok(Some(at)) => {
            wrapper.at_rules.push((at.name, at.params));
            return Ok(vec![wrapper]);
        }
        Ok(None) => {}
        Err(()) => return Ok(Vec::new()),
    }

    match variant {
        Variant::Static { root } => apply_static_variant(wrapper, root, registry),
        Variant::Functional {
            root,
            value: Some(val),
            modifier: None,
        } => {
            let template = match root.as_str() {
                "aria" | "data" => format!("&{}", format_data_or_aria_attr_selector(root, val)),
                "nth" => format!("&:nth-child({})", val.value),
                "nth-last" => format!("&:nth-last-child({})", val.value),
                "nth-of-type" => format!("&:nth-of-type({})", val.value),
                "nth-last-of-type" => format!("&:nth-last-of-type({})", val.value),
                _ => return Ok(Vec::new()),
            };
            wrapper.selector = substitute_amp_checked(&template, &wrapper.selector)?;
            Ok(vec![wrapper])
        }
        Variant::Arbitrary { selector, relative } => {
            if *relative || selector.starts_with('@') {
                return Ok(Vec::new());
            }
            wrapper.selector = combine_nested_selector(&wrapper.selector, selector)?;
            Ok(vec![wrapper])
        }
        Variant::Compound {
            root,
            variant: inner,
            modifier,
        } => apply_compound_variant(
            wrapper,
            root,
            inner,
            modifier.as_ref().map(|m| m.value.as_str()),
            registry,
            theme,
        ),
        Variant::Functional { .. } => Ok(Vec::new()),
    }
}

fn apply_static_variant(
    mut wrapper: RuleWrapper,
    root: &str,
    registry: &VariantRegistry,
) -> Result<Vec<RuleWrapper>, SheetParseError> {
    if let Some(threshold) = registry.static_breakpoint_value(root) {
        wrapper
            .at_rules
            .push(("@media".to_owned(), format!("(width >= {threshold})")));
        return Ok(vec![wrapper]);
    }
    if !registry.is_builtin_static(root) {
        return Ok(vec![wrapper]);
    }
    match root {
        "*" => {
            wrapper.selector = substitute_amp_checked(":is(& > *)", &wrapper.selector)?;
            Ok(vec![wrapper])
        }
        "**" => {
            wrapper.selector = substitute_amp_checked(":is(& *)", &wrapper.selector)?;
            Ok(vec![wrapper])
        }
        "marker" => {
            // Tailwind 4.3.5 `marker:` 精确顺序发射 4 条规则（含 WebKit `<summary>` 标记伪元素）。
            let templates = [
                "& *::marker",
                "&::marker",
                "& *::-webkit-details-marker",
                "&::-webkit-details-marker",
            ];
            let mut out = Vec::with_capacity(templates.len());
            for tpl in templates {
                out.push(RuleWrapper {
                    selector: substitute_amp_checked(tpl, &wrapper.selector)?,
                    at_rules: wrapper.at_rules.clone(),
                });
            }
            Ok(out)
        }
        "selection" => {
            let sel_desc = substitute_amp_checked("& ::selection", &wrapper.selector)?;
            let sel_self = substitute_amp_checked("&::selection", &wrapper.selector)?;
            Ok(vec![
                RuleWrapper {
                    selector: sel_desc,
                    at_rules: wrapper.at_rules.clone(),
                },
                RuleWrapper {
                    selector: sel_self,
                    at_rules: wrapper.at_rules,
                },
            ])
        }
        "hover" => {
            wrapper
                .at_rules
                .push(("@media".to_owned(), "(hover: hover)".to_owned()));
            wrapper.selector = substitute_amp_checked("&:hover", &wrapper.selector)?;
            Ok(vec![wrapper])
        }
        "first-letter" => with_selector(wrapper, "&::first-letter"),
        "first-line" => with_selector(wrapper, "&::first-line"),
        "file" => with_selector(wrapper, "&::file-selector-button"),
        "placeholder" => with_selector(wrapper, "&::placeholder"),
        "backdrop" => with_selector(wrapper, "&::backdrop"),
        "details-content" => with_selector(wrapper, "&::details-content"),
        "before" => with_selector(wrapper, "&::before"),
        "after" => with_selector(wrapper, "&::after"),
        "first" => with_selector(wrapper, "&:first-child"),
        "last" => with_selector(wrapper, "&:last-child"),
        "only" => with_selector(wrapper, "&:only-child"),
        "odd" => with_selector(wrapper, "&:nth-child(odd)"),
        "even" => with_selector(wrapper, "&:nth-child(even)"),
        "first-of-type" => with_selector(wrapper, "&:first-of-type"),
        "last-of-type" => with_selector(wrapper, "&:last-of-type"),
        "only-of-type" => with_selector(wrapper, "&:only-of-type"),
        "visited" => with_selector(wrapper, "&:visited"),
        "target" => with_selector(wrapper, "&:target"),
        "open" => with_selector(wrapper, "&:is([open], :popover-open, :open)"),
        "default" => with_selector(wrapper, "&:default"),
        "checked" => with_selector(wrapper, "&:checked"),
        "indeterminate" => with_selector(wrapper, "&:indeterminate"),
        "placeholder-shown" => with_selector(wrapper, "&:placeholder-shown"),
        "autofill" => with_selector(wrapper, "&:autofill"),
        "optional" => with_selector(wrapper, "&:optional"),
        "required" => with_selector(wrapper, "&:required"),
        "valid" => with_selector(wrapper, "&:valid"),
        "invalid" => with_selector(wrapper, "&:invalid"),
        "user-valid" => with_selector(wrapper, "&:user-valid"),
        "user-invalid" => with_selector(wrapper, "&:user-invalid"),
        "in-range" => with_selector(wrapper, "&:in-range"),
        "out-of-range" => with_selector(wrapper, "&:out-of-range"),
        "read-only" => with_selector(wrapper, "&:read-only"),
        "empty" => with_selector(wrapper, "&:empty"),
        "focus-within" => with_selector(wrapper, "&:focus-within"),
        "focus" => with_selector(wrapper, "&:focus"),
        "focus-visible" => with_selector(wrapper, "&:focus-visible"),
        "active" => with_selector(wrapper, "&:active"),
        "enabled" => with_selector(wrapper, "&:enabled"),
        "disabled" => with_selector(wrapper, "&:disabled"),
        "inert" => with_selector(wrapper, "&:is([inert], [inert] *)"),
        "ltr" => with_selector(wrapper, r#"&:where(:dir(ltr), [dir="ltr"], [dir="ltr"] *)"#),
        "rtl" => with_selector(wrapper, r#"&:where(:dir(rtl), [dir="rtl"], [dir="rtl"] *)"#),
        "motion-safe" => Ok(with_media(
            wrapper,
            "(prefers-reduced-motion: no-preference)",
        )),
        "motion-reduce" => Ok(with_media(wrapper, "(prefers-reduced-motion: reduce)")),
        "contrast-more" => Ok(with_media(wrapper, "(prefers-contrast: more)")),
        "contrast-less" => Ok(with_media(wrapper, "(prefers-contrast: less)")),
        "portrait" => Ok(with_media(wrapper, "(orientation: portrait)")),
        "landscape" => Ok(with_media(wrapper, "(orientation: landscape)")),
        "dark" => Ok(with_media(wrapper, "(prefers-color-scheme: dark)")),
        "print" => Ok(with_media(wrapper, "print")),
        "forced-colors" => Ok(with_media(wrapper, "(forced-colors: active)")),
        "inverted-colors" => Ok(with_media(wrapper, "(inverted-colors: inverted)")),
        "pointer-none" => Ok(with_media(wrapper, "(pointer: none)")),
        "pointer-coarse" => Ok(with_media(wrapper, "(pointer: coarse)")),
        "pointer-fine" => Ok(with_media(wrapper, "(pointer: fine)")),
        "any-pointer-none" => Ok(with_media(wrapper, "(any-pointer: none)")),
        "any-pointer-coarse" => Ok(with_media(wrapper, "(any-pointer: coarse)")),
        "any-pointer-fine" => Ok(with_media(wrapper, "(any-pointer: fine)")),
        "noscript" => Ok(with_media(wrapper, "(scripting: none)")),
        "starting" => {
            wrapper
                .at_rules
                .push(("@starting-style".to_owned(), String::new()));
            Ok(vec![wrapper])
        }
        _ => Ok(Vec::new()),
    }
}

fn with_selector(
    mut wrapper: RuleWrapper,
    template: &str,
) -> Result<Vec<RuleWrapper>, SheetParseError> {
    wrapper.selector = substitute_amp_checked(template, &wrapper.selector)?;
    Ok(vec![wrapper])
}

fn with_media(mut wrapper: RuleWrapper, query: &str) -> Vec<RuleWrapper> {
    wrapper
        .at_rules
        .push(("@media".to_owned(), query.to_owned()));
    vec![wrapper]
}

fn apply_compound_variant(
    wrapper: RuleWrapper,
    root: &str,
    inner: &Variant,
    modifier: Option<&str>,
    registry: &VariantRegistry,
    theme: &ThemeLookup,
) -> Result<Vec<RuleWrapper>, SheetParseError> {
    // `has-[>div>&]` / `in-[>&]` 相对任意选择器中的 `&` 按 Tailwind 4.3.5 替换为 `*`，
    // 绝不把外部候选类名替换进 `:has(...)` / `:where(...)` 内部。
    if let Variant::Arbitrary {
        selector,
        relative: true,
    } = inner
    {
        let inner_cond = strip_amp_for_compound(selector);
        return match root {
            "has" => with_selector(wrapper, &format!("&:has( {inner_cond})")),
            "in" => with_selector(wrapper, &format!(":where({inner_cond}) &")),
            _ => Ok(Vec::new()),
        };
    }

    let inner_wrappers = apply_single_variant(
        RuleWrapper {
            selector: "&".to_owned(),
            at_rules: Vec::new(),
        },
        inner,
        None,
        registry,
        theme,
    )?;
    if inner_wrappers.is_empty() {
        return Ok(Vec::new());
    }

    match root {
        "not" => apply_not_compound(wrapper, &inner_wrappers),
        "group" => {
            let group_cls = match modifier {
                Some(m) => format!(".{}", css_escape_ident(&format!("group/{m}"))),
                None => ".group".to_owned(),
            };
            let mut out = Vec::new();
            for iw in inner_wrappers {
                let group_sel =
                    combine_nested_selector(&format!(":where({group_cls})"), &iw.selector)?;
                let group_lhs = if has_top_level_comma(&group_sel) {
                    format!(":is({group_sel})")
                } else {
                    group_sel
                };
                let combined =
                    substitute_amp_checked(&format!(":is({group_lhs} &)"), &wrapper.selector)?;
                let mut at_rules = wrapper.at_rules.clone();
                at_rules.extend(iw.at_rules);
                out.push(RuleWrapper {
                    selector: combined,
                    at_rules,
                });
            }
            Ok(out)
        }
        "peer" => {
            let peer_cls = match modifier {
                Some(m) => format!(".{}", css_escape_ident(&format!("peer/{m}"))),
                None => ".peer".to_owned(),
            };
            let mut out = Vec::new();
            for iw in inner_wrappers {
                let peer_sel =
                    combine_nested_selector(&format!(":where({peer_cls})"), &iw.selector)?;
                let peer_lhs = if has_top_level_comma(&peer_sel) {
                    format!(":is({peer_sel})")
                } else {
                    peer_sel
                };
                let combined =
                    substitute_amp_checked(&format!(":is({peer_lhs} ~ &)"), &wrapper.selector)?;
                let mut at_rules = wrapper.at_rules.clone();
                at_rules.extend(iw.at_rules);
                out.push(RuleWrapper {
                    selector: combined,
                    at_rules,
                });
            }
            Ok(out)
        }
        "in" => {
            let mut out = Vec::new();
            for iw in inner_wrappers {
                let inner_cond = strip_amp_for_compound(&iw.selector);
                let combined =
                    substitute_amp_checked(&format!(":where({inner_cond}) &"), &wrapper.selector)?;
                let mut at_rules = wrapper.at_rules.clone();
                at_rules.extend(iw.at_rules);
                out.push(RuleWrapper {
                    selector: combined,
                    at_rules,
                });
            }
            Ok(out)
        }
        "has" => {
            let mut out = Vec::new();
            for iw in inner_wrappers {
                let inner_cond = strip_amp_for_compound(&iw.selector);
                let combined =
                    substitute_amp_checked(&format!("&:has({inner_cond})"), &wrapper.selector)?;
                let mut at_rules = wrapper.at_rules.clone();
                at_rules.extend(iw.at_rules);
                out.push(RuleWrapper {
                    selector: combined,
                    at_rules,
                });
            }
            Ok(out)
        }
        _ => Ok(Vec::new()),
    }
}

fn format_not_inner_cond(selector: &str) -> String {
    let stripped = strip_amp_for_compound(selector);
    let needs_is = !stripped.starts_with(":is(")
        && !stripped.starts_with(":has(")
        && has_top_level_combinator(&stripped);
    if needs_is {
        format!(":is({stripped})")
    } else {
        stripped
    }
}

fn apply_not_compound(
    wrapper: RuleWrapper,
    inner_wrappers: &[RuleWrapper],
) -> Result<Vec<RuleWrapper>, SheetParseError> {
    if inner_wrappers.len() != 1 {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for iw in inner_wrappers {
        // 不可取反的 at-rule（如 `@starting-style`）与伪元素选择器不得生成 `not-*` 规则。
        if iw
            .at_rules
            .iter()
            .any(|(name, _)| !matches!(name.as_str(), "@media" | "@supports" | "@container"))
            || has_unquoted_double_colon(&iw.selector)
        {
            continue;
        }
        // Tailwind 4.3.5 De Morgan 双分支下沉：凡内层含 `@media (hover: hover)` 的变体
        // （含 `not-hover:`、`not-group-hover:`、`not-peer-hover:`、`not-in-hover:`、`not-has-hover:`），
        // 统一产出：
        // 1. `&:not(<inner_cond>)`（剥离 `@media (hover: hover)`）
        // 2. `@media not (hover: hover) { & }`
        if let Some(hover_pos) = iw
            .at_rules
            .iter()
            .position(|(n, p)| n == "@media" && p == "(hover: hover)")
        {
            let mut other_at = wrapper.at_rules.clone();
            for (idx, at) in iw.at_rules.iter().enumerate() {
                if idx != hover_pos {
                    other_at.push(at.clone());
                }
            }
            let inner_cond = format_not_inner_cond(&iw.selector);
            out.push(RuleWrapper {
                selector: substitute_amp_checked(
                    &format!("&:not({inner_cond})"),
                    &wrapper.selector,
                )?,
                at_rules: other_at.clone(),
            });
            let mut neg_at = other_at;
            neg_at.push(("@media".to_owned(), "not (hover: hover)".to_owned()));
            out.push(RuleWrapper {
                selector: wrapper.selector.clone(),
                at_rules: neg_at,
            });
            continue;
        }
        // 纯静态 at-rule 变体（如 `not-dark:`、`not-print:`、`not-motion-reduce:`）。
        if iw.selector == "&" && iw.at_rules.len() == 1 {
            let (ref name, ref params) = iw.at_rules[0];
            let kw = match name.as_str() {
                "@media" => Some("media"),
                "@supports" => Some("supports"),
                "@container" => Some("container"),
                _ => None,
            };
            if let Some(kw) = kw {
                let mut neg_at = wrapper.at_rules.clone();
                neg_at.push((name.clone(), toggle_not_at_rule_prelude(kw, params, 1)));
                out.push(RuleWrapper {
                    selector: wrapper.selector.clone(),
                    at_rules: neg_at,
                });
                continue;
            }
        }
        // 常规选择器取反（如 `not-disabled:`、`not-[.foo]:`、`not-open:`）。
        let inner_cond = format_not_inner_cond(&iw.selector);
        let combined = substitute_amp_checked(&format!("&:not({inner_cond})"), &wrapper.selector)?;
        let mut at_rules = wrapper.at_rules.clone();
        at_rules.extend(iw.at_rules.clone());
        out.push(RuleWrapper {
            selector: combined,
            at_rules,
        });
    }
    Ok(out)
}

/// 判定选择器串在顶层（括号、方括号与引号外）是否包含逗号分隔的多个选择器。
fn has_top_level_comma(selector: &str) -> bool {
    let mut depth = 0usize;
    let mut in_quote: Option<char> = None;
    let mut escaped = false;
    for ch in selector.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if let Some(q) = in_quote {
            if ch == q {
                in_quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => in_quote = Some(ch),
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => return true,
            _ => {}
        }
    }
    false
}

/// 判定选择器串在引号与转义之外是否包含伪元素双冒号 `::`。
fn has_unquoted_double_colon(selector: &str) -> bool {
    let bytes = selector.as_bytes();
    let mut i = 0usize;
    let mut in_quote: Option<u8> = None;
    let mut escaped = false;
    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_quote = Some(b);
            i += 1;
            continue;
        }
        if b == b':' && bytes.get(i + 1) == Some(&b':') {
            return true;
        }
        i += 1;
    }
    false
}

/// 判定选择器串在顶层（括号、方括号与引号外）是否包含组合符（空白、`>`、`+`、`~`）。
fn has_top_level_combinator(selector: &str) -> bool {
    let trimmed = selector.trim();
    let mut depth = 0usize;
    let mut in_quote: Option<char> = None;
    let mut escaped = false;
    for ch in trimmed.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if let Some(q) = in_quote {
            if ch == q {
                in_quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => in_quote = Some(ch),
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            c if depth == 0 && (c.is_ascii_whitespace() || matches!(c, '>' | '+' | '~')) => {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// 将模板选择器中引号外的 `&` 替换为 `replacement`（保留引号内字面 `&`）；
/// 按 CSS Nesting Level 1 语义：当 `replacement` 含顶层逗号，或含顶层组合符且 `&` 不在顶层分支起始位置时，
/// 将 `replacement` 包裹为 `:is(...)` 以保持分组、绑定对象与优先级一致；
/// 输出字节数超过 [`MAX_LOWERED_SELECTOR_BYTES`] 时立即返回错误以防止指数展开 OOM。
fn substitute_amp_checked(template: &str, replacement: &str) -> Result<String, SheetParseError> {
    if !template.contains('&') {
        if template.len() > MAX_LOWERED_SELECTOR_BYTES {
            return Err(SheetParseError::Parse(format!(
                "lowered selector exceeds maximum length ({MAX_LOWERED_SELECTOR_BYTES} bytes)"
            )));
        }
        return Ok(template.to_owned());
    }
    if template.trim() == "&" {
        if replacement.len() > MAX_LOWERED_SELECTOR_BYTES {
            return Err(SheetParseError::Parse(format!(
                "lowered selector exceeds maximum length ({MAX_LOWERED_SELECTOR_BYTES} bytes)"
            )));
        }
        return Ok(replacement.to_owned());
    }
    let has_comma = has_top_level_comma(replacement);
    let has_comb = !has_comma && has_top_level_combinator(replacement);
    let wrapped = if has_comma || has_comb {
        Some(format!(":is({replacement})"))
    } else {
        None
    };
    let mut out = String::with_capacity(
        (template.len() + replacement.len() + 6).min(MAX_LOWERED_SELECTOR_BYTES),
    );
    let mut depth = 0usize;
    let mut at_branch_start = true;
    let mut in_quote: Option<char> = None;
    let mut escaped = false;
    for ch in template.chars() {
        if escaped {
            out.push(ch);
            escaped = false;
            at_branch_start = false;
            continue;
        }
        if ch == '\\' {
            out.push(ch);
            escaped = true;
            at_branch_start = false;
            continue;
        }
        if let Some(q) = in_quote {
            out.push(ch);
            if ch == q {
                in_quote = None;
            }
            at_branch_start = false;
            continue;
        }
        if ch == '"' || ch == '\'' {
            in_quote = Some(ch);
            out.push(ch);
            at_branch_start = false;
            continue;
        }
        if ch == '&' {
            let need_wrap = has_comma || (has_comb && !(depth == 0 && at_branch_start));
            let chunk = if need_wrap {
                wrapped.as_deref().unwrap_or(replacement)
            } else {
                replacement
            };
            if out.len().saturating_add(chunk.len()) > MAX_LOWERED_SELECTOR_BYTES {
                return Err(SheetParseError::Parse(format!(
                    "lowered selector exceeds maximum length ({MAX_LOWERED_SELECTOR_BYTES} bytes)"
                )));
            }
            out.push_str(chunk);
            at_branch_start = false;
            continue;
        }
        if out.len().saturating_add(ch.len_utf8()) > MAX_LOWERED_SELECTOR_BYTES {
            return Err(SheetParseError::Parse(format!(
                "lowered selector exceeds maximum length ({MAX_LOWERED_SELECTOR_BYTES} bytes)"
            )));
        }
        match ch {
            '(' | '[' => {
                depth += 1;
                at_branch_start = false;
            }
            ')' | ']' => {
                depth = depth.saturating_sub(1);
                at_branch_start = false;
            }
            ',' if depth == 0 => {
                at_branch_start = true;
            }
            c if depth == 0 && c.is_ascii_whitespace() => {}
            _ => {
                at_branch_start = false;
            }
        }
        out.push(ch);
    }
    Ok(out)
}

/// 将用于复合变体内层的选择器按连续 `&+` 段落剥去前导 `&+` 或替换为单个 `*`，
/// 与 Tailwind 4.3.5 `replaceAmps` 语义一致（确保 `&&` → `*`、`&&.foo` → `.foo`、`.a&&.b` → `.a**.b`）。
fn strip_amp_for_compound(selector: &str) -> String {
    let bytes = selector.as_bytes();
    let mut out = String::with_capacity(selector.len());
    let mut in_quote: Option<u8> = None;
    let mut escaped = false;
    let mut i = 0usize;
    while i < bytes.len() {
        let ch = selector[i..].chars().next().expect("valid char boundary");
        let ch_len = ch.len_utf8();
        if escaped {
            out.push(ch);
            escaped = false;
            i += ch_len;
            continue;
        }
        if ch == '\\' {
            out.push(ch);
            escaped = true;
            i += ch_len;
            continue;
        }
        if let Some(q) = in_quote {
            out.push(ch);
            if ch as u32 == u32::from(q) {
                in_quote = None;
            }
            i += ch_len;
            continue;
        }
        if ch == '"' || ch == '\'' {
            in_quote = Some(ch as u8);
            out.push(ch);
            i += ch_len;
            continue;
        }
        if ch != '&' {
            out.push(ch);
            i += ch_len;
            continue;
        }
        let run_start = i;
        while i < bytes.len() && bytes[i] == b'&' {
            i += 1;
        }
        let run_end = i;
        let at_compound_start = run_start == 0
            || matches!(
                bytes[run_start - 1],
                b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | b',' | b'>' | b'+' | b'~' | b'('
            );
        let followed_by_compound = bytes.get(run_end).is_some_and(|&b| {
            !matches!(
                b,
                b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | b',' | b'>' | b'+' | b'~' | b')'
            )
        });
        if at_compound_start && followed_by_compound {
            // `&&.foo` / `&[a]` -> 剥去前导 `&+`。
        } else if at_compound_start {
            // 独立 `&&` / `&` -> 单个通配符 `*`。
            out.push('*');
        } else {
            // 复合选择器中段的 `&` 逐个替换为 `*`（如 `.a&&.b` -> `.a**.b`）。
            for _ in run_start..run_end {
                out.push('*');
            }
        }
    }
    out
}

fn collect_hoisted_at_root(
    node: &AstNode,
    hoisted_props: &mut Vec<(String, String)>,
    hoisted_positions: &mut HashMap<String, usize>,
) {
    match node {
        AstNode::AtRule {
            name,
            params,
            nodes,
        } if name.eq_ignore_ascii_case("@property") => {
            let prop_name = params.trim().to_owned();
            let mut css = format!("@property {prop_name} {{");
            for decl in nodes {
                if let AstNode::Declaration {
                    property,
                    value: Some(val),
                    ..
                } = decl
                {
                    css.push(' ');
                    css.push_str(property);
                    css.push_str(": ");
                    css.push_str(val);
                    css.push(';');
                }
            }
            css.push_str(" }");
            if let Some(&idx) = hoisted_positions.get(&prop_name) {
                hoisted_props[idx].1 = css;
            } else {
                let idx = hoisted_props.len();
                hoisted_positions.insert(prop_name.clone(), idx);
                hoisted_props.push((prop_name, css));
            }
        }
        AstNode::AtRoot { nodes } => {
            for child in nodes {
                collect_hoisted_at_root(child, hoisted_props, hoisted_positions);
            }
        }
        _ => {}
    }
}

fn render_css_rule(rule: &FlattenedCssRule) -> String {
    let mut css = String::new();
    for (name, params) in &rule.at_rules {
        css.push_str(name);
        if !params.is_empty() {
            css.push(' ');
            css.push_str(params);
        }
        css.push_str(" { ");
    }
    css.push_str(&rule.selector);
    css.push_str(" { ");
    for (prop, val, important) in &rule.decls {
        css.push_str(prop);
        css.push_str(": ");
        css.push_str(val);
        if *important {
            css.push_str(" !important");
        }
        css.push_str("; ");
    }
    css.push('}');
    for _ in &rule.at_rules {
        css.push_str(" }");
    }
    css
}

#[cfg(test)]
#[path = "lower_tests.rs"]
mod tests;
