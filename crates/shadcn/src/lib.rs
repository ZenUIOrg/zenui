//! shadcn `--base ui-sdk`（nova 风格）的皮肤层（Tier 3 内部实现 crate）。
//!
//! 本 crate 按组件模块组织，只承载皮肤配方与部件组合：配方由类型化变体枚举与
//! 编译期下沉的 Tailwind 4.3.5 级联 [`Sheet`](zenui_style::cascade::Sheet)
//! （`Origin::Components`）组成；组件把 `data-slot`、变体 `data-*`、配方表与
//! 调用方 `class`（`Origin::Utilities`）交给底层无样式原语（`zenui-ui`）或
//! 调用方自定义 `render` 元素。行为、键盘、焦点与可访问性语义全部属于 `zenui-ui`
//! 与 `zenui-runtime`，本 crate 不复制也不覆盖它们。
//!
//! 公共规范路径只有 facade 的 `zenui::shadcn`。

#![forbid(unsafe_code)]
#![deny(missing_docs)]
#![doc(hidden)]

mod button;
mod separator;

pub use button::{Button, ButtonSize, ButtonVariant, button_variants, button_variants_part};
pub use separator::{Separator, SeparatorOrientation, separator_recipe};
