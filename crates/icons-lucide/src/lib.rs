//! 零特性、零未用链接开销的官方 Lucide 图标集（`lucide-react@0.511.0`，ISC 许可）。
//!
//! 全部 1,594 个规范图标与 209 个官方别名均以 `pub const` 右值提升的 [`zenui_asset::IconGlyph`]
//! 常量暴露，不提供 `from_name` 或全集数组表，因此未引用的图标在 debug 与 release 构建中均不进入
//! 最终产物。若应用需要按名称枚举或动态查表（例如图标画廊），请单独引入可选 crate
//! `zenui-icons-lucide-catalog`。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

#[rustfmt::skip]
mod icons;

pub use icons::*;
