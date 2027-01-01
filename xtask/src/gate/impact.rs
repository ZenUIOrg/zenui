//! 变更影响面分析与反向依赖闭包计算。
//!
//! 从 `git diff` 与未暂存工作树变动映射出受影响的 workspace 成员，再沿工作区依赖图
//! （包含正常依赖与 dev 依赖）做传递反向闭包，确保 `--fast` 门禁在跳过无关包的同时
//! 绝不漏跑任何可能受影响的测试目标。

use std::collections::{BTreeSet, VecDeque};
use std::path::Path;
use std::process::Command;

use crate::metadata::Workspace;

/// 根据工作区变更推导出的影响面摘要。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImpactReport {
    /// 相对基线的全部变更仓库相对路径（统一使用 `/`）。
    pub changed_files: Vec<String>,
    /// 本次变动是否全部落在文档/Markdown 范围。
    pub docs_only: bool,
    /// 是否触及全局工作区清单、锁文件或工具链（强制回退全仓闭包）。
    pub full_workspace: bool,
    /// 需要执行验证的 workspace 成员集合（已做传递反向闭包）。
    pub affected_packages: BTreeSet<String>,
    /// 是否触及公共 API 或文档注释，用于触发 `cargo doc` 门禁。
    pub touches_docs_or_public_api: bool,
    /// 是否触及含全局驻留池/缓存的无头核心 crate（`zenui-css*`/`zenui-style`/`zenui-tailwind`）。
    pub touches_global_pool_crates: bool,
    /// 是否触及离线着色器源码或着色器管线。
    pub touches_shaders: bool,
    /// 是否触及 `zenui-render` 离线代码生成源、产物或 `zenui-style` 静态 IR 发射器。
    pub touches_render_codegen: bool,
    /// 是否触及独立模板 `templates/minimal-app`。
    pub touches_template: bool,
}

impl ImpactReport {
    /// 构造覆盖全工作区的保守影响面（用于 `--pr` / `--ci-mirror` 或无法解析 git diff 时）。
    pub fn full(workspace: &Workspace, changed_files: Vec<String>) -> Self {
        let all_packages: BTreeSet<String> =
            workspace.packages.iter().map(|p| p.name.clone()).collect();
        let touches_global_pool_crates = changed_files.is_empty()
            || changed_files.iter().any(|p| {
                p.starts_with("crates/css/")
                    || p.starts_with("crates/css-ir/")
                    || p.starts_with("crates/css-value-parse/")
                    || p.starts_with("crates/css-parse/")
                    || p.starts_with("crates/style/")
                    || p.starts_with("crates/tailwind/")
            });
        let touches_shaders =
            changed_files.is_empty() || changed_files.iter().any(|p| is_shader_path(p));
        let touches_render_codegen =
            changed_files.is_empty() || changed_files.iter().any(|p| is_render_codegen_path(p));
        let touches_template =
            changed_files.is_empty() || changed_files.iter().any(|p| is_template_trigger_path(p));
        let touches_docs_or_public_api = changed_files.is_empty()
            || changed_files
                .iter()
                .any(|p| p.ends_with(".rs") && !p.contains("/tests/") && !p.ends_with("_tests.rs"));
        Self {
            changed_files,
            docs_only: false,
            full_workspace: true,
            affected_packages: all_packages,
            touches_docs_or_public_api,
            touches_global_pool_crates,
            touches_shaders,
            touches_render_codegen,
            touches_template,
        }
    }
}

