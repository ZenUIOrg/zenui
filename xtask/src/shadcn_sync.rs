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

    // 检查 crates/shadcn/src/ 与 registry/components/ 是否存在未登记的孤儿文件。
    check_no_orphan_files(&shadcn_src, &expected_files, &mut violations);
    check_no_orphan_registry_templates(&reg_dir, &manifest, &mut violations);

    // 检查 registry.json 与 zenui-shadcn / zenui Cargo features 及依赖边 1:1 对齐。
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
    check_no_orphan_files_in_dir(shadcn_src, shadcn_src, expected_files, violations);
}

fn check_no_orphan_files_in_dir(
    root: &Path,
    dir: &Path,
    expected_files: &BTreeSet<String>,
    violations: &mut Vec<String>,
) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) => {
            violations.push(format!(
                "shadcn 注册表：无法读取 {}（{err}）",
                dir.display()
            ));
            return;
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            violations.push(format!(
                "shadcn 注册表：crates/shadcn/src/ 不允许包含符号链接 {}",
                path.display()
            ));
            continue;
        }
        if meta.is_dir() {
            check_no_orphan_files_in_dir(root, &path, expected_files, violations);
            continue;
        }
        if path.extension().and_then(|s| s.to_str()) != Some("rs") {
            continue;
        }
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if matches!(rel_str.as_str(), "lib.rs" | "theme_presets_tests.rs") {
            continue;
        }
        if !expected_files.contains(&rel_str) {
            violations.push(format!(
                "shadcn 注册表：crates/shadcn/src/{rel_str} 未登记在 registry/registry.json 中"
            ));
        }
    }
}

fn check_no_orphan_registry_templates(
    reg_dir: &Path,
    manifest: &RegistryManifest,
    violations: &mut Vec<String>,
) {
    let components_dir = reg_dir.join("components");
    let expected_templates: BTreeSet<String> = manifest
        .components
        .iter()
        .map(|entry| entry.file.replace('\\', "/"))
        .collect();
    check_no_orphan_registry_templates_in_dir(
        reg_dir,
        &components_dir,
        &expected_templates,
        violations,
    );
}

