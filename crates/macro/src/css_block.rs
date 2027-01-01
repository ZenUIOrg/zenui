//! `css!` 块的统一 CSS 重建与 `CapabilityMatrix::CURRENT` 编译期校验。
//!
//! 取代旧 `zenui_css::syntax::scan` 影子扫描器：利用 `proc-macro2` `"span-locations"`
//! 将过程宏 token 转为带精确前导空白边界的 [`MacroToken`]，再经 `zenui-css` 的唯一
//! [`tokens_to_css`] 重建 CSS 原文并由 [`CompiledSheet::parse_css`] 在
//! [`CapabilityMatrix::CURRENT`] 档位统一校验与提取裁剪后的真实 class hook。

use proc_macro2::{Delimiter as PmDelimiter, LineColumn, Spacing, Span, TokenStream, TokenTree};
use syn::spanned::Spanned;
use zenui_css::lexer::{MacroToken, tokens_to_css};
use zenui_css::syntax::Delimiter as CssDelimiter;
use zenui_style::cascade::{CapabilityMatrix, CompiledSheet, build_static_sheet};

/// `#[component]` 内全部 `css!` 块的编译期汇总结果。
pub(crate) struct CompiledCssBlocks {
    /// 全部有效规则声明的 class hook（按首次出现顺序去重）。
    pub(crate) hooks: Vec<String>,
    /// 合并后的规范化 CSS 原文（供单测核对词法重建保真性）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) css: String,
    /// 供 `Sheet::scope_static_sheet` 携带的类型化静态 IR 表达式（运行期零解析水合）。
    pub(crate) static_sheet_expr: Option<String>,
    /// 本组 `css!` 块依赖的可选渲染引擎能力位掩码（供应用 crate 发射 Layer-1 `const` 断言）。
    pub(crate) required_caps: u32,
}

/// 校验全部 `css!` 块并提取去重 hook、规范化 CSS 原文与类型化静态 IR 表达式。
pub(crate) fn compile_css_blocks(blocks: &[syn::Macro]) -> syn::Result<CompiledCssBlocks> {
    let mut hooks: Vec<String> = Vec::new();
    let mut parts: Vec<String> = Vec::with_capacity(blocks.len());
    let mut last_sheet: Option<CompiledSheet> = None;
    for block in blocks {
        let tokens = to_macro_tokens(block.tokens.clone(), false)?;
        let css = tokens_to_css(&tokens)
            .map_err(|err| syn::Error::new(block.span(), format!("invalid `css!` block: {err}")))?;
        let sheet = CompiledSheet::parse_css(&css, CapabilityMatrix::CURRENT)
            .map_err(|err| syn::Error::new(block.span(), format!("invalid `css!` block: {err}")))?;
        for hook in sheet.hooks() {
            if !hooks.contains(hook) {
                hooks.push(hook.clone());
            }
        }
        parts.push(css);
        last_sheet = Some(sheet);
    }
    let css = parts.join("\n");
    // 多个 `css!` 块合并后会以单一 `StaticSheet` 进入 `Sheet::scope_static_sheet`；
    // 编译期整体解析一次并降级为类型化静态 IR，运行期零 CSS 词法/语法/值解析。
    let (static_sheet_expr, required_caps) = if parts.len() > 1 {
        let span = blocks[0].span();
        let combined =
            CompiledSheet::parse_css(&css, CapabilityMatrix::CURRENT).map_err(|err| {
                syn::Error::new(span, format!("invalid combined `css!` blocks: {err}"))
            })?;
        let stripped = combined.without_supports_conditions().map_err(|err| {
            syn::Error::new(span, format!("invalid combined `css!` blocks: {err}"))
        })?;
        let owned = build_static_sheet(&stripped).map_err(|err| {
            syn::Error::new(span, format!("invalid combined `css!` blocks: {err}"))
        })?;
        #[cfg(test)]
        crate::tests::record_emitted_sheet(
            owned
                .hydrate(true)
                .expect("emitted combined css! StaticSheet must hydrate cleanly"),
        );
        (Some(owned.to_rust_expr()), owned.required_caps())
    } else if let Some(sheet) = last_sheet {
        let span = blocks[0].span();
        let stripped = sheet
            .without_supports_conditions()
            .map_err(|err| syn::Error::new(span, format!("invalid `css!` block: {err}")))?;
        let owned = build_static_sheet(&stripped)
            .map_err(|err| syn::Error::new(span, format!("invalid `css!` block: {err}")))?;
        #[cfg(test)]
        crate::tests::record_emitted_sheet(
            owned
                .hydrate(true)
                .expect("emitted css! StaticSheet must hydrate cleanly"),
        );
        (Some(owned.to_rust_expr()), owned.required_caps())
    } else {
        (None, 0)
    };
    Ok(CompiledCssBlocks {
        hooks,
        css,
        static_sheet_expr,
        required_caps,
    })
}

