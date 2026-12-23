//! Tailwind CSS 4.3.5 工具类注册表与 AST 展开入口。
//!
//! 本模块复刻 Tailwind 4.3.5 的数据驱动架构：
//! - 全部 889 个主题无关纯静态工具由 `data/static-utilities.tsv` O(1) 加载，加唯一主题相关静态工具 `container`；
//! - 全部 315 个功能工具根（245 正根 + 70 负根）登记在 [`registry`] 的 `Utilities` 注册表中，
//!   由 `find_roots` 按上游规则完成真实根切分，并通过 `n`/`l`/`s` 组合子与领域模块展开为 1:N 发射列表；
//! - 展开出的每条发射各自经 [`theme_fn`] 展开 `--spacing()`/`--alpha()`/`--theme()`/`theme()`。

use std::collections::{HashMap, HashSet};

use crate::candidate::{
    CandidateModifier, is_canonical_non_negative_int, normalize_math_operators,
};
use crate::ecma::{js_number, js_number_to_string};

mod borders_color_text;
mod effects_motion;
pub(crate) mod infer;
mod legacy_theme;
mod mask;
mod registry;
mod shadows;
mod spacing_layout;
mod static_utils;
mod theme_fn;
mod zenui_extensions;

#[cfg(test)]
mod parity_extra_tests;
#[cfg(test)]
mod parity_tests;
#[cfg(test)]
mod theme_fn_tests;
#[cfg(test)]
mod vector_parity_tests;

pub(crate) use self::registry::compile_utility_emissions;
pub(crate) use self::theme_fn::{contains_theme_function, expand_theme_functions_in_at_rule};

/// 主题变量查找视图（供工具编译按命名空间解析 `--spacing`、`--color-*`、`--text-*` 等）。
///
/// 区分 `@theme default inline reference` / `@theme inline` 内联项与常规 `@theme` 项：
/// 内联项在 `resolve` 时直接展开字面值，常规/覆写项则引用经 CSSOM 转义的 `var(--...)`。
#[derive(Clone, Debug)]
pub(crate) struct ThemeLookup {
    vars: HashMap<String, String>,
    order: Vec<String>,
    inline_vars: HashSet<String>,
    default_vars: HashSet<String>,
}

impl ThemeLookup {
    fn insert_ordered(
        vars: &mut HashMap<String, String>,
        order: &mut Vec<String>,
        key: String,
        value: String,
    ) {
        if !vars.contains_key(&key) {
            order.push(key.clone());
        }
        vars.insert(key, value);
    }

    pub(crate) fn from_default_theme() -> Self {
        let mut vars = HashMap::new();
        let mut order = Vec::new();
        let mut inline_vars = HashSet::new();
        let mut default_vars = HashSet::new();
        for var in crate::tables::theme::variables() {
            Self::insert_ordered(
                &mut vars,
                &mut order,
                var.name.to_owned(),
                var.value.to_owned(),
            );
            if var.block.contains("inline") {
                inline_vars.insert(var.name.to_owned());
            }
            if var.block.contains("default") {
                default_vars.insert(var.name.to_owned());
            }
        }
        Self {
            vars,
            order,
            inline_vars,
            default_vars,
        }
    }

    fn remove_key(&mut self, key: &str) {
        if self.vars.remove(key).is_some() {
            self.order.retain(|k| k != key);
        }
        self.inline_vars.remove(key);
        self.default_vars.remove(key);
    }

    fn clear_all(&mut self) {
        self.vars.clear();
        self.order.clear();
        self.inline_vars.clear();
        self.default_vars.clear();
    }

    fn clear_namespace(&mut self, ns: &str) {
        let excluded = Self::excluded_sub_namespaces(ns);
        let to_remove: Vec<String> = self
            .vars
            .keys()
            .filter(|k| k.starts_with(ns) && !excluded.iter().any(|&ex| k.starts_with(ex)))
            .cloned()
            .collect();
        for key in to_remove {
            self.remove_key(&key);
        }
    }

    /// 对齐 Tailwind 4.3.5 `Theme.add`：处理 `--*: initial` / `--<ns>-*: initial` 命名空间清空与单键 `initial` 移除；
    /// 非 `initial` 的通配符键（上游抛错）在非可失败构造器中静默忽略，防止注册字面 `"*"` 断点。
    fn apply_entry(&mut self, key: &str, value: &str, inline: bool) {
        if let Some(ns) = key.strip_suffix("-*")
            && key.starts_with("--")
        {
            if value != "initial" {
                return;
            }
            if key == "--*" {
                self.clear_all();
            } else {
                self.clear_namespace(ns);
            }
            return;
        }
        if value == "initial" {
            self.remove_key(key);
            return;
        }
        Self::insert_ordered(
            &mut self.vars,
            &mut self.order,
            key.to_owned(),
            value.to_owned(),
        );
        if inline {
            self.inline_vars.insert(key.to_owned());
        } else {
            self.inline_vars.remove(key);
        }
        self.default_vars.remove(key);
    }

