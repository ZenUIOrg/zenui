//! Tailwind CSS 4.3.5 工具类到 CSS AST 节点的展开。
//!
//! 给定主题表（默认来自 `tables::theme` 或自定义主题）与解析后的 [`UtilityCandidate`]，
//! 按 Tailwind 4.3.5 语义产出 [`AstNode`] 声明列表（包含 `--tw-sort`、`AtRoot` 与
//! 嵌套规则），确保 `property-sort` 排序键、声明计数与实际 CSS 声明一致。

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use crate::candidate::{
    CandidateModifier, CandidateValue, UtilityCandidate, parse_candidate_value,
};
mod effects;
pub(crate) mod infer;
mod layout;
mod legacy_theme;
#[cfg(test)]
mod parity_tests;
mod static_utils;
mod theme_fn;
#[cfg(test)]
mod theme_fn_tests;
mod visual;

pub(crate) use self::theme_fn::expand_theme_functions_in_at_rule;

use crate::order::{
    AstNode, BreakpointDirection, PropertySort, compute_property_sort, total_cmp_breakpoints,
};

use self::effects::compile_effects_and_misc;
use self::layout::{compile_layout_and_sizing, compile_spacing_utility};
use self::static_utils::compile_static_utility;
use self::visual::{compile_borders_and_rings, compile_color_and_typography};

/// 主题变量查找视图（供工具编译按命名空间解析 `--spacing`、`--color-*`、`--text-*` 等）。
///
/// 区分 `@theme default inline reference` 内联默认项与显式覆写项：内联项直接展开字面值
/// （如默认 `blur` → `blur(8px)`、`rounded` → `0.25rem`），显式覆写项则引用 `var(--...)`。
#[derive(Clone, Debug)]
pub(crate) struct ThemeLookup {
    vars: HashMap<String, String>,
    inline_vars: HashSet<String>,
    default_vars: HashSet<String>,
}

impl ThemeLookup {
    pub(crate) fn from_default_theme() -> Self {
        let mut vars = HashMap::new();
        let mut inline_vars = HashSet::new();
        let mut default_vars = HashSet::new();
        for var in crate::tables::theme::variables() {
            vars.insert(var.name.to_owned(), var.value.to_owned());
            if var.block.contains("inline") {
                inline_vars.insert(var.name.to_owned());
            }
            if var.block.contains("default") {
                default_vars.insert(var.name.to_owned());
            }
        }
        Self {
            vars,
            inline_vars,
            default_vars,
        }
    }

    pub(crate) fn from_default_with_overrides(overrides: &[(&str, &str)]) -> Self {
        let mut lookup = Self::from_default_theme();
        for &(k, v) in overrides {
            lookup.vars.insert(k.to_owned(), v.to_owned());
            lookup.inline_vars.remove(k);
            lookup.default_vars.remove(k);
        }
        lookup
    }

    pub(crate) fn from_pairs(pairs: &[(&str, &str)]) -> Self {
        let mut vars = HashMap::new();
        for &(k, v) in pairs {
            vars.insert(k.to_owned(), v.to_owned());
        }
        Self {
            vars,
            inline_vars: HashSet::new(),
            default_vars: HashSet::new(),
        }
    }

    pub(crate) fn get_var(&self, name: &str) -> Option<&str> {
        self.vars.get(name).map(String::as_str)
    }

    pub(crate) fn is_default(&self, name: &str) -> bool {
        self.default_vars.contains(name)
    }

    /// 按 Tailwind 4.3.5 `theme.resolve` 语义解析主题变量：
    /// 内联引用项（`@theme default inline reference`）返回字面值，常规/覆写项返回经 CSSOM 转义的
    /// `var(<escaped-name>)`，缺失返回 `None`。
    pub(crate) fn resolve_var(&self, name: &str) -> Option<String> {
        let raw = self.vars.get(name)?;
        if self.inline_vars.contains(name) {
            Some(raw.clone())
        } else {
            let escaped = zenui_css::at_rule::escape_css_ident(name);
            Some(format!("var({escaped})"))
        }
    }