#[derive(Clone, Copy)]
enum PrevKind {
    None,
    IdentOrLit,
    Group,
    Punct { ch: char, spacing: Spacing },
}

fn has_real_span(span: Span) -> bool {
    let s = span.start();
    let e = span.end();
    s != e && (s.line > 1 || s.column > 0 || e.line > 1 || e.column > 0)
}

fn needs_synthetic_space(prev: PrevKind, next: &TokenTree, in_decl_block: bool) -> bool {
    match (prev, next) {
        (PrevKind::None, _) => false,
        (
            PrevKind::Punct {
                spacing: Spacing::Joint,
                ..
            },
            _,
        ) => false,
        // `:` 后在声明块内加空格，在选择器伪类（如 `:hover`）中不加空格。
        (PrevKind::Punct { ch: ':', .. }, _) => in_decl_block,
        // `.`、`#`、`@`、`-` 后紧跟标识符/数字不插空格（`.card`、`#id`、`@media`、`--var`、`-1`）。
        (
            PrevKind::Punct {
                ch: '.' | '#' | '@' | '-',
                ..
            },
            TokenTree::Ident(_) | TokenTree::Literal(_),
        ) => false,
        // 逗号、分号后插空格保持清晰边界。
        (PrevKind::Punct { ch: ',' | ';', .. }, _) => true,
        // 函数名与 `(` 紧贴（`rgb(...)`、`var(...)`、`repeat(...)`、`calc(...)`）。
        (PrevKind::IdentOrLit, TokenTree::Group(g))
            if g.delimiter() == PmDelimiter::Parenthesis =>
        {
            false
        }
        // 后代选择器 `.panel .label`、`div [data-slot]` 与属性/值列表 `1px solid red`。
        (PrevKind::IdentOrLit | PrevKind::Group, TokenTree::Ident(_) | TokenTree::Literal(_)) => {
            true
        }
        (PrevKind::IdentOrLit | PrevKind::Group, TokenTree::Punct(p))
            if matches!(p.as_char(), '.' | '#' | '>' | '+' | '~' | '*' | '!' | '/') =>
        {
            true
        }
        (PrevKind::IdentOrLit | PrevKind::Group, TokenTree::Group(g))
            if g.delimiter() == PmDelimiter::Bracket || g.delimiter() == PmDelimiter::Brace =>
        {
            true
        }
        (PrevKind::Punct { ch: '%', .. }, TokenTree::Ident(_) | TokenTree::Literal(_)) => true,
        (PrevKind::Punct { ch: '%', .. }, TokenTree::Punct(p))
            if matches!(p.as_char(), '/' | '+' | '*' | '!' | '-') =>
        {
            true
        }
        (
            PrevKind::Punct {
                ch: '>' | '+' | '~' | '/',
                ..
            },
            _,
        ) => true,
        _ => false,
    }
}

enum AtRuleState {
    StmtStart,
    AtName(String, bool),
    AtPrelude(String),
    Other,
}

fn is_rule_list_at_rule(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "media" | "container" | "supports" | "starting-style" | "keyframes" | "layer"
    )
}

