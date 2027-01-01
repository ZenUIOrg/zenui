//! 单次统一编译与双泳道并发测试调度器。
//!
//! 设计核心：
//! 1. 始终以 `--workspace --lib --bins --tests --no-run` 做一次统一构建，
//!    保证工作区 feature 图恒定一致（零重复编译），同时跳过全部无测试的 `examples/`；
//! 2. 解析 Cargo JSON 产物流，直接调度已编译好的测试二进制：
//!    - **无头泳道（Lane A）**：多二进制并发执行进程内 `libtest`（避免 Windows 每测一进程开销），
//!      按经验耗时从长到短（LPT）排程，并将 `libzenui.rlib` 精确注入 `compile_fail`；
//!    - **GPU/UIA 串行泳道（Lane B）**：严格单进程串行 `--test-threads=1`，确保
//!      `OnceLock<GpuContext>` 与 DX12 PSO 缓存 100% 命中且零显示资源竞争；
//!
//!    两条物理隔离泳道并发推进，无头泳道时间几乎完全被隐藏在 GPU/UIA 泳道之后。

use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::metadata::Workspace;

/// 单个已编译测试二进制的调度描述。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestBinary {
    pub package: String,
    pub target: String,
    pub kind: String,
    pub executable: PathBuf,
    pub lane: TestLane,
}

/// 测试执行泳道。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestLane {
    /// 纯无头 CPU 测试，可多二进制并发执行。
    HeadlessParallel,
    /// 触及真实 GPU、HWND、DirectComposition 或 UIA 的测试，必须严格串行且 `--test-threads=1`。
    GpuUiaSerial,
}

/// 单次统一构建产出的全部可执行测试与精确库路径。
#[derive(Clone, Debug)]
pub struct CompiledTestPlan {
    pub binaries: Vec<TestBinary>,
    pub zenui_rlib: Option<PathBuf>,
    pub compile_duration: Duration,
}

/// 单个测试二进制的执行计时结果。
#[derive(Clone, Debug)]
pub struct BinaryRunResult {
    pub label: String,
    pub lane: TestLane,
    pub duration: Duration,
}

/// 门禁执行期环境配置。
#[derive(Clone, Debug)]
pub struct BuildEnv {
    pub keep_debug: bool,
    pub nightly_fast: bool,
    pub jobs: usize,
}

impl BuildEnv {
    pub fn from_flags(keep_debug: bool, nightly_fast: bool, explicit_jobs: Option<usize>) -> Self {
        let jobs = explicit_jobs
            .or_else(|| {
                std::env::var("CARGO_BUILD_JOBS")
                    .ok()
                    .and_then(|v| v.parse::<usize>().ok())
                    .filter(|&n| n > 0)
            })
            .unwrap_or_else(|| {
                std::thread::available_parallelism()
                    .map(usize::from)
                    .unwrap_or(8)
                    .clamp(4, 12)
            });
        Self {
            keep_debug,
            nightly_fast,
            jobs,
        }
    }

    /// 构造带统一优化环境变量的 `cargo` 命令。
    ///
    /// 当 `nightly_fast` 启用时，经 `rustup run nightly cargo` 绕开外层 `cargo run` 注入到
    /// PATH 前端的稳定版 `<toolchain>/bin/cargo`，并将产物隔离到 `<target>/nightly-fast`，
    /// 避免 nightly `.rlib` 污染稳定版共享 `debug/deps/`。
    pub fn cargo_command(&self, workspace: &Workspace) -> Command {
        let mut cmd = if self.nightly_fast {
            let mut c = Command::new("rustup");
            c.args(["run", "nightly", "cargo", "-Zchecksum-freshness"]);
            c
        } else {
            Command::new(env!("CARGO"))
        };
        cmd.current_dir(&workspace.root);
        cmd.env("CARGO_BUILD_JOBS", self.jobs.to_string());
        if !self.keep_debug {
            cmd.env("CARGO_PROFILE_DEV_DEBUG", "0");
            cmd.env("CARGO_PROFILE_TEST_DEBUG", "0");
        }
        if self.nightly_fast {
            cmd.env(
                "CARGO_TARGET_DIR",
                workspace.target_directory.join("nightly-fast"),
            );
            let existing = std::env::var("RUSTFLAGS").unwrap_or_default();
            let extra = "-Zunstable-options --jobs-frontend=8";
            let merged = if existing.trim().is_empty() {
                extra.to_owned()
            } else {
                format!("{existing} {extra}")
            };
            cmd.env("RUSTFLAGS", merged);
        }
        cmd
    }