/// 采集相对 `base` 分支/提交以及当前工作树（已暂存 + 未暂存 + 未跟踪）的全部变更路径。
pub fn collect_changed_files(root: &Path, base: Option<&str>) -> Result<Vec<String>, String> {
    let mut files = BTreeSet::new();

    if let Some(base_ref) = resolve_base_ref(root, base)? {
        // 显式关闭重命名折叠，确保跨 crate 移动文件时源路径与目标路径同时进入影响面。
        let output = Command::new("git")
            .arg("-C")
            .arg(root)
            .args([
                "-c",
                "core.quotepath=false",
                "diff",
                "--no-renames",
                "--name-only",
                &format!("{base_ref}...HEAD"),
            ])
            .output()
            .map_err(|e| format!("运行 git diff 失败：{e}"))?;
        if !output.status.success() {
            return Err(format!(
                "git diff {base_ref}...HEAD 失败：{}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                files.insert(trimmed.replace('\\', "/"));
            }
        }
    }

    // 同时并入当前尚未提交的改动（暂存区、工作区与未跟踪文件）。
    let status = Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "-c",
            "core.quotepath=false",
            "status",
            "--porcelain",
            "-uall",
        ])
        .output()
        .map_err(|e| format!("运行 git status 失败：{e}"))?;
    if !status.status.success() {
        return Err(format!(
            "git status 失败：{}",
            String::from_utf8_lossy(&status.stderr).trim()
        ));
    }
    for line in String::from_utf8_lossy(&status.stdout).lines() {
        if line.len() < 4 {
            continue;
        }
        let path_part = line[3..].trim();
        // 处理重命名条目 `old -> new`：两边路径都纳入影响面。
        if let Some((old, new)) = path_part.split_once(" -> ") {
            files.insert(unquote_git_path(old));
            files.insert(unquote_git_path(new));
        } else {
            files.insert(unquote_git_path(path_part));
        }
    }

    Ok(files.into_iter().collect())
}

fn unquote_git_path(raw: &str) -> String {
    raw.trim_matches('"').replace('\\', "/")
}

pub(super) fn resolve_base_ref(
    root: &Path,
    explicit: Option<&str>,
) -> Result<Option<String>, String> {
    let has_merge_base = |candidate: &str| -> bool {
        let ref_ok = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["rev-parse", "--verify", "--quiet", candidate])
            .output()
            .is_ok_and(|o| o.status.success());
        if !ref_ok {
            return false;
        }
        Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["merge-base", candidate, "HEAD"])
            .output()
            .is_ok_and(|o| o.status.success())
    };

    if let Some(base) = explicit {
        if has_merge_base(base) {
            return Ok(Some(base.to_owned()));
        }
        return Err(format!(
            "无效的 --base 引用 `{base}`：引用不存在或与 HEAD 无共同 merge-base"
        ));
    }
    for candidate in ["origin/main", "main", "HEAD~1"] {
        if has_merge_base(candidate) {
            return Ok(Some(candidate.to_owned()));
        }
    }
    Ok(None)
}

