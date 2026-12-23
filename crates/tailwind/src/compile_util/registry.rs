//! Tailwind CSS 4.3.5 同构 `Utilities` 注册表、`find_roots` 真实根切分与三大声明式组合子（`n`/`l`/`s`）。
//!
//! 全部 315 个功能工具根（245 正根 + 70 负根）在首次使用时注册进进程级 `OnceLock<UtilityRegistry>`；
//! 候选展开严格遵循上游 `parseCandidate` + `findRoots` 顺序：先走静态轨道（889 纯静态表 + `container`
//! + 自定义探测工具），再按注册表从右向左枚举合法功能根，逐路独立产出 [`RawEmission`]，不做有损合并。

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::candidate::{
    CandidateModifier, CandidateValue, UtilityCandidate, is_valid_named_value,
    parse_candidate_value, split_top_level,
};
use crate::order::AstNode;

use super::borders_color_text::register_borders_color_text;
use super::effects_motion::register_effects_motion;
use super::mask::register_mask;
use super::shadows::register_shadows;
use super::spacing_layout::register_spacing_layout;
use super::static_utils::{compile_static_utility, has_static_utility};
use super::theme_fn::expand_theme_functions_in_ast;
use super::{
    ThemeLookup, apply_color_modifier, as_color, is_positive_int, is_valid_spacing_multiplier,
    negate_calc,
};

/// 单条未做 `property_sort` 与 `!important` 后处理的原始规则发射。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RawEmission {
    /// 命中的工具根名称（静态类名、功能根名或任意属性名）。
    pub(crate) root: String,
    /// 工具主体 CSS AST 节点列表。
    pub(crate) nodes: Vec<AstNode>,
}

/// 传给功能工具处理器的已解析值（对应 Tailwind `CandidateValue`）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum FunctionalValue {
    /// 命名值（当存在非任意 `/modifier` 时同时携带 `fraction = Some("{value}/{modifier}")`）。
    Named {
        value: String,
        fraction: Option<String>,
    },
    /// 任意值 `[...]` 或 CSS 变量简写 `(--var)` / `(type:--var)`。
    Arbitrary {
        value: String,
        data_type: Option<String>,
    },
}

/// 传给功能工具处理器的上下文参数。
pub(super) struct FunctionalArg<'a> {
    pub(super) value: Option<FunctionalValue>,
    pub(super) modifier: Option<&'a CandidateModifier>,
}

/// `ThemeFunctionalSpec`（`n()` 组合子）的裸调用默认值策略。
#[derive(Clone, Copy)]
pub(super) enum DefaultPolicy {
    /// 未指定 `defaultValue`：调用 `theme.resolve_bare(theme_keys)`（覆盖全部 50+ 裸主题功能根）。
    FromTheme,
    /// 显式 `defaultValue: null`：裸调用直接返回 `None`。
    Disabled,
    /// 显式静态默认值（如 `grow` / `shrink` 的 `"1"`、`grayscale`/`invert`/`sepia` 的 `"100%"`）。
    Static(&'static str),
    /// 显式 `theme.get([key]) ?? fallback`（如 `divide-x`/`divide-y` 的 `--default-border-width`）。
    ThemeGet(&'static str, &'static str),
}

pub(super) type BareValueFn = fn(&ThemeLookup, &str, Option<&str>) -> Option<String>;
pub(super) type StaticValuesFn = fn(&ThemeLookup, &str) -> Option<Vec<AstNode>>;
pub(super) type EmitFn =
    Box<dyn Fn(&ThemeLookup, String, Option<&str>) -> Option<Vec<AstNode>> + Send + Sync>;

/// 对应 Tailwind 4.3.5 `n(name, opts)` 组合子规格。
pub(super) struct ThemeFunctionalSpec {
    pub(super) theme_keys: &'static [&'static str],
    pub(super) supports_negative: bool,
    pub(super) supports_fractions: bool,
    pub(super) default_value: DefaultPolicy,
    pub(super) handle_bare: Option<BareValueFn>,
    pub(super) handle_negative_bare: Option<BareValueFn>,
    pub(super) static_values: Option<StaticValuesFn>,
    pub(super) handle: EmitFn,
}

