//! 宿主机 Tailwind 4.3.5 + `CapabilityMatrix::CURRENT` + `Resolve` 全量校验器。
//!
//! 仅在启用 `validate-css` feature（默认开启，供 `zenui` CLI 与测试使用）时编译，
//! 确保全部 5 套官方风格预设与用户自定义 `.css` 的每一条 `.cn-*` 规则在落盘前均通过
//! ZenUI 级联能力矩阵与无头求值校验。

use std::collections::BTreeSet;
use std::sync::Arc;

use zenui_style::cascade::{
    CapabilityMatrix, ColorSchemePref, CompiledSheet, ComputedStyle, Environment, Facts,
    ForcedColorsPref, Inherited, NodeFacts, Resolve, StyleLayers,
};
use zenui_style::theme::Theme;
use zenui_tailwind::utility::DesignSystem;

use crate::style_map::{StyleMap, split_whitespace_aware};

/// 校验给定风格表中指定钩子集合是否全部通过 `DesignSystem::zenui()` 与 `CapabilityMatrix::CURRENT`。
///
/// # Errors
///
/// 钩子缺失、包含 `CapabilityMatrix::CURRENT` 拒绝的候选或下沉 CSS 解析失败时返回错误列表。
pub fn validate_style_subset(
    style_map: &StyleMap,
    hooks: &BTreeSet<String>,
) -> Result<usize, String> {
    let mut ds = DesignSystem::zenui();
    let mut errors = Vec::new();
    let mut checked = 0usize;

    for hook in hooks {
        let Some(classes) = style_map.get(hook) else {
            errors.push(format!("风格 `{}` 缺少钩子 `.{hook}`", style_map.name));
            continue;
        };
        let tokens = match split_whitespace_aware(hook, classes) {
            Ok(tokens) => tokens,
            Err(err) => {
                errors.push(format!(
                    "风格 `{}` 的 `.{hook}` 词法错误：{err}",
                    style_map.name
                ));
                continue;
            }
        };
        if let Err(err) = ds.lower_candidates_checked(&tokens, CapabilityMatrix::CURRENT) {
            errors.push(format!(
                "风格 `{}` 的 `.{hook}` 未通过 CURRENT 校验：{err}",
                style_map.name
            ));
        } else {
            checked += 1;
        }
    }

    if errors.is_empty() {
        Ok(checked)
    } else {
        Err(errors.join("\n"))
    }
}

/// 校验风格表内全部钩子在浅色、暗色与高对比度环境下的完整 `Resolve::resolve_layers` 无头求值。
///
/// # Errors
///
/// 任一钩子无法下沉或求值时返回错误摘要。
pub fn validate_and_resolve_all(style_map: &StyleMap) -> Result<usize, String> {
    let mut ds = DesignSystem::zenui();
    let light = themed_env(
        Theme::light(),
        ColorSchemePref::Light,
        ForcedColorsPref::None,
    );
    let dark = themed_env(Theme::dark(), ColorSchemePref::Dark, ForcedColorsPref::None);
    let hc = themed_env(
        Theme::light(),
        ColorSchemePref::Light,
        ForcedColorsPref::Active,
    );

    let mut errors = Vec::new();
    let mut resolved_count = 0usize;

    for (hook, classes) in &style_map.hooks {
        let tokens = match split_whitespace_aware(hook, classes) {
            Ok(tokens) => tokens,
            Err(err) => {
                errors.push(format!(
                    "风格 `{}` 的 `.{hook}` 词法错误：{err}",
                    style_map.name
                ));
                continue;
            }
        };
        let lowered = match ds.lower_candidates_checked(&tokens, CapabilityMatrix::CURRENT) {
            Ok(lowered) => lowered,
            Err(err) => {
                errors.push(format!(
                    "风格 `{}` 的 `.{hook}` 下沉失败：{err}",
                    style_map.name
                ));
                continue;
            }
        };
        for (mode, env) in [("light", &light), ("dark", &dark), ("forced-colors", &hc)] {
            if let Err(err) = resolve_compiled_sheet(&lowered.sheet, &tokens, env) {
                errors.push(format!(
                    "风格 `{}` 的 `.{hook}` 在 `{mode}` 下求值失败：{err}",
                    style_map.name
                ));
            }
        }
        resolved_count += 1;
    }

    if errors.is_empty() {
        Ok(resolved_count)
    } else {
        Err(errors.join("\n"))
    }
}

fn themed_env(theme: Theme, scheme: ColorSchemePref, forced: ForcedColorsPref) -> Environment {
    let mut env = Environment::new();
    env.theme_vars = Arc::new(theme.to_cascade_theme_vars());
    env.color_scheme = scheme;
    env.forced_colors = forced;
    env
}

fn resolve_compiled_sheet(
    sheet: &CompiledSheet,
    tokens: &[&str],
    env: &Environment,
) -> Result<ComputedStyle, String> {
    let layers = StyleLayers {
        components: &[sheet],
        ..StyleLayers::EMPTY
    };
    let mut node = NodeFacts::new("view");
    for &tok in tokens {
        node = node.with_class(tok);
    }
    Resolve::resolve_layers(
        &layers,
        &Facts::standalone(node),
        &Inherited::root(env),
        None,
        env,
    )
    .map_err(|err| format!("Resolve 失败：{err}"))
}
