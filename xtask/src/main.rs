//! 工作区维护命令。
//!
//! `cargo run -p xtask -- size-report` 读取 `cargo metadata` 与成员目录，
//! 报告生产文件（成员 `src/` 下的 `.rs` 文件）的行数热点和顶层集成测试
//! 目标数量。命令只读仓库，不修改文件，也不参与构建产物。
//!
//! 本 crate 只依赖 `serde_json`，不依赖任何 SDK crate；`check-architecture`
//! 由 #473 添加。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// 生产文件的行数分级。目标区间是 500–1,500 行，2,000 行是硬上限；
/// 分级列出而不是只报总数，超限文件在每次改动后都保持可见。
const TIERS: [usize; 3] = [1_000, 2_000, 5_000];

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
        Some("size-report") => size_report(),
        Some(other) => Err(format!("未知命令 `{other}`；可用命令：size-report")),
        None => Err("缺少命令；可用命令：size-report".to_owned()),
    }
}

/// 一个工作区成员及其顶层集成测试目标。
struct Member {
    name: String,
    dir: PathBuf,
    test_targets: Vec<String>,
}

/// 一个生产文件及其行数。
struct ProductionFile {
    path: PathBuf,
    lines: usize,
}

fn size_report() -> Result<(), String> {
    let metadata = cargo_metadata()?;
    let root = Path::new(
        metadata["workspace_root"]
            .as_str()
            .ok_or("cargo metadata 缺少 workspace_root")?,
    );
    let members = members(&metadata)?;

    let mut production = Vec::new();
    for member in &members {
        production.extend(production_files(&member.dir)?);
    }
    production.sort_by(|left, right| {
        right
            .lines
            .cmp(&left.lines)
            .then_with(|| left.path.cmp(&right.path))
    });

    let total_lines: usize = production.iter().map(|file| file.lines).sum();
    println!("工作区：{}", root.display());
    println!("生产文件：{} 个，{} 行", production.len(), total_lines);
    for tier in TIERS {
        let files: Vec<&ProductionFile> =
            production.iter().filter(|file| file.lines > tier).collect();
        println!("> {tier} 行：{} 个", files.len());
        for file in files {
            println!("  {:>6}  {}", file.lines, display_path(root, &file.path));
        }
    }

    let test_total: usize = members.iter().map(|member| member.test_targets.len()).sum();
    println!("测试目标：{test_total} 个");
    for member in &members {
        println!("  {:<16} {}", member.name, member.test_targets.len());
    }
    Ok(())
}

fn cargo_metadata() -> Result<serde_json::Value, String> {
    // 绑定到构建本 xtask 的 workspace，而不是调用者的当前目录；否则从
    // 另一个 worktree 或主检出运行时，报告会统计错的 workspace。
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--locked", "--format-version", "1", "--no-deps"])
        .arg("--manifest-path")
        .arg(&manifest)
        .output()
        .map_err(|error| format!("无法运行 cargo metadata：{error}"))?;
    if !output.status.success() {
        return Err(format!(
            "cargo metadata 失败：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("无法解析 cargo metadata 的输出：{error}"))
}

fn members(metadata: &serde_json::Value) -> Result<Vec<Member>, String> {
    let packages = metadata["packages"]
        .as_array()
        .ok_or("cargo metadata 缺少 packages")?;
    let mut members = Vec::new();
    for package in packages {
        // `--no-deps` 只返回工作区成员；跳过 registry 包作为防御。
        if !package["source"].is_null() {
            continue;
        }
        let name = package["name"]
            .as_str()
            .ok_or("成员缺少 package.name")?
            .to_owned();
        let manifest = package["manifest_path"]
            .as_str()
            .ok_or("成员缺少 package.manifest_path")?;
        let dir = Path::new(manifest)
            .parent()
            .ok_or("成员清单缺少所在目录")?
            .to_path_buf();
        let mut test_targets = Vec::new();
        for target in package["targets"]
            .as_array()
            .ok_or("成员缺少 package.targets")?
        {
            let is_test = target["kind"]
                .as_array()
                .ok_or("目标缺少 kind")?
                .iter()
                .any(|kind| kind.as_str() == Some("test"));
            if is_test {
                test_targets.push(
                    target["name"]
                        .as_str()
                        .ok_or("测试目标缺少 name")?
                        .to_owned(),
                );
            }
        }
        members.push(Member {
            name,
            dir,
            test_targets,
        });
    }
    members.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(members)
}

fn production_files(member_dir: &Path) -> Result<Vec<ProductionFile>, String> {
    let src = member_dir.join("src");
    let mut files = Vec::new();
    if src.is_dir() {
        walk(&src, &mut files)?;
    }
    Ok(files)
}

fn walk(dir: &Path, files: &mut Vec<ProductionFile>) -> Result<(), String> {
    let mut entries = fs::read_dir(dir)
        .map_err(|error| format!("无法读取 {}：{error}", dir.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("无法读取 {}：{error}", dir.display()))?;
    entries.sort_by_key(|entry| entry.path());
    for entry in entries {
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|error| format!("无法读取 {} 的类型：{error}", path.display()))?;
        if file_type.is_dir() {
            // `src/**/tests/` 是测试模块，不是生产文件；文件大小预算只约束
            // 生产实现，测试模块由测试组织规则单独约束。
            if entry.file_name() == std::ffi::OsStr::new("tests") {
                continue;
            }
            walk(&path, files)?;
        } else if file_type.is_file() && path.extension().is_some_and(|ext| ext == "rs") {
            files.push(ProductionFile {
                lines: line_count(&path)?,
                path,
            });
        }
    }
    Ok(())
}

fn line_count(path: &Path) -> Result<usize, String> {
    let bytes = fs::read(path).map_err(|error| format!("无法读取 {}：{error}", path.display()))?;
    if bytes.is_empty() {
        return Ok(0);
    }
    let newlines = bytes.iter().filter(|byte| **byte == b'\n').count();
    Ok(if bytes.ends_with(b"\n") {
        newlines
    } else {
        newlines + 1
    })
}

fn display_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}
