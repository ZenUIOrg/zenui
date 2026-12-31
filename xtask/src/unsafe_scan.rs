//! unsafe 边界扫描。
//!
//! 只有平台白名单 crate（`zenui-windows` 与独立原生图形后端 `zenui-dx12` /
//! `zenui-metal` / `zenui-vulkan`）可以包含平台 unsafe；`zenui-perf` 的计数分配器是唯一登记在案的
//! 例外（验证专用，不进入产品依赖图）。其余 crate（含 `zenui-gpu` 与
//! `zenui-render`）必须声明 `#![forbid(unsafe_code)]` 且不出现 unsafe 构造。
//!
//! 白名单平台 crate 内部要求：每个 `unsafe fn`/`unsafe impl`/`unsafe trait`
//! 有安全注释；每个生产 `unsafe` 块必须能被说明——所在 item 的安全注释、
//! 相邻注释或块内注释至少命中一条。同一函数内的一组平台调用共享一条
//! 说明，因此不要求每个块单独重复。集成测试与内联 `#[cfg(test)]` 不审计。

use std::path::Path;

use crate::files;
use crate::metadata::Workspace;

/// 允许包含平台 `unsafe` 并执行同级生产安全注释审计的 crate 白名单（ADR-0001、ADR-0095）。
pub const PLATFORM_UNSAFE_CRATES: [&str; 4] =
    ["zenui-windows", "zenui-dx12", "zenui-metal", "zenui-vulkan"];

/// perf 例外只覆盖计数分配器。
const PERF_ALLOWED_FILE: &str = "crates/perf/src/alloc.rs";

struct Site {
    line: usize,
    kind: &'static str,
}

pub struct UnsafeReport {
    pub audited_crates: Vec<String>,
    pub platform_blocks: usize,
    pub platform_production_blocks: usize,
    pub platform_documented_blocks: usize,
    pub platform_comments: usize,
    pub platform_items: usize,
    pub notes: Vec<String>,
}

pub fn check(workspace: &Workspace) -> Result<UnsafeReport, Vec<String>> {
    let mut violations = Vec::new();
    let mut report = UnsafeReport {
        audited_crates: Vec::new(),
        platform_blocks: 0,
        platform_production_blocks: 0,
        platform_documented_blocks: 0,
        platform_comments: 0,
        platform_items: 0,
        notes: Vec::new(),
    };

    for package in &workspace.packages {
        let is_platform_unsafe = PLATFORM_UNSAFE_CRATES.contains(&package.name.as_str());
        let is_perf = package.name == "zenui-perf";
        if is_platform_unsafe {
            report.audited_crates.push(package.name.clone());
        } else if !is_perf {
            check_forbid_attribute(workspace, package, &mut violations);
        }

        let paths = match files::rust_files(&package.dir) {
            Ok(paths) => paths,
            Err(error) => {
                violations.push(error);
                continue;
            }
        };
        for path in paths {
            let relative = workspace.display(&path);
            let text = match files::read(&path) {
                Ok(text) => text,
                Err(error) => {
                    violations.push(error);
                    continue;
                }
            };
            let clean = sanitize(&text);
            let sites = unsafe_sites(&clean);
            if sites.is_empty() {
                continue;
            }
            if is_platform_unsafe {
                audit_platform_file(
                    &relative,
                    &path,
                    &text,
                    &clean,
                    &sites,
                    &mut report,
                    &mut violations,
                );
            } else if is_perf {
                if relative != PERF_ALLOWED_FILE {
                    for site in &sites {
                        violations.push(format!(
                            "unsafe 边界：{relative}:{} 出现 {}；zenui-perf 只允许计数分配器",
                            site.line, site.kind
                        ));
                    }
                    continue;
                }
                audit_perf_allocator(&relative, &text, &sites, &mut violations);
            } else {
                for site in &sites {
                    violations.push(format!(
                        "unsafe 边界：{relative}:{} 出现 {}；只有 {} 可以包含平台 unsafe",
                        site.line,
                        site.kind,
                        PLATFORM_UNSAFE_CRATES.join(" / ")
                    ));
                }
            }
        }
    }

    report.notes.push(format!(
        "allowlist：{PERF_ALLOWED_FILE}（计数 GlobalAlloc，验证专用，不进入产品依赖图）"
    ));
    if violations.is_empty() {
        Ok(report)
    } else {
        Err(violations)
    }
}

