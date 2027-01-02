//! 工作区维护命令。
//!
//! - `gate [--fast|--pr|--ci-mirror]`：本地高速门禁编排器，采用统一特征单次编译与
//!   无头并发 ∥ GPU/UIA 串行双泳道调度；
//! - `binary-size [--profile <name|all>] [--clean-target] [--check-budget] [--budget <path>] [--preset <name>] [--forbid-symbol <substr>] [--json]`：构建并解析可执行文件总字节数、PE 节区/IAT 导入表、`/lldmap` 逐 crate 归因与预算门禁；
//! - `size-report`：读取 `cargo metadata` 与成员目录，报告生产文件行数热点、
//!   按层分配的顶层集成测试目标与上限；
//! - `check-architecture`：校验依赖边、unsafe 边界、文件与分层测试目标预算，并编译只依赖
//!   公共 facade 的最小 consumer；
//! - `check-docs`：校验文档链接、索引、ADR/验收元数据、证据引用、架构表与注释引用；
//! - `gen-lucide [--check]`：从单源 `crates/icons-lucide/data/lucide.tsv` 生成或只读校验
//!   `crates/icons-lucide/src/icons.rs` 与 `crates/icons-lucide-catalog/src/catalog_gen.rs`；
//! - `build-shaders` / `check-shaders [--verify-dxc]`（需 `--features shaders`）：离线多后端 AOT
//!   着色器管线，基于 `naga 30.0.2` 与 `dxc.exe` 生成或只读校验 `.dxil` / `.msl` / `.spv` 制品、
//!   SHA-256 清单与 `crates/render/src/gpu/aot_shaders.rs`。
//!
//! 所有命令均以构建本 xtask 的 workspace manifest 为准，从任意工作目录运行都面向同一仓库；
//! 除 `build-shaders`（落盘离线着色器制品）与 `binary-size`（构建目标二进制并解析体积）外，
//! 其余命令均为只读校验，不修改仓库文件，也不进入最终应用运行期依赖图。

#![forbid(unsafe_code)]

use std::process::ExitCode;

mod binary_size;
mod budgets;
mod consumer;
mod docs;
mod edges;
mod files;
mod gate;
mod lucide_codegen;
mod metadata;
mod render_codegen;
mod shadcn_sync;
#[cfg(feature = "shaders")]
mod shaders;
#[cfg(feature = "shaders")]
mod shaders_compile;
mod shaders_manifest;
mod size_report;
mod unsafe_scan;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("xtask: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("gate") => gate::run(args.collect()),
        Some("binary-size") => binary_size::run(args.collect()),
        Some("size-report") => size_report::run(),
        Some("check-architecture") => check_architecture(),
        Some("check-docs") => docs::run(args.next().as_deref() == Some("--warn")),
        Some("generate-shadcn") => shadcn_sync::generate(),
        Some("check-shadcn-sync") => shadcn_sync::check_command(),
        Some("gen-lucide") => {
            let rest: Vec<String> = args.collect();
            let check_only = match rest.as_slice() {
                [] => false,
                [flag] if flag == "--check" => true,
                _ => {
                    return Err(format!(
                        "未知的 `gen-lucide` 参数 `{}`；仅支持不带参数或 `--check`",
                        rest.join(" ")
                    ));
                }
            };
            let workspace = metadata::load()?;
            lucide_codegen::generate(&workspace, check_only)
        }
        Some("generate-render") => {
            let rest: Vec<String> = args.collect();
            let check_only = match rest.as_slice() {
                [] => false,
                [flag] if flag == "--check" => true,
                _ => {
                    return Err(format!(
                        "未知的 `generate-render` 参数 `{}`；仅支持不带参数或 `--check`",
                        rest.join(" ")
                    ));
                }
            };
            let workspace = metadata::load()?;
            render_codegen::generate(&workspace, check_only)
        }
        Some("build-shaders") => run_build_shaders(),
        Some("check-shaders") => {
            let verify_dxc = args.any(|arg| arg == "--verify-dxc");
            run_check_shaders(verify_dxc)
        }
        Some(other) => Err(format!(
            "未知命令 `{other}`；可用命令：gate、binary-size、size-report、check-architecture、check-docs、generate-shadcn、check-shadcn-sync、gen-lucide、generate-render、build-shaders、check-shaders"
        )),
        None => Err(
            "缺少命令；可用命令：gate、binary-size、size-report、check-architecture、check-docs、generate-shadcn、check-shadcn-sync、gen-lucide、generate-render、build-shaders、check-shaders"
                .to_owned(),
        ),
    }
}

