//! `css!` 块的词法单元与块结构扫描。
//!
//! 本 crate 属于词汇层，不依赖任何 workspace crate。今天它只做两件事：
//! [`syntax::Token`] 描述 `css!` 块里的词法单元，[`syntax::scan`] 校验块的嵌套
//! 形状并收集样式规则选择器声明的 class hook。它不解析选择器、值与 at-rule 的
//! 语义；ADR 0073 分配给本 crate 的值语法、选择器与 at-rule 解析入口在样式引擎
//! 的步骤 1 落地。`zenui-macro` 在展开期把 `css!` 块的 token 流换算成
//! [`syntax::Token`] 再扫描；`zenui-style` 的阶段契约用它描述 parse 的输入。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod syntax;
