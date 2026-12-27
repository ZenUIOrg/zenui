//! 依赖边检查。
//!
//! 规则表与 `ARCHITECTURE.md` 的 crate DAG 一一对应；正常与 build 依赖必须
//! 逐条命中允许表，例外只写在代码里的显式清单，不静默跳过。

use crate::files;
use crate::metadata::{DepKind, Package, Workspace};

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

/// 平台中立契约 crate 的源码面：即使没有声明 Win32 crate 依赖，手写的
/// `extern "system"` 或平台 crate 路径也会破坏 `zenui-host` 与 `zenui-gpu` 的平台中立性。
fn check_platform_neutral_sources(workspace: &Workspace, violations: &mut Vec<String>) {
    const WIN32_TOKENS: [&str; 5] = [
        "windows::",
        "windows_core::",
        "windows_sys::",
        "winapi::",
        "extern \"system\"",
    ];
    for (crate_name, role) in [("zenui-host", "宿主契约"), ("zenui-gpu", "GPU 后端契约")] {
        let Some(package) = workspace.package(crate_name) else {
            continue;
        };
        let paths = match files::rust_files(&package.dir.join("src")) {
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
            for (index, line) in text.lines().enumerate() {
                let trimmed = line.trim_start();
                if trimmed.starts_with("//") || trimmed.starts_with('*') {
                    continue;
                }
                if WIN32_TOKENS.iter().any(|token| line.contains(token)) {
                    violations.push(format!(
                        "{role}：{}:{} 出现 Win32 调用面；{crate_name} 只放平台中立契约",
                        workspace.display(&path),
                        index + 1
                    ));
                }
            }
        }
    }
}

fn is_win32_crate(name: &str) -> bool {
    name == "windows" || name.starts_with("windows-") || name == "winapi"
}

fn is_concrete_gpu_backend_crate(name: &str) -> bool {
    matches!(name, "wgpu" | "naga" | "vello_gpu" | "vello_gpu_shaders")
}

/// 判定 Cargo 目标条件是否将依赖严格限定在 Windows 平台（接受 `cfg(windows)`、
/// `cfg(target_os = "windows")` 及顶层含前述项的 `cfg(all(...))`，拒绝 `not(...)` 与 `any(...)`）。
fn is_windows_target_cfg(target: Option<&str>) -> bool {
    let Some(target) = target else {
        return false;
    };
    let compact: String = target
        .chars()
        .filter(|character| !character.is_ascii_whitespace())
        .collect();
    if matches!(
        compact.as_str(),
        "cfg(windows)" | "cfg(target_os=\"windows\")"
    ) {
        return true;
    }
    if let Some(inner) = compact
        .strip_prefix("cfg(all(")
        .and_then(|rest| rest.strip_suffix("))"))
    {
        return split_top_level_csv(inner).is_some_and(|parts| {
            parts
                .into_iter()
                .any(|part| matches!(part, "windows" | "target_os=\"windows\""))
        });
    }
    false
}