    /// 对应 Tailwind 4.3.5 `Theme` 子命名空间排除表，防止 `--inset-shadow-*`、`--font-weight-*`、
    /// `--text-shadow-*` 等独立命名空间被更短前缀错误吞并。
    fn is_excluded_sub_namespace(key: &str, ns: &str) -> bool {
        let excluded: &[&str] = match ns {
            "--font" => &["--font-weight", "--font-size"],
            "--inset" => &["--inset-shadow", "--inset-ring"],
            "--text" => &[
                "--text-color",
                "--text-decoration-color",
                "--text-decoration-thickness",
                "--text-indent",
                "--text-shadow",
                "--text-underline-offset",
            ],
            "--grid-column" => &["--grid-column-start", "--grid-column-end"],
            "--grid-row" => &["--grid-row-start", "--grid-row-end"],
            _ => return false,
        };
        excluded.iter().any(|&ex| {
            key == ex
                || (key.len() > ex.len() && key.starts_with(ex) && key.as_bytes()[ex.len()] == b'-')
        })
    }

    fn find_exact_prefix_key(&self, prefix: &str, suffix: &str) -> Option<String> {
        let direct = format!("{prefix}-{suffix}");
        (self.vars.contains_key(&direct) && !Self::is_excluded_sub_namespace(&direct, prefix))
            .then_some(direct)
    }

    fn find_resolve_key(&self, prefix: &str, suffix: &str) -> Option<String> {
        if let Some(direct) = self.find_exact_prefix_key(prefix, suffix) {
            return Some(direct);
        }
        if suffix.contains('.') {
            let norm = format!("{prefix}-{}", suffix.replace('.', "_"));
            if self.vars.contains_key(&norm) && !Self::is_excluded_sub_namespace(&norm, prefix) {
                return Some(norm);
            }
        }
        None
    }

    pub(crate) fn resolve_prefix_with_key(
        &self,
        prefix: &str,
        suffix: &str,
    ) -> Option<(String, String)> {
        let key = self.find_resolve_key(prefix, suffix)?;
        let val = self.resolve_var(&key)?;
        Some((key, val))
    }

    pub(crate) fn resolve_prefix(&self, prefix: &str, suffix: &str) -> Option<String> {
        let key = self.find_resolve_key(prefix, suffix)?;
        self.resolve_var(&key)
    }

    pub(crate) fn resolve_namespaces(&self, namespaces: &[&str], suffix: &str) -> Option<String> {
        namespaces
            .iter()
            .find_map(|&ns| self.resolve_prefix(ns, suffix))
    }

    /// 精确读取主题变量原始值（对应 Tailwind 4.3.5 `Theme.get`：不做 `.` → `_` 归一化）。
    pub(crate) fn get_prefix(&self, prefix: &str, suffix: &str) -> Option<&str> {
        let key = self.find_exact_prefix_key(prefix, suffix)?;
        self.vars.get(&key).map(String::as_str)
    }

    /// 精确检查主题变量是否存在（对应 Tailwind 4.3.5 `Theme.get`：不做 `.` → `_` 归一化）。
    pub(crate) fn has_prefix(&self, prefix: &str, suffix: &str) -> bool {
        self.find_exact_prefix_key(prefix, suffix).is_some()
    }

    pub(crate) fn has_subprop_prefix(&self, prefix: &str, key: &str) -> bool {
        let needle = format!("{prefix}-{key}--");
        self.vars.keys().any(|k| k.starts_with(&needle))
    }

    pub(crate) fn spacing_expr_in(
        &self,
        namespaces: &[&str],
        n: &str,
        negative: bool,
    ) -> Option<String> {
        if let Some(val) = self.resolve_namespaces(namespaces, n) {
            return Some(negate_css(&val, negative));
        }
        if self.vars.contains_key("--spacing") && is_valid_spacing_multiplier(n) {
            return Some(if n == "0" {
                "0px".to_owned()
            } else if negative {
                format!("calc(var(--spacing) * -{n})")
            } else if n == "1" {
                "var(--spacing)".to_owned()
            } else {
                format!("calc(var(--spacing) * {n})")
            });
        }
        None
    }

