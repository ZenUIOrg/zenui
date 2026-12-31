//! ZenUI 语义主题桥与 Tailwind 4.3.5 按需主题默认值组装。
//!
//! 将 ZenUI 全部语义颜色令牌（`ZENUI_COLOR_TOKENS`）以常规 `@theme` 变量形式注册到
//! [`DesignSystem::zenui`]，使 `bg-primary`、`bg-primary/50`、`text-card-foreground`、
//! `border-border` 等工具类直接经 Tailwind 4.3.5 统一路径展开为 `var(--color-*)`，
//! 并在 `Resolve` 阶段由实时 [`zenui_style::Theme::to_cascade_theme_vars`] 提供当前亮/暗/高对比度
//! 或自定义覆盖值，同时按需为每张 [`CompiledSheet`] 附带引用到的 Tailwind 调色板/尺寸/圆角默认变量。

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, OnceLock};

use zenui_css::lexer::{CssToken, tokenize};
use zenui_style::cascade::{CapabilityMatrix, CompiledSheet, PropertyId, ThemeVars};
use zenui_style::theme::{Theme, ZENUI_COLOR_TOKENS, color_token_from_css_var};

use crate::lower::{ClassConflictWarning, LowerError, LoweredSheet};
use crate::lower_at_rules::{OwnedLoweredKeyframes, OwnedLoweredProperty, OwnedLoweredRule};
use crate::utility::DesignSystem;

/// 编译期宏用于展开 `Sheet::interned_lowered_class` 的完整静态下沉规格。
#[derive(Clone, Debug)]
pub struct LoweredStaticSpec {
    /// 按确定性 `rule_order` 排列的下沉规则。
    pub rules: Vec<OwnedLoweredRule>,
    /// 提升的 `@property` 自定义属性注册。
    pub properties: Vec<OwnedLoweredProperty>,
    /// 本表引用到的 Tailwind 4.3.5 官方内置 `@keyframes`（按需附带 `spin`/`ping`/`pulse`/`bounce`）。
    pub keyframes: Vec<OwnedLoweredKeyframes>,
    /// 本表引用到的最小 Tailwind 主题默认值列表。
    pub theme_defaults: Vec<(String, String)>,
    /// 同变体集合下的类冲突告警。
    pub conflicts: Vec<ClassConflictWarning>,
    /// 未识别为合法 Tailwind 工具的输入类名（如 `css!` hook 或 `group`/`peer` 标记）。
    pub unknown: Vec<String>,
}

/// 传递展开 `CompiledSheet` 主题默认值时的最大变量数上限，防止病态自引用链无限扩展。
const MAX_COLLECTED_THEME_DEFAULTS: usize = 512;

/// 返回钉住的 Tailwind 4.3.5 全量默认 `@theme` 变量表（只读共享，首次调用初始化一次）。
#[must_use]
pub fn default_theme_vars() -> Arc<ThemeVars> {
    static DEFAULT_VARS: OnceLock<Arc<ThemeVars>> = OnceLock::new();
    Arc::clone(DEFAULT_VARS.get_or_init(|| {
        let mut vars = ThemeVars::new();
        for var in crate::tables::theme::variables() {
            let _ = vars.insert(var.name, var.value);
        }
        Arc::new(vars)
    }))
}

pub use zenui_style::is_builtin_marker_class;