fn check_forbid_attribute(
    workspace: &Workspace,
    package: &crate::metadata::Package,
    violations: &mut Vec<String>,
) {
    // 非白名单平台 crate 与 perf 的成员必须在 crate 根声明 forbid；macro 与 xtask 也适用。
    let candidates = [
        package.dir.join("src/lib.rs"),
        package.dir.join("src/main.rs"),
    ];
    let Some(path) = candidates.iter().find(|path| path.is_file()) else {
        violations.push(format!(
            "unsafe 边界：{} 找不到 src/lib.rs 或 src/main.rs",
            package.name
        ));
        return;
    };
    let text = match files::read(path) {
        Ok(text) => text,
        Err(error) => {
            violations.push(error);
            return;
        }
    };
    if !text.contains("#![forbid(unsafe_code)]") {
        violations.push(format!(
            "unsafe 边界：{} 缺少 #![forbid(unsafe_code)]",
            workspace.display(path)
        ));
    }
}

fn audit_platform_file(
    relative: &str,
    path: &Path,
    text: &str,
    clean: &str,
    sites: &[Site],
    report: &mut UnsafeReport,
    violations: &mut Vec<String>,
) {
    let lines: Vec<&str> = text.lines().collect();
    let clean_lines: Vec<&str> = clean.lines().collect();
    let comments = lines.iter().filter(|line| is_safety_comment(line)).count();
    // 内联 `#[cfg(test)]` 模块之后的块属于测试，不进入生产审计。
    let test_cutoff = lines
        .iter()
        .position(|line| line.trim() == "#[cfg(test)]")
        .unwrap_or(lines.len());
    let production = path_is_production(path);
    let blocks: Vec<&Site> = sites
        .iter()
        .filter(|site| site.kind == "unsafe 块")
        .collect();
    let production_blocks: Vec<&&Site> = blocks
        .iter()
        .filter(|site| production && site.line <= test_cutoff)
        .collect();
    let items: Vec<&Site> = sites
        .iter()
        .filter(|site| site.kind != "unsafe 块")
        .collect();
    report.platform_blocks += blocks.len();
    report.platform_items += items.len();
    if production {
        report.platform_comments += comments;
        report.platform_production_blocks += production_blocks.len();
    }

    for site in &items {
        if !has_safety_comment_before(&lines, site.line, 12) {
            violations.push(format!(
                "unsafe 注释：{relative}:{} 的 {} 缺少安全注释（前 12 行）",
                site.line, site.kind
            ));
        }
    }
    if blocks.is_empty() {
        return;
    }
    if comments == 0 {
        violations.push(format!(
            "unsafe 注释：{relative} 含 {} 个 unsafe 块但没有任何安全注释",
            blocks.len()
        ));
    }
    let depths = line_depths(&clean_lines);
    for site in production_blocks {
        // 三种说明方式任一成立：函数/实现的 SAFETY 注释（含 `# Safety` 文档）、
        // 块前 10 行的注释、块内注释。同一组平台调用共享一条说明。
        let documented = enclosing_item_start(&clean_lines, &depths, site.line)
            .is_some_and(|start| has_safety_comment_between(&lines, start, site.line))
            || has_comment_before(&lines, site.line, 10)
            || block_body_has_comment(&lines, site.line);
        if documented {
            report.platform_documented_blocks += 1;
            continue;
        }
        violations.push(format!(
            "unsafe 注释：{relative}:{} 的 unsafe 块缺少说明（所在函数的 SAFETY 注释、前 10 行注释或块内注释）",
            site.line
        ));
    }
}

/// 每行开始处的花括号深度；用于定位块所属的 item 边界。
fn line_depths(clean_lines: &[&str]) -> Vec<usize> {
    let mut depth = 0;
    let mut depths = Vec::with_capacity(clean_lines.len());
    for line in clean_lines {
        depths.push(depth);
        depth += line.matches('{').count();
        depth = depth.saturating_sub(line.matches('}').count());
    }
    depths
}

/// 从块所在行向前找最近的、深度更浅且形如 item 声明的行；
/// 返回包含文档/属性注释的起始行（1 起）。
fn enclosing_item_start(clean_lines: &[&str], depths: &[usize], line: usize) -> Option<usize> {
    let index = line.checked_sub(1)?;
    let block_depth = *depths.get(index)?;
    let item = (0..index).rev().find(|candidate| {
        depths[*candidate] < block_depth && is_item_signature(clean_lines[*candidate])
    })?;
    let mut start = item + 1;
    while start > 1 && is_attached_line(clean_lines[start - 2]) {
        start -= 1;
    }
    Some(start)
}