#[cfg(feature = "shaders")]
fn run_build_shaders() -> Result<(), String> {
    shaders::build()
}

#[cfg(not(feature = "shaders"))]
fn run_build_shaders() -> Result<(), String> {
    Err("命令 `build-shaders` 需要启用 `shaders` feature：请运行 `cargo run -p xtask --features shaders --locked -- build-shaders`".to_owned())
}

#[cfg(feature = "shaders")]
fn run_check_shaders(verify_dxc: bool) -> Result<(), String> {
    shaders::check(verify_dxc)
}

#[cfg(not(feature = "shaders"))]
fn run_check_shaders(_verify_dxc: bool) -> Result<(), String> {
    Err("命令 `check-shaders` 需要启用 `shaders` feature：请运行 `cargo run -p xtask --features shaders --locked -- check-shaders`".to_owned())
}

pub(crate) fn check_architecture() -> Result<(), String> {
    let workspace = metadata::load()?;
    println!("工作区：{}", workspace.root.display());
    let mut failures = Vec::new();

    match edges::check(&workspace) {
        Ok(report) => {
            println!(
                "依赖边：{} 条正常依赖全部命中允许表（{} 条 dev 依赖不参与生产边）",
                report.normal_edges, report.dev_edges
            );
            for note in report.notes {
                println!("  {note}");
            }
        }
        Err(violations) => failures.extend(violations),
    }

    match unsafe_scan::check(&workspace) {
        Ok(report) => {
            let audited = if report.audited_crates.is_empty() {
                "无".to_owned()
            } else {
                report.audited_crates.join("、")
            };
            println!(
                "unsafe 边界：其他 crate 已声明 forbid；平台 unsafe crate（{audited}；白名单：{}）共 {} 个 unsafe 块，生产文件 {} 个中 {} 个有说明；{} 个 unsafe item、{} 条安全注释",
                unsafe_scan::PLATFORM_UNSAFE_CRATES.join("、"),
                report.platform_blocks,
                report.platform_production_blocks,
                report.platform_documented_blocks,
                report.platform_items,
                report.platform_comments
            );
            for note in report.notes {
                println!("  {note}");
            }
        }
        Err(violations) => failures.extend(violations),
    }

    let (report, violations) = budgets::evaluate(&workspace);
    println!("预算：");
    for line in budgets::describe(&report) {
        println!("  {line}");
    }
    failures.extend(violations);

    match shadcn_sync::check(&workspace) {
        Ok(note) => println!("{note}"),
        Err(violations) => failures.extend(violations),
    }

    match render_codegen::check_render_generated(&workspace) {
        Ok(note) => println!("{note}"),
        Err(violations) => failures.extend(violations),
    }

    match lucide_codegen::verify_lucide_generated(&workspace) {
        Ok(note) => println!("{note}"),
        Err(violations) => failures.extend(violations),
    }

    match check_build_scripts(&workspace) {
        Ok(note) => println!("{note}"),
        Err(violations) => failures.extend(violations),
    }

    match check_template_lockfile_sync(&workspace) {
        Ok(note) => println!("{note}"),
        Err(violations) => failures.extend(violations),
    }

    match consumer::check(&workspace) {
        Ok(notes) => {
            for note in notes {
                println!("{note}");
            }
        }
        Err(violations) => failures.extend(violations),
    }

    if failures.is_empty() {
        println!("architecture：所有检查通过");
        Ok(())
    } else {
        for failure in &failures {
            eprintln!("检查失败：{failure}");
        }
        Err(format!("{} 项架构检查未通过", failures.len()))
    }
}

