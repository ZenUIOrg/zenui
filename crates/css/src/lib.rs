//! CSS 语法词汇、受限选择器、符号值、七种 at-rule 与 `css!` 块扫描的统一门面。
//!
//! 本 crate 聚合三层拆分后的内部实现（`zenui-css-ir` → `zenui-css-value-parse` →
//! `zenui-css-parse`），供 `zenui-macro` 与 `zenui-tailwind` 零改动沿用 `zenui_css::*` 路径；
//! `zenui-style` 直接按最小依赖面按层引入，确保纯静态运行期二进制不链接 `zenui-css-parse`。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub use zenui_css_parse::{at_rule, lexer, parser, selector, syntax};
pub use zenui_css_value_parse::{property_syntax, value};

pub use lexer::{MacroToken, MacroTokenKind, ParseError, Span};
pub use parser::{
    LayerOrderDecl, ParsedDeclaration, ParsedRule, ParsedSheet, RuleCondition, parse_css_tokens,
    parse_inline_style, parse_stylesheet,
};
pub use selector::{SelectorList, SelectorProfile, Specificity};
