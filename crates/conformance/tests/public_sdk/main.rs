//! 公共 SDK conformance harness：只从外部消费者视角经公开路径观察行为。
//!
//! 子模块保留原顶层集成目标的用例与断言：验收场景、public-API golden trace、
//! 公共组件面的 APG pattern 目录与隐藏 Windows 宿主生命周期。trybuild 的编译失败套件只在 facade crate
//! （`crates/zenui/tests/compile_fail.rs`）保留一个，本 crate 不重复维护。

#![allow(dead_code, unused_braces)]

mod acceptance;
mod apg;
mod golden;
mod windows_host;
