//! `size-report`：生产文件热点与分层测试目标占用。
//!
//! 报告与预算判定使用同一份数据；预算只约束 SDK crate，验证 crate 的大文件
//! 单独列出，便于审阅但不属于硬上限。

use crate::budgets::{self, FileLines};
use crate::metadata;

const TIERS: [usize; 3] = [1_000, 2_000, 5_000];

pub fn run() -> Result<(), String> {
    let workspace = metadata::load()?;
    let (report, _) = budgets::evaluate(&workspace);

    let mut all: Vec<&FileLines> = report
        .sdk_files
        .iter()
        .chain(report.other_files.iter())
        .collect();
    all.sort_by(|left, right| {
        right
            .lines
            .cmp(&left.lines)
            .then_with(|| left.path.cmp(&right.path))
    });

    println!("工作区：{}", workspace.root.display());
    let total: usize = all.iter().map(|file| file.lines).sum();
    println!("生产文件：{} 个，{} 行", all.len(), total);
    for tier in TIERS {
        let files: Vec<&&FileLines> = all.iter().filter(|file| file.lines > tier).collect();
        println!("> {tier} 行：{} 个", files.len());
        for file in files {
            println!("  {:>6}  {}", file.lines, file.path);
        }
    }

    println!(
        "测试目标：{} 个（按层上限 {}，见下方预算）",
        report.test_plan.total, report.test_plan.total_limit
    );
    for (package, count) in &report.test_targets {
        println!("  {package:<18} {count}");
    }

    println!("预算：");
    for line in budgets::describe(&report) {
        println!("  {line}");
    }
    Ok(())
}
