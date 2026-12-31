//! ZenUI 完整 CSS 样式表、选择器、CSS 嵌套、at-rule 查询与 `css!` 宏重建解析器。
//!
//! 仅供 `zenui-macro`（宿主编译期）、`zenui-tailwind` 前端与显式启用 `runtime-css` /
//! `dynamic-class` 的目标运行期链接；纯静态二进制完全不依赖本 crate。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod at_rule_container_style;
mod at_rule_media;
mod at_rule_supports;
mod at_rule_tokens;
mod macro_tokens;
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
mod parser_restricted;
mod selector_an_plus_b;
mod selector_ns;

pub mod at_rule;
pub mod lexer;
pub mod parser;
pub mod selector;
pub mod syntax;

pub use zenui_css_value_parse::property_syntax;
pub use zenui_css_value_parse::value;

pub use lexer::{MacroToken, MacroTokenKind, ParseError, Span};
pub use parser::{
    LayerOrderDecl, ParsedDeclaration, ParsedRule, ParsedSheet, RuleCondition, parse_css_tokens,
    parse_inline_style, parse_stylesheet,
};
pub use selector::{SelectorList, SelectorProfile, Specificity};
