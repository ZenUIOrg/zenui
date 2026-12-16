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
use zenui_style::cascade::{CapabilityMatrix, CompiledSheet};

/// `#[component]` 内全部 `css!` 块的编译期汇总结果。
pub(crate) struct CompiledCssBlocks {
    /// 全部有效规则声明的 class hook（按首次出现顺序去重）。
    pub(crate) hooks: Vec<String>,
    /// 供 `Sheet::scope_css` 携带的规范化 CSS 原文（首次 resolve 懒编译）。
    pub(crate) css: String,
}

/// 校验全部 `css!` 块并提取去重 hook 与合并后的 CSS 原文。
pub(crate) fn compile_css_blocks(blocks: &[syn::Macro]) -> syn::Result<CompiledCssBlocks> {
    let mut hooks: Vec<String> = Vec::new();
    let mut parts: Vec<String> = Vec::with_capacity(blocks.len());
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
    }
    let css = parts.join("\n");
    // 多个 `css!` 块合并后会由 `Sheet::scope_css` 整体解析一次；编译期同步复核合并结果，
    // 保证运行期 `OnceLock` 懒编译绝不出现跨块解析失败。
    if parts.len() > 1 {
        let span = blocks[0].span();
        CompiledSheet::parse_css(&css, CapabilityMatrix::CURRENT).map_err(|err| {
            syn::Error::new(span, format!("invalid combined `css!` blocks: {err}"))
        })?;
    }
    Ok(CompiledCssBlocks { hooks, css })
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

fn to_macro_tokens(stream: TokenStream, in_decl_block: bool) -> syn::Result<Vec<MacroToken>> {
    let mut out = Vec::new();
    let mut prev_end: Option<LineColumn> = None;
    let mut prev_has_span = false;
    let mut prev_kind = PrevKind::None;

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
                out.push(MacroToken::ident(name, spaced_before));
                prev_end = Some(span.end());
                prev_has_span = cur_has_span;
                prev_kind = PrevKind::IdentOrLit;
            }
            TokenTree::Literal(lit) => {
                out.push(MacroToken::literal(lit.to_string(), spaced_before));
                prev_end = Some(span.end());
                prev_has_span = cur_has_span;
                prev_kind = PrevKind::IdentOrLit;
            }
            TokenTree::Punct(punct) => {
                let ch = punct.as_char();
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
                    PmDelimiter::Parenthesis => (CssDelimiter::Parenthesis, false),
                    PmDelimiter::Bracket => (CssDelimiter::Bracket, false),
                    PmDelimiter::Brace => (CssDelimiter::Brace, true),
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
}
