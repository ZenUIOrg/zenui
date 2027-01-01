//! runtime 文本域 harness：文本编辑、历史、IME 组合与外部重置。
//!
//! 子模块保留原 facade 集成测试的用例与断言，随行为所有者迁入 runtime；
//! 模块内的 `zenui::` 路径由本别名解析到 `zenui_runtime`。

extern crate zenui_runtime as zenui;

#[path = "../common/todo.rs"]
mod todo;

mod external_reset;
mod ime;
mod multiline;
mod text_edit;
mod text_history;
mod text_menu;
mod word_interactions;
