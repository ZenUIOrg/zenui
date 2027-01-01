//! runtime 事件与输入域 harness：事件路由、焦点、键盘、按下、提交与拖放。
//!
//! 子模块保留原 facade 集成测试的用例与断言，随行为所有者迁入 runtime；
//! 模块内的 `zenui::` 路径由本别名解析到 `zenui_runtime`。

extern crate zenui_runtime as zenui;

#[path = "../common/todo.rs"]
mod todo;

mod access_key;
mod char_input;
mod context_menu;
mod event_routing;
mod file_drop;
mod focus;
mod focus_recycling;
mod focus_scope;
mod gesture;
mod intent;
mod keyboard;
mod press;
mod reveal;
