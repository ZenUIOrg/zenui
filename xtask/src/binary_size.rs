//! 可复现二进制体积、PE 节区/IAT 导入表与 `/lldmap` 逐 crate 归因报告器
//!（`cargo run -p xtask --locked -- binary-size`）。
//!
//! 面向默认模板（`templates/minimal-app`）或指定清单，在单个或多个 Cargo profile
//! （`release` / `release-dist` / `release-size` / `release-abort`）下执行真实构建：
//! - 通过 `cargo metadata` 自动解析唯一 `--bin <name>`，使 `cargo rustc --bin <name> -- ...`
//!   在同时拥有 `lib` 与 `bin` 目标的包上也能安全传入 release 链接器参数；
//! - Windows MSVC 下仅对 release 系列构建传入 `/OPT:REF`、`/OPT:ICF` 与 `/lldmap:<path>`，
//!   输出逐 crate 字节占比与禁用符号命中；
//! - 纯安全 Rust 解析 PE32 / PE32+ 节区表与 Import Address Table（IAT）导入 DLL 列表，
//!   支持 `--clean-target` 洁净目录复测、`--forbid-symbol` 与 `--budget <path>` 闭默认门禁。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::metadata;

const DEFAULT_MANIFEST: &str = "templates/minimal-app/Cargo.toml";
const DEFAULT_BUDGET: &str = "budgets/binary_size.json";
const ALL_PROFILES: &[&str] = &["release", "release-dist", "release-size", "release-abort"];
const TOP_CRATES_LIMIT: usize = 20;
const USAGE: &str = "用法：cargo run -p xtask --locked -- binary-size [--profile <release|release-dist|release-size|release-abort|all>] [--manifest-path <path>] [--package <name>] [--bin <name>] [--features <list>] [--no-default-features] [--clean-target] [--check-budget] [--budget <path>] [--preset <name>] [--forbid-symbol <substr>] [--json]";

static TEMP_SEQ: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Debug, PartialEq, Eq)]
struct Options {
    profiles: Vec<String>,
    manifest_path: Option<PathBuf>,
    package: Option<String>,
    bin: Option<String>,
    features: Option<String>,
    no_default_features: bool,
    clean_target: bool,
    budget_path: Option<PathBuf>,
    preset: Option<String>,
    forbid_symbols: Vec<String>,
    json: bool,
    show_help: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            profiles: vec!["release".to_owned()],
            manifest_path: None,
            package: None,
            bin: None,
            features: None,
            no_default_features: false,
            clean_target: false,
            budget_path: None,
            preset: None,
            forbid_symbols: Vec::new(),
            json: false,
            show_help: false,
        }
    }
}

/// 单个可执行文件节区的原始与虚拟字节占用。
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SectionSize {
    pub name: String,
    pub raw_bytes: u64,
    pub virtual_bytes: u64,
}

/// 单个 crate / 对象归属在 `/lldmap` 中的字节归因。
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CrateSize {
    pub crate_name: String,
    pub text_bytes: u64,
    pub rdata_bytes: u64,
    pub total_bytes: u64,
}

/// PE 解析摘要（子系统、节区与 IAT 导入 DLL 列表）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeInfo {
    pub subsystem: Option<u16>,
    pub sections: Vec<SectionSize>,
    pub imports: Vec<String>,
}

/// `/lldmap` 归因与禁用符号扫描摘要。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LldMapSummary {
    pub top_crates: Vec<CrateSize>,
    pub forbidden_symbol_hits: Vec<String>,
    pub parsed_chunks: usize,
    pub parsed_symbols: usize,
}

/// 单个 profile 下一次构建产出的可执行文件体积摘要。
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BinarySizeReport {
    pub profile: String,
    pub binary_path: String,
    pub file_bytes: u64,
    pub build_ms: u64,
    pub subsystem: Option<u16>,
    pub sections: Vec<SectionSize>,
    pub imports: Vec<String>,
    pub top_crates: Vec<CrateSize>,
    pub forbidden_symbol_hits: Vec<String>,
}

impl BinarySizeReport {
    fn section_raw(&self, name: &str) -> u64 {
        self.sections
            .iter()
            .filter(|s| s.name == name)
            .map(|s| s.raw_bytes)
            .sum()
    }
}