    /// 解析与当前门禁工具链严格匹配的 `rustc` 路径，供 `zenui::compile_fail` 复用同版本 rlib。
    pub fn resolve_rustc(&self) -> Result<PathBuf, String> {
        if self.nightly_fast {
            let output = Command::new("rustup")
                .args(["which", "--toolchain", "nightly", "rustc"])
                .output()
                .map_err(|e| format!("无法通过 rustup 查找 nightly rustc：{e}"))?;
            if !output.status.success() {
                return Err(format!(
                    "查找 nightly rustc 失败：{}",
                    String::from_utf8_lossy(&output.stderr).trim()
                ));
            }
            let raw = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if raw.is_empty() {
                return Err("rustup which --toolchain nightly rustc 返回空路径".to_owned());
            }
            return Ok(PathBuf::from(raw));
        }
        if let Some(bin_dir) = Path::new(env!("CARGO")).parent() {
            let exe = if cfg!(windows) { "rustc.exe" } else { "rustc" };
            let sibling = bin_dir.join(exe);
            if sibling.is_file() {
                return Ok(sibling);
            }
        }
        Ok(PathBuf::from("rustc"))
    }
}

/// 按包名与目标类型归类执行泳道：所有触及 GPU、HWND、DirectComposition 或 UIA 的目标
/// 全部收口到串行泳道，杜绝显示资源竞争与偶发驱动超时。
///
/// 对 `zenui-render` 采用 fail-safe 策略：仅明确纯 CPU 的 `scene` 集成测试进入并行无头泳道，
/// 其余（`lib`、`gpu`、`renderer_probes` 及未来新增目标）默认归入串行 GPU 泳道。
pub fn classify_lane(package: &str, target: &str, _kind: &str) -> TestLane {
    match package {
        "zenui-windows"
        | "zenui-dx12"
        | "zenui-metal"
        | "zenui-vulkan"
        | "zenui-conformance"
        | "zenui-platform-tests"
        | "zenui-gallery" => TestLane::GpuUiaSerial,
        "zenui-render" if target != "scene" => TestLane::GpuUiaSerial,
        _ => TestLane::HeadlessParallel,
    }
}

/// 启发式执行优先级权重（越大越先调度，LPT 排程压平无头泳道尾延迟）。
fn headless_priority(bin: &TestBinary) -> u32 {
    match (bin.package.as_str(), bin.target.as_str()) {
        ("zenui-tailwind", _) => 100,
        ("zenui-style", _) => 95,
        ("zenui-render", "scene") => 90,
        ("zenui", "compile_fail") => 85,
        ("zenui-runtime", "turns") => 80,
        ("zenui", "ui") => 75,
        ("zenui-sdk-tests", "test_host") => 70,
        ("zenui-test-support", "property") => 65,
        _ => 10,
    }
}

