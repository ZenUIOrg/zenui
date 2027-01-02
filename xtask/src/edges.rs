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
            "zenui-asset",
            "zenui-core",
            "zenui-icons-lucide",
            "zenui-style",
            "zenui-presentation",
            "zenui-view",
            "zenui-runtime",
            "zenui-macro",
            "zenui-ui",
            "zenui-shadcn",
        ],
    ),
    ("zenui-asset", &[]),
    ("zenui-icons-lucide", &["zenui-asset"]),
    (
        "zenui-icons-lucide-catalog",
        &["zenui-asset", "zenui-icons-lucide"],
    ),
    (
        "zenui-shadcn",
        &[
            "zenui-asset",
            "zenui-icons-lucide",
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
            "zenui-asset",
            "zenui-behavior",
            "zenui-core",
            "zenui-icons-lucide",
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
            "zenui-style",
            "zenui-presentation",
            "zenui-view",
            "zenui-runtime",
        ],
    ),
    ("zenui-core", &[]),
    ("zenui-css-ir", &[]),
    ("zenui-css-value-parse", &["zenui-css-ir"]),
    (
        "zenui-css-parse",
        &["zenui-css-ir", "zenui-css-value-parse"],
    ),
    (
        "zenui-css",
        &["zenui-css-ir", "zenui-css-value-parse", "zenui-css-parse"],
    ),
    (
        "zenui-style",
        &["zenui-css-ir", "zenui-css-value-parse", "zenui-css-parse"],
    ),
    ("zenui-tailwind", &["zenui-css", "zenui-style"]),
    (
        "zenui-macro",
        &["zenui-asset", "zenui-style", "zenui-css", "zenui-tailwind"],
    ),
    ("zenui-presentation", &["zenui-asset", "zenui-style"]),
    (
        "zenui-view",
        &[
            "zenui-asset",
            "zenui-core",
            "zenui-style",
            "zenui-presentation",
        ],
    ),
    (
        "zenui-runtime",
        &[
            "zenui-asset",
            "zenui-core",
            "zenui-style",
            "zenui-tailwind",
            "zenui-presentation",
            "zenui-view",
        ],
    ),
    ("zenui-gpu", &[]),
    ("zenui-dx12", &["zenui-gpu"]),
    ("zenui-metal", &["zenui-gpu"]),
    ("zenui-vulkan", &["zenui-gpu"]),
    (
        "zenui-render",
        &[
            "zenui-asset",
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
    ("zenui-conformance", &["zenui", "zenui-windows"]),
    ("zenui-demo", &["zenui-macro", "zenui-runtime"]),
    (
        "zenui-gallery",
        &[
            "zenui",
            "zenui-icons-lucide-catalog",
            "zenui-render",
            "zenui-windows",
        ],
    ),
    (
        "zenui-perf",
        &[
            "zenui-icons-lucide",
            "zenui-macro",
            "zenui-render",
            "zenui-runtime",
            "zenui-ui",
        ],
    ),
    ("zenui-test", &["zenui", "zenui-render", "zenui-host"]),
    (
        "zenui-platform-tests",
        &["zenui", "zenui-demo", "zenui-windows"],
    ),
    (
        "zenui-sdk-tests",
        &[
            "zenui",
            "zenui-demo",
            "zenui-host",
            "zenui-render",
            "zenui-test",
        ],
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
    ("zenui-cli", &["zenui-css", "zenui-style", "zenui-tailwind"]),
    (
        "xtask",
        &["zenui-asset", "zenui-cli", "zenui-gpu", "zenui-style"],
    ),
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

/// 工作区 crate 显式分层等级（Waves 0–2 过渡表；Wave 3 样式拆分时原子升级至目标表）。
///
/// 每条正常/build 工作区依赖 `A -> B` 必须满足 `rank(B) <= rank(A)`，且当
/// `rank(B) == rank(A)` 时必须显式登记在 [`SAME_RANK_EDGES`] 中；全图同时执行
/// 实时 DFS 无环校验。
const RANKS: &[(&str, u8)] = &[
    // R0：零引擎词汇与被动 IR
    ("zenui-asset", 0),
    ("zenui-core", 0),
    ("zenui-css-ir", 0),
    // R1：解析/编译前端、契约层、零链接图标包与预拆分的 style/css（Wave 3 将 style 升至 R2 并删除 css）
    ("zenui-icons-lucide", 1),
    ("zenui-icons-lucide-catalog", 1),
    ("zenui-css-value-parse", 1),
    ("zenui-css-parse", 1),
    ("zenui-css", 1),
    ("zenui-style", 1),
    ("zenui-tailwind", 1),
    ("zenui-macro", 1),
    ("zenui-presentation", 1),
    ("zenui-view", 1),
    ("zenui-gpu", 1),
    // R2：独立原生 GPU 后端
    ("zenui-dx12", 2),
    ("zenui-metal", 2),
    ("zenui-vulkan", 2),
    // R3：headless 运行时与渲染引擎
    ("zenui-runtime", 3),
    ("zenui-render", 3),
    // R4：行为与无样式 UI 原语
    ("zenui-behavior", 4),
    ("zenui-ui", 4),
    // R5：皮肤层与宿主契约
    ("zenui-shadcn", 5),
    ("zenui-host", 5),
    // R6：公共 facade 与平台宿主
    ("zenui", 6),
    ("zenui-windows", 6),
    // R7：公共测试宿主
    ("zenui-test", 7),
    // R8：工具、示例、性能与验证 crate
    ("zenui-cli", 8),
    ("zenui-conformance", 8),
    ("zenui-demo", 8),
    ("zenui-gallery", 8),
    ("zenui-perf", 8),
    ("zenui-platform-tests", 8),
    ("zenui-sdk-tests", 8),
    ("zenui-test-support", 8),
    ("xtask", 8),
];

/// 同层（`rank(A) == rank(B)`）允许的正常/build 依赖白名单（须严格无环）。
const SAME_RANK_EDGES: &[(&str, &str)] = &[
    // R1 过渡同层边
    ("zenui-icons-lucide-catalog", "zenui-icons-lucide"),
    ("zenui-css-parse", "zenui-css-value-parse"),
    ("zenui-css", "zenui-css-parse"),
    ("zenui-css", "zenui-css-value-parse"),
    ("zenui-style", "zenui-css-parse"),
    ("zenui-style", "zenui-css-value-parse"),
    ("zenui-presentation", "zenui-style"),
    ("zenui-view", "zenui-presentation"),
    ("zenui-view", "zenui-style"),
    ("zenui-tailwind", "zenui-css"),
    ("zenui-tailwind", "zenui-style"),
    ("zenui-macro", "zenui-css"),
    ("zenui-macro", "zenui-style"),
    ("zenui-macro", "zenui-tailwind"),
    // R4 同层边
    ("zenui-ui", "zenui-behavior"),
    // R8 同层边
    ("xtask", "zenui-cli"),
    ("zenui-platform-tests", "zenui-demo"),
    ("zenui-sdk-tests", "zenui-demo"),
];

/// 仅限 `dev-dependencies` 的跨层向上（`rank(B) > rank(A)`）显式例外白名单。
const DEV_EXCEPTIONS: &[(&str, &str)] = &[
    ("zenui", "zenui-demo"),
    ("zenui-render", "zenui"),
    ("zenui-render", "zenui-demo"),
    ("zenui-render", "zenui-test-support"),
    ("zenui-windows", "zenui-demo"),
    ("zenui-windows", "zenui-test-support"),
];

fn allowed_dependencies(crate_name: &str) -> Option<&'static [&'static str]> {
    ALLOWED
        .iter()
        .find(|(member, _)| *member == crate_name)
        .map(|(_, allowed)| *allowed)
}

fn rank_of(crate_name: &str) -> Option<u8> {
    RANKS
        .iter()
        .find(|(member, _)| *member == crate_name)
        .map(|(_, rank)| *rank)
}

fn check_live_graph_acyclic(workspace: &Workspace, violations: &mut Vec<String>) {
    let mut adj: std::collections::BTreeMap<&str, Vec<&str>> = std::collections::BTreeMap::new();
    for package in &workspace.packages {
        let entry = adj.entry(package.name.as_str()).or_default();
        for dep in &package.dependencies {
            if dep.workspace && matches!(dep.kind, DepKind::Normal | DepKind::Build) {
                entry.push(dep.name.as_str());
            }
        }
    }
    let mut state: std::collections::BTreeMap<&str, u8> = std::collections::BTreeMap::new();

    fn dfs<'a>(
        node: &'a str,
        adj: &std::collections::BTreeMap<&'a str, Vec<&'a str>>,
        state: &mut std::collections::BTreeMap<&'a str, u8>,
        violations: &mut Vec<String>,
    ) {
        state.insert(node, 1);
        if let Some(neighbors) = adj.get(node) {
            for &next in neighbors {
                match state.get(next).copied().unwrap_or(0) {
                    0 => dfs(next, adj, state, violations),
                    1 => violations.push(format!("依赖图存在环：{node} → {next}")),
                    _ => {}
                }
            }
        }
        state.insert(node, 2);
    }

    for package in &workspace.packages {
        if state.get(package.name.as_str()).copied().unwrap_or(0) == 0 {
            dfs(package.name.as_str(), &adj, &mut state, violations);
        }
    }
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
        let pkg_rank = rank_of(&package.name);
        if pkg_rank.is_none() {
            violations.push(format!(
                "成员 `{}` 未在分层表 RANKS 中登记等级；新增 crate 需要同步更新 RANKS",
                package.name
            ));
        }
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
                        if let (Some(src_rank), Some(dst_rank)) =
                            (pkg_rank, rank_of(&dependency.name))
                        {
                            if dst_rank > src_rank {
                                violations.push(format!(
                                    "分层倒置：{} (R{src_rank}) → {} (R{dst_rank})（{}）",
                                    package.name,
                                    dependency.name,
                                    dependency.kind.label()
                                ));
                            } else if dst_rank == src_rank
                                && !SAME_RANK_EDGES
                                    .contains(&(package.name.as_str(), dependency.name.as_str()))
                            {
                                violations.push(format!(
                                    "未登记的同层依赖边：{} (R{src_rank}) → {} (R{dst_rank})（{}）；需在 SAME_RANK_EDGES 显式登记并保证无环",
                                    package.name,
                                    dependency.name,
                                    dependency.kind.label()
                                ));
                            }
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
                    DepKind::Dev => {
                        dev_edges += 1;
                        if let (Some(src_rank), Some(dst_rank)) =
                            (pkg_rank, rank_of(&dependency.name))
                            && dst_rank > src_rank
                            && !DEV_EXCEPTIONS
                                .contains(&(package.name.as_str(), dependency.name.as_str()))
                        {
                            violations.push(format!(
                                "未登记的跨层 dev 依赖：{} (R{src_rank}) → {} (R{dst_rank})；需在 DEV_EXCEPTIONS 显式登记",
                                package.name, dependency.name
                            ));
                        }
                    }
                }
            }
            check_special_rules(package, dependency, &mut violations);
        }
        check_package_feature_rules(package, &mut violations);
    }

    check_live_graph_acyclic(workspace, &mut violations);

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
/// 全部扫描复用 `unsafe_scan::sanitize` 产出的无注释/无字面量源码：
/// - 路径前缀通过回溯 `::` 前紧邻的 Rust 标识符并与 crate 族规则共享同一判定函数，
///   同时覆盖 `wgpu :: Device` 等空白分隔形式且不误报注释、字符串或 `my_wgpu::`；
/// - `extern` FFI 声明在 `sanitize` 抹去普通字符串与原始字符串 ABI（如 `extern "C"`、
///   `extern r#"system"#`）后统一归约为 `extern` 后接 `fn` 或 `{`，同时放行 `extern crate`。
fn check_platform_neutral_sources(workspace: &Workspace, violations: &mut Vec<String>) {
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
            for (ident, line_number) in path_root_identifiers(&clean) {
                if is_win32_crate(ident) {
                    violations.push(format!(
                        "{role}：{}:{line_number} 出现 Win32 调用面 `{ident}::`；{crate_name} 只放平台中立契约",
                        workspace.display(&path)
                    ));
                }
                if check_gpu_backends && is_concrete_gpu_backend_crate(ident) {
                    violations.push(format!(
                        "{role}：{}:{line_number} 出现具体 GPU 后端路径 `{ident}::`；{crate_name} 必须保持后端中立",
                        workspace.display(&path)
                    ));
                }
            }
            for line_number in find_extern_ffi_lines(&clean) {
                violations.push(format!(
                    "{role}：{}:{line_number} 出现外部 FFI 声明；{crate_name} 只放平台中立契约",
                    workspace.display(&path)
                ));
            }
        }
    }
}

