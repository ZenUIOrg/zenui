//! 单源 `shadcn` 注册表同步与漂移校验（`generate-shadcn` / `check-shadcn-sync`）。
//!
//! 复用 `zenui-cli`（`default-features = false`）的单一转换内核：
//! - `generate-shadcn`：从 `registry/components/*.rs` + `registry/styles/style-nova.css` +
//!   `registry/styles/zenui-adapt.toml` 重新生成全部 27 份 `crates/shadcn/src/<module>.rs`；
//! - `check-shadcn-sync`：只读校验 `crates/shadcn/src/` 与单源注册表字节级一致、无孤儿组件文件，
//!   且全部 5 套官方风格预设（`nova`/`vega`/`maia`/`lyra`/`mira`）完整覆盖相同 `cn-*` 钩子集合。

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use zenui_cli::add::load_style_map;
use zenui_cli::manifest::RegistryManifest;
use zenui_cli::transform::{collect_template_hooks, expand_for_shadcn_crate};

use crate::metadata::{self, Workspace};

/// 从单源注册表重新生成全部 `crates/shadcn/src/<module>.rs`。
pub fn generate() -> Result<(), String> {
    let workspace = metadata::load()?;
    let reg_dir = workspace.root.join("registry");
    let shadcn_src = workspace.root.join("crates/shadcn/src");
    let manifest = RegistryManifest::load(&reg_dir)?;
    let style_map = load_style_map(&manifest, &reg_dir, &manifest.default_style)?;

    let mut written = 0usize;
    for comp in &manifest.components {
        let tpl_path = reg_dir.join(&comp.file);
        let template = fs::read_to_string(&tpl_path)
            .map_err(|err| format!("无法读取模板 {}：{err}", tpl_path.display()))?;
        let rendered = expand_for_shadcn_crate(&template, &style_map)
            .map_err(|err| format!("展开 `{}` 失败：{err}", comp.name))?;
        let dest = shadcn_src.join(format!("{}.rs", comp.module));
        fs::write(&dest, rendered.as_bytes())
            .map_err(|err| format!("无法写入 {}：{err}", dest.display()))?;
        written += 1;
    }

    println!(
        "generate-shadcn：已按 `{}` 风格从单源注册表同步 {written} 个组件至 crates/shadcn/src/",
        style_map.name
    );
    Ok(())
}

/// 独立命令入口：只读校验单源 `registry/` 与 `crates/shadcn/src/` 零漂移。
pub fn check_command() -> Result<(), String> {
    let workspace = metadata::load()?;
    match check(&workspace) {
        Ok(note) => {
            println!("{note}");
            Ok(())
        }
        Err(violations) => {
            for violation in &violations {
                eprintln!("检查失败：{violation}");
            }
            Err(format!(
                "{} 项 shadcn 注册表同步检查未通过",
                violations.len()
            ))
        }
    }
}