impl ThemeFunctionalSpec {
    pub(super) fn simple(
        theme_keys: &'static [&'static str],
        handle: impl Fn(String) -> Vec<AstNode> + Send + Sync + 'static,
    ) -> Self {
        Self {
            theme_keys,
            supports_negative: false,
            supports_fractions: false,
            default_value: DefaultPolicy::FromTheme,
            handle_bare: None,
            handle_negative_bare: None,
            static_values: None,
            handle: Box::new(move |_theme, val, _dt| Some(handle(val))),
        }
    }
}

type HandlerFn =
    Box<dyn Fn(&ThemeLookup, &FunctionalArg<'_>) -> Option<Vec<AstNode>> + Send + Sync>;

/// 进程级 Tailwind 4.3.5 功能工具注册表（315 个功能键：245 正根 + 70 负根）。
pub(super) struct UtilityRegistry {
    functional: HashMap<String, HandlerFn>,
}

impl UtilityRegistry {
    pub(super) fn new() -> Self {
        let mut reg = Self {
            functional: HashMap::with_capacity(350),
        };
        register_spacing_layout(&mut reg);
        register_borders_color_text(&mut reg);
        register_shadows(&mut reg);
        register_effects_motion(&mut reg);
        register_mask(&mut reg);
        reg
    }

    pub(super) fn has_functional(&self, name: &str) -> bool {
        self.functional.contains_key(name)
    }

    /// 对应 `i.functional(name, handler)`。
    pub(super) fn functional(
        &mut self,
        name: &str,
        handler: impl Fn(&ThemeLookup, &FunctionalArg<'_>) -> Option<Vec<AstNode>>
        + Send
        + Sync
        + 'static,
    ) {
        let prev = self.functional.insert(name.to_owned(), Box::new(handler));
        debug_assert!(prev.is_none(), "duplicate functional utility `{name}`");
    }

    /// 同时注册正根 `name` 与负根 `-{name}` 的自定义功能工具。
    pub(super) fn functional_signed(
        &mut self,
        name: &str,
        handler: impl Fn(&ThemeLookup, &FunctionalArg<'_>, bool) -> Option<Vec<AstNode>>
        + Send
        + Sync
        + 'static,
    ) {
        let shared = std::sync::Arc::new(handler);
        let neg_handler = std::sync::Arc::clone(&shared);
        self.functional(&format!("-{name}"), move |theme, arg| {
            neg_handler(theme, arg, true)
        });
        self.functional(name, move |theme, arg| shared(theme, arg, false));
    }

    /// 对应 Tailwind 4.3.5 `n(name, opts)` 声明式组合子。
    pub(super) fn theme_functional(&mut self, name: &str, spec: ThemeFunctionalSpec) {
        let spec = std::sync::Arc::new(spec);
        if spec.supports_negative {
            let neg_spec = std::sync::Arc::clone(&spec);
            self.functional(&format!("-{name}"), move |theme, arg| {
                eval_theme_functional(theme, arg, &neg_spec, true)
            });
        }
        self.functional(name, move |theme, arg| {
            eval_theme_functional(theme, arg, &spec, false)
        });
    }

    /// 对应 Tailwind 4.3.5 `l(name, themeKeys, handle, opts)` 间距组合子。
    ///
    /// `*-px` / `-*-px` 已由 `static-utilities.tsv` 独立承载，此处仅注册功能根。
    pub(super) fn spacing(
        &mut self,
        name: &str,
        theme_keys: &'static [&'static str],
        supports_negative: bool,
        supports_fractions: bool,
        static_values: Option<StaticValuesFn>,
        handle: impl Fn(String) -> Vec<AstNode> + Send + Sync + 'static,
    ) {
        self.theme_functional(
            name,
            ThemeFunctionalSpec {
                theme_keys,
                supports_negative,
                supports_fractions,
                default_value: DefaultPolicy::Disabled,
                handle_bare: Some(spacing_bare_value),
                handle_negative_bare: Some(neg_spacing_bare_value),
                static_values,
                handle: Box::new(move |_theme, val, _dt| Some(handle(val))),
            },
        );
    }

    /// 对应 Tailwind 4.3.5 `s(name, { themeKeys, handle })` 颜色组合子。
    pub(super) fn color(
        &mut self,
        name: &str,
        theme_keys: &'static [&'static str],
        handle: impl Fn(String) -> Vec<AstNode> + Send + Sync + 'static,
    ) {
        self.functional(name, move |theme, arg| {
            let val = arg.value.as_ref()?;
            let color = match val {
                FunctionalValue::Arbitrary { value, .. } => {
                    apply_color_modifier(theme, value, arg.modifier)?
                }
                FunctionalValue::Named { value, .. } => {
                    as_color(theme, value, arg.modifier, theme_keys)?
                }
            };
            Some(handle(color))
        });
    }
}

fn spacing_bare_value(theme: &ThemeLookup, value: &str, _fraction: Option<&str>) -> Option<String> {
    if theme.resolve_var("--spacing").is_none() || !is_valid_spacing_multiplier(value) {
        return None;
    }
    Some(format!("--spacing({value})"))
}

fn neg_spacing_bare_value(
    theme: &ThemeLookup,
    value: &str,
    _fraction: Option<&str>,
) -> Option<String> {
    if theme.resolve_var("--spacing").is_none() || !is_valid_spacing_multiplier(value) {
        return None;
    }
    Some(format!("--spacing(-{value})"))
}

/// 精确复刻 Tailwind 4.3.5 `n(a, g)` 的求值逻辑。
fn eval_theme_functional(
    theme: &ThemeLookup,
    arg: &FunctionalArg<'_>,
    spec: &ThemeFunctionalSpec,
    negative: bool,
) -> Option<Vec<AstNode>> {
    let mut resolved;
    let mut data_type: Option<&str> = None;

    if let Some(val) = &arg.value {
        match val {
            FunctionalValue::Arbitrary {
                value,
                data_type: dt,
            } => {
                if arg.modifier.is_some() {
                    return None;
                }
                resolved = Some(value.clone());
                data_type = dt.as_deref();
            }
            FunctionalValue::Named { value, fraction } => {
                let lookup_key = fraction.as_deref().unwrap_or(value.as_str());
                resolved = theme.resolve_namespaces(spec.theme_keys, lookup_key);
                if resolved.is_some() && arg.modifier.is_some() && fraction.is_none() {
                    return None;
                }
                if resolved.is_none()
                    && spec.supports_fractions
                    && let Some(frac) = fraction.as_deref()
                {
                    let parts = split_top_level(frac, '/');
                    if parts.len() != 2 || !is_positive_int(parts[0]) || !is_positive_int(parts[1])
                    {
                        return None;
                    }
                    resolved = Some(format!("calc({} / {} * 100%)", parts[0], parts[1]));
                }
                if resolved.is_none()
                    && negative
                    && let Some(neg_bare) = spec.handle_negative_bare
                {
                    let cand = neg_bare(theme, value, fraction.as_deref());
                    if !cand.as_deref().is_some_and(|s| s.contains('/')) && arg.modifier.is_some() {
                        return None;
                    }
                    if let Some(t) = cand {
                        return (spec.handle)(theme, t, None);
                    }
                }
                if resolved.is_none()
                    && let Some(bare) = spec.handle_bare
                {
                    let cand = bare(theme, value, fraction.as_deref());
                    if !cand.as_deref().is_some_and(|s| s.contains('/')) && arg.modifier.is_some() {
                        return None;
                    }
                    resolved = cand;
                }
                if resolved.is_none()
                    && !negative
                    && arg.modifier.is_none()
                    && let Some(static_fn) = spec.static_values
                    && let Some(nodes) = static_fn(theme, value)
                {
                    return Some(nodes);
                }
            }
        }
    } else {
        if arg.modifier.is_some() {
            return None;
        }
        resolved = match spec.default_value {
            DefaultPolicy::FromTheme => theme.resolve_bare(spec.theme_keys),
            DefaultPolicy::Disabled => None,
            DefaultPolicy::Static(s) => Some(s.to_owned()),
            DefaultPolicy::ThemeGet(key, fallback) => {
                Some(theme.get_var(key).unwrap_or(fallback).to_owned())
            }
        };
    }

    let t = resolved?;
    let final_val = if negative { negate_calc(&t) } else { t };
    (spec.handle)(theme, final_val, data_type)
}

fn global_registry() -> &'static UtilityRegistry {
    static REGISTRY: OnceLock<UtilityRegistry> = OnceLock::new();
    REGISTRY.get_or_init(UtilityRegistry::new)
}

