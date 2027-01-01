//! 工作区维护命令。
//!
//! - `gate [--fast|--pr|--ci-mirror]`：本地高速门禁编排器，采用统一特征单次编译与
//!   无头并发 ∥ GPU/UIA 串行双泳道调度；
//! - `binary-size [--profile <name|all>] [--json]`：构建并解析可执行文件总字节数与 PE 节区占用；
//! - `size-report`：读取 `cargo metadata` 与成员目录，报告生产文件行数热点、
//!   按层分配的顶层集成测试目标与上限；
//! - `check-architecture`：校验依赖边、unsafe 边界、文件与分层测试目标预算，并编译只依赖
//!   公共 facade 的最小 consumer；
//! - `check-docs`：校验文档链接、索引、ADR/验收元数据、证据引用、架构表与注释引用；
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
mod metadata;
mod shadcn_sync;
#[cfg(feature = "shaders")]
mod shaders;
#[cfg(feature = "shaders")]
mod shaders_compile;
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
        Some("build-shaders") => run_build_shaders(),
        Some("check-shaders") => {
            let verify_dxc = args.any(|arg| arg == "--verify-dxc");
            run_check_shaders(verify_dxc)
        }
        Some(other) => Err(format!(
            "未知命令 `{other}`；可用命令：gate、binary-size、size-report、check-architecture、check-docs、generate-shadcn、check-shadcn-sync、build-shaders、check-shaders"
        )),
        None => Err(
            "缺少命令；可用命令：gate、binary-size、size-report、check-architecture、check-docs、generate-shadcn、check-shadcn-sync、build-shaders、check-shaders"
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
