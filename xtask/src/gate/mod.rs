//! 本地高速门禁编排器（`cargo run -p xtask --locked -- gate [--fast|--pr|--ci-mirror]`）。
//!
//! 将格式检查、Clippy、统一特征单次编译、无头∥GPU/UIA 双泳道并发测试、架构与文档校验、
//! rustdoc、typos 与空白卫生收口为单一可重复命令，取代易触发特征撕裂与重复编译的串行脚本。

mod impact;
mod runner;

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use crate::metadata;

use self::impact::{ImpactReport, collect_changed_files, compute_impact};
use self::runner::{BuildEnv, TestLane, compile_unified_tests, execute_test_lanes};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateMode {
    /// 快速提交前内环：仅执行 `git diff` 反向依赖闭包内的测试与基础卫生检查。
    Fast,
    /// 推送 PR 前完整门禁：全仓单次统一编译 + 双泳道跑完全部测试 + clippy + architecture + docs。
    Pr,
    /// 全量 CI 镜像：在 `--pr` 基础上无条件跑 rustdoc、独立模板检查与着色器只读校验。
    CiMirror,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GateOptions {
    pub mode: GateMode,
    pub base: Option<String>,
    pub keep_debug: bool,
    pub nightly_fast: bool,
    pub with_doc: bool,
    pub skip_clippy: bool,
    pub show_help: bool,
    pub jobs: Option<usize>,
}

impl Default for GateOptions {
    fn default() -> Self {
        Self {
            mode: GateMode::Pr,
            base: None,
            keep_debug: false,
            nightly_fast: false,
            with_doc: false,
            skip_clippy: false,
            show_help: false,
            jobs: None,
        }
    }
}

const GATE_USAGE: &str = "用法：cargo run -p xtask --locked -- gate [--fast|--pr|--ci-mirror] [--base <ref>] [--jobs <N>] [--with-doc] [--keep-debug] [--skip-clippy] [--nightly-fast]";

struct PhaseTiming {
    name: String,
    duration: Duration,
}

pub fn run(args: Vec<String>) -> Result<(), String> {
    let options = parse_args(&args)?;
    if options.show_help {
        println!("{GATE_USAGE}");
        return Ok(());
    }
    let total_started = Instant::now();
    let workspace = metadata::load()?;
    let build_env = BuildEnv::from_flags(options.keep_debug, options.nightly_fast, options.jobs);

    let changed_files = collect_changed_files(&workspace.root, options.base.as_deref())?;
    let impact = match options.mode {
        GateMode::Fast => compute_impact(&workspace, changed_files),
        GateMode::Pr | GateMode::CiMirror => {
            if changed_files.is_empty() {
                ImpactReport::full(&workspace, changed_files)
            } else {
                let computed = compute_impact(&workspace, changed_files);
                if computed.docs_only && options.mode == GateMode::Pr {
                    computed
                } else {
                    ImpactReport::full(&workspace, computed.changed_files)
                }
            }
        }
    };

    print_header(&options, &build_env, &impact);

    let mut timings = Vec::new();

    // 1. 仅改文档快速通道（与 CI changes filter 对齐；显式传 `--with-doc` 时不跳过 rustdoc）。
    if impact.docs_only && options.mode != GateMode::CiMirror && !options.with_doc {
        run_phase(&mut timings, "check-docs", || crate::docs::run(false))?;
        run_phase(&mut timings, "typos", || {
            run_typos_if_installed(&workspace.root)
        })?;
        run_phase(&mut timings, "git diff --check", || {
            run_git_diff_check(&workspace.root, options.base.as_deref())
        })?;
        print_summary(&timings, total_started.elapsed(), &[]);
        return Ok(());
    }

    // 2. 格式与空白卫生检查（秒级快速失败；fmt 始终用默认稳定工具链避免 nightly 格式漂移）。
    run_phase(&mut timings, "cargo fmt --check", || {
        let mut cmd = Command::new(env!("CARGO"));
        cmd.current_dir(&workspace.root)
            .args(["fmt", "--all", "--", "--check"]);
        run_command_status("cargo fmt", &mut cmd)
    })?;
    run_phase(&mut timings, "typos", || {
        run_typos_if_installed(&workspace.root)
    })?;
    run_phase(&mut timings, "git diff --check", || {
        run_git_diff_check(&workspace.root, options.base.as_deref())
    })?;

    // 3. 进程内零启动开销执行 check-docs（全模式）与 check-architecture（--pr / --ci-mirror）。
    run_phase(&mut timings, "check-docs", || crate::docs::run(false))?;
    if options.mode != GateMode::Fast {
        run_phase(
            &mut timings,
            "check-architecture",
            crate::check_architecture,
        )?;
    }

    // 4. Clippy（始终采用统一 `--workspace` 特征图，杜绝与测试互撕缓存）。
    if !options.skip_clippy {
        run_phase(
            &mut timings,
            "cargo clippy --workspace --all-targets",
            || {
                let mut cmd = build_env.cargo_command(&workspace);
                cmd.args([
                    "clippy",
                    "--workspace",
                    "--all-targets",
                    "--locked",
                    "--",
                    "-D",
                    "warnings",
                ]);
                run_command_status("cargo clippy", &mut cmd)
            },
        )?;
    }

    // 5. 单次统一编译全部测试二进制（零特征撕裂，跳过无测试的 `examples/`）。
    let package_filter = match options.mode {
        GateMode::Fast if !impact.full_workspace => Some(&impact.affected_packages),
        _ => None,
    };
    let binary_results = if package_filter.is_some_and(std::collections::BTreeSet::is_empty) {
        Vec::new()
    } else {
        let plan = {
            let compiled = compile_unified_tests(&workspace, &build_env)?;
            timings.push(PhaseTiming {
                name: format!("compile tests ({} binaries)", compiled.binaries.len()),
                duration: compiled.compile_duration,
            });
            compiled
        };

        // 6. 双泳道并发执行测试（Lane A 无头多二进制并发 ∥ Lane B GPU/UIA 严格串行）。
        let extra_race_runs = if options.mode != GateMode::Fast && impact.touches_global_pool_crates
        {
            2
        } else {
            0
        };
        let sw = Instant::now();
        let res = execute_test_lanes(
            &workspace,
            &build_env,
            &plan,
            package_filter,
            extra_race_runs,
        )?;
        let lane_a = res
            .iter()
            .filter(|r| r.lane == TestLane::HeadlessParallel)
            .count();
        let lane_b = res
            .iter()
            .filter(|r| r.lane == TestLane::GpuUiaSerial)
            .count();
        timings.push(PhaseTiming {
            name: format!("run tests (headless={lane_a} || gpu/uia={lane_b})"),
            duration: sw.elapsed(),
        });
        res
    };

    // 7. 文档测试（`--pr`/`--ci-mirror` 必跑）与 Rustdoc（`--pr` 按变更触发，`--ci-mirror`/`--with-doc` 必跑）。
    if options.mode != GateMode::Fast {
        run_phase(&mut timings, "cargo test --workspace --doc", || {
            let mut cmd = build_env.cargo_command(&workspace);
            cmd.args(["test", "--workspace", "--doc", "--locked"]);
            run_command_status("cargo test --doc", &mut cmd)
        })?;
    }
    let need_rustdoc = options.with_doc
        || options.mode == GateMode::CiMirror
        || (options.mode == GateMode::Pr && impact.touches_docs_or_public_api);
    if need_rustdoc {
        run_phase(
            &mut timings,
            "cargo doc --workspace + non-gpu render/test",
            || {
                let mut cmd = build_env.cargo_command(&workspace);
                cmd.env("RUSTDOCFLAGS", "-D warnings");
                cmd.args(["doc", "--workspace", "--no-deps", "--locked"]);
                run_command_status("cargo doc", &mut cmd)?;

                let mut render_doc = build_env.cargo_command(&workspace);
                render_doc.env("RUSTDOCFLAGS", "-D warnings");
                render_doc.args([
                    "doc",
                    "-p",
                    "zenui-render",
                    "--no-default-features",
                    "--features",
                    "minimal",
                    "--no-deps",
                    "--locked",
                ]);
                run_command_status("cargo doc (render minimal)", &mut render_doc)?;

                let mut test_doc = build_env.cargo_command(&workspace);
                test_doc.env("RUSTDOCFLAGS", "-D warnings");
                test_doc.args(["doc", "-p", "zenui-test", "--no-deps", "--locked"]);
                run_command_status("cargo doc (zenui-test)", &mut test_doc)
            },
        )?;
    }

    // 8. 独立模板校验与离线着色器校验（按变更触发或 `--ci-mirror` 必跑）。
    if options.mode == GateMode::CiMirror || impact.touches_template {
        run_phase(&mut timings, "template minimal-app fmt/clippy/test", || {
            let mut fmt_cmd = Command::new(env!("CARGO"));
            fmt_cmd.current_dir(&workspace.root).args([
                "fmt",
                "--manifest-path",
                "templates/minimal-app/Cargo.toml",
                "--all",
                "--",
                "--check",
            ]);
            run_command_status("template fmt", &mut fmt_cmd)?;

            if !options.skip_clippy {
                let mut clippy_cmd = build_env.cargo_command(&workspace);
                clippy_cmd.args([
                    "clippy",
                    "--manifest-path",
                    "templates/minimal-app/Cargo.toml",
                    "--workspace",
                    "--all-targets",
                    "--locked",
                    "--",
                    "-D",
                    "warnings",
                ]);
                run_command_status("template clippy", &mut clippy_cmd)?;
            }

            let mut test_cmd = build_env.cargo_command(&workspace);
            test_cmd.args([
                "test",
                "--manifest-path",
                "templates/minimal-app/Cargo.toml",
                "--workspace",
                "--locked",
            ]);
            run_command_status("template test", &mut test_cmd)
        })?;
    }
    if options.mode == GateMode::CiMirror || impact.touches_shaders {
        run_phase(
            &mut timings,
            "xtask shaders clippy/test/check-shaders",
            || {
                // 使用独立子目录编译带 `shaders` 特征的 xtask，避免 Windows 上覆盖正在运行的
                // `target/debug/xtask.exe` 触发 `Access is denied`，同时按工具链隔离并持久化 `naga` 热缓存。
                let shader_target_dir = if build_env.nightly_fast {
                    workspace
                        .target_directory
                        .join("nightly-fast")
                        .join("xtask-shaders")
                } else {
                    workspace.target_directory.join("xtask-shaders")
                };
                if !options.skip_clippy {
                    let mut clippy_cmd = build_env.cargo_command(&workspace);
                    clippy_cmd.env("CARGO_TARGET_DIR", &shader_target_dir);
                    clippy_cmd.args([
                        "clippy",
                        "--locked",
                        "-p",
                        "xtask",
                        "--features",
                        "shaders",
                        "--all-targets",
                        "--",
                        "-D",
                        "warnings",
                    ]);
                    run_command_status("xtask shaders clippy", &mut clippy_cmd)?;
                }

                let mut test_cmd = build_env.cargo_command(&workspace);
                test_cmd.env("CARGO_TARGET_DIR", &shader_target_dir);
                test_cmd.args(["test", "--locked", "-p", "xtask", "--features", "shaders"]);
                run_command_status("xtask shaders test", &mut test_cmd)?;

                let mut cmd = build_env.cargo_command(&workspace);
                cmd.env("CARGO_TARGET_DIR", &shader_target_dir);
                cmd.args([
                    "run",
                    "--locked",
                    "-p",
                    "xtask",
                    "--features",
                    "shaders",
                    "--",
                    "check-shaders",
                ]);
                run_command_status("check-shaders", &mut cmd)
            },
        )?;
    }
    if options.mode == GateMode::CiMirror || impact.touches_render_codegen {
        run_phase(
            &mut timings,
            "xtask codegen clippy/test/generate-render --check",
            || {
                let codegen_target_dir = if build_env.nightly_fast {
                    workspace
                        .target_directory
                        .join("nightly-fast")
                        .join("xtask-codegen")
                } else {
                    workspace.target_directory.join("xtask-codegen")
                };
                if !options.skip_clippy {
                    let mut clippy_cmd = build_env.cargo_command(&workspace);
                    clippy_cmd.env("CARGO_TARGET_DIR", &codegen_target_dir);
                    clippy_cmd.args([
                        "clippy",
                        "--locked",
                        "-p",
                        "xtask",
                        "--features",
                        "codegen",
                        "--all-targets",
                        "--",
                        "-D",
                        "warnings",
                    ]);
                    run_command_status("xtask codegen clippy", &mut clippy_cmd)?;
                }

                let mut test_cmd = build_env.cargo_command(&workspace);
                test_cmd.env("CARGO_TARGET_DIR", &codegen_target_dir);
                test_cmd.args(["test", "--locked", "-p", "xtask", "--features", "codegen"]);
                run_command_status("xtask codegen test", &mut test_cmd)?;

                let mut cmd = build_env.cargo_command(&workspace);
                cmd.env("CARGO_TARGET_DIR", &codegen_target_dir);
                cmd.args([
                    "run",
                    "--locked",
                    "-p",
                    "xtask",
                    "--features",
                    "codegen",
                    "--",
                    "generate-render",
                    "--check",
                ]);
                run_command_status("generate-render --check", &mut cmd)
            },
        )?;
    }
    if options.mode == GateMode::CiMirror
        || (options.mode == GateMode::Pr && impact.affected_packages.contains("zenui-render"))
    {
        run_phase(
            &mut timings,
            "zenui-render optional optical-material + infinite-canvas tests",
            || {
                let mut cmd = build_env.cargo_command(&workspace);
                cmd.args([
                    "test",
                    "--locked",
                    "-p",
                    "zenui-render",
                    "--features",
                    "optical-material,infinite-canvas",
                    "--test",
                    "gpu",
                    "--",
                    "--test-threads=1",
                    "stage4b1_",
                    "stage5_",
                ]);
                run_command_status("render optional optical-material/infinite-canvas", &mut cmd)
            },
        )?;
    }

    print_summary(&timings, total_started.elapsed(), &binary_results);
    Ok(())
}

pub fn parse_args(args: &[String]) -> Result<GateOptions, String> {
    let mut opts = GateOptions::default();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--fast" => opts.mode = GateMode::Fast,
            "--pr" => opts.mode = GateMode::Pr,
            "--ci-mirror" => opts.mode = GateMode::CiMirror,
            "--keep-debug" => opts.keep_debug = true,
            "--nightly-fast" => opts.nightly_fast = true,
            "--with-doc" => opts.with_doc = true,
            "--skip-clippy" => opts.skip_clippy = true,
            "--base" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "--base 缺少提交或分支参数".to_owned())?;
                opts.base = Some(value.clone());
            }
            "--jobs" | "-j" => {
                let value = iter.next().ok_or_else(|| format!("{arg} 缺少正整数参数"))?;
                let parsed = value
                    .parse::<usize>()
                    .map_err(|_| format!("{arg} 参数 `{value}` 不是正整数"))?;
                if parsed == 0 {
                    return Err(format!("{arg} 必须大于 0"));
                }
                opts.jobs = Some(parsed);
            }
            "-h" | "--help" => {
                opts.show_help = true;
            }
            other => {
                return Err(format!(
                    "gate 未知参数 `{other}`；可用选项：--fast、--pr、--ci-mirror、--base <ref>、--jobs <N>、--with-doc、--keep-debug、--skip-clippy、--nightly-fast"
                ));
            }
        }
    }
    Ok(opts)
}