    pub(crate) fn color_expr_in(
        &self,
        namespaces: &[&str],
        name: &str,
        modifier: Option<&CandidateModifier>,
    ) -> Option<String> {
        let base = match name {
            "inherit" => "inherit".to_owned(),
            "current" => "currentColor".to_owned(),
            "transparent" => "transparent".to_owned(),
            _ => namespaces
                .iter()
                .find_map(|&ns| self.resolve_prefix(ns, name))?,
        };
        apply_color_modifier(self, &base, modifier)
    }

    pub(crate) fn resolve_color_value_in(
        &self,
        namespaces: &[&str],
        raw: &str,
        modifier: Option<&CandidateModifier>,
    ) -> Option<String> {
        match parse_candidate_value(raw)? {
            CandidateValue::Named(n) => self.color_expr_in(namespaces, &n, modifier),
            CandidateValue::Arbitrary { value, .. } => apply_color_modifier(self, &value, modifier),
        }
    }

    pub(crate) fn breakpoints(&self) -> HashMap<String, String> {
        let mut map = HashMap::new();
        for (k, v) in &self.vars {
            if let Some(name) = k.strip_prefix("--breakpoint-") {
                map.insert(name.to_owned(), v.clone());
            }
        }
        map
    }

    pub(crate) fn containers(&self) -> HashMap<String, String> {
        let mut map = HashMap::new();
        for (k, v) in &self.vars {
            if let Some(name) = k.strip_prefix("--container-") {
                map.insert(name.to_owned(), v.clone());
            }
        }
        map
    }
}

/// 透明度 `/modifier` 解析结果（区分短路不透明、合法百分比/变量与非法命名修饰符）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum OpacityModifier {
    /// `100` / `100%` / `1`，短路不包裹 `color-mix()`。
    Opaque,
    /// 合法透明度百分比或表达式。
    Percent(String),
    /// 非法命名修饰符或空任意修饰符，应拒绝该候选。
    Invalid,
}

/// 将 `/modifier` 规范化为 [`OpacityModifier`]；非数值且不在 `--opacity-*` 中的命名修饰符返回 `Invalid`。
pub(super) fn resolve_opacity_modifier(
    theme: &ThemeLookup,
    modifier: &CandidateModifier,
) -> OpacityModifier {
    let trimmed = modifier.value.trim_ascii();
    if trimmed.is_empty() {
        return OpacityModifier::Invalid;
    }
    if !modifier.arbitrary {
        if let Some(val) = theme.resolve_prefix("--opacity", trimmed) {
            return OpacityModifier::Percent(val);
        }
        if is_valid_spacing_multiplier(trimmed)
            && let Ok(num) = trimmed.parse::<f64>()
        {
            if num == 100.0 {
                return OpacityModifier::Opaque;
            }
            return OpacityModifier::Percent(format!("{trimmed}%"));
        }
        return OpacityModifier::Invalid;
    }
    resolve_arbitrary_opacity_modifier(trimmed)
}

