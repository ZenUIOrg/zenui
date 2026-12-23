//! 依赖边检查。
//!
//! 规则表与 `ARCHITECTURE.md` 的 crate DAG 一一对应；正常与 build 依赖必须
//! 逐条命中允许表，例外只写在代码里的显式清单，不静默跳过。

use crate::files;
use crate::metadata::{DepKind, Package, Workspace};

/// 每个成员允许的正常（含 build）workspace 依赖。
///
/// `zenui-conformance` 的 Windows 依赖必须在清单里按 `cfg(windows)` 限定；
/// 其余成员没有条件依赖的例外。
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
    ("zenui-render", &["zenui-presentation", "zenui-style"]),
    ("zenui-host", &["zenui-runtime"]),
    (
        "zenui-windows",
        &[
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
            if !dependency.workspace {
                continue;
            }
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
                        && !dependency
                            .target
                            .as_deref()
                            .is_some_and(|target| target.contains("windows"))
                    {
                        violations.push(
                            "依赖边：zenui-conformance → zenui-windows 必须用 cfg(windows) 限定"
                                .to_owned(),
                        );
                    }
                }
                DepKind::Dev => dev_edges += 1,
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

    check_host_sources(workspace, &mut violations);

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

/// 宿主契约的源码面：即使没有声明 Win32 crate 依赖，手写的 `extern "system"`
/// 或平台 crate 路径也会破坏平台中立性。
fn check_host_sources(workspace: &Workspace, violations: &mut Vec<String>) {
    const WIN32_TOKENS: [&str; 5] = [
        "windows::",
        "windows_core::",
        "windows_sys::",
        "winapi::",
        "extern \"system\"",
    ];
    let Some(host) = workspace.package("zenui-host") else {
        return;
    };
    let paths = match files::rust_files(&host.dir.join("src")) {
        Ok(paths) => paths,
        Err(error) => {
            violations.push(error);
            return;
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
                    "宿主契约：{}:{} 出现 Win32 调用面；zenui-host 只放平台中立契约",
                    workspace.display(&path),
                    index + 1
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
            "zenui-render" | "zenui-host" | "zenui-windows"
        )
    {
        violations.push(format!(
            "依赖边：facade `zenui` 不得依赖 {}（{}）",
            dependency.name,
            dependency.kind.label()
        ));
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
    if package.name == "zenui-host"
        && (dependency.name == "windows"
            || dependency.name.starts_with("windows-")
            || dependency.name == "windows-core"
            || dependency.name == "winapi")
    {
        violations.push(format!(
            "宿主契约：zenui-host 不得依赖 Win32 crate `{}`",
            dependency.name
        ));
    }
}
