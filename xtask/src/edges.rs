//! 依赖边检查。
//!
//! 规则表与 `ARCHITECTURE.md` 的 crate DAG 一一对应；正常与 build 依赖必须
//! 逐条命中允许表，例外只写在代码里的显式清单，不静默跳过。

use crate::files;
use crate::metadata::{DepKind, Package, Workspace};
use crate::unsafe_scan;

/// 每个成员允许的正常（含 build）workspace 依赖。
///
/// `zenui-conformance → zenui-windows`、`zenui-render → zenui-dx12` 与
/// `zenui-windows → zenui-dx12` 必须在清单里按 `cfg(windows)` 限定，确保
/// 非 Windows 平台构建不受影响；`zenui-gpu` 与 `zenui-dx12` 按 ADR-0095 预登记。
const ALLOWED: &[(&str, &[&str])] = &[
    (
        "zenui",
        &[
            "zenui-core",
            "zenui-style",
            "zenui-presentation",
            "zenui-view",
            "zenui-runtime",
            "zenui-macro",
            "zenui-ui",
            "zenui-shadcn",
        ],
    ),
    (
        "zenui-shadcn",
        &[
            "zenui-macro",
            "zenui-runtime",
            "zenui-style",
            "zenui-ui",
            "zenui-view",
        ],
    ),
    (
        "zenui-ui",
        &[
            "zenui-behavior",
            "zenui-core",
            "zenui-style",
            "zenui-presentation",
            "zenui-view",
            "zenui-runtime",
            "zenui-macro",
        ],
    ),
    (
        "zenui-behavior",
        &[
            "zenui-core",
            "zenui-style",
            "zenui-presentation",
            "zenui-view",
            "zenui-runtime",
        ],
    ),
    ("zenui-core", &[]),
    ("zenui-css", &[]),
    ("zenui-style", &["zenui-css"]),
    ("zenui-tailwind", &["zenui-css", "zenui-style"]),
    (
        "zenui-macro",
        &["zenui-style", "zenui-css", "zenui-tailwind"],
    ),
    ("zenui-presentation", &["zenui-style"]),
    (
        "zenui-view",
        &["zenui-core", "zenui-style", "zenui-presentation"],
    ),
    (
        "zenui-runtime",
        &[
            "zenui-core",
            "zenui-style",
            "zenui-tailwind",
            "zenui-presentation",
            "zenui-view",
        ],
    ),
    ("zenui-gpu", &[]),
    ("zenui-dx12", &["zenui-gpu"]),
    (
        "zenui-render",
        &[
            "zenui-gpu",
            "zenui-dx12",
            "zenui-presentation",
            "zenui-style",
        ],
    ),
    ("zenui-host", &["zenui-runtime"]),
    (
        "zenui-windows",
        &[
            "zenui-gpu",
            "zenui-dx12",
            "zenui-runtime",
            "zenui-render",
            "zenui-host",
            "zenui-presentation",
            "zenui-style",
        ],
    ),
    ("zenui-app", &["zenui-core"]),
    ("zenui-conformance", &["zenui", "zenui-windows"]),
    ("zenui-demo", &["zenui-macro", "zenui-runtime"]),
    ("zenui-gallery", &["zenui", "zenui-render", "zenui-windows"]),
    (
        "zenui-perf",
        &["zenui-macro", "zenui-render", "zenui-runtime", "zenui-ui"],
    ),
    ("zenui-test", &["zenui", "zenui-render", "zenui-host"]),
    (
        "zenui-platform-tests",
        &["zenui", "zenui-demo", "zenui-windows"],
    ),
    (
        "zenui-test-support",
        &[
            "zenui-core",
            "zenui-macro",
            "zenui-presentation",
            "zenui-runtime",
        ],
    ),
    ("xtask", &[]),
];

/// 独立 DX12 后端 `zenui-dx12` 允许启用的最小 `windows` crate 特性白名单（ADR-0095）。
///
/// 禁止复用根 `[workspace.dependencies].windows` 中的 UI/UIA/IME/OLE/DirectWrite/Shell 特性，
/// 确保图形后端与宿主窗口逻辑彻底解耦。
const DX12_ALLOWED_WINDOWS_FEATURES: &[&str] = &[
    "std",
    "Win32_Devices_Display",
    "Win32_Foundation",
    "Win32_Graphics_Direct3D",
    "Win32_Graphics_Direct3D12",
    "Win32_Graphics_DirectComposition",
    "Win32_Graphics_Dwm",
    "Win32_Graphics_Dxgi",
    "Win32_Graphics_Dxgi_Common",
    "Win32_Security",
    "Win32_System_Com",
    "Win32_System_LibraryLoader",
    "Win32_System_Memory",
    "Win32_System_Threading",
];

fn allowed_dependencies(crate_name: &str) -> Option<&'static [&'static str]> {
    ALLOWED
        .iter()
        .find(|(member, _)| *member == crate_name)
        .map(|(_, allowed)| *allowed)
}

