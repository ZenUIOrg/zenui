//! CSS 语法词汇：值语法、选择器与 at-rule 的类型与解析入口。
//!
//! 本 crate 属于词汇层，不依赖任何 workspace crate。`zenui-macro` 在展开期把
//! `css!` 块的 token 流换算成 [`syntax::Token`]，再由 [`syntax::scan`] 做块结构
//! 校验并收集 class hook；`zenui-style` 的阶段契约用它描述 parse 的输入。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod syntax;
