//! Tailwind CSS 4.3.5 前端设计系统：`DesignSystem`、变体名次缓存、规则编译与能力门禁。
//!
//! `DesignSystem` 把变体注册表、主题表、候选解析器、工具展开器与排序器统一成一个
//! 前端入口，与 `zenui-style::cascade` 严格解耦：它只产出 CSS AST、排序键与
//! 能力校验结果，不侵入引擎的级联或求值阶段。

use std::collections::HashMap;
use std::sync::Arc;

use zenui_style::cascade::{CapabilityError, CapabilityMatrix, CapabilityProfile};

use crate::candidate::{
    Candidate, MAX_COMPOUND_DEPTH, MAX_VARIANT_STACK, has_balanced_delimiters,
    parse_candidate_utility, parse_variant_with_resolver, split_top_level,
};
use crate::compile_util::{ThemeLookup, compile_utility};
use crate::order::{
    AstNode, PropertySort, RuleSortKey, Variant, VariantMask, VariantRegistry, compare_rule_sort,
    compute_property_sort,
};
use crate::utility_capability::{
    ResolvedVariantThresholds, VariantCtx, VariantThresholdLookup, check_ast_nodes_capability,
    check_utility_data_type_hints, check_variant_capability_ctx, eval_variant_supports,
    prune_inactive_supports_ast, variant_supports_active, variant_wraps_at_rule,
};

/// 单个 `DesignSystem` 实例内变体解析缓存的容量上限，防止动态类名导致无界增长。
pub const MAX_CACHED_VARIANTS: usize = 65_536;

/// 负向（非法）变体缓存上限，防止大量非法输入挤占合法变体的排位缓存容量。
const MAX_CACHED_INVALID_VARIANTS: usize = 4_096;

/// 单条解析并展开后的 Tailwind 候选（含变体链、工具声明 AST 与排序键）。
///
/// S01 PR 1 产出候选的已解析 `candidate`（含变体链与 `!important`）、工具主体 AST `nodes`
/// （对 `before:`/`after:` 在计算 `property_sort` 之后自动补齐 `content: var(--tw-content)` 声明，
/// 与 Tailwind 4.3.5 `compileAstNodes` 一致）与 `property_sort`；将变体链下沉为完整
/// `ParsedRule` 选择器与 `@media`/`@container`/`@supports` 条件的级联装配属于 S01 后续
/// `resolve` 集成阶段。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledCandidate {
    /// 原始候选类名。
    pub raw: String,
    /// 解析后的候选结构（含变体链与工具主体及 `!important`）。
    pub candidate: Candidate,
    /// 展开出的工具主体 CSS AST 节点（含 `before:`/`after:` 注入的 `content` 声明）。
    pub nodes: Vec<AstNode>,
    /// 属性排序键（供 `get_class_order` 与层内排序使用）。
    pub property_sort: PropertySort,
    /// 编译期从设计系统主题快照的命名断点与容器查询阈值，供 `check_capability` 闭默认校验。
    resolved_thresholds: ResolvedVariantThresholds,
}

impl CompiledCandidate {
    /// 判断本候选上的所有 `@supports` 变体条件在给定能力矩阵下是否均成立。
    ///
    /// 在 [`CapabilityProfile::FullCascade`] 下始终返回 `true`。在 [`CapabilityProfile::Current`]
    /// 下静态求值 `supports-*`、`not-supports-*` 与 `[@supports ...]` 变体；返回 `false` 表示
    /// 该候选在当前渲染器能力下属于应静态裁剪的死分支。
    pub fn supports_active(&self, matrix: CapabilityMatrix) -> bool {
        if matrix.profile() == CapabilityProfile::FullCascade {
            return true;
        }
        self.candidate
            .variants
            .iter()
            .all(|v| variant_supports_active(v, matrix))
    }

    /// 按给定 [`CapabilityMatrix`] 校验本候选的所有变体与声明是否允许进入生产作者面。
    ///
    /// 校验遵循闭默认（fail-closed）原则：任一变体伪元素/任意选择器、嵌套规则选择器或
    /// 无法解析的声明都会被拒绝并返回结构化的 [`CapabilityError`]。若存在语法合法但
    /// 在当前能力矩阵下静态求值为 `false` 的 `@supports` 变体，则仅校验 `@supports` 条件
    /// 语法并跳过死分支主体检查（配合 [`DesignSystem::compile_checked`] 静态裁剪其节点）。
    ///
    /// # Errors
    ///
    /// 变体伪元素（如 `before:`、`after:`、`placeholder:`、`selection:`、`marker:`）、
    /// 任意变体选择器（如 `[&::before]:`、`[&:visited]:`、`has-[:has(.a)]:`）、条件化
    /// `container-type` 或活动分支展开出的任一 CSS 规则/声明不被能力矩阵接受时返回
    /// [`CapabilityError`]。
    pub fn check_capability(&self, matrix: CapabilityMatrix) -> Result<(), CapabilityError> {
        if matrix.profile() == CapabilityProfile::FullCascade {
            return Ok(());
        }
        // 先校验所有 `@supports` 变体语法并静态求值；若任一 `@supports` 为 false，则整条候选
        // 属于展开期裁剪的死分支，跳过其被保护的主体检查。
        let mut all_supports_active = true;
        let mut has_dynamic_variant = false;
        for variant in &self.candidate.variants {
            match eval_variant_supports(variant, matrix)? {
                Some(active) => {
                    if !active {
                        all_supports_active = false;
                    }
                }
                None => {
                    has_dynamic_variant = true;
                }
            }
        }
        if !all_supports_active {
            return Ok(());
        }
        let lookup = VariantThresholdLookup::Snapshot(&self.resolved_thresholds);
        for variant in &self.candidate.variants {
            check_variant_capability_ctx(variant, matrix, VariantCtx::default(), lookup)?;
        }
        check_ast_nodes_capability(&self.nodes, matrix, has_dynamic_variant)?;
        check_utility_data_type_hints(&self.candidate.utility, &self.nodes)
    }
}