pub struct EdgeReport {
    pub normal_edges: usize,
    pub dev_edges: usize,
    pub notes: Vec<String>,
}

pub fn check(workspace: &Workspace) -> Result<EdgeReport, Vec<String>> {
    let mut violations = Vec::new();
    let mut normal_edges = 0;
    let mut dev_edges = 0;
    let mut notes = Vec::new();

    for package in &workspace.packages {
        let Some(allowed) = allowed_dependencies(&package.name) else {
            violations.push(format!(
                "成员 `{}` 不在依赖规则表里；新增 crate 需要同时更新 ARCHITECTURE.md 与 xtask 规则",
                package.name
            ));
            continue;
        };
        for dependency in &package.dependencies {
            if dependency.workspace {
                match dependency.kind {
                    DepKind::Normal | DepKind::Build => {
                        normal_edges += 1;
                        if !allowed.iter().any(|name| *name == dependency.name) {
                            violations.push(format!(
                                "禁止的依赖边：{} → {}（{}）",
                                package.name,
                                dependency.name,
                                dependency.kind.label()
                            ));
                        }
                        if package.name == "zenui-conformance"
                            && dependency.name == "zenui-windows"
                            && !is_windows_target_cfg(dependency.target.as_deref())
                        {
                            violations.push(
                                "依赖边：zenui-conformance → zenui-windows 必须用 cfg(windows) 限定"
                                    .to_owned(),
                            );
                        }
                    }
                    DepKind::Dev => dev_edges += 1,
                }
            }
            check_special_rules(package, dependency, &mut violations);
        }
        check_package_feature_rules(package, &mut violations);
    }

    // test-support 的生产 feature 由它自己启用；缺了它 oracle 读不到运行时钩子。
    if let Some(test_support) = workspace.package("zenui-test-support")
        && let Some(runtime) = test_support
            .dependencies
            .iter()
            .find(|dependency| dependency.name == "zenui-runtime")
        && !runtime
            .features
            .iter()
            .any(|feature| feature == "test-support")
    {
        violations.push(
            "依赖边：zenui-test-support 必须启用 zenui-runtime 的 `test-support` feature"
                .to_owned(),
        );
    }

    // render 的开发测试需要 facade 与 demo；这是允许的 dev 边，但显式报告。
    if let Some(render) = workspace.package("zenui-render") {
        let dev_facade = render.dependencies.iter().any(|dependency| {
            dependency.kind == DepKind::Dev && dependency.workspace && dependency.name == "zenui"
        });
        let dev_demo = render.dependencies.iter().any(|dependency| {
            dependency.kind == DepKind::Dev
                && dependency.workspace
                && dependency.name == "zenui-demo"
        });
        if dev_facade && dev_demo {
            notes.push(
                "dev 例外：zenui-render → zenui / zenui-demo（测试场景构建，未进入生产依赖）"
                    .to_owned(),
            );
        }
    }

    check_platform_neutral_sources(workspace, &mut violations);

    // facade 与 runtime 互为 dev 依赖只允许在无法避免时存在；出现时明确提示。
    for (owner, target) in [("zenui", "zenui-runtime"), ("zenui-runtime", "zenui")] {
        if let Some(package) = workspace.package(owner)
            && package
                .dependencies
                .iter()
                .any(|dependency| dependency.kind == DepKind::Dev && dependency.name == target)
        {
            notes.push(format!(
                "注意：{owner} 在 dev 依赖上指向 {target}；facade↔runtime 的 dev 环只允许在无法避免时保留"
            ));
        }
    }

    if violations.is_empty() {
        Ok(EdgeReport {
            normal_edges,
            dev_edges,
            notes,
        })
    } else {
        Err(violations)
    }
}