fn print_header(options: &GateOptions, env: &BuildEnv, impact: &ImpactReport) {
    let mode_name = match options.mode {
        GateMode::Fast => "fast (diff-aware reverse DAG)",
        GateMode::Pr => "pr (full workspace unified build + dual-lane tests)",
        GateMode::CiMirror => "ci-mirror (full workspace + template + shaders + rustdoc)",
    };
    println!("=== ZenUI Gate ===");
    println!(
        "mode={mode_name} | jobs={} | debug={} | nightly_fast={}",
        env.jobs,
        if env.keep_debug { "profile" } else { "0" },
        env.nightly_fast
    );
    if impact.docs_only {
        println!(
            "impact: docs-only ({} changed files)",
            impact.changed_files.len()
        );
    } else if options.mode == GateMode::Fast && !impact.full_workspace {
        let list: Vec<&str> = impact
            .affected_packages
            .iter()
            .map(String::as_str)
            .collect();
        println!(
            "impact: {} changed files -> {} affected packages: {}",
            impact.changed_files.len(),
            list.len(),
            list.join(", ")
        );
    } else {
        println!(
            "impact: {} changed files -> full workspace ({} packages)",
            impact.changed_files.len(),
            impact.affected_packages.len()
        );
    }
}

fn run_phase(
    timings: &mut Vec<PhaseTiming>,
    name: &str,
    action: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    println!("--> [{name}]");
    let started = Instant::now();
    action()?;
    let duration = started.elapsed();
    println!("    ok ({:.2}s)", duration.as_secs_f64());
    timings.push(PhaseTiming {
        name: name.to_owned(),
        duration,
    });
    Ok(())
}