fn ast_declares_tw_content(nodes: &[AstNode]) -> bool {
    nodes.iter().any(|n| match n {
        AstNode::Declaration {
            property,
            value: Some(val),
            ..
        } => property == "content" && val == "var(--tw-content)",
        AstNode::Rule { nodes, .. } | AstNode::AtRule { nodes, .. } | AstNode::AtRoot { nodes } => {
            ast_declares_tw_content(nodes)
        }
        AstNode::Declaration { value: None, .. } => false,
    })
}

fn selector_list_has_pseudo_element(list: &zenui_css::selector::SelectorList) -> bool {
    fn compound_has_pe(c: &zenui_css::selector::CompoundSelector) -> bool {
        if c.pseudo_element.is_some() {
            return true;
        }
        c.simples.iter().any(|s| match s {
            zenui_css::selector::SimpleSelector::PseudoClass(
                zenui_css::selector::PseudoClass::Is(items)
                | zenui_css::selector::PseudoClass::Where(items)
                | zenui_css::selector::PseudoClass::Not(items),
            ) => items.iter().any(|sel| {
                compound_has_pe(&sel.head) || sel.tail.iter().any(|(_, c)| compound_has_pe(c))
            }),
            zenui_css::selector::SimpleSelector::PseudoClass(
                zenui_css::selector::PseudoClass::Has(items),
            ) => items.iter().any(|rel| {
                compound_has_pe(&rel.selector.head)
                    || rel.selector.tail.iter().any(|(_, c)| compound_has_pe(c))
            }),
            _ => false,
        })
    }
    list.selectors
        .iter()
        .any(|sel| compound_has_pe(&sel.head) || sel.tail.iter().any(|(_, c)| compound_has_pe(c)))
}

fn selector_tokens_have_pseudo_element(selector: &str) -> bool {
    zenui_css::lexer::tokenize(selector).is_ok_and(|tokens| {
        tokens.windows(2).any(|w| {
            matches!(w[0].token, zenui_css::lexer::CssToken::Colon)
                && matches!(w[1].token, zenui_css::lexer::CssToken::Colon)
                && w[0].span.offset + w[0].span.len == w[1].span.offset
        })
    })
}

/// 返回可被 `not-*` 复合的精确小写 `@media`/`@supports`/`@container` 任意变体参数切片；
/// 其余 `@` 规则（如 `@starting-style`、`@layer`、`@keyframes`、`@MEDIA`）返回 `None`。
pub(crate) fn compoundable_at_rule_params(selector: &str) -> Option<&str> {
    for kw in ["@media", "@supports", "@container"] {
        if let Some(rest) = selector.strip_prefix(kw)
            && rest
                .as_bytes()
                .first()
                .is_some_and(|b| b.is_ascii_whitespace() || *b == b'(')
        {
            return Some(rest);
        }
    }
    None
}

fn variant_contains_hover(v: &Variant) -> bool {
    match v {
        Variant::Static { root } => root == "hover",
        Variant::Compound { variant, .. } => variant_contains_hover(variant),
        _ => false,
    }
}

/// 对应 Tailwind 4.3.5 双分支 `not-hover` 限制：凡内层包含 `not(...hover...)` 的复合链，
/// 不得再被任何外层复合变体（`group`/`peer`/`has`/`in`/`not`）包裹。
pub(crate) fn variant_has_not_over_hover(v: &Variant) -> bool {
    match v {
        Variant::Compound { root, variant, .. } => {
            (root == "not" && variant_contains_hover(variant))
                || variant_has_not_over_hover(variant)
        }
        _ => false,
    }
}

/// 对应 Tailwind 4.3.5 `not` 复合变体对逗号分隔 `@media`/`@supports`/`@container` 查询的拒绝规则。
pub(crate) fn not_rejects_comma_at_rule(root: &str, inner: &Variant) -> bool {
    if root != "not" {
        return false;
    }
    if let Variant::Arbitrary { selector, .. } = inner
        && let Some(params) = compoundable_at_rule_params(selector)
    {
        return split_top_level(params, ',').len() > 1;
    }
    false
}