/// 基于工作区元数据和变更路径列表计算精确反向依赖闭包。
pub fn compute_impact(workspace: &Workspace, changed_files: Vec<String>) -> ImpactReport {
    if changed_files.is_empty() {
        return ImpactReport::full(workspace, changed_files);
    }

    let docs_only = changed_files.iter().all(|path| is_doc_only_path(path));
    let touches_shaders = changed_files.iter().any(|p| is_shader_path(p));
    let touches_render_codegen = changed_files.iter().any(|p| is_render_codegen_path(p));
    let touches_template = changed_files.iter().any(|p| is_template_trigger_path(p));
    let touches_docs_or_public_api = changed_files
        .iter()
        .any(|p| p.ends_with(".rs") && !p.contains("/tests/") && !p.ends_with("_tests.rs"));

    if docs_only {
        return ImpactReport {
            changed_files,
            docs_only: true,
            full_workspace: false,
            affected_packages: BTreeSet::new(),
            touches_docs_or_public_api: false,
            touches_global_pool_crates: false,
            touches_shaders: false,
            touches_render_codegen: false,
            touches_template,
        };
    }

    // 根清单、锁文件、工具链或 Cargo 全局配置变化影响整个依赖图，直接回退全仓。
    let full_workspace = changed_files.iter().any(|p| {
        matches!(
            p.as_str(),
            "Cargo.toml" | "Cargo.lock" | "rust-toolchain.toml" | "deny.toml"
        ) || p.starts_with(".cargo/")
    });
    if full_workspace {
        return ImpactReport::full(workspace, changed_files);
    }

    // 将路径映射到直接受影响的 workspace 成员目录（长前缀优先，防止目录前缀重叠）。
    let mut pkg_dirs: Vec<(String, String)> = workspace
        .packages
        .iter()
        .map(|p| {
            let rel = workspace.display(&p.dir);
            let prefix = if rel.ends_with('/') {
                rel
            } else {
                format!("{rel}/")
            };
            (p.name.clone(), prefix)
        })
        .collect();
    pkg_dirs.sort_by_key(|(_, prefix)| std::cmp::Reverse(prefix.len()));

    let mut roots = BTreeSet::new();
    let mut unknown_code_path = false;
    for path in &changed_files {
        if path.starts_with("registry/") {
            roots.insert("zenui-cli".to_owned());
            roots.insert("zenui-shadcn".to_owned());
            roots.insert("xtask".to_owned());
            continue;
        }
        if is_doc_only_path(path)
            || path.starts_with("templates/")
            || path.starts_with(".github/")
            || path.starts_with(".agents/")
            || path.starts_with(".claude/")
            || path.starts_with(".config/")
            || matches!(
                path.as_str(),
                "typos.toml" | ".gitignore" | ".gitattributes"
            )
        {
            continue;
        }
        if let Some((pkg, _)) = pkg_dirs.iter().find(|(_, prefix)| path.starts_with(prefix)) {
            roots.insert(pkg.clone());
        } else {
            unknown_code_path = true;
        }
    }

    if unknown_code_path {
        return ImpactReport::full(workspace, changed_files);
    }

    let affected_packages = reverse_closure(workspace, &roots);
    let touches_global_pool_crates = affected_packages.contains("zenui-css")
        || affected_packages.contains("zenui-css-ir")
        || affected_packages.contains("zenui-css-value-parse")
        || affected_packages.contains("zenui-css-parse")
        || affected_packages.contains("zenui-style")
        || affected_packages.contains("zenui-tailwind");

    ImpactReport {
        changed_files,
        docs_only: false,
        full_workspace: affected_packages.len() == workspace.packages.len(),
        affected_packages,
        touches_docs_or_public_api,
        touches_global_pool_crates,
        touches_shaders,
        touches_render_codegen,
        touches_template,
    }
}

fn is_doc_only_path(path: &str) -> bool {
    path.ends_with(".md")
        || path.starts_with("docs/")
        || matches!(path, "LICENSE-MIT" | "LICENSE-APACHE")
}

/// 生产 WGSL 源码位于 `crates/render/src/gpu/*.wgsl`，清单与制品位于 `crates/render/shaders/`，
/// 绑定契约位于 `crates/gpu/src/shader_bundle.rs`，离线编译管线与 feature 门控位于
/// `xtask/Cargo.toml`、`xtask/src/main.rs` 与 `xtask/src/shaders*.rs`。
fn is_shader_path(path: &str) -> bool {
    path.starts_with("crates/render/shaders/")
        || path.ends_with(".wgsl")
        || path.starts_with("xtask/src/shaders")
        || matches!(
            path,
            "crates/render/src/gpu/aot_shaders.rs"
                | "crates/gpu/src/shader_bundle.rs"
                | "xtask/Cargo.toml"
                | "xtask/src/main.rs"
        )
}