/// 供 `check-architecture` 与 `check-shadcn-sync` 共用的只读同步校验。
pub fn check(workspace: &Workspace) -> Result<String, Vec<String>> {
    let reg_dir = workspace.root.join("registry");
    let shadcn_src = workspace.root.join("crates/shadcn/src");
    let manifest = match RegistryManifest::load(&reg_dir) {
        Ok(m) => m,
        Err(err) => return Err(vec![format!("shadcn 注册表：{err}")]),
    };

    let mut violations = Vec::new();
    let default_style = match load_style_map(&manifest, &reg_dir, &manifest.default_style) {
        Ok(map) => map,
        Err(err) => return Err(vec![format!("shadcn 注册表：{err}")]),
    };

    let mut expected_files = BTreeSet::new();
    let mut all_template_hooks = BTreeSet::new();

    for comp in &manifest.components {
        let filename = format!("{}.rs", comp.module);
        expected_files.insert(filename.clone());

        let tpl_path = reg_dir.join(&comp.file);
        let template = match fs::read_to_string(&tpl_path) {
            Ok(text) => text,
            Err(err) => {
                violations.push(format!("shadcn 注册表：缺少模板 {}（{err}）", comp.file));
                continue;
            }
        };

        let tpl_hooks = collect_template_hooks(&template);
        let manifest_hooks: BTreeSet<String> = comp.hooks.iter().cloned().collect();
        if tpl_hooks != manifest_hooks {
            violations.push(format!(
                "shadcn 注册表：`{}` 的 registry.json hooks 与模板实际引用的 cn-* 集合不一致",
                comp.name
            ));
        }
        all_template_hooks.extend(tpl_hooks);

        let expected = match expand_for_shadcn_crate(&template, &default_style) {
            Ok(text) => text,
            Err(err) => {
                violations.push(format!("shadcn 注册表：展开 `{}` 失败：{err}", comp.name));
                continue;
            }
        };
        let actual_path = shadcn_src.join(&filename);
        let actual = match fs::read_to_string(&actual_path) {
            Ok(text) => text.replace("\r\n", "\n"),
            Err(err) => {
                violations.push(format!(
                    "shadcn 注册表：缺少托管源码 crates/shadcn/src/{filename}（{err}）"
                ));
                continue;
            }
        };
        if actual != expected {
            violations.push(format!(
                "shadcn 注册表漂移：crates/shadcn/src/{filename} 与 registry/{} + style-{}.css 不一致；请先修改单源注册表并运行 `cargo run -p xtask --locked -- generate-shadcn`",
                comp.file, manifest.default_style
            ));
        }
    }

    // 检查 crates/shadcn/src/ 是否存在未登记在 registry.json 的孤儿组件文件。
    check_no_orphan_files(&shadcn_src, &expected_files, &mut violations);

    // 检查 registry.json 与 zenui-shadcn / zenui Cargo features 1:1 对齐。
    check_manifest_feature_parity(workspace, &manifest, &mut violations);

    // 校验全部内建风格预设的 `.cn-*` 钩子集合完全一致（无缺漏、无死钩子）。
    for style in &manifest.styles {
        match load_style_map(&manifest, &reg_dir, style) {
            Ok(map) => {
                let defined: BTreeSet<String> = map.hooks.keys().cloned().collect();
                for missing in all_template_hooks.difference(&defined) {
                    violations.push(format!(
                        "shadcn 注册表：registry/styles/style-{style}.css 缺少钩子 `.{missing}`"
                    ));
                }
                for extra in defined.difference(&all_template_hooks) {
                    violations.push(format!(
                        "shadcn 注册表：registry/styles/style-{style}.css 包含未使用的孤儿钩子 `.{extra}`"
                    ));
                }
            }
            Err(err) => violations.push(format!("shadcn 注册表：{err}")),
        }
    }

    if violations.is_empty() {
        Ok(format!(
            "shadcn 注册表同步：{} 个组件与 crates/shadcn/src/ 字节级一致，{} 套风格预设（{} 个 cn-* 钩子）零漂移",
            manifest.components.len(),
            manifest.styles.len(),
            all_template_hooks.len()
        ))
    } else {
        Err(violations)
    }
}

fn check_no_orphan_files(
    shadcn_src: &Path,
    expected_files: &BTreeSet<String>,
    violations: &mut Vec<String>,
) {
    let entries = match fs::read_dir(shadcn_src) {
        Ok(entries) => entries,
        Err(err) => {
            violations.push(format!(
                "shadcn 注册表：无法读取 {}（{err}）",
                shadcn_src.display()
            ));
            return;
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("rs") {
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if matches!(name, "lib.rs" | "theme_presets_tests.rs") {
            continue;
        }
        if !expected_files.contains(name) {
            violations.push(format!(
                "shadcn 注册表：crates/shadcn/src/{name} 未登记在 registry/registry.json 中"
            ));
        }
    }
}

fn check_manifest_feature_parity(
    workspace: &Workspace,
    manifest: &RegistryManifest,
    violations: &mut Vec<String>,
) {
    let Some(shadcn_pkg) = workspace.package("zenui-shadcn") else {
        violations.push("shadcn 注册表：workspace 缺少 zenui-shadcn".to_owned());
        return;
    };
    let Some(facade_pkg) = workspace.package("zenui") else {
        violations.push("shadcn 注册表：workspace 缺少 zenui".to_owned());
        return;
    };

    let manifest_names: BTreeSet<&str> = manifest
        .components
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();

    for comp in &manifest.components {
        if !shadcn_pkg.features.contains_key(&comp.name) {
            violations.push(format!(
                "shadcn 注册表：crates/shadcn/Cargo.toml 缺少组件特性 `{}`",
                comp.name
            ));
        }
        let facade_feat = format!("shadcn-{}", comp.name);
        if !facade_pkg.features.contains_key(&facade_feat) {
            violations.push(format!(
                "shadcn 注册表：crates/zenui/Cargo.toml 缺少转发特性 `{facade_feat}`"
            ));
        }
        for ui_feat in &comp.ui_features {
            if !facade_pkg.features.contains_key(ui_feat) {
                violations.push(format!(
                    "shadcn 注册表：组件 `{}` 声明的 ui_features `{ui_feat}` 未在 crates/zenui/Cargo.toml 中定义",
                    comp.name
                ));
            }
        }
    }

    for feat in shadcn_pkg.features.keys() {
        if matches!(feat.as_str(), "default" | "all" | "zenui-ui") {
            continue;
        }
        if !manifest_names.contains(feat.as_str()) {
            violations.push(format!(
                "shadcn 注册表：crates/shadcn/Cargo.toml 包含未在 registry/registry.json 登记的特性 `{feat}`"
            ));
        }
    }
}
