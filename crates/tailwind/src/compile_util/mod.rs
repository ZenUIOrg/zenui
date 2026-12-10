//! Tailwind CSS 4.3.5 工具类到 CSS AST 节点的展开。
//!
//! 给定主题表（默认来自 `tables::theme` 或自定义主题）与解析后的 [`UtilityCandidate`]，
//! 按 Tailwind 4.3.5 语义产出 [`AstNode`] 声明列表（包含 `--tw-sort`、`AtRoot` 与
//! 嵌套规则），确保 `property-sort` 排序键、声明计数与实际 CSS 声明一致。

use std::collections::{HashMap, HashSet};

use crate::candidate::{
    CandidateModifier, CandidateValue, UtilityCandidate, parse_candidate_value,
};
mod effects;
pub(crate) mod infer;
mod legacy_theme;
#[cfg(test)]
mod parity_tests;
mod static_utils;
mod theme_fn;
#[cfg(test)]
mod theme_fn_tests;
mod visual;

pub(crate) use self::theme_fn::expand_theme_functions_in_at_rule;

use crate::order::{AstNode, BreakpointDirection, total_cmp_breakpoints};

use self::effects::compile_effects_and_misc;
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

fn compile_named_utility(
    theme: &ThemeLookup,
    negative: bool,
    full: &str,
    stem: &str,
    modifier: Option<&CandidateModifier>,
) -> Option<CompiledUtility> {
    if !negative && modifier.is_none() {
        if full == "container" {
            return Some(CompiledUtility::single(compile_container_component(theme)));
        }
        if let Some(nodes) = compile_static_utility(full) {
            return Some(CompiledUtility::single(nodes));
        }
    }

    // 1. 间距与内/外边距（p/m/gap/space/scroll-m/scroll-p）
    if let Some(compiled) = compile_spacing_utility(theme, negative, full, stem, modifier) {
        return Some(compiled);
    }

    // 2. 尺寸、定位、z-index、order、aspect、flex/grid
    if let Some(compiled) = compile_layout_and_sizing(theme, negative, full, stem, modifier) {
        return Some(compiled);
    }

    // 3. 边框、圆角、divide、outline、ring
    if let Some(nodes) = compile_borders_and_rings(theme, negative, full, stem, modifier) {
        return Some(CompiledUtility::single(nodes));
    }

    // 4. 背景、渐变、文字颜色与排版
    if let Some(compiled) = compile_color_and_typography(theme, negative, full, stem, modifier) {
        return Some(compiled);
    }

    // 5. 阴影、滤镜、混合、变换、过渡、动画与杂项
    compile_effects_and_misc(theme, negative, full, stem, modifier)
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

fn compile_space_axis(
    vals: Vec<String>,
    sort_key: &str,
    reverse_var: &str,
    start_prop: &str,
    end_prop: &str,
) -> Option<CompiledUtility> {
    if vals.is_empty() {
        return None;
    }
    let build_pair = |val: &str| {
        let zero = is_zero_space_value(val);
        let start_val = if zero {
            "0".to_owned()
        } else {
            format!("calc({val} * var({reverse_var}))")
        };
        let end_val = if zero {
            "0".to_owned()
        } else {
            format!("calc({val} * calc(1 - var({reverse_var})))")
        };
        (start_val, end_val)
    };
    let sort_nodes = (vals.len() > 1).then(|| {
        let (start_val, end_val) = build_pair(&vals[0]);
        vec![
            AstNode::at_root(vec![]),
            AstNode::rule(
                ":where(& > :not(:last-child))",
                vec![
                    AstNode::decl("--tw-sort", sort_key),
                    AstNode::decl(reverse_var, "0"),
                    AstNode::decl(start_prop, start_val),
                    AstNode::decl(end_prop, end_val),
                ],
            ),
        ]
    });
    let mut inner = Vec::with_capacity(2 + vals.len() * 2);
    inner.push(AstNode::decl("--tw-sort", sort_key));
    inner.push(AstNode::decl(reverse_var, "0"));
    for val in &vals {
        let (start_val, end_val) = build_pair(val);
        inner.push(AstNode::decl(start_prop, start_val));
        inner.push(AstNode::decl(end_prop, end_val));
    }
    Some(CompiledUtility {
        nodes: vec![
            AstNode::at_root(vec![]),
            AstNode::rule(":where(& > :not(:last-child))", inner),
        ],
        sort_nodes,
    })
}

fn compile_spacing_utility(
    theme: &ThemeLookup,
    negative: bool,
    full: &str,
    _stem: &str,
    modifier: Option<&CandidateModifier>,
) -> Option<CompiledUtility> {
    if modifier.is_some() {
        return None;
    }

    // Padding (non-negative)
    const PADDING_PREFIXES: &[(&str, &str)] = &[
        ("px-", "padding-inline"),
        ("py-", "padding-block"),
        ("ps-", "padding-inline-start"),
        ("pe-", "padding-inline-end"),
        ("pbs-", "padding-block-start"),
        ("pbe-", "padding-block-end"),
        ("pt-", "padding-top"),
        ("pr-", "padding-right"),
        ("pb-", "padding-bottom"),
        ("pl-", "padding-left"),
        ("p-", "padding"),
    ];
    if !negative {
        for &(prefix, prop) in PADDING_PREFIXES {
            if let Some(arg) = full.strip_prefix(prefix) {
                let static_val = (arg == "px").then(|| "1px".to_owned());
                let vals = resolve_spacing_values_in(
                    theme,
                    arg,
                    &["--padding", "--spacing"],
                    false,
                    false,
                    static_val,
                );
                return single_prop_compiled(prop, vals);
            }
        }
    }

    // Margin (allows negative & auto)
    const MARGIN_PREFIXES: &[(&str, &str)] = &[
        ("mx-", "margin-inline"),
        ("my-", "margin-block"),
        ("ms-", "margin-inline-start"),
        ("me-", "margin-inline-end"),
        ("mbs-", "margin-block-start"),
        ("mbe-", "margin-block-end"),
        ("mt-", "margin-top"),
        ("mr-", "margin-right"),
        ("mb-", "margin-bottom"),
        ("ml-", "margin-left"),
        ("m-", "margin"),
    ];
    for &(prefix, prop) in MARGIN_PREFIXES {
        if let Some(arg) = full.strip_prefix(prefix) {
            let static_val = match arg {
                "auto" if !negative => Some("auto".to_owned()),
                "px" => Some(if negative { "-1px" } else { "1px" }.to_owned()),
                _ => None,
            };
            let vals = resolve_spacing_values_in(
                theme,
                arg,
                &["--margin", "--spacing"],
                negative,
                false,
                static_val,
            );
            return single_prop_compiled(prop, vals);
        }
    }

    // Gap
    if !negative {
        for &(prefix, prop) in &[
            ("gap-x-", "column-gap"),
            ("gap-y-", "row-gap"),
            ("gap-", "gap"),
        ] {
            if let Some(arg) = full.strip_prefix(prefix) {
                let static_val = (arg == "px").then(|| "1px".to_owned());
                let vals = resolve_spacing_values_in(
                    theme,
                    arg,
                    &["--gap", "--spacing"],
                    false,
                    false,
                    static_val,
                );
                return single_prop_compiled(prop, vals);
            }
        }
    }

    // space-x / space-y (`--tw-sort: row-gap` / `column-gap`, 0 值按 Tailwind 4.3.5 展开为字面 `0`)
    if !negative && full == "space-x-reverse" {
        return Some(CompiledUtility::single(vec![
            AstNode::at_root(vec![]),
            AstNode::rule(
                ":where(& > :not(:last-child))",
                vec![
                    AstNode::decl("--tw-sort", "row-gap"),
                    AstNode::decl("--tw-space-x-reverse", "1"),
                ],
            ),
        ]));
    }
    if !negative && full == "space-y-reverse" {
        return Some(CompiledUtility::single(vec![
            AstNode::at_root(vec![]),
            AstNode::rule(
                ":where(& > :not(:last-child))",
                vec![
                    AstNode::decl("--tw-sort", "column-gap"),
                    AstNode::decl("--tw-space-y-reverse", "1"),
                ],
            ),
        ]));
    }
    if let Some(arg) = full.strip_prefix("space-x-") {
        let static_val = (arg == "px").then(|| if negative { "-1px" } else { "1px" }.to_owned());
        let vals = resolve_spacing_values_in(
            theme,
            arg,
            &["--space", "--spacing"],
            negative,
            false,
            static_val,
        );
        return compile_space_axis(
            vals,
            "row-gap",
            "--tw-space-x-reverse",
            "margin-inline-start",
            "margin-inline-end",
        );
    }
    if let Some(arg) = full.strip_prefix("space-y-") {
        let static_val = (arg == "px").then(|| if negative { "-1px" } else { "1px" }.to_owned());
        let vals = resolve_spacing_values_in(
            theme,
            arg,
            &["--space", "--spacing"],
            negative,
            false,
            static_val,
        );
        return compile_space_axis(
            vals,
            "column-gap",
            "--tw-space-y-reverse",
            "margin-block-start",
            "margin-block-end",
        );
    }

    // scroll-margin (allows negative)
    const SCROLL_MARGIN_PREFIXES: &[(&str, &str)] = &[
        ("scroll-mbs-", "scroll-margin-block-start"),
        ("scroll-mbe-", "scroll-margin-block-end"),
        ("scroll-mx-", "scroll-margin-inline"),
        ("scroll-my-", "scroll-margin-block"),
        ("scroll-ms-", "scroll-margin-inline-start"),
        ("scroll-me-", "scroll-margin-inline-end"),
        ("scroll-mt-", "scroll-margin-top"),
        ("scroll-mr-", "scroll-margin-right"),
        ("scroll-mb-", "scroll-margin-bottom"),
        ("scroll-ml-", "scroll-margin-left"),
        ("scroll-m-", "scroll-margin"),
    ];
    for &(prefix, prop) in SCROLL_MARGIN_PREFIXES {
        if let Some(arg) = full.strip_prefix(prefix) {
            let static_val =
                (arg == "px").then(|| if negative { "-1px" } else { "1px" }.to_owned());
            let vals = resolve_spacing_values_in(
                theme,
                arg,
                &["--scroll-margin", "--spacing"],
                negative,
                false,
                static_val,
            );
            return single_prop_compiled(prop, vals);
        }
    }

    // scroll-padding (non-negative only, matching Tailwind 4.3.5 `utilities.ts`)
    const SCROLL_PADDING_PREFIXES: &[(&str, &str)] = &[
        ("scroll-pbs-", "scroll-padding-block-start"),
        ("scroll-pbe-", "scroll-padding-block-end"),
        ("scroll-px-", "scroll-padding-inline"),
        ("scroll-py-", "scroll-padding-block"),
        ("scroll-ps-", "scroll-padding-inline-start"),
        ("scroll-pe-", "scroll-padding-inline-end"),
        ("scroll-pt-", "scroll-padding-top"),
        ("scroll-pr-", "scroll-padding-right"),
        ("scroll-pb-", "scroll-padding-bottom"),
        ("scroll-pl-", "scroll-padding-left"),
        ("scroll-p-", "scroll-padding"),
    ];
    if !negative {
        for &(prefix, prop) in SCROLL_PADDING_PREFIXES {
            if let Some(arg) = full.strip_prefix(prefix) {
                let static_val = (arg == "px").then(|| "1px".to_owned());
                let vals = resolve_spacing_values_in(
                    theme,
                    arg,
                    &["--scroll-padding", "--spacing"],
                    false,
                    false,
                    static_val,
                );
                return single_prop_compiled(prop, vals);
            }
        }
    }

    None
}

/// 对应 Tailwind 4.3.5 `space-x` / `space-y` 零折叠规则：
/// 在主题函数展开前直接检查已解析的值本身（仅 `--spacing(0)`、`--spacing(-0)`、无单位 `0` 或零 `<length>` 折叠为 `0`，
/// 不折叠 `0%` 或 `-space-x-[0px]` 产出的 `calc(0px * -1)`）。
fn is_zero_space_value(val: &str) -> bool {
    if val == "--spacing(0)" || val == "--spacing(-0)" {
        return true;
    }
    match theme_fn::parse_tailwind_dimension(val) {
        Some((num, None)) => num == 0.0,
        Some((num, Some(_))) => num == 0.0 && infer::is_length(val),
        None => false,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SizingAxis {
    Width,
    Height,
    Size,
    Basis,
}

fn static_sizing_keyword(
    arg: &str,
    axis: SizingAxis,
    allow_auto: bool,
    allow_none: bool,
) -> Option<&'static str> {
    match arg {
        "px" => Some("1px"),
        "full" => Some("100%"),
        "auto" if allow_auto => Some("auto"),
        _ if axis == SizingAxis::Basis => None,
        "svw" => Some("100svw"),
        "lvw" => Some("100lvw"),
        "dvw" => Some("100dvw"),
        "svh" => Some("100svh"),
        "lvh" => Some("100lvh"),
        "dvh" => Some("100dvh"),
        "min" => Some("min-content"),
        "max" => Some("max-content"),
        "fit" => Some("fit-content"),
        "lh" if axis == SizingAxis::Height => Some("1lh"),
        "screen" => match axis {
            SizingAxis::Width => Some("100vw"),
            SizingAxis::Height => Some("100vh"),
            SizingAxis::Size | SizingAxis::Basis => None,
        },
        "none" if allow_none => Some("none"),
        _ => None,
    }
}

fn resolve_sizing_values(
    theme: &ThemeLookup,
    arg: &str,
    namespaces: &[&str],
    axis: SizingAxis,
    allow_auto: bool,
    allow_none: bool,
) -> Vec<String> {
    let static_val = static_sizing_keyword(arg, axis, allow_auto, allow_none).map(str::to_owned);
    resolve_spacing_values_in(theme, arg, namespaces, false, true, static_val)
}

fn compile_layout_and_sizing(
    theme: &ThemeLookup,
    negative: bool,
    full: &str,
    stem: &str,
    modifier: Option<&CandidateModifier>,
) -> Option<CompiledUtility> {
    // Sizing (`w-`, `h-`, `min-w-`, `max-w-`, `min-h-`, `max-h-`, `basis-`, `size-`)
    if !negative {
        if let Some(arg) = full.strip_prefix("size-") {
            let vals = resolve_sizing_values(
                theme,
                arg,
                &["--size", "--spacing"],
                SizingAxis::Size,
                true,
                false,
            );
            if vals.is_empty() {
                return None;
            }
            let sort_nodes = (vals.len() > 1).then(|| {
                vec![
                    AstNode::decl("--tw-sort", "size"),
                    AstNode::decl("width", vals[0].clone()),
                    AstNode::decl("height", vals[0].clone()),
                ]
            });
            let mut nodes = Vec::with_capacity(1 + vals.len() * 2);
            nodes.push(AstNode::decl("--tw-sort", "size"));
            for val in vals {
                nodes.push(AstNode::decl("width", val.clone()));
                nodes.push(AstNode::decl("height", val));
            }
            return Some(CompiledUtility { nodes, sort_nodes });
        }
        for &(prefix, prop, namespaces, axis, allow_auto, allow_none) in &[
            (
                "min-w-",
                "min-width",
                &["--min-width", "--spacing", "--container"][..],
                SizingAxis::Width,
                true,
                false,
            ),
            (
                "max-w-",
                "max-width",
                &["--max-width", "--spacing", "--container"][..],
                SizingAxis::Width,
                false,
                true,
            ),
            (
                "min-h-",
                "min-height",
                &["--min-height", "--height", "--spacing"][..],
                SizingAxis::Height,
                true,
                false,
            ),
            (
                "max-h-",
                "max-height",
                &["--max-height", "--height", "--spacing"][..],
                SizingAxis::Height,
                false,
                true,
            ),
            (
                "w-",
                "width",
                &["--width", "--spacing", "--container"][..],
                SizingAxis::Width,
                true,
                false,
            ),
            (
                "h-",
                "height",
                &["--height", "--spacing"][..],
                SizingAxis::Height,
                true,
                false,
            ),
            (
                "basis-",
                "flex-basis",
                &["--flex-basis", "--spacing", "--container"][..],
                SizingAxis::Basis,
                true,
                false,
            ),
        ] {
            if let Some(arg) = full.strip_prefix(prefix) {
                let vals =
                    resolve_sizing_values(theme, arg, namespaces, axis, allow_auto, allow_none);
                return single_prop_compiled(prop, vals);
            }
        }
    }

    // Inset / Top / Right / Bottom / Left / Logical Inset (`inset-s`/`e`/`bs`/`be` 与兼容 `start`/`end`)
    const INSET_PREFIXES: &[(&str, &str)] = &[
        ("inset-bs-", "inset-block-start"),
        ("inset-be-", "inset-block-end"),
        ("inset-x-", "inset-inline"),
        ("inset-y-", "inset-block"),
        ("inset-s-", "inset-inline-start"),
        ("inset-e-", "inset-inline-end"),
        ("inset-", "inset"),
        ("start-", "inset-inline-start"),
        ("end-", "inset-inline-end"),
        ("top-", "top"),
        ("right-", "right"),
        ("bottom-", "bottom"),
        ("left-", "left"),
    ];
    for &(prefix, prop) in INSET_PREFIXES {
        if let Some(arg) = full.strip_prefix(prefix) {
            if matches!(arg, "0" | "1")
                && matches!(prefix, "start-" | "end-")
                && !theme.has_prefix("--inset", arg)
                && !theme.has_prefix("--spacing", arg)
                && theme.vars.contains_key("--spacing")
            {
                let val = if negative {
                    format!("calc(var(--spacing) * -{arg})")
                } else {
                    format!("calc(var(--spacing) * {arg})")
                };
                return Some(CompiledUtility::single(vec![AstNode::decl(prop, val)]));
            }
            let static_val = match arg {
                "auto" if !negative => Some("auto".to_owned()),
                "full" => Some(if negative { "-100%" } else { "100%" }.to_owned()),
                "px" => Some(if negative { "-1px" } else { "1px" }.to_owned()),
                _ => None,
            };
            let vals = resolve_spacing_values_in(
                theme,
                arg,
                &["--inset", "--spacing"],
                negative,
                true,
                static_val,
            );
            return single_prop_compiled(prop, vals);
        }
    }

    if !negative && modifier.is_none() {
        if full == "order-none" {
            let mut vals = vec!["0".to_owned()];
            if let Some(v) = theme.resolve_prefix("--order", "none") {
                vals.push(v);
            }
            return single_prop_compiled("order", vals);
        }
        if let Some(arg) = stem.strip_prefix("object-")
            && let Some(static_pos) = match arg {
                "left-top" => Some("left top"),
                "left-bottom" => Some("left bottom"),
                "right-top" => Some("right top"),
                "right-bottom" => Some("right bottom"),
                _ => None,
            }
        {
            let mut vals = vec![static_pos.to_owned()];
            if let Some(v) = theme.resolve_prefix("--object-position", arg) {
                vals.push(v);
            }
            return single_prop_compiled("object-position", vals);
        }
    }

    compile_layout_single(theme, negative, full, stem, modifier).map(CompiledUtility::single)
}

fn compile_layout_single(
    theme: &ThemeLookup,
    negative: bool,
    full: &str,
    stem: &str,
    modifier: Option<&CandidateModifier>,
) -> Option<Vec<AstNode>> {
    // Container queries (`@container`, `@container/<name>`, `@container-normal`, `@container-size`, `@container-[...]`)
    if !negative {
        let ctype = match stem {
            "@container" => Some("inline-size".to_owned()),
            "@container-normal" => Some("normal".to_owned()),
            "@container-size" => Some("size".to_owned()),
            _ => stem
                .strip_prefix("@container-")
                .and_then(parse_candidate_value)
                .and_then(|v| match v {
                    CandidateValue::Arbitrary { value, .. } => Some(value),
                    CandidateValue::Named(_) => None,
                }),
        };
        if let Some(ctype) = ctype {
            let mut nodes = vec![AstNode::decl("container-type", ctype)];
            if let Some(m) = modifier {
                nodes.push(AstNode::decl("container-name", m.value.clone()));
            }
            return Some(nodes);
        }

        if let Some(arg) = full.strip_prefix("aspect-") {
            let is_arbitrary_syntax = arg.starts_with('[') || arg.starts_with('(');
            let val = if !is_arbitrary_syntax && let Some(v) = theme.resolve_prefix("--aspect", arg)
            {
                v
            } else if is_fraction(arg) {
                arg.to_owned()
            } else {
                match parse_candidate_value(arg)? {
                    CandidateValue::Arbitrary { value, .. } => value,
                    CandidateValue::Named(n) => match n.as_str() {
                        "square" => "1 / 1".to_owned(),
                        "auto" => "auto".to_owned(),
                        _ => return None,
                    },
                }
            };
            return Some(vec![AstNode::decl("aspect-ratio", val)]);
        }
    }

    // z-index & order
    if let Some(arg) = full.strip_prefix("z-") {
        let val = match parse_candidate_value(arg)? {
            CandidateValue::Arbitrary { value, .. } => negate_css(&value, negative),
            CandidateValue::Named(n) => {
                if let Some(v) = theme.resolve_prefix("--z-index", &n) {
                    negate_css(&v, negative)
                } else if n == "auto" && !negative {
                    "auto".to_owned()
                } else if is_positive_integer(&n) {
                    if negative { format!("-{n}") } else { n }
                } else {
                    return None;
                }
            }
        };
        return Some(vec![AstNode::decl("z-index", val)]);
    }
    if modifier.is_none()
        && let Some(arg) = full.strip_prefix("order-")
    {
        let val = match parse_candidate_value(arg)? {
            CandidateValue::Arbitrary { value, .. } => negate_css(&value, negative),
            CandidateValue::Named(n) => {
                if let Some(v) = theme.resolve_prefix("--order", &n) {
                    negate_css(&v, negative)
                } else if is_positive_integer(&n) {
                    if negative { format!("-{n}") } else { n }
                } else if !negative {
                    match n.as_str() {
                        "first" => "-9999".to_owned(),
                        "last" => "9999".to_owned(),
                        _ => return None,
                    }
                } else {
                    return None;
                }
            }
        };
        return Some(vec![AstNode::decl("order", val)]);
    }

    // Grid templates / spans / start-end / placement / flex / object-position / columns / list
    if modifier.is_none() {
        if !negative && let Some(arg) = full.strip_prefix("col-span-") {
            let val = if arg == "full" {
                "1 / -1".to_owned()
            } else if is_positive_integer(arg) {
                format!("span {arg} / span {arg}")
            } else if let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg)
            {
                format!("span {value} / span {value}")
            } else {
                return None;
            };
            return Some(vec![AstNode::decl("grid-column", val)]);
        }
        if !negative && let Some(arg) = full.strip_prefix("row-span-") {
            let val = if arg == "full" {
                "1 / -1".to_owned()
            } else if is_positive_integer(arg) {
                format!("span {arg} / span {arg}")
            } else if let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg)
            {
                format!("span {value} / span {value}")
            } else {
                return None;
            };
            return Some(vec![AstNode::decl("grid-row", val)]);
        }
        for &(prefix, prop, theme_prefix) in &[
            ("col-start-", "grid-column-start", "--grid-column-start"),
            ("col-end-", "grid-column-end", "--grid-column-end"),
            ("row-start-", "grid-row-start", "--grid-row-start"),
            ("row-end-", "grid-row-end", "--grid-row-end"),
            ("col-", "grid-column", "--grid-column"),
            ("row-", "grid-row", "--grid-row"),
        ] {
            if let Some(arg) = stem.strip_prefix(prefix) {
                let val = match parse_candidate_value(arg)? {
                    CandidateValue::Arbitrary { value, .. } => negate_css(&value, negative),
                    CandidateValue::Named(n) => {
                        if let Some(v) = theme.resolve_prefix(theme_prefix, &n) {
                            negate_css(&v, negative)
                        } else if is_positive_integer(&n) {
                            if negative { format!("-{n}") } else { n }
                        } else if n == "auto" && !negative {
                            "auto".to_owned()
                        } else {
                            return None;
                        }
                    }
                };
                return Some(vec![AstNode::decl(prop, val)]);
            }
        }
    }
    // `flex-<fraction>` 含 `/`，`parse_candidate_utility` 会把它拆成 `stem` + `modifier`，因此按 `full` 匹配。
    if !negative && let Some(arg) = full.strip_prefix("flex-") {
        if let Some(pct) = fraction_to_percent(arg, false) {
            return Some(vec![AstNode::decl("flex", pct)]);
        }
        if modifier.is_none() {
            if is_positive_integer(arg) {
                return Some(vec![AstNode::decl("flex", arg)]);
            }
            if let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg) {
                return Some(vec![AstNode::decl("flex", value)]);
            }
        }
    }
    if !negative && modifier.is_none() {
        for &(prefix, prop) in &[("grow-", "flex-grow"), ("shrink-", "flex-shrink")] {
            if let Some(arg) = stem.strip_prefix(prefix) {
                if is_positive_integer(arg) {
                    return Some(vec![AstNode::decl(prop, arg)]);
                }
                if let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg) {
                    return Some(vec![AstNode::decl(prop, value)]);
                }
            }
        }
        if let Some(arg) = stem.strip_prefix("object-") {
            let val = match parse_candidate_value(arg)? {
                CandidateValue::Arbitrary { value, .. } => value,
                CandidateValue::Named(n) => {
                    theme.resolve_prefix("--object-position", &n).or_else(|| {
                        match n.as_str() {
                            "center" => Some("center"),
                            "top" => Some("top"),
                            "bottom" => Some("bottom"),
                            "left" => Some("left"),
                            "right" => Some("right"),
                            "top-left" => Some("left top"),
                            "top-right" => Some("right top"),
                            "bottom-left" => Some("left bottom"),
                            "bottom-right" => Some("right bottom"),
                            _ => None,
                        }
                        .map(str::to_owned)
                    })?
                }
            };
            return Some(vec![AstNode::decl("object-position", val)]);
        }
        for &(prefix, prop, theme_prefix) in &[
            (
                "grid-cols-",
                "grid-template-columns",
                "--grid-template-columns",
            ),
            ("grid-rows-", "grid-template-rows", "--grid-template-rows"),
        ] {
            if let Some(arg) = full.strip_prefix(prefix) {
                let val = match parse_candidate_value(arg)? {
                    CandidateValue::Arbitrary { value, .. } => value,
                    CandidateValue::Named(n) => {
                        if let Some(v) = theme.resolve_prefix(theme_prefix, &n) {
                            v
                        } else if is_strict_positive_integer(&n) {
                            format!("repeat({n}, minmax(0, 1fr))")
                        } else if matches!(n.as_str(), "none" | "subgrid") {
                            n
                        } else {
                            return None;
                        }
                    }
                };
                return Some(vec![AstNode::decl(prop, val)]);
            }
        }
        for &(prefix, prop, theme_prefix) in &[
            ("auto-cols-", "grid-auto-columns", "--grid-auto-columns"),
            ("auto-rows-", "grid-auto-rows", "--grid-auto-rows"),
        ] {
            if let Some(arg) = full.strip_prefix(prefix) {
                let val = match parse_candidate_value(arg)? {
                    CandidateValue::Named(n) => {
                        if let Some(v) = theme.resolve_prefix(theme_prefix, &n) {
                            v
                        } else if theme.vars.contains_key("--spacing")
                            && is_valid_spacing_multiplier(&n)
                        {
                            if n == "0" {
                                "0px".to_owned()
                            } else if n == "1" {
                                "var(--spacing)".to_owned()
                            } else {
                                format!("calc(var(--spacing) * {n})")
                            }
                        } else {
                            match n.as_str() {
                                "auto" => "auto".to_owned(),
                                "min" => "min-content".to_owned(),
                                "max" => "max-content".to_owned(),
                                "fr" => "minmax(0, 1fr)".to_owned(),
                                _ => return None,
                            }
                        }
                    }
                    CandidateValue::Arbitrary { value, .. } => value,
                };
                return Some(vec![AstNode::decl(prop, val)]);
            }
        }
        if let Some(arg) = full.strip_prefix("columns-") {
            let val = match parse_candidate_value(arg)? {
                CandidateValue::Arbitrary { value, .. } => value,
                CandidateValue::Named(n) => {
                    if let Some(v) = theme.resolve_namespaces(&["--columns", "--container"], &n) {
                        v
                    } else if is_positive_integer(&n) || n == "auto" {
                        n
                    } else {
                        return None;
                    }
                }
            };
            return Some(vec![AstNode::decl("columns", val)]);
        }
        if let Some(arg) = stem.strip_prefix("list-") {
            let val = match parse_candidate_value(arg)? {
                CandidateValue::Arbitrary { value, .. } => value,
                CandidateValue::Named(n) => {
                    if let Some(v) = theme.resolve_prefix("--list-style-type", &n) {
                        v
                    } else if matches!(n.as_str(), "none" | "disc" | "decimal") {
                        n
                    } else {
                        return None;
                    }
                }
            };
            return Some(vec![AstNode::decl("list-style-type", val)]);
        }
    }

    None
}