/// 规范化任意透明度修饰符（供常规颜色工具与阴影透明度修饰符共享，不查询 `--opacity-*`）。
pub(super) fn resolve_arbitrary_opacity_modifier(trimmed: &str) -> OpacityModifier {
    if let Some(pct_str) = trimmed.strip_suffix('%') {
        let Ok(num) = pct_str.parse::<f64>() else {
            return OpacityModifier::Invalid;
        };
        if !num.is_finite() || num < 0.0 {
            return OpacityModifier::Invalid;
        }
        if num == 0.0 {
            return OpacityModifier::Percent("0%".to_owned());
        }
        if num == 100.0 {
            return OpacityModifier::Opaque;
        }
        return OpacityModifier::Percent(trimmed.to_owned());
    }
    if let Ok(num) = trimmed.parse::<f64>() {
        if !num.is_finite() || num < 0.0 {
            return OpacityModifier::Invalid;
        }
        if num == 0.0 {
            return OpacityModifier::Percent("0%".to_owned());
        }
        if num == 1.0 {
            return OpacityModifier::Opaque;
        }
        return match scale_decimal_to_percent(trimmed, num) {
            Some(pct) => OpacityModifier::Percent(pct),
            None => OpacityModifier::Invalid,
        };
    }
    if theme_fn::contains_theme_function(trimmed) {
        return OpacityModifier::Percent(trimmed.to_owned());
    }
    match zenui_css::value::parse_value(trimmed) {
        Ok(zenui_css::value::CssValue::Var { .. } | zenui_css::value::CssValue::Calc(_)) => {
            OpacityModifier::Percent(trimmed.to_owned())
        }
        _ => OpacityModifier::Invalid,
    }
}

pub(super) fn scale_decimal_to_percent(trimmed: &str, num: f64) -> Option<String> {
    if !trimmed.contains(['e', 'E']) {
        let unsigned = trimmed
            .strip_prefix('+')
            .or_else(|| trimmed.strip_prefix('-'))
            .unwrap_or(trimmed);
        let (int_part, frac_part) = unsigned.split_once('.').unwrap_or((unsigned, ""));
        let (raw_int, raw_frac) = if frac_part.len() >= 2 {
            (format!("{int_part}{}", &frac_part[..2]), &frac_part[2..])
        } else {
            (
                format!("{int_part}{frac_part}{}", "0".repeat(2 - frac_part.len())),
                "",
            )
        };
        let norm_int = raw_int.trim_start_matches('0');
        let norm_int = if norm_int.is_empty() { "0" } else { norm_int };
        let norm_frac = raw_frac.trim_end_matches('0');
        return Some(if norm_frac.is_empty() {
            format!("{norm_int}%")
        } else {
            format!("{norm_int}.{norm_frac}%")
        });
    }
    let pct = num * 100.0;
    pct.is_finite().then(|| format!("{pct}%"))
}

pub(super) fn apply_color_modifier(
    theme: &ThemeLookup,
    base: &str,
    modifier: Option<&CandidateModifier>,
) -> Option<String> {
    let Some(m) = modifier else {
        return Some(base.to_owned());
    };
    match resolve_opacity_modifier(theme, m) {
        OpacityModifier::Opaque => Some(base.to_owned()),
        OpacityModifier::Percent(pct) => {
            Some(format!("color-mix(in oklab, {base} {pct}, transparent)"))
        }
        OpacityModifier::Invalid => None,
    }
}

/// 判断规范非负整数（匹配 Tailwind 4.3.5 `isPositiveInteger`：`< 1e21`、无前导零且满足 JS `String(Number(s)) === s`）。
pub(super) fn is_positive_integer(s: &str) -> bool {
    crate::candidate::is_canonical_non_negative_int(s)
}

/// 判断规范正整数（匹配 Tailwind 4.3.5 `isStrictPositiveInteger`：`>= 1` 且无前导零）。
pub(super) fn is_strict_positive_integer(s: &str) -> bool {
    is_positive_integer(s) && s != "0"
}

/// 判断规范 `0.25` 倍数（匹配 Tailwind 4.3.5 `isValidSpacingMultiplier` / `isValidOpacityValue`）：
/// 接受非负整数或小数部分严格为 `.25` / `.5` / `.75` 且整体满足 IEEE-754 `f64` 最短十进制往返（`f % 0.25 == 0 && format!("{f}") == s`）。
pub(super) fn is_valid_spacing_multiplier(s: &str) -> bool {
    if is_positive_integer(s) {
        return true;
    }
    let Some((int_part, frac_part)) = s.split_once('.') else {
        return false;
    };
    if !is_positive_integer(int_part) || !matches!(frac_part, "25" | "5" | "75") {
        return false;
    }
    let Ok(f) = s.parse::<f64>() else {
        return false;
    };
    f.is_finite() && (0.0..1e21).contains(&f) && (f % 0.25) == 0.0 && format!("{f}") == s
}