/// 列出注册表中全部已登记的功能工具键（供离线覆盖门禁核验全部 315 个键）。
#[cfg(test)]
pub(crate) fn registered_functional_keys() -> Vec<&'static str> {
    let mut keys: Vec<&'static str> = global_registry()
        .functional
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    keys
}

/// 对应 Tailwind 4.3.5 `parseCandidate` + `compileUtility`：
/// 为一条解析后的 [`UtilityCandidate`] 产出全部独立 [`RawEmission`]（不做有损合并）。
pub(crate) fn compile_utility_emissions(
    theme: &ThemeLookup,
    custom_utilities: &HashMap<String, Vec<AstNode>>,
    utility: &UtilityCandidate,
    enable_zenui_extensions: bool,
) -> Vec<RawEmission> {
    let mut emissions = Vec::new();
    match utility {
        UtilityCandidate::ArbitraryProperty {
            property,
            value,
            modifier,
        } => {
            if let Some(resolved) = apply_color_modifier(theme, value, modifier.as_ref()) {
                let mut nodes = vec![AstNode::decl(property.clone(), resolved)];
                if expand_theme_functions_in_ast(theme, &mut nodes).is_some() {
                    emissions.push(RawEmission {
                        root: property.clone(),
                        nodes,
                    });
                }
            }
            return emissions;
        }
        UtilityCandidate::Utility {
            negative,
            full,
            stem,
            modifier,
        } => {
            let reg = global_registry();
            let raw_full: std::borrow::Cow<'_, str> = if *negative {
                std::borrow::Cow::Owned(format!("-{full}"))
            } else {
                std::borrow::Cow::Borrowed(full.as_str())
            };

            // 1. 静态轨道（对应 `fi()`：`i.utilities.has(t, "static") && !t.includes("[")`）。
            if !raw_full.contains('[') {
                if let Some(custom) = custom_utilities.get(raw_full.as_ref()) {
                    let mut nodes = custom.clone();
                    if !nodes.is_empty()
                        && expand_theme_functions_in_ast(theme, &mut nodes).is_some()
                    {
                        emissions.push(RawEmission {
                            root: raw_full.as_ref().to_owned(),
                            nodes,
                        });
                    }
                } else if has_static_utility(raw_full.as_ref())
                    && let Some(mut nodes) = compile_static_utility(theme, raw_full.as_ref())
                    && !nodes.is_empty()
                    && expand_theme_functions_in_ast(theme, &mut nodes).is_some()
                {
                    emissions.push(RawEmission {
                        root: raw_full.as_ref().to_owned(),
                        nodes,
                    });
                }
            }

            // 2. 功能轨道（对应 `fi()` + `pi()` 真实根切分）。
            let base_part: std::borrow::Cow<'_, str> = if *negative {
                std::borrow::Cow::Owned(format!("-{stem}"))
            } else {
                std::borrow::Cow::Borrowed(stem.as_str())
            };
            collect_functional_emissions(reg, theme, base_part.as_ref(), modifier, &mut emissions);
        }
    }
    if emissions.is_empty() && enable_zenui_extensions {
        emissions = super::zenui_extensions::compile_zenui_extension_emissions(theme, utility);
    }
    emissions
}