fn is_item_signature(clean_line: &str) -> bool {
    clean_line
        .split(|character: char| !(character.is_ascii_alphanumeric() || character == '_'))
        .any(|token| matches!(token, "fn" | "impl" | "trait" | "mod" | "static" | "const"))
}

fn is_attached_line(clean_line: &str) -> bool {
    // 注释与属性在 sanitize 后变空；原始行只用于判断归属，这里只看代码是否为空。
    clean_line.trim().is_empty()
}

fn has_safety_comment_between(lines: &[&str], start: usize, end: usize) -> bool {
    lines
        .get(start.saturating_sub(1)..end.saturating_sub(1))
        .is_some_and(|slice| slice.iter().any(|line| is_safety_comment(line)))
}

fn has_comment_before(lines: &[&str], line: usize, window: usize) -> bool {
    let start = line.saturating_sub(window + 1);
    lines
        .get(start..line.saturating_sub(1))
        .is_some_and(|slice| slice.iter().any(|line| is_comment_line(line)))
}

fn block_body_has_comment(lines: &[&str], line: usize) -> bool {
    lines
        .get(line.saturating_sub(1)..(line + 40).min(lines.len()))
        .is_some_and(|slice| slice.iter().any(|line| is_comment_line(line)))
}

fn is_comment_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("//") || trimmed.starts_with('*')
}

fn audit_perf_allocator(relative: &str, text: &str, sites: &[Site], violations: &mut Vec<String>) {
    let lines: Vec<&str> = text.lines().collect();
    for site in sites {
        if site.kind == "unsafe 块" {
            if !has_safety_comment_before(&lines, site.line, 3)
                && !has_safety_comment_on(&lines, site.line)
            {
                violations.push(format!(
                    "unsafe 注释：{relative}:{} 的 unsafe 块缺少安全注释（前 3 行）",
                    site.line
                ));
            }
        } else if !has_safety_comment_before(&lines, site.line, 12) {
            violations.push(format!(
                "unsafe 注释：{relative}:{} 的 {} 缺少安全注释（前 12 行）",
                site.line, site.kind
            ));
        }
    }
}

fn path_is_production(path: &Path) -> bool {
    !path
        .components()
        .any(|component| component.as_os_str() == "tests")
}

fn has_safety_comment_before(lines: &[&str], line: usize, window: usize) -> bool {
    let start = line.saturating_sub(window + 1);
    lines
        .get(start..line.saturating_sub(1))
        .is_some_and(|slice| slice.iter().any(|line| is_safety_comment(line)))
}

fn has_safety_comment_on(lines: &[&str], line: usize) -> bool {
    lines
        .get(line.saturating_sub(1))
        .is_some_and(|line| is_safety_comment(line))
}

fn is_safety_comment(line: &str) -> bool {
    line.contains("安全") || line.to_ascii_lowercase().contains("safety")
}

/// 移除注释与字符串字面量，保留换行与字节长度。
///
/// 扫描只看 Rust 语法里的代码构造；注释、文档与字符串字面量中的关键字不应触发边界失败。
pub(crate) fn sanitize(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = vec![b' '; bytes.len()];
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 2;
                let mut depth = 1;
                while i < bytes.len() && depth > 0 {
                    if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                        depth += 1;
                        i += 2;
                    } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                        depth -= 1;
                        i += 2;
                    } else {
                        if bytes[i] == b'\n' {
                            out[i] = b'\n';
                        }
                        i += 1;
                    }
                }
            }
            b'"' => {
                i += 1;
                while i < bytes.len() {
                    match bytes[i] {
                        b'\\' => {
                            if bytes.get(i + 1) == Some(&b'\r') && bytes.get(i + 2) == Some(&b'\n')
                            {
                                out[i + 2] = b'\n';
                                i += 3;
                            } else if bytes.get(i + 1) == Some(&b'\n') {
                                out[i + 1] = b'\n';
                                i += 2;
                            } else {
                                i = (i + 2).min(bytes.len());
                            }
                        }
                        b'"' => {
                            i += 1;
                            break;
                        }
                        b'\n' => {
                            out[i] = b'\n';
                            i += 1;
                        }
                        _ => i += 1,
                    }
                }
            }
            b'\'' => {
                // 只跳过字符字面量；`'a` 这类生命周期保持原样。
                if let Some(end) = char_literal_end(text, i) {
                    i = end;
                } else {
                    out[i] = bytes[i];
                    i += 1;
                }
            }
            b'r' | b'b' | b'c' if raw_string_start(bytes, i).is_some() => {
                let (hashes, quote) = raw_string_start(bytes, i).expect("checked");
                i = quote + 1;
                while i < bytes.len() {
                    if bytes[i] == b'"' && closing_hashes(bytes, i + 1, hashes) {
                        i += 1 + hashes;
                        break;
                    }
                    if bytes[i] == b'\n' {
                        out[i] = b'\n';
                    }
                    i += 1;
                }
            }
            byte => {
                out[i] = byte;
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| String::new())
}

