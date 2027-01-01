//! `zenui add` 拷贝模式（Mode B）落盘与 `mod.rs` 幂等维护。

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::manifest::RegistryManifest;
use crate::style_map::{AdaptRules, StyleMap};
use crate::transform::expand_for_copy_in;

/// `zenui add` 的运行选项。
#[derive(Clone, Debug)]
pub struct AddOptions {
    /// 注册表根目录（包含 `registry.json`、`components/`、`styles/`）。
    pub registry_dir: PathBuf,
    /// 输出目录（默认 `src/components/ui`）。
    pub out_dir: PathBuf,
    /// 风格预设名（`nova`/`vega`/`maia`/`lyra`/`mira`）或自定义 `.css` 文件路径。
    pub style: String,
    /// 用户请求的组件名列表。
    pub components: Vec<String>,
    /// 演习模式：不写磁盘，仅计算文件列表、校验样式并返回报告。
    pub dry_run: bool,
    /// 是否覆盖已存在的目标 `.rs` 文件（默认不覆盖以保护用户自定义修改）。
    pub overwrite: bool,
    /// 是否在写入前通过 `DesignSystem::zenui()` + `CapabilityMatrix::CURRENT` 校验所选样式。
    pub validate_css: bool,
}

/// 一次 `add_components` 调用的确定性输出报告。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddReport {
    /// 最终使用的风格名。
    pub style_name: String,
    /// 按依赖拓扑序解析出的完整组件名列表。
    pub resolved_components: Vec<String>,
    /// 写入（或在 `dry_run` 下计划写入）的组件源码路径。
    pub written_files: Vec<PathBuf>,
    /// 因目标已存在且未开启 `overwrite` 而跳过的路径。
    pub skipped_files: Vec<PathBuf>,
    /// 生成或更新的 `mod.rs` 路径（`dry_run` 同样报告目标路径）。
    pub mod_file: PathBuf,
    /// 拷贝模式在应用 `Cargo.toml` 中需要开启的最小 `zenui` 无样式特性集合（不含 `shadcn-*`）。
    pub ui_features: Vec<String>,
}

/// 按名称或自定义 `.css` 路径加载风格映射表。
///
/// 当 `style` 指向自定义 `.css` 文件时，以注册表默认风格（`nova`）为底座叠加自定义文件，
/// 允许用户仅覆写少量 `.cn-*` 钩子即可定制局部组件，同时自动应用 `zenui-adapt.toml`。
///
/// # Errors
///
/// 预设不存在、自定义 `.css` 文件读取失败或 CSS 语法非法时返回错误。
pub fn load_style_map(
    manifest: &RegistryManifest,
    registry_dir: &Path,
    style: &str,
) -> Result<StyleMap, String> {
    let adapt = AdaptRules::load(&manifest.adapt_path(registry_dir))?;
    let trimmed = style.trim();
    if trimmed.is_empty() {
        return Err("`--style` 不能为空".to_owned());
    }
    let normalized = trimmed.to_ascii_lowercase();
    if manifest.styles.iter().any(|s| s == &normalized) {
        let css_path = manifest.style_css_path(registry_dir, &normalized);
        return StyleMap::load(normalized, &css_path, &adapt);
    }

    let custom_path = Path::new(trimmed);
    if custom_path.is_file() {
        let base_path = manifest.style_css_path(registry_dir, &manifest.default_style);
        let base = StyleMap::load(&manifest.default_style, &base_path, &adapt)?;
        let custom_name = custom_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("custom")
            .to_owned();
        let overrides = StyleMap::load(&custom_name, custom_path, &adapt)?;
        return Ok(base.with_overrides(&overrides, custom_name));
    }

    Err(format!(
        "未知风格 `{trimmed}`：既不是内建预设（{}），也不是可读的 `.css` 文件路径",
        manifest.styles.join(", ")
    ))
}

/// 执行 `zenui add` 拷贝模式安装，并可选进行宿主机 Tailwind/CURRENT 校验。
///
/// # Errors
///
/// 清单/风格加载失败、样式未通过 `CapabilityMatrix::CURRENT` 校验、模板缺失或文件写入失败时返回错误。
pub fn add_components(options: &AddOptions) -> Result<AddReport, String> {
    let manifest = RegistryManifest::load(&options.registry_dir)?;
    let selection = manifest.resolve_closure(&options.components)?;
    let style_map = load_style_map(&manifest, &options.registry_dir, &options.style)?;

    #[cfg(feature = "validate-css")]
    if options.validate_css {
        let mut needed_hooks = BTreeSet::new();
        for comp in &selection.components {
            for hook in &comp.hooks {
                needed_hooks.insert(hook.clone());
            }
        }
        crate::validate::validate_style_subset(&style_map, &needed_hooks)?;
    }
    #[cfg(not(feature = "validate-css"))]
    if options.validate_css {
        return Err(
            "已请求样式校验（validate_css = true），但当前 `zenui-cli` 未启用 `validate-css` feature"
                .to_owned(),
        );
    }

    let all_sibling_modules: Vec<&str> = manifest
        .components
        .iter()
        .map(|entry| entry.module.as_str())
        .collect();

    let mut rendered_files = Vec::with_capacity(selection.components.len());
    for comp in &selection.components {
        let tpl_path = options.registry_dir.join(&comp.file);
        let template = fs::read_to_string(&tpl_path)
            .map_err(|err| format!("无法读取组件模板 {}：{err}", tpl_path.display()))?;
        let rendered = expand_for_copy_in(&template, &style_map, &all_sibling_modules)
            .map_err(|err| format!("展开组件 `{}` 失败：{err}", comp.name))?;
        let dest = options.out_dir.join(format!("{}.rs", comp.module));
        rendered_files.push((comp.module.clone(), dest, rendered));
    }

    let mut written_files = Vec::new();
    let mut skipped_files = Vec::new();
    let mut modules_for_mod_rs = BTreeSet::new();

    if !options.dry_run {
        fs::create_dir_all(&options.out_dir)
            .map_err(|err| format!("无法创建输出目录 {}：{err}", options.out_dir.display()))?;
    }

    for (module, dest, content) in rendered_files {
        modules_for_mod_rs.insert(module);
        if dest.symlink_metadata().is_ok() && !options.overwrite {
            skipped_files.push(dest);
            continue;
        }
        if !options.dry_run {
            fs::write(&dest, content.as_bytes())
                .map_err(|err| format!("无法写入 {}：{err}", dest.display()))?;
        }
        written_files.push(dest);
    }

    let mod_file = options.out_dir.join("mod.rs");
    if !options.dry_run {
        update_mod_rs(&mod_file, &modules_for_mod_rs)?;
    }

    Ok(AddReport {
        style_name: style_map.name,
        resolved_components: selection
            .components
            .into_iter()
            .map(|entry| entry.name)
            .collect(),
        written_files,
        skipped_files,
        mod_file,
        ui_features: selection.ui_features,
    })
}

