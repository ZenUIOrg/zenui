//! Tailwind CSS 4.3.5 前端与参考数据层。
//!
//! 本 crate 负责 Tailwind 语法到 CSS 声明与排序键的前端展开，依赖 `zenui-css` 与
//! `zenui-style`（读取能力矩阵），绝不反向侵入 `zenui-style` 的级联引擎核心：
//! - 语法展开层（`FullCascade`）完整覆盖钉住的 Tailwind CSS 4.3.5 全部 **1,201 个注册键**
//!   （`889` 纯静态表项 + `container` + `245` 正功能根 + `70` 负功能根，含 `4` 组同名静态/功能叠加键）
//!   以及全部 **127 个 `--tw-*` `@property` 定义**，并保留与上游同构的 1:N 发射模型
//!   （[`utility::CompiledEmission`] / [`utility::OrderedEmission`]）；
//! - 渲染器准入由 [`zenui_style::cascade::CapabilityMatrix::CURRENT`] 统一把关，将工具诚实分类为
//!   `Supported` / `Deferred` / `Unsupported`，不在语法展开层静默吞掉合法 Tailwind 工具类。
//!
//! 模块划分：
//! - [`tables`]：钉住的 Tailwind 4.3.5 静态工具表、顺序表、主题表、preflight 与参考向量；
//! - [`order`]：八套判定表的 Rust 比较器实现（自然比较、断点比较、变体比较、
//!   变体名次、变体位掩码、属性排序键与规则排序）；
//! - [`candidate`]：候选类名与变体链解析器；
//! - [`properties`]：全部 127 个 `--tw-*` `@property` 登记表；
//! - [`utility`]：`DesignSystem`、工具展开、多候选级联发射与能力矩阵准入校验；
//! - [`lower`]：Tailwind 候选到 `zenui-style::cascade::CompiledSheet` 的下沉桥接与类冲突告警。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod candidate;
mod compile_util;
mod ecma;
pub mod lower;
mod lower_at_rules;
mod lower_conflicts;
mod lower_selector;
pub mod order;
mod order_types;
pub mod properties;
pub mod tables;
pub mod utility;
mod utility_capability;
mod utility_capability_datatypes;
mod utility_capability_s09;
mod utility_capability_slots;
mod value_ast;
mod zenui_theme;

pub use lower_at_rules::{
    OwnedLoweredKeyframeStop, OwnedLoweredKeyframes, OwnedLoweredProperty, OwnedLoweredRule,
};
pub use zenui_theme::{LoweredStaticSpec, default_theme_vars, is_builtin_marker_class};

#[cfg(test)]
pub(crate) mod digest;

#[cfg(test)]
mod corpus;

#[cfg(test)]
mod arbitrary_star_variant_tests;

#[cfg(test)]
mod cascade_corpus_tests;

#[cfg(test)]
mod frontend_regression_extra_tests;
#[cfg(test)]
mod frontend_regression_tests;

#[cfg(test)]
mod frontend_gate_extra_tests;
#[cfg(test)]
mod frontend_gate_tests;

#[cfg(test)]
mod frontend_corpus_tests;
#[cfg(test)]
mod frontend_tests;

#[cfg(test)]
mod lower_parity_tests;

#[cfg(test)]
mod lower_query_conflict_tests;

#[cfg(test)]
mod variant_parity_tests;

#[cfg(test)]
mod zenui_theme_tests;
