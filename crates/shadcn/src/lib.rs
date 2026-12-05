//! shadcn `--base ui-sdk` 的皮肤层（Tier 3 内部实现 crate）。
//!
//! 本 crate 只放皮肤与组合：配方是 class 字面量加类型化变体枚举，部件把
//! 配方、slot 与变体 data 属性交给调用方渲染的元素。行为、键盘、焦点与
//! 可访问性语义属于 `zenui-ui` 的无样式原语，本 crate 不实现也不覆盖它们。
//! 公共规范路径只有 facade 的 `zenui::shadcn`。
//!
//! 宏根：部件用 `#[component(root = ::zenui_view)]` 指定根；公共用户省略该
//! 配置，默认解析 `::zenui` facade。

#![forbid(unsafe_code)]
#![deny(missing_docs)]
#![doc(hidden)]

mod recipe;
mod separator;

pub use recipe::{SeparatorOrientation, separator_recipe};
pub use separator::Separator;
