//! runtime owner 域 harness：创建守卫、teardown、槽位复用与来源生命周期。
//!
//! 子模块保留原 facade 集成测试的用例与断言，随行为所有者迁入 runtime；
//! 模块内的 `zenui::` 路径由本别名解析到 `zenui_runtime`。

extern crate zenui_runtime as zenui;

#[path = "../common/todo.rs"]
mod todo;

mod creation_guard;
mod owner_teardown;
mod reactive_slots;
mod source_lifecycle;