/// 运行一次统一的 `--workspace --lib --bins --tests --no-run` 构建并收集全部测试二进制。
pub fn compile_unified_tests(
    workspace: &Workspace,
    build_env: &BuildEnv,
) -> Result<CompiledTestPlan, String> {
    let started = Instant::now();
    let mut cmd = build_env.cargo_command(workspace);
    cmd.args([
        "test",
        "--workspace",
        "--locked",
        "--lib",
        "--bins",
        "--tests",
        "--no-run",
        "--message-format=json-render-diagnostics",
    ]);
    cmd.stdout(Stdio::piped()).stderr(Stdio::inherit());

    let output = cmd
        .output()
        .map_err(|e| format!("无法启动统一测试构建 cargo test --no-run：{e}"))?;
    if !output.status.success() {
        return Err(format!(
            "统一测试构建失败（退出码 {:?}）",
            output.status.code()
        ));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let (binaries, zenui_rlib) = parse_cargo_artifacts(&stdout)?;
    Ok(CompiledTestPlan {
        binaries,
        zenui_rlib,
        compile_duration: started.elapsed(),
    })
}

/// 解析 `cargo test --no-run --message-format=json*` 的 stdout 行流。
pub fn parse_cargo_artifacts(stdout: &str) -> Result<(Vec<TestBinary>, Option<PathBuf>), String> {
    let mut binaries = Vec::new();
    let mut zenui_rlib = None;

    for line in stdout.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) else {
            continue;
        };
        if value.get("reason").and_then(serde_json::Value::as_str) != Some("compiler-artifact") {
            continue;
        }
        let target = &value["target"];
        let target_name = target
            .get("name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let kind = target
            .get("kind")
            .and_then(serde_json::Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let package = extract_package_name(&value);
        let is_test = value
            .pointer("/profile/test")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);

        if package == "zenui"
            && kind == "lib"
            && !is_test
            && let Some(files) = value.get("filenames").and_then(serde_json::Value::as_array)
        {
            for file in files.iter().filter_map(serde_json::Value::as_str) {
                if file.ends_with(".rlib") {
                    zenui_rlib = Some(PathBuf::from(file));
                }
            }
        }

        if is_test && let Some(exe) = value.get("executable").and_then(serde_json::Value::as_str) {
            let lane = classify_lane(&package, target_name, kind);
            binaries.push(TestBinary {
                package,
                target: target_name.to_owned(),
                kind: kind.to_owned(),
                executable: PathBuf::from(exe),
                lane,
            });
        }
    }

    Ok((binaries, zenui_rlib))
}

