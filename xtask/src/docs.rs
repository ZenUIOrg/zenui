//! 文档生命周期检查。
//!
//! `check-docs` 只读仓库：校验全仓相对 Markdown 链接、`docs/` 索引可达性、
//! ADR/验收 front matter 与取代回链、证据引用与预算、`ARCHITECTURE.md` 的
//! crate 集合，以及源码注释里的历史引用。它能判定结构漂移，不能判定散文
//! 是否仍然准确；后者由 review 负责。
//!
//! 例外集中在 `docs/check-allowlist.json`：每条必须带 `reason` 与 `expires`。

use crate::{files, metadata};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const EVIDENCE_BUDGET: u64 = 32 * 1024 * 1024;
const ADR_STATUSES: [&str; 6] = [
    "proposed",
    "accepted",
    "rejected",
    "deprecated",
    "superseded",
    "superseded-in-part",
];
const ACCEPTANCE_KINDS: [&str; 3] = ["record", "protocol", "matrix"];
const ACCEPTANCE_STATUSES: [&str; 2] = ["current", "historical"];

#[derive(Default)]
struct Report {
    errors: Vec<String>,
    warnings: Vec<String>,
}

impl Report {
    fn error(&mut self, message: impl Into<String>) {
        self.errors.push(message.into());
    }

    fn warn(&mut self, message: impl Into<String>) {
        self.warnings.push(message.into());
    }
}

pub fn run(warn_only: bool) -> Result<(), String> {
    let workspace = metadata::load()?;
    let markdown = markdown_files(&workspace.root)?;
    let allowlist = Allowlist::load(&workspace.root)?;
    let mut report = Report::default();

    check_links(&workspace.root, &markdown, &mut report)?;
    check_code_blocks(&workspace.root, &markdown, &mut report)?;
    check_reachability(&workspace.root, &markdown, &mut report)?;
    check_adrs(&workspace.root, &mut report)?;
    check_acceptance(&workspace.root, &markdown, &mut report)?;
    check_architecture(&workspace, &mut report)?;
    check_comments(&workspace.root, &allowlist, &mut report)?;
    check_public_docs(&workspace, &mut report)?;

    for error in &report.errors {
        eprintln!("检查失败：{error}");
    }
    for warning in &report.warnings {
        eprintln!("警告：{warning}");
    }
    if report.errors.is_empty() {
        println!("文档检查：通过（{} 条警告）", report.warnings.len());
        Ok(())
    } else if warn_only {
        println!("文档检查：{} 项失败（--warn）", report.errors.len());
        Ok(())
    } else {
        Err(format!("{} 项文档检查未通过", report.errors.len()))
    }
}

fn display(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn markdown_files(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    for name in [
        "README.md",
        "ARCHITECTURE.md",
        "GLOSSARY.md",
        "CONTRIBUTING.md",
        "AGENTS.md",
    ] {
        let path = root.join(name);
        if path.is_file() {
            files.push(path);
        }
    }
    walk_markdown(&root.join("docs"), &mut files)?;
    walk_markdown(&root.join("templates"), &mut files)?;
    files.sort();
    files.dedup();
    Ok(files)
}

fn walk_markdown(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    if !dir.is_dir() {
        return Ok(());
    }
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
            let name = entry.file_name();
            if name == "target" || name == ".git" {
                continue;
            }
            walk_markdown(&path, out)?;
        } else if file_type.is_file() && path.extension().is_some_and(|ext| ext == "md") {
            out.push(path);
        }
    }
    Ok(())
}

fn front_matter(text: &str) -> (BTreeMap<String, String>, &str) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Some(rest) = text
        .strip_prefix("---\r\n")
        .or_else(|| text.strip_prefix("---\n"))
    else {
        return (BTreeMap::new(), text);
    };
    let (end, body_start) = if let Some(end) = rest.find("\r\n---\r\n") {
        (end, end + 7)
    } else if let Some(end) = rest.find("\n---\n") {
        (end, end + 5)
    } else {
        return (BTreeMap::new(), text);
    };
    let mut map = BTreeMap::new();
    for line in rest[..end].lines() {
        if let Some((key, value)) = line.split_once(':') {
            map.insert(key.trim().to_owned(), value.trim().to_owned());
        }
    }
    (map, &rest[body_start..])
}

