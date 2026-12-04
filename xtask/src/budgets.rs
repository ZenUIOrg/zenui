//! 生产文件与分层集成测试目标预算。
//!
//! 行数预算只约束 SDK crate：验证 crate（app、conformance、demo、perf、
//! test-support）与 xtask 不随 SDK 发布，它们的文件不在硬上限内。例外只写在
//! [`FILE_EXCEPTIONS`] 里，每条带理由；超过例外上限或未登记的 SDK 文件都会失败。
//!
//! 顶层集成测试目标按层分配。每个目标必须在 [`TEST_TARGETS`] 登记所属层，
//! 每层有独立上限；未登记目标、失效登记项与超限层都让 `check-architecture`
//! 失败。层上限与理由只在 [`TEST_LAYERS`] 定义；报告直接打印这份数据，文档
//! 在预算变更的同一 PR 中同步数字。

use crate::files;
use crate::metadata::{self, Workspace};

/// SDK 生产文件的硬上限。
pub const FILE_LIMIT: usize = 2_000;
/// D13 引擎例外的上限。
pub const EXCEPTION_LIMIT: usize = 3_000;
/// D13 的目标区间上界；超过只报告，不失败。
pub const WARN_LINES: usize = 1_500;

pub struct FileException {
    pub path: &'static str,
    pub reason: &'static str,
}

/// 已登记的引擎例外；路径相对 workspace 根，使用 `/`。
pub const FILE_EXCEPTIONS: &[FileException] = &[
    FileException {
        path: "crates/runtime/src/runtime/state.rs",
        reason: "运行时引擎的状态机核心：绑定、memo 槽、窗口与会话状态共享同一组私有字段，拆分会让事务与释放不变量跨模块；D13 引擎例外，上限 3,000 行。",
    },
    FileException {
        path: "crates/runtime/src/runtime/mount.rs",
        reason: "运行时引擎的挂载实现：挂载阶段、复用与清理共用同一份树遍历状态，拆分会让提交顺序不变量跨模块；D13 引擎例外，上限 3,000 行。",
    },
    FileException {
        path: "crates/core/src/txn.rs",
        reason: "core 的事务引擎：staging、flush 与 quarantine 共享同一组行集字段，拆分会让提交顺序不变量跨模块；D13 引擎例外，上限 3,000 行。",
    },
];

/// 一个测试层及其顶层集成测试目标上限。
#[derive(Clone, Copy)]
pub struct TestLayer {
    pub name: &'static str,
    pub limit: usize,
    /// 为什么是这个数量；只在预算变更时重写。
    pub rationale: &'static str,
}

/// 一个已登记的顶层集成测试目标及其所属层。
///
/// `package` 是 Cargo 包名，`target` 是 `cargo metadata` 报告的目标名；
/// 新增测试目标必须同时在这里登记，否则预算检查失败。
#[derive(Clone, Copy)]
pub struct TestTarget {
    pub package: &'static str,
    pub target: &'static str,
    pub layer: &'static str,
}

/// 按测试金字塔从行为到入口排列；上限只统计顶层集成目标，crate 内单元测试
/// 不占预算。
pub const TEST_LAYERS: &[TestLayer] = &[
    TestLayer {
        name: "behavior",
        limit: 11,
        rationale: "行为状态机按控件族拆分集成目标（kernel 承载内核与 pressable、field 的 host/runtime 集成，locale、selection、roving/typeahead、popup、drag、disclosure、tabs、menu、toast/计时、tooltip/hover card 各自成目标）；纯状态单元测试留在 crate 内，不占顶层预算。",
    },
    TestLayer {
        name: "scene",
        limit: 5,
        rationale: "场景几何、放置与滚动各自可成目标，GPU 与参考探针同层；GPU 目标必须串行。",
    },
    TestLayer {
        name: "property",
        limit: 1,
        rationale: "确定性 fuzz/property harness 用固定种子与语料覆盖 class 词表、语义词汇、overlay 放置、滚动几何与命中路径；CPU-only，失败可最小化复现。",
    },
    TestLayer {
        name: "ui",
        limit: 4,
        rationale: "组件公共 API 经 facade 的 `zenui::ui` 与宏根验证；每个组件族可有独立目标。",
    },
    TestLayer {
        name: "sdk",
        limit: 6,
        rationale: "只依赖公共 SDK 的 conformance、宏编译失败、facade 应用流程与公共测试宿主。",
    },
    TestLayer {
        name: "uia",
        limit: 2,
        rationale: "进程内 UIA 客户端的树/属性/pattern/事件矩阵；provider 契约与 client 协议分开，真实 Narrator/Inspect 验收不属于自动化目标。",
    },
    TestLayer {
        name: "windows",
        limit: 5,
        rationale: "Windows 宿主 smoke、文件对话框与公共 API E2E；隐藏窗口共享显示资源，串行执行。",
    },
    TestLayer {
        name: "gallery",
        limit: 3,
        rationale: "gallery 可见验收与确定性离屏回归的容量；当前离屏矩阵占用一个 goldens 目标，其余额度留给后续可见验收。",
    },
    TestLayer {
        name: "perf",
        limit: 2,
        rationale: "固定负载与内存门禁的测试入口；release 门禁本身在 perf workflow 中运行。",
    },
    TestLayer {
        name: "engine",
        limit: 10,
        rationale: "core、runtime、app 与 demo 的 headless 引擎与数据流；crate 内单元测试不占顶层预算。",
    },
];