pub(crate) fn raw_string_start(bytes: &[u8], start: usize) -> Option<(usize, usize)> {
    if start > 0 && is_ident_byte(bytes[start - 1]) {
        return None;
    }
    let mut i = start;
    if matches!(bytes.get(i), Some(b'b' | b'c')) {
        if bytes.get(i + 1) != Some(&b'r') {
            return None;
        }
        i += 2;
    } else if bytes.get(i) == Some(&b'r') {
        i += 1;
    } else {
        return None;
    }
    let mut hashes = 0;
    while bytes.get(i) == Some(&b'#') {
        hashes += 1;
        i += 1;
    }
    if bytes.get(i) == Some(&b'"') {
        Some((hashes, i))
    } else {
        None
    }
}

fn closing_hashes(bytes: &[u8], start: usize, hashes: usize) -> bool {
    bytes
        .get(start..start + hashes)
        .is_some_and(|slice| slice.iter().all(|byte| *byte == b'#'))
}

fn char_literal_end(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let rest = text.get(start + 1..)?;
    if bytes.get(start + 1) == Some(&b'\\') {
        let mut i = start + 2;
        let ch = text.get(i..)?.chars().next()?;
        i += ch.len_utf8();
        while i < bytes.len()
            && bytes[i] != b'\''
            && bytes[i] != b'\n'
            && bytes[i] != b'\r'
            && i < start + 14
        {
            i += 1;
        }
        return (bytes.get(i) == Some(&b'\'')).then_some(i + 1);
    }
    let ch = rest.chars().next()?;
    if matches!(ch, '\'' | '\n' | '\r') {
        return None;
    }
    let close = start + 1 + ch.len_utf8();
    (bytes.get(close) == Some(&b'\'')).then_some(close + 1)
}

fn unsafe_sites(clean: &str) -> Vec<Site> {
    let bytes = clean.as_bytes();
    let mut sites = Vec::new();
    let mut cursor = 0;
    while let Some(offset) = clean[cursor..].find("unsafe") {
        let start = cursor + offset;
        let end = start + "unsafe".len();
        cursor = end;
        if start > 0 && is_ident_byte(bytes[start - 1]) {
            continue;
        }
        let mut i = end;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let kind = match bytes.get(i) {
            Some(b'{') => Some("unsafe 块"),
            _ => {
                let rest = &clean[i..];
                ["fn", "impl", "trait", "extern"]
                    .into_iter()
                    .find(|keyword| {
                        rest.starts_with(keyword)
                            && rest[keyword.len()..]
                                .chars()
                                .next()
                                .is_none_or(|next| !is_ident_char(next))
                    })
                    .map(|keyword| match keyword {
                        "fn" => "unsafe fn",
                        "impl" => "unsafe impl",
                        "trait" => "unsafe trait",
                        _ => "unsafe extern",
                    })
            }
        };
        if let Some(kind) = kind {
            sites.push(Site {
                line: clean[..start].bytes().filter(|byte| *byte == b'\n').count() + 1,
                kind,
            });
        }
    }
    sites
}

