//! selection 模型的集成 harness。
//!
//! 用例只经 `zenui_behavior::selection` 的公开 API 驱动状态机，不挂载
//! runtime、不读取 renderer 或宿主类型；键使用 `&'static str`，因此也可以
//! 直接对照稳定身份而不是下标。

#![allow(unused_braces)]

mod controlled;
mod gestures;
mod invariants;
mod list_engine;
mod reconcile;
mod support;
mod transitions;
