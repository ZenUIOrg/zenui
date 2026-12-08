//! Tailwind CSS 4.3.5 前端设计系统：`DesignSystem`、变体名次缓存、规则编译与能力门禁。
//!
//! `DesignSystem` 把变体注册表、主题表、候选解析器、工具展开器与排序器统一成一个
//! 前端入口，与 `zenui-style::cascade` 严格解耦：它只产出 CSS AST、排序键与
//! 能力校验结果，不侵入引擎的级联或求值阶段。

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

use zenui_css::parser::{parse_inline_style, parse_stylesheet};
use zenui_css::selector::{
    Combinator, ComplexSelector, CompoundSelector, ElementSelector, PseudoClass, PseudoElement,
    SelectorList, SelectorProfile, SimpleSelector, ZENUI_ELEMENTS, parse_selector_list,
};
use zenui_style::cascade::{
    CapabilityError, CapabilityMatrix, CapabilityProfile, CapabilityStatus, PropertyId,
};

use crate::candidate::{
    Candidate, MAX_VARIANT_STACK, parse_candidate_utility, parse_variant_uncached,
    parse_variant_with_resolver, split_top_level,
};
use crate::compile_util::{ThemeLookup, compile_utility};
use crate::order::{
    AstNode, PropertySort, RuleSortKey, Variant, VariantMask, VariantRegistry, compare_rule_sort,
    compute_property_sort,
};

/// 单条编译后的 Tailwind 候选规则。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledCandidate {
    /// 原始候选类名。
    pub raw: String,
    /// 解析后的候选结构。
    pub candidate: Candidate,
    /// 展开出的 CSS AST 节点。
    pub nodes: Vec<AstNode>,
    /// 属性排序键（供 `get_class_order` 与层内排序使用）。
    pub property_sort: PropertySort,
}

impl CompiledCandidate {
    /// 按给定 [`CapabilityMatrix`] 校验本候选的所有变体与声明是否允许进入生产作者面。
    ///
    /// 校验遵循闭默认（fail-closed）原则：任一变体伪元素/任意选择器、嵌套规则选择器或
    /// 无法解析的声明都会被拒绝并返回结构化的 [`CapabilityError`]。
    ///
    /// # Errors
    ///
    /// 变体伪元素（如 `before:`、`after:`、`placeholder:`、`selection:`、`marker:`）、
    /// 任意变体选择器（如 `[&::before]:`、`[&:visited]:`、`has-[:has(.a)]:`）或展开出的
    /// 任一 CSS 规则/声明不被能力矩阵接受时返回 [`CapabilityError`]。
    pub fn check_capability(&self, matrix: CapabilityMatrix) -> Result<(), CapabilityError> {
        if matrix.profile() == CapabilityProfile::FullCascade {
            return Ok(());
        }
        for variant in &self.candidate.variants {
            check_variant_capability(variant, matrix)?;
        }
        check_ast_nodes_capability(&self.nodes, matrix)
    }
}

fn check_variant_capability(
    variant: &Variant,
    matrix: CapabilityMatrix,
) -> Result<(), CapabilityError> {
    if matrix.profile() == CapabilityProfile::FullCascade {
        return Ok(());
    }
    match variant {
        Variant::Static { root } => match root.as_str() {
            "before" => check_pe(matrix, &PseudoElement::Before, "::before"),
            "after" => check_pe(matrix, &PseudoElement::After, "::after"),
            "placeholder" => check_pe(matrix, &PseudoElement::Placeholder, "::placeholder"),
            "selection" => check_pe(matrix, &PseudoElement::Selection, "::selection"),
            "first-letter" | "first-line" | "marker" | "file" | "backdrop" | "details-content" => {
                check_pe(
                    matrix,
                    &PseudoElement::Other(root.clone()),
                    &format!("::{root}"),
                )
            }
            "visited" | "target" | "autofill" | "link" | "any-link" => Err(CapabilityError::new(
                format!("{root}:"),
                CapabilityStatus::Unsupported {
                    reason: "browser navigation/autofill variants do not apply in ZenUI",
                    suggestion: "use `data-*` attributes or supported state variants",
                },
            )),
            _ => Ok(()),
        },
        Variant::Compound { root, variant, .. } => {
            if root == "has"
                && let Variant::Arbitrary { selector, .. } = variant.as_ref()
            {
                let wrapped = format!(":has({selector})");
                let list = parse_selector_list(&wrapped, SelectorProfile::Restricted).map_err(
                    |_| {
                        CapabilityError::new(
                            format!("has-[{selector}]"),
                            CapabilityStatus::Unsupported {
                                reason: "arbitrary `:has()` variant uses an unsupported selector or combinator in ZenUI",
                                suggestion: "use supported state pseudo-classes, ZenUI element names, or child/next-sibling combinators",
                            },
                        )
                    },
                )?;
                return matrix.check_selector_list(&list);
            }
            check_variant_capability(variant, matrix)
        }
        Variant::Arbitrary { selector, .. } => check_arbitrary_variant(selector, matrix),
        Variant::Functional { .. } => Ok(()),
    }
}