fn extract_package_name(artifact: &serde_json::Value) -> String {
    // Cargo v2 package_id 形如 `path+file:///.../crates/zenui#0.1.0`（目录名即包名）
    // 或 `path+file:///.../crates/windows#zenui-windows@0.1.0`（显式包名）；
    // 旧格式形如 `zenui 0.1.0 (...)`。
    if let Some(pkg_id) = artifact
        .get("package_id")
        .and_then(serde_json::Value::as_str)
    {
        if let Some((prefix, frag)) = pkg_id.rsplit_once('#') {
            if let Some((name, _)) = frag.split_once('@') {
                return name.to_owned();
            }
            if let Some(dir_name) = prefix.trim_end_matches('/').rsplit('/').next()
                && !dir_name.is_empty()
            {
                return dir_name.to_owned();
            }
        }
        if let Some((name, _)) = pkg_id.split_once(' ') {
            return name.to_owned();
        }
    }
    artifact
        .pointer("/target/name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("unknown")
        .to_owned()
}

/// 并发调度无头泳道（Lane A）与串行 GPU/UIA 泳道（Lane B）执行已编译测试二进制。
pub fn execute_test_lanes(
    workspace: &Workspace,
    build_env: &BuildEnv,
    plan: &CompiledTestPlan,
    package_filter: Option<&BTreeSet<String>>,
    extra_global_pool_race_runs: usize,
) -> Result<Vec<BinaryRunResult>, String> {
    let rustc_path = build_env.resolve_rustc()?;
    let mut headless: Vec<TestBinary> = Vec::new();
    let mut gpu_serial: Vec<TestBinary> = Vec::new();

    for bin in &plan.binaries {
        if let Some(filter) = package_filter
            && !filter.contains(&bin.package)
        {
            continue;
        }
        match bin.lane {
            TestLane::HeadlessParallel => headless.push(bin.clone()),
            TestLane::GpuUiaSerial => gpu_serial.push(bin.clone()),
        }
    }

    // LPT 排程：把最重的无头套件排在最前，消除并发长尾。
    headless.sort_by(|a, b| {
        headless_priority(b)
            .cmp(&headless_priority(a))
            .then_with(|| a.package.cmp(&b.package))
            .then_with(|| a.target.cmp(&b.target))
    });
    gpu_serial.sort_by(|a, b| {
        a.package
            .cmp(&b.package)
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.target.cmp(&b.target))
    });

    // 触及全局驻留池 crate 时，对已编好的 lib 二进制额外默认多线程复跑（0 秒重编）。
    let race_bins: Vec<TestBinary> = if extra_global_pool_race_runs > 0 {
        headless
            .iter()
            .filter(|b| {
                b.kind == "lib"
                    && matches!(
                        b.package.as_str(),
                        "zenui-css"
                            | "zenui-css-ir"
                            | "zenui-css-value-parse"
                            | "zenui-css-parse"
                            | "zenui-style"
                            | "zenui-tailwind"
                    )
            })
            .cloned()
            .collect()
    } else {
        Vec::new()
    };

    let total_cpus = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(8);
    // 为串行 GPU/UIA 泳道保留 CPU 余量，避免无头泳道瞬时打满核心拖慢宿主/渲染时敏测试。
    let headless_workers = (total_cpus / 6).clamp(2, 4).min(headless.len().max(1));
    let per_binary_threads = (total_cpus / (headless_workers + 1)).clamp(2, 6);

    let queue = Mutex::new(VecDeque::from(headless));
    let results: Mutex<Vec<BinaryRunResult>> = Mutex::new(Vec::new());
    let failures: Mutex<Vec<String>> = Mutex::new(Vec::new());

    std::thread::scope(|scope| {
        // 泳道 B：独占 1 个线程严格串行执行全部 GPU/UIA/Windows 二进制。
        if !gpu_serial.is_empty() {
            scope.spawn(|| {
                for bin in &gpu_serial {
                    match run_single_binary(
                        workspace,
                        bin,
                        Some(1),
                        plan.zenui_rlib.as_deref(),
                        &rustc_path,
                        None,
                        None,
                    ) {
                        Ok(res) => results.lock().expect("results").push(res),
                        Err(err) => failures.lock().expect("failures").push(err),
                    }
                }
            });
        }

        // 泳道 A：多工作线程并发执行无头测试二进制。
        for _ in 0..headless_workers {
            scope.spawn(|| {
                loop {
                    let next = queue.lock().expect("queue").pop_front();
                    let Some(bin) = next else {
                        break;
                    };
                    let is_compile_fail = bin.package == "zenui" && bin.target == "compile_fail";
                    let threads = if is_compile_fail {
                        Some(1)
                    } else {
                        Some(per_binary_threads)
                    };
                    let ui_test_jobs = is_compile_fail.then_some(per_binary_threads);
                    match run_single_binary(
                        workspace,
                        &bin,
                        threads,
                        plan.zenui_rlib.as_deref(),
                        &rustc_path,
                        ui_test_jobs,
                        None,
                    ) {
                        Ok(res) => results.lock().expect("results").push(res),
                        Err(err) => failures.lock().expect("failures").push(err),
                    }
                }
            });
        }
    });

    // 额外默认并行竞态复跑（不传 `--test-threads=1`，模拟 CI 默认多线程环境）。
    if failures.lock().expect("failures").is_empty() && !race_bins.is_empty() {
        for round in 1..=extra_global_pool_race_runs {
            for bin in &race_bins {
                let tag = format!("race#{round}");
                match run_single_binary(
                    workspace,
                    bin,
                    None,
                    plan.zenui_rlib.as_deref(),
                    &rustc_path,
                    None,
                    Some(&tag),
                ) {
                    Ok(res) => results.lock().expect("results").push(res),
                    Err(err) => failures.lock().expect("failures").push(err),
                }
            }
        }
    }

    let failures = failures.into_inner().expect("failures");
    if !failures.is_empty() {
        return Err(failures.join("\n\n"));
    }

    let mut results = results.into_inner().expect("results");
    results.sort_by_key(|a| std::cmp::Reverse(a.duration));
    Ok(results)
}

