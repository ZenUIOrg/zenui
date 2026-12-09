//! Tailwind CSS 4.3.5 前端与参考数据层。
//!
//! 本 crate 负责 Tailwind 语法到 CSS 声明与排序键的前端展开，依赖零依赖的
//! `zenui-css` 与 `zenui-style`（读取能力矩阵），绝不反向侵入 `zenui-style` 的
//! 级联引擎核心：
//! - [`tables`]：钉住的 Tailwind 4.3.5 顺序表、主题表、preflight 与参考向量；
//! - [`order`]：八套判定表的 Rust 比较器实现（自然比较、断点比较、变体比较、
//!   变体名次、变体位掩码、属性排序键与规则排序）；
//! - [`candidate`]：候选类名与变体链解析器；
//! - [`properties`]：全部 `--tw-*` `@property` 登记表；
//! - [`utility`]：`DesignSystem`、工具展开与 [`zenui_style::cascade::CapabilityMatrix`] 准入校验。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod candidate;
mod compile_util;
pub mod order;
pub mod properties;
pub mod tables;
pub mod utility;
mod utility_capability;
mod utility_capability_slots;

#[cfg(test)]
pub(crate) mod digest;

#[cfg(test)]
mod corpus;

#[cfg(test)]
mod frontend_regression_tests;

#[cfg(test)]
mod frontend_round_tests;

#[cfg(test)]
mod frontend_tests;