fn is_fraction(s: &str) -> bool {
    let Some((num, den)) = s.split_once('/') else {
        return false;
    };
    is_positive_integer(num) && is_positive_integer(den)
}

pub(super) fn is_aspect_fraction(s: &str) -> bool {
    let Some((num, den)) = s.split_once('/') else {
        return false;
    };
    is_valid_spacing_multiplier(num) && is_valid_spacing_multiplier(den)
}

/// 仅当 `target` 匹配该功能前缀且在存在尾部任意值组（`-[...]` / `-(...)`）时精确对齐其唯一根前缀，
/// 才返回剥离前缀后的参数切片（对齐 Tailwind 4.3.5 `parseCandidate` 任意值单根切分语义）。
pub(super) fn strip_utility_prefix<'a>(target: &'a str, prefix: &str) -> Option<&'a str> {
    let arg = target.strip_prefix(prefix)?;
    if let Some(trailing) = crate::candidate::trailing_arbitrary_value_group(target)
        && trailing != arg
    {
        return None;
    }
    Some(arg)
}

pub(super) fn fraction_to_percent(s: &str, negative: bool) -> Option<String> {
    if !is_fraction(s) {
        return None;
    }
    if negative {
        Some(format!("calc({s} * -100%)"))
    } else {
        Some(format!("calc({s} * 100%)"))
    }
}

pub(super) fn negate_css(val: &str, negative: bool) -> String {
    if negative {
        format!("calc({val} * -1)")
    } else {
        val.to_owned()
    }
}

fn mark_important(nodes: &mut [AstNode], important: bool) {
    if !important {
        return;
    }
    for node in nodes {
        match node {
            AstNode::Declaration { important: imp, .. } => *imp = true,
            AstNode::Rule { nodes, .. } => mark_important(nodes, important),
            AstNode::AtRule { name, nodes, .. } => {
                if !name.eq_ignore_ascii_case("@property")
                    && !name.eq_ignore_ascii_case("@keyframes")
                {
                    mark_important(nodes, important);
                }
            }
            AstNode::AtRoot { nodes } => mark_important(nodes, important),
        }
    }
}

/// 工具主体编译产物：分离完整输出 AST 与用于 `property-sort` 的单次发射代表 AST。
///
/// Tailwind 4.3.5 对静态+功能双轨命中的工具（如 `p-px`、`size-auto`、`space-x-px`、
/// `translate-px`、`leading-px`）合并声明列表时，排序键仍按单次发射计数；拆分 `sort_nodes`
/// 可同时保持声明完全展开与 `get_class_order` 精确对齐。
#[derive(Clone, Debug)]
pub(crate) struct CompiledUtility {
    pub(crate) nodes: Vec<AstNode>,
    pub(crate) sort_nodes: Option<Vec<AstNode>>,
}

impl CompiledUtility {
    pub(super) fn single(nodes: Vec<AstNode>) -> Self {
        Self {
            nodes,
            sort_nodes: None,
        }
    }
}

pub(super) fn single_prop_compiled(prop: &str, vals: Vec<String>) -> Option<CompiledUtility> {
    if vals.is_empty() {
        return None;
    }
    let sort_nodes = (vals.len() > 1).then(|| vec![AstNode::decl(prop, vals[0].clone())]);
    let nodes = vals.into_iter().map(|v| AstNode::decl(prop, v)).collect();
    Some(CompiledUtility { nodes, sort_nodes })
}

