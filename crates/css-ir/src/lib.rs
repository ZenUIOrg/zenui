//! ZenUI CSS 被动语法树与 IR 词汇层（零词法器、零解析器、零 workspace 依赖）。
//!
//! 承载选择器 AST、值 AST、at-rule 条件与样式表解析产物数据结构及其迭代式 trait 实现，
//! 供 `zenui-style` 在不链接完整 CSS 解析器的静态运行期直接消费编译期二进制载荷。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod at_rule_iter;
mod named_colors;
mod selector_iter;
#[doc(hidden)]
pub mod value_calc_type;
mod value_color_nfa;
mod value_color_rel_ast;
mod value_iter;

pub mod at_rule;
pub mod lexer;
pub mod parser;
pub mod property_syntax;
pub mod selector;
pub mod value;

pub use lexer::{ParseError, Span};
pub use parser::{LayerOrderDecl, ParsedDeclaration, ParsedRule, ParsedSheet, RuleCondition};
pub use selector::{SelectorList, SelectorProfile, Specificity};
