//! runtime 模型域 harness：通用行模型、绑定求值、Store 读取与响应式来源。
//!
//! 子模块保留原 facade 集成测试的用例与断言，随行为所有者迁入 runtime；
//! 模块内的 `zenui::` 路径由本别名解析到 `zenui_runtime`。

extern crate zenui_runtime as zenui;

#[path = "../common/todo.rs"]
mod todo;

mod binding_metrics;
mod binding_policies;
mod binding_teardown;
mod data_positions;
mod diagnostics;
mod generic_field_live;
mod generic_for;
mod memory;
mod reactive_read;
mod row_identity;
mod snapshot_copying;
mod store_readers;
mod structure_write_gate;
mod windowed_for;