/// `zenui-render` 离线代码生成输入（`lucide.tsv`/`builtin_css_sources.rs`）、产物（`*_gen.rs`）、
/// `zenui-style` 静态 IR 发射器或 `xtask` codegen 入口变动时触发 `generate-render --check`。
fn is_render_codegen_path(path: &str) -> bool {
    path.starts_with("crates/style/")
        || path.starts_with("crates/css-ir/")
        || path.starts_with("crates/css-value-parse/")
        || path.starts_with("crates/css-parse/")
        || matches!(
            path,
            "crates/render/data/lucide.tsv"
                | "crates/render/src/icon/lucide_builtins_gen.rs"
                | "crates/render/src/scene/builtin_css_sources.rs"
                | "crates/render/src/scene/preflight_base_gen.rs"
                | "crates/render/src/scene/intrinsic_components_gen.rs"
                | "crates/render/src/scene/builtin_fallback_keyframes_gen.rs"
                | "xtask/src/render_codegen.rs"
                | "xtask/Cargo.toml"
                | "xtask/src/main.rs"
        )
}

/// 独立模板自身与 `workspace_drift.rs` 断言对齐的根清单/锁文件/工具链/链接配置均触发模板检查。
fn is_template_trigger_path(path: &str) -> bool {
    path.starts_with("templates/minimal-app/")
        || path.starts_with(".cargo/")
        || matches!(path, "Cargo.toml" | "Cargo.lock" | "rust-toolchain.toml")
}

