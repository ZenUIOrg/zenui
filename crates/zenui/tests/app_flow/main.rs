//! facade 应用流程 harness：基于 `zenui-demo` 的窗口、目录、提交与关闭流程。
//!
//! 这些用例依赖 facade 的 `zenui-demo` dev-dependency，因此留在 facade crate
//! 内并合并为一个集成目标；子模块保留原有的用例与断言，测试语义不变。
//! 只使用公开 `zenui` 路径的 API 用例在 `tests/sdk.rs`，编译失败用例在
//! `tests/compile_fail.rs`。

#![allow(dead_code, unused_braces)]

mod app_state;
mod close_prompt;
mod details_window;
mod file_picker;
mod minimal_todo;
mod multi_window;
mod node_dispatch;
mod presentation;
mod stage_one_acceptance;
mod submit;
