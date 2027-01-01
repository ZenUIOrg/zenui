//! ZenUI 的零依赖词汇层：通用行模型（[`model`]）、零 `unsafe` 内联向量（[`InlineVec`]）
//! 与用户闭包 panic 收敛（[`catch_panic`] / [`PanicInfo`]）。
//!
//! 本 crate 不依赖任何其它 workspace crate，也不链接 renderer 或平台代码；
//! `zenui-view`、`zenui-runtime` 与 `zenui` facade 在此之上构造契约与引擎。
//! 公开面供实现层使用，直接依赖不承诺路径稳定（Tier 3）。
//!
//! 本 crate 始终保持 `#![forbid(unsafe_code)]`。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod inline_vec;
pub mod model;
mod panic;

pub use inline_vec::InlineVec;
pub use model::RowSet;
pub use panic::{PanicInfo, catch_panic};
