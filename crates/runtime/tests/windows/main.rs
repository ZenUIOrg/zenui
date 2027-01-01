//! runtime 窗口域 harness：窗口目录、会话、关闭、菜单/托盘与应用命令。
//!
//! 子模块保留原 facade 集成测试的用例与断言，随行为所有者迁入 runtime；
//! 模块内的 `zenui::` 路径由本别名解析到 `zenui_runtime`。

extern crate zenui_runtime as zenui;

#[path = "../common/todo.rs"]
mod todo;

mod app_commands;
mod close_confirmation;
mod menu_commands;
mod menu_context;
mod menu_shortcuts;
mod presentation_snapshot;
mod session;
mod tray;
mod window_storage;
mod window_visibility;
