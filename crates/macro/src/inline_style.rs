//! 原始 `style="..."`、开放 `data:*` 属性与 Tailwind 4.3.5 静态 `class="..."` 的编译期降级。
//!
//! - `style="..."` 在宏展开期经 [`InlineDecl::parse_css`]（[`CapabilityMatrix::CURRENT`]）校验，
//!   与同元素上的 `style:*` 属性共存于 `inline` 原点（`style:*` 按声明顺序追加在后）；
//! - `data:*` 接受任意合法小写连字符/下划线后缀（如 `data:state="open"`、`data:row-id={sig}`），
//!   展开为 `attr("data-<suffix>", ...)`；
//! - 静态 `class="..."` 统一经 [`DesignSystem::zenui`] 校验并生成
//!   [`Sheet::interned_static_sheet`] 调用，全部进入唯一 CSS 级联引擎。

use std::cell::RefCell;

use proc_macro2::{Span, TokenStream};
use quote::{quote, quote_spanned};
use syn::spanned::Spanned;
use zenui_style::cascade::{CapabilityMatrix, InlineDecl, build_static_inline, build_static_sheet};
use zenui_tailwind::is_builtin_marker_class;
use zenui_tailwind::lower::LowerError;
use zenui_tailwind::utility::DesignSystem;

use super::{bool_literal, data_position, expression, literal_string};

thread_local! {
    static MACRO_DESIGN_SYSTEM: RefCell<DesignSystem> = RefCell::new(DesignSystem::zenui());
}

/// 判断宏展开根路径是否指向应用侧 facade（非 `::zenui_runtime` 内部库根）。
///
/// 内部组件库（`zenui-shadcn` / `zenui-ui` / `zenui-behavior`）使用 `root = ::zenui_runtime`，
/// 跳过 Layer-1 `const` 断言以免未挂载库组件阻断 `minimal` 应用编译；实际挂载时仍由 `zenui-render`
/// Layer-2 O(1) 握手强制 fail-closed。
pub(crate) fn is_app_macro_root(root: &syn::Path) -> bool {
    !root
        .segments
        .last()
        .is_some_and(|seg| seg.ident == "zenui_runtime")
}

/// 为应用 crate 静态样式生成 Layer-1 编译期 `const` 渲染能力断言。
pub(crate) fn emit_target_caps_assert(
    root: &syn::Path,
    required_caps: u32,
    span: Span,
) -> TokenStream {
    if required_caps == 0 || !is_app_macro_root(root) {
        return TokenStream::new();
    }
    quote_spanned! {span=>
        const _: () = #root::style::cascade::assert_target_caps::<#required_caps>();
    }
}

/// 将编译期已校验的 `InlineDecl` 切片构造为类型化静态 IR（`StaticInlineDecls`）并展开为零解析 `OnceLock` 懒水合表达式，
/// 同时返回所需可选渲染能力位掩码。
pub(crate) fn emit_inline_decls_blob(
    parsed: &[InlineDecl],
    root: &syn::Path,
    span: Span,
) -> (TokenStream, u32) {
    let owned =
        build_static_inline(parsed).expect("CURRENT InlineDecls must lower into StaticInlineDecls");
    let required_caps = owned.required_caps();
    let cap_assert = emit_target_caps_assert(root, required_caps, span);
    #[cfg(test)]
    crate::tests::record_emitted_inline(
        owned
            .hydrate()
            .expect("emitted StaticInlineDecls must hydrate cleanly"),
    );
    let ir_expr: TokenStream = owned
        .to_rust_expr()
        .parse()
        .expect("valid StaticInlineDecls Rust tokens");
    let expr = quote_spanned! {span=>
        {
            #cap_assert
            use #root::style::cascade::static_ir as __z;
            static __ZENUI_INLINE_STYLE: ::std::sync::OnceLock<
                ::std::boxed::Box<[#root::style::cascade::InlineDecl]>,
            > = ::std::sync::OnceLock::new();
            const __ZENUI_STATIC_INLINE: __z::StaticInlineDecls = #ir_expr;
            #root::style::cascade::InlineDecl::from_static_decls_cached(
                &__ZENUI_INLINE_STYLE,
                &__ZENUI_STATIC_INLINE,
            )
        }
    };
    (expr, required_caps)
}

/// 原始 `style="..."` 的展开结果（校验后的 `StaticInlineDecls` 静态 IR 零解析水合构造表达式）。
pub(crate) fn lower_raw_style(
    attribute: &rstml::node::KeyedAttribute,
    root: &syn::Path,
) -> syn::Result<TokenStream> {
    let expr = expression(attribute)?;
    let Some(text) = literal_string(attribute) else {
        return Err(syn::Error::new_spanned(
            expr,
            "`style` expects a CSS string literal (e.g. `style=\"padding: 8px; color: red\"`); \
             for reactive inline styles use typed `style:*={signal}` attributes",
        ));
    };
    let parsed = InlineDecl::parse_css(&text, CapabilityMatrix::CURRENT)
        .map_err(|err| syn::Error::new_spanned(expr, format!("invalid inline `style`: {err}")))?;
    Ok(emit_inline_decls_blob(&parsed, root, expr.span()).0)
}

