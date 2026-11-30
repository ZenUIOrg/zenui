//! demo 持久化 harness：Todo 导入与保存行为的 headless 契约。
//!
//! `zenui-macro` 的展开使用 `::zenui::…` 绝对路径；本集成目标把 runtime
//! 暴露为 `zenui`，子模块共享同一个 crate 根别名。

extern crate zenui_runtime as zenui;

mod import;
mod save;