/// 平台中立契约 crate 的源码面：即使没有声明 Win32 或具体 GPU 后端 crate 依赖，
/// 手写的 `extern` FFI 声明或平台/后端 crate 路径也会破坏 `zenui-host` 与 `zenui-gpu` 的中立性。
///
/// 路径前缀在去除注释与字符串字面量后按标识符边界扫描，避免注释与文档字符串误报；
/// `extern` FFI 声明跳过注释与字符串字面量扫描，捕获 `extern "system"`/`extern "C"`/
/// `extern fn`/`extern { ... }` 同时放行 `extern crate`。
fn check_platform_neutral_sources(workspace: &Workspace, violations: &mut Vec<String>) {
    const WIN32_PATH_TOKENS: [&str; 5] = [
        "windows::",
        "windows_core::",
        "windows_sys::",
        "winapi::",
        "winapi_util::",
    ];
    const GPU_BACKEND_PATH_TOKENS: [&str; 18] = [
        "wgpu::",
        "wgpu_core::",
        "wgpu_hal::",
        "wgpu_types::",
        "wgpu_naga_bridge::",
        "naga::",
        "naga_types::",
        "vello::",
        "vello_gpu::",
        "vello_gpu_shaders::",
        "vello_cpu::",
        "vello_common::",
        "ash::",
        "metal::",
        "objc2_metal::",
        "d3d12::",
        "glow::",
        "vulkano::",
    ];
    for (crate_name, role, check_gpu_backends) in [
        ("zenui-host", "宿主契约", false),
        ("zenui-gpu", "GPU 后端契约", true),
    ] {
        let Some(package) = workspace.package(crate_name) else {
            continue;
        };
        let paths = match files::rust_files(&package.dir) {
            Ok(paths) => paths,
            Err(error) => {
                violations.push(error);
                continue;
            }
        };
        for path in paths {
            let text = match files::read(&path) {
                Ok(text) => text,
                Err(error) => {
                    violations.push(error);
                    continue;
                }
            };
            let clean = unsafe_scan::sanitize(&text);
            for (index, line) in clean.lines().enumerate() {
                if has_ident_path_token(line, &WIN32_PATH_TOKENS) {
                    violations.push(format!(
                        "{role}：{}:{} 出现 Win32 调用面；{crate_name} 只放平台中立契约",
                        workspace.display(&path),
                        index + 1
                    ));
                }
                if check_gpu_backends && has_ident_path_token(line, &GPU_BACKEND_PATH_TOKENS) {
                    violations.push(format!(
                        "{role}：{}:{} 出现具体 GPU 后端路径；{crate_name} 必须保持后端中立",
                        workspace.display(&path),
                        index + 1
                    ));
                }
            }
            for line_number in find_extern_ffi_lines(&text) {
                violations.push(format!(
                    "{role}：{}:{} 出现外部 FFI 声明；{crate_name} 只放平台中立契约",
                    workspace.display(&path),
                    line_number
                ));
            }
        }
    }
}

fn has_ident_path_token(line: &str, tokens: &[&str]) -> bool {
    let bytes = line.as_bytes();
    tokens.iter().any(|token| {
        let mut cursor = 0;
        while let Some(offset) = line[cursor..].find(token) {
            let start = cursor + offset;
            if start == 0 || !is_ident_byte(bytes[start - 1]) {
                return true;
            }
            cursor = start + token.len();
        }
        false
    })
}

fn find_extern_ffi_lines(text: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut i = 0;
    let mut line = 1usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                line += 1;
                i += 1;
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 2;
                let mut depth = 1usize;
                while i < bytes.len() && depth > 0 {
                    if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                        depth += 1;
                        i += 2;
                    } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                        depth -= 1;
                        i += 2;
                    } else {
                        if bytes[i] == b'\n' {
                            line += 1;
                        }
                        i += 1;
                    }
                }
            }
            b'"' => {
                let (next, added_lines) = skip_quoted_string(bytes, i);
                i = next;
                line += added_lines;
            }
            b'r' | b'b' | b'c' if raw_string_start(bytes, i).is_some() => {
                let (next, added_lines) = skip_raw_string(bytes, i);
                i = next;
                line += added_lines;
            }
            b'\'' => {
                if let Some(end) = char_literal_end(bytes, i) {
                    i = end;
                } else {
                    i += 1;
                }
            }
            _ if bytes[i..].starts_with(b"extern")
                && (i == 0
                    || (!is_ident_byte(bytes[i - 1])
                        && bytes[i - 1] != b'#'
                        && bytes[i - 1] != b'\''))
                && bytes.get(i + 6).is_none_or(|next| !is_ident_byte(*next)) =>
            {
                let extern_line = line;
                let look = skip_ws_and_comments(bytes, i + 6);
                let is_ffi = match bytes.get(look) {
                    Some(b'"' | b'{') => true,
                    Some(b'f') => {
                        bytes[look..].starts_with(b"fn")
                            && bytes.get(look + 2).is_none_or(|next| !is_ident_byte(*next))
                    }
                    _ => false,
                };
                if is_ffi {
                    lines.push(extern_line);
                }
                i += 6;
            }
            _ => i += 1,
        }
    }
    lines
}

fn skip_ws_and_comments(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
        } else if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            let mut depth = 1usize;
            while i < bytes.len() && depth > 0 {
                if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
        } else {
            break;
        }
    }
    i
}

fn skip_quoted_string(bytes: &[u8], start: usize) -> (usize, usize) {
    let mut i = start + 1;
    let mut lines = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                if bytes.get(i + 1) == Some(&b'\n') {
                    lines += 1;
                }
                i = (i + 2).min(bytes.len());
            }
            b'"' => return (i + 1, lines),
            b'\n' => {
                lines += 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    (bytes.len(), lines)
}

fn skip_raw_string(bytes: &[u8], start: usize) -> (usize, usize) {
    let Some((hashes, quote)) = raw_string_start(bytes, start) else {
        return (start + 1, 0);
    };
    let mut i = quote + 1;
    let mut lines = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'"'
            && bytes
                .get(i + 1..i + 1 + hashes)
                .is_some_and(|slice| slice.iter().all(|byte| *byte == b'#'))
        {
            return (i + 1 + hashes, lines);
        }
        if bytes[i] == b'\n' {
            lines += 1;
        }
        i += 1;
    }
    (bytes.len(), lines)
}

