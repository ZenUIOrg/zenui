//! ZenUI CSS 词法器、值/计算式/颜色解析器、`<syntax>` 解析器与内联声明解析器。
//!
//! 仅依赖 `zenui-css-ir`，不含样式表、选择器、CSS 嵌套或 at-rule 查询解析器，
//! 使纯静态 `ZCS1`/`ZCI1` 运行期二进制彻底卸载整套完整 CSS 解析器。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

#[cfg(test)]
mod lexer_tests;
mod token_fmt;
mod value_calc;
mod value_calc_type;
mod value_color;
mod value_color_rel;
mod value_subst;

pub mod decls;
pub mod lexer;
pub mod property_syntax;
pub mod value;

/// CSS at-rule AST 结构与记号转义/序列化入口（不含 at-rule 查询解析器）。
pub mod at_rule {
    pub use crate::lexer::{escape_css_ident, render_tokens_raw};
    pub use zenui_css_ir::at_rule::*;
}

/// 样式表 AST 结构与内联声明解析入口（不含完整样式表解析器）。
pub mod parser {
    pub use crate::decls::{
        is_hard_resource_limit_error, parse_inline_style, parse_inline_style_full_cascade,
        parse_inline_style_full_cascade_strict, parse_property_descriptors_full_cascade,
        parse_property_descriptors_strict, parse_single_lowered_declaration,
        parse_single_lowered_declaration_strict, recover_declaration_value_eof,
    };
    pub use zenui_css_ir::parser::*;
}

pub use zenui_css_ir::selector;