fn check_no_orphan_registry_templates_in_dir(
    reg_dir: &Path,
    dir: &Path,
    expected_templates: &BTreeSet<String>,
    violations: &mut Vec<String>,
) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) => {
            violations.push(format!(
                "shadcn 注册表：无法读取 {}（{err}）",
                dir.display()
            ));
            return;
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            violations.push(format!(
                "shadcn 注册表：registry/components/ 不允许包含符号链接 {}",
                path.display()
            ));
            continue;
        }
        if meta.is_dir() {
            check_no_orphan_registry_templates_in_dir(
                reg_dir,
                &path,
                expected_templates,
                violations,
            );
            continue;
        }
        if path.extension().and_then(|s| s.to_str()) != Some("rs") {
            continue;
        }
        let Ok(rel) = path.strip_prefix(reg_dir) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if !expected_templates.contains(&rel_str) {
            violations.push(format!(
                "shadcn 注册表：registry/{rel_str} 未登记在 registry/registry.json 中"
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
        match shadcn_pkg.features.get(&comp.name) {
            None => {
                violations.push(format!(
                    "shadcn 注册表：crates/shadcn/Cargo.toml 缺少组件特性 `{}`",
                    comp.name
                ));
            }
            Some(direct_edges) => {
                for dep in &comp.shadcn_deps {
                    if !direct_edges.iter().any(|edge| edge == dep) {
                        violations.push(format!(
                            "shadcn 注册表：crates/shadcn/Cargo.toml 特性 `{}` 缺少 shadcn_deps 边 `{dep}`",
                            comp.name
                        ));
                    }
                }
                for edge in direct_edges {
                    if manifest_names.contains(edge.as_str())
                        && !comp.shadcn_deps.iter().any(|dep| dep == edge)
                    {
                        violations.push(format!(
                            "shadcn 注册表：crates/shadcn/Cargo.toml 特性 `{}` 声明了未登记在 registry.json shadcn_deps 中的依赖边 `{edge}`",
                            comp.name
                        ));
                    }
                }
                let (reaches_dep_ui, reached_ui_feats) =
                    collect_shadcn_ui_feature_closure(&shadcn_pkg.features, &comp.name);
                if comp.pure_structural {
                    if reaches_dep_ui || !reached_ui_feats.is_empty() {
                        violations.push(format!(
                            "shadcn 注册表：纯结构组件 `{}` 在 crates/shadcn/Cargo.toml 中不得拉入 zenui-ui（实际：{:?}）",
                            comp.name, reached_ui_feats
                        ));
                    }
                } else {
                    if !reaches_dep_ui {
                        violations.push(format!(
                            "shadcn 注册表：组件 `{}` 在 crates/shadcn/Cargo.toml 闭包中未启用 dep:zenui-ui",
                            comp.name
                        ));
                    }
                    let expected_ui_feats: BTreeSet<String> = comp
                        .ui_features
                        .iter()
                        .map(|f| map_facade_ui_feature_to_shadcn_edge(f))
                        .collect();
                    if reached_ui_feats != expected_ui_feats {
                        violations.push(format!(
                            "shadcn 注册表：组件 `{}` 的 crates/shadcn/Cargo.toml zenui-ui 特性闭包（{:?}）与 registry.json ui_features（{:?}）不一致",
                            comp.name, reached_ui_feats, expected_ui_feats
                        ));
                    }
                }
            }
        }

        let facade_feat = format!("shadcn-{}", comp.name);
        match facade_pkg.features.get(&facade_feat) {
            None => {
                violations.push(format!(
                    "shadcn 注册表：crates/zenui/Cargo.toml 缺少转发特性 `{facade_feat}`"
                ));
            }
            Some(edges) => {
                let target = format!("zenui-shadcn/{}", comp.name);
                let actual: BTreeSet<&str> = edges.iter().map(String::as_str).collect();
                let expected: BTreeSet<&str> = ["shadcn", target.as_str()].into_iter().collect();
                if actual != expected {
                    violations.push(format!(
                        "shadcn 注册表：crates/zenui/Cargo.toml `{facade_feat}` 必须精确转发 `[\"shadcn\", \"{target}\"]`（实际：{:?}）",
                        edges
                    ));
                }
            }
        }
        for ui_feat in &comp.ui_features {
            match facade_pkg.features.get(ui_feat) {
                None => {
                    violations.push(format!(
                        "shadcn 注册表：组件 `{}` 声明的 ui_features `{ui_feat}` 未在 crates/zenui/Cargo.toml 中定义",
                        comp.name
                    ));
                }
                Some(edges) => {
                    let expected_target = map_facade_ui_feature_to_shadcn_edge(ui_feat);
                    let actual: BTreeSet<&str> = edges.iter().map(String::as_str).collect();
                    let expected: BTreeSet<&str> =
                        ["ui", expected_target.as_str()].into_iter().collect();
                    if actual != expected {
                        violations.push(format!(
                            "shadcn 注册表：crates/zenui/Cargo.toml `{ui_feat}` 必须精确转发 `[\"ui\", \"{expected_target}\"]`（实际：{:?}）",
                            edges
                        ));
                    }
                }
            }
        }
    }

    match shadcn_pkg.features.get("all") {
        Some(all_edges) => {
            let actual_all: BTreeSet<&str> = all_edges.iter().map(String::as_str).collect();
            if actual_all != manifest_names {
                violations.push(
                    "shadcn 注册表：crates/shadcn/Cargo.toml `all` 特性集合与 registry.json 组件集合不一致"
                        .to_owned(),
                );
            }
        }
        None => {
            violations.push("shadcn 注册表：crates/shadcn/Cargo.toml 缺少 `all` 特性".to_owned())
        }
    }

    match facade_pkg.features.get("shadcn-all") {
        Some(edges)
            if edges.iter().any(|e| e == "shadcn")
                && edges.iter().any(|e| e == "zenui-shadcn/all") => {}
        _ => violations.push(
            "shadcn 注册表：crates/zenui/Cargo.toml `shadcn-all` 必须同时转发 `shadcn` 与 `zenui-shadcn/all`"
                .to_owned(),
        ),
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

    for feat in facade_pkg.features.keys() {
        if let Some(comp_name) = feat.strip_prefix("shadcn-")
            && comp_name != "all"
            && !manifest_names.contains(comp_name)
        {
            violations.push(format!(
                "shadcn 注册表：crates/zenui/Cargo.toml 包含未在 registry/registry.json 登记的转发特性 `{feat}`"
            ));
        }
    }
}

fn map_facade_ui_feature_to_shadcn_edge(facade_feat: &str) -> String {
    if facade_feat == "ui-prop" {
        "zenui-ui/_prop".to_owned()
    } else if let Some(rest) = facade_feat.strip_prefix("ui-") {
        format!("zenui-ui/{rest}")
    } else {
        facade_feat.to_owned()
    }
}

fn collect_shadcn_ui_feature_closure(
    features: &std::collections::BTreeMap<String, Vec<String>>,
    root: &str,
) -> (bool, BTreeSet<String>) {
    let mut visited = BTreeSet::new();
    let mut stack = vec![root.to_owned()];
    let mut reaches_dep_ui = false;
    let mut ui_feats = BTreeSet::new();
    while let Some(curr) = stack.pop() {
        if !visited.insert(curr.clone()) {
            continue;
        }
        if let Some(edges) = features.get(&curr) {
            for edge in edges {
                if edge == "dep:zenui-ui" {
                    reaches_dep_ui = true;
                } else if edge.starts_with("zenui-ui/") {
                    ui_feats.insert(edge.clone());
                } else if features.contains_key(edge) {
                    stack.push(edge.clone());
                }
            }
        }
    }
    (reaches_dep_ui, ui_feats)
}