pub(super) fn collect_functional_emissions(
    reg: &UtilityRegistry,
    theme: &ThemeLookup,
    base_part: &str,
    modifier: &Option<CandidateModifier>,
    emissions: &mut Vec<RawEmission>,
) {
    let pairs = find_functional_roots(reg, base_part);
    for (root, raw_val) in pairs {
        let Some(handler) = reg.functional.get(root) else {
            continue;
        };
        let parsed_val = match raw_val {
            None => None,
            Some(raw) => match parse_functional_value(raw, modifier.as_ref()) {
                Some(v) => Some(v),
                None => continue,
            },
        };
        let arg = FunctionalArg {
            value: parsed_val,
            modifier: modifier.as_ref(),
        };
        if let Some(mut nodes) = handler(theme, &arg)
            && !nodes.is_empty()
            && expand_theme_functions_in_ast(theme, &mut nodes).is_some()
        {
            emissions.push(RawEmission {
                root: root.to_owned(),
                nodes,
            });
        }
    }
}

/// 对应 Tailwind 4.3.5 `fi()` + `pi()`：为功能候选切分全部已注册 `(root, raw_value)` 对。
fn find_functional_roots<'a>(
    reg: &UtilityRegistry,
    base_part: &'a str,
) -> Vec<(&'a str, Option<&'a str>)> {
    if base_part.ends_with(']') {
        let Some(m) = base_part.find("-[") else {
            return Vec::new();
        };
        let root = &base_part[..m];
        if !reg.has_functional(root) {
            return Vec::new();
        }
        return vec![(root, Some(&base_part[m + 1..]))];
    }
    if base_part.ends_with(')') {
        let Some(m) = base_part.find("-(") else {
            return Vec::new();
        };
        let root = &base_part[..m];
        if !reg.has_functional(root) {
            return Vec::new();
        }
        return vec![(root, Some(&base_part[m + 1..]))];
    }

    // `pi()`：先查完整裸根，再从右到左扫描每个 `-` 切分点，最后检查 `@` 前缀。
    let mut out = Vec::new();
    if reg.has_functional(base_part) {
        out.push((base_part, None));
    }
    let bytes = base_part.as_bytes();
    let mut pos = bytes.len();
    while pos > 0 {
        pos -= 1;
        if bytes[pos] != b'-' || pos == 0 {
            continue;
        }
        let root = &base_part[..pos];
        if reg.has_functional(root) {
            let rest = &base_part[pos + 1..];
            if rest.is_empty() || (root == "@" && reg.has_functional("@")) {
                break;
            }
            out.push((root, Some(rest)));
        }
    }
    if let Some(rest) = base_part.strip_prefix('@')
        && reg.has_functional("@")
    {
        out.push(("@", Some(rest)));
    }
    out
}

fn parse_functional_value(
    raw: &str,
    modifier: Option<&CandidateModifier>,
) -> Option<FunctionalValue> {
    if raw.starts_with('[') || raw.starts_with('(') {
        return match parse_candidate_value(raw)? {
            CandidateValue::Arbitrary { value, data_type } => {
                Some(FunctionalValue::Arbitrary { value, data_type })
            }
            CandidateValue::Named(_) => None,
        };
    }
    if !is_valid_named_value(raw) {
        return None;
    }
    let fraction = match modifier {
        Some(m) if !m.arbitrary => Some(format!("{raw}/{}", m.value)),
        _ => None,
    };
    Some(FunctionalValue::Named {
        value: raw.to_owned(),
        fraction,
    })
}