fn raw_string_start(bytes: &[u8], start: usize) -> Option<(usize, usize)> {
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
    let mut hashes = 0usize;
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

fn char_literal_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 1;
    if bytes.get(i) == Some(&b'\\') {
        i += 2;
        while i < bytes.len() && bytes[i] != b'\'' && i < start + 12 {
            i += 1;
        }
    } else {
        i += 1;
        if i >= bytes.len() || bytes[i] != b'\'' {
            return None;
        }
    }
    if bytes.get(i) == Some(&b'\'') {
        Some(i + 1)
    } else {
        None
    }
}

fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn is_win32_crate(name: &str) -> bool {
    name == "windows"
        || name.starts_with("windows-")
        || name == "winapi"
        || name.starts_with("winapi-")
}

fn is_concrete_gpu_backend_crate(name: &str) -> bool {
    name == "wgpu"
        || name.starts_with("wgpu-")
        || name.starts_with("wgpu_")
        || name == "naga"
        || name.starts_with("naga-")
        || name.starts_with("naga_")
        || name == "vello"
        || name.starts_with("vello_")
        || name.starts_with("vello-")
        || name == "ash"
        || name.starts_with("ash-")
        || name == "metal"
        || name == "objc2-metal"
        || name == "d3d12"
        || name == "glow"
        || name == "vulkano"
        || name.starts_with("vulkano-")
}

/// 判定 Cargo 目标条件是否将依赖严格限定在 Windows 平台。
///
/// 在保留字符串字面量内容与引号边界的前提下解析 `cfg(...)`：接受 `windows`、
/// `target_os = "windows"` 及顶层包含前述项的 `all(...)`（支持嵌套 `all(...)`），
/// 拒绝 `not(...)`、`any(...)`、畸形括号及字符串内伪造的逗号/括号。
fn is_windows_target_cfg(target: Option<&str>) -> bool {
    let Some(target) = target else {
        return false;
    };
    let Some(inner) = strip_cfg_call(target, "cfg") else {
        return false;
    };
    cfg_expr_implies_windows(inner)
}

fn strip_cfg_call<'a>(input: &'a str, name: &str) -> Option<&'a str> {
    let trimmed = input.trim();
    let rest = trimmed.strip_prefix(name)?;
    if rest
        .chars()
        .next()
        .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        return None;
    }
    let rest = rest.trim_start();
    let inner = rest.strip_prefix('(')?.strip_suffix(')')?;
    // 确认开括号只与最后一个字符处的闭括号配对，拒绝 `cfg(a) || cfg(b)` 这类拼接输入。
    split_top_level_csv(inner)?;
    Some(inner)
}

fn cfg_expr_implies_windows(expr: &str) -> bool {
    let trimmed = expr.trim();
    if trimmed == "windows" {
        return true;
    }
    if is_target_os_windows(trimmed) {
        return true;
    }
    if let Some(inner) = strip_cfg_call(trimmed, "all") {
        return split_top_level_csv(inner)
            .is_some_and(|parts| parts.into_iter().any(cfg_expr_implies_windows));
    }
    false
}

fn is_target_os_windows(expr: &str) -> bool {
    let Some((key, value)) = expr.split_once('=') else {
        return false;
    };
    key.trim() == "target_os" && value.trim() == "\"windows\""
}

fn split_top_level_csv(input: &str) -> Option<Vec<&str>> {
    let bytes = input.as_bytes();
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                i += 1;
                let mut closed = false;
                while i < bytes.len() {
                    match bytes[i] {
                        b'\\' => {
                            if i + 1 >= bytes.len() {
                                return None;
                            }
                            i += 2;
                        }
                        b'"' => {
                            i += 1;
                            closed = true;
                            break;
                        }
                        _ => i += 1,
                    }
                }
                if !closed {
                    return None;
                }
            }
            b'r' | b'b' | b'c' if raw_string_start(bytes, i).is_some() => {
                let (hashes, quote) = raw_string_start(bytes, i)?;
                i = quote + 1;
                let mut closed = false;
                while i < bytes.len() {
                    if bytes[i] == b'"'
                        && bytes
                            .get(i + 1..i + 1 + hashes)
                            .is_some_and(|slice| slice.iter().all(|byte| *byte == b'#'))
                    {
                        i += 1 + hashes;
                        closed = true;
                        break;
                    }
                    i += 1;
                }
                if !closed {
                    return None;
                }
            }
            b'(' => {
                depth += 1;
                i += 1;
            }
            b')' => {
                depth = depth.checked_sub(1)?;
                i += 1;
            }
            b',' if depth == 0 => {
                parts.push(&input[start..i]);
                start = i + 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    if depth != 0 {
        return None;
    }
    parts.push(&input[start..]);
    Some(parts)
}