fn zenui_semantic_color_pairs() -> &'static [(String, String)] {
    static PAIRS: OnceLock<Vec<(String, String)>> = OnceLock::new();
    PAIRS.get_or_init(|| {
        let light = Theme::light();
        let mut out = Vec::with_capacity(ZENUI_COLOR_TOKENS.len());
        for &(token, var_name) in ZENUI_COLOR_TOKENS {
            if let Ok([r, g, b, a]) = light.color(token) {
                let css = if a == 255 {
                    format!("rgb({r}, {g}, {b})")
                } else {
                    format!("rgb({r} {g} {b} / {})", f64::from(a) / 255.0)
                };
                out.push((var_name.to_owned(), css));
            }
        }
        // 注册 `--radius` 与派生 `--radius-*`（ZenUI / shadcn 基线 10px = 0.625rem）、
        // 控件圆角 `--radius-control`、焦点环宽度 `--focus-ring-width` / `--ring-width-focus`
        // 以及 shadcn 常用动效变量，使工具类下沉为 `var(--...)` 并响应运行期 `Theme` 覆写。
        out.push(("--radius".to_owned(), "10px".to_owned()));
        out.push(("--radius-none".to_owned(), "0px".to_owned()));
        out.push((
            "--radius-sm".to_owned(),
            "calc(var(--radius) * 0.6)".to_owned(),
        ));
        out.push((
            "--radius-md".to_owned(),
            "calc(var(--radius) * 0.8)".to_owned(),
        ));
        out.push(("--radius-lg".to_owned(), "var(--radius)".to_owned()));
        out.push((
            "--radius-xl".to_owned(),
            "calc(var(--radius) * 1.4)".to_owned(),
        ));
        out.push((
            "--radius-2xl".to_owned(),
            "calc(var(--radius) * 1.8)".to_owned(),
        ));
        out.push((
            "--radius-3xl".to_owned(),
            "calc(var(--radius) * 2.2)".to_owned(),
        ));
        out.push((
            "--radius-4xl".to_owned(),
            "calc(var(--radius) * 2.6)".to_owned(),
        ));
        out.push((
            "--radius-full".to_owned(),
            "calc(infinity * 1px)".to_owned(),
        ));
        out.push(("--radius-control".to_owned(), "var(--radius-lg)".to_owned()));
        out.push(("--focus-ring-width".to_owned(), "3px".to_owned()));
        out.push((
            "--ring-width-focus".to_owned(),
            "var(--focus-ring-width)".to_owned(),
        ));
        out.push((
            "--animate-accordion-down".to_owned(),
            "accordion-down 0.2s ease-out".to_owned(),
        ));
        out.push((
            "--animate-accordion-up".to_owned(),
            "accordion-up 0.2s ease-out".to_owned(),
        ));
        out.push((
            "--animate-caret-blink".to_owned(),
            "caret-blink 1.25s ease-out infinite".to_owned(),
        ));
        out
    })
}

fn extract_var_refs(raw: &str, out: &mut Vec<String>) {
    let Ok(tokens) = tokenize(raw) else {
        return;
    };
    let mut i = 0;
    while i < tokens.len() {
        if let CssToken::Function(ref fname) = tokens[i].token
            && fname.eq_ignore_ascii_case("var")
        {
            let mut j = i + 1;
            while j < tokens.len() && matches!(tokens[j].token, CssToken::Whitespace) {
                j += 1;
            }
            if j < tokens.len()
                && let CssToken::Ident(ref name) = tokens[j].token
                && PropertyId::is_valid_custom_name(name)
            {
                out.push(name.clone());
            }
        }
        i += 1;
    }
}

impl DesignSystem {
    /// 构造带 ZenUI 全部语义颜色令牌（`--color-background`、`--color-primary`、`--color-card` 等
    /// 52 项）的 Tailwind 4.3.5 设计系统。
    ///
    /// 全部语义色均以常规 `@theme` 覆写方式注册，因此工具类（如 `bg-primary`、`bg-primary/50`、
    /// `text-muted-foreground`、`border-border`）保留符号引用 `var(--color-*)`，由 `Resolve`
    /// 阶段按实时 [`Theme`] 求解。
    #[must_use]
    pub fn zenui() -> Self {
        let pairs = zenui_semantic_color_pairs();
        let refs: Vec<(&str, &str)> = pairs
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let mut ds = Self::with_theme_overrides(&refs);
        // ZenUI 语义色（`ZENUI_COLOR_TOKENS`）必须在运行期由 `Theme`（或作者声明）提供，
        // 绝不能把 `Theme::light()` 烘焙进 `CompiledSheet::theme_defaults` 掩盖不完整自定义主题的缺失令牌错误。
        ds.omit_zenui_color_defaults = true;
        ds.enable_zenui_extensions = true;
        ds
    }

    /// 读取本设计系统主题表中指定自定义变量的原始值（若存在）。
    #[must_use]
    pub fn theme_var_value(&self, name: &str) -> Option<&str> {
        self.theme_lookup().get_var(name)
    }

    /// 收集指定 [`CompiledSheet`] 直接与传递引用到的全部本设计系统主题默认值（按变量名排序）。
    ///
    /// 返回的 `(name, value)` 对用于附加到 [`CompiledSheet::with_theme_defaults`]，仅作为低于作者声明、
    /// 继承值与 `Environment.theme_vars` 的最低优先级默认值。
    #[must_use]
    pub fn collect_theme_defaults_for_sheet(&self, sheet: &CompiledSheet) -> Vec<(String, String)> {
        let mut queue: VecDeque<String> = sheet.referenced_var_names().into_iter().collect();
        let mut visited: BTreeSet<String> = queue.iter().cloned().collect();
        let mut collected: BTreeMap<String, String> = BTreeMap::new();
        let mut nested = Vec::new();
        while let Some(name) = queue.pop_front() {
            if collected.len() >= MAX_COLLECTED_THEME_DEFAULTS {
                break;
            }
            if self.omit_zenui_color_defaults && color_token_from_css_var(&name).is_some() {
                continue;
            }
            let Some(val) = self.theme_lookup().get_var(&name) else {
                continue;
            };
            collected.insert(name, val.to_owned());
            nested.clear();
            extract_var_refs(val, &mut nested);
            for dep in nested.drain(..) {
                if visited.insert(dep.clone()) {
                    queue.push_back(dep);
                }
            }
        }
        collected.into_iter().collect()
    }