fn update_mod_rs(mod_file: &Path, modules: &BTreeSet<String>) -> Result<(), String> {
    let existing = if mod_file.is_file() {
        fs::read_to_string(mod_file)
            .map_err(|err| format!("无法读取 {}：{err}", mod_file.display()))?
            .replace("\r\n", "\n")
    } else {
        "//! 由 `zenui add` 拷贝生成的本地拥有组件模块。\n".to_owned()
    };

    let mut output = existing;
    if !output.ends_with('\n') {
        output.push('\n');
    }
    for module in modules {
        if !has_top_level_mod_decl(&output, module) {
            output.push_str(&format!("pub mod {module};\n"));
        }
    }

    fs::write(mod_file, output.as_bytes())
        .map_err(|err| format!("无法写入 {}：{err}", mod_file.display()))
}

/// 在顶层花括号深度（跳过注释、字符串与嵌套块，如 `#[cfg(test)] mod tests { ... }`）
/// 检测 `mod.rs` 是否已声明 `[pub[(...)]] mod <module>`（以 `;` 或 `{` 结尾）。
fn has_top_level_mod_decl(source: &str, module: &str) -> bool {
    let bytes = source.as_bytes();
    let mut i = 0usize;
    let mut brace_depth = 0usize;
    let mut block_comment_depth = 0usize;

    while i < bytes.len() {
        // 块注释（支持 Rust 嵌套块注释）
        if block_comment_depth > 0 {
            if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                block_comment_depth += 1;
                i += 2;
            } else if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                block_comment_depth -= 1;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            block_comment_depth = 1;
            i += 2;
            continue;
        }
        // 行注释
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // 字符/字节字面量（如 `'"'`、`'\''`），避免误伤后续引号配对
        if bytes[i] == b'\''
            && let Some(&next) = bytes.get(i + 1)
        {
            if next == b'\\' {
                let mut k = i + 2;
                while k < bytes.len() && k < i + 12 && bytes[k] != b'\n' {
                    if bytes[k] == b'\'' {
                        i = k + 1;
                        break;
                    }
                    k += 1;
                }
                if k < bytes.len() && bytes.get(k) == Some(&b'\'') {
                    continue;
                }
            } else if next != b'\'' && next != b'\n' {
                let width = if next < 0x80 {
                    1
                } else if next & 0xE0 == 0xC0 {
                    2
                } else if next & 0xF0 == 0xE0 {
                    3
                } else {
                    4
                };
                if bytes.get(i + 1 + width) == Some(&b'\'') {
                    i = i + 2 + width;
                    continue;
                }
            }
        }
        // 普通字符串字面量
        if bytes[i] == b'"' {
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if bytes[i] == b'{' {
            brace_depth += 1;
            i += 1;
            continue;
        }
        if bytes[i] == b'}' {
            brace_depth = brace_depth.saturating_sub(1);
            i += 1;
            continue;
        }

        if brace_depth == 0
            && bytes[i..].starts_with(b"mod")
            && (i == 0 || !is_ascii_ident_byte(bytes[i - 1]))
            && bytes.get(i + 3).is_some_and(u8::is_ascii_whitespace)
        {
            let mut j = i + 3;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let name_start = j;
            while j < bytes.len() && is_ascii_ident_byte(bytes[j]) {
                j += 1;
            }
            let found = &source[name_start..j];
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if found == module && matches!(bytes.get(j), Some(b';' | b'{')) {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn is_ascii_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// 格式化 `Cargo.toml` 最小特性依赖建议（零 `zenui-shadcn`）。
#[must_use]
pub fn format_cargo_dependency_hint(ui_features: &[String]) -> String {
    if ui_features.is_empty() {
        "zenui = { version = \"0.1\", default-features = false }  # 纯结构组件，零 ui/shadcn/behavior 依赖".to_owned()
    } else {
        let quoted: Vec<String> = ui_features.iter().map(|f| format!("\"{f}\"")).collect();
        format!(
            "zenui = {{ version = \"0.1\", default-features = false, features = [{}] }}",
            quoted.join(", ")
        )
    }
}