fn run_command_status(label: &str, cmd: &mut Command) -> Result<(), String> {
    let status = cmd.status().map_err(|e| format!("无法启动 {label}：{e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{label} 失败（退出码 {:?}）", status.code()))
    }
}

fn run_typos_if_installed(root: &Path) -> Result<(), String> {
    match Command::new("typos").current_dir(root).status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("typos 发现拼写问题（退出码 {:?}）", status.code())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            println!("    跳过：本机未安装 typos");
            Ok(())
        }
        Err(err) => Err(format!("运行 typos 失败：{err}")),
    }
}

fn run_git_diff_check(root: &Path, base: Option<&str>) -> Result<(), String> {
    let status = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "core.quotepath=false", "diff", "--check"])
        .status()
        .map_err(|e| format!("运行 git diff --check 失败：{e}"))?;
    if !status.success() {
        return Err("git diff --check 发现工作树尾随空白或冲突标记".to_owned());
    }
    let cached_status = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "core.quotepath=false", "diff", "--cached", "--check"])
        .status()
        .map_err(|e| format!("运行 git diff --cached --check 失败：{e}"))?;
    if !cached_status.success() {
        return Err("git diff --cached --check 发现暂存区尾随空白或冲突标记".to_owned());
    }
    if let Some(base_ref) = impact::resolve_base_ref(root, base)? {
        let range = format!("{base_ref}...HEAD");
        let branch_status = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["-c", "core.quotepath=false", "diff", "--check", &range])
            .status()
            .map_err(|e| format!("运行 git diff --check {range} 失败：{e}"))?;
        if !branch_status.success() {
            return Err(format!(
                "git diff --check {range} 发现分支提交尾随空白或冲突标记"
            ));
        }
    }
    Ok(())
}