/// 校验 `[features]` 转发激活的依赖特性，防止绕过 `dependencies.*.features` 白名单。
fn check_package_feature_rules(package: &Package, violations: &mut Vec<String>) {
    if package.name != "zenui-dx12" {
        return;
    }
    let mut windows_keys: Vec<&str> = package
        .dependencies
        .iter()
        .filter(|dep| !dep.workspace && dep.name == "windows")
        .map(|dep| dep.rename.as_deref().unwrap_or(dep.name.as_str()))
        .collect();
    if !windows_keys.contains(&"windows") {
        windows_keys.push("windows");
    }
    for (feature_name, activations) in &package.features {
        for activation in activations {
            let Some((raw_target, dep_feature)) = activation.split_once('/') else {
                continue;
            };
            let target_key = raw_target.strip_suffix('?').unwrap_or(raw_target);
            if windows_keys.contains(&target_key)
                && !DX12_ALLOWED_WINDOWS_FEATURES.contains(&dep_feature)
            {
                violations.push(format!(
                    "DX12 后端边界：zenui-dx12 的 [features].{feature_name} 通过 `{activation}` 激活了白名单外的 windows feature `{dep_feature}`"
                ));
            }
        }
    }
}

fn check_special_rules(
    package: &Package,
    dependency: &crate::metadata::Dependency,
    violations: &mut Vec<String>,
) {
    if dependency.name == "zenui-test-support" && dependency.kind != DepKind::Dev {
        violations.push(format!(
            "依赖边：{} 以{}依赖 zenui-test-support；它只能是 dev 依赖",
            package.name,
            dependency.kind.label()
        ));
    }
    if package.name == "zenui-windows" && dependency.name == "zenui" {
        violations.push(format!(
            "依赖边：zenui-windows 不得依赖 facade `zenui`（{}，含 dev）",
            dependency.kind.label()
        ));
    }
    if package.name == "zenui"
        && matches!(
            dependency.name.as_str(),
            "zenui-gpu" | "zenui-dx12" | "zenui-render" | "zenui-host" | "zenui-windows"
        )
    {
        violations.push(format!(
            "依赖边：facade `zenui` 不得依赖 {}（{}）",
            dependency.name,
            dependency.kind.label()
        ));
    }
    if dependency.name == "zenui-dx12" && !is_windows_target_cfg(dependency.target.as_deref()) {
        violations.push(format!(
            "依赖边：{} → zenui-dx12（{}）必须用 cfg(windows) 限定",
            package.name,
            dependency.kind.label()
        ));
    }
    if package.name == "zenui-gpu" {
        if dependency.workspace {
            violations.push(format!(
                "GPU 后端契约：zenui-gpu 必须保持零 workspace 依赖，发现 {}（{}）",
                dependency.name,
                dependency.kind.label()
            ));
        } else if is_win32_crate(&dependency.name)
            || is_concrete_gpu_backend_crate(&dependency.name)
        {
            violations.push(format!(
                "GPU 后端契约：zenui-gpu 不得依赖平台或具体后端 crate `{}`（{}）",
                dependency.name,
                dependency.kind.label()
            ));
        }
    }
    if package.name == "zenui-dx12" {
        if dependency.workspace && dependency.name != "zenui-gpu" {
            violations.push(format!(
                "DX12 后端边界：zenui-dx12 只允许依赖 workspace crate `zenui-gpu`，发现 {}（{}）",
                dependency.name,
                dependency.kind.label()
            ));
        }
        if !dependency.workspace {
            if is_concrete_gpu_backend_crate(&dependency.name)
                || dependency.name == "winapi"
                || dependency.name.starts_with("winapi-")
                || dependency.name == "windows-sys"
                || dependency.name.starts_with("windows-sys-")
            {
                violations.push(format!(
                    "DX12 后端边界：zenui-dx12 不得依赖 `{}`（{}）",
                    dependency.name,
                    dependency.kind.label()
                ));
            }
            if (dependency.name == "windows" || dependency.name.starts_with("windows-"))
                && dependency.name != "windows-sys"
                && !dependency.name.starts_with("windows-sys-")
                && !is_windows_target_cfg(dependency.target.as_deref())
            {
                violations.push(format!(
                    "DX12 后端边界：zenui-dx12 → `{}`（{}）必须用 cfg(windows) 限定",
                    dependency.name,
                    dependency.kind.label()
                ));
            }
            if dependency.name == "windows" {
                for feature in &dependency.features {
                    if !DX12_ALLOWED_WINDOWS_FEATURES.contains(&feature.as_str()) {
                        violations.push(format!(
                            "DX12 后端边界：zenui-dx12 的 windows feature `{feature}` 不在最小白名单中（禁止复用根 workspace UI/UIA/IME/OLE/DirectWrite 特性）"
                        ));
                    }
                }
            }
        }
    }
    if package.name == "zenui-presentation"
        && dependency.workspace
        && dependency.name != "zenui-style"
    {
        violations.push(format!(
            "数据契约：zenui-presentation 只允许 zenui-style，发现 {}（{}）",
            dependency.name,
            dependency.kind.label()
        ));
    }
    if package.name == "zenui-presentation" && !dependency.workspace {
        violations.push(format!(
            "数据契约：zenui-presentation 不得引入外部依赖 `{}`",
            dependency.name
        ));
    }
    if package.name == "zenui-host" && is_win32_crate(&dependency.name) {
        violations.push(format!(
            "宿主契约：zenui-host 不得依赖 Win32 crate `{}`",
            dependency.name
        ));
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::metadata::Dependency;

    fn pkg(name: &str, dependencies: Vec<Dependency>) -> Package {
        Package {
            name: name.to_owned(),
            dir: PathBuf::from(format!("nonexistent/{name}")),
            targets: Vec::new(),
            features: BTreeMap::new(),
            dependencies,
        }
    }

    fn pkg_with_features(
        name: &str,
        dependencies: Vec<Dependency>,
        features: &[(&str, &[&str])],
    ) -> Package {
        Package {
            name: name.to_owned(),
            dir: PathBuf::from(format!("nonexistent/{name}")),
            targets: Vec::new(),
            features: features
                .iter()
                .map(|(k, vals)| {
                    (
                        (*k).to_owned(),
                        vals.iter().map(|val| (*val).to_owned()).collect(),
                    )
                })
                .collect(),
            dependencies,
        }
    }

    fn ws_dep(name: &str, kind: DepKind, target: Option<&str>) -> Dependency {
        Dependency {
            name: name.to_owned(),
            rename: None,
            kind,
            target: target.map(str::to_owned),
            workspace: true,
            features: Vec::new(),
        }
    }

    fn ext_dep(name: &str, kind: DepKind, target: Option<&str>, features: &[&str]) -> Dependency {
        Dependency {
            name: name.to_owned(),
            rename: None,
            kind,
            target: target.map(str::to_owned),
            workspace: false,
            features: features
                .iter()
                .map(|feature| (*feature).to_owned())
                .collect(),
        }
    }

    fn renamed_ext_dep(
        name: &str,
        rename: &str,
        kind: DepKind,
        target: Option<&str>,
        features: &[&str],
    ) -> Dependency {
        Dependency {
            name: name.to_owned(),
            rename: Some(rename.to_owned()),
            kind,
            target: target.map(str::to_owned),
            workspace: false,
            features: features
                .iter()
                .map(|feature| (*feature).to_owned())
                .collect(),
        }
    }

    fn workspace_with(packages: Vec<Package>) -> Workspace {
        Workspace {
            root: PathBuf::from("nonexistent"),
            target_directory: PathBuf::from("nonexistent/target"),
            packages,
        }
    }

    #[test]
    fn allowed_table_is_strictly_acyclic() {
        let graph: HashMap<&str, &[&str]> = ALLOWED.iter().copied().collect();
        let mut state: HashMap<&str, u8> = HashMap::new();

        fn dfs<'a>(
            node: &'a str,
            graph: &HashMap<&'a str, &'a [&'a str]>,
            state: &mut HashMap<&'a str, u8>,
        ) {
            state.insert(node, 1);
            if let Some(deps) = graph.get(node) {
                for dep in *deps {
                    assert!(
                        graph.contains_key(dep),
                        "ALLOWED 中的依赖目标 `{dep}` 未注册"
                    );
                    match state.get(dep).copied().unwrap_or(0) {
                        0 => dfs(dep, graph, state),
                        1 => panic!("ALLOWED 依赖表存在环：{node} → {dep}"),
                        _ => {}
                    }
                }
            }
            state.insert(node, 2);
        }

        for &(member, _) in ALLOWED {
            if state.get(member).copied().unwrap_or(0) == 0 {
                dfs(member, &graph, &mut state);
            }
        }
    }

    #[test]
    fn windows_target_cfg_accepts_strict_windows_predicates_only() {
        assert!(is_windows_target_cfg(Some("cfg(windows)")));
        assert!(is_windows_target_cfg(Some(
            "cfg( target_os = \"windows\" )"
        )));
        assert!(is_windows_target_cfg(Some(
            "cfg(all(windows, target_arch = \"x86_64\"))"
        )));
        assert!(is_windows_target_cfg(Some(
            "cfg(all(not(target_arch = \"wasm32\"), windows))"
        )));
        assert!(is_windows_target_cfg(Some(
            "cfg(all(all(windows, target_pointer_width = \"64\"), not(debug_assertions)))"
        )));
        assert!(!is_windows_target_cfg(None));
        assert!(!is_windows_target_cfg(Some("cfg(not(windows))")));
        assert!(!is_windows_target_cfg(Some("cfg(any(windows, unix))")));
        assert!(!is_windows_target_cfg(Some("cfg(all(not(windows), unix))")));
        assert!(!is_windows_target_cfg(Some(
            "cfg(all(any(windows, unix), target_pointer_width = \"64\"))"
        )));
        assert!(!is_windows_target_cfg(Some("cfg(all(foo), all(windows))")));
        assert!(!is_windows_target_cfg(Some("cfg(all(windows), unix))")));
        // 字符串字面量内部的空格、括号与逗号不得干扰 cfg 解析。
        assert!(!is_windows_target_cfg(Some(
            "cfg(target_os = \" windows\")"
        )));
        assert!(!is_windows_target_cfg(Some(
            "cfg(target_os = \"win \x64ows\")"
        )));
        assert!(!is_windows_target_cfg(Some(
            r#"cfg(all(not(target_os = "a),windows,(")))"#
        )));
        assert!(!is_windows_target_cfg(Some(
            r#"cfg(all(any(not(target_os = ")"), windows, target_os = "(")))"#
        )));
        assert!(!is_windows_target_cfg(Some(
            r##"cfg(all(not(target_os = r#" " ),windows,( " "#)))"##
        )));
        assert!(!is_windows_target_cfg(Some(
            r#"cfg(all(windows, target_os = "unterminated))"#
        )));
    }

    #[test]
    fn symmetric_gpu_and_minimal_dx12_dag_passes() {
        let workspace = workspace_with(vec![
            pkg("zenui-gpu", vec![]),
            pkg_with_features(
                "zenui-dx12",
                vec![
                    ws_dep("zenui-gpu", DepKind::Normal, None),
                    ext_dep("windows-core", DepKind::Normal, Some("cfg(windows)"), &[]),
                    ext_dep(
                        "windows",
                        DepKind::Normal,
                        Some("cfg(windows)"),
                        &[
                            "std",
                            "Win32_Foundation",
                            "Win32_Graphics_Direct3D12",
                            "Win32_Graphics_Dxgi",
                            "Win32_System_Threading",
                        ],
                    ),
                ],
                &[("default", &["windows/Win32_Devices_Display"])],
            ),
            pkg(
                "zenui-render",
                vec![
                    ws_dep("zenui-gpu", DepKind::Normal, None),
                    ws_dep("zenui-dx12", DepKind::Normal, Some("cfg(windows)")),
                    ws_dep("zenui-presentation", DepKind::Normal, None),
                    ws_dep("zenui-style", DepKind::Normal, None),
                ],
            ),
            pkg(
                "zenui-windows",
                vec![
                    ws_dep("zenui-gpu", DepKind::Normal, Some("cfg(windows)")),
                    ws_dep("zenui-dx12", DepKind::Normal, Some("cfg(windows)")),
                    ws_dep("zenui-render", DepKind::Normal, None),
                ],
            ),
        ]);
        let report = check(&workspace).expect("valid acyclic GPU DAG must pass");
        assert_eq!(report.normal_edges, 8);
    }

    #[test]
    fn unconditional_dx12_edges_are_rejected() {
        let workspace = workspace_with(vec![
            pkg(
                "zenui-render",
                vec![ws_dep("zenui-dx12", DepKind::Normal, None)],
            ),
            pkg(
                "zenui-windows",
                vec![ws_dep(
                    "zenui-dx12",
                    DepKind::Normal,
                    Some("cfg(not(windows))"),
                )],
            ),
            pkg(
                "zenui-gallery",
                vec![ws_dep("zenui-dx12", DepKind::Dev, None)],
            ),
        ]);
        let violations = check(&workspace).err().expect("must fail");
        assert!(
            violations
                .iter()
                .any(|message| message.contains("zenui-render → zenui-dx12")),
            "{violations:?}"
        );
        assert!(
            violations
                .iter()
                .any(|message| message.contains("zenui-windows → zenui-dx12")),
            "{violations:?}"
        );
        assert!(
            violations
                .iter()
                .any(|message| message.contains("zenui-gallery → zenui-dx12")),
            "{violations:?}"
        );
    }

    #[test]
    fn dx12_ui_features_feature_forwarding_runtime_deps_and_backend_families_are_rejected() {
        let workspace = workspace_with(vec![pkg_with_features(
            "zenui-dx12",
            vec![
                ws_dep("zenui-runtime", DepKind::Dev, None),
                ext_dep("wgpu-hal", DepKind::Normal, None, &[]),
                ext_dep("naga-types", DepKind::Normal, None, &[]),
                ext_dep("ash", DepKind::Normal, None, &[]),
                ext_dep("winapi-util", DepKind::Normal, Some("cfg(windows)"), &[]),
                ext_dep("windows-sys", DepKind::Normal, Some("cfg(windows)"), &[]),
                renamed_ext_dep(
                    "windows",
                    "win_api",
                    DepKind::Normal,
                    None,
                    &[
                        "Win32_Graphics_Direct3D12",
                        "Win32_UI_Accessibility",
                        "Win32_System_Ole",
                    ],
                ),
            ],
            &[
                ("default", &["win_api/Win32_Graphics_DirectWrite"]),
                ("weak_leak", &["win_api?/Win32_UI_Input_Ime"]),
                ("direct_leak", &["windows/Win32_UI_Shell"]),
            ],
        )]);
        let violations = check(&workspace).err().expect("must fail");
        assert!(
            violations
                .iter()
                .any(|message| message.contains("只允许依赖 workspace crate `zenui-gpu`")),
            "{violations:?}"
        );
        for forbidden in [
            "wgpu-hal",
            "naga-types",
            "ash",
            "winapi-util",
            "windows-sys",
        ] {
            assert!(
                violations
                    .iter()
                    .any(|message| message.contains(&format!("不得依赖 `{forbidden}`"))),
                "missing violation for {forbidden}: {violations:?}"
            );
        }
        assert!(
            violations
                .iter()
                .any(|message| message.contains("必须用 cfg(windows) 限定")),
            "{violations:?}"
        );
        for bad_feat in [
            "Win32_UI_Accessibility",
            "Win32_System_Ole",
            "Win32_Graphics_DirectWrite",
            "Win32_UI_Input_Ime",
            "Win32_UI_Shell",
        ] {
            assert!(
                violations.iter().any(|message| message.contains(bad_feat)),
                "missing feature violation for {bad_feat}: {violations:?}"
            );
        }
    }

    #[test]
    fn gpu_contract_and_facade_and_external_dep_rules_are_enforced() {
        let workspace = workspace_with(vec![
            pkg(
                "zenui-gpu",
                vec![
                    ws_dep("zenui-style", DepKind::Dev, None),
                    ext_dep("windows", DepKind::Normal, Some("cfg(windows)"), &[]),
                    ext_dep("winapi-util", DepKind::Normal, None, &[]),
                    ext_dep("wgpu-core", DepKind::Normal, None, &[]),
                    ext_dep("naga-types", DepKind::Normal, None, &[]),
                    ext_dep("objc2-metal", DepKind::Normal, None, &[]),
                ],
            ),
            pkg(
                "zenui",
                vec![
                    ws_dep("zenui-gpu", DepKind::Dev, None),
                    ws_dep("zenui-dx12", DepKind::Normal, None),
                ],
            ),
            pkg(
                "zenui-presentation",
                vec![ext_dep("serde", DepKind::Normal, None, &[])],
            ),
            pkg(
                "zenui-host",
                vec![ext_dep(
                    "windows",
                    DepKind::Normal,
                    Some("cfg(windows)"),
                    &[],
                )],
            ),
        ]);
        let violations = check(&workspace).err().expect("must fail");
        assert!(
            violations
                .iter()
                .any(|message| message.contains("zenui-gpu 必须保持零 workspace 依赖")),
            "{violations:?}"
        );
        for forbidden in [
            "windows",
            "winapi-util",
            "wgpu-core",
            "naga-types",
            "objc2-metal",
        ] {
            assert!(
                violations.iter().any(|message| message.contains(&format!(
                    "zenui-gpu 不得依赖平台或具体后端 crate `{forbidden}`"
                ))),
                "missing zenui-gpu violation for {forbidden}: {violations:?}"
            );
        }
        assert!(
            violations
                .iter()
                .any(|message| message.contains("facade `zenui` 不得依赖 zenui-gpu")),
            "{violations:?}"
        );
        assert!(
            violations
                .iter()
                .any(|message| message.contains("facade `zenui` 不得依赖 zenui-dx12")),
            "{violations:?}"
        );
        assert!(
            violations
                .iter()
                .any(|message| message.contains("zenui-presentation 不得引入外部依赖 `serde`")),
            "{violations:?}"
        );
        assert!(
            violations
                .iter()
                .any(|message| message.contains("zenui-host 不得依赖 Win32 crate `windows`")),
            "{violations:?}"
        );
    }

    #[test]
    fn gpu_sources_forbid_raw_win32_ffi_and_backend_paths_without_comment_false_positives() {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "zenui-xtask-edges-gpu-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let src_dir = dir.join("src");
        fs::create_dir_all(&src_dir).expect("create temp src");
        fs::write(
            src_dir.join("clean.rs"),
            "#![forbid(unsafe_code)]\n// windows::Win32 wgpu_core::Device extern \"system\"\npub const DOC: &str = \"wgpu::Device extern \\\"C\\\"\";\n",
        )
        .expect("write clean.rs");
        fs::write(
            src_dir.join("bad.rs"),
            "pub fn a() { let _ = wgpu_core::id::DeviceId::from(0); }\nextern \"C\" fn bad_ffi() {}\n",
        )
        .expect("write bad.rs");

        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _guard = Cleanup(dir.clone());

        let workspace = Workspace {
            root: dir.clone(),
            target_directory: dir.join("target"),
            packages: vec![Package {
                name: "zenui-gpu".to_owned(),
                dir,
                targets: Vec::new(),
                features: BTreeMap::new(),
                dependencies: Vec::new(),
            }],
        };
        let violations = check(&workspace).err().expect("must fail");
        assert!(
            !violations
                .iter()
                .any(|message| message.contains("clean.rs")),
            "comments/strings in clean.rs must not trigger violations: {violations:?}"
        );
        assert!(
            violations.iter().any(
                |message| message.contains("bad.rs:1") && message.contains("具体 GPU 后端路径")
            ),
            "{violations:?}"
        );
        assert!(
            violations
                .iter()
                .any(|message| message.contains("bad.rs:2") && message.contains("外部 FFI 声明")),
            "{violations:?}"
        );
    }
}
