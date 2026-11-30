//! 生产文件与集成测试目标预算。
//!
//! 行数预算只约束 SDK crate：验证 crate（app、conformance、demo、perf、
//! test-support）与 xtask 不随 SDK 发布，它们的文件不在硬上限内。例外只写在
//! [`FILE_EXCEPTIONS`] 里，每条带理由；超过例外上限或未登记的 SDK 文件都会失败。

use crate::files;
use crate::metadata::{self, Workspace};

/// SDK 生产文件的硬上限。
pub const FILE_LIMIT: usize = 2_000;
/// D13 引擎例外的上限。
pub const EXCEPTION_LIMIT: usize = 3_000;
/// D13 的目标区间上界；超过只报告，不失败。
pub const WARN_LINES: usize = 1_500;
/// 顶层集成测试目标上限。
pub const TEST_TARGET_LIMIT: usize = 20;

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

pub struct FileLines {
    pub package: String,
    pub path: String,
    pub lines: usize,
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
    pub test_total: usize,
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
    let mut test_total = 0;
    for package in &workspace.packages {
        let count = package
            .targets
            .iter()
            .filter(|target| target.kind.iter().any(|kind| kind == "test"))
            .count();
        if count > 0 {
            test_targets.push((package.name.clone(), count));
        }
        test_total += count;
    }
    if test_total > TEST_TARGET_LIMIT {
        violations.push(format!(
            "测试预算：集成测试目标有 {test_total} 个，超过上限 {TEST_TARGET_LIMIT}；把用例并入现有 harness"
        ));
    }

    (
        BudgetReport {
            sdk_files,
            other_files,
            warnings,
            exceptions,
            test_targets,
            test_total,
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
        "测试目标预算：{} / {}",
        report.test_total, TEST_TARGET_LIMIT
    ));
    for (package, count) in &report.test_targets {
        lines.push(format!("  {package:<18} {count}"));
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