    pub(crate) fn from_default_with_overrides(overrides: &[(&str, &str)]) -> Self {
        let mut lookup = Self::from_default_theme();
        for &(k, v) in overrides {
            lookup.apply_entry(k, v, false);
        }
        lookup
    }

    pub(crate) fn from_default_with_inline_overrides(overrides: &[(&str, &str)]) -> Self {
        let mut lookup = Self::from_default_theme();
        for &(k, v) in overrides {
            lookup.apply_entry(k, v, true);
        }
        lookup
    }

    pub(crate) fn from_pairs(pairs: &[(&str, &str)]) -> Self {
        let mut lookup = Self {
            vars: HashMap::new(),
            order: Vec::new(),
            inline_vars: HashSet::new(),
            default_vars: HashSet::new(),
        };
        for &(k, v) in pairs {
            lookup.apply_entry(k, v, false);
        }
        lookup
    }

    pub(crate) fn get_var(&self, name: &str) -> Option<&str> {
        self.vars.get(name).map(String::as_str)
    }

    /// 对应 Tailwind 4.3.5 `Theme.get(themeKeys)`：按顺序返回首个精确命中的原始主题字面值（不做 `.` → `_` 归一化）。
    pub(crate) fn get_first(&self, keys: &[&str]) -> Option<&str> {
        keys.iter()
            .find_map(|&k| self.vars.get(k).map(String::as_str))
    }

    pub(crate) fn is_default(&self, name: &str) -> bool {
        self.default_vars.contains(name)
    }

    /// 按 Tailwind 4.3.5 `Theme.resolve` 语义解析精确主题键：
    /// 内联项返回字面值，常规/覆写项返回经 CSSOM 转义的 `var(<escaped-name>)`，缺失返回 `None`。
    pub(crate) fn resolve_var(&self, name: &str) -> Option<String> {
        let raw = self.vars.get(name)?;
        if self.inline_vars.contains(name) {
            Some(raw.clone())
        } else {
            let escaped = zenui_css::at_rule::escape_css_ident(name);
            Some(format!("var({escaped})"))
        }
    }

    /// 对应 Tailwind 4.3.5 `Theme.resolve(null, themeKeys)`：按命名空间顺序解析裸根主题变量。
    pub(crate) fn resolve_bare(&self, namespaces: &[&str]) -> Option<String> {
        namespaces.iter().find_map(|&ns| self.resolve_var(ns))
    }