/// 把工具主体编译成 Tailwind 4.3.5 风格的 [`CompiledUtility`]；未识别的工具返回 `None`。
pub(crate) fn compile_utility(
    theme: &ThemeLookup,
    custom: &HashMap<String, Vec<AstNode>>,
    utility: &UtilityCandidate,
    important: bool,
) -> Option<CompiledUtility> {
    let mut compiled = match utility {
        UtilityCandidate::ArbitraryProperty {
            property,
            value,
            modifier,
        } => {
            let final_val = apply_color_modifier(theme, value, modifier.as_ref())?;
            CompiledUtility::single(vec![AstNode::decl(property.as_str(), final_val)])
        }
        UtilityCandidate::Utility {
            negative,
            full,
            stem,
            modifier,
        } => {
            if !negative
                && modifier.is_none()
                && let Some(probe) = custom.get(full.as_str())
            {
                CompiledUtility::single(probe.clone())
            } else {
                compile_named_utility(theme, *negative, full, stem, modifier.as_ref())?
            }
        }
    };
    theme_fn::expand_theme_functions_in_ast(theme, &mut compiled.nodes)?;
    mark_important(&mut compiled.nodes, important);
    Some(compiled)
}

fn compile_container_component(theme: &ThemeLookup) -> Vec<AstNode> {
    let mut bps: Vec<(String, String)> = theme.breakpoints().into_iter().collect();
    bps.sort_by(|(na, va), (nb, vb)| {
        total_cmp_breakpoints(va, vb, BreakpointDirection::Asc).then_with(|| na.cmp(nb))
    });
    let mut nodes = Vec::with_capacity(2 + bps.len());
    nodes.push(AstNode::decl("--tw-sort", "--tw-container-component"));
    nodes.push(AstNode::decl("width", "100%"));
    for (_, val) in bps {
        nodes.push(AstNode::at_rule(
            "@media",
            format!("(width >= {val})"),
            vec![AstNode::decl("max-width", val)],
        ));
    }
    nodes
}

fn compare_property_sort(a: &PropertySort, b: &PropertySort) -> Ordering {
    let mut offset = 0usize;
    while offset < a.order.len() && offset < b.order.len() && a.order[offset] == b.order[offset] {
        offset += 1;
    }
    match (a.order.get(offset), b.order.get(offset)) {
        (Some(ap), Some(bp)) if ap != bp => return ap.cmp(bp),
        (Some(_), None) => return Ordering::Less,
        (None, Some(_)) => return Ordering::Greater,
        _ => {}
    }
    b.count.cmp(&a.count)
}

fn dedupe_identical_decls_keep_last(nodes: &mut Vec<AstNode>) {
    let mut keep = vec![true; nodes.len()];
    for i in 0..nodes.len() {
        if let AstNode::Declaration {
            property,
            value,
            important,
        } = &nodes[i]
            && nodes[i + 1..].iter().any(|later| {
                matches!(
                    later,
                    AstNode::Declaration {
                        property: p2,
                        value: v2,
                        important: imp2,
                    } if p2 == property && v2 == value && imp2 == important
                )
            })
        {
            keep[i] = false;
        }
    }
    let mut idx = 0usize;
    nodes.retain(|_| {
        let ok = keep[idx];
        idx += 1;
        ok
    });
}