/// 开放 `data:<suffix>` 属性的展开结果，映射为 `"data-<suffix>"`。
pub(crate) fn lower_open_data_attribute(
    suffix: &str,
    attribute: &rstml::node::KeyedAttribute,
    root: &syn::Path,
) -> syn::Result<TokenStream> {
    if !is_valid_data_suffix(suffix) {
        return Err(syn::Error::new_spanned(
            &attribute.key,
            format!(
                "invalid data attribute `data:{suffix}`; suffix must be non-empty ASCII lowercase \
                 letters, digits, `-` or `_`"
            ),
        ));
    }
    let attr_name = format!("data-{suffix}");
    match literal_string(attribute) {
        Some(string) => Ok(quote! { #root::view::attr(#attr_name, #string) }),
        None => {
            let expr = expression(attribute)?;
            if let Some(literal) = bool_literal(expr) {
                return Ok(quote_spanned! {literal.span()=>
                    #root::view::attr(#attr_name, #root::once(#literal))
                });
            }
            let value = data_position(expr, root)?;
            Ok(quote_spanned! {expr.span()=>
                #root::view::attr(#attr_name, #value)
            })
        }
    }
}

fn is_valid_data_suffix(suffix: &str) -> bool {
    !suffix.is_empty()
        && suffix
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}

/// Tailwind 4.3.5 静态 `class="..."` 下沉结果。
pub(crate) struct TailwindClassLowering {
    /// 生成 `&'static Sheet` 的表达式（`Sheet::interned_static_sheet(...)`）。
    pub(crate) sheet_expr: TokenStream,
    /// 需经组件 `css!` 作用域 `const` 断言核对的非工具类 hook。
    pub(crate) hooks: Vec<String>,
}

/// 用 [`DesignSystem::zenui`] 与 [`CapabilityMatrix::CURRENT`] 整条下沉静态 `class="..."`。
pub(crate) fn lower_tailwind_class_sheet(
    text: &str,
    found: &[(usize, &str)],
    tokens: &[String],
    root: &syn::Path,
    scoped: bool,
    span: Span,
) -> syn::Result<TailwindClassLowering> {
    let refs: Vec<&str> = tokens.iter().map(String::as_str).collect();
    let lowered_res = MACRO_DESIGN_SYSTEM.with(|ds| {
        ds.borrow_mut().lower_candidates_with_defaults_validated(
            &refs,
            CapabilityMatrix::CURRENT,
            |tok| scoped || is_builtin_marker_class(tok),
        )
    });
    let lowered = match lowered_res {
        Ok(Ok(lowered)) => lowered,
        Ok(Err(disallowed)) => {
            return Err(unknown_class_errors(span, text, found, &disallowed));
        }
        Err(LowerError::Capability(cap)) => {
            return Err(syn::Error::new(
                span,
                format!("class `{}` is not supported in S01: {cap}", cap.target),
            ));
        }
        Err(LowerError::Parse(parse)) => {
            return Err(syn::Error::new(span, format!("invalid class: {parse}")));
        }
        Err(other) => {
            return Err(syn::Error::new(span, format!("invalid class: {other}")));
        }
    };

    let mut hooks = Vec::new();
    for tok in &lowered.unknown {
        if is_builtin_marker_class(tok) {
            continue;
        }
        if scoped && !hooks.contains(tok) {
            hooks.push(tok.clone());
        }
    }

    let stripped = lowered
        .sheet
        .without_supports_conditions()
        .map_err(|err| syn::Error::new(span, format!("invalid lowered class sheet: {err}")))?;
    let owned = build_static_sheet(&stripped)
        .map_err(|err| syn::Error::new(span, format!("invalid lowered class sheet: {err}")))?;
    let cap_assert = emit_target_caps_assert(root, owned.required_caps(), span);
    #[cfg(test)]
    crate::tests::record_emitted_sheet(
        owned
            .hydrate(false)
            .expect("emitted lowered StaticSheet must hydrate cleanly"),
    );
    let ir_expr: TokenStream = owned
        .to_rust_expr()
        .parse()
        .expect("valid StaticSheet Rust tokens");
    let sheet_expr = quote! {
        {
            #cap_assert
            use #root::style::cascade::static_ir as __z;
            static __ZENUI_CLASS_SHEET: ::std::sync::OnceLock<
                &'static #root::style::cascade::Sheet,
            > = ::std::sync::OnceLock::new();
            const __ZENUI_STATIC_SHEET: __z::StaticSheet = #ir_expr;
            *__ZENUI_CLASS_SHEET.get_or_init(|| {
                #root::style::cascade::Sheet::interned_static_sheet(
                    &[#(#tokens),*],
                    &__ZENUI_STATIC_SHEET,
                )
            })
        }
    };
    Ok(TailwindClassLowering { sheet_expr, hooks })
}

/// 将静态 `class` 字面量中的全部未知 token 合成带 0-based 字符偏移与 `^` 下划线的诊断。
fn unknown_class_errors(
    span: Span,
    text: &str,
    found: &[(usize, &str)],
    unknown_tokens: &[String],
) -> syn::Error {
    let bad: Vec<(usize, &str)> = found
        .iter()
        .copied()
        .filter(|(_, tok)| unknown_tokens.iter().any(|u| u == tok))
        .collect();
    let message = bad
        .iter()
        .map(|(offset, tok)| {
            format!("unknown class token `{tok}` at 0-based character offset {offset} in the class string")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let characters: Vec<char> = text.chars().collect();
    let mut marks = vec![' '; characters.len()];
    for (offset, tok) in &bad {
        let start = (*offset).min(characters.len());
        let end = (offset + tok.chars().count()).min(characters.len());
        for (index, character) in characters.iter().enumerate().take(end).skip(start) {
            marks[index] = if *character == '\t' { '\t' } else { '^' };
        }
    }
    let display: String = characters
        .iter()
        .map(|character| {
            if *character == '\t' {
                '\t'
            } else if character.is_control() {
                ' '
            } else {
                *character
            }
        })
        .collect();
    let caret: String = marks.into_iter().collect();
    syn::Error::new(
        span,
        format!(
            "{message}\n  {}\n  {}",
            display.trim_end(),
            caret.trim_end()
        ),
    )
}