    /// 对应 Tailwind 4.3.5 `Theme` 子命名空间排除表，供 `resolve` 与 `clearNamespace` 共用。
    fn excluded_sub_namespaces(ns: &str) -> &'static [&'static str] {
        match ns {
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
            _ => &[],
        }
    }

    /// 防止 `--inset-shadow-*`、`--font-weight-*`、`--text-shadow-*` 等独立命名空间被更短前缀错误吞并。
    fn is_excluded_sub_namespace(key: &str, ns: &str) -> bool {
        Self::excluded_sub_namespaces(ns).iter().any(|&ex| {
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

    /// 对应 Tailwind 4.3.5 `Theme.resolveWith(value, themeKeys, nestedKeys)`。
    pub(crate) fn resolve_with(
        &self,
        suffix: &str,
        namespaces: &[&str],
        nested_keys: &[&'static str],
    ) -> Option<(String, Vec<(&'static str, String)>)> {
        for &ns in namespaces {
            if let Some((base_key, val)) = self.resolve_prefix_with_key(ns, suffix) {
                let mut extras = Vec::new();
                for &sub in nested_keys {
                    let sub_key = format!("{base_key}{sub}");
                    if let Some(sub_val) = self.resolve_var(&sub_key) {
                        extras.push((sub, sub_val));
                    }
                }
                return Some((val, extras));
            }
        }
        None
    }

    /// 精确读取主题变量原始值（对应 `legacy_theme` 专用：不做 `.` → `_` 归一化）。
    pub(crate) fn get_prefix(&self, prefix: &str, suffix: &str) -> Option<&str> {
        let key = self.find_exact_prefix_key(prefix, suffix)?;
        self.vars.get(&key).map(String::as_str)
    }

    pub(crate) fn has_subprop_prefix(&self, prefix: &str, key: &str) -> bool {
        let needle = format!("{prefix}-{key}--");
        self.vars.keys().any(|k| k.starts_with(&needle))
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

    /// 按 `@theme` 插入顺序返回全部 `--breakpoint` / `--breakpoint-*` 断点值（供 `container` 稳定排序保持等宽顺序）。
    pub(crate) fn breakpoints_ordered(&self) -> Vec<String> {
        self.order
            .iter()
            .filter(|k| *k == "--breakpoint" || k.starts_with("--breakpoint-"))
            .filter_map(|k| self.vars.get(k).cloned())
            .collect()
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

/// 对应 Tailwind 4.3.5 `U(s)`（`isPositiveInteger`：规范非负整数 `0, 1, 2, ...`）。
pub(super) fn is_positive_int(s: &str) -> bool {
    is_canonical_non_negative_int(s)
}

/// 对应 Tailwind 4.3.5 `Lt(s)`（`isStrictPositiveInteger`：规范正整数 `1, 2, ...`）。
pub(super) fn is_strict_positive_int(s: &str) -> bool {
    s != "0" && is_canonical_non_negative_int(s)
}

/// 对应 Tailwind 4.3.5 `te(s)` / `xe(s)`（`isValidSpacingMultiplier` / `isValidOpacityValue`：
/// 非负 `0.25` 整数倍且与 JS `String(Number(s)) === s` 规范十进制表示严格一致）。
pub(super) fn is_valid_spacing_multiplier(s: &str) -> bool {
    if s.is_empty() || s.starts_with(['+', '-', '.']) || s.contains(['e', 'E']) {
        return false;
    }
    let (int_part, frac_part) = match s.split_once('.') {
        Some((i, f)) => {
            if !matches!(f, "25" | "5" | "75") {
                return false;
            }
            (i, Some(f))
        }
        None => (s, None),
    };
    if int_part.is_empty()
        || !int_part.bytes().all(|b| b.is_ascii_digit())
        || (int_part.len() > 1 && int_part.starts_with('0'))
    {
        return false;
    }
    let Ok(val) = s.parse::<f64>() else {
        return false;
    };
    if !val.is_finite() || val < 0.0 || val >= 1e21 {
        return false;
    }
    // 校验 0.25 步进在 IEEE-754 f64 下仍保持精确且往返无科学计数法或舍入偏差。
    let scaled = val * 4.0;
    if scaled.fract() != 0.0 {
        return false;
    }
    if frac_part.is_some() {
        format!("{val}") == s
    } else {
        is_canonical_non_negative_int(int_part)
    }
}

/// 对应 Tailwind 4.3.5 `ft(\`calc(${val} * -1)\`)`：构造取反表达式并规范化数学函数运算符空白。
pub(super) fn negate_calc(val: &str) -> String {
    normalize_math_operators(&format!("calc({val} * -1)"))
}

/// 对应 Tailwind 4.3.5 `ie` / `gi` 的数值转百分比预处理：
/// 严格执行 ECMA-262 `Number(alpha)`；非 `NaN` 时按 `Number::toString(r * 100)` 追加 `%`，否则原样保留。
pub(super) fn normalize_alpha_value(alpha: &str) -> String {
    let r = js_number(alpha);
    if r.is_nan() {
        alpha.to_owned()
    } else {
        format!("{}%", js_number_to_string(r * 100.0))
    }
}

/// 对应 Tailwind 4.3.5 `ie(color, alpha)`（`withAlpha`）：
/// 100% 短路返回原色，其余统一产出 `color-mix(in oklab, <color> <alpha>, transparent)`。
pub(super) fn with_alpha(color: &str, alpha: &str) -> String {
    let pct = normalize_alpha_value(alpha);
    if pct == "100%" {
        color.to_owned()
    } else {
        format!("color-mix(in oklab, {color} {pct}, transparent)")
    }
}

/// 对应 Tailwind 4.3.5 `gi(color, alpha)`（阴影 `@supports` 相对颜色语法）。
pub(super) fn with_oklab_alpha(color: &str, alpha: &str) -> String {
    let pct = normalize_alpha_value(alpha);
    format!("oklab(from {color} l a b / {pct})")
}

/// 对应 Tailwind 4.3.5 `ne(value, modifier, theme)`（任意颜色值或已解析颜色的透明度修饰符展开）。
///
/// 任意修饰符直接走 `with_alpha`（与上游 `ie()` 一致，不在此层拦截负百分比或 `>100%`，
/// 合法性由 `zenui-css` 与 `CapabilityMatrix::CURRENT` 统一门禁）；命名修饰符查 `--opacity-*`
/// 或 `0.25` 步进百分比。
pub(super) fn apply_color_modifier(
    theme: &ThemeLookup,
    color: &str,
    modifier: Option<&CandidateModifier>,
) -> Option<String> {
    let Some(m) = modifier else {
        return Some(color.to_owned());
    };
    if m.arbitrary {
        return Some(with_alpha(color, &m.value));
    }
    if let Some(op) = theme.resolve_prefix("--opacity", &m.value) {
        return Some(with_alpha(color, &op));
    }
    if is_valid_spacing_multiplier(&m.value) {
        return Some(with_alpha(color, &format!("{}%", m.value)));
    }
    None
}

/// 对应 Tailwind 4.3.5 `oe(candidate, theme, themeKeys)`（`asColor`）：
/// `current` 严格输出小写 `"currentcolor"`，与上游保持逐字符一致。
pub(super) fn as_color(
    theme: &ThemeLookup,
    named_value: &str,
    modifier: Option<&CandidateModifier>,
    theme_keys: &[&str],
) -> Option<String> {
    let base = match named_value {
        "inherit" => "inherit".to_owned(),
        "transparent" => "transparent".to_owned(),
        "current" => "currentcolor".to_owned(),
        _ => theme.resolve_namespaces(theme_keys, named_value)?,
    };
    apply_color_modifier(theme, &base, modifier)
}
