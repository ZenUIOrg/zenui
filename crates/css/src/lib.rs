//! CSS 语法词汇、受限选择器、符号值、六种 at-rule 与 `css!` 块扫描。
//!
//! 本 crate 属于词汇层，不依赖任何 workspace crate。
//!
//! - [`syntax`] 提供 `css!` 块的词法单元与展开期块结构扫描（校验块形状并收集
//!   选择器声明的 class hook）；
//! - [`lexer`]、[`selector`]、[`value`]、[`at_rule`] 与 [`parser`] 实现统一的 CSS
//!   解析器：支持 inline `style="…"` 文本、`css!` 块与样式表文本的词法、受限选择器
//!   与特异性 `(a, b, c)`、符号保留的值语法（含 `var()`、`currentColor`、`oklch()`、
//!   `color-mix()`、`calc()`）以及六种受支持 at-rule（`@media`、`@container`、
//!   `@supports`、`@starting-style`、`@keyframes`、`@property`）。parse 阶段不读取
//!   主题或环境。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod named_colors;

pub mod at_rule;
pub mod lexer;
pub mod parser;
pub mod selector;
pub mod syntax;
pub mod value;

pub use lexer::{MacroToken, MacroTokenKind, ParseError, Span};
pub use parser::{
    ParsedDeclaration, ParsedRule, ParsedSheet, RuleCondition, parse_css_tokens,
    parse_inline_style, parse_stylesheet,
};
pub use selector::{SelectorList, SelectorProfile, Specificity};