fn print_summary(
    timings: &[PhaseTiming],
    total: Duration,
    binary_results: &[runner::BinaryRunResult],
) {
    println!("\n=== Gate Summary (total {:.1}s) ===", total.as_secs_f64());
    for item in timings {
        println!("  {:44} {:6.2}s", item.name, item.duration.as_secs_f64());
    }
    if !binary_results.is_empty() {
        println!("  Top slowest test binaries:");
        for res in binary_results.iter().take(8) {
            let lane = match res.lane {
                TestLane::HeadlessParallel => "cpu",
                TestLane::GpuUiaSerial => "gpu",
            };
            println!(
                "    [{lane}] {:40} {:6.2}s",
                res.label,
                res.duration.as_secs_f64()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gate_modes_and_flags() {
        let parsed = parse_args(&[
            "--fast".to_owned(),
            "--base".to_owned(),
            "main".to_owned(),
            "--jobs".to_owned(),
            "10".to_owned(),
            "--skip-clippy".to_owned(),
            "--nightly-fast".to_owned(),
        ])
        .expect("valid flags");
        assert_eq!(parsed.mode, GateMode::Fast);
        assert_eq!(parsed.base.as_deref(), Some("main"));
        assert_eq!(parsed.jobs, Some(10));
        assert!(parsed.skip_clippy);
        assert!(parsed.nightly_fast);
    }

    #[test]
    fn parses_help_flag_as_ok() {
        let parsed = parse_args(&["--help".to_owned()]).expect("--help succeeds");
        assert!(parsed.show_help);
    }

    #[test]
    fn rejects_zero_jobs_and_unknown_flags() {
        assert!(parse_args(&["--jobs".to_owned(), "0".to_owned()]).is_err());
        assert!(parse_args(&["--unknown".to_owned()]).is_err());
    }
}