#[allow(clippy::too_many_arguments)]
fn run_single_binary(
    workspace: &Workspace,
    bin: &TestBinary,
    test_threads: Option<usize>,
    zenui_rlib: Option<&Path>,
    rustc_path: &Path,
    ui_test_jobs: Option<usize>,
    tag: Option<&str>,
) -> Result<BinaryRunResult, String> {
    let label = match tag {
        Some(t) => format!("{}::{} ({}, {t})", bin.package, bin.target, bin.kind),
        None => format!("{}::{} ({})", bin.package, bin.target, bin.kind),
    };
    let manifest_dir = workspace
        .package(&bin.package)
        .map(|p| p.dir.as_path())
        .unwrap_or(workspace.root.as_path());

    let started = Instant::now();
    let mut cmd = Command::new(&bin.executable);
    // 复刻 Cargo 执行测试时的工作目录与核心环境变量，保证相对路径夹具与 `compile_fail` 行为一致。
    cmd.current_dir(manifest_dir);
    cmd.env("CARGO_MANIFEST_DIR", manifest_dir);
    cmd.env("CARGO_PKG_NAME", &bin.package);
    if bin.package == "zenui" && bin.target == "compile_fail" {
        cmd.env("RUSTC", rustc_path);
        if let Some(rlib) = zenui_rlib {
            cmd.env("ZENUI_UI_TEST_RLIB", rlib);
        }
        if let Some(jobs) = ui_test_jobs {
            cmd.env("ZENUI_UI_TEST_JOBS", jobs.to_string());
        }
    }
    if let Some(threads) = test_threads {
        cmd.arg(format!("--test-threads={threads}"));
    }
    cmd.arg("--color=never");

    let output = cmd.output().map_err(|e| {
        format!(
            "无法执行测试二进制 {label} ({}): {e}",
            bin.executable.display()
        )
    })?;
    let duration = started.elapsed();

    let lane_tag = match bin.lane {
        TestLane::HeadlessParallel => "cpu",
        TestLane::GpuUiaSerial => "gpu",
    };

    if !output.status.success() {
        eprintln!(
            "    [{lane_tag}] {label} FAILED ({:.2}s)",
            duration.as_secs_f64()
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "测试失败：{label}（退出码 {:?}，耗时 {:.2}s）\n--- stdout ---\n{}\n--- stderr ---\n{}",
            output.status.code(),
            duration.as_secs_f64(),
            stdout.trim(),
            stderr.trim()
        ));
    }

    println!(
        "    [{lane_tag}] {label} ok ({:.2}s)",
        duration.as_secs_f64()
    );

    Ok(BinaryRunResult {
        label,
        lane: bin.lane,
        duration,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lane_classification_isolates_gpu_and_windows_targets() {
        assert_eq!(
            classify_lane("zenui-windows", "zenui_windows", "lib"),
            TestLane::GpuUiaSerial
        );
        assert_eq!(
            classify_lane("zenui-render", "gpu", "test"),
            TestLane::GpuUiaSerial
        );
        assert_eq!(
            classify_lane("zenui-render", "zenui_render", "lib"),
            TestLane::GpuUiaSerial
        );
        assert_eq!(
            classify_lane("zenui-render", "scene", "test"),
            TestLane::HeadlessParallel
        );
        assert_eq!(
            classify_lane("zenui-render", "future_gpu_suite", "test"),
            TestLane::GpuUiaSerial
        );
        assert_eq!(
            classify_lane("zenui-gallery", "zenui_gallery", "lib"),
            TestLane::GpuUiaSerial
        );
        assert_eq!(
            classify_lane("zenui-style", "zenui_style", "lib"),
            TestLane::HeadlessParallel
        );
        assert_eq!(
            classify_lane("zenui", "compile_fail", "test"),
            TestLane::HeadlessParallel
        );
    }

    #[test]
    fn parses_cargo_json_artifacts_for_test_binaries_and_zenui_rlib() {
        let sample = concat!(
            "{\"reason\":\"compiler-artifact\",\"package_id\":\"path+file:///repo/crates/zenui#0.1.0\",",
            "\"target\":{\"kind\":[\"lib\"],\"name\":\"zenui\"},\"profile\":{\"test\":false},",
            "\"filenames\":[\"/target/debug/deps/libzenui-abc123.rlib\"],\"executable\":null}\n",
            "{\"reason\":\"compiler-artifact\",\"package_id\":\"path+file:///repo/crates/windows#zenui-windows@0.1.0\",",
            "\"target\":{\"kind\":[\"test\"],\"name\":\"hidden_smoke\"},\"profile\":{\"test\":true},",
            "\"filenames\":[],\"executable\":\"/target/debug/deps/hidden_smoke-999.exe\"}\n",
        );
        let (bins, rlib) = parse_cargo_artifacts(sample).expect("parse json");
        assert_eq!(
            rlib,
            Some(PathBuf::from("/target/debug/deps/libzenui-abc123.rlib"))
        );
        assert_eq!(bins.len(), 1);
        assert_eq!(bins[0].package, "zenui-windows");
        assert_eq!(bins[0].target, "hidden_smoke");
        assert_eq!(bins[0].lane, TestLane::GpuUiaSerial);
    }
}