fn check_arbitrary_variant(
    selector: &str,
    matrix: CapabilityMatrix,
) -> Result<(), CapabilityError> {
    let trimmed = selector.trim();
    if trimmed.is_empty() {
        return Err(CapabilityError::new(
            format!("[{selector}]"),
            CapabilityStatus::Unsupported {
                reason: "empty arbitrary variant selector",
                suggestion: "provide a non-empty selector or at-rule condition",
            },
        ));
    }
    if trimmed.starts_with('@') {
        let synthetic = format!("{trimmed} {{}}");
        let sheet = parse_stylesheet(&synthetic, SelectorProfile::Restricted).map_err(|_| {
            CapabilityError::new(
                format!("[{selector}]"),
                CapabilityStatus::Unsupported {
                    reason: "arbitrary at-rule variant is not supported in ZenUI",
                    suggestion: "use `@media`, `@container`, `@supports`, or `@starting-style`",
                },
            )
        })?;
        return matrix.check_sheet(&sheet);
    }

    let list = parse_selector_list(trimmed, SelectorProfile::FullCascade).map_err(|_| {
        CapabilityError::new(
            format!("[{selector}]"),
            CapabilityStatus::Unsupported {
                reason: "arbitrary variant selector is not supported in ZenUI",
                suggestion: "use supported pseudo-classes, ZenUI element names, or data/aria attributes",
            },
        )
    })?;
    matrix.check_selector_list(&list)?;
    check_restricted_selector_list(&list, selector)
}

fn check_restricted_selector_list(
    list: &SelectorList,
    raw_label: &str,
) -> Result<(), CapabilityError> {
    for sel in &list.selectors {
        check_restricted_complex(sel, raw_label, false)?;
    }
    Ok(())
}

fn check_restricted_complex(
    sel: &ComplexSelector,
    raw_label: &str,
    in_has: bool,
) -> Result<(), CapabilityError> {
    check_restricted_compound(&sel.head, raw_label, in_has)?;
    for (_, compound) in &sel.tail {
        check_restricted_compound(compound, raw_label, in_has)?;
    }
    Ok(())
}