/// 当前全部顶层集成测试目标及其层归属。
pub const TEST_TARGETS: &[TestTarget] = &[
    TestTarget {
        package: "zenui-behavior",
        target: "kernel",
        layer: "behavior",
    },
    TestTarget {
        package: "zenui-behavior",
        target: "drag",
        layer: "behavior",
    },
    TestTarget {
        package: "zenui-behavior",
        target: "locale",
        layer: "behavior",
    },
    TestTarget {
        package: "zenui-behavior",
        target: "popup",
        layer: "behavior",
    },
    TestTarget {
        package: "zenui-behavior",
        target: "roving",
        layer: "behavior",
    },
    TestTarget {
        package: "zenui-behavior",
        target: "selection",
        layer: "behavior",
    },
    TestTarget {
        package: "zenui-behavior",
        target: "disclosure",
        layer: "behavior",
    },
    TestTarget {
        package: "zenui-behavior",
        target: "tabs",
        layer: "behavior",
    },
    TestTarget {
        package: "zenui-behavior",
        target: "menu",
        layer: "behavior",
    },
    TestTarget {
        package: "zenui-behavior",
        target: "toast",
        layer: "behavior",
    },
    TestTarget {
        package: "zenui-behavior",
        target: "tooltip",
        layer: "behavior",
    },
    TestTarget {
        package: "zenui-render",
        target: "gpu",
        layer: "scene",
    },
    TestTarget {
        package: "zenui-render",
        target: "renderer_probes",
        layer: "scene",
    },
    TestTarget {
        package: "zenui-render",
        target: "scene",
        layer: "scene",
    },
    TestTarget {
        package: "zenui",
        target: "ui",
        layer: "ui",
    },
    TestTarget {
        package: "zenui",
        target: "app_flow",
        layer: "sdk",
    },
    TestTarget {
        package: "zenui",
        target: "compile_fail",
        layer: "sdk",
    },
    TestTarget {
        package: "zenui",
        target: "sdk",
        layer: "sdk",
    },
    TestTarget {
        package: "zenui-conformance",
        target: "public_sdk",
        layer: "sdk",
    },
    TestTarget {
        package: "zenui-test",
        target: "test_host",
        layer: "sdk",
    },
    TestTarget {
        package: "zenui-test-support",
        target: "property",
        layer: "property",
    },
    TestTarget {
        package: "zenui-windows",
        target: "uia_client",
        layer: "uia",
    },
    TestTarget {
        package: "zenui-platform-tests",
        target: "windows_e2e",
        layer: "windows",
    },
    TestTarget {
        package: "zenui-windows",
        target: "file_dialog",
        layer: "windows",
    },
    TestTarget {
        package: "zenui-windows",
        target: "hidden_smoke",
        layer: "windows",
    },
    TestTarget {
        package: "zenui-gallery",
        target: "goldens",
        layer: "gallery",
    },
    TestTarget {
        package: "zenui-perf",
        target: "workloads",
        layer: "perf",
    },
    TestTarget {
        package: "zenui-app",
        target: "app",
        layer: "engine",
    },
    TestTarget {
        package: "zenui-core",
        target: "model",
        layer: "engine",
    },
    TestTarget {
        package: "zenui-demo",
        target: "demo",
        layer: "engine",
    },
    TestTarget {
        package: "zenui-runtime",
        target: "events",
        layer: "engine",
    },
    TestTarget {
        package: "zenui-runtime",
        target: "models",
        layer: "engine",
    },
    TestTarget {
        package: "zenui-runtime",
        target: "owners",
        layer: "engine",
    },
    TestTarget {
        package: "zenui-runtime",
        target: "schedule",
        layer: "engine",
    },
    TestTarget {
        package: "zenui-runtime",
        target: "text",
        layer: "engine",
    },
    TestTarget {
        package: "zenui-runtime",
        target: "turns",
        layer: "engine",
    },
    TestTarget {
        package: "zenui-runtime",
        target: "windows",
        layer: "engine",
    },
];