fn list_values(value: &str) -> Vec<String> {
    value
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .map(|item| item.trim().trim_matches('"').trim_matches('\'').to_owned())
        .filter(|item| !item.is_empty())
        .collect()
}

fn date_valid(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit())
}

fn markdown_targets(text: &str) -> Vec<String> {
    let mut targets = Vec::new();
    let mut in_fence = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let mut rest = line;
        while let Some(index) = rest.find("](") {
            let after = &rest[index + 2..];
            let Some(end) = after.find(')') else {
                break;
            };
            let raw = &after[..end];
            let target = raw
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_start_matches('<')
                .trim_end_matches('>');
            if !target.is_empty() {
                targets.push(target.to_owned());
            }
            rest = &after[end + 1..];
        }
    }
    targets
}

fn relative_path(file: &Path, target: &str) -> Option<PathBuf> {
    if target.starts_with('#') || target.starts_with('/') {
        return None;
    }
    if target.starts_with("http://")
        || target.starts_with("https://")
        || target.starts_with("mailto:")
        || target.starts_with("data:")
    {
        return None;
    }
    let path = target.split('#').next().unwrap_or("");
    if path.is_empty() {
        return None;
    }
    Some(file.parent().unwrap_or_else(|| Path::new(".")).join(path))
}

fn check_links(root: &Path, markdown: &[PathBuf], report: &mut Report) -> Result<(), String> {
    for file in markdown {
        let text = files::read(file)?;
        for target in markdown_targets(&text) {
            let Some(path) = relative_path(file, &target) else {
                continue;
            };
            if !path.exists() {
                report.error(format!("{}: 链接 {} 不存在", display(root, file), target));
            }
        }
    }
    Ok(())
}

fn check_code_blocks(root: &Path, markdown: &[PathBuf], report: &mut Report) -> Result<(), String> {
    for file in markdown {
        let text = files::read(file)?;
        let mut in_fence = false;
        for (index, line) in text.lines().enumerate() {
            let trimmed = line.trim_start();
            let Some(info) = trimmed.strip_prefix("```") else {
                continue;
            };
            if in_fence {
                in_fence = false;
                continue;
            }
            in_fence = true;
            let language = info.trim().to_ascii_lowercase();
            let executable = language == "rust"
                || language == "rs"
                || language == "sh"
                || language == "shell"
                || language == "bash"
                || language == "powershell";
            if executable {
                report.error(format!(
                    "{}:{}: 代码块缺少可执行标记（rust,compile / rust,ignore / sh,run / sh,ignore）",
                    display(root, file),
                    index + 1
                ));
            }
        }
    }
    Ok(())
}

fn check_reachability(
    root: &Path,
    markdown: &[PathBuf],
    report: &mut Report,
) -> Result<(), String> {
    let docs_root = root.join("docs");
    let mut all = BTreeMap::<PathBuf, String>::new();
    for file in markdown {
        if !file.starts_with(&docs_root) {
            continue;
        }
        let canonical = fs::canonicalize(file).unwrap_or_else(|_| file.clone());
        all.insert(canonical, display(root, file));
    }
    let start = docs_root.join("README.md");
    if !start.is_file() {
        report.error("docs/README.md 不存在；文档地图是可达性检查的根".to_owned());
        return Ok(());
    }
    let mut queue = VecDeque::from([start]);
    let mut visited = BTreeSet::new();
    while let Some(file) = queue.pop_front() {
        let canonical = fs::canonicalize(&file).unwrap_or_else(|_| file.clone());
        if !visited.insert(canonical) {
            continue;
        }
        let text = files::read(&file)?;
        for target in markdown_targets(&text) {
            let Some(path) = relative_path(&file, &target) else {
                continue;
            };
            if path.extension().is_none_or(|ext| ext != "md") {
                continue;
            }
            let Ok(canonical) = fs::canonicalize(&path) else {
                continue;
            };
            if all.contains_key(&canonical) {
                queue.push_back(path);
            }
        }
    }
    for (canonical, path) in all {
        if path == "docs/README.md" {
            continue;
        }
        if !visited.contains(&canonical) {
            report.error(format!("{path}: 未被 docs/README.md 索引收录"));
        }
    }
    Ok(())
}