fn split_top_level_csv(input: &str) -> Option<Vec<&str>> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (index, byte) in input.bytes().enumerate() {
        match byte {
            b'(' => depth += 1,
            b')' => {
                depth = depth.checked_sub(1)?;
            }
            b',' if depth == 0 => {
                parts.push(&input[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    if depth != 0 {
        return None;
    }
    parts.push(&input[start..]);
    Some(parts)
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
                || matches!(dependency.name.as_str(), "winapi" | "windows-sys")
            {
                violations.push(format!(
                    "DX12 后端边界：zenui-dx12 不得依赖 `{}`（{}）",
                    dependency.name,
                    dependency.kind.label()
                ));
            }
            if (dependency.name == "windows" || dependency.name.starts_with("windows-"))
                && dependency.name != "windows-sys"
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
    use std::collections::HashMap;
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
            dependencies,
        }
    }

    fn ws_dep(name: &str, kind: DepKind, target: Option<&str>) -> Dependency {
        Dependency {
            name: name.to_owned(),
            kind,
            target: target.map(str::to_owned),
            workspace: true,
            features: Vec::new(),
        }
    }

    fn ext_dep(name: &str, kind: DepKind, target: Option<&str>, features: &[&str]) -> Dependency {
        Dependency {
            name: name.to_owned(),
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
        assert!(!is_windows_target_cfg(None));
        assert!(!is_windows_target_cfg(Some("cfg(not(windows))")));
        assert!(!is_windows_target_cfg(Some("cfg(any(windows, unix))")));
        assert!(!is_windows_target_cfg(Some("cfg(all(not(windows), unix))")));
        assert!(!is_windows_target_cfg(Some(
            "cfg(all(any(windows, unix), target_pointer_width = \"64\"))"
        )));
        assert!(!is_windows_target_cfg(Some("cfg(all(foo), all(windows))")));
        assert!(!is_windows_target_cfg(Some("cfg(all(windows), unix))")));
    }

    #[test]
    fn symmetric_gpu_and_minimal_dx12_dag_passes() {
        let workspace = workspace_with(vec![
            pkg("zenui-gpu", vec![]),
            pkg(
                "zenui-dx12",
                vec![
                    ws_dep("zenui-gpu", DepKind::Normal, None),
                    ext_dep("windows-core", DepKind::Normal, Some("cfg(windows)"), &[]),
                    ext_dep(
                        "windows",
                        DepKind::Normal,
                        Some("cfg(windows)"),
                        &[
                            "Win32_Foundation",
                            "Win32_Graphics_Direct3D12",
                            "Win32_Graphics_Dxgi",
                            "Win32_System_Threading",
                        ],
                    ),
                ],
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
    }

    #[test]
    fn dx12_ui_features_runtime_deps_and_wgpu_are_rejected() {
        let workspace = workspace_with(vec![pkg(
            "zenui-dx12",
            vec![
                ws_dep("zenui-runtime", DepKind::Dev, None),
                ext_dep("wgpu", DepKind::Normal, None, &[]),
                ext_dep("windows-sys", DepKind::Normal, Some("cfg(windows)"), &[]),
                ext_dep(
                    "windows",
                    DepKind::Normal,
                    None,
                    &[
                        "Win32_Graphics_Direct3D12",
                        "Win32_UI_Accessibility",
                        "Win32_System_Ole",
                    ],
                ),
            ],
        )]);
        let violations = check(&workspace).err().expect("must fail");
        assert!(
            violations
                .iter()
                .any(|message| message.contains("只允许依赖 workspace crate `zenui-gpu`")),
            "{violations:?}"
        );
        assert!(
            violations
                .iter()
                .any(|message| message.contains("不得依赖 `wgpu`")),
            "{violations:?}"
        );
        assert!(
            violations
                .iter()
                .any(|message| message.contains("不得依赖 `windows-sys`")),
            "{violations:?}"
        );
        assert!(
            violations
                .iter()
                .any(|message| message.contains("必须用 cfg(windows) 限定")),
            "{violations:?}"
        );
        assert!(
            violations
                .iter()
                .any(|message| message.contains("Win32_UI_Accessibility")),
            "{violations:?}"
        );
        assert!(
            violations
                .iter()
                .any(|message| message.contains("Win32_System_Ole")),
            "{violations:?}"
        );
    }

    #[test]
    fn gpu_contract_and_facade_and_external_dep_rules_are_enforced() {
        let workspace = workspace_with(vec![
            pkg(
                "zenui-gpu",
                vec![
                    ws_dep("zenui-style", DepKind::Dev, None),
                    ext_dep("windows", DepKind::Normal, Some("cfg(windows)"), &[]),
                    ext_dep("wgpu", DepKind::Normal, None, &[]),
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
        assert!(
            violations
                .iter()
                .any(|message| message.contains("zenui-gpu 不得依赖平台或具体后端 crate `windows`")),
            "{violations:?}"
        );
        assert!(
            violations
                .iter()
                .any(|message| message.contains("zenui-gpu 不得依赖平台或具体后端 crate `wgpu`")),
            "{violations:?}"
        );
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
    fn gpu_sources_forbid_raw_win32_tokens() {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "zenui-xtask-edges-gpu-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let src_dir = dir.join("src");
        fs::create_dir_all(&src_dir).expect("create temp src");
        fs::write(
            src_dir.join("lib.rs"),
            "#![forbid(unsafe_code)]\nextern \"system\" fn bad() {}\n",
        )
        .expect("write temp lib.rs");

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
                dependencies: Vec::new(),
            }],
        };
        let violations = check(&workspace).err().expect("must fail");
        assert!(
            violations
                .iter()
                .any(|message| message.contains("GPU 后端契约") && message.contains("Win32 调用面")),
            "{violations:?}"
        );
    }
}