    /// 先按 [`CapabilityMatrix`] 校验并下沉候选类名，再按需附加表内引用到的 Tailwind 主题默认值。
    ///
    /// # Errors
    ///
    /// 候选违反能力矩阵时返回 [`LowerError::Capability`]；下沉或主题默认值驻留失败时返回
    /// [`LowerError::Parse`]。
    pub fn lower_candidates_with_defaults(
        &mut self,
        classes: &[&str],
        matrix: CapabilityMatrix,
    ) -> Result<LoweredSheet, LowerError> {
        match self.lower_candidates_with_defaults_validated(classes, matrix, |_| true)? {
            Ok(lowered) => Ok(lowered),
            Err(_) => unreachable!("unconditional predicate accepts every unknown token"),
        }
    }

    /// 先按 [`CapabilityMatrix`] 校验候选类名，并在向全局属性/值/样式表池写入任何条目之前
    /// 用 `is_allowed_unknown` 判定未识别类名；存在未放行类名时零污染返回 `Ok(Err(disallowed))`。
    ///
    /// # Errors
    ///
    /// 候选违反能力矩阵时返回 [`LowerError::Capability`]；下沉或主题默认值驻留失败时返回
    /// [`LowerError::Parse`]。
    pub fn lower_candidates_with_defaults_validated(
        &mut self,
        classes: &[&str],
        matrix: CapabilityMatrix,
        is_allowed_unknown: impl Fn(&str) -> bool,
    ) -> Result<Result<LoweredSheet, Vec<String>>, LowerError> {
        let mut lowered =
            match self.lower_candidates_checked_validated(classes, matrix, is_allowed_unknown)? {
                Ok(lowered) => lowered,
                Err(disallowed) => return Ok(Err(disallowed)),
            };
        let defaults = self.collect_theme_defaults_for_sheet(&lowered.sheet);
        if !defaults.is_empty() {
            let pairs: Vec<(&str, &str)> = defaults
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            lowered.sheet = lowered.sheet.with_theme_defaults(&pairs)?;
        }
        Ok(Ok(lowered))
    }

    /// 先按 [`CapabilityMatrix`] 校验并下沉候选类名，返回供编译期宏发射
    /// `Sheet::interned_lowered_class` 的完整静态规格（规则、`@property`、主题默认值、冲突与未知类名）。
    ///
    /// # Errors
    ///
    /// 候选违反能力矩阵或下沉/构建失败时返回 [`LowerError`]。
    pub fn lower_candidates_static_spec(
        &mut self,
        classes: &[&str],
        matrix: CapabilityMatrix,
    ) -> Result<LoweredStaticSpec, LowerError> {
        match self.lower_candidates_static_spec_validated(classes, matrix, |_| true)? {
            Ok(spec) => Ok(spec),
            Err(_) => unreachable!("unconditional predicate accepts every unknown token"),
        }
    }

    /// 先按 [`CapabilityMatrix`] 校验候选类名，并在向全局属性/值池写入任何条目之前用
    /// `is_allowed_unknown` 过滤未识别类名；存在未放行类名时零污染返回 `Ok(Err(disallowed))`。
    ///
    /// # Errors
    ///
    /// 候选违反能力矩阵或下沉/构建失败时返回 [`LowerError`]。
    pub fn lower_candidates_static_spec_validated(
        &mut self,
        classes: &[&str],
        matrix: CapabilityMatrix,
        is_allowed_unknown: impl Fn(&str) -> bool,
    ) -> Result<Result<LoweredStaticSpec, Vec<String>>, LowerError> {
        let (lowered, recorded) =
            match self.lower_candidates_recorded_validated(classes, matrix, is_allowed_unknown)? {
                Ok(pair) => pair,
                Err(disallowed) => return Ok(Err(disallowed)),
            };
        let theme_defaults = self.collect_theme_defaults_for_sheet(&lowered.sheet);
        Ok(Ok(LoweredStaticSpec {
            rules: recorded.rules,
            properties: recorded.properties,
            keyframes: recorded.keyframes,
            theme_defaults,
            conflicts: lowered.conflicts,
            unknown: lowered.unknown,
        }))
    }
}