struct Adr {
    filename: String,
    status: String,
    date: String,
    supersedes: Vec<String>,
    superseded_by: Vec<String>,
}

fn check_adrs(root: &Path, report: &mut Report) -> Result<(), String> {
    let dir = root.join("docs/adr");
    let mut files = fs::read_dir(&dir)
        .map_err(|error| format!("无法读取 {}：{error}", dir.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("无法读取 {}：{error}", dir.display()))?;
    files.sort_by_key(|entry| entry.path());
    let index = files::read(&dir.join("README.md"))?;
    let mut adrs = BTreeMap::<String, Adr>::new();
    for entry in files {
        let path = entry.path();
        if !path.is_file() || path.extension().is_none_or(|ext| ext != "md") {
            continue;
        }
        let filename = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("")
            .to_owned();
        if filename == "README.md" {
            continue;
        }
        let stem = filename.trim_end_matches(".md");
        let Some(number) = stem.get(..4) else {
            report.error(format!("docs/adr/{filename}: 文件名缺少四位编号"));
            continue;
        };
        if !number.chars().all(|ch| ch.is_ascii_digit())
            || stem.as_bytes().get(4) != Some(&b'-')
            || !stem[5..]
                .chars()
                .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
        {
            report.error(format!(
                "docs/adr/{filename}: 文件名应为 NNNN-kebab-case.md"
            ));
            continue;
        }
        if adrs.contains_key(number) {
            report.error(format!("docs/adr/{filename}: 编号 {number} 重复"));
            continue;
        }
        let text = files::read(&path)?;
        let (meta, _) = front_matter(&text);
        let status = meta.get("status").cloned().unwrap_or_default();
        let date = meta.get("date").cloned().unwrap_or_default();
        if !ADR_STATUSES.contains(&status.as_str()) {
            report.error(format!("docs/adr/{filename}: status 缺失或非法"));
        }
        if !date_valid(&date) {
            report.error(format!("docs/adr/{filename}: date 缺失或格式错误"));
        }
        if !index.contains(&filename) {
            report.error(format!("docs/adr/README.md: 未收录 {filename}"));
        }
        let supersedes = meta
            .get("supersedes")
            .map(|value| list_values(value))
            .unwrap_or_default();
        let superseded_by = meta
            .get("superseded_by")
            .map(|value| list_values(value))
            .unwrap_or_default();
        adrs.insert(
            number.to_owned(),
            Adr {
                filename,
                status,
                date,
                supersedes,
                superseded_by,
            },
        );
    }
    for (number, adr) in &adrs {
        for target in &adr.supersedes {
            let Some(other) = adrs.get(target) else {
                report.error(format!(
                    "docs/adr/{}: supersedes {target} 不存在",
                    adr.filename
                ));
                continue;
            };
            if !other.superseded_by.contains(number) {
                report.error(format!(
                    "docs/adr/{}: 取代 {target}，但 {target} 未登记 superseded_by",
                    adr.filename
                ));
            }
        }
        for target in &adr.superseded_by {
            let Some(other) = adrs.get(target) else {
                report.error(format!(
                    "docs/adr/{}: superseded_by {target} 不存在",
                    adr.filename
                ));
                continue;
            };
            if !other.supersedes.contains(number) {
                report.error(format!(
                    "docs/adr/{}: 被 {target} 取代，但 {target} 未登记 supersedes",
                    adr.filename
                ));
            }
        }
        if adr.status == "superseded-in-part" && adr.superseded_by.is_empty() {
            report.warn(format!(
                "docs/adr/{}: superseded-in-part 未登记 superseded_by",
                adr.filename
            ));
        }
        let prefix = format!("| [{number}](");
        let row = index
            .lines()
            .find(|line| line.trim_start().starts_with(&prefix) && line.contains(&adr.filename));
        let Some(row) = row else {
            report.error(format!(
                "docs/adr/README.md: 编号 {number} 的索引行缺少或格式错误"
            ));
            continue;
        };
        let columns: Vec<&str> = row.split('|').map(str::trim).collect();
        if columns.len() < 5 || columns[3] != adr.status || columns[4] != adr.date {
            report.error(format!(
                "docs/adr/README.md: 编号 {number} 的状态/日期与 front matter 不一致"
            ));
        }
    }
    Ok(())
}

fn check_acceptance(root: &Path, markdown: &[PathBuf], report: &mut Report) -> Result<(), String> {
    let dir = root.join("docs/acceptance");
    let index = files::read(&dir.join("README.md"))?;
    let mut all_text = String::new();
    let mut referenced = BTreeSet::new();
    for file in markdown {
        let text = files::read(file)?;
        for target in markdown_targets(&text) {
            if let Some(path) = relative_path(file, &target)
                && path.exists()
            {
                referenced.insert(fs::canonicalize(&path).unwrap_or(path));
            }
        }
        all_text.push_str(&text);
        all_text.push('\n');
    }
    let mut files = fs::read_dir(&dir)
        .map_err(|error| format!("无法读取 {}：{error}", dir.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("无法读取 {}：{error}", dir.display()))?;
    files.sort_by_key(|entry| entry.path());
    let mut records = BTreeMap::<String, (String, String, String, String)>::new();
    for entry in files {
        let path = entry.path();
        if !path.is_file() || path.extension().is_none_or(|ext| ext != "md") {
            continue;
        }
        let filename = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("")
            .to_owned();
        if filename == "README.md" {
            continue;
        }
        let text = files::read(&path)?;
        let (meta, _) = front_matter(&text);
        let kind = meta.get("kind").cloned().unwrap_or_default();
        let status = meta.get("status").cloned().unwrap_or_default();
        let date = meta.get("date").cloned().unwrap_or_default();
        let baseline = meta.get("baseline").cloned().unwrap_or_default();
        if !ACCEPTANCE_KINDS.contains(&kind.as_str()) {
            report.error(format!("docs/acceptance/{filename}: kind 缺失或非法"));
        }
        if !ACCEPTANCE_STATUSES.contains(&status.as_str()) {
            report.error(format!("docs/acceptance/{filename}: status 缺失或非法"));
        }
        if !date_valid(&date) {
            report.error(format!("docs/acceptance/{filename}: date 缺失或格式错误"));
        }
        if kind == "record" {
            if baseline.is_empty() {
                report.error(format!("docs/acceptance/{filename}: record 缺少 baseline"));
            } else if baseline != "none" && !commit_exists(root, &baseline) {
                report.error(format!(
                    "docs/acceptance/{filename}: baseline {baseline} 不存在"
                ));
            }
        }
        if let Some(evidence) = meta.get("evidence") {
            let evidence_path = dir.join(evidence);
            if !evidence_path.exists() {
                report.error(format!(
                    "docs/acceptance/{filename}: evidence {evidence} 不存在"
                ));
            }
        }
        if !index.contains(&filename) {
            report.error(format!("docs/acceptance/README.md: 未收录 {filename}"));
        }
        records.insert(filename.clone(), (kind, status, date, baseline));
    }
    for (filename, (kind, status, date, baseline)) in &records {
        let needle = format!("]({filename})");
        let row = index
            .lines()
            .find(|line| line.trim_start().starts_with("| [") && line.contains(&needle));
        let Some(row) = row else {
            report.error(format!(
                "docs/acceptance/README.md: {filename} 的索引行缺少或格式错误"
            ));
            continue;
        };
        let columns: Vec<&str> = row.split('|').map(str::trim).collect();
        let expected_baseline = if baseline.is_empty() {
            "-".to_owned()
        } else if baseline == "none" {
            "未记录".to_owned()
        } else {
            format!("`{baseline}`")
        };
        if columns.len() < 6
            || columns[2] != kind
            || columns[3] != status
            || columns[4] != date
            || columns[5] != expected_baseline
        {
            report.error(format!(
                "docs/acceptance/README.md: {filename} 的元数据与 front matter 不一致"
            ));
        }
    }

    let evidence_dir = dir.join("evidence");
    let mut evidence_files = Vec::new();
    walk_all(&evidence_dir, &mut evidence_files)?;
    let mut basenames = BTreeMap::<String, usize>::new();
    for file in &evidence_files {
        let name = file
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        *basenames.entry(name.to_owned()).or_default() += 1;
    }
    let mut total = 0u64;
    for file in &evidence_files {
        let size = file
            .metadata()
            .map_err(|error| format!("无法读取 {}：{error}", file.display()))?
            .len();
        total += size;
        let name = file
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("")
            .to_owned();
        if name == "README.md" || name == "manifest.json" {
            continue;
        }
        let canonical = fs::canonicalize(file).unwrap_or_else(|_| file.clone());
        let rel = display(root, file);
        let image = file.extension().is_some_and(|ext| {
            matches!(
                ext.to_str().unwrap_or(""),
                "png" | "jpg" | "jpeg" | "gif" | "webp"
            )
        });
        let named = if image {
            basenames.get(&name).is_some_and(|count| *count == 1) && all_text.contains(&name)
        } else {
            !name.is_empty() && all_text.contains(&name)
        };
        if referenced.contains(&canonical) || all_text.contains(&rel) || named {
            continue;
        }
        report.error(format!("{rel}: 证据未被任何文档引用"));
    }
    if total > EVIDENCE_BUDGET {
        report.error(format!(
            "docs/acceptance/evidence: {} MiB 超过 {} MiB 预算",
            total / 1024 / 1024,
            EVIDENCE_BUDGET / 1024 / 1024
        ));
    }
    Ok(())
}

fn walk_all(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    if !dir.is_dir() {
        return Ok(());
    }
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
            walk_all(&path, out)?;
        } else if file_type.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

fn commit_exists(root: &Path, rev: &str) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["cat-file", "-e", &format!("{rev}^{{commit}}")])
        .status()
        .is_ok_and(|status| status.success())
}

