//! runtime turn 域 harness：TurnReport、flush/staging、任务交付与验收流程。
//!
//! 子模块保留原 facade 集成测试的用例与断言，随行为所有者迁入 runtime；
//! 模块内的 `zenui::` 路径由本别名解析到 `zenui_runtime`。

extern crate zenui_runtime as zenui;

#[path = "../common/todo.rs"]
mod todo;

mod acceptance;
mod change_tracking;
mod cycle_recovery;
mod deferred_rejections;
mod flush_quarantine;
mod panic_boundaries;
mod reactive_v2_fuzz;
mod task_wake;
mod tasks;
mod turnreport_contract;
mod turnreport_staging;
