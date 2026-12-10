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
mod static_utils;
mod theme_fn;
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

    pub(crate) fn is_inline(&self, name: &str) -> bool {
        self.inline_vars.contains(name)
    }

    pub(crate) fn is_default(&self, name: &str) -> bool {
        self.default_vars.contains(name)
    }

    /// 按 Tailwind 4.3.5 `theme.resolve` 语义解析主题变量：
    /// 内联引用项（`@theme default inline reference`）返回字面值，常规/覆写项返回 `var(<name>)`，缺失返回 `None`。
    pub(crate) fn resolve_var(&self, name: &str) -> Option<String> {
        let raw = self.vars.get(name)?;
        if self.inline_vars.contains(name) {
            Some(raw.clone())
        } else {
            Some(format!("var({name})"))
        }
    }

    pub(crate) fn resolve_prefix(&self, prefix: &str, suffix: &str) -> Option<String> {
        self.resolve_var(&format!("{prefix}-{suffix}"))
    }

    pub(crate) fn get_prefix(&self, prefix: &str, suffix: &str) -> Option<&str> {
        let full = format!("{prefix}-{suffix}");
        self.vars.get(&full).map(String::as_str)
    }

    pub(crate) fn has_prefix(&self, prefix: &str, suffix: &str) -> bool {
        self.get_prefix(prefix, suffix).is_some()
    }

    pub(crate) fn has_subprop_prefix(&self, prefix: &str, key: &str) -> bool {
        let needle = format!("{prefix}-{key}--");
        self.vars.keys().any(|k| k.starts_with(&needle))
    }

    pub(crate) fn spacing_expr(&self, n: &str, negative: bool) -> Option<String> {
        if self.has_prefix("--spacing", n) {
            return Some(if negative {
                format!("calc(var(--spacing-{n}) * -1)")
            } else {
                format!("var(--spacing-{n})")
            });
        }
        if n == "px" {
            return Some(if negative { "-1px" } else { "1px" }.to_owned());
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
        if theme.has_prefix("--opacity", trimmed) {
            return OpacityModifier::Percent(format!("var(--opacity-{trimmed})"));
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

fn apply_color_modifier(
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

/// 把工具主体编译成 Tailwind 4.3.5 风格的 [`AstNode`] 列表；未识别的工具返回 `None`。
pub(crate) fn compile_utility(
    theme: &ThemeLookup,
    custom: &HashMap<String, Vec<AstNode>>,
    utility: &UtilityCandidate,
    important: bool,
) -> Option<Vec<AstNode>> {
    let mut nodes = match utility {
        UtilityCandidate::ArbitraryProperty {
            property,
            value,
            modifier,
        } => {
            let final_val = apply_color_modifier(theme, value, modifier.as_ref())?;
            vec![AstNode::decl(property.as_str(), final_val)]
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
                probe.clone()
            } else {
                compile_named_utility(theme, *negative, full, stem, modifier.as_ref())?
            }
        }
    };
    theme_fn::expand_theme_functions_in_ast(theme, &mut nodes)?;
    mark_important(&mut nodes, important);
    Some(nodes)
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
) -> Option<Vec<AstNode>> {
    if !negative && modifier.is_none() {
        if full == "container" {
            return Some(compile_container_component(theme));
        }
        if let Some(nodes) = compile_static_utility(full) {
            return Some(nodes);
        }
    }

    // 1. 间距与内/外边距（p/m/gap/space/scroll-m/scroll-p）
    if let Some(nodes) = compile_spacing_utility(theme, negative, full, stem, modifier) {
        return Some(nodes);
    }

    // 2. 尺寸、定位、z-index、order、aspect、flex/grid
    if let Some(nodes) = compile_layout_and_sizing(theme, negative, full, stem, modifier) {
        return Some(nodes);
    }

    // 3. 边框、圆角、divide、outline、ring
    if let Some(nodes) = compile_borders_and_rings(theme, negative, full, stem, modifier) {
        return Some(nodes);
    }

    // 4. 背景、渐变、文字颜色与排版
    if let Some(nodes) = compile_color_and_typography(theme, negative, full, stem, modifier) {
        return Some(nodes);
    }

    // 5. 阴影、滤镜、混合、变换、过渡、动画与杂项
    compile_effects_and_misc(theme, negative, full, stem, modifier)
}

pub(super) fn resolve_spacing_arg(
    theme: &ThemeLookup,
    arg: &str,
    negative: bool,
    allow_auto: bool,
) -> Option<String> {
    if allow_auto && arg == "auto" && !negative {
        return Some("auto".to_owned());
    }
    match parse_candidate_value(arg)? {
        CandidateValue::Named(n) => theme.spacing_expr(&n, negative),
        CandidateValue::Arbitrary { value, .. } => Some(negate_css(&value, negative)),
    }
}

fn compile_spacing_utility(
    theme: &ThemeLookup,
    negative: bool,
    full: &str,
    _stem: &str,
    modifier: Option<&CandidateModifier>,
) -> Option<Vec<AstNode>> {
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
                let val = resolve_spacing_arg(theme, arg, false, false)?;
                return Some(vec![AstNode::decl(prop, val)]);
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
            let val = resolve_spacing_arg(theme, arg, negative, true)?;
            return Some(vec![AstNode::decl(prop, val)]);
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
                let val = resolve_spacing_arg(theme, arg, false, false)?;
                return Some(vec![AstNode::decl(prop, val)]);
            }
        }
    }

    // space-x / space-y (`--tw-sort: row-gap` / `column-gap`, 0 值按 Tailwind 4.3.5 展开为字面 `0`)
    if !negative && full == "space-x-reverse" {
        return Some(vec![
            AstNode::at_root(vec![]),
            AstNode::rule(
                ":where(& > :not(:last-child))",
                vec![
                    AstNode::decl("--tw-sort", "row-gap"),
                    AstNode::decl("--tw-space-x-reverse", "1"),
                ],
            ),
        ]);
    }
    if !negative && full == "space-y-reverse" {
        return Some(vec![
            AstNode::at_root(vec![]),
            AstNode::rule(
                ":where(& > :not(:last-child))",
                vec![
                    AstNode::decl("--tw-sort", "column-gap"),
                    AstNode::decl("--tw-space-y-reverse", "1"),
                ],
            ),
        ]);
    }
    if let Some(arg) = full.strip_prefix("space-x-") {
        let val = resolve_spacing_arg(theme, arg, negative, false)?;
        let zero = is_zero_space_value(&val);
        let start_val = if zero {
            "0".to_owned()
        } else {
            format!("calc({val} * var(--tw-space-x-reverse))")
        };
        let end_val = if zero {
            "0".to_owned()
        } else {
            format!("calc({val} * calc(1 - var(--tw-space-x-reverse)))")
        };
        return Some(vec![
            AstNode::at_root(vec![]),
            AstNode::rule(
                ":where(& > :not(:last-child))",
                vec![
                    AstNode::decl("--tw-sort", "row-gap"),
                    AstNode::decl("--tw-space-x-reverse", "0"),
                    AstNode::decl("margin-inline-start", start_val),
                    AstNode::decl("margin-inline-end", end_val),
                ],
            ),
        ]);
    }
    if let Some(arg) = full.strip_prefix("space-y-") {
        let val = resolve_spacing_arg(theme, arg, negative, false)?;
        let zero = is_zero_space_value(&val);
        let start_val = if zero {
            "0".to_owned()
        } else {
            format!("calc({val} * var(--tw-space-y-reverse))")
        };
        let end_val = if zero {
            "0".to_owned()
        } else {
            format!("calc({val} * calc(1 - var(--tw-space-y-reverse)))")
        };
        return Some(vec![
            AstNode::at_root(vec![]),
            AstNode::rule(
                ":where(& > :not(:last-child))",
                vec![
                    AstNode::decl("--tw-sort", "column-gap"),
                    AstNode::decl("--tw-space-y-reverse", "0"),
                    AstNode::decl("margin-block-start", start_val),
                    AstNode::decl("margin-block-end", end_val),
                ],
            ),
        ]);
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
            let val = resolve_spacing_arg(theme, arg, negative, false)?;
            return Some(vec![AstNode::decl(prop, val)]);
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
                let val = resolve_spacing_arg(theme, arg, false, false)?;
                return Some(vec![AstNode::decl(prop, val)]);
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
}

fn resolve_sizing_arg(
    theme: &ThemeLookup,
    arg: &str,
    theme_ns: &str,
    axis: SizingAxis,
    allow_container: bool,
    allow_none: bool,
) -> Option<String> {
    match arg {
        "auto" => return Some("auto".to_owned()),
        "full" => return Some("100%".to_owned()),
        "screen" => {
            return match axis {
                SizingAxis::Width => Some("100vw".to_owned()),
                SizingAxis::Height => Some("100vh".to_owned()),
                SizingAxis::Size => None,
            };
        }
        "min" => return Some("min-content".to_owned()),
        "max" => return Some("max-content".to_owned()),
        "fit" => return Some("fit-content".to_owned()),
        "none" => return allow_none.then(|| "none".to_owned()),
        _ => {}
    }
    if let Some(pct) = fraction_to_percent(arg, false) {
        return Some(pct);
    }
    if let Some(val) = theme.resolve_prefix(theme_ns, arg) {
        return Some(val);
    }
    if allow_container && theme.has_prefix("--container", arg) {
        return Some(format!("var(--container-{arg})"));
    }
    match parse_candidate_value(arg)? {
        CandidateValue::Named(n) => theme.spacing_expr(&n, false),
        CandidateValue::Arbitrary { value, .. } => Some(value),
    }
}

fn compile_layout_and_sizing(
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
    }

    // Sizing (`w-`, `h-`, `min-w-`, `max-w-`, `min-h-`, `max-h-`, `basis-`, `size-`)
    if !negative {
        if let Some(arg) = full.strip_prefix("size-") {
            let val = resolve_sizing_arg(theme, arg, "--size", SizingAxis::Size, false, false)?;
            return Some(vec![
                AstNode::decl("--tw-sort", "size"),
                AstNode::decl("width", val.clone()),
                AstNode::decl("height", val),
            ]);
        }
        for &(prefix, prop, theme_ns, axis, allow_c, allow_none) in &[
            (
                "min-w-",
                "min-width",
                "--min-width",
                SizingAxis::Width,
                true,
                false,
            ),
            (
                "max-w-",
                "max-width",
                "--max-width",
                SizingAxis::Width,
                true,
                true,
            ),
            (
                "min-h-",
                "min-height",
                "--min-height",
                SizingAxis::Height,
                false,
                false,
            ),
            (
                "max-h-",
                "max-height",
                "--max-height",
                SizingAxis::Height,
                false,
                true,
            ),
            ("w-", "width", "--width", SizingAxis::Width, true, false),
            ("h-", "height", "--height", SizingAxis::Height, false, false),
            (
                "basis-",
                "flex-basis",
                "--flex-basis",
                SizingAxis::Width,
                true,
                false,
            ),
        ] {
            if let Some(arg) = full.strip_prefix(prefix) {
                let val = resolve_sizing_arg(theme, arg, theme_ns, axis, allow_c, allow_none)?;
                return Some(vec![AstNode::decl(prop, val)]);
            }
        }
        if let Some(arg) = full.strip_prefix("aspect-") {
            let val = match arg {
                "square" => "1 / 1".to_owned(),
                "auto" => "auto".to_owned(),
                _ if is_fraction(arg) => arg.to_owned(),
                _ => match parse_candidate_value(arg)? {
                    CandidateValue::Arbitrary { value, .. } => value,
                    CandidateValue::Named(n) => theme.resolve_prefix("--aspect", &n)?,
                },
            };
            return Some(vec![AstNode::decl("aspect-ratio", val)]);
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
            let val = if arg == "auto" && !negative {
                "auto".to_owned()
            } else if matches!(arg, "0" | "1")
                && matches!(prefix, "start-" | "end-")
                && !theme.has_prefix("--spacing", arg)
                && theme.vars.contains_key("--spacing")
            {
                if negative {
                    format!("calc(var(--spacing) * -{arg})")
                } else {
                    format!("calc(var(--spacing) * {arg})")
                }
            } else if arg == "full" {
                if negative { "-100%" } else { "100%" }.to_owned()
            } else if let Some(pct) = fraction_to_percent(arg, negative) {
                pct
            } else {
                resolve_spacing_arg(theme, arg, negative, false)?
            };
            return Some(vec![AstNode::decl(prop, val)]);
        }
    }

    // z-index & order
    if let Some(arg) = full.strip_prefix("z-") {
        let val = if arg == "auto" && !negative {
            "auto".to_owned()
        } else if is_positive_integer(arg) {
            if negative {
                format!("-{arg}")
            } else {
                arg.to_owned()
            }
        } else if let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg) {
            negate_css(&value, negative)
        } else {
            return None;
        };
        return Some(vec![AstNode::decl("z-index", val)]);
    }
    if let Some(arg) = full.strip_prefix("order-") {
        let val = match arg {
            "first" if !negative => "-9999".to_owned(),
            "last" if !negative => "9999".to_owned(),
            "none" if !negative => "0".to_owned(),
            _ if is_positive_integer(arg) => {
                if negative {
                    format!("-{arg}")
                } else {
                    arg.to_owned()
                }
            }
            _ => match parse_candidate_value(arg) {
                Some(CandidateValue::Arbitrary { value, .. }) => negate_css(&value, negative),
                _ => return None,
            },
        };
        return Some(vec![AstNode::decl("order", val)]);
    }

    // Grid templates / spans / start-end / placement / flex / object-position / columns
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
        for &(prefix, prop) in &[
            ("col-start-", "grid-column-start"),
            ("col-end-", "grid-column-end"),
            ("row-start-", "grid-row-start"),
            ("row-end-", "grid-row-end"),
            ("col-", "grid-column"),
            ("row-", "grid-row"),
        ] {
            if let Some(arg) = stem.strip_prefix(prefix) {
                let val = if arg == "auto" && !negative {
                    "auto".to_owned()
                } else if is_positive_integer(arg) {
                    if negative {
                        format!("-{arg}")
                    } else {
                        arg.to_owned()
                    }
                } else if let Some(CandidateValue::Arbitrary { value, .. }) =
                    parse_candidate_value(arg)
                {
                    negate_css(&value, negative)
                } else {
                    return None;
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
        if let Some(arg) = stem.strip_prefix("object-")
            && let Some(CandidateValue::Arbitrary { value, .. }) = parse_candidate_value(arg)
        {
            return Some(vec![AstNode::decl("object-position", value)]);
        }
        if let Some(arg) = full.strip_prefix("grid-cols-") {
            let val = match parse_candidate_value(arg)? {
                CandidateValue::Named(n) if n == "none" => "none".to_owned(),
                CandidateValue::Named(n) if n == "subgrid" => "subgrid".to_owned(),
                CandidateValue::Named(n) if is_strict_positive_integer(&n) => {
                    format!("repeat({n}, minmax(0, 1fr))")
                }
                CandidateValue::Arbitrary { value, .. } => value,
                CandidateValue::Named(_) => return None,
            };
            return Some(vec![AstNode::decl("grid-template-columns", val)]);
        }
        if let Some(arg) = full.strip_prefix("grid-rows-") {
            let val = match parse_candidate_value(arg)? {
                CandidateValue::Named(n) if n == "none" => "none".to_owned(),
                CandidateValue::Named(n) if n == "subgrid" => "subgrid".to_owned(),
                CandidateValue::Named(n) if is_strict_positive_integer(&n) => {
                    format!("repeat({n}, minmax(0, 1fr))")
                }
                CandidateValue::Arbitrary { value, .. } => value,
                CandidateValue::Named(_) => return None,
            };
            return Some(vec![AstNode::decl("grid-template-rows", val)]);
        }
        for &(prefix, prop, theme_prefix) in &[
            ("auto-cols-", "grid-auto-columns", "--grid-auto-columns"),
            ("auto-rows-", "grid-auto-rows", "--grid-auto-rows"),
        ] {
            if let Some(arg) = full.strip_prefix(prefix) {
                let val = match parse_candidate_value(arg)? {
                    CandidateValue::Named(n) if theme.has_prefix(theme_prefix, &n) => {
                        format!("var({theme_prefix}-{n})")
                    }
                    CandidateValue::Named(n)
                        if theme.vars.contains_key("--spacing")
                            && is_valid_spacing_multiplier(&n) =>
                    {
                        if n == "0" {
                            "0px".to_owned()
                        } else if n == "1" {
                            "var(--spacing)".to_owned()
                        } else {
                            format!("calc(var(--spacing) * {n})")
                        }
                    }
                    CandidateValue::Arbitrary { value, .. } => value,
                    CandidateValue::Named(_) => return None,
                };
                return Some(vec![AstNode::decl(prop, val)]);
            }
        }
        if let Some(arg) = full.strip_prefix("columns-")
            && (is_positive_integer(arg) || arg == "auto")
        {
            return Some(vec![AstNode::decl("columns", arg)]);
        }
    }

    None
}