/// 工作区零 `build.rs` 豁免表（已于 Wave 1 清空，全部代码生成走离线 `xtask` 入库）。
const BUILD_SCRIPT_EXEMPTIONS: &[&str] = &[];

/// 按 Cargo `custom-build` 目标校验工作区零 `build.rs` 约束，避免误伤普通源码模块（如 `scene/build.rs`）。
fn check_build_scripts(workspace: &metadata::Workspace) -> Result<String, Vec<String>> {
    check_build_scripts_with_exemptions(&workspace.packages, BUILD_SCRIPT_EXEMPTIONS)
}

fn check_build_scripts_with_exemptions(
    packages: &[metadata::Package],
    exemptions: &[&str],
) -> Result<String, Vec<String>> {
    let mut violations = Vec::new();
    let mut seen_exempt = std::collections::BTreeSet::new();
    for package in packages {
        let has_build_script = package
            .targets
            .iter()
            .any(|target| target.kind.iter().any(|kind| kind == "custom-build"));
        if has_build_script {
            if exemptions.contains(&package.name.as_str()) {
                seen_exempt.insert(package.name.as_str());
            } else {
                violations.push(format!(
                    "构建脚本禁令：成员 `{}` 包含 `custom-build`（build.rs）；代码生成应改为离线 `xtask` 落盘",
                    package.name
                ));
            }
        }
    }
    for &exempt in exemptions {
        if !seen_exempt.contains(exempt) {
            violations.push(format!(
                "构建脚本白名单过时：`{exempt}` 已不再包含 `custom-build`，请同步清理 BUILD_SCRIPT_EXEMPTIONS"
            ));
        }
    }
    if violations.is_empty() {
        Ok(format!(
            "构建脚本：0 个未豁免 custom-build（过渡豁免：{}）",
            if exemptions.is_empty() {
                "无".to_owned()
            } else {
                exemptions.join("、")
            }
        ))
    } else {
        Err(violations)
    }
}

/// 校验独立模板 `templates/minimal-app/Cargo.lock` 中除模板自身外的所有 `(name, version)`
/// 都是根 `Cargo.lock` 的严格子集，防止模板依赖图静默漂移。
fn check_template_lockfile_sync(workspace: &metadata::Workspace) -> Result<String, Vec<String>> {
    let root_lock_path = workspace.root.join("Cargo.lock");
    let template_lock_path = workspace.root.join("templates/minimal-app/Cargo.lock");
    let root_text = files::read(&root_lock_path).map_err(|err| vec![err])?;
    let template_text = files::read(&template_lock_path).map_err(|err| vec![err])?;
    verify_lockfile_subset(&root_text, &template_text)
}

fn parse_lockfile_packages(lock_text: &str) -> std::collections::BTreeSet<(String, String)> {
    let mut packages = std::collections::BTreeSet::new();
    let mut in_pkg = false;
    let mut name: Option<String> = None;
    let mut version: Option<String> = None;

    let flush = |name: &mut Option<String>,
                 version: &mut Option<String>,
                 out: &mut std::collections::BTreeSet<(String, String)>| {
        if let (Some(n), Some(v)) = (name.take(), version.take()) {
            out.insert((n, v));
        }
    };

    for line in lock_text.lines().map(str::trim) {
        if line == "[[package]]" {
            flush(&mut name, &mut version, &mut packages);
            in_pkg = true;
            continue;
        }
        if line.starts_with('[') {
            flush(&mut name, &mut version, &mut packages);
            in_pkg = false;
            continue;
        }
        if !in_pkg {
            continue;
        }
        if let Some(rest) = line.strip_prefix("name = ") {
            name = Some(rest.trim().trim_matches('"').to_owned());
        } else if let Some(rest) = line.strip_prefix("version = ") {
            version = Some(rest.trim().trim_matches('"').to_owned());
        }
    }
    flush(&mut name, &mut version, &mut packages);
    packages
}