/// 沿工作区全部依赖边（正常、build、dev）计算 `roots` 的传递反向闭包。
pub fn reverse_closure(workspace: &Workspace, roots: &BTreeSet<String>) -> BTreeSet<String> {
    let mut visited = roots.clone();
    let mut queue: VecDeque<String> = roots.iter().cloned().collect();

    while let Some(current) = queue.pop_front() {
        for pkg in &workspace.packages {
            if visited.contains(&pkg.name) {
                continue;
            }
            let depends_on_current = pkg
                .dependencies
                .iter()
                .any(|dep| dep.workspace && dep.name == current);
            if depends_on_current {
                visited.insert(pkg.name.clone());
                queue.push_back(pkg.name.clone());
            }
        }
    }

    visited
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::{DepKind, Dependency, Package};
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    fn mock_workspace() -> Workspace {
        let root = PathBuf::from("/repo");
        let pkg = |name: &str, dir: &str, deps: &[(&str, DepKind)]| Package {
            name: name.to_owned(),
            dir: root.join(dir),
            targets: Vec::new(),
            features: BTreeMap::new(),
            dependencies: deps
                .iter()
                .map(|(dep_name, kind)| Dependency {
                    name: (*dep_name).to_owned(),
                    rename: None,
                    kind: *kind,
                    target: None,
                    workspace: true,
                    features: Vec::new(),
                })
                .collect(),
        };
        Workspace {
            root: root.clone(),
            target_directory: root.join("target"),
            packages: vec![
                pkg("zenui-core", "crates/core", &[]),
                pkg(
                    "zenui-runtime",
                    "crates/runtime",
                    &[("zenui-core", DepKind::Normal)],
                ),
                pkg(
                    "zenui-ui",
                    "crates/ui",
                    &[("zenui-runtime", DepKind::Normal)],
                ),
                pkg(
                    "zenui-windows",
                    "crates/windows",
                    &[
                        ("zenui-runtime", DepKind::Normal),
                        ("zenui-ui", DepKind::Dev),
                    ],
                ),
                pkg("zenui-css", "crates/css", &[]),
                pkg(
                    "zenui-conformance",
                    "crates/conformance",
                    &[("zenui-ui", DepKind::Normal)],
                ),
            ],
        }
    }

    #[test]
    fn docs_only_change_skips_all_rust_packages() {
        let ws = mock_workspace();
        let report = compute_impact(
            &ws,
            vec![
                "docs/README.md".to_owned(),
                "docs/internals/测试架构.md".to_owned(),
                "ARCHITECTURE.md".to_owned(),
            ],
        );
        assert!(report.docs_only);
        assert!(report.affected_packages.is_empty());
    }

    #[test]
    fn template_edit_triggers_template_phase_without_spurious_workspace_roots() {
        let ws = mock_workspace();
        let report = compute_impact(&ws, vec!["templates/minimal-app/Cargo.toml".to_owned()]);
        assert!(!report.docs_only);
        assert!(report.touches_template);
        assert!(report.affected_packages.is_empty());
    }

    #[test]
    fn wgsl_and_shader_bundle_edits_trigger_shader_checks() {
        let ws = mock_workspace();
        let wgsl = compute_impact(&ws, vec!["crates/render/src/gpu/sdf_quad.wgsl".to_owned()]);
        assert!(wgsl.touches_shaders);
        let bundle = compute_impact(&ws, vec!["crates/gpu/src/shader_bundle.rs".to_owned()]);
        assert!(bundle.touches_shaders);
        let full_wgsl =
            ImpactReport::full(&ws, vec!["crates/render/src/gpu/slug_text.wgsl".to_owned()]);
        assert!(full_wgsl.touches_shaders);
        let xtask_manifest = compute_impact(&ws, vec!["xtask/Cargo.toml".to_owned()]);
        assert!(xtask_manifest.touches_shaders);
        let xtask_main = compute_impact(&ws, vec!["xtask/src/main.rs".to_owned()]);
        assert!(xtask_main.touches_shaders);
    }

    #[test]
    fn root_manifest_and_toolchain_changes_trigger_full_workspace_and_template() {
        let ws = mock_workspace();
        let cargo_report = compute_impact(&ws, vec!["Cargo.toml".to_owned()]);
        assert!(cargo_report.full_workspace);
        assert!(cargo_report.touches_template);
        assert_eq!(cargo_report.affected_packages.len(), ws.packages.len());

        let tc_report = compute_impact(&ws, vec!["rust-toolchain.toml".to_owned()]);
        assert!(tc_report.full_workspace);
        assert!(tc_report.touches_template);

        let lock_report = compute_impact(&ws, vec!["Cargo.lock".to_owned()]);
        assert!(lock_report.full_workspace);
        assert!(lock_report.touches_template);

        let cargo_cfg = compute_impact(&ws, vec![".cargo/config.toml".to_owned()]);
        assert!(cargo_cfg.full_workspace);
        assert!(cargo_cfg.touches_template);
    }

    #[test]
    fn leaf_crate_edit_stays_narrow_and_excludes_unrelated_crates() {
        let ws = mock_workspace();
        let report = compute_impact(&ws, vec!["crates/windows/src/host/mod.rs".to_owned()]);
        assert!(!report.docs_only);
        assert!(!report.full_workspace);
        assert_eq!(
            report.affected_packages,
            BTreeSet::from(["zenui-windows".to_owned()])
        );
    }

    #[test]
    fn reverse_closure_propagates_across_normal_and_dev_edges() {
        let ws = mock_workspace();
        let report = compute_impact(&ws, vec!["crates/ui/src/button.rs".to_owned()]);
        assert_eq!(
            report.affected_packages,
            BTreeSet::from([
                "zenui-conformance".to_owned(),
                "zenui-ui".to_owned(),
                "zenui-windows".to_owned(),
            ])
        );
    }

    #[test]
    fn render_codegen_paths_trigger_codegen_check() {
        let ws = mock_workspace();
        for path in [
            "crates/render/data/lucide.tsv",
            "crates/render/src/scene/builtin_css_sources.rs",
            "crates/render/src/scene/preflight_base_gen.rs",
            "crates/style/src/cascade/static_ir_emit.rs",
            "xtask/src/render_codegen.rs",
        ] {
            let report = compute_impact(&ws, vec![path.to_owned()]);
            assert!(
                report.touches_render_codegen,
                "{path} must trigger touches_render_codegen"
            );
        }
    }

    #[test]
    fn root_manifest_change_forces_full_workspace() {
        let ws = mock_workspace();
        let report = compute_impact(&ws, vec!["Cargo.toml".to_owned()]);
        assert!(report.full_workspace);
        assert_eq!(report.affected_packages.len(), ws.packages.len());
    }
}
