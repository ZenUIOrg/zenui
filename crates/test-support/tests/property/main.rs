//! 确定性 fuzz/property harness：每个输入面一个模块。
//!
//! 固定种子与语料由 `zenui_test_support::fuzz` 提供；同一 seed 与用例数在
//! 任意平台重放同一序列。失败的用例编码可直接加入对应 `corpus/*.txt`。
//! 默认是 CI smoke 预算；`ZENUI_FUZZ_CASES` 提供更长的本地运行。

#![forbid(unsafe_code)]
#![allow(dead_code, unused_braces)]

mod class;
mod hit;
mod placement;
mod scroll;
mod support;
mod vocabulary;