/// 仓库入库的体积、IAT 与符号预算配置（`budgets/binary_size.json`）。
#[derive(Clone, Debug, Default, Deserialize)]
pub struct SizeBudgetFile {
    #[serde(default)]
    pub forbidden_dlls: Vec<String>,
    #[serde(default)]
    pub forbidden_symbols: Vec<String>,
    #[serde(default)]
    pub presets: BTreeMap<String, BTreeMap<String, u64>>,
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub fn run(args: Vec<String>) -> Result<(), String> {
    let opts = parse_args(&args)?;
    if opts.show_help {
        println!("{USAGE}");
        return Ok(());
    }
    let workspace = metadata::load()?;
    let manifest_path = match &opts.manifest_path {
        Some(path) if path.is_absolute() => path.clone(),
        Some(path) => workspace.root.join(path),
        None => workspace.root.join(DEFAULT_MANIFEST),
    };
    if !manifest_path.is_file() {
        return Err(format!("找不到清单文件：{}", manifest_path.display()));
    }

    let budget = match &opts.budget_path {
        Some(path) => {
            let full = if path.is_absolute() {
                path.clone()
            } else {
                workspace.root.join(path)
            };
            let raw = fs::read_to_string(&full)
                .map_err(|err| format!("读取预算文件 {} 失败：{err}", full.display()))?;
            let parsed: SizeBudgetFile = serde_json::from_str(&raw)
                .map_err(|err| format!("解析预算文件 {} 失败：{err}", full.display()))?;
            Some(parsed)
        }
        None => None,
    };

    let mut forbid_symbols = opts.forbid_symbols.clone();
    if let Some(budget_file) = &budget {
        for sym in &budget_file.forbidden_symbols {
            if !forbid_symbols.contains(sym) {
                forbid_symbols.push(sym.clone());
            }
        }
    }

    let bin_name = resolve_bin_name(
        &workspace.root,
        &manifest_path,
        opts.package.as_deref(),
        opts.bin.as_deref(),
    )?;

    let clean_guard = if opts.clean_target {
        let dir = workspace.target_directory.join("tmp").join(format!(
            "zenui-binary-size-clean-{}-{}",
            std::process::id(),
            TEMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir)
            .map_err(|err| format!("创建临时 target 目录 {} 失败：{err}", dir.display()))?;
        Some(TempDirGuard(dir))
    } else {
        None
    };

    let mut reports = Vec::with_capacity(opts.profiles.len());
    for profile in &opts.profiles {
        reports.push(build_and_measure(
            &workspace.root,
            &manifest_path,
            &bin_name,
            profile,
            &opts,
            clean_guard.as_ref().map(|g| g.0.as_path()),
            &forbid_symbols,
        )?);
    }

    if opts.json {
        let json = serde_json::to_string_pretty(&reports)
            .map_err(|err| format!("序列化 binary-size JSON 失败：{err}"))?;
        println!("{json}");
    } else {
        print_table(&manifest_path, &reports);
    }

    let mut violations = Vec::new();
    if let Some(budget_file) = &budget {
        let preset_name = infer_preset_name(&opts);
        violations.extend(check_budget(budget_file, preset_name.as_deref(), &reports));
    } else if !forbid_symbols.is_empty() {
        for report in &reports {
            for hit in &report.forbidden_symbol_hits {
                violations.push(format!("[{}] /lldmap 命中禁用符号：{hit}", report.profile));
            }
        }
    }

    if !violations.is_empty() {
        for violation in &violations {
            eprintln!("体积门禁失败：{violation}");
        }
        return Err(format!("{} 项 binary-size 门禁未通过", violations.len()));
    }
    Ok(())
}

fn infer_preset_name(opts: &Options) -> Option<String> {
    if let Some(preset) = &opts.preset {
        return Some(preset.clone());
    }
    let features: Vec<&str> = opts
        .features
        .as_deref()
        .map(|raw| {
            raw.split(|c: char| c == ',' || c.is_ascii_whitespace())
                .filter(|token| !token.is_empty())
                .collect()
        })
        .unwrap_or_default();

    match (opts.no_default_features, features.as_slice()) {
        (false, []) => Some("standard".to_owned()),
        (true, ["minimal"]) => Some("minimal".to_owned()),
        (true, ["standard"]) | (false, ["standard"]) => Some("standard".to_owned()),
        (true, ["full"]) | (false, ["full"]) => Some("full".to_owned()),
        _ => None,
    }
}

fn parse_args(args: &[String]) -> Result<Options, String> {
    let mut opts = Options::default();
    let mut explicit_profiles = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--profile" => {
                let value = iter.next().ok_or_else(|| "--profile 缺少参数".to_owned())?;
                if value == "all" {
                    for &p in ALL_PROFILES {
                        if !explicit_profiles.iter().any(|item| item == p) {
                            explicit_profiles.push(p.to_owned());
                        }
                    }
                } else if !explicit_profiles.contains(value) {
                    explicit_profiles.push(value.clone());
                }
            }
            "--manifest-path" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "--manifest-path 缺少路径参数".to_owned())?;
                opts.manifest_path = Some(PathBuf::from(value));
            }
            "--package" | "-p" => {
                let value = iter.next().ok_or_else(|| format!("{arg} 缺少包名参数"))?;
                opts.package = Some(value.clone());
            }
            "--bin" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "--bin 缺少二进制目标名".to_owned())?;
                opts.bin = Some(value.clone());
            }
            "--features" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "--features 缺少特性列表".to_owned())?;
                opts.features = Some(value.clone());
            }
            "--no-default-features" => opts.no_default_features = true,
            "--clean-target" => opts.clean_target = true,
            "--check-budget" => {
                if opts.budget_path.is_none() {
                    opts.budget_path = Some(PathBuf::from(DEFAULT_BUDGET));
                }
            }
            "--budget" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "--budget 缺少预算文件路径".to_owned())?;
                opts.budget_path = Some(PathBuf::from(value));
            }
            "--preset" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "--preset 缺少预设名参数".to_owned())?;
                opts.preset = Some(value.clone());
            }
            "--forbid-symbol" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "--forbid-symbol 缺少符号子串".to_owned())?;
                if !opts.forbid_symbols.contains(value) {
                    opts.forbid_symbols.push(value.clone());
                }
            }
            "--json" => opts.json = true,
            "-h" | "--help" => opts.show_help = true,
            other => {
                return Err(format!("binary-size 未知参数 `{other}`；{USAGE}"));
            }
        }
    }
    if !explicit_profiles.is_empty() {
        opts.profiles = explicit_profiles;
    }
    Ok(opts)
}