fn to_macro_tokens(stream: TokenStream, in_decl_block: bool) -> syn::Result<Vec<MacroToken>> {
    let mut out = Vec::new();
    let mut prev_end: Option<LineColumn> = None;
    let mut prev_has_span = false;
    let mut prev_kind = PrevKind::None;
    let mut at_state = AtRuleState::StmtStart;

    for tree in stream {
        let span = tree.span();
        let cur_has_span = has_real_span(span);
        let cur_start = span.start();

        // 只有前后 token 均带有效源码 span 且位置单调不倒退时才直接按行列差判断空白；
        // `quote!` 对每个字面量独立分配 (1, 0)..(1, len) 的合成缓冲区，相邻字面量会出现
        // `cur_start < prev_end`，必须退回合成空白规则，避免 `oklch(1 0 0 / 0.35)` 粘成 `100`。
        let monotonic = prev_end.is_some_and(|pe| {
            cur_start.line > pe.line || (cur_start.line == pe.line && cur_start.column >= pe.column)
        });
        let spaced_before = if prev_has_span && cur_has_span && monotonic {
            prev_end.is_some_and(|pe| pe.line != cur_start.line || pe.column < cur_start.column)
        } else {
            needs_synthetic_space(prev_kind, &tree, in_decl_block)
        };

        match tree {
            TokenTree::Ident(ident) => {
                let text = ident.to_string();
                let name = text.strip_prefix("r#").unwrap_or(&text);
                at_state = match at_state {
                    AtRuleState::AtName(mut buf, false) => {
                        buf.push_str(name);
                        AtRuleState::AtName(buf, true)
                    }
                    AtRuleState::AtName(buf, true) => AtRuleState::AtPrelude(buf),
                    AtRuleState::AtPrelude(buf) => AtRuleState::AtPrelude(buf),
                    AtRuleState::StmtStart | AtRuleState::Other => AtRuleState::Other,
                };
                out.push(MacroToken::ident(name, spaced_before));
                prev_end = Some(span.end());
                prev_has_span = cur_has_span;
                prev_kind = PrevKind::IdentOrLit;
            }
            TokenTree::Literal(lit) => {
                at_state = match at_state {
                    AtRuleState::AtName(buf, _) | AtRuleState::AtPrelude(buf) => {
                        AtRuleState::AtPrelude(buf)
                    }
                    AtRuleState::StmtStart | AtRuleState::Other => AtRuleState::Other,
                };
                out.push(MacroToken::literal(lit.to_string(), spaced_before));
                prev_end = Some(span.end());
                prev_has_span = cur_has_span;
                prev_kind = PrevKind::IdentOrLit;
            }
            TokenTree::Punct(punct) => {
                let ch = punct.as_char();
                at_state = match (at_state, ch) {
                    (AtRuleState::StmtStart, '@') => AtRuleState::AtName(String::new(), false),
                    (AtRuleState::AtName(mut buf, _), '-') => {
                        buf.push('-');
                        AtRuleState::AtName(buf, false)
                    }
                    (_, ';') => AtRuleState::StmtStart,
                    (AtRuleState::AtName(buf, _) | AtRuleState::AtPrelude(buf), _) => {
                        AtRuleState::AtPrelude(buf)
                    }
                    _ => AtRuleState::Other,
                };
                out.push(MacroToken::punct(ch, spaced_before));
                prev_end = Some(span.end());
                prev_has_span = cur_has_span;
                prev_kind = PrevKind::Punct {
                    ch,
                    spacing: punct.spacing(),
                };
            }
            TokenTree::Group(group) => {
                let (delim, inner_decl) = match group.delimiter() {
                    PmDelimiter::Parenthesis => {
                        at_state = match at_state {
                            AtRuleState::AtName(buf, _) | AtRuleState::AtPrelude(buf) => {
                                AtRuleState::AtPrelude(buf)
                            }
                            AtRuleState::StmtStart | AtRuleState::Other => AtRuleState::Other,
                        };
                        (CssDelimiter::Parenthesis, false)
                    }
                    PmDelimiter::Bracket => {
                        at_state = match at_state {
                            AtRuleState::AtName(buf, _) | AtRuleState::AtPrelude(buf) => {
                                AtRuleState::AtPrelude(buf)
                            }
                            AtRuleState::StmtStart | AtRuleState::Other => AtRuleState::Other,
                        };
                        (CssDelimiter::Bracket, false)
                    }
                    PmDelimiter::Brace => {
                        // 规则列表型 at-rule（`@media`/`@starting-style`/`@keyframes` 等）的顶层花括号
                        // 内部仍然是选择器/停点列表而非声明块，不能在伪类 `:` 后插合成空格。
                        let is_rule_list = !in_decl_block
                            && match &at_state {
                                AtRuleState::AtName(buf, _) | AtRuleState::AtPrelude(buf) => {
                                    is_rule_list_at_rule(buf)
                                }
                                AtRuleState::StmtStart | AtRuleState::Other => false,
                            };
                        at_state = AtRuleState::StmtStart;
                        (CssDelimiter::Brace, !is_rule_list)
                    }
                    PmDelimiter::None => {
                        return Err(syn::Error::new(
                            group.span(),
                            "`css!` does not accept interpolated token groups",
                        ));
                    }
                };
                let inner = to_macro_tokens(group.stream(), inner_decl)?;
                out.push(MacroToken::group(delim, inner, spaced_before));
                let close_span = group.span_close();
                prev_has_span = has_real_span(close_span);
                prev_end = Some(close_span.end());
                prev_kind = PrevKind::Group;
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use quote::quote;

    #[test]
    fn synthetic_quote_preserves_color_slash_and_attribute_selectors() {
        let block: syn::Macro = syn::parse2(quote! {
            css! {
                .card { --sheen: oklch(1 0 0 / 0.35); background: rgb(100% 50% 0% / 50%); }
                [data-slot="row"]:has(:checked) [data-slot="label"] { color: var(--color-brand); }
            }
        })
        .expect("parse macro");
        let compiled = compile_css_blocks(&[block]).expect("compile css!");
        assert!(
            compiled.css.contains("oklch(1 0 0 / 0.35)"),
            "css={}",
            compiled.css
        );
        assert!(
            compiled.css.contains("rgb(100% 50% 0% / 50%)"),
            "css={}",
            compiled.css
        );
        assert!(
            compiled
                .css
                .contains(r#"[data-slot="row"]:has(:checked) [data-slot="label"]"#),
            "css={}",
            compiled.css
        );
        assert_eq!(compiled.hooks, vec!["card"]);
    }

    #[test]
    fn real_spans_distinguish_compound_and_descendant_selectors() {
        let block: syn::Macro = syn::parse_str(
            r#"css! {
                .a.b { padding: 8px 16px; }
                .a .b { color: red; }
                .box[data-open="true"] { width: calc(100% - 8px); }
            }"#,
        )
        .expect("parse real spans");
        let compiled = compile_css_blocks(&[block]).expect("compile css!");
        assert!(compiled.css.contains(".a.b"), "css={}", compiled.css);
        assert!(compiled.css.contains(".a .b"), "css={}", compiled.css);
        assert!(
            compiled.css.contains(r#".box[data-open="true"]"#),
            "css={}",
            compiled.css
        );
        assert!(
            compiled.css.contains("calc(100% - 8px)"),
            "css={}",
            compiled.css
        );
        assert_eq!(compiled.hooks, vec!["a", "b", "box"]);
    }

    #[test]
    fn synthetic_quote_preserves_pseudo_selectors_inside_rule_list_at_rules() {
        let tokens = to_macro_tokens(
            quote! {
                @starting-style {
                    .card:hover { opacity: 0; }
                }
                .panel {
                    opacity: 1;
                    @starting-style { opacity: 0; }
                }
                @media (prefers-reduced-motion: reduce) {
                    .card:focus-visible { color: red; }
                }
                @keyframes spin {
                    from { transform: rotate(0deg); }
                    to { transform: rotate(360deg); }
                }
            },
            false,
        )
        .expect("macro tokens");
        let css = zenui_css::lexer::tokens_to_css(&tokens).expect("tokens_to_css");
        assert!(css.contains(".card:hover"), "css={css}");
        assert!(!css.contains(".card: hover"), "css={css}");
        assert!(css.contains(".card:focus-visible"), "css={css}");
        assert!(!css.contains(".card: focus-visible"), "css={css}");
        assert!(css.contains("opacity: 0"), "css={css}");
        assert!(css.contains("transform: rotate(0deg)"), "css={css}");
    }
}