/// 对应 Tailwind 4.3.5 `Compounds.Never`：禁止 `*`/`**`、伪元素、`starting`、含伪元素的任意变体，
/// 以及非 `@media`/`@supports`/`@container` 的任意 `@` 规则被复合变体包裹。
pub(crate) fn variant_cannot_compound(v: &Variant) -> bool {
    match v {
        Variant::Static { root } => matches!(
            root.as_str(),
            "*" | "**"
                | "first-letter"
                | "first-line"
                | "marker"
                | "selection"
                | "file"
                | "placeholder"
                | "backdrop"
                | "details-content"
                | "before"
                | "after"
                | "starting"
        ),
        Variant::Arbitrary { selector, .. } => {
            if selector.starts_with('@') {
                return compoundable_at_rule_params(selector).is_none();
            }
            selector_tokens_have_pseudo_element(selector)
                || zenui_css::selector::parse_selector_list(
                    selector,
                    zenui_css::selector::SelectorProfile::FullCascade,
                )
                .is_ok_and(|list| selector_list_has_pseudo_element(&list))
        }
        Variant::Compound { variant, .. } => variant_cannot_compound(variant),
        Variant::Functional { .. } => false,
    }
}

fn variant_compound_depth(v: &Variant) -> usize {
    match v {
        Variant::Compound { variant, .. } => 1 + variant_compound_depth(variant),
        _ => 0,
    }
}

/// 保持插入顺序的变体解析缓存（既避免 `HashMap` 遍历非确定性，又维护 `Arc` 对象身份）。
struct VariantCache {
    entries: Vec<(String, Option<Arc<Variant>>)>,
    index: HashMap<String, usize>,
    invalid_count: usize,
    max_entries: usize,
}

