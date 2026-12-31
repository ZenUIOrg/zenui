//! 可复现二进制体积与 PE 节区分解报告器（`cargo run -p xtask --locked -- binary-size`）。
//!
//! 面向默认模板（`templates/minimal-app`）或指定清单，在单个或多个 Cargo profile
//! （`release` / `release-dist` / `release-size` / `release-abort`）下执行真实构建，
//! 解析产出可执行文件的总字节数与 PE 节区（`.text` / `.rdata` / `.data` / `.pdata` 等）
//! 占用，以人类可读表格或 `--json` 输出，作为跨阶段优化的可量化基线证据。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use serde::Serialize;

use crate::metadata;

const DEFAULT_MANIFEST: &str = "templates/minimal-app/Cargo.toml";
const ALL_PROFILES: &[&str] = &["release", "release-dist", "release-size", "release-abort"];
const USAGE: &str = "用法：cargo run -p xtask --locked -- binary-size [--profile <release|release-dist|release-size|release-abort|all>] [--manifest-path <path>] [--package <name>] [--bin <name>] [--features <list>] [--no-default-features] [--json]";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Options {
    profiles: Vec<String>,
    manifest_path: Option<PathBuf>,
    package: Option<String>,
    bin: Option<String>,
    features: Option<String>,
    no_default_features: bool,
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

/// 单个 profile 下一次构建产出的可执行文件体积摘要。
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BinarySizeReport {
    pub profile: String,
    pub binary_path: String,
    pub file_bytes: u64,
    pub build_ms: u64,
    pub subsystem: Option<u16>,
    pub sections: Vec<SectionSize>,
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

    let mut reports = Vec::with_capacity(opts.profiles.len());
    for profile in &opts.profiles {
        reports.push(build_and_measure(
            &workspace.root,
            &manifest_path,
            profile,
            &opts,
        )?);
    }

    if opts.json {
        let json = serde_json::to_string_pretty(&reports)
            .map_err(|err| format!("序列化 binary-size JSON 失败：{err}"))?;
        println!("{json}");
    } else {
        print_table(&manifest_path, &reports);
    }
    Ok(())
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

fn build_and_measure(
    workspace_root: &Path,
    manifest_path: &Path,
    profile: &str,
    opts: &Options,
) -> Result<BinarySizeReport, String> {
    let started = Instant::now();
    let mut cmd = Command::new(env!("CARGO"));
    cmd.current_dir(workspace_root);
    cmd.args(["build", "--locked", "--manifest-path"])
        .arg(manifest_path)
        .args([
            "--profile",
            profile,
            "--message-format=json-render-diagnostics",
        ]);
    if let Some(pkg) = &opts.package {
        cmd.args(["-p", pkg]);
    }
    if let Some(bin) = &opts.bin {
        cmd.args(["--bin", bin]);
    }
    if opts.no_default_features {
        cmd.arg("--no-default-features");
    }
    if let Some(features) = &opts.features {
        cmd.args(["--features", features]);
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::inherit());

    let output = cmd
        .output()
        .map_err(|err| format!("无法启动 cargo build --profile {profile}：{err}"))?;
    if !output.status.success() {
        return Err(format!(
            "cargo build --profile {profile} 失败（退出码 {:?}）",
            output.status.code()
        ));
    }
    let build_ms = started.elapsed().as_millis() as u64;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let binary = find_built_binary(&stdout, opts.bin.as_deref())
        .ok_or_else(|| format!("cargo build --profile {profile} 未产出可执行二进制文件"))?;
    let bytes =
        fs::read(&binary).map_err(|err| format!("读取产物 {} 失败：{err}", binary.display()))?;
    let (subsystem, sections) = parse_pe_sections(&bytes).unwrap_or((None, Vec::new()));

    Ok(BinarySizeReport {
        profile: profile.to_owned(),
        binary_path: binary.display().to_string(),
        file_bytes: bytes.len() as u64,
        build_ms,
        subsystem,
        sections,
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

/// 纯安全 Rust 解析 PE32 / PE32+ 头与节表（非 PE 或截断/溢出格式返回 `None`）。
pub fn parse_pe_sections(bytes: &[u8]) -> Option<(Option<u16>, Vec<SectionSize>)> {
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
    let subsystem = if opt_hdr.len() >= 70 {
        let magic = u16::from_le_bytes(opt_hdr[0..2].try_into().ok()?);
        if magic == 0x10B || magic == 0x20B {
            Some(u16::from_le_bytes(opt_hdr[68..70].try_into().ok()?))
        } else {
            return None;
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
    for idx in 0..num_sections {
        let start = section_table.checked_add(idx.checked_mul(40)?)?;
        let end = start.checked_add(40)?;
        let hdr = bytes.get(start..end)?;
        let raw_name = &hdr[0..8];
        let name_end = raw_name.iter().position(|&b| b == 0).unwrap_or(8);
        let name = String::from_utf8_lossy(&raw_name[..name_end]).into_owned();
        let virtual_bytes = u64::from(u32::from_le_bytes(hdr[8..12].try_into().ok()?));
        let raw_bytes = u64::from(u32::from_le_bytes(hdr[16..20].try_into().ok()?));
        sections.push(SectionSize {
            name,
            raw_bytes,
            virtual_bytes,
        });
    }
    Some((subsystem, sections))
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_binary_size_args_and_all_profiles() {
        let opts = parse_args(&[
            "--profile".to_owned(),
            "all".to_owned(),
            "--json".to_owned(),
            "--no-default-features".to_owned(),
            "--features".to_owned(),
            "complex-scripts".to_owned(),
        ])
        .expect("parse args");
        assert_eq!(opts.profiles.len(), 4);
        assert_eq!(opts.profiles[0], "release");
        assert_eq!(opts.profiles[3], "release-abort");
        assert!(opts.json);
        assert!(opts.no_default_features);
        assert_eq!(opts.features.as_deref(), Some("complex-scripts"));
    }

    #[test]
    fn parses_minimal_synthetic_pe_header_and_sections() {
        let mut buf = vec![0u8; 0x200];
        buf[0..2].copy_from_slice(b"MZ");
        buf[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        buf[0x80..0x84].copy_from_slice(b"PE\0\0");
        // NumberOfSections = 2, SizeOfOptionalHeader = 0x70
        buf[0x86..0x88].copy_from_slice(&2u16.to_le_bytes());
        buf[0x94..0x96].copy_from_slice(&0x70u16.to_le_bytes());
        // Optional header PE32+ magic (0x20B) at opt_start(0x98)
        buf[0x98..0x9A].copy_from_slice(&0x20Bu16.to_le_bytes());
        // Subsystem = 2 (Windows GUI) at opt_start(0x98) + 68 = 0xDC
        buf[0xDC..0xDE].copy_from_slice(&2u16.to_le_bytes());
        // Section 0 at 0x98 + 0x70 = 0x108: ".text"
        buf[0x108..0x10D].copy_from_slice(b".text");
        buf[0x110..0x114].copy_from_slice(&4096u32.to_le_bytes());
        buf[0x118..0x11C].copy_from_slice(&4608u32.to_le_bytes());
        // Section 1 at 0x130: ".rdata"
        buf[0x130..0x136].copy_from_slice(b".rdata");
        buf[0x138..0x13C].copy_from_slice(&1024u32.to_le_bytes());
        buf[0x140..0x144].copy_from_slice(&1536u32.to_le_bytes());

        let (sub, sections) = parse_pe_sections(&buf).expect("valid PE");
        assert_eq!(sub, Some(2));
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].name, ".text");
        assert_eq!(sections[0].virtual_bytes, 4096);
        assert_eq!(sections[0].raw_bytes, 4608);
        assert_eq!(sections[1].name, ".rdata");
        assert_eq!(sections[1].virtual_bytes, 1024);
        assert_eq!(sections[1].raw_bytes, 1536);
    }

    #[test]
    fn rejects_non_pe_bytes_without_panicking() {
        assert!(parse_pe_sections(b"").is_none());
        assert!(parse_pe_sections(b"\x7fELF\x02\x01\x01\0").is_none());

        let mut truncated = vec![0u8; 0x80];
        truncated[0..2].copy_from_slice(b"MZ");
        truncated[0x3C..0x40].copy_from_slice(&0x1000u32.to_le_bytes());
        assert!(parse_pe_sections(&truncated).is_none());

        // e_lfanew = u32::MAX 不得触发溢出 panic。
        let mut max_lfanew = vec![0u8; 0x40];
        max_lfanew[0..2].copy_from_slice(b"MZ");
        max_lfanew[0x3C..0x40].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_pe_sections(&max_lfanew).is_none());

        // 截断为 20 字节的节表项（不足完整 40 字节 IMAGE_SECTION_HEADER）必须拒绝。
        let mut short_sec = vec![0u8; 0x108 + 20];
        short_sec[0..2].copy_from_slice(b"MZ");
        short_sec[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        short_sec[0x80..0x84].copy_from_slice(b"PE\0\0");
        short_sec[0x86..0x88].copy_from_slice(&1u16.to_le_bytes());
        short_sec[0x94..0x96].copy_from_slice(&0x70u16.to_le_bytes());
        short_sec[0x98..0x9A].copy_from_slice(&0x20Bu16.to_le_bytes());
        assert!(parse_pe_sections(&short_sec).is_none());

        // 声称 u16::MAX 个节但在表边界之外，必须直接返回 None 且不做大分配。
        short_sec[0x86..0x88].copy_from_slice(&u16::MAX.to_le_bytes());
        assert!(parse_pe_sections(&short_sec).is_none());

        // 非法 OptionalHeader magic 必须拒绝。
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