fn check_restricted_compound(
    compound: &CompoundSelector,
    raw_label: &str,
    in_has: bool,
) -> Result<(), CapabilityError> {
    if let Some(ElementSelector::Tag(tag)) = &compound.element
        && !ZENUI_ELEMENTS.contains(&tag.as_str())
    {
        return Err(CapabilityError::new(
            format!("[{raw_label}]"),
            CapabilityStatus::Unsupported {
                reason: "arbitrary variant references an HTML tag outside ZenUI's element vocabulary",
                suggestion: "use a ZenUI element (`view`, `text`, `button`, `checkbox`, `text-input`, `icon`, `image`, `overlay`, `form`) or a class/data selector",
            },
        ));
    }
    for simple in &compound.simples {
        if let SimpleSelector::PseudoClass(pc) = simple {
            match pc {
                PseudoClass::Not(items) | PseudoClass::Is(items) | PseudoClass::Where(items) => {
                    for item in items {
                        if !item.tail.is_empty() {
                            return Err(CapabilityError::new(
                                format!("[{raw_label}]"),
                                CapabilityStatus::Unsupported {
                                    reason: "combinators inside `:not()`/`:is()`/`:where()` are not allowed in ZenUI's restricted selector profile",
                                    suggestion: "move combinators outside the functional pseudo-class",
                                },
                            ));
                        }
                        check_restricted_complex(item, raw_label, in_has)?;
                    }
                }
                PseudoClass::Has(rels) => {
                    if in_has {
                        return Err(CapabilityError::new(
                            format!("[{raw_label}]"),
                            CapabilityStatus::Unsupported {
                                reason: "nested `:has()` selectors are not supported",
                                suggestion: "flatten the `:has()` condition onto a single ancestor",
                            },
                        ));
                    }
                    for rel in rels {
                        if matches!(rel.leading, Some(Combinator::SubsequentSibling)) {
                            return Err(CapabilityError::new(
                                format!("[{raw_label}]"),
                                CapabilityStatus::Unsupported {
                                    reason: "general sibling `~` inside `:has()` is not supported",
                                    suggestion: "use descendant, child `>`, or next-sibling `+` inside `:has()`",
                                },
                            ));
                        }
                        check_restricted_complex(&rel.selector, raw_label, true)?;
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn check_pe(
    matrix: CapabilityMatrix,
    pe: &PseudoElement,
    label: &str,
) -> Result<(), CapabilityError> {
    let status = matrix.pseudo_element_status(pe);
    if status.is_supported() {
        Ok(())
    } else {
        Err(CapabilityError::new(label, status))
    }
}

fn check_ast_nodes_capability(
    nodes: &[AstNode],
    matrix: CapabilityMatrix,
) -> Result<(), CapabilityError> {
    if matrix.profile() == CapabilityProfile::FullCascade {
        return Ok(());
    }
    for node in nodes {
        match node {
            AstNode::Declaration {
                property, value, ..
            } => {
                let Some(val) = value else {
                    continue;
                };
                if property == "--tw-sort" {
                    continue;
                }
                // 先检查属性本身准入状态，确保不支持/延后属性即便带残缺语法也给出准确诊断。
                let prop_id = PropertyId::try_from_css_name(property).map_err(|_| {
                    CapabilityError::new(
                        property.clone(),
                        CapabilityStatus::Unsupported {
                            reason: "property interner capacity reached",
                            suggestion: "reduce the number of distinct dynamic property names",
                        },
                    )
                })?;
                let status = matrix.property_status(prop_id);
                if !status.is_supported() {
                    return Err(CapabilityError::new(property.clone(), status));
                }

                let text = format!("{property}: {val}");
                let parsed = parse_inline_style(&text).map_err(|_| {
                    CapabilityError::new(
                        text.clone(),
                        CapabilityStatus::Unsupported {
                            reason: "malformed CSS declaration in utility",
                            suggestion: "check the arbitrary CSS property and value syntax",
                        },
                    )
                })?;
                if parsed.len() != 1
                    || !parsed[0].property.eq_ignore_ascii_case(property)
                    || (!property.starts_with("--")
                        && matches!(parsed[0].value, zenui_css::value::CssValue::Empty))
                {
                    return Err(CapabilityError::new(
                        text,
                        CapabilityStatus::Unsupported {
                            reason: "utility declaration must contain exactly one valid CSS property value",
                            suggestion: "provide a single valid CSS value without embedded `;`",
                        },
                    ));
                }
                matrix.check_declaration(&parsed[0])?;
            }
            AstNode::Rule { selector, nodes } => {
                let list =
                    parse_selector_list(selector, SelectorProfile::FullCascade).map_err(|_| {
                        CapabilityError::new(
                            selector.clone(),
                            CapabilityStatus::Unsupported {
                                reason: "malformed nested rule selector in utility",
                                suggestion: "use a supported utility or selector syntax",
                            },
                        )
                    })?;
                matrix.check_selector_list(&list)?;
                check_ast_nodes_capability(nodes, matrix)?;
            }
            AstNode::AtRule { name, nodes, .. } => {
                let lower = name.to_ascii_lowercase();
                if lower == "@keyframes" {
                    return Err(CapabilityError::new(
                        "@keyframes",
                        CapabilityStatus::Deferred {
                            step: "S06",
                            reason: "`@keyframes` animations land in step S06",
                            suggestion: Some(
                                "use `animate-none`, `animate-spin`, or `animate-pulse` in S01",
                            ),
                        },
                    ));
                }
                if !matches!(
                    lower.as_str(),
                    "@media" | "@container" | "@supports" | "@starting-style" | "@property"
                ) {
                    return Err(CapabilityError::new(
                        name.clone(),
                        CapabilityStatus::Unsupported {
                            reason: "unsupported at-rule emitted by utility",
                            suggestion: "use supported `@media`, `@container`, `@supports`, or `@property`",
                        },
                    ));
                }
                check_ast_nodes_capability(nodes, matrix)?;
            }
            AstNode::AtRoot { nodes } => {
                for child in nodes {
                    if let AstNode::AtRule { name, .. } = child
                        && name.eq_ignore_ascii_case("@property")
                    {
                        continue;
                    }
                    check_ast_nodes_capability(std::slice::from_ref(child), matrix)?;
                }
            }
        }
    }
    Ok(())
}

/// 保持插入顺序的变体解析缓存（既避免 `HashMap` 遍历非确定性，又维护 `Arc` 对象身份）。
struct VariantCache {
    entries: Vec<(String, Option<Arc<Variant>>)>,
    index: HashMap<String, usize>,
}

impl VariantCache {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
            index: HashMap::new(),
        }
    }

    fn len(&self) -> usize {
        self.entries.len()
    }

    fn parse(&mut self, registry: &VariantRegistry, raw: &str) -> Option<Arc<Variant>> {
        self.parse_depth(registry, raw, 0)
    }

    fn parse_depth(
        &mut self,
        registry: &VariantRegistry,
        raw: &str,
        depth: usize,
    ) -> Option<Arc<Variant>> {
        if let Some(&idx) = self.index.get(raw) {
            return self.entries[idx].1.clone();
        }
        let parsed = parse_variant_with_resolver(
            registry,
            raw,
            false,
            depth,
            &mut |reg, inner_raw, inner_rel, inner_depth| {
                if inner_rel {
                    parse_variant_uncached(reg, inner_raw, true, inner_depth).map(Arc::new)
                } else {
                    self.parse_depth(reg, inner_raw, inner_depth)
                }
            },
        )
        .map(Arc::new);
        let idx = self.entries.len();
        self.entries.push((raw.to_owned(), parsed.clone()));
        self.index.insert(raw.to_owned(), idx);
        parsed
    }

    fn get_ref(&self, raw: &str) -> Option<&Variant> {
        let &idx = self.index.get(raw)?;
        self.entries[idx].1.as_deref()
    }
}

/// 保证严格弱序的变体比较包装：防止 `Variants.compare` 在同值不同修饰符（如
/// `group-hover/foo` 与 `group-hover/[foo]`）上的非反对称结果触发 Rust 排序 panic。
fn strict_weak_variant_cmp(
    registry: &VariantRegistry,
    a_raw: &str,
    a: Option<&Variant>,
    z_raw: &str,
    z: Option<&Variant>,
) -> Ordering {
    if a_raw == z_raw {
        return Ordering::Equal;
    }
    let fwd = registry.compare(a, z);
    let rev = registry.compare(z, a);
    if fwd == -rev {
        match fwd.cmp(&0) {
            Ordering::Equal => a_raw.cmp(z_raw),
            ord => ord,
        }
    } else {
        a_raw.cmp(z_raw)
    }
}

/// Tailwind CSS 4.3.5 前端设计系统实例。
///
/// 持有变体注册表、主题表、自定义探测工具、插入有序的变体解析缓存（保持
/// `Variants.compare` 的对象身份语义）与 `get_variant_order` 缓存（按缓存条数复用）。
pub struct DesignSystem {
    variants: VariantRegistry,
    theme: ThemeLookup,
    custom_utilities: HashMap<String, Vec<AstNode>>,
    variant_cache: VariantCache,
    cached_variant_order: Option<CachedVariantOrder>,
    next_cache_generation: u64,
}

struct CachedVariantOrder {
    generation: u64,
    parsed_count: usize,
    order: HashMap<Variant, usize>,
}

impl Default for DesignSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl DesignSystem {
    /// 使用钉住的 Tailwind 4.3.5 默认主题与完整变体注册表构造。
    pub fn new() -> Self {
        Self {
            variants: VariantRegistry::new(),
            theme: ThemeLookup::from_default_theme(),
            custom_utilities: HashMap::new(),
            variant_cache: VariantCache::new(),
            cached_variant_order: None,
            next_cache_generation: 1,
        }
    }

    /// 使用自定义主题变量表构造（完全替换默认主题，例如 `sort.test.ts` 的精简主题）。
    pub fn with_theme(pairs: &[(&str, &str)]) -> Self {
        let theme = ThemeLookup::from_pairs(pairs);
        let mut variants = VariantRegistry::new();
        variants.set_breakpoints(theme.breakpoints());
        variants.set_containers(theme.containers());
        Self {
            variants,
            theme,
            custom_utilities: HashMap::new(),
            variant_cache: VariantCache::new(),
            cached_variant_order: None,
            next_cache_generation: 1,
        }
    }

    /// 在默认 Tailwind 4.3.5 主题之上叠加热点/语义变量覆盖（例如 `--color-brand`、`--breakpoint-tablet`）。
    pub fn with_theme_overrides(overrides: &[(&str, &str)]) -> Self {
        let theme = ThemeLookup::from_default_with_overrides(overrides);
        let mut variants = VariantRegistry::new();
        variants.set_breakpoints(theme.breakpoints());
        variants.set_containers(theme.containers());
        Self {
            variants,
            theme,
            custom_utilities: HashMap::new(),
            variant_cache: VariantCache::new(),
            cached_variant_order: None,
            next_cache_generation: 1,
        }
    }

    /// 只读访问变体注册表。
    pub fn variants(&self) -> &VariantRegistry {
        &self.variants
    }

    /// 注册额外静态变体到指定 `order`（供参考向量测试注册 `zz-alpha`/`zz-beta`）。
    pub fn register_static_variant(&mut self, name: impl Into<String>, order: u16) {
        self.variants.register_static(name, order);
        self.cached_variant_order = None;
    }

    /// 注册自定义静态工具类（供参考向量测试注册 `probe-*` 工具）。
    pub fn register_static_utility(&mut self, name: impl Into<String>, nodes: Vec<AstNode>) {
        self.custom_utilities.insert(name.into(), nodes);
    }

    /// 解析并缓存变体（相同输入返回同一指针，满足 `Variants.compare` 的身份比较语义）。
    pub fn parse_variant(&mut self, raw: &str) -> Option<&Variant> {
        let _ = self.variant_cache.parse(&self.variants, raw);
        self.variant_cache.get_ref(raw)
    }

    /// 解析一条候选类名，并把遇到的变体登记到缓存以供 [`Self::get_variant_order`] 排位。
    pub fn parse_candidate(&mut self, raw: &str) -> Option<Candidate> {
        if raw.is_empty() || raw.bytes().any(|b| b.is_ascii_whitespace()) {
            return None;
        }
        let parts = split_top_level(raw, ':');
        let (&base_raw, variant_strs) = parts.split_last()?;
        if base_raw.is_empty() || variant_strs.len() > MAX_VARIANT_STACK {
            return None;
        }

        // 先逐段通过缓存解析变体（含非法变体 -> None，以与 Tailwind `parsedVariants` 计数保持一致，
        // 同时让复合变体内层共享 `Arc<Variant>` 对象身份）。
        let mut parsed_variants = Vec::with_capacity(variant_strs.len());
        let mut all_valid = true;
        for &v_raw in variant_strs {
            match self.variant_cache.parse(&self.variants, v_raw) {
                Some(v) => parsed_variants.push((*v).clone()),
                None => all_valid = false,
            }
        }
        if !all_valid {
            return None;
        }

        let (utility, important) = parse_candidate_utility(base_raw)?;
        // 确保有效工具存在（未知类名在 `parseCandidate` 阶段返回空）。
        compile_utility(&self.theme, &self.custom_utilities, &utility, false)?;
        Some(Candidate {
            raw: raw.to_owned(),
            variants: parsed_variants,
            utility,
            important,
        })
    }

    /// 计算或复用已解析变体的名次表（对应 `variant-rank.tsv` 全部 13 步）。
    ///
    /// 返回 `(cache_generation, &rank_map)`：当 `variant_cache` 大小未变时直接命中
    /// 缓存并返回同一个 `cache_generation`。
    pub fn get_variant_order(&mut self) -> (u64, &HashMap<Variant, usize>) {
        let current_size = self.variant_cache.len();
        let hit = self
            .cached_variant_order
            .as_ref()
            .is_some_and(|c| c.parsed_count == current_size);
        if !hit {
            let mut ptrs: Vec<(&str, Option<&Variant>)> = self
                .variant_cache
                .entries
                .iter()
                .map(|(raw, opt)| (raw.as_str(), opt.as_deref()))
                .collect();
            let registry = &self.variants;
            ptrs.sort_by(|&(a_raw, a), &(z_raw, z)| {
                strict_weak_variant_cmp(registry, a_raw, a, z_raw, z)
            });

            let mut order = HashMap::new();
            let mut prev: Option<&Variant> = None;
            let mut index = 0usize;
            for (_, item) in ptrs {
                let Some(variant) = item else {
                    continue;
                };
                if let Some(p) = prev
                    && registry.compare(Some(p), Some(variant)) != 0
                {
                    index += 1;
                }
                order.insert(variant.clone(), index);
                prev = Some(variant);
            }

            let generation = self.next_cache_generation;
            self.next_cache_generation += 1;
            self.cached_variant_order = Some(CachedVariantOrder {
                generation,
                parsed_count: current_size,
                order,
            });
        }
        let cached = self
            .cached_variant_order
            .as_ref()
            .expect("cached_variant_order was just populated");
        (cached.generation, &cached.order)
    }

    /// 检查候选变体链在当前主题下是否全部可编译（例如 `min-foo:p-1` 在无 `--breakpoint-foo` 时产空规则）。
    fn variant_is_compilable(&self, v: &Variant) -> bool {
        match v {
            Variant::Static { root } => self.variants.get(root).is_some(),
            Variant::Functional { root, .. } if root == "min" || root == "max" => {
                self.variants.resolve_breakpoint_str(v).is_some()
            }
            Variant::Functional { root, .. } if root == "@" || root == "@min" || root == "@max" => {
                self.variants.resolve_container_str(v).is_some()
            }
            Variant::Compound { variant, .. } => self.variant_is_compilable(variant),
            _ => true,
        }
    }

    /// 编译单条候选类名为 [`CompiledCandidate`]。
    ///
    /// 非法变体、未知工具或缺失主题断点（如 `min-foo:p-1`）返回 `None`。
    pub fn compile_candidate(&mut self, raw: &str) -> Option<CompiledCandidate> {
        let candidate = self.parse_candidate(raw)?;
        if !candidate
            .variants
            .iter()
            .all(|v| self.variant_is_compilable(v))
        {
            return None;
        }
        let nodes = compile_utility(
            &self.theme,
            &self.custom_utilities,
            &candidate.utility,
            candidate.important,
        )?;
        if nodes.is_empty() {
            return None;
        }
        let property_sort = compute_property_sort(&nodes);
        Some(CompiledCandidate {
            raw: raw.to_owned(),
            candidate,
            nodes,
            property_sort,
        })
    }

    /// 编译并按 [`CapabilityMatrix`] 校验单条候选类名。
    ///
    /// # Errors
    ///
    /// 候选编译成功但违反能力矩阵（例如 `inline-flex`、`m-4`、`before:content-['']`）时
    /// 返回 [`CapabilityError`]；未知类名（如非 Tailwind class hook）返回 `Ok(None)`。
    pub fn compile_checked(
        &mut self,
        raw: &str,
        matrix: CapabilityMatrix,
    ) -> Result<Option<CompiledCandidate>, CapabilityError> {
        let Some(compiled) = self.compile_candidate(raw) else {
            return Ok(None);
        };
        compiled.check_capability(matrix)?;
        Ok(Some(compiled))
    }

    /// 计算一组候选类名的 Tailwind 4.3.5 级联顺序（对应 `DesignSystem.getClassOrder`）。
    ///
    /// 未知类名或产空规则的候选返回 `None`；有效候选按 `rule-sort.tsv` 排序后给出
    /// 升序名次 `Some(rank)`。
    pub fn get_class_order(&mut self, classes: &[&str]) -> Vec<(String, Option<usize>)> {
        // 1. 编译每个候选（去重后计数决定是否启用 variantOrderMap）
        let mut compiled_map: HashMap<String, CompiledCandidate> = HashMap::new();
        for &raw in classes {
            if !compiled_map.contains_key(raw)
                && let Some(compiled) = self.compile_candidate(raw)
            {
                compiled_map.insert(raw.to_owned(), compiled);
            }
        }

        // 2. 与 `variant-mask` 判定表一致：仅当有效候选数 > 1 时查 variantOrderMap。
        let variant_order_map: Option<HashMap<Variant, usize>> = if compiled_map.len() > 1 {
            Some(self.get_variant_order().1.clone())
        } else {
            None
        };

        // 3. 构造每条有效候选的 RuleSortKey 并排序
        let mut sort_keys: Vec<RuleSortKey> = compiled_map
            .values()
            .map(|c| {
                let mut mask = VariantMask::empty();
                if let Some(ref map) = variant_order_map {
                    for v in &c.candidate.variants {
                        if let Some(&rank) = map.get(v) {
                            mask.set_bit(rank);
                        }
                    }
                }
                RuleSortKey {
                    variant_mask: mask,
                    properties: c.property_sort.clone(),
                    candidate: c.raw.clone(),
                }
            })
            .collect();

        sort_keys.sort_by(compare_rule_sort);

        let ranks: HashMap<&str, usize> = sort_keys
            .iter()
            .enumerate()
            .map(|(idx, key)| (key.candidate.as_str(), idx))
            .collect();

        classes
            .iter()
            .map(|&raw| (raw.to_owned(), ranks.get(raw).copied()))
            .collect()
    }
}
