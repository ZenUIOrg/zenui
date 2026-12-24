//! CSS 语法词汇、受限选择器、符号值、七种 at-rule 与 `css!` 块扫描。
//!
//! 本 crate 属于词汇层，不依赖任何 workspace crate。
//!
//! - [`syntax`] 保留给当前 `zenui-macro` 的展开期块结构扫描（校验块形状并收集
//!   选择器声明的 class hook；待 S01 后续 PR 切换 `css!` 到统一解析器与能力矩阵后退役）；
//! - [`lexer`]、[`selector`]、[`value`]、[`at_rule`] 与 [`parser`] 实现统一的 CSS
//!   解析器：提供 `parse_inline_style`、`parse_stylesheet` 与 `parse_css_tokens`
//!   （`MacroToken` 空白保留重建），涵盖词法、受限/全量选择器与特异性 `(a, b, c)`、
//!   符号保留的值语法（含 `var()`、`currentColor`、`url()`、`oklch()`、`color-mix()`、
//!   `calc()`）以及受支持 at-rule（`@media`、`@container`、`@supports`、
//!   `@starting-style`、`@keyframes`、`@property`，以及 `FullCascade` 参考档下的 `@layer`）。parse 阶段不读取主题或环境。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod at_rule_container_style;
mod at_rule_iter;
mod at_rule_media;
mod at_rule_supports;
mod at_rule_tokens;
#[cfg(test)]
mod lexer_tests;
mod macro_tokens;
mod named_colors;
mod parser_decls;
#[cfg(test)]
mod parser_dos_keyframes_tests;
#[cfg(test)]
mod parser_extra_tests;
mod parser_nesting;
#[cfg(test)]
mod parser_nesting_tests;
#[cfg(test)]
mod parser_query_forgiving_tests;
#[cfg(test)]
mod parser_recovery_dos_tests;
mod selector_an_plus_b;
mod selector_iter;
mod selector_ns;
mod value_calc;
mod value_calc_type;
mod value_color;
mod value_color_rel;
mod value_iter;
mod value_subst;

pub mod at_rule;
pub mod lexer;
pub mod parser;
pub mod property_syntax;
pub mod selector;
pub mod syntax;
pub mod value;

pub use lexer::{MacroToken, MacroTokenKind, ParseError, Span};
pub use parser::{
    LayerOrderDecl, ParsedDeclaration, ParsedRule, ParsedSheet, RuleCondition, parse_css_tokens,
    parse_inline_style, parse_stylesheet,
};
pub use selector::{SelectorList, SelectorProfile, Specificity};