impl VariantCache {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
            index: HashMap::new(),
            invalid_count: 0,
            max_entries: MAX_CACHED_VARIANTS,
        }
    }

    fn len(&self) -> usize {
        self.entries.len()
    }

    fn invalidate_for_static_variant(&mut self, name: &str) {
        let suffix = format!("-{name}");
        let mid = format!("-{name}/");
        self.entries.retain(|(raw, v)| {
            v.is_some()
                && raw != name
                && !raw.ends_with(&suffix)
                && !raw.contains(&mid)
                && !raw.starts_with(&format!("{name}/"))
        });
        self.invalid_count = 0;
        self.index.clear();
        for (i, (k, _)) in self.entries.iter().enumerate() {
            self.index.insert(k.clone(), i);
        }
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
        if depth > MAX_COMPOUND_DEPTH {
            return None;
        }
        if let Some(&idx) = self.index.get(raw) {
            let cached = self.entries[idx].1.as_ref()?;
            if depth + variant_compound_depth(cached) > MAX_COMPOUND_DEPTH {
                return None;
            }
            return Some(Arc::clone(cached));
        }
        // 缓存饱和后对未缓存的新变体闭默认返回 `None`，避免绕过 `raw_order` 导致级联排序丢失变体位掩码。
        if self.entries.len() >= self.max_entries {
            return None;
        }
        let parsed = parse_variant_with_resolver(
            registry,
            raw,
            depth,
            &mut |reg, inner_raw, inner_depth| self.parse_depth(reg, inner_raw, inner_depth),
        )
        .map(Arc::new);
        match &parsed {
            Some(_) => {
                if self.entries.len() >= self.max_entries {
                    return None;
                }
                let idx = self.entries.len();
                self.entries.push((raw.to_owned(), parsed.clone()));
                self.index.insert(raw.to_owned(), idx);
            }
            None => {
                if depth == 0
                    && self.entries.len() < self.max_entries
                    && self.invalid_count < MAX_CACHED_INVALID_VARIANTS
                {
                    self.invalid_count += 1;
                    let idx = self.entries.len();
                    self.entries.push((raw.to_owned(), None));
                    self.index.insert(raw.to_owned(), idx);
                }
            }
        }
        parsed
    }

    fn get_ref(&self, raw: &str) -> Option<&Variant> {
        let &idx = self.index.get(raw)?;
        self.entries[idx].1.as_deref()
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
    raw_order: HashMap<String, usize>,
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
        let name = name.into();
        self.variants.register_static(name.clone(), order);
        self.variant_cache.invalidate_for_static_variant(&name);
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
        if raw.is_empty()
            || raw.bytes().any(|b| b.is_ascii_whitespace())
            || !has_balanced_delimiters(raw)
        {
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

    fn ensure_variant_order(&mut self) -> &CachedVariantOrder {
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
            // `slice::sort_by` 是稳定排序，与 JS `Array.prototype.sort` 一致：对归一化后文本相等
            // 的不同任意变体实例保持原始插入顺序，再通过 `registry.compare` 的指针身份分配独立名次。
            ptrs.sort_by(|&(_, a), &(_, z)| registry.total_cmp_for_sort(a, z));

            let mut order = HashMap::new();
            let mut raw_order = HashMap::new();
            let mut prev: Option<&Variant> = None;
            let mut index = 0usize;
            for (raw_var, item) in ptrs {
                let Some(variant) = item else {
                    continue;
                };
                if let Some(p) = prev
                    && registry.compare(Some(p), Some(variant)) != 0
                {
                    index += 1;
                }
                raw_order.insert(raw_var.to_owned(), index);
                order.entry(variant.clone()).or_insert(index);
                prev = Some(variant);
            }

            let generation = self.next_cache_generation;
            self.next_cache_generation += 1;
            self.cached_variant_order = Some(CachedVariantOrder {
                generation,
                parsed_count: current_size,
                order,
                raw_order,
            });
        }
        self.cached_variant_order
            .as_ref()
            .expect("cached_variant_order was just populated")
    }

    /// 计算或复用已解析变体的名次表（对应 `variant-rank.tsv` 全部 13 步）。
    ///
    /// 返回 `(cache_generation, &rank_map)`：当 `variant_cache` 大小未变时直接命中
    /// 缓存并返回同一个 `cache_generation`。注意本接口以结构化 [`Variant`] 为键；若需
    /// 为归一化后文本相等的不同任意变体保留独立实例名次，请使用 [`Self::get_variant_order_by_raw`]。
    pub fn get_variant_order(&mut self) -> (u64, &HashMap<Variant, usize>) {
        let cached = self.ensure_variant_order();
        (cached.generation, &cached.order)
    }

    /// 按原始变体拼写返回已解析变体的名次表（保留归一化等价任意变体的实例身份）。
    pub fn get_variant_order_by_raw(&mut self) -> (u64, &HashMap<String, usize>) {
        let cached = self.ensure_variant_order();
        (cached.generation, &cached.raw_order)
    }

    /// 检查候选变体链在当前主题下是否全部可编译（例如 `min-foo:p-1`、`group-supports-*:p-1`、`group-*:p-1` 产空规则）。
    fn variant_is_compilable(&self, v: &Variant) -> bool {
        self.variant_is_compilable_in(v, false)
    }

    fn variant_is_compilable_in(&self, v: &Variant, allows_relative: bool) -> bool {
        match v {
            Variant::Static { root } => self.variants.get(root).is_some(),
            Variant::Arbitrary { relative, .. } => !*relative || allows_relative,
            Variant::Functional { root, .. } if root == "min" || root == "max" => {
                self.variants.resolve_breakpoint_str(v).is_some()
            }
            Variant::Functional { root, .. } if root == "@" || root == "@min" || root == "@max" => {
                self.variants.resolve_container_str(v).is_some()
            }
            Variant::Compound { root, variant, .. } => {
                if variant_cannot_compound(variant)
                    || variant_has_not_over_hover(variant)
                    || not_rejects_comma_at_rule(root, variant)
                {
                    return false;
                }
                if matches!(root.as_str(), "group" | "peer" | "has" | "in")
                    && variant_wraps_at_rule(
                        variant,
                        VariantThresholdLookup::Registry(&self.variants),
                    )
                {
                    return false;
                }
                self.variant_is_compilable_in(variant, matches!(root.as_str(), "has" | "in"))
            }
            _ => true,
        }
    }

    /// 解析并展开单条候选类名为 [`CompiledCandidate`]。
    ///
    /// 非法变体、未知工具或缺失主题断点（如 `min-foo:p-1`）返回 `None`。
    /// 与 Tailwind 4.3.5 `compileAstNodes` 一致：`property_sort` 先按工具主体计算，
    /// 再对未显式声明 `content` 的 `before:`/`after:` 候选前置 `content: var(--tw-content)`。
    pub fn compile_candidate(&mut self, raw: &str) -> Option<CompiledCandidate> {
        let candidate = self.parse_candidate(raw)?;
        if !candidate
            .variants
            .iter()
            .all(|v| self.variant_is_compilable(v))
        {
            return None;
        }
        let mut nodes = compile_utility(
            &self.theme,
            &self.custom_utilities,
            &candidate.utility,
            candidate.important,
        )?;
        if nodes.is_empty() {
            return None;
        }
        // 与 Tailwind 4.3.5 `compileAstNodes` 一致：`property_sort` 必须在变体注入 `content` 之前计算，
        // 避免 `before:[--foo:1]` 被注入的 `content` 污染排序键而与 `before:content-['x']` 倒序。
        let property_sort = compute_property_sort(&nodes);
        if candidate
            .variants
            .iter()
            .any(|v| matches!(v, Variant::Static { root } if root == "before" || root == "after"))
            && !ast_declares_tw_content(&nodes)
        {
            let insert_at = nodes
                .iter()
                .position(|n| !matches!(n, AstNode::AtRoot { .. }))
                .unwrap_or(nodes.len());
            nodes.insert(insert_at, AstNode::decl("content", "var(--tw-content)"));
        }
        let resolved_thresholds =
            ResolvedVariantThresholds::collect_from(&candidate.variants, &self.variants);
        Some(CompiledCandidate {
            raw: raw.to_owned(),
            candidate,
            nodes,
            property_sort,
            resolved_thresholds,
        })
    }

    /// 编译并按 [`CapabilityMatrix`] 校验单条候选类名。
    ///
    /// 若候选携带在 `matrix` 下静态求值为 `false` 的 `@supports` 变体，返回 `Ok(Some(compiled))`
    /// 且将其 `nodes` 静态裁剪为空（[`CompiledCandidate::supports_active`] 返回 `false`），
    /// 与未知类名（`Ok(None)`）及受拒能力（`Err(CapabilityError)`）明确区分。
    ///
    /// # Errors
    ///
    /// 候选编译成功但活动分支违反能力矩阵（例如 `inline-flex`、`m-4`、`before:content-['']`）时
    /// 返回 [`CapabilityError`]；未知类名（如非 Tailwind class hook）返回 `Ok(None)`。
    pub fn compile_checked(
        &mut self,
        raw: &str,
        matrix: CapabilityMatrix,
    ) -> Result<Option<CompiledCandidate>, CapabilityError> {
        let Some(mut compiled) = self.compile_candidate(raw) else {
            return Ok(None);
        };
        compiled.check_capability(matrix)?;
        if matrix.profile() == CapabilityProfile::Current {
            if !compiled.supports_active(matrix) {
                compiled.nodes.clear();
            } else {
                prune_inactive_supports_ast(&mut compiled.nodes, matrix);
            }
        }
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

        // 2. 与 `variant-mask` 判定表一致：仅当有效候选数 > 1 时查 variantOrderMap（按原始变体实例键查找）。
        let variant_order_map: Option<HashMap<String, usize>> = if compiled_map.len() > 1 {
            Some(self.ensure_variant_order().raw_order.clone())
        } else {
            None
        };

        // 3. 构造每条有效候选的 RuleSortKey 并排序
        let mut sort_keys: Vec<RuleSortKey> = compiled_map
            .values()
            .map(|c| {
                let mut mask = VariantMask::empty();
                if let Some(ref map) = variant_order_map {
                    let parts = split_top_level(&c.raw, ':');
                    for &raw_v in &parts[..parts.len().saturating_sub(1)] {
                        if let Some(&rank) = map.get(raw_v) {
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

    #[cfg(test)]
    pub(crate) fn set_variant_cache_limit_for_test(&mut self, limit: usize) {
        self.variant_cache.max_entries = limit;
    }
}

#[cfg(test)]
mod tests {
    use zenui_style::cascade::CapabilityMatrix;

    use super::*;
    use crate::candidate::parse_candidate;

    #[test]
    fn rejects_double_top_level_slash_on_nested_compounds_and_utilities() {
        let mut ds = DesignSystem::new();
        for bad in [
            "group-peer-checked/a/b:p-4",
            "group-group-checked/a/b:p-4",
            "peer-group-checked/a/b:p-4",
            "in-group-peer-checked/a/b:p-4",
            "group-has-peer-checked/a/b:p-4",
            "not-group-peer-checked/a/b:p-4",
            "has-group-peer-checked/a/b:p-4",
            "w-1/2/3",
            "bg-red-500/50/50",
        ] {
            assert!(
                parse_candidate(ds.variants(), bad).is_none(),
                "standalone parse_candidate must reject double top-level `/`: `{bad}`"
            );
            assert!(
                ds.compile_candidate(bad).is_none(),
                "compile_candidate must reject double top-level `/`: `{bad}`"
            );
            assert_eq!(ds.get_class_order(&[bad])[0].1, None);
        }
    }

    #[test]
    fn enforces_lowercase_data_type_hints_and_full_bracket_hint_stripping() {
        let mut ds = DesignSystem::new();
        for bad_paren in [
            "p-(LENGTH:--x)",
            "w-(LENGTH:--x)",
            "gap-(LENGTH:--x)",
            "rotate-(ANGLE:--x)",
            "duration-(TIME:--x)",
            "opacity-(NUMBER:--x)",
            "z-(INTEGER:--x)",
            "scale-(PERCENTAGE:--x)",
            "p-(length.a:--x)",
            "p-(123:--x)",
        ] {
            assert!(
                ds.compile_candidate(bad_paren).is_none(),
                "non-[a-z-]+ parenthesized data-type hint must be rejected: `{bad_paren}`"
            );
            assert!(
                ds.compile_checked(bad_paren, CapabilityMatrix::CURRENT)
                    .expect("non-candidate should return Ok(None)")
                    .is_none()
            );
        }
        assert!(
            ds.compile_checked("p-[LENGTH:10px]", CapabilityMatrix::CURRENT)
                .is_err()
        );
        for ok_bracket in [
            "ease-[easing-function:var(--x)]",
            "ease-[timing-function:var(--x)]",
            "grid-cols-[track-list:var(--x)]",
            "transition-[custom-ident:var(--x)]",
            "text-[size:var(--x)]",
            "border-[line-width:var(--x)]",
        ] {
            let compiled = ds
                .compile_checked(ok_bracket, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("valid bracket hint `{ok_bracket}` failed: {e:?}"))
                .unwrap_or_else(|| panic!("valid bracket hint `{ok_bracket}` must compile"));
            assert!(
                compiled.nodes.iter().any(|n| matches!(
                    n,
                    AstNode::Declaration { value: Some(v), .. } if v == "var(--x)"
                )),
                "bracket hint prefix must be stripped to `var(--x)` for `{ok_bracket}`: {:?}",
                compiled.nodes
            );
        }
        // `font-[family-name:var(--x)]` / `font-[generic-name:var(--x)]` 在 FULL_CASCADE 下可剥离，
        // 在 S01 CURRENT 下因 `font-family` 延后至 S02 返回 Deferred。
        for deferred_font in [
            "font-[family-name:var(--x)]",
            "font-[generic-name:var(--x)]",
        ] {
            let compiled = ds
                .compile_checked(deferred_font, CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .unwrap();
            assert!(compiled.nodes.iter().any(|n| matches!(
                n,
                AstNode::Declaration { property, value: Some(v), .. }
                    if property == "font-family" && v == "var(--x)"
            )));
            assert!(matches!(
                ds.compile_checked(deferred_font, CapabilityMatrix::CURRENT),
                Err(e) if matches!(e.status, zenui_style::cascade::CapabilityStatus::Deferred { step: "S02", .. })
            ));
        }
        // 未知小写提示（如 `p-[foo-bar:10px]`）在 FULL_CASCADE 下可剥离，在 CURRENT 下闭默认拒绝。
        assert!(
            ds.compile_checked("p-[foo-bar:10px]", CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .is_some()
        );
        assert!(
            ds.compile_checked("p-[foo-bar:10px]", CapabilityMatrix::CURRENT)
                .is_err()
        );
    }

    #[test]
    fn validates_compound_modifiers_and_blocks_injection_and_compounds_never() {
        let mut ds = DesignSystem::new();
        for parse_rejected in [
            "group-hover/[a{color:red;}]:p-4",
            "peer-checked/[a{color:red;}]:p-4",
            "@md/[a{color:red;}]:p-4",
            "group-*:p-4",
            "peer-*:p-4",
            "in-*:p-4",
            "has-*:p-4",
            "not-*:p-4",
            "group-**:p-4",
            "peer-**:p-4",
            "in-**:p-4",
            "in-group-*:p-4",
            "group-before:p-4",
            "not-before:p-4",
            "has-before:p-4",
            "not-starting:p-4",
            "group-[&::before]:p-4",
            "group-[::before]:p-4",
            "group-[.a::after]:p-4",
            "not-[&::before]:p-4",
            "not-[::before]:p-4",
            "has-[&::before]:p-4",
            "has-[::before]:p-4",
            "[>p]:p-4",
            "not-[>p]:p-4",
            "group-[>p]:p-4",
            "peer-[>p]:p-4",
            "nth-9007199254740993:p-4",
        ] {
            assert!(
                ds.compile_candidate(parse_rejected).is_none(),
                "Tailwind-invalid compound/modifier candidate must return None: `{parse_rejected}`"
            );
            assert_eq!(ds.get_class_order(&[parse_rejected])[0].1, None);
        }
        // Tailwind 4.3.5 允许 `in-[>p]` 编译（但在 S01 CURRENT 下因 `:where(>p)` 非法而被拒绝）。
        assert!(
            ds.compile_checked("in-[>p]:p-4", CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .is_some()
        );
        // JS `f64` 精确整数上界 `9007199254740992` 在 Tailwind 4.3.5 / FULL_CASCADE 下合法，
        // 而 S01 `AnPlusB` 使用 `i32` 存储，因此在 `CURRENT` 下仅接受 `<= i32::MAX`。
        assert!(
            ds.compile_checked("nth-9007199254740992:p-4", CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .is_some()
        );
        assert!(
            ds.compile_checked("nth-2147483647:p-4", CapabilityMatrix::CURRENT)
                .unwrap()
                .is_some()
        );
        for current_rejected in [
            "group-hover/[a::before]:p-4",
            "peer-checked/[a::before]:p-4",
            "group-hover/[a:visited]:p-4",
            "group-hover/[a_b]:p-4",
            "group-hover/a%b:p-4",
            "peer-checked/a%b:p-4",
            "group-hover/(--alpha):p-4",
            "@md/(--card):p-4",
            "in-[>p]:p-4",
            "[_@media(width>=1px)]:p-4",
            "not-[&_>_view]:p-4",
            "has-[.a_&]:p-4",
        ] {
            assert!(
                ds.compile_checked(current_rejected, CapabilityMatrix::CURRENT)
                    .is_err(),
                "unsafe or invalid compound/container modifier must fail CURRENT: `{current_rejected}`"
            );
        }
        for current_ok in [
            "group-hover/sidebar:p-4",
            "group-hover/123:p-4",
            "group-hover/foo-bar_1:p-4",
            "group-hover/[foo]:p-4",
            "peer-checked/nav:p-4",
            "not-has-[>view]:p-4",
        ] {
            assert!(
                ds.compile_checked(current_ok, CapabilityMatrix::CURRENT)
                    .unwrap_or_else(|e| panic!("valid modifier `{current_ok}` failed: {e:?}"))
                    .is_some()
            );
        }
        // 验证 `utility_capability` 对手动构造的 `group-*` 仍闭默认拒绝（防御纵深）。
        let mut manual = ds.compile_candidate("p-4").unwrap();
        manual.candidate.variants.push(Variant::Compound {
            root: "group".to_owned(),
            variant: Arc::new(Variant::Static {
                root: "*".to_owned(),
            }),
            modifier: None,
        });
        assert!(manual.check_capability(CapabilityMatrix::CURRENT).is_err());
    }

    #[test]
    fn normalizes_equivalent_arbitrary_variants_for_cascade_order_and_rejects_non_ascii_named_utilities()
     {
        let mut ds1 = DesignSystem::new();
        let ord1 = ds1.get_class_order(&["[.foo]:p-2", "[&:is(.foo)]:p-4"]);
        assert_eq!(ord1[0].1, Some(0));
        assert_eq!(ord1[1].1, Some(1));

        let mut ds2 = DesignSystem::new();
        let ord2 = ds2.get_class_order(&["[&:is(.foo)]:p-4", "[.foo]:p-2"]);
        assert_eq!(ord2[0].1, Some(0));
        assert_eq!(ord2[1].1, Some(1));

        let mut ds3 = DesignSystem::new();
        let ord3 = ds3.get_class_order(&["[:hover]:p-2", "[&:hover]:p-4", "[&:is(:hover)]:p-6"]);
        assert_eq!(ord3[0].1, Some(1));
        assert_eq!(ord3[1].1, Some(0));
        assert_eq!(ord3[2].1, Some(2));

        let mut themed = DesignSystem::with_theme_overrides(&[("--color-r\u{00e9}d", "red")]);
        assert!(themed.compile_candidate("bg-r\u{00e9}d").is_none());
        assert_eq!(themed.get_class_order(&["bg-r\u{00e9}d"])[0].1, None);
        assert!(themed.compile_candidate("content-[\"你好\"]").is_some());
    }

    #[test]
    fn enforces_fraction_aspect_parity_and_var_breakpoint_rejection() {
        let mut ds = DesignSystem::new();
        for (cand, expected_ratio) in [
            ("aspect-16/9", "16/9"),
            ("aspect-4/3", "4/3"),
            ("aspect-3/2", "3/2"),
        ] {
            let compiled = ds
                .compile_checked(cand, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("valid fraction aspect `{cand}` failed: {e:?}"))
                .unwrap_or_else(|| panic!("valid fraction aspect `{cand}` must compile"));
            assert!(compiled.nodes.iter().any(|n| matches!(
                n,
                AstNode::Declaration { property, value: Some(v), .. }
                    if property == "aspect-ratio" && v == expected_ratio
            )));
            assert!(ds.get_class_order(&[cand])[0].1.is_some());
        }
        // 前导零分数与 `var(...)` 断点/容器阈值均按 Tailwind 4.3.5 在解析/编译期返回 `None`。
        for parse_rejected in [
            "aspect-01/2",
            "aspect-1/02",
            "w-01/2",
            "w-1/02",
            "flex-01/2",
            "inset-01/2",
            "translate-x-01/2",
            "min-[var(--x)]:p-4",
            "max-[var(--x)]:p-4",
            "min-[calc(var(--x)_+_1px)]:p-4",
            "@[var(--x)]:p-4",
            "@min-[var(--x)]:p-4",
            "@max-[var(--x)]:p-4",
            "@[calc(var(--x)_+_1px)]:p-4",
        ] {
            assert!(
                ds.compile_candidate(parse_rejected).is_none(),
                "Tailwind-invalid fraction or var-threshold must return None: `{parse_rejected}`"
            );
            assert_eq!(ds.get_class_order(&[parse_rejected])[0].1, None);
        }
        // 规范非负整数 `0` 分母分数在 Tailwind 4.3.5 / FULL_CASCADE 下可编译，但在 CURRENT 下被闭默认拒绝。
        for zero_den in [
            "w-0/0",
            "w-1/0",
            "flex-0/0",
            "inset-0/0",
            "translate-x-0/0",
            "aspect-0/0",
            "aspect-1/0",
        ] {
            assert!(
                ds.compile_checked(zero_den, CapabilityMatrix::FULL_CASCADE)
                    .unwrap()
                    .is_some(),
                "zero-denominator canonical fraction must compile in FULL_CASCADE: `{zero_den}`"
            );
            assert!(
                ds.compile_checked(zero_den, CapabilityMatrix::CURRENT)
                    .is_err(),
                "zero-denominator fraction must fail CURRENT: `{zero_den}`"
            );
        }
    }

    #[test]
    fn preserves_has_variant_cache_identity_and_enforces_compound_not_and_in_rules() {
        let mut ds = DesignSystem::new();
        let ord = ds.get_class_order(&["has-[.foo]:p-2", "[&:is(.foo)]:p-4", "[.foo]:p-6"]);
        assert_eq!(ord[0].1, Some(0));
        assert_eq!(ord[1].1, Some(2));
        assert_eq!(ord[2].1, Some(1));

        let va = ds.parse_variant("has-group-[.foo]/a").cloned().unwrap();
        let vb = ds.parse_variant("has-group-[.foo]/b").cloned().unwrap();
        assert_eq!(ds.variants().compare(Some(&va), Some(&vb)), -1);
        assert_eq!(ds.variants().compare(Some(&vb), Some(&va)), 1);

        let ha = ds.parse_variant("has-group-hover/a").cloned().unwrap();
        let hb = ds.parse_variant("has-group-hover/b").cloned().unwrap();
        assert_eq!(ds.variants().compare(Some(&ha), Some(&hb)), -1);
        assert_eq!(ds.variants().compare(Some(&hb), Some(&ha)), 1);

        for parse_rejected in [
            "not-[@starting-style]:p-4",
            "not-[@layer_base]:p-4",
            "not-[@keyframes_foo]:p-4",
            "not-[@MEDIA(width>=1px)]:p-4",
            "group-not-hover:p-4",
            "peer-not-hover:p-4",
            "has-not-hover:p-4",
            "in-not-hover:p-4",
            "not-not-hover:p-4",
            "group-not-group-hover:p-4",
            "not-not-group-hover:p-4",
            "group-not-peer-hover:p-4",
            "has-not-group-hover:p-4",
            "in-not-group-hover:p-4",
            "[@media(width>=1px)&]:p-4",
            "[@media(width>=1px)_&]:p-4",
            "not-[@media(width>=1px),(height>=1px)]:p-4",
            "not-[@media_screen,_print]:p-4",
            "not-[@supports(display:flex),(color:red)]:p-4",
            "not-[@container(width>=1px),(height>=1px)]:p-4",
        ] {
            assert!(
                ds.compile_candidate(parse_rejected).is_none(),
                "Tailwind-invalid compound/@-variant must return None: `{parse_rejected}`"
            );
            assert_eq!(ds.get_class_order(&[parse_rejected])[0].1, None);
        }

        // `has-`/`not-`/`in-` 合法选择器列表与前导 `&` 均在 CURRENT 下放行。
        for ok_current in [
            "not-hover:p-4",
            "not-[@media(width>=1px)]:p-4",
            "not-[.a,.b]:p-4",
            "has-[.a,.b]:p-4",
            "in-[.a,.b]:p-4",
            "has-[&view]:p-4",
            "not-[&view]:p-4",
            "in-[&view]:p-4",
            "in-[&.a]:p-4",
        ] {
            assert!(
                ds.compile_checked(ok_current, CapabilityMatrix::CURRENT)
                    .unwrap_or_else(|e| panic!("valid variant `{ok_current}` failed: {e:?}"))
                    .is_some()
            );
        }

        // `has-`/`not-`/`in-` 中的尾随/中置 `&`（展开为无效 `view*`/`.a*`/`.a*.b`）与 `in-[&_>_view]` 必须在 CURRENT 下拒绝。
        for bad_current in [
            "has-[view&]:p-4",
            "not-[view&]:p-4",
            "in-[view&]:p-4",
            "has-[.a&]:p-4",
            "not-[.a&]:p-4",
            "in-[.a&]:p-4",
            "not-[.a&.b]:p-4",
            "in-[.a&.b]:p-4",
            "in-[&_>_view]:p-4",
            "not-[&:hover&]:p-4",
        ] {
            assert!(
                ds.compile_checked(bad_current, CapabilityMatrix::CURRENT)
                    .is_err(),
                "invalid `& -> *` compound variant must fail CURRENT: `{bad_current}`"
            );
        }
    }

    #[test]
    fn infers_font_shadow_and_bg_arbitrary_targets_like_tailwind_v4() {
        let mut ds = DesignSystem::new();
        for (cand, prop) in [
            ("font-(--x)", "font-weight"),
            ("font-[var(--x)]", "font-weight"),
            ("font-[calc(600)]", "font-weight"),
            ("font-[integer:700]", "font-weight"),
            ("font-(integer:--w)", "font-weight"),
        ] {
            let compiled = ds
                .compile_checked(cand, CapabilityMatrix::CURRENT)
                .unwrap_or_else(|e| panic!("valid font-weight `{cand}` failed: {e:?}"))
                .unwrap_or_else(|| panic!("valid font-weight `{cand}` must compile"));
            assert!(
                compiled.nodes.iter().any(
                    |n| matches!(n, AstNode::Declaration { property, .. } if property == prop)
                ),
                "`{cand}` must emit `{prop}`: {:?}",
                compiled.nodes
            );
        }

        for (cand, expected_prop, expected_val) in [
            ("shadow-(--x)", "--tw-shadow", "var(--x)"),
            ("shadow-[var(--x)]", "--tw-shadow", "var(--x)"),
            ("inset-shadow-(--x)", "--tw-inset-shadow", "inset var(--x)"),
            (
                "inset-shadow-[var(--x)]",
                "--tw-inset-shadow",
                "inset var(--x)",
            ),
            ("text-shadow-(--x)", "text-shadow", "var(--x)"),
            ("text-shadow-[var(--x)]", "text-shadow", "var(--x)"),
            (
                "drop-shadow-[var(--x)]",
                "--tw-drop-shadow-size",
                "drop-shadow(var(--x))",
            ),
            ("bg-[length:100px]", "background-size", "100px"),
            ("bg-[size:100px]", "background-size", "100px"),
            ("bg-[bg-size:100px]", "background-size", "100px"),
            ("bg-[cover]", "background-size", "cover"),
            ("bg-[auto_10px]", "background-size", "auto 10px"),
            ("bg-[position:center]", "background-position", "center"),
            ("bg-[percentage:50%]", "background-position", "50%"),
            ("bg-[10px]", "background-position", "10px"),
            ("bg-[center]", "background-position", "center"),
            ("bg-[50%_50%]", "background-position", "50% 50%"),
        ] {
            let compiled = ds
                .compile_checked(cand, CapabilityMatrix::FULL_CASCADE)
                .unwrap()
                .unwrap_or_else(|| panic!("`{cand}` must compile in FULL_CASCADE"));
            assert!(
                compiled.nodes.iter().any(|n| matches!(
                    n,
                    AstNode::Declaration { property, value: Some(v), .. }
                        if property == expected_prop && v == expected_val
                )),
                "`{cand}` must emit `{expected_prop}: {expected_val}`, got {:?}",
                compiled.nodes
            );
        }
    }
}