pub(crate) fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn is_ident_char(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '_'
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::metadata::Package;

    struct TempWorkspace {
        root: PathBuf,
    }

    impl TempWorkspace {
        fn new(label: &str) -> Self {
            static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
            let root = std::env::temp_dir().join(format!(
                "zenui-xtask-unsafe-{label}-{}-{}",
                std::process::id(),
                NEXT_ID.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&root).expect("create temp workspace");
            Self { root }
        }

        fn add_crate(&self, name: &str, lib_source: &str) -> Package {
            let dir = self.root.join("crates").join(name);
            let src = dir.join("src");
            fs::create_dir_all(&src).expect("create temp crate src");
            fs::write(src.join("lib.rs"), lib_source).expect("write temp lib.rs");
            Package {
                name: name.to_owned(),
                dir,
                targets: Vec::new(),
                features: BTreeMap::new(),
                dependencies: Vec::new(),
            }
        }

        fn workspace(&self, packages: Vec<Package>) -> Workspace {
            Workspace {
                root: self.root.clone(),
                target_directory: self.root.join("target"),
                packages,
            }
        }
    }

    impl Drop for TempWorkspace {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn dx12_documented_unsafe_and_forbid_gpu_pass() {
        let temp = TempWorkspace::new("dx12-ok");
        let gpu = temp.add_crate("zenui-gpu", "#![forbid(unsafe_code)]\npub fn ok() {}\n");
        let dx12 = temp.add_crate(
            "zenui-dx12",
            "/// # Safety\n/// 调用方保证指针有效。\npub unsafe fn submit() {\n    // SAFETY: 示例安全说明。\n    unsafe {}\n}\n",
        );
        let report = check(&temp.workspace(vec![gpu, dx12])).expect("valid unsafe boundary");
        assert_eq!(report.audited_crates, vec!["zenui-dx12"]);
        assert_eq!(report.platform_blocks, 1);
        assert_eq!(report.platform_production_blocks, 1);
        assert_eq!(report.platform_documented_blocks, 1);
        assert_eq!(report.platform_items, 1);
    }

    #[test]
    fn dx12_undocumented_unsafe_fails_audit() {
        let temp = TempWorkspace::new("dx12-undoc");
        let dx12 = temp.add_crate("zenui-dx12", "pub unsafe fn submit() {\n    unsafe {}\n}\n");
        let violations = check(&temp.workspace(vec![dx12]))
            .err()
            .expect("undocumented dx12 unsafe must fail");
        assert!(
            violations
                .iter()
                .any(|message| message.contains("unsafe fn 缺少安全注释")),
            "{violations:?}"
        );
        assert!(
            violations
                .iter()
                .any(|message| message.contains("没有任何安全注释")),
            "{violations:?}"
        );
        assert!(
            violations
                .iter()
                .any(|message| message.contains("unsafe 块缺少说明")),
            "{violations:?}"
        );
    }

    #[test]
    fn gpu_crate_must_forbid_unsafe_code_and_reject_unsafe_blocks() {
        let temp = TempWorkspace::new("gpu-forbid");
        let gpu = temp.add_crate("zenui-gpu", "pub fn bad() { unsafe {} }\n");
        let violations = check(&temp.workspace(vec![gpu]))
            .err()
            .expect("zenui-gpu unsafe must fail");
        assert!(
            violations
                .iter()
                .any(|message| message.contains("缺少 #![forbid(unsafe_code)]")),
            "{violations:?}"
        );
        assert!(
            violations.iter().any(|message| message.contains(
                "只有 zenui-windows / zenui-dx12 / zenui-metal / zenui-vulkan 可以包含平台 unsafe"
            )),
            "{violations:?}"
        );
    }

    #[test]
    fn metal_and_vulkan_share_identical_platform_unsafe_audit() {
        let temp = TempWorkspace::new("metal-vulkan");
        let metal = temp.add_crate(
            "zenui-metal",
            "// SAFETY: 合法 Metal 指针。\npub fn ok() { unsafe {} }\n",
        );
        let vulkan = temp.add_crate("zenui-vulkan", "pub fn bad() { unsafe {} }\n");
        let violations = check(&temp.workspace(vec![metal, vulkan]))
            .err()
            .expect("undocumented vulkan unsafe must fail");
        assert!(
            violations
                .iter()
                .any(|m| m.contains("zenui-vulkan") && m.contains("unsafe 块缺少说明")),
            "{violations:?}"
        );
        assert!(
            !violations.iter().any(|m| m.contains("zenui-metal")),
            "documented zenui-metal should pass: {violations:?}"
        );
    }

    #[test]
    fn sanitize_handles_multiline_strings_continuations_raw_c_strings_and_utf8_chars() {
        let source = concat!(
            "#![forbid(unsafe_code)]\n",
            "pub const MULTI: &str = \"line1\n",
            "unsafe {}\"; pub fn leak_a() { unsafe {} }\n",
            "pub const CONT: &str = \"a\\\n",
            "b\";\n",
            "pub fn leak_b() { unsafe {} }\n",
            "pub const RAW_C: &core::ffi::CStr = cr#\"ok \"\"#; pub fn leak_c() { unsafe {} }\n",
            "pub const RAW_C_DOC: &core::ffi::CStr = cr#\"a \" unsafe {} \" b\"#;\n",
            "pub const PAIR: (char, char) = ('中','\"'); pub fn leak_d() { unsafe {} }\n",
        );
        let clean = sanitize(source);
        let sites = unsafe_sites(&clean);
        let lines: Vec<usize> = sites.iter().map(|site| site.line).collect();
        assert_eq!(lines, vec![3, 6, 7, 9], "clean:\n{clean}");
    }
}
