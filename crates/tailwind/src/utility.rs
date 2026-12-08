//! Tailwind CSS 4.3.5 前端设计系统：`DesignSystem`、变体名次缓存、规则编译与能力门禁。
//!
//! `DesignSystem` 把变体注册表、主题表、候选解析器、工具展开器与排序器统一成一个
//! 前端入口，与 `zenui-style::cascade` 严格解耦：它只产出 CSS AST、排序键与
//! 能力校验结果，不侵入引擎的级联或求值阶段。

use std::collections::HashMap;

use zenui_css::parser::parse_inline_style;
use zenui_css::selector::PseudoElement;
use zenui_style::cascade::{CapabilityError, CapabilityMatrix, CapabilityStatus};

use crate::candidate::{Candidate, parse_candidate, parse_variant};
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
    /// # Errors
    ///
    /// 变体伪元素（如 `before:`、`after:`、`placeholder:`、`selection:`、`marker:`）或
    /// 展开出的任一 CSS 声明不被能力矩阵接受时返回 [`CapabilityError`]。
    pub fn check_capability(&self, matrix: CapabilityMatrix) -> Result<(), CapabilityError> {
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
            "visited" | "target" | "autofill" => {
                if matrix.profile() == zenui_style::cascade::CapabilityProfile::FullCascade {
                    return Ok(());
                }
                Err(CapabilityError::new(
                    format!("{root}:"),
                    CapabilityStatus::Unsupported {
                        reason: "browser navigation/autofill variants do not apply in ZenUI",
                        suggestion: "use `data-*` attributes or supported state variants",
                    },
                ))
            }
            _ => Ok(()),
        },
        Variant::Compound { variant, .. } => check_variant_capability(variant, matrix),
        Variant::Functional { .. } | Variant::Arbitrary { .. } => Ok(()),
    }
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
    if matrix.profile() == zenui_style::cascade::CapabilityProfile::FullCascade {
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
                let text = format!("{property}: {val}");
                if let Ok(parsed) = parse_inline_style(&text) {
                    for decl in &parsed {
                        matrix.check_declaration(decl)?;
                    }
                }
            }
            AstNode::Rule { nodes, .. } | AstNode::AtRule { nodes, .. } => {
                check_ast_nodes_capability(nodes, matrix)?;
            }
            AstNode::AtRoot { .. } => {}
        }
    }
    Ok(())
}

/// Tailwind CSS 4.3.5 前端设计系统实例。
///
/// 持有变体注册表、主题表、自定义探测工具、变体解析缓存（保持 `Variants.compare` 的
/// 对象身份语义）与 `get_variant_order` 缓存（按 `parsed_variants.len()` 复用）。
pub struct DesignSystem {
    variants: VariantRegistry,
    theme: ThemeLookup,
    custom_utilities: HashMap<String, Vec<AstNode>>,
    parsed_variants: HashMap<String, Option<Box<Variant>>>,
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
            parsed_variants: HashMap::new(),
            cached_variant_order: None,
            next_cache_generation: 1,
        }
    }

    /// 使用自定义主题变量表构造（例如 `sort.test.ts` 的精简主题）。
    pub fn with_theme(pairs: &[(&str, &str)]) -> Self {
        let theme = ThemeLookup::from_pairs(pairs);
        let mut variants = VariantRegistry::new();
        variants.set_breakpoints(theme.breakpoints());
        variants.set_containers(theme.containers());
        Self {
            variants,
            theme,
            custom_utilities: HashMap::new(),
            parsed_variants: HashMap::new(),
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
        if !self.parsed_variants.contains_key(raw) {
            let parsed = parse_variant(&self.variants, raw).map(Box::new);
            self.parsed_variants.insert(raw.to_owned(), parsed);
        }
        self.parsed_variants.get(raw).and_then(|v| v.as_deref())
    }

    /// 解析一条候选类名，并把遇到的变体登记到缓存以供 [`Self::get_variant_order`] 排位。
    pub fn parse_candidate(&mut self, raw: &str) -> Option<Candidate> {
        // 先登记每一段变体（含非法变体 -> None，以与 Tailwind `parsedVariants` 计数保持一致）。
        let parts = crate::candidate::split_top_level(raw, ':');
        if parts.len() > 1 {
            for &v_raw in &parts[..parts.len() - 1] {
                let _ = self.parse_variant(v_raw);
            }
        }
        let candidate = parse_candidate(&self.variants, raw)?;
        // 确保有效工具存在（未知类名在 `parseCandidate` 阶段返回空）。
        compile_utility(
            &self.theme,
            &self.custom_utilities,
            &candidate.utility,
            false,
        )?;
        Some(candidate)
    }

    /// 计算或复用已解析变体的名次表（对应 `variant-rank.tsv` 全部 13 步）。
    ///
    /// 返回 `(cache_generation, &rank_map)`：当 `parsed_variants` 大小未变时直接命中
    /// 缓存并返回同一个 `cache_generation`。
    pub fn get_variant_order(&mut self) -> (u64, &HashMap<Variant, usize>) {
        let current_size = self.parsed_variants.len();
        let hit = self
            .cached_variant_order
            .as_ref()
            .is_some_and(|c| c.parsed_count == current_size);
        if !hit {
            let mut ptrs: Vec<Option<&Variant>> = self
                .parsed_variants
                .values()
                .map(|opt| opt.as_deref())
                .collect();
            let registry = &self.variants;
            ptrs.sort_by(|&a, &z| registry.compare(a, z).cmp(&0));

            let mut order = HashMap::new();
            let mut prev: Option<&Variant> = None;
            let mut index = 0usize;
            for item in ptrs {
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