/// 合并同一候选命中的多路工具发射（静态+功能、子前缀+父前缀）：
/// 严格按 Tailwind 4.3.5 `PropertySort` 稳定排序，以最早排序的发射作为 `sort_nodes`
/// 供 `get_class_order` 使用，并合并声明与同选择器嵌套规则、去重被后文完全覆盖的相同声明。
fn merge_compiled_utilities(mut items: Vec<CompiledUtility>) -> Option<CompiledUtility> {
    if items.is_empty() {
        return None;
    }
    if items.len() == 1 {
        return items.pop();
    }
    let mut keyed: Vec<(PropertySort, CompiledUtility)> = items
        .into_iter()
        .map(|item| {
            let sort = compute_property_sort(item.sort_nodes.as_deref().unwrap_or(&item.nodes));
            (sort, item)
        })
        .collect();
    keyed.sort_by(|(a, _), (b, _)| compare_property_sort(a, b));
    let earliest_sort_nodes = keyed[0]
        .1
        .sort_nodes
        .clone()
        .unwrap_or_else(|| keyed[0].1.nodes.clone());
    let mut has_empty_at_root = false;
    let mut merged: Vec<AstNode> = Vec::new();
    for (_, item) in keyed {
        for node in item.nodes {
            match node {
                AstNode::AtRoot { ref nodes } if nodes.is_empty() => {
                    has_empty_at_root = true;
                }
                AstNode::Rule { selector, nodes } => {
                    if let Some(AstNode::Rule {
                        nodes: existing, ..
                    }) = merged
                        .iter_mut()
                        .find(|n| matches!(n, AstNode::Rule { selector: s, .. } if *s == selector))
                    {
                        for child in nodes {
                            if matches!(
                                &child,
                                AstNode::Declaration { property, .. } if property == "--tw-sort"
                            ) {
                                continue;
                            }
                            existing.push(child);
                        }
                        dedupe_identical_decls_keep_last(existing);
                    } else {
                        merged.push(AstNode::Rule { selector, nodes });
                    }
                }
                other => merged.push(other),
            }
        }
    }
    dedupe_identical_decls_keep_last(&mut merged);
    if has_empty_at_root {
        merged.insert(0, AstNode::at_root(vec![]));
    }
    Some(CompiledUtility {
        nodes: merged,
        sort_nodes: Some(earliest_sort_nodes),
    })
}

fn compile_named_utility(
    theme: &ThemeLookup,
    negative: bool,
    full: &str,
    stem: &str,
    modifier: Option<&CandidateModifier>,
) -> Option<CompiledUtility> {
    let mut emissions = Vec::new();
    if !negative && modifier.is_none() {
        if full == "container" {
            emissions.push(CompiledUtility::single(compile_container_component(theme)));
        }
        if let Some(nodes) = compile_static_utility(full) {
            emissions.push(CompiledUtility::single(nodes));
        }
    }
    // 1. 间距与内/外边距（p/m/gap/space/scroll-m/scroll-p）
    compile_spacing_utility(theme, negative, full, stem, modifier, &mut emissions);
    // 2. 尺寸、定位、z-index、order、aspect、flex/grid、list/cursor
    compile_layout_and_sizing(theme, negative, full, stem, modifier, &mut emissions);
    // 3. 边框、圆角、divide、outline、ring
    compile_borders_and_rings(theme, negative, full, stem, modifier, &mut emissions);
    // 4. 背景、渐变、文字颜色与排版
    compile_color_and_typography(theme, negative, full, stem, modifier, &mut emissions);
    // 5. 阴影、滤镜、混合、变换、过渡、动画与杂项
    compile_effects_and_misc(theme, negative, full, stem, modifier, &mut emissions);

    merge_compiled_utilities(emissions)
}

/// 对应 Tailwind 4.3.5 `i.static(...)` + `l(stem, namespaces, ...)` 双轨展开：
/// 若同时命中静态关键字（如 `px`/`auto`/`full`）与主题命名空间覆写，先产出静态声明再追加功能声明。
pub(super) fn resolve_spacing_values_in(
    theme: &ThemeLookup,
    arg: &str,
    namespaces: &[&str],
    negative: bool,
    supports_fractions: bool,
    static_val: Option<String>,
) -> Vec<String> {
    let mut vals = Vec::with_capacity(2);
    if let Some(s) = static_val {
        vals.push(s);
    }
    let is_arbitrary_syntax = arg.starts_with('[') || arg.starts_with('(');
    let func_val =
        if !is_arbitrary_syntax && let Some(val) = theme.resolve_namespaces(namespaces, arg) {
            Some(negate_css(&val, negative))
        } else if supports_fractions && let Some(pct) = fraction_to_percent(arg, negative) {
            Some(pct)
        } else {
            match parse_candidate_value(arg) {
                Some(CandidateValue::Named(n)) => theme.spacing_expr_in(namespaces, &n, negative),
                Some(CandidateValue::Arbitrary { value, .. }) => Some(negate_css(&value, negative)),
                None => None,
            }
        };
    if let Some(f) = func_val {
        vals.push(f);
    }
    vals
}