fn check_architecture(workspace: &metadata::Workspace, report: &mut Report) -> Result<(), String> {
    let text = files::read(&workspace.root.join("ARCHITECTURE.md"))?;
    let mut table = BTreeSet::new();
    let mut in_crate_table = false;
    for line in text.lines() {
        if line.starts_with("| crate |") {
            in_crate_table = true;
            continue;
        }
        if in_crate_table {
            if !line.starts_with('|') {
                break;
            }
            if let Some(name) = first_backtick(line) {
                table.insert(name.to_owned());
            }
        }
    }
    let packages: BTreeSet<String> = workspace
        .packages
        .iter()
        .map(|package| package.name.clone())
        .collect();
    for name in &packages {
        if !table.contains(name) {
            report.error(format!("ARCHITECTURE.md: crate 表缺少 {name}"));
        }
    }
    for name in &table {
        if !packages.contains(name) {
            report.error(format!("ARCHITECTURE.md: crate 表包含未知成员 {name}"));
        }
    }
    Ok(())
}

fn first_backtick(line: &str) -> Option<&str> {
    let start = line.find('`')?;
    let rest = &line[start + 1..];
    let end = rest.find('`')?;
    Some(&rest[..end])
}

struct Allowlist {
    entries: Vec<(String, String, Option<usize>)>,
}

