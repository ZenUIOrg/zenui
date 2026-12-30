//! 通过公开 `zenui` facade 编译失败与编译通过用例，固定编译期诊断。
//!
//! 零第三方依赖并行直调 `rustc --emit=metadata`：直接复用 Cargo 已编好的
//! `libzenui-*.rlib` 与同目录 `deps/` 传递依赖，不另建子 workspace 重编依赖树；
//! 设置 `ZENUI_BLESS=1` 或 `TRYBUILD=overwrite` 可原地更新 `.stderr` 快照。

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CaseKind {
    Pass,
    CompileFail,
}

struct Case {
    kind: CaseKind,
    rel_path: String,
    abs_path: PathBuf,
    stderr_path: Option<PathBuf>,
}

/// 临时输出目录 RAII 守卫：即使测试 panic 也自动清理，不污染系统临时目录。
struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn public_macro_inputs_compile_or_emit_expected_diagnostics() {
    // 锚定当前测试二进制确实针对 `zenui` facade 链接。
    let _ = core::any::type_name::<zenui::Runtime>();

    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("crates/zenui lives two levels below workspace root")
        .to_path_buf();
    let (deps_dir, zenui_rlib) = resolve_zenui_rlib();
    let rustc = resolve_rustc();
    let bless = std::env::var_os("ZENUI_BLESS").is_some_and(|v| v == "1" || v == "true")
        || std::env::var_os("TRYBUILD").is_some_and(|v| v == "overwrite");

    let cases = collect_cases(&manifest_dir);
    assert!(
        !cases.is_empty(),
        "expected compile_fail and pass test fixtures under tests/compile_fail/"
    );

    let out_dir = TempDirGuard(std::env::temp_dir().join(format!(
        "zenui-compile-fail-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    )));
    fs::create_dir_all(&out_dir.0).expect("create temporary rustc metadata dir");

    let ws_prefixes = workspace_prefixes(&workspace_root);
    let next_index = AtomicUsize::new(0);
    let failures: Mutex<Vec<(usize, String)>> = Mutex::new(Vec::new());
    let default_workers = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(4)
        .clamp(1, 16);
    let worker_count = std::env::var("ZENUI_UI_TEST_JOBS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(default_workers)
        .clamp(1, 16)
        .min(cases.len());

    std::thread::scope(|scope| {
        for _ in 0..worker_count {
            scope.spawn(|| {
                loop {
                    let idx = next_index.fetch_add(1, Ordering::Relaxed);
                    let Some(case) = cases.get(idx) else {
                        break;
                    };
                    if let Err(message) = run_case(
                        idx,
                        case,
                        &rustc,
                        &workspace_root,
                        &deps_dir,
                        &zenui_rlib,
                        &out_dir.0,
                        &ws_prefixes,
                        bless,
                    ) {
                        failures
                            .lock()
                            .expect("failures mutex")
                            .push((idx, message));
                    }
                }
            });
        }
    });

    let mut failures = failures.into_inner().expect("failures mutex");
    if !failures.is_empty() {
        failures.sort_by_key(|(idx, _)| *idx);
        let report = failures
            .into_iter()
            .map(|(_, msg)| msg)
            .collect::<Vec<_>>()
            .join("\n\n");
        panic!("compile_fail UI tests failed:\n\n{report}");
    }
}

/// 定位与当前测试二进制同工具链的 `rustc`：优先采用 `RUSTC` 环境变量，其次查找 `CARGO`
/// 同目录下的 `rustc`（确保 `cargo +nightly test` 等显式工具链调用不回落到 `rust-toolchain.toml`
/// 默认稳定版触发 `E0514`），最后回退到 PATH 中的 `rustc`。
fn resolve_rustc() -> OsString {
    if let Some(rustc) = std::env::var_os("RUSTC").filter(|v| !v.is_empty()) {
        return rustc;
    }
    if let Some(cargo) = std::env::var_os("CARGO")
        && let Some(bin_dir) = Path::new(&cargo).parent()
    {
        let exe_name = if cfg!(windows) { "rustc.exe" } else { "rustc" };
        let sibling = bin_dir.join(exe_name);
        if sibling.is_file() {
            return sibling.into_os_string();
        }
    }
    OsString::from("rustc")
}

/// 定位当前构建产物对应的 `libzenui-*.rlib` 及其 `deps/` 目录。
///
/// 优先级：
/// 1. `xtask gate` 经 Cargo JSON 输出注入的 `ZENUI_UI_TEST_RLIB`；
/// 2. 读取 `<profile>/.fingerprint/zenui-<exe_hash>/test-integration-test-compile_fail.json`
///    中精确记录的 `zenui` 依赖指纹，反查对应的 `deps/libzenui-<unit_hash>.rlib`，确保多 worktree /
///    多特性共享同一 `CARGO_TARGET_DIR` 时仍严格锁定当前测试二进制实际链接的那份 `libzenui`；
/// 3. 兜底扫描 `deps/` 目录并按不晚于当前可执行文件修改时刻的最新副本选取。
fn resolve_zenui_rlib() -> (PathBuf, PathBuf) {
    if let Some(explicit) = std::env::var_os("ZENUI_UI_TEST_RLIB").filter(|v| !v.is_empty()) {
        let rlib = PathBuf::from(explicit);
        let deps = rlib
            .parent()
            .expect("ZENUI_UI_TEST_RLIB has a parent deps directory")
            .to_path_buf();
        assert!(
            rlib.is_file(),
            "ZENUI_UI_TEST_RLIB does not exist: {}",
            rlib.display()
        );
        return (deps, rlib);
    }

    let exe = std::env::current_exe().expect("resolve current test executable path");
    let deps_dir = exe
        .parent()
        .expect("test executable resides in target/<profile>/deps")
        .to_path_buf();

    if let Some(exact) = resolve_zenui_rlib_from_fingerprint(&exe, &deps_dir) {
        return (deps_dir, exact);
    }

    let exe_mtime = fs::metadata(&exe).and_then(|m| m.modified()).ok();

    let mut candidates: Vec<(SystemTime, PathBuf)> = fs::read_dir(&deps_dir)
        .unwrap_or_else(|e| panic!("read deps dir {}: {e}", deps_dir.display()))
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_str()?;
            // 严格匹配 `libzenui-<hash>.rlib`，避免误命中 `libzenui_ui-*` 等前缀重叠 crate。
            if name.starts_with("libzenui-") && name.ends_with(".rlib") {
                let mtime = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                Some((mtime, path))
            } else {
                None
            }
        })
        .collect();

    assert!(
        !candidates.is_empty(),
        "no libzenui-*.rlib found beside test binary in {}",
        deps_dir.display()
    );

    // 若同目录残留旧特征构建的 rlib，优先取与当前测试可执行文件最接近且不晚于其链接时刻的最新副本。
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let chosen = if let Some(limit) = exe_mtime {
        candidates
            .iter()
            .find(|(mtime, _)| *mtime <= limit)
            .unwrap_or(&candidates[0])
            .1
            .clone()
    } else {
        candidates[0].1.clone()
    };

    (deps_dir, chosen)
}

/// 通过 Cargo `.fingerprint` 记录精确解析当前 `compile_fail-<exe_hash>` 实际链接的 `libzenui-*.rlib`。
fn resolve_zenui_rlib_from_fingerprint(exe: &Path, deps_dir: &Path) -> Option<PathBuf> {
    let stem = exe.file_stem()?.to_str()?;
    let exe_hash = stem.strip_prefix("compile_fail-")?;
    if exe_hash.is_empty() {
        return None;
    }
    let profile_dir = deps_dir.parent()?;
    let fingerprint_root = profile_dir.join(".fingerprint");
    let test_fp_path = fingerprint_root
        .join(format!("zenui-{exe_hash}"))
        .join("test-integration-test-compile_fail.json");
    let test_fp_json = fs::read_to_string(test_fp_path).ok()?;
    let dep_fp = parse_zenui_dep_fingerprint(&test_fp_json)?;
    let (le_hex, be_hex) = format_fingerprint_hex(dep_fp);

    for entry in fs::read_dir(&fingerprint_root).ok()?.filter_map(Result::ok) {
        let dir_name = entry.file_name();
        let Some(dir_str) = dir_name.to_str() else {
            continue;
        };
        let Some(unit_hash) = dir_str.strip_prefix("zenui-") else {
            continue;
        };
        let lib_fp_file = entry.path().join("lib-zenui");
        let Ok(contents) = fs::read_to_string(lib_fp_file) else {
            continue;
        };
        let trimmed = contents.trim();
        if trimmed == le_hex || trimmed == be_hex {
            let candidate = deps_dir.join(format!("libzenui-{unit_hash}.rlib"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// 从 Cargo `.fingerprint/.../test-integration-test-compile_fail.json` 的 `deps` 数组提取
/// `zenui` 依赖的 64 位指纹值（格式形如 `[<id>,"zenui",false,<u64>]`）。
fn parse_zenui_dep_fingerprint(json: &str) -> Option<u64> {
    let needle = ",\"zenui\",";
    let mut search = json;
    while let Some(pos) = search.find(needle) {
        let after = &search[pos + needle.len()..];
        if let Some(rest) = after
            .strip_prefix("false,")
            .or_else(|| after.strip_prefix("true,"))
        {
            let digits_len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
            if digits_len > 0
                && rest.as_bytes().get(digits_len) == Some(&b']')
                && let Ok(val) = rest[..digits_len].parse::<u64>()
            {
                return Some(val);
            }
        }
        search = after;
    }
    None
}

fn format_fingerprint_hex(value: u64) -> (String, String) {
    let to_hex = |bytes: [u8; 8]| {
        let mut s = String::with_capacity(16);
        for b in bytes {
            use std::fmt::Write as _;
            let _ = write!(&mut s, "{b:02x}");
        }
        s
    };
    (to_hex(value.to_le_bytes()), to_hex(value.to_be_bytes()))
}

fn collect_cases(manifest_dir: &Path) -> Vec<Case> {
    let base = manifest_dir.join("tests").join("compile_fail");
    let pass_dir = base.join("pass");

    let mut cases = Vec::new();
    for entry in sorted_rs_files(&pass_dir) {
        let file_name = entry
            .file_name()
            .expect("rs file name")
            .to_string_lossy()
            .into_owned();
        cases.push(Case {
            kind: CaseKind::Pass,
            rel_path: format!("tests/compile_fail/pass/{file_name}"),
            abs_path: entry,
            stderr_path: None,
        });
    }
    for entry in sorted_rs_files(&base) {
        let file_name = entry
            .file_name()
            .expect("rs file name")
            .to_string_lossy()
            .into_owned();
        let stderr_path = entry.with_extension("stderr");
        cases.push(Case {
            kind: CaseKind::CompileFail,
            rel_path: format!("tests/compile_fail/{file_name}"),
            abs_path: entry,
            stderr_path: Some(stderr_path),
        });
    }
    cases
}

fn sorted_rs_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("read fixture dir {}: {e}", dir.display()))
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|ext| ext == "rs"))
        .collect();
    files.sort();
    files
}

#[allow(clippy::too_many_arguments)]
fn run_case(
    idx: usize,
    case: &Case,
    rustc: &OsString,
    workspace_root: &Path,
    deps_dir: &Path,
    zenui_rlib: &Path,
    out_dir: &Path,
    ws_prefixes: &[String],
    bless: bool,
) -> Result<(), String> {
    let crate_name = format!("ui_case_{idx:03}");
    let out_meta = out_dir.join(format!("{crate_name}.rmeta"));

    let mut cmd = Command::new(rustc);
    // 以工作区根作为工作目录，确保 rustc 能定位 `libzenui.rlib` 记录的 `crates/...`
    // 相对源码并输出与 `cargo` 一致的诊断片段。
    let ws_rel_source = format!("crates/zenui/{}", case.rel_path);
    cmd.current_dir(workspace_root)
        .arg("--edition=2024")
        .arg("--crate-type=bin")
        .arg("--crate-name")
        .arg(&crate_name)
        .arg("--emit=metadata")
        .arg("--color=never")
        .arg("--error-format=human")
        .arg("-L")
        .arg(format!("dependency={}", deps_dir.display()))
        .arg("--extern")
        .arg(format!("zenui={}", zenui_rlib.display()))
        .arg("-o")
        .arg(&out_meta)
        .arg(&ws_rel_source);

    let output = cmd
        .output()
        .map_err(|e| format!("{}: failed to spawn rustc: {e}", case.rel_path))?;
    let _ = fs::remove_file(&out_meta);

    let raw_stderr = String::from_utf8_lossy(&output.stderr);
    match case.kind {
        CaseKind::Pass => {
            if output.status.success() {
                Ok(())
            } else {
                Err(format!(
                    "[PASS FAILED] {} failed to compile (exit {:?}):\n{}",
                    case.rel_path,
                    output.status.code(),
                    raw_stderr
                ))
            }
        }
        CaseKind::CompileFail => {
            if output.status.success() {
                return Err(format!(
                    "[COMPILE_FAIL UNEXPECTEDLY PASSED] {} compiled without error",
                    case.rel_path
                ));
            }
            let actual = normalize_stderr(&raw_stderr, ws_prefixes);
            let stderr_path = case.stderr_path.as_ref().expect("compile_fail stderr path");
            if bless {
                let mut content = actual;
                if !content.is_empty() && !content.ends_with('\n') {
                    content.push('\n');
                }
                fs::write(stderr_path, content)
                    .map_err(|e| format!("write {}: {e}", stderr_path.display()))?;
                return Ok(());
            }
            let expected_raw = fs::read_to_string(stderr_path).map_err(|e| {
                format!(
                    "[MISSING SNAPSHOT] {} (for {}): {e}\nActual output:\n{actual}",
                    stderr_path.display(),
                    case.abs_path.display()
                )
            })?;
            let expected = normalize_line_endings(&expected_raw);
            if actual == expected {
                Ok(())
            } else {
                Err(format!(
                    "[STDERR MISMATCH] {}\n--- expected ({}) ---\n{}\n--- actual ---\n{}",
                    case.rel_path,
                    stderr_path.display(),
                    expected,
                    actual
                ))
            }
        }
    }
}

/// 收集所有可能出现在 rustc 诊断中的工作区根路径前缀（含 Windows 原生与去 `\\?\` 规范化形式）。
fn workspace_prefixes(workspace_root: &Path) -> Vec<String> {
    let mut prefixes = Vec::new();
    let mut push_variants = |p: &Path| {
        let s = p.to_string_lossy().replace('\\', "/");
        let trimmed = s.trim_end_matches('/').to_owned();
        if !trimmed.is_empty() && !prefixes.contains(&trimmed) {
            prefixes.push(trimmed.clone());
        }
        if let Some(stripped) = trimmed.strip_prefix("//?/")
            && !prefixes.iter().any(|x| x == stripped)
        {
            prefixes.push(stripped.to_owned());
        }
    };
    push_variants(workspace_root);
    if let Ok(canon) = fs::canonicalize(workspace_root) {
        push_variants(&canon);
    }
    // 长前缀优先，防止短前缀先匹配导致残余路径。
    prefixes.sort_by_key(|p| std::cmp::Reverse(p.len()));
    prefixes
}

fn normalize_line_endings(input: &str) -> String {
    input
        .replace("\r\n", "\n")
        .trim_end_matches('\n')
        .to_owned()
}

/// 将原始 `rustc` human 诊断规范化为跨平台、行号无关的稳定快照格式（与既有 `.stderr` 完全兼容）。
fn normalize_stderr(raw: &str, ws_prefixes: &[String]) -> String {
    let text = raw.replace("\r\n", "\n");
    let mut lines: Vec<String> = Vec::new();
    let mut ws_gutter_width: Option<usize> = None;

    for raw_line in text.lines() {
        let line = raw_line.trim_end();

        // 跳过编译末尾汇总行（不同 rustc 小版本或告警计数变化时会抖动）。
        if is_compiler_summary_line(line) {
            ws_gutter_width = None;
            continue;
        }

        // 处理 `--> <path>` 与 `::: <path>` 定位行。
        if let Some((indent, arrow, path_part)) = split_location_line(line) {
            let norm_path = normalize_location_path(path_part, ws_prefixes);
            if norm_path.starts_with("$WORKSPACE/") {
                let without_loc = strip_trailing_line_col(&norm_path);
                ws_gutter_width = Some(indent + 1);
                lines.push(format!("{}{arrow} {without_loc}", " ".repeat(indent)));
            } else {
                ws_gutter_width = None;
                lines.push(format!("{}{arrow} {norm_path}", " ".repeat(indent)));
            }
            continue;
        }

        if let Some(gutter_width) = ws_gutter_width {
            if let Some(rewritten) = rewrite_workspace_gutter(line, gutter_width) {
                lines.push(rewritten);
                continue;
            }
            if line == "..." {
                lines.push("...".to_owned());
                continue;
            }
            if line.is_empty()
                || line.starts_with("error")
                || line.starts_with("warning")
                || line.starts_with("note:")
                || line.starts_with("help:")
            {
                ws_gutter_width = None;
            }
        }

        lines.push(normalize_impl_count_line(line));
    }

    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    unindent_workspace_diagnostics(&mut lines);
    lines.join("\n")
}

/// 当单个诊断块因 `$WORKSPACE/...` 中的大行号（如 4 位数）撑宽了整块左缩进，
/// 而在隐藏工作区行号后只剩 1–2 位数行号时，按块统一回退多余的公共左缩进；若块内独立子诊断的
/// `$WORKSPACE/...` 片段本身仍带额外缩进（例如 fixture 用 1 空格而独立 note 用 4 空格），
/// 再逐片段收敛到同一目标缩进，与既有 `.stderr` 快照完全一致。
fn unindent_workspace_diagnostics(lines: &mut [String]) {
    let mut i = 0;
    while i < lines.len() {
        // 以空行切分顶级诊断块。
        let start = i;
        let mut end = i + 1;
        while end < lines.len() && !lines[end].is_empty() {
            end += 1;
        }
        let block = &mut lines[start..end];
        let has_workspace = block
            .iter()
            .any(|l| split_location_line(l).is_some_and(|(_, _, p)| p.starts_with("$WORKSPACE/")));
        if has_workspace {
            let min_arrow_indent = block
                .iter()
                .filter_map(|l| split_location_line(l).map(|(indent, _, _)| indent))
                .min();
            let target_indent = block
                .iter()
                .filter_map(|l| visible_gutter_digit_width(l))
                .max()
                .unwrap_or(1);
            if let Some(indent) = min_arrow_indent {
                let excess = indent.saturating_sub(target_indent);
                if excess > 0 {
                    for line in block.iter_mut() {
                        if line.bytes().take(excess).all(|b| b == b' ')
                            && line.len() >= excess
                            && !line.starts_with("error")
                            && !line.starts_with("warning")
                            && !line.starts_with("note:")
                            && !line.starts_with("help:")
                            && line != "..."
                        {
                            line.drain(..excess);
                        }
                    }
                }
            }

            // 若同块内存在独立 `$WORKSPACE/` 片段的箭头缩进仍宽于 `target_indent`，单独回退该片段。
            let mut active_ws_excess: usize = 0;
            for line in block.iter_mut() {
                if let Some((indent, _, path)) = split_location_line(line) {
                    if path.starts_with("$WORKSPACE/") {
                        active_ws_excess = indent.saturating_sub(target_indent);
                        if active_ws_excess > 0 && line.len() >= active_ws_excess {
                            line.drain(..active_ws_excess);
                        }
                    } else {
                        active_ws_excess = 0;
                    }
                    continue;
                }
                if active_ws_excess > 0 {
                    if line.starts_with("error")
                        || line.starts_with("warning")
                        || line.starts_with("note:")
                        || line.starts_with("help:")
                    {
                        active_ws_excess = 0;
                    } else if line != "..."
                        && line.len() >= active_ws_excess
                        && line.bytes().take(active_ws_excess).all(|b| b == b' ')
                    {
                        line.drain(..active_ws_excess);
                    }
                }
            }
        }
        i = end + 1;
    }
}

/// 若行为带数字行号的源码片段（如 `  5 | ...`、` 12 ~ ...`、`  5 - ...`、`  5 + ...`），返回数字位数。
fn visible_gutter_digit_width(line: &str) -> Option<usize> {
    let trimmed = line.trim_start_matches(' ');
    let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let after = &trimmed[digits..];
    if after.starts_with(" | ")
        || after == " |"
        || after.starts_with(" - ")
        || after.starts_with(" + ")
        || after.starts_with(" ~ ")
    {
        Some(digits)
    } else {
        None
    }
}

fn is_compiler_summary_line(line: &str) -> bool {
    line.starts_with("error: aborting due to ")
        || line.starts_with("For more information about this error, try ")
        || line.starts_with("Some errors have detailed explanations: ")
        || line.starts_with("For more information about an error, try ")
        || is_warning_emitted_summary(line)
}

fn is_warning_emitted_summary(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("warning: ") else {
        return false;
    };
    rest.ends_with(" warning emitted") || rest.ends_with(" warnings emitted")
}

fn split_location_line(line: &str) -> Option<(usize, &'static str, &str)> {
    let indent = line.bytes().take_while(|b| *b == b' ').count();
    let rest = &line[indent..];
    if let Some(path) = rest.strip_prefix("--> ") {
        Some((indent, "-->", path))
    } else if let Some(path) = rest.strip_prefix("::: ") {
        Some((indent, ":::", path))
    } else {
        None
    }
}

fn normalize_location_path(path_part: &str, ws_prefixes: &[String]) -> String {
    let forward = path_part.replace('\\', "/");
    if let Some(rest) = forward.strip_prefix("crates/zenui/tests/compile_fail/") {
        return format!("tests/compile_fail/{rest}");
    }
    if forward.starts_with("crates/") {
        return format!("$WORKSPACE/{forward}");
    }
    for prefix in ws_prefixes {
        if let Some(rest) = forward.strip_prefix(prefix.as_str())
            && rest.starts_with('/')
        {
            if let Some(cf) = rest.strip_prefix("/crates/zenui/tests/compile_fail/") {
                return format!("tests/compile_fail/{cf}");
            }
            return format!("$WORKSPACE{rest}");
        }
        // Windows 大小写不敏感匹配驱动器盘符（如 `e:/...` vs `E:/...`），使用 `get` 保证 UTF-8 边界安全。
        if let Some(head) = forward.get(..prefix.len())
            && forward.as_bytes().get(prefix.len()) == Some(&b'/')
            && head.eq_ignore_ascii_case(prefix)
        {
            let rest = &forward[prefix.len()..];
            if let Some(cf) = rest.strip_prefix("/crates/zenui/tests/compile_fail/") {
                return format!("tests/compile_fail/{cf}");
            }
            return format!("$WORKSPACE{rest}");
        }
    }
    forward
}

fn strip_trailing_line_col(path_with_loc: &str) -> &str {
    // 依次剥离末尾 `:col` 与 `:line` 数字段。
    let mut s = path_with_loc;
    for _ in 0..2 {
        let Some((head, tail)) = s.rsplit_once(':') else {
            break;
        };
        if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) {
            s = head;
        } else {
            break;
        }
    }
    s
}

fn rewrite_workspace_gutter(line: &str, gutter_width: usize) -> Option<String> {
    let (prefix, rest) = line.split_once('|')?;
    if !prefix.bytes().all(|b| b == b' ' || b.is_ascii_digit()) {
        return None;
    }
    let spaces = " ".repeat(gutter_width);
    if rest.is_empty() {
        Some(format!("{spaces}|"))
    } else {
        Some(format!("{spaces}|{rest}"))
    }
}

fn normalize_impl_count_line(line: &str) -> String {
    let trimmed = line.trim_start();
    if let Some(rest) = trimmed.strip_prefix("and ")
        && let Some(num) = rest.strip_suffix(" others")
        && !num.is_empty()
        && num.bytes().all(|b| b.is_ascii_digit())
    {
        let indent = line.len() - trimmed.len();
        return format!("{}and $N others", &line[..indent]);
    }
    line.to_owned()
}

#[cfg(test)]
mod normalizer_tests {
    use super::*;

    #[test]
    fn normalizes_workspace_paths_line_numbers_and_impl_counts() {
        let raw = concat!(
            "error[E0277]: the trait bound `bool: IntoAttr` is not satisfied\r\n",
            "    --> crates\\zenui\\tests\\compile_fail\\bare_bool_attr.rs:5:62\r\n",
            "     |\r\n",
            "   5 |     let _ = view! { <button disabled={blocked} /> };\r\n",
            "     |                                      ^^^^^^^^^\r\n",
            "     = help: the following other types implement trait `IntoAttr`:\r\n",
            "               u32\r\n",
            "             and 14 others\r\n",
            "note: required by a bound in `zenui::view::keyed_attr`\r\n",
            "    --> crates\\view\\src\\plan.rs:1650:65\r\n",
            "     |\r\n",
            "1650 | pub fn keyed_attr(name: &'static str, value: impl IntoAttr) -> Attr {\r\n",
            "     |                                                   ^^^^^^^^ required\r\n",
            "\r\n",
            "error: aborting due to 1 previous error\r\n",
            "\r\n",
            "For more information about this error, try `rustc --explain E0277`.\r\n",
        );

        let prefixes = vec!["E:/worktree/zenui".to_owned()];
        let normalized = normalize_stderr(raw, &prefixes);
        assert!(normalized.contains(" --> tests/compile_fail/bare_bool_attr.rs:5:62"));
        assert!(normalized.contains("\n5 |     let _ = view!"));
        assert!(normalized.contains("\n          and $N others\n"));
        assert!(normalized.contains("\n --> $WORKSPACE/crates/view/src/plan.rs\n"));
        assert!(
            normalized.contains(
                "  |\n  | pub fn keyed_attr(name: &'static str, value: impl IntoAttr) -> Attr {"
            ),
            "{normalized}"
        );
        assert!(!normalized.contains("aborting due to"));
        assert!(!normalized.contains("For more information"));
    }

    #[test]
    fn normalizes_mixed_indent_separate_workspace_note_and_parses_fingerprint() {
        let raw = concat!(
            "error[E0277]: mismatch\n",
            " --> crates/zenui/tests/compile_fail/bare_bool_attr.rs:5:10\n",
            "  |\n",
            "5 |     bad();\n",
            "  |     ^^^\n",
            "note: defined here\n",
            "    --> crates/view/src/plan.rs:1650:1\n",
            "     |\n",
            "1650 | pub fn keyed_attr() {}\n",
            "     | ^^^^^^^^^^^^^^^^^\n",
        );
        let normalized = normalize_stderr(raw, &["/repo".to_owned()]);
        assert!(
            normalized.contains(
                "note: defined here\n --> $WORKSPACE/crates/view/src/plan.rs\n  |\n  | pub fn keyed_attr() {}\n  | ^^^^^^^^^^^^^^^^^"
            ),
            "{normalized}"
        );

        let sample_fp = r#"{"deps":[[13478677583248472123,"zenui_ui",false,1636722699554094334],[17497435030832213366,"zenui",false,17713653520363183395]]}"#;
        let fp = parse_zenui_dep_fingerprint(sample_fp).expect("parse zenui dep fp");
        assert_eq!(fp, 17713653520363183395);
        let (le_hex, _) = format_fingerprint_hex(fp);
        assert_eq!(le_hex, "235d989b068ad3f5");
    }
}