/// 通过 `cargo metadata` 为清单自动解析唯一 `--bin <name>` 目标，
/// 避免 `cargo rustc -- ...` 在包含 `lib`+`bin` 双目标的包上报错。
fn resolve_bin_name(
    workspace_root: &Path,
    manifest_path: &Path,
    package: Option<&str>,
    explicit_bin: Option<&str>,
) -> Result<String, String> {
    if let Some(bin) = explicit_bin {
        return Ok(bin.to_owned());
    }
    let output = Command::new(env!("CARGO"))
        .current_dir(workspace_root)
        .args(["metadata", "--locked", "--no-deps", "--format-version", "1"])
        .arg("--manifest-path")
        .arg(manifest_path)
        .output()
        .map_err(|err| format!("无法运行 cargo metadata 解析 --bin：{err}"))?;
    if !output.status.success() {
        return Err(format!(
            "cargo metadata 失败：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let value: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|err| format!("无法解析 cargo metadata JSON：{err}"))?;
    extract_single_bin_from_metadata(&value, Some(manifest_path), package)
}

fn canonical_or_owned(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn extract_single_bin_from_metadata(
    metadata: &serde_json::Value,
    manifest_path: Option<&Path>,
    package: Option<&str>,
) -> Result<String, String> {
    let packages = metadata["packages"]
        .as_array()
        .ok_or_else(|| "cargo metadata 缺少 packages".to_owned())?;

    // 当未指定 `--package` 且指向具体成员清单（而非虚拟 workspace 根清单）时，
    // 仅从匹配该 `manifest_path` 的包解析 bin 目标。
    let manifest_filter = if package.is_none() {
        manifest_path.map(canonical_or_owned)
    } else {
        None
    };
    let has_manifest_match = manifest_filter.as_ref().is_some_and(|expected| {
        packages.iter().any(|pkg| {
            pkg["manifest_path"]
                .as_str()
                .is_some_and(|p| canonical_or_owned(Path::new(p)) == *expected)
        })
    });

    let mut bins = Vec::new();
    for pkg in packages {
        let pkg_name = pkg["name"].as_str().unwrap_or("");
        if let Some(expected) = package
            && pkg_name != expected
        {
            continue;
        }
        if has_manifest_match && let Some(expected) = &manifest_filter {
            let matches_manifest = pkg["manifest_path"]
                .as_str()
                .is_some_and(|p| canonical_or_owned(Path::new(p)) == *expected);
            if !matches_manifest {
                continue;
            }
        }
        if let Some(targets) = pkg["targets"].as_array() {
            for target in targets {
                let is_bin = target["kind"]
                    .as_array()
                    .is_some_and(|kinds| kinds.iter().any(|k| k.as_str() == Some("bin")));
                if is_bin && let Some(name) = target["name"].as_str() {
                    bins.push(name.to_owned());
                }
            }
        }
    }
    match bins.len() {
        0 => Err("目标清单未定义可执行 bin 目标；请通过 --package / --bin 指定".to_owned()),
        1 => Ok(bins.remove(0)),
        _ => Err(format!(
            "目标清单包含多个 bin 目标（{}）；请显式传入 --bin <name>",
            bins.join(", ")
        )),
    }
}

fn build_and_measure(
    workspace_root: &Path,
    manifest_path: &Path,
    bin_name: &str,
    profile: &str,
    opts: &Options,
    override_target_dir: Option<&Path>,
    forbid_symbols: &[String],
) -> Result<BinarySizeReport, String> {
    let started = Instant::now();
    let map_path = std::env::temp_dir().join(format!(
        "zenui-lldmap-{profile}-{}-{}.map",
        std::process::id(),
        TEMP_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_file(&map_path);
    let _map_guard = TempFileGuard(map_path.clone());

    // 仅在 Windows MSVC 的 release 系列构建上传入 `/OPT:REF`、`/OPT:ICF` 与 `/lldmap:`，
    // 避免污染 dev 构建或非 MSVC 链接器。
    let emit_lldmap =
        cfg!(all(target_os = "windows", target_env = "msvc")) && profile.starts_with("release");
    if !forbid_symbols.is_empty() && !emit_lldmap {
        return Err(format!(
            "[{profile}] 启用了禁用符号校验（--forbid-symbol / forbidden_symbols），但当前目标/profile 不会产出 Windows MSVC release `/lldmap`"
        ));
    }

    let mut cmd = Command::new(env!("CARGO"));
    cmd.current_dir(workspace_root);
    cmd.args(["rustc", "--locked", "--manifest-path"])
        .arg(manifest_path)
        .args(["--bin", bin_name, "--profile", profile]);
    if let Some(pkg) = &opts.package {
        cmd.args(["-p", pkg]);
    }
    if opts.no_default_features {
        cmd.arg("--no-default-features");
    }
    if let Some(features) = &opts.features {
        cmd.args(["--features", features]);
    }
    if let Some(target_dir) = override_target_dir {
        cmd.arg("--target-dir").arg(target_dir);
    }
    cmd.arg("--message-format=json-render-diagnostics");

    if emit_lldmap {
        cmd.args([
            "--",
            "-C",
            "link-arg=/OPT:REF",
            "-C",
            "link-arg=/OPT:ICF",
            "-C",
            &format!("link-arg=/lldmap:{}", map_path.display()),
        ]);
    }

    cmd.stdout(Stdio::piped()).stderr(Stdio::inherit());

    let output = cmd
        .output()
        .map_err(|err| format!("无法启动 cargo rustc --profile {profile}：{err}"))?;
    if !output.status.success() {
        return Err(format!(
            "cargo rustc --profile {profile} 失败（退出码 {:?}）",
            output.status.code()
        ));
    }
    let build_ms = started.elapsed().as_millis() as u64;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let binary = find_built_binary(&stdout, Some(bin_name))
        .ok_or_else(|| format!("cargo rustc --profile {profile} 未产出可执行二进制文件"))?;
    let bytes =
        fs::read(&binary).map_err(|err| format!("读取产物 {} 失败：{err}", binary.display()))?;
    let pe = parse_pe_info(&bytes);

    let lldmap = if emit_lldmap {
        if map_path.is_file() {
            let raw = fs::read(&map_path)
                .map_err(|err| format!("读取 /lldmap {} 失败：{err}", map_path.display()))?;
            let text = String::from_utf8_lossy(&raw);
            let parsed = parse_lldmap(&text, forbid_symbols);
            validate_lldmap_for_symbol_gate(profile, &map_path, &parsed, forbid_symbols)?;
            parsed
        } else if !forbid_symbols.is_empty() {
            return Err(format!(
                "[{profile}] 启用了禁用符号校验，但链接器未产出 `/lldmap` 文件 {}",
                map_path.display()
            ));
        } else {
            LldMapSummary::default()
        }
    } else {
        LldMapSummary::default()
    };

    Ok(BinarySizeReport {
        profile: profile.to_owned(),
        binary_path: binary.display().to_string(),
        file_bytes: bytes.len() as u64,
        build_ms,
        subsystem: pe.as_ref().and_then(|info| info.subsystem),
        sections: pe
            .as_ref()
            .map(|info| info.sections.clone())
            .unwrap_or_default(),
        imports: pe.map(|info| info.imports).unwrap_or_default(),
        top_crates: lldmap.top_crates,
        forbidden_symbol_hits: lldmap.forbidden_symbol_hits,
    })
}

fn find_built_binary(stdout: &str, expected_bin: Option<&str>) -> Option<PathBuf> {
    let mut found = None;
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
        let is_test = value
            .pointer("/profile/test")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        if is_test {
            continue;
        }
        let is_bin = value
            .pointer("/target/kind")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|kinds| kinds.iter().any(|k| k.as_str() == Some("bin")));
        if !is_bin {
            continue;
        }
        if let Some(target_bin) = expected_bin {
            let actual_name = value
                .pointer("/target/name")
                .and_then(serde_json::Value::as_str);
            if actual_name != Some(target_bin) {
                continue;
            }
        }
        if let Some(exe) = value.get("executable").and_then(serde_json::Value::as_str) {
            found = Some(PathBuf::from(exe));
        }
    }
    found
}

#[derive(Clone, Copy)]
struct RawSection {
    virtual_address: u32,
    virtual_size: u32,
    raw_offset: u32,
    raw_size: u32,
}

fn rva_to_file_offset(sections: &[RawSection], rva: u32) -> Option<usize> {
    for sec in sections {
        let span = if sec.virtual_size != 0 {
            sec.virtual_size
        } else {
            sec.raw_size
        };
        let Some(end) = sec.virtual_address.checked_add(span) else {
            continue;
        };
        if rva >= sec.virtual_address && rva < end {
            let delta = rva - sec.virtual_address;
            if delta < sec.raw_size {
                return usize::try_from(sec.raw_offset.checked_add(delta)?).ok();
            }
        }
    }
    None
}

fn read_cstr_ascii_lower(bytes: &[u8], offset: usize, max_len: usize) -> Option<String> {
    let slice = bytes.get(offset..)?;
    let limit = slice.len().min(max_len);
    let end = slice[..limit].iter().position(|&b| b == 0)?;
    if end == 0 {
        return None;
    }
    Some(String::from_utf8_lossy(&slice[..end]).to_ascii_lowercase())
}

/// 纯安全 Rust 解析 PE32 / PE32+ 头、节表与 Import Directory DLL 列表。
pub fn parse_pe_info(bytes: &[u8]) -> Option<PeInfo> {
    if bytes.len() < 0x40 || &bytes[0..2] != b"MZ" {
        return None;
    }
    let pe_offset =
        usize::try_from(u32::from_le_bytes(bytes.get(0x3C..0x40)?.try_into().ok()?)).ok()?;
    let pe_sig_end = pe_offset.checked_add(4)?;
    if bytes.get(pe_offset..pe_sig_end)? != b"PE\0\0" {
        return None;
    }
    let coff = pe_sig_end;
    let opt_start = coff.checked_add(20)?;
    let coff_hdr = bytes.get(coff..opt_start)?;
    let num_sections = u16::from_le_bytes(coff_hdr[2..4].try_into().ok()?) as usize;
    let opt_size = u16::from_le_bytes(coff_hdr[16..18].try_into().ok()?) as usize;
    let section_table = opt_start.checked_add(opt_size)?;
    let opt_hdr = bytes.get(opt_start..section_table)?;
    let magic = if opt_hdr.len() >= 2 {
        u16::from_le_bytes(opt_hdr[0..2].try_into().ok()?)
    } else {
        return None;
    };
    if magic != 0x10B && magic != 0x20B {
        return None;
    }
    let subsystem = if opt_hdr.len() >= 70 {
        Some(u16::from_le_bytes(opt_hdr[68..70].try_into().ok()?))
    } else {
        None
    };

    // DataDirectory[1] (Import Table): PE32 starts at opt_hdr[96], PE32+ at opt_hdr[112];
    // NumberOfRvaAndSizes sits in the 4 bytes immediately preceding DataDirectory[0].
    let dd_start = if magic == 0x20B { 112 } else { 96 };
    if opt_hdr.len() < dd_start {
        return None;
    }
    let num_dirs = u32::from_le_bytes(opt_hdr[dd_start - 4..dd_start].try_into().ok()?);
    let import_dir_rva = if num_dirs >= 2 {
        if opt_hdr.len() < dd_start + 16 {
            return None;
        }
        let rva = u32::from_le_bytes(opt_hdr[dd_start + 8..dd_start + 12].try_into().ok()?);
        let size = u32::from_le_bytes(opt_hdr[dd_start + 12..dd_start + 16].try_into().ok()?);
        if rva == 0 && size == 0 {
            None
        } else if rva == 0 {
            return None;
        } else {
            Some(rva)
        }
    } else {
        None
    };

    let table_bytes = num_sections.checked_mul(40)?;
    let table_end = section_table.checked_add(table_bytes)?;
    if table_end > bytes.len() {
        return None;
    }

    let mut sections = Vec::with_capacity(num_sections);
    let mut raw_sections = Vec::with_capacity(num_sections);
    for idx in 0..num_sections {
        let start = section_table.checked_add(idx.checked_mul(40)?)?;
        let end = start.checked_add(40)?;
        let hdr = bytes.get(start..end)?;
        let raw_name = &hdr[0..8];
        let name_end = raw_name.iter().position(|&b| b == 0).unwrap_or(8);
        let name = String::from_utf8_lossy(&raw_name[..name_end]).into_owned();
        let virtual_size = u32::from_le_bytes(hdr[8..12].try_into().ok()?);
        let virtual_address = u32::from_le_bytes(hdr[12..16].try_into().ok()?);
        let raw_size = u32::from_le_bytes(hdr[16..20].try_into().ok()?);
        let raw_offset = u32::from_le_bytes(hdr[20..24].try_into().ok()?);
        sections.push(SectionSize {
            name,
            raw_bytes: u64::from(raw_size),
            virtual_bytes: u64::from(virtual_size),
        });
        raw_sections.push(RawSection {
            virtual_address,
            virtual_size,
            raw_offset,
            raw_size,
        });
    }

    let mut imports_set = BTreeSet::new();
    if let Some(rva) = import_dir_rva {
        let mut desc_offset = rva_to_file_offset(&raw_sections, rva)?;
        let mut terminated = false;
        for _ in 0..4096 {
            let desc = desc_offset
                .checked_add(20)
                .and_then(|end| bytes.get(desc_offset..end))?;
            if desc.iter().all(|&b| b == 0) {
                terminated = true;
                break;
            }
            let name_rva = u32::from_le_bytes(desc[12..16].try_into().ok()?);
            let name_off = rva_to_file_offset(&raw_sections, name_rva)?;
            let dll = read_cstr_ascii_lower(bytes, name_off, 260)?;
            imports_set.insert(dll);
            desc_offset = desc_offset.checked_add(20)?;
        }
        if !terminated {
            return None;
        }
    }

    Some(PeInfo {
        subsystem,
        sections,
        imports: imports_set.into_iter().collect(),
    })
}

/// 兼容保留的 PE 节区解析入口。
#[cfg(test)]
pub fn parse_pe_sections(bytes: &[u8]) -> Option<(Option<u16>, Vec<SectionSize>)> {
    parse_pe_info(bytes).map(|info| (info.subsystem, info.sections))
}

/// 解析一行 `lld-link /lldmap:` 的前三列数值（`Address Size Align`）与列后正文（含缩进空白）。
///
/// 锚定在已校验的纯 ASCII 数字列后，杜绝硬切字节 24 引发的 UTF-8 边界 panic 或超宽数字列错位。
fn parse_lldmap_columns(line: &str) -> Option<(&str, u64, &str)> {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    let skip_spaces = |idx: &mut usize| {
        while *idx < len && bytes[*idx] == b' ' {
            *idx += 1;
        }
    };
    let take_token = |idx: &mut usize| -> Option<&str> {
        skip_spaces(idx);
        let start = *idx;
        while *idx < len && bytes[*idx] != b' ' {
            if !bytes[*idx].is_ascii() {
                return None;
            }
            *idx += 1;
        }
        if *idx > start {
            line.get(start..*idx)
        } else {
            None
        }
    };

    let addr_hex = take_token(&mut i)?;
    if !addr_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let size_hex = take_token(&mut i)?;
    let size = u64::from_str_radix(size_hex, 16).ok()?;
    let align_dec = take_token(&mut i)?;
    if !align_dec.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // `lld-link` 在第 3 列 `Align` 之后输出 1 个列分隔空格，随后是 Out(0 空格)/In(8 空格)/Symbol(16 空格)。
    if bytes.get(i) != Some(&b' ') {
        return None;
    }
    let tail = line.get(i + 1..)?;
    Some((addr_hex, size, tail))
}

/// 解析 `rust-lld /lldmap:` 输出，按 crate 汇总 `.text`/`.rdata`/总字节并匹配禁用符号。
///
/// LTO 下所有代码生成单元会被合并进主二进制 `.rcgu.o`，因此对非零输入节优先取紧随其后、
/// 同地址的首条 Rust 符号根 crate 名，缺省时退回归档 `.rlib` / `.obj` 归属。
pub fn parse_lldmap(text: &str, forbid_symbols: &[String]) -> LldMapSummary {
    let mut current_section = String::new();
    let mut per_crate: BTreeMap<String, (u64, u64, u64)> = BTreeMap::new();
    let mut hits = BTreeSet::new();
    let mut parsed_chunks = 0usize;
    let mut parsed_symbols = 0usize;

    struct PendingChunk {
        addr: String,
        size: u64,
        section: String,
        fallback_crate: String,
        symbol_crate: Option<String>,
    }

    let flush_pending = |pending: &mut Option<PendingChunk>,
                         per_crate: &mut BTreeMap<String, (u64, u64, u64)>,
                         parsed_chunks: &mut usize| {
        if let Some(chunk) = pending.take() {
            *parsed_chunks = parsed_chunks.saturating_add(1);
            let bucket = chunk.symbol_crate.unwrap_or(chunk.fallback_crate);
            let entry = per_crate.entry(bucket).or_insert((0, 0, 0));
            if chunk.section == ".text" {
                entry.0 = entry.0.saturating_add(chunk.size);
            } else if chunk.section == ".rdata" {
                entry.1 = entry.1.saturating_add(chunk.size);
            }
            entry.2 = entry.2.saturating_add(chunk.size);
        }
    };

    let mut pending: Option<PendingChunk> = None;

    for line in text.lines() {
        if line.starts_with("Address") {
            continue;
        }
        let Some((addr_hex, size, tail)) = parse_lldmap_columns(line) else {
            continue;
        };
        let leading_spaces = tail.bytes().take_while(|&b| b == b' ').count();
        if leading_spaces == 0 {
            flush_pending(&mut pending, &mut per_crate, &mut parsed_chunks);
            current_section = tail.trim().to_owned();
            continue;
        }
        if leading_spaces >= 16 {
            let symbol = tail.trim();
            if !symbol.is_empty() {
                parsed_symbols = parsed_symbols.saturating_add(1);
            }
            if !forbid_symbols.is_empty() && !symbol.is_empty() {
                for needle in forbid_symbols {
                    if symbol.contains(needle.as_str()) {
                        hits.insert(format!("{needle} -> {symbol}"));
                    }
                }
            }
            if let Some(chunk) = &mut pending
                && chunk.symbol_crate.is_none()
                && chunk.addr == addr_hex
                && let Some(sym_crate) = extract_symbol_crate(symbol)
            {
                chunk.symbol_crate = Some(sym_crate);
            }
            continue;
        }
        flush_pending(&mut pending, &mut per_crate, &mut parsed_chunks);
        if size == 0 {
            continue;
        }
        let input_spec = tail.trim();
        pending = Some(PendingChunk {
            addr: addr_hex.to_owned(),
            size,
            section: current_section.clone(),
            fallback_crate: extract_crate_bucket(input_spec),
            symbol_crate: None,
        });
    }
    flush_pending(&mut pending, &mut per_crate, &mut parsed_chunks);

    let mut top_crates: Vec<CrateSize> = per_crate
        .into_iter()
        .map(
            |(crate_name, (text_bytes, rdata_bytes, total_bytes))| CrateSize {
                crate_name,
                text_bytes,
                rdata_bytes,
                total_bytes,
            },
        )
        .collect();
    top_crates.sort_by(|a, b| {
        b.total_bytes
            .cmp(&a.total_bytes)
            .then_with(|| a.crate_name.cmp(&b.crate_name))
    });
    top_crates.truncate(TOP_CRATES_LIMIT);

    LldMapSummary {
        top_crates,
        forbidden_symbol_hits: hits.into_iter().collect(),
        parsed_chunks,
        parsed_symbols,
    }
}

/// 当启用了禁用符号校验时，拒绝空/截断或列格式不兼容的 `/lldmap` 静默放行。
fn validate_lldmap_for_symbol_gate(
    profile: &str,
    map_path: &Path,
    summary: &LldMapSummary,
    forbid_symbols: &[String],
) -> Result<(), String> {
    if !forbid_symbols.is_empty() && (summary.parsed_chunks == 0 || summary.parsed_symbols == 0) {
        return Err(format!(
            "[{profile}] /lldmap {} 解析覆盖为空（输入节={}，符号={}），疑似文件截断或格式不兼容；禁用符号门禁拒绝放行",
            map_path.display(),
            summary.parsed_chunks,
            summary.parsed_symbols
        ));
    }
    Ok(())
}

/// 从 demangled Rust 符号提取根 crate 名（如 `zenui_style::...` 或 `<zenui_render::... as ...>`）。
fn extract_symbol_crate(symbol: &str) -> Option<String> {
    let trimmed = symbol.trim();
    let candidate = trimmed.trim_start_matches(['<', '&', '*', '(', '[']);
    let candidate = candidate.strip_prefix("mut ").unwrap_or(candidate);
    let candidate = candidate.strip_prefix("dyn ").unwrap_or(candidate);
    let (prefix, _) = candidate.split_once("::")?;
    let ident = prefix.trim_start_matches(['<', '&', '*', '(', '[']);
    if !ident.is_empty()
        && ident
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && ident.as_bytes()[0].is_ascii_alphabetic()
    {
        Some(ident.to_owned())
    } else {
        None
    }
}

fn strip_hex_hash_suffix(name: &str) -> &str {
    if let Some((base, hash)) = name.rsplit_once('-')
        && hash.len() >= 8
        && hash.bytes().all(|b| b.is_ascii_hexdigit())
    {
        base
    } else {
        name
    }
}

/// 从 `lld-link` 输入对象描述中提取稳定的 crate 或静态库归属名。
///
/// 仅从右侧剥离 `:(.sec)` 与尾部 `(member)` 归档成员后缀，避免截断含 `Program Files (x86)`
/// 的 Windows SDK 路径；同时剥离 `.rlib` 与 `.rcgu.o` 中的 `-<hex>` 包哈希后缀。
fn extract_crate_bucket(input_spec: &str) -> String {
    let trimmed = input_spec.trim();
    // 去掉尾部 `:(.text$...)` 节名后缀
    let without_sec = if trimmed.ends_with(')') {
        trimmed.rsplit_once(":(").map_or(trimmed, |(left, _)| left)
    } else {
        trimmed
    };
    // 仅剥离位于末尾的归档成员 `(<member>)`，保留目录中的 `(x86)`
    let outer = if without_sec.ends_with(')') {
        without_sec
            .rsplit_once('(')
            .map_or(without_sec, |(left, _)| left)
            .trim()
    } else {
        without_sec
    };
    let file = outer.rsplit(['\\', '/']).next().unwrap_or(outer);

    if let Some(stem) = file.strip_suffix(".rlib") {
        let bare = stem.strip_prefix("lib").unwrap_or(stem);
        return strip_hex_hash_suffix(bare).to_owned();
    }
    if file.ends_with(".rcgu.o") {
        // 如 `zenui_style-f17bcafa8f146071.zenui_style.ed2fe8ed00a9eb39-cgu.00.rcgu.o`
        if let Some(first) = file.split('.').next() {
            return strip_hex_hash_suffix(first).to_owned();
        }
    }
    file.to_owned()
}

/// 对本次测量结果执行体积上限、PE IAT 禁用 DLL 与 `/lldmap` 禁用符号校验（闭默认）。
pub fn check_budget(
    budget: &SizeBudgetFile,
    preset: Option<&str>,
    reports: &[BinarySizeReport],
) -> Vec<String> {
    let mut violations = Vec::new();
    for report in reports {
        if !budget.forbidden_dlls.is_empty()
            && (report.subsystem.is_none() || report.sections.is_empty())
        {
            violations.push(format!(
                "[{}] 无法解析 PE 头，无法执行 forbidden_dlls 校验",
                report.profile
            ));
        } else {
            for forbidden in &budget.forbidden_dlls {
                let needle = forbidden.to_ascii_lowercase();
                if report.imports.iter().any(|dll| dll == &needle) {
                    violations.push(format!(
                        "[{}] PE IAT 命中禁用 DLL `{needle}`",
                        report.profile
                    ));
                }
            }
        }
        for hit in &report.forbidden_symbol_hits {
            violations.push(format!("[{}] /lldmap 命中禁用符号：{hit}", report.profile));
        }
        if !budget.presets.is_empty() {
            let Some(preset_name) = preset else {
                violations.push(format!(
                    "[{}] 预算校验无法从当前特性参数推断预设，请显式传入 `--preset <name>`",
                    report.profile
                ));
                continue;
            };
            let Some(profile_limits) = budget.presets.get(preset_name) else {
                violations.push(format!(
                    "[{}] 预算文件缺少预设 `{preset_name}` 的上限配置",
                    report.profile
                ));
                continue;
            };
            let Some(&limit) = profile_limits.get(&report.profile) else {
                violations.push(format!(
                    "[{preset_name}/{}] 预算文件缺少该 profile 的上限配置",
                    report.profile
                ));
                continue;
            };
            if report.file_bytes > limit {
                violations.push(format!(
                    "[{preset_name}/{}] 二进制体积 {} B 超过预算上限 {} B",
                    report.profile, report.file_bytes, limit
                ));
            }
        }
    }
    violations
}

fn format_kib(bytes: u64) -> String {
    format!("{:.1} KiB", bytes as f64 / 1024.0)
}

fn format_mib(bytes: u64) -> String {
    format!("{:.2} MiB", bytes as f64 / (1024.0 * 1024.0))
}

fn print_table(manifest_path: &Path, reports: &[BinarySizeReport]) {
    println!("=== ZenUI Binary Size Report ===");
    println!("manifest: {}", manifest_path.display());
    println!(
        "{:<14} {:>10} {:>10} {:>11} {:>11} {:>10} {:>10} {:>8}",
        "profile", "file", "bytes", ".text", ".rdata", ".data", ".pdata", "build"
    );
    println!("{}", "-".repeat(92));
    for r in reports {
        println!(
            "{:<14} {:>10} {:>10} {:>11} {:>11} {:>10} {:>10} {:>7.1}s",
            r.profile,
            format_mib(r.file_bytes),
            r.file_bytes,
            format_kib(r.section_raw(".text")),
            format_kib(r.section_raw(".rdata")),
            format_kib(r.section_raw(".data")),
            format_kib(r.section_raw(".pdata")),
            r.build_ms as f64 / 1000.0,
        );
    }
    for r in reports {
        println!(
            "binary ({}): {}{}",
            r.profile,
            r.binary_path,
            r.subsystem
                .map(|sub| format!(" (pe_subsystem={sub})"))
                .unwrap_or_default()
        );
        if !r.imports.is_empty() {
            println!("  imports ({}): {}", r.imports.len(), r.imports.join(", "));
        }
        if !r.top_crates.is_empty() {
            println!("  top crates (/lldmap):");
            for c in r.top_crates.iter().take(8) {
                println!(
                    "    {:<28} total={:>10}  .text={:>10}  .rdata={:>10}",
                    c.crate_name,
                    format_kib(c.total_bytes),
                    format_kib(c.text_bytes),
                    format_kib(c.rdata_bytes),
                );
            }
        }
        if !r.forbidden_symbol_hits.is_empty() {
            println!(
                "  forbidden symbol hits ({}):",
                r.forbidden_symbol_hits.len()
            );
            for hit in &r.forbidden_symbol_hits {
                println!("    {hit}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_binary_size_args_and_all_profiles() {
        let raw: Vec<String> = "--profile all --json --clean-target --check-budget --preset minimal --forbid-symbol CapabilityMatrix --no-default-features --features complex-scripts"
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        let opts = parse_args(&raw).expect("parse args");
        assert_eq!(opts.profiles.len(), 4);
        assert_eq!(opts.profiles[0], "release");
        assert_eq!(opts.profiles[3], "release-abort");
        assert!(opts.json);
        assert!(opts.clean_target);
        assert_eq!(opts.budget_path, Some(PathBuf::from(DEFAULT_BUDGET)));
        assert_eq!(opts.preset.as_deref(), Some("minimal"));
        assert_eq!(opts.forbid_symbols, vec!["CapabilityMatrix".to_owned()]);
        assert!(opts.no_default_features);
        assert_eq!(opts.features.as_deref(), Some("complex-scripts"));
    }

    #[test]
    fn infers_presets_for_exact_and_default_feature_combinations() {
        let opts = |no_def: bool, feats: Option<&str>, preset: Option<&str>| Options {
            no_default_features: no_def,
            features: feats.map(str::to_owned),
            preset: preset.map(str::to_owned),
            ..Options::default()
        };
        assert_eq!(
            infer_preset_name(&opts(false, None, None)).as_deref(),
            Some("standard")
        );
        assert_eq!(
            infer_preset_name(&opts(true, Some("minimal"), None)).as_deref(),
            Some("minimal")
        );
        assert_eq!(
            infer_preset_name(&opts(false, Some("full"), None)).as_deref(),
            Some("full")
        );
        assert_eq!(
            infer_preset_name(&opts(true, Some("full"), None)).as_deref(),
            Some("full")
        );
        assert_eq!(infer_preset_name(&opts(false, Some("minimal"), None)), None);
        assert_eq!(
            infer_preset_name(&opts(true, Some("minimal,shadows"), None)),
            None
        );
        assert_eq!(
            infer_preset_name(&opts(true, Some("minimal,shadows"), Some("minimal"))).as_deref(),
            Some("minimal")
        );
    }

    #[test]
    fn extracts_single_bin_from_dual_lib_and_bin_metadata() {
        let meta = serde_json::json!({
            "packages": [
                {
                    "name": "minimal-app",
                    "manifest_path": "templates/minimal-app/Cargo.toml",
                    "targets": [
                        { "name": "minimal_app", "kind": ["lib"] },
                        { "name": "minimal-app", "kind": ["bin"] }
                    ]
                },
                {
                    "name": "lib-only",
                    "manifest_path": "crates/lib-only/Cargo.toml",
                    "targets": [{ "name": "lib_only", "kind": ["lib"] }]
                }
            ]
        });
        assert_eq!(
            extract_single_bin_from_metadata(
                &meta,
                Some(Path::new("templates/minimal-app/Cargo.toml")),
                None
            )
            .expect("member bin"),
            "minimal-app"
        );
        assert!(
            extract_single_bin_from_metadata(
                &meta,
                Some(Path::new("crates/lib-only/Cargo.toml")),
                None
            )
            .is_err(),
            "lib-only member manifest must not fall through to sibling workspace bin"
        );
        assert_eq!(
            extract_single_bin_from_metadata(&meta, None, None).expect("virtual root single bin"),
            "minimal-app"
        );
    }

    #[test]
    fn parses_minimal_synthetic_pe_header_sections_and_imports() {
        let mut buf = vec![0u8; 0x600];
        buf[0..2].copy_from_slice(b"MZ");
        buf[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        buf[0x80..0x84].copy_from_slice(b"PE\0\0");
        // NumberOfSections = 2, SizeOfOptionalHeader = 0xF0 (PE32+ with DataDirectory)
        buf[0x86..0x88].copy_from_slice(&2u16.to_le_bytes());
        buf[0x94..0x96].copy_from_slice(&0xF0u16.to_le_bytes());
        // Optional header PE32+ magic (0x20B) at opt_start(0x98)
        buf[0x98..0x9A].copy_from_slice(&0x20Bu16.to_le_bytes());
        // Subsystem = 2 (Windows GUI) at opt_start(0x98) + 68 = 0xDC
        buf[0xDC..0xDE].copy_from_slice(&2u16.to_le_bytes());
        // NumberOfRvaAndSizes = 16 at opt_start(0x98) + 108 = 0x104
        buf[0x104..0x108].copy_from_slice(&16u32.to_le_bytes());
        // DataDirectory[1] (Import Table) at opt_start(0x98) + 112 + 8 = 0x110: RVA=0x3000, Size=40
        buf[0x110..0x114].copy_from_slice(&0x3000u32.to_le_bytes());
        buf[0x114..0x118].copy_from_slice(&40u32.to_le_bytes());

        // Section 0 at 0x98 + 0xF0 = 0x188: ".text"
        buf[0x188..0x18D].copy_from_slice(b".text");
        buf[0x190..0x194].copy_from_slice(&4096u32.to_le_bytes());
        buf[0x194..0x198].copy_from_slice(&0x1000u32.to_le_bytes());
        buf[0x198..0x19C].copy_from_slice(&4608u32.to_le_bytes());
        buf[0x19C..0x1A0].copy_from_slice(&0x200u32.to_le_bytes());
        // Section 1 at 0x1B0: ".rdata" (maps RVA 0x3000 -> file offset 0x400)
        buf[0x1B0..0x1B6].copy_from_slice(b".rdata");
        buf[0x1B8..0x1BC].copy_from_slice(&0x200u32.to_le_bytes());
        buf[0x1BC..0x1C0].copy_from_slice(&0x3000u32.to_le_bytes());
        buf[0x1C0..0x1C4].copy_from_slice(&0x200u32.to_le_bytes());
        buf[0x1C4..0x1C8].copy_from_slice(&0x400u32.to_le_bytes());

        // Import Descriptor 0 at file offset 0x400 (RVA 0x3000), Name RVA = 0x3040 (file 0x440)
        buf[0x40C..0x410].copy_from_slice(&0x3040u32.to_le_bytes());
        buf[0x440..0x44D].copy_from_slice(b"KERNEL32.dll\0");

        let info = parse_pe_info(&buf).expect("valid PE");
        assert_eq!(info.subsystem, Some(2));
        assert_eq!(info.sections.len(), 2);
        assert_eq!(info.sections[0].name, ".text");
        assert_eq!(info.sections[0].virtual_bytes, 4096);
        assert_eq!(info.sections[0].raw_bytes, 4608);
        assert_eq!(info.imports, vec!["kernel32.dll".to_owned()]);

        // 闭默认：截断于节表之后、导入表 RVA 不可映射、或可选头缺失 DataDirectory[1] 均返回 None。
        assert!(parse_pe_info(&buf[..0x1D8]).is_none());
        let mut bad_rva = buf.clone();
        bad_rva[0x110..0x114].copy_from_slice(&0x9000u32.to_le_bytes());
        assert!(parse_pe_info(&bad_rva).is_none());
        let mut short_opt = buf.clone();
        short_opt[0x94..0x96].copy_from_slice(&0x70u16.to_le_bytes());
        assert!(parse_pe_info(&short_opt).is_none());
        // 合法零导入 PE（DataDirectory[1] == (0, 0)）允许通过并返回空 imports。
        let mut no_imports = buf;
        no_imports[0x110..0x118].fill(0);
        assert!(
            parse_pe_info(&no_imports)
                .expect("zero-import PE")
                .imports
                .is_empty()
        );
    }

    #[test]
    fn parses_lldmap_crates_sdk_paths_rcgu_hashes_and_non_ascii_safely() {
        let map = "\
Address  Size     Align Out     In      Symbol
00001000 00001000  4096 .text
中中中中中中中中 00000010 1 .text
00001000 00000100    16         E:\\target\\deps\\minimal_app.a1b2c3d4.rcgu.o:(.text)
00001000 00000000     0                 zenui_style::cascade::CapabilityMatrix::check
00001100 00000040    16         E:\\target\\deps\\zenui_core-f17bcafa8f146071.zenui_core.ed2fe8ed00a9eb39-cgu.00.rcgu.o:(.text)
00001200 00000020    16         C:\\Program Files (x86)\\Windows Kits\\10\\Lib\\10.0.26100.0\\um\\x64\\kernel32.lib(KERNEL32.dll):(.text)
00002000 00000200 131072 .rdata
00002000 00000080     8         E:\\target\\deps\\libzenui_style-a1b2c3d4e5f60708.rlib(zenui_style.rcgu.o):(.rdata)
";
        let summary = parse_lldmap(map, &["CapabilityMatrix".to_owned()]);
        assert_eq!(summary.top_crates.len(), 3);
        assert_eq!(summary.top_crates[0].crate_name, "zenui_style");
        assert_eq!(summary.top_crates[0].text_bytes, 0x100);
        assert_eq!(summary.top_crates[0].rdata_bytes, 0x80);
        assert_eq!(summary.top_crates[0].total_bytes, 0x180);
        assert_eq!(summary.top_crates[1].crate_name, "zenui_core");
        assert_eq!(summary.top_crates[1].text_bytes, 0x40);
        assert_eq!(summary.top_crates[2].crate_name, "kernel32.lib");
        assert_eq!(summary.top_crates[2].text_bytes, 0x20);
        assert_eq!(summary.parsed_chunks, 4);
        assert_eq!(summary.parsed_symbols, 1);
        assert_eq!(summary.forbidden_symbol_hits.len(), 1);
        assert!(summary.forbidden_symbol_hits[0].contains("CapabilityMatrix"));
        assert!(
            validate_lldmap_for_symbol_gate(
                "release",
                Path::new("ok.map"),
                &summary,
                &["CapabilityMatrix".to_owned()],
            )
            .is_ok()
        );

        let empty_map = parse_lldmap(
            "Address  Size     Align Out     In      Symbol\n",
            &["CapabilityMatrix".to_owned()],
        );
        assert_eq!(empty_map.parsed_chunks, 0);
        assert_eq!(empty_map.parsed_symbols, 0);
        let err = validate_lldmap_for_symbol_gate(
            "release",
            Path::new("empty.map"),
            &empty_map,
            &["CapabilityMatrix".to_owned()],
        )
        .expect_err("header-only lldmap must fail closed for symbol gate");
        assert!(err.contains("解析覆盖为空"));

        let chunks_without_symbols = parse_lldmap(
            "00001000 00001000  4096 .text\n00001000 00000100    16         foo.obj:(.text)\n",
            &["CapabilityMatrix".to_owned()],
        );
        assert_eq!(chunks_without_symbols.parsed_chunks, 1);
        assert_eq!(chunks_without_symbols.parsed_symbols, 0);
        assert!(
            validate_lldmap_for_symbol_gate(
                "release",
                Path::new("nosym.map"),
                &chunks_without_symbols,
                &["CapabilityMatrix".to_owned()],
            )
            .is_err()
        );
    }

    #[test]
    fn budget_check_flags_forbidden_dll_symbol_over_budget_and_fails_closed_on_missing_keys() {
        let mut presets = BTreeMap::new();
        presets.insert(
            "minimal".to_owned(),
            BTreeMap::from([("release-abort".to_owned(), 5_000_000u64)]),
        );
        let budget = SizeBudgetFile {
            forbidden_dlls: vec!["dwrite.dll".to_owned(), "opengl32.dll".to_owned()],
            forbidden_symbols: vec![],
            presets,
        };
        let report = BinarySizeReport {
            profile: "release-abort".to_owned(),
            binary_path: "minimal-app.exe".to_owned(),
            file_bytes: 6_000_000,
            build_ms: 1000,
            subsystem: Some(2),
            sections: vec![SectionSize {
                name: ".text".to_owned(),
                raw_bytes: 4_000_000,
                virtual_bytes: 4_000_000,
            }],
            imports: vec!["kernel32.dll".to_owned(), "dwrite.dll".to_owned()],
            top_crates: Vec::new(),
            forbidden_symbol_hits: vec!["CapabilityMatrix -> foo".to_owned()],
        };
        let violations = check_budget(&budget, Some("minimal"), std::slice::from_ref(&report));
        assert_eq!(violations.len(), 3, "{violations:?}");

        // 闭默认：未推断出预设、未知预设名、缺失 profile、以及缺失 PE 头均必须显式报错。
        let small_ok = BinarySizeReport {
            file_bytes: 1_000_000,
            imports: vec!["kernel32.dll".to_owned()],
            forbidden_symbol_hits: Vec::new(),
            ..report.clone()
        };
        assert!(
            check_budget(&budget, None, std::slice::from_ref(&small_ok))
                .iter()
                .any(|v| v.contains("--preset")),
            "None preset must fail closed"
        );
        assert!(
            check_budget(&budget, Some("minimla"), std::slice::from_ref(&small_ok))
                .iter()
                .any(|v| v.contains("缺少预设 `minimla`")),
            "unknown preset must fail closed"
        );
        let unmapped_profile = BinarySizeReport {
            profile: "release".to_owned(),
            ..small_ok.clone()
        };
        assert!(
            check_budget(&budget, Some("minimal"), &[unmapped_profile])
                .iter()
                .any(|v| v.contains("缺少该 profile")),
            "missing profile must fail closed"
        );
        let non_pe = BinarySizeReport {
            subsystem: None,
            sections: Vec::new(),
            imports: Vec::new(),
            ..small_ok.clone()
        };
        assert!(
            check_budget(&budget, Some("minimal"), &[non_pe])
                .iter()
                .any(|v| v.contains("无法解析 PE 头")),
            "missing PE header must fail closed for forbidden_dlls"
        );
        let truncated_opt_hdr = BinarySizeReport {
            subsystem: None,
            imports: Vec::new(),
            ..small_ok
        };
        assert!(
            check_budget(&budget, Some("minimal"), &[truncated_opt_hdr])
                .iter()
                .any(|v| v.contains("无法解析 PE 头")),
            "missing PE subsystem must fail closed even when sections are present"
        );
    }

    #[test]
    fn rejects_non_pe_bytes_without_panicking() {
        assert!(parse_pe_sections(b"").is_none());
        assert!(parse_pe_sections(b"\x7fELF\x02\x01\x01\0").is_none());

        let mut truncated = vec![0u8; 0x80];
        truncated[0..2].copy_from_slice(b"MZ");
        truncated[0x3C..0x40].copy_from_slice(&0x1000u32.to_le_bytes());
        assert!(parse_pe_sections(&truncated).is_none());

        let mut max_lfanew = vec![0u8; 0x40];
        max_lfanew[0..2].copy_from_slice(b"MZ");
        max_lfanew[0x3C..0x40].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_pe_sections(&max_lfanew).is_none());

        let mut short_sec = vec![0u8; 0x108 + 20];
        short_sec[0..2].copy_from_slice(b"MZ");
        short_sec[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        short_sec[0x80..0x84].copy_from_slice(b"PE\0\0");
        short_sec[0x86..0x88].copy_from_slice(&1u16.to_le_bytes());
        short_sec[0x94..0x96].copy_from_slice(&0x70u16.to_le_bytes());
        short_sec[0x98..0x9A].copy_from_slice(&0x20Bu16.to_le_bytes());
        assert!(parse_pe_sections(&short_sec).is_none());

        short_sec[0x86..0x88].copy_from_slice(&u16::MAX.to_le_bytes());
        assert!(parse_pe_sections(&short_sec).is_none());

        let mut bad_magic = vec![0u8; 0x108];
        bad_magic[0..2].copy_from_slice(b"MZ");
        bad_magic[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        bad_magic[0x80..0x84].copy_from_slice(b"PE\0\0");
        bad_magic[0x86..0x88].copy_from_slice(&0u16.to_le_bytes());
        bad_magic[0x94..0x96].copy_from_slice(&0x70u16.to_le_bytes());
        bad_magic[0x98..0x9A].copy_from_slice(&0x9999u16.to_le_bytes());
        assert!(parse_pe_sections(&bad_magic).is_none());
    }
}