impl Allowlist {
    fn load(root: &Path) -> Result<Self, String> {
        let path = root.join("docs/check-allowlist.json");
        if !path.is_file() {
            return Ok(Self {
                entries: Vec::new(),
            });
        }
        let value: serde_json::Value = serde_json::from_str(&files::read(&path)?)
            .map_err(|error| format!("无法解析 {}：{error}", path.display()))?;
        let entries = value
            .as_array()
            .ok_or_else(|| "docs/check-allowlist.json 必须是数组".to_owned())?
            .iter()
            .map(|entry| {
                let rule = entry["rule"]
                    .as_str()
                    .ok_or_else(|| "allowlist 条目缺少 rule".to_owned())?;
                let path = entry["path"]
                    .as_str()
                    .ok_or_else(|| "allowlist 条目缺少 path".to_owned())?;
                let reason = entry["reason"]
                    .as_str()
                    .ok_or_else(|| "allowlist 条目缺少 reason".to_owned())?;
                let owner = entry["owner"]
                    .as_str()
                    .ok_or_else(|| "allowlist 条目缺少 owner".to_owned())?;
                let expires = entry["expires"]
                    .as_str()
                    .ok_or_else(|| "allowlist 条目缺少 expires".to_owned())?;
                if reason.is_empty() || owner.is_empty() || expires.is_empty() {
                    return Err("allowlist 的 reason/owner/expires 不能为空".to_owned());
                }
                let line = entry["line"].as_u64().map(|line| line as usize);
                Ok((rule.to_owned(), path.to_owned(), line))
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(Self { entries })
    }

    fn allows(&self, rule: &str, path: &str, line: usize) -> bool {
        self.entries
            .iter()
            .any(|(entry_rule, entry_path, entry_line)| {
                entry_rule == rule
                    && (entry_path == path || path.ends_with(entry_path.trim_start_matches('/')))
                    && entry_line.is_none_or(|expected| expected == line)
            })
    }
}

fn check_comments(root: &Path, allowlist: &Allowlist, report: &mut Report) -> Result<(), String> {
    let files = files::rust_files(&root.join("crates"))?;
    for file in files {
        let rel = display(root, &file);
        let text = files::read(&file)?;
        for (index, line) in text.lines().enumerate() {
            let number = index + 1;
            let trimmed = line.trim_start();
            if !trimmed.starts_with("//") {
                continue;
            }
            let local = !trimmed.starts_with("//!");
            if trimmed.contains('§') && !allowlist.allows("comment-section", &rel, number) {
                report.error(format!("{rel}:{number}: 注释用 § 代替局部解释"));
            }
            if local
                && trimmed.contains("docs/")
                && !trimmed.contains("http")
                && !allowlist.allows("comment-path", &rel, number)
            {
                report.error(format!("{rel}:{number}: 局部注释引用 docs/ 路径"));
            }
            if contains_issue_reference(trimmed) && !allowlist.allows("comment-issue", &rel, number)
            {
                report.warn(format!("{rel}:{number}: 注释引用 issue 编号"));
            }
        }
    }
    Ok(())
}

fn contains_issue_reference(line: &str) -> bool {
    let bytes = line.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'#' {
            let digits = bytes[index + 1..]
                .iter()
                .take_while(|byte| byte.is_ascii_digit())
                .count();
            if digits >= 3 {
                return true;
            }
        }
        index += 1;
    }
    false
}

fn check_public_docs(workspace: &metadata::Workspace, report: &mut Report) -> Result<(), String> {
    for name in metadata::SDK_CRATES {
        let Some(package) = workspace.package(name) else {
            continue;
        };
        let path = package.dir.join("src/lib.rs");
        let text = files::read(&path)?;
        if !text.contains("missing_docs") {
            report.warn(format!(
                "{}: 未启用 missing_docs lint",
                display(&workspace.root, &path)
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn front_matter_accepts_lf_crlf_and_bom() {
        for text in [
            "---\nstatus: accepted\ndate: 2026-12-01\n---\n\n# Title\nbody",
            "\u{feff}---\r\nstatus: accepted\r\ndate: 2026-12-01\r\n---\r\n\r\n# Title\r\nbody",
        ] {
            let (meta, body) = front_matter(text);
            assert_eq!(meta.get("status").map(String::as_str), Some("accepted"));
            assert_eq!(meta.get("date").map(String::as_str), Some("2026-12-01"));
            assert!(body.trim_start().starts_with("# Title"));
        }
    }

    #[test]
    fn markdown_targets_skip_fences_and_titles() {
        let text = "[a](one.md)\n```\n[b](inside.md)\n```\n[c](two.md#x \"t\")";
        assert_eq!(markdown_targets(text), vec!["one.md", "two.md#x"]);
    }

    #[test]
    fn list_values_trims_brackets() {
        assert_eq!(list_values("[0009, 0016]"), vec!["0009", "0016"]);
        assert!(list_values("[]").is_empty());
    }

    #[test]
    fn date_valid_checks_shape() {
        assert!(date_valid("2026-12-01"));
        assert!(!date_valid("2026-1-1"));
        assert!(!date_valid("2026/12/01"));
    }

    #[test]
    fn issue_reference_requires_three_digits() {
        assert!(contains_issue_reference("see #123"));
        assert!(!contains_issue_reference("see #12"));
        assert!(!contains_issue_reference("see #abc"));
    }
}