pub struct FileLines {
    pub package: String,
    pub path: String,
    pub lines: usize,
}

/// 一层的目标占用。
pub struct LayerUsage {
    pub name: &'static str,
    pub used: usize,
    pub limit: usize,
    pub rationale: &'static str,
}

/// 顶层集成测试目标的分配结果。
pub struct TestPlan {
    /// 工作区实际存在的目标数。
    pub total: usize,
    /// 所有层上限之和。
    pub total_limit: usize,
    pub layers: Vec<LayerUsage>,
}

pub struct BudgetReport {
    /// SDK 生产文件，按行数降序。
    pub sdk_files: Vec<FileLines>,
    /// 验证 crate 与 xtask 的生产文件，按行数降序；只报告，不参与预算。
    pub other_files: Vec<FileLines>,
    /// > [`WARN_LINES`] 的 SDK 文件。
    pub warnings: Vec<FileLines>,
    /// 命中的例外及其当前行数。
    pub exceptions: Vec<(FileLines, &'static str)>,
    /// 每个成员的集成测试目标数。
    pub test_targets: Vec<(String, usize)>,
    pub test_plan: TestPlan,
}

pub fn evaluate(workspace: &Workspace) -> (BudgetReport, Vec<String>) {
    let mut violations = Vec::new();
    let mut sdk_files = Vec::new();
    let mut other_files = Vec::new();

    for package in &workspace.packages {
        let paths = match files::production_files(&package.dir) {
            Ok(paths) => paths,
            Err(error) => {
                violations.push(error);
                continue;
            }
        };
        for path in paths {
            let lines = match files::line_count(&path) {
                Ok(lines) => lines,
                Err(error) => {
                    violations.push(error);
                    continue;
                }
            };
            let entry = FileLines {
                package: package.name.clone(),
                path: workspace.display(&path),
                lines,
            };
            if metadata::is_sdk(&package.name) {
                sdk_files.push(entry);
            } else {
                other_files.push(entry);
            }
        }
    }

    sdk_files.sort_by(|left, right| {
        right
            .lines
            .cmp(&left.lines)
            .then_with(|| left.path.cmp(&right.path))
    });
    other_files.sort_by(|left, right| {
        right
            .lines
            .cmp(&left.lines)
            .then_with(|| left.path.cmp(&right.path))
    });

    let mut exceptions = Vec::new();
    let mut matched = vec![false; FILE_EXCEPTIONS.len()];
    for file in &sdk_files {
        let exception = FILE_EXCEPTIONS
            .iter()
            .enumerate()
            .find(|(_, exception)| exception.path == file.path);
        if let Some((index, exception)) = exception {
            matched[index] = true;
            if file.lines > EXCEPTION_LIMIT {
                violations.push(format!(
                    "文件预算：{} 有 {} 行，超过引擎例外的 {} 行上限",
                    file.path, file.lines, EXCEPTION_LIMIT
                ));
            }
            exceptions.push((
                FileLines {
                    package: file.package.clone(),
                    path: file.path.clone(),
                    lines: file.lines,
                },
                exception.reason,
            ));
        } else if file.lines > FILE_LIMIT {
            violations.push(format!(
                "文件预算：{} 有 {} 行，超过 {} 行硬上限且未登记例外",
                file.path, file.lines, FILE_LIMIT
            ));
        }
    }
    for (index, exception) in FILE_EXCEPTIONS.iter().enumerate() {
        if !matched[index] {
            violations.push(format!(
                "文件预算：例外条目 {} 没有匹配到文件；文件已移动或删除时同步更新 xtask",
                exception.path
            ));
        }
    }
    let warnings = sdk_files
        .iter()
        .filter(|file| file.lines > WARN_LINES)
        .map(|file| FileLines {
            package: file.package.clone(),
            path: file.path.clone(),
            lines: file.lines,
        })
        .collect();

    let mut test_targets = Vec::new();
    let mut observed = Vec::new();
    for package in &workspace.packages {
        let targets: Vec<&metadata::Target> = package
            .targets
            .iter()
            .filter(|target| target.kind.iter().any(|kind| kind == "test"))
            .collect();
        if !targets.is_empty() {
            test_targets.push((package.name.clone(), targets.len()));
        }
        for target in targets {
            observed.push((package.name.clone(), target.name.clone()));
        }
    }
    let (test_plan, target_violations) = evaluate_test_plan(&observed, TEST_TARGETS, TEST_LAYERS);
    violations.extend(target_violations);

    (
        BudgetReport {
            sdk_files,
            other_files,
            warnings,
            exceptions,
            test_targets,
            test_plan,
        },
        violations,
    )
}

/// 用实际目标清单核对层分配。
///
/// 独立成函数以便用合成清单验证超预算行为；`check-architecture` 传入的是
/// `cargo metadata` 的完整目标清单。
pub fn evaluate_test_plan(
    observed: &[(String, String)],
    allocation: &[TestTarget],
    layers: &[TestLayer],
) -> (TestPlan, Vec<String>) {
    let mut violations = Vec::new();
    let mut usage: Vec<LayerUsage> = layers
        .iter()
        .map(|layer| LayerUsage {
            name: layer.name,
            used: 0,
            limit: layer.limit,
            rationale: layer.rationale,
        })
        .collect();

    for (index, entry) in allocation.iter().enumerate() {
        if allocation[..index]
            .iter()
            .any(|other| other.package == entry.package && other.target == entry.target)
        {
            violations.push(format!(
                "测试预算：{}:{} 在层分配中重复登记",
                entry.package, entry.target
            ));
        }
        if !layers.iter().any(|layer| layer.name == entry.layer) {
            violations.push(format!(
                "测试预算：{}:{} 指向未登记的层 `{}`；层名只在 TEST_LAYERS 定义",
                entry.package, entry.target, entry.layer
            ));
        }
    }

    for (package, target) in observed {
        let allocation_entry = allocation
            .iter()
            .find(|entry| entry.package == package && entry.target == target);
        match allocation_entry {
            Some(entry) => {
                if let Some(layer) = usage.iter_mut().find(|layer| layer.name == entry.layer) {
                    layer.used += 1;
                }
            }
            None => violations.push(format!(
                "测试预算：顶层集成测试目标 {package}:{target} 未登记层分配；在 xtask 的 TEST_TARGETS 登记所属层并确认该层容量"
            )),
        }
    }

    for entry in allocation {
        if !observed
            .iter()
            .any(|(package, target)| package == entry.package && target == entry.target)
        {
            violations.push(format!(
                "测试预算：登记项 {}:{} 没有对应的测试目标；目标已移动或删除时同步更新 xtask",
                entry.package, entry.target
            ));
        }
    }

    for layer in &usage {
        if layer.used > layer.limit {
            violations.push(format!(
                "测试预算：{} 层有 {} 个顶层目标，超过层上限 {}（{}）；把用例并入本层 harness，或显式调整上限并说明理由",
                layer.name, layer.used, layer.limit, layer.rationale
            ));
        }
    }

    let total_limit = usage.iter().map(|layer| layer.limit).sum();
    (
        TestPlan {
            total: observed.len(),
            total_limit,
            layers: usage,
        },
        violations,
    )
}

pub fn describe(report: &BudgetReport) -> Vec<String> {
    let mut lines = Vec::new();
    let sdk_lines: usize = report.sdk_files.iter().map(|file| file.lines).sum();
    lines.push(format!(
        "生产文件预算（SDK）：{} 个文件，{} 行；硬上限 {} 行，例外上限 {} 行",
        report.sdk_files.len(),
        sdk_lines,
        FILE_LIMIT,
        EXCEPTION_LIMIT
    ));
    if report.warnings.is_empty() {
        lines.push(format!("> {WARN_LINES} 行：0 个"));
    } else {
        lines.push(format!(
            "> {WARN_LINES} 行：{} 个（D13 目标区间上界）",
            report.warnings.len()
        ));
        for file in &report.warnings {
            lines.push(format!("  {:>6}  {}", file.lines, file.path));
        }
    }
    if report.exceptions.is_empty() {
        lines.push("已登记例外：0 个".to_owned());
    } else {
        lines.push(format!("已登记例外：{} 个", report.exceptions.len()));
        for (file, reason) in &report.exceptions {
            lines.push(format!(
                "  {:>6} / {}  {}",
                file.lines, EXCEPTION_LIMIT, file.path
            ));
            lines.push(format!("        理由：{reason}"));
        }
    }
    lines.push(format!(
        "测试目标预算（按层）：{} / {}",
        report.test_plan.total, report.test_plan.total_limit
    ));
    for layer in &report.test_plan.layers {
        lines.push(format!(
            "  {:<10} {:>3} / {:<3}  {}",
            layer.name, layer.used, layer.limit, layer.rationale
        ));
    }
    // 验证 crate 的 >2,000 行文件只报告，不参与预算；它们是测试/验证代码。
    let large: Vec<&FileLines> = report
        .other_files
        .iter()
        .filter(|file| file.lines > FILE_LIMIT)
        .collect();
    if !large.is_empty() {
        lines.push(format!(
            "验证 crate（不参与预算）> {FILE_LIMIT} 行：{} 个",
            large.len()
        ));
        for file in large {
            lines.push(format!("  {:>6}  {}", file.lines, file.path));
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAYERS: &[TestLayer] = &[
        TestLayer {
            name: "scene",
            limit: 2,
            rationale: "fixture",
        },
        TestLayer {
            name: "gallery",
            limit: 1,
            rationale: "fixture",
        },
    ];

    const ALLOCATION: &[TestTarget] = &[
        TestTarget {
            package: "pkg-a",
            target: "geometry",
            layer: "scene",
        },
        TestTarget {
            package: "pkg-a",
            target: "placement",
            layer: "scene",
        },
    ];

    fn observed(entries: &[(&str, &str)]) -> Vec<(String, String)> {
        entries
            .iter()
            .map(|(package, target)| ((*package).to_owned(), (*target).to_owned()))
            .collect()
    }

    #[test]
    fn registered_targets_within_the_layer_limit_pass() {
        let (plan, violations) = evaluate_test_plan(
            &observed(&[("pkg-a", "geometry"), ("pkg-a", "placement")]),
            ALLOCATION,
            LAYERS,
        );
        assert!(violations.is_empty(), "{violations:?}");
        assert_eq!(plan.total, 2);
        assert_eq!(plan.total_limit, 3);
        assert_eq!(plan.layers[0].used, 2);
        assert_eq!(plan.layers[1].used, 0);
    }

    #[test]
    fn an_unregistered_target_fails_the_budget() {
        let (_, violations) = evaluate_test_plan(
            &observed(&[
                ("pkg-a", "geometry"),
                ("pkg-a", "placement"),
                ("pkg-a", "scroll"),
            ]),
            ALLOCATION,
            LAYERS,
        );
        assert!(
            violations
                .iter()
                .any(|violation| violation.contains("pkg-a:scroll") && violation.contains("未登记")),
            "{violations:?}"
        );
    }

    #[test]
    fn a_layer_over_its_limit_fails_the_budget() {
        let (_, violations) = evaluate_test_plan(
            &observed(&[
                ("pkg-a", "geometry"),
                ("pkg-a", "placement"),
                ("pkg-a", "scroll"),
            ]),
            &[
                ALLOCATION[0],
                ALLOCATION[1],
                TestTarget {
                    package: "pkg-a",
                    target: "scroll",
                    layer: "scene",
                },
            ],
            LAYERS,
        );
        assert!(
            violations
                .iter()
                .any(|violation| violation.contains("scene 层")
                    && violation.contains("超过层上限 2")),
            "{violations:?}"
        );
    }

    #[test]
    fn a_stale_allocation_entry_fails_the_budget() {
        let (_, violations) =
            evaluate_test_plan(&observed(&[("pkg-a", "geometry")]), ALLOCATION, LAYERS);
        assert!(
            violations
                .iter()
                .any(|violation| violation.contains("pkg-a:placement")
                    && violation.contains("没有对应")),
            "{violations:?}"
        );
    }

    #[test]
    fn an_unknown_layer_fails_the_budget() {
        let (_, violations) = evaluate_test_plan(
            &observed(&[("pkg-a", "geometry")]),
            &[TestTarget {
                package: "pkg-a",
                target: "geometry",
                layer: "missing",
            }],
            LAYERS,
        );
        assert!(
            violations
                .iter()
                .any(|violation| violation.contains("未登记的层 `missing`")),
            "{violations:?}"
        );
    }
}