fn verify_lockfile_subset(root_text: &str, template_text: &str) -> Result<String, Vec<String>> {
    let root_pkgs = parse_lockfile_packages(root_text);
    let template_pkgs = parse_lockfile_packages(template_text);
    if root_pkgs.is_empty() {
        return Err(vec![
            "模板锁文件同步：根 Cargo.lock 未解析出任何包条目".to_owned(),
        ]);
    }
    if !template_pkgs.iter().any(|(name, _)| name == "minimal-app") || template_pkgs.len() < 2 {
        return Err(vec![
            "模板锁文件同步：templates/minimal-app/Cargo.lock 缺少 minimal-app 或依赖条目"
                .to_owned(),
        ]);
    }
    let drifted: Vec<String> = template_pkgs
        .iter()
        .filter(|(name, _)| name != "minimal-app")
        .filter(|pair| !root_pkgs.contains(*pair))
        .map(|(name, ver)| format!("{name}@{ver}"))
        .collect();
    if drifted.is_empty() {
        Ok(format!(
            "模板锁文件同步：templates/minimal-app/Cargo.lock（{} 个依赖项）是根 Cargo.lock 的子集",
            template_pkgs.len().saturating_sub(1)
        ))
    } else {
        Err(vec![format!(
            "模板锁文件漂移：templates/minimal-app/Cargo.lock 包含根 Cargo.lock 不存在的版本：{}",
            drifted.join(", ")
        )])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    fn pkg_with_kinds(name: &str, kinds: &[&str]) -> metadata::Package {
        metadata::Package {
            name: name.to_owned(),
            dir: PathBuf::from(name),
            targets: vec![metadata::Target {
                name: "build-script-build".to_owned(),
                kind: kinds.iter().map(|k| (*k).to_owned()).collect(),
            }],
            features: BTreeMap::new(),
            dependencies: Vec::new(),
        }
    }

    #[test]
    fn build_script_gate_rejects_unexempt_custom_build_and_stale_exemption() {
        let pkgs = vec![
            pkg_with_kinds("zenui-core", &["lib"]),
            pkg_with_kinds("zenui-style", &["custom-build"]),
        ];
        let errs = check_build_scripts_with_exemptions(&pkgs, &["zenui-render"])
            .expect_err("must reject unexempt build script and stale exemption");
        assert!(errs.iter().any(|e| e.contains("zenui-style")), "{errs:?}");
        assert!(errs.iter().any(|e| e.contains("zenui-render")), "{errs:?}");

        let ok =
            check_build_scripts_with_exemptions(&[pkg_with_kinds("zenui-core", &["lib"])], &[]);
        assert!(ok.is_ok(), "{ok:?}");
    }

    #[test]
    fn template_lockfile_subset_check_accepts_subset_and_rejects_drift() {
        let root = "[[package]]\nname = \"alpha\"\nversion = \"1.0.0\"\n\n[[package]]\nname = \"beta\"\nversion = \"2.0.0\"\n";
        let ok_tpl = "[[package]]\nname = \"minimal-app\"\nversion = \"0.1.0\"\n\n[[package]]\nname = \"alpha\"\nversion = \"1.0.0\"\n";
        assert!(verify_lockfile_subset(root, ok_tpl).is_ok());

        let bad_tpl = "[[package]]\nname = \"minimal-app\"\nversion = \"0.1.0\"\n\n[[package]]\nname = \"alpha\"\nversion = \"1.0.1\"\n";
        let errs = verify_lockfile_subset(root, bad_tpl).expect_err("must catch drift");
        assert!(errs[0].contains("alpha@1.0.1"), "{errs:?}");
    }
}