/// 在已去除注释与字面量的源码中提取所有 `ident ::`（允许中间存在任意空白/换行）的根标识符与 1 起行号。
fn path_root_identifiers(clean: &str) -> Vec<(&str, usize)> {
    let bytes = clean.as_bytes();
    let mut results = Vec::new();
    let mut i = 0usize;
    while i + 1 < bytes.len() {
        if bytes[i] == b':' && bytes[i + 1] == b':' {
            let mut end = i;
            while end > 0 && bytes[end - 1].is_ascii_whitespace() {
                end -= 1;
            }
            let mut start = end;
            while start > 0 && unsafe_scan::is_ident_byte(bytes[start - 1]) {
                start -= 1;
            }
            if start < end {
                let line = clean[..start].bytes().filter(|byte| *byte == b'\n').count() + 1;
                results.push((&clean[start..end], line));
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    results
}

/// 在已去除注释与全部字符串（含普通与原始 ABI 字符串）的源码中定位 FFI `extern` 声明行号。
fn find_extern_ffi_lines(clean: &str) -> Vec<usize> {
    let bytes = clean.as_bytes();
    let mut lines = Vec::new();
    let mut cursor = 0usize;
    while let Some(offset) = clean[cursor..].find("extern") {
        let start = cursor + offset;
        let end = start + "extern".len();
        cursor = end;
        if start > 0
            && (unsafe_scan::is_ident_byte(bytes[start - 1])
                || bytes[start - 1] == b'#'
                || bytes[start - 1] == b'\'')
        {
            continue;
        }
        if bytes
            .get(end)
            .is_some_and(|next| unsafe_scan::is_ident_byte(*next))
        {
            continue;
        }
        let mut look = end;
        while look < bytes.len() && bytes[look].is_ascii_whitespace() {
            look += 1;
        }
        let is_ffi = match bytes.get(look) {
            Some(b'{') => true,
            Some(b'f') => {
                bytes[look..].starts_with(b"fn")
                    && bytes
                        .get(look + 2)
                        .is_none_or(|next| !unsafe_scan::is_ident_byte(*next))
            }
            _ => false,
        };
        if is_ffi {
            let line = clean[..start].bytes().filter(|byte| *byte == b'\n').count() + 1;
            lines.push(line);
        }
    }
    lines
}

fn is_win32_crate(name: &str) -> bool {
    name == "windows"
        || name.starts_with("windows-")
        || name.starts_with("windows_")
        || name == "winapi"
        || name.starts_with("winapi-")
        || name.starts_with("winapi_")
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
        || name.starts_with("ash_")
        || name == "metal"
        || name.starts_with("metal-")
        || name.starts_with("metal_")
        || name == "objc2-metal"
        || name.starts_with("objc2-metal-")
        || name == "objc2_metal"
        || name.starts_with("objc2_metal_")
        || name == "d3d12"
        || name.starts_with("d3d12-")
        || name.starts_with("d3d12_")
        || name == "glow"
        || name.starts_with("glow-")
        || name.starts_with("glow_")
        || name == "vulkano"
        || name.starts_with("vulkano-")
        || name.starts_with("vulkano_")
}

/// 判定 Cargo 目标条件是否将依赖严格限定在 Windows 平台。
///
/// 在保留字符串字面量内容与引号边界的前提下解析 `cfg(...)`：接受 `windows`、
/// `target_os = "windows"`、`target_family = "windows"` 及顶层包含前述项的
/// `all(...)`（支持嵌套 `all(...)`），拒绝 `not(...)`、`any(...)`、畸形括号及
/// 字符串内伪造的逗号/括号。
fn is_windows_target_cfg(target: Option<&str>) -> bool {
    let Some(target) = target else {
        return false;
    };
    let Some(inner) = strip_cfg_call(target, "cfg") else {
        return false;
    };
    cfg_expr_implies_windows(inner)
}

/// 判定 Cargo 目标条件是否将依赖严格限定在指定 `target_os`（如 `"macos"`、`"linux"`）。
fn is_target_os_cfg(target: Option<&str>, os_name: &str) -> bool {
    let Some(target) = target else {
        return false;
    };
    let Some(inner) = strip_cfg_call(target, "cfg") else {
        return false;
    };
    cfg_expr_implies_target_os(inner, os_name)
}

fn cfg_expr_implies_target_os(expr: &str, os_name: &str) -> bool {
    let trimmed = expr.trim();
    if let Some((key, value)) = trimmed.split_once('=')
        && key.trim() == "target_os"
        && value
            .trim()
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            == Some(os_name)
    {
        return true;
    }
    if let Some(inner) = strip_cfg_call(trimmed, "all") {
        return split_top_level_csv(inner).is_some_and(|parts| {
            parts
                .into_iter()
                .any(|p| cfg_expr_implies_target_os(p, os_name))
        });
    }
    false
}

fn is_macos_target_cfg(target: Option<&str>) -> bool {
    is_target_os_cfg(target, "macos")
}

fn is_linux_target_cfg(target: Option<&str>) -> bool {
    is_target_os_cfg(target, "linux")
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
    if is_windows_kv_predicate(trimmed) {
        return true;
    }
    if let Some(inner) = strip_cfg_call(trimmed, "all") {
        return split_top_level_csv(inner)
            .is_some_and(|parts| parts.into_iter().any(cfg_expr_implies_windows));
    }
    false
}

fn is_windows_kv_predicate(expr: &str) -> bool {
    let Some((key, value)) = expr.split_once('=') else {
        return false;
    };
    matches!(key.trim(), "target_os" | "target_family") && value.trim() == "\"windows\""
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
            b'r' | b'b' | b'c' if unsafe_scan::raw_string_start(bytes, i).is_some() => {
                let (hashes, quote) = unsafe_scan::raw_string_start(bytes, i)?;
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
            "zenui-gpu"
                | "zenui-dx12"
                | "zenui-metal"
                | "zenui-vulkan"
                | "zenui-render"
                | "zenui-host"
                | "zenui-windows"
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
    if dependency.name == "zenui-metal" && !is_macos_target_cfg(dependency.target.as_deref()) {
        violations.push(format!(
            "依赖边：{} → zenui-metal（{}）必须用 cfg(target_os = \"macos\") 限定",
            package.name,
            dependency.kind.label()
        ));
    }
    if dependency.name == "zenui-vulkan" && !is_linux_target_cfg(dependency.target.as_deref()) {
        violations.push(format!(
            "依赖边：{} → zenui-vulkan（{}）必须用 cfg(target_os = \"linux\") 限定",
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
                || dependency.name.starts_with("winapi_")
                || dependency.name == "windows-sys"
                || dependency.name.starts_with("windows-sys-")
                || dependency.name == "windows_sys"
                || dependency.name.starts_with("windows_sys_")
            {
                violations.push(format!(
                    "DX12 后端边界：zenui-dx12 不得依赖 `{}`（{}）",
                    dependency.name,
                    dependency.kind.label()
                ));
            }
            if (dependency.name == "windows"
                || dependency.name.starts_with("windows-")
                || dependency.name.starts_with("windows_"))
                && dependency.name != "windows-sys"
                && !dependency.name.starts_with("windows-sys-")
                && dependency.name != "windows_sys"
                && !dependency.name.starts_with("windows_sys_")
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
    if package.name == "zenui-metal" {
        if dependency.workspace && dependency.name != "zenui-gpu" {
            violations.push(format!(
                "Metal 后端边界：zenui-metal 只允许依赖 workspace crate `zenui-gpu`，发现 {}（{}）",
                dependency.name,
                dependency.kind.label()
            ));
        }
        if !dependency.workspace {
            let is_allowed_apple = dependency.name == "objc2"
                || dependency.name.starts_with("objc2-")
                || dependency.name == "dispatch2";
            if is_win32_crate(&dependency.name)
                || (!is_allowed_apple && is_concrete_gpu_backend_crate(&dependency.name))
            {
                violations.push(format!(
                    "Metal 后端边界：zenui-metal 不得依赖 `{}`（{}）",
                    dependency.name,
                    dependency.kind.label()
                ));
            }
            if is_allowed_apple && !is_macos_target_cfg(dependency.target.as_deref()) {
                violations.push(format!(
                    "Metal 后端边界：zenui-metal → `{}`（{}）必须用 cfg(target_os = \"macos\") 限定",
                    dependency.name,
                    dependency.kind.label()
                ));
            }
        }
    }
    if package.name == "zenui-vulkan" {
        if dependency.workspace && dependency.name != "zenui-gpu" {
            violations.push(format!(
                "Vulkan 后端边界：zenui-vulkan 只允许依赖 workspace crate `zenui-gpu`，发现 {}（{}）",
                dependency.name,
                dependency.kind.label()
            ));
        }
        if !dependency.workspace {
            let is_ash = dependency.name == "ash" || dependency.name.starts_with("ash-");
            if is_win32_crate(&dependency.name)
                || (!is_ash && is_concrete_gpu_backend_crate(&dependency.name))
                || dependency.name == "objc2"
                || dependency.name.starts_with("objc2-")
            {
                violations.push(format!(
                    "Vulkan 后端边界：zenui-vulkan 不得依赖 `{}`（{}）",
                    dependency.name,
                    dependency.kind.label()
                ));
            }
            if is_ash && !is_linux_target_cfg(dependency.target.as_deref()) {
                violations.push(format!(
                    "Vulkan 后端边界：zenui-vulkan → `{}`（{}）必须用 cfg(target_os = \"linux\") 限定",
                    dependency.name,
                    dependency.kind.label()
                ));
            }
        }
    }
    if package.name == "zenui-asset" {
        if dependency.workspace {
            violations.push(format!(
                "零引擎资产契约：zenui-asset 必须保持零 workspace 依赖，发现 {}（{}）",
                dependency.name,
                dependency.kind.label()
            ));
        } else {
            violations.push(format!(
                "零引擎资产契约：zenui-asset 必须保持纯 std 零外部依赖，发现 `{}`（{}）",
                dependency.name,
                dependency.kind.label()
            ));
        }
    }
    if package.name == "zenui-presentation"
        && dependency.workspace
        && !matches!(dependency.name.as_str(), "zenui-style" | "zenui-asset")
    {
        violations.push(format!(
            "数据契约：zenui-presentation 只允许 zenui-style 与 zenui-asset，发现 {}（{}）",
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
    fn ranks_table_matches_allowed_and_validates_same_rank_and_dev_tables() {
        let allowed_set: std::collections::BTreeSet<&str> =
            ALLOWED.iter().map(|(name, _)| *name).collect();
        let rank_set: std::collections::BTreeSet<&str> =
            RANKS.iter().map(|(name, _)| *name).collect();
        assert_eq!(
            allowed_set.len(),
            ALLOWED.len(),
            "ALLOWED 中存在重复成员条目"
        );
        assert_eq!(rank_set.len(), RANKS.len(), "RANKS 中存在重复成员条目");
        assert_eq!(
            allowed_set, rank_set,
            "ALLOWED 与 RANKS 成员集合必须一一对应"
        );

        for &(src, dst) in SAME_RANK_EDGES {
            let sr = rank_of(src).expect("src rank");
            let dr = rank_of(dst).expect("dst rank");
            assert_eq!(sr, dr, "SAME_RANK_EDGES 条目 {src} → {dst} 不是同层");
            let allowed = allowed_dependencies(src).expect("src allowed");
            assert!(
                allowed.contains(&dst),
                "SAME_RANK_EDGES 条目 {src} → {dst} 未在 ALLOWED 中"
            );
        }
        for &(src, dst) in DEV_EXCEPTIONS {
            let sr = rank_of(src).expect("src rank");
            let dr = rank_of(dst).expect("dst rank");
            assert!(
                dr > sr,
                "DEV_EXCEPTIONS 条目 {src} (R{sr}) → {dst} (R{dr}) 不是向上跨层依赖"
            );
        }
        for &(member, deps) in ALLOWED {
            let sr = rank_of(member).expect("member rank");
            for &dep in deps {
                let dr = rank_of(dep).expect("dep rank");
                assert!(
                    dr <= sr,
                    "ALLOWED 中存在分层倒置：{member} (R{sr}) → {dep} (R{dr})"
                );
                if dr == sr {
                    assert!(
                        SAME_RANK_EDGES.contains(&(member, dep)),
                        "ALLOWED 中的同层边 {member} → {dep} 未登记在 SAME_RANK_EDGES"
                    );
                }
            }
        }
    }

    #[test]
    fn rank_inversion_unlisted_same_rank_cycle_and_dev_inversion_are_rejected() {
        let ws = workspace_with(vec![
            pkg(
                "zenui-core",
                vec![
                    ws_dep("zenui-runtime", DepKind::Normal, None),
                    ws_dep("zenui-css-ir", DepKind::Normal, None),
                    ws_dep("zenui-demo", DepKind::Dev, None),
                ],
            ),
            pkg(
                "zenui-runtime",
                vec![ws_dep("zenui-core", DepKind::Normal, None)],
            ),
            pkg("zenui-css-ir", vec![]),
        ]);
        let violations = check(&ws).err().expect("must reject rank/cycle violations");
        assert!(
            violations
                .iter()
                .any(|m| m.contains("分层倒置：zenui-core (R0) → zenui-runtime (R3)")),
            "{violations:?}"
        );
        assert!(
            violations
                .iter()
                .any(|m| m.contains("未登记的同层依赖边：zenui-core (R0) → zenui-css-ir (R0)")),
            "{violations:?}"
        );
        assert!(
            violations.iter().any(|m| m.contains("依赖图存在环：")),
            "{violations:?}"
        );
        assert!(
            violations
                .iter()
                .any(|m| m.contains("未登记的跨层 dev 依赖：zenui-core (R0) → zenui-demo (R8)")),
            "{violations:?}"
        );
    }

    #[test]
    fn windows_target_cfg_accepts_strict_windows_predicates_only() {
        assert!(is_windows_target_cfg(Some("cfg(windows)")));
        assert!(is_windows_target_cfg(Some(
            "cfg( target_os = \"windows\" )"
        )));
        assert!(is_windows_target_cfg(Some(
            "cfg(target_family = \"windows\")"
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
                    ext_dep("windows_x86_64_msvc", DepKind::Normal, None, &[]),
                    ext_dep("winapi-util", DepKind::Normal, None, &[]),
                    ext_dep("wgpu-core", DepKind::Normal, None, &[]),
                    ext_dep("naga-types", DepKind::Normal, None, &[]),
                    ext_dep("objc2-metal", DepKind::Normal, None, &[]),
                    ext_dep("objc2-metal-kit", DepKind::Normal, None, &[]),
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
            "windows_x86_64_msvc",
            "winapi-util",
            "wgpu-core",
            "naga-types",
            "objc2-metal",
            "objc2-metal-kit",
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
            concat!(
                "#![forbid(unsafe_code)]\n",
                "extern crate alloc;\n",
                "// windows::Win32 wgpu_core::Device extern \"system\"\n",
                "pub const DOC: &str = \"wgpu::Device extern \\\"C\\\"\";\n",
                "pub const MULTI_DOC: &str = \"note:\n",
                "wgpu::Device is not used here\";\n",
                "pub const RAW_C_DOC: &core::ffi::CStr = cr#\"a \" wgpu::Device \" b\"#;\n",
                "pub fn ok() { let _ = my_wgpu::Device; }\n",
            ),
        )
        .expect("write clean.rs");
        fs::write(
            src_dir.join("bad.rs"),
            concat!(
                "pub fn a() { let _ = wgpu_core :: id::DeviceId::from(0); }\n",
                "extern \"C\" fn bad_ffi() {}\n",
                "pub extern r#\"system\"# fn bad_raw_abi() {}\n",
                "extern r\"C\" { fn create_win(); }\n",
                "pub const MULTI: &str = \"line1\n",
                "\"; pub fn leak_multi() { let _ = objc2_metal_kit::MTKView; }\n",
                "pub const CONT: &str = \"a\\\n",
                "b\";\n",
                "pub fn after_cont() { let _ = windows :: Win32::Foundation::S_OK; }\n",
                "pub const RAW_C: &core::ffi::CStr = cr#\"ok \"\"#; pub fn leak_raw_c() { let _ = naga_types::Span; }\n",
            ),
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
            "comments/strings/extern crate in clean.rs must not trigger violations: {violations:?}"
        );
        for (expected_loc, expected_kind) in [
            ("bad.rs:1", "具体 GPU 后端路径"),
            ("bad.rs:2", "外部 FFI 声明"),
            ("bad.rs:3", "外部 FFI 声明"),
            ("bad.rs:4", "外部 FFI 声明"),
            ("bad.rs:6", "具体 GPU 后端路径"),
            ("bad.rs:9", "Win32 调用面"),
            ("bad.rs:10", "具体 GPU 后端路径"),
        ] {
            assert!(
                violations.iter().any(
                    |message| message.contains(expected_loc) && message.contains(expected_kind)
                ),
                "missing violation ({expected_loc}, {expected_kind}): {violations:?}"
            );
        }
    }

    #[test]
    fn metal_and_vulkan_backend_boundaries_enforce_symmetric_isolation() {
        let valid_ws = Workspace {
            root: PathBuf::from("nonexistent"),
            target_directory: PathBuf::from("nonexistent/target"),
            packages: vec![
                pkg("zenui-gpu", vec![]),
                pkg(
                    "zenui-metal",
                    vec![
                        ws_dep("zenui-gpu", DepKind::Normal, None),
                        ext_dep(
                            "objc2-metal",
                            DepKind::Normal,
                            Some("cfg(target_os = \"macos\")"),
                            &[],
                        ),
                    ],
                ),
                pkg(
                    "zenui-vulkan",
                    vec![
                        ws_dep("zenui-gpu", DepKind::Normal, None),
                        ext_dep(
                            "ash",
                            DepKind::Normal,
                            Some("cfg(target_os = \"linux\")"),
                            &[],
                        ),
                    ],
                ),
            ],
        };
        check(&valid_ws).expect("symmetric metal and vulkan crates should pass");

        let invalid_ws = Workspace {
            root: PathBuf::from("nonexistent"),
            target_directory: PathBuf::from("nonexistent/target"),
            packages: vec![
                pkg(
                    "zenui-metal",
                    vec![
                        ws_dep("zenui-runtime", DepKind::Normal, None),
                        ext_dep("wgpu", DepKind::Normal, None, &[]),
                        ext_dep("objc2-metal", DepKind::Normal, None, &[]),
                    ],
                ),
                pkg(
                    "zenui-vulkan",
                    vec![
                        ws_dep("zenui-render", DepKind::Normal, None),
                        ext_dep("naga", DepKind::Normal, None, &[]),
                        ext_dep("ash", DepKind::Normal, None, &[]),
                    ],
                ),
            ],
        };
        let violations = check(&invalid_ws).err().expect("invalid edges must fail");
        for needle in [
            "zenui-metal 只允许依赖 workspace crate `zenui-gpu`",
            "zenui-metal 不得依赖 `wgpu`",
            "zenui-metal → `objc2-metal`",
            "zenui-vulkan 只允许依赖 workspace crate `zenui-gpu`",
            "zenui-vulkan 不得依赖 `naga`",
            "zenui-vulkan → `ash`",
        ] {
            assert!(
                violations.iter().any(|m| m.contains(needle)),
                "missing `{needle}` in {violations:?}"
            );
        }
    }

    #[test]
    fn zenui_asset_must_stay_std_only_and_icons_catalog_same_rank_passes() {
        let valid_ws = workspace_with(vec![
            pkg("zenui-asset", vec![]),
            pkg(
                "zenui-icons-lucide",
                vec![ws_dep("zenui-asset", DepKind::Normal, None)],
            ),
            pkg(
                "zenui-icons-lucide-catalog",
                vec![
                    ws_dep("zenui-asset", DepKind::Normal, None),
                    ws_dep("zenui-icons-lucide", DepKind::Normal, None),
                ],
            ),
        ]);
        check(&valid_ws).expect("std-only asset + same-rank icons catalog should pass");

        let invalid_ws = workspace_with(vec![pkg(
            "zenui-asset",
            vec![
                ws_dep("zenui-core", DepKind::Normal, None),
                ext_dep("serde", DepKind::Normal, None, &[]),
            ],
        )]);
        let violations = check(&invalid_ws).err().expect("must reject asset deps");
        assert!(
            violations
                .iter()
                .any(|m| m.contains("zenui-asset 必须保持零 workspace 依赖")),
            "{violations:?}"
        );
        assert!(
            violations
                .iter()
                .any(|m| m.contains("zenui-asset 必须保持纯 std 零外部依赖")),
            "{violations:?}"
        );
    }
}
