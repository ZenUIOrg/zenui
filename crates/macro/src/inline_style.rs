//! 原始 `style="..."`、开放 `data:*` 属性与 Tailwind 4.3.5 静态 `class="..."` 的编译期降级。
//!
//! - `style="..."` 在宏展开期经 [`InlineDecl::parse_css`]（[`CapabilityMatrix::CURRENT`]）校验，
//!   与同元素上的 `style:*` 属性共存于 `inline` 原点（`style:*` 按声明顺序追加在后）；
//! - `data:*` 接受任意合法小写连字符/下划线后缀（如 `data:state="open"`、`data:row-id={sig}`），
//!   展开为 `attr("data-<suffix>", ...)`；
//! - 静态 `class="..."` 统一经 [`DesignSystem::zenui`] 校验并生成
//!   [`Sheet::interned_lowered_class`] 调用，全部进入唯一 CSS 级联引擎。

use std::cell::RefCell;

use proc_macro2::{Span, TokenStream};
use quote::{quote, quote_spanned};
use syn::spanned::Spanned;
use zenui_style::cascade::{CapabilityMatrix, InlineDecl};
use zenui_tailwind::is_builtin_marker_class;
use zenui_tailwind::lower::LowerError;
use zenui_tailwind::utility::DesignSystem;

use super::{bool_literal, data_position, expression, literal_string};

thread_local! {
    static MACRO_DESIGN_SYSTEM: RefCell<DesignSystem> = RefCell::new(DesignSystem::zenui());
}

/// 原始 `style="..."` 的展开结果（校验后的 `InlineDecl::parse_css` 构造表达式）。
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
    InlineDecl::parse_css(&text, CapabilityMatrix::CURRENT)
        .map_err(|err| syn::Error::new_spanned(expr, format!("invalid inline `style`: {err}")))?;
    Ok(quote_spanned! {expr.span()=>
        {
            static __ZENUI_INLINE_STYLE: ::std::sync::OnceLock<
                ::std::boxed::Box<[#root::style::cascade::InlineDecl]>,
            > = ::std::sync::OnceLock::new();
            #root::style::cascade::InlineDecl::parse_css_cached(
                &__ZENUI_INLINE_STYLE,
                #text,
                #root::style::cascade::CapabilityMatrix::CURRENT,
            )
        }
    })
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
    /// 生成 `&'static Sheet` 的表达式（`Sheet::interned_lowered_class(...)`）。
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
    let spec_res = MACRO_DESIGN_SYSTEM.with(|ds| {
        ds.borrow_mut().lower_candidates_static_spec_validated(
            &refs,
            CapabilityMatrix::CURRENT,
            |tok| scoped || is_builtin_marker_class(tok),
        )
    });
    let spec = match spec_res {
        Ok(Ok(spec)) => spec,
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
    for tok in &spec.unknown {
        if is_builtin_marker_class(tok) {
            continue;
        }
        if scoped && !hooks.contains(tok) {
            hooks.push(tok.clone());
        }
    }

    let rule_tokens: Vec<TokenStream> = spec
        .rules
        .iter()
        .map(|rule| {
            let order = rule.rule_order;
            let selector = &rule.selector;
            let at_rules: Vec<TokenStream> = rule
                .at_rules
                .iter()
                .map(|(n, p)| quote! { (#n, #p) })
                .collect();
            let decls: Vec<TokenStream> = rule
                .decls
                .iter()
                .map(|(p, v, imp)| quote! { (#p, #v, #imp) })
                .collect();
            let label = match &rule.label {
                Some(l) => quote! { ::core::option::Option::Some(#l) },
                None => quote! { ::core::option::Option::None },
            };
            quote! {
                #root::style::cascade::StaticLoweredRule {
                    rule_order: #order,
                    selector: #selector,
                    at_rules: &[#(#at_rules),*],
                    decls: &[#(#decls),*],
                    label: #label,
                }
            }
        })
        .collect();

    let prop_tokens: Vec<TokenStream> = spec
        .properties
        .iter()
        .map(|prop| {
            let name = &prop.name;
            let descs: Vec<TokenStream> = prop
                .descriptors
                .iter()
                .map(|(k, v)| quote! { (#k, #v) })
                .collect();
            quote! {
                #root::style::cascade::StaticLoweredProperty {
                    name: #name,
                    descriptors: &[#(#descs),*],
                }
            }
        })
        .collect();

    let default_tokens: Vec<TokenStream> = spec
        .theme_defaults
        .iter()
        .map(|(k, v)| quote! { (#k, #v) })
        .collect();

    let sheet_expr = if spec.keyframes.is_empty() {
        quote! {
            {
                static __ZENUI_CLASS_SHEET: ::std::sync::OnceLock<
                    &'static #root::style::cascade::Sheet,
                > = ::std::sync::OnceLock::new();
                *__ZENUI_CLASS_SHEET.get_or_init(|| {
                    #root::style::cascade::Sheet::interned_lowered_class(
                        &[#(#tokens),*],
                        &[#(#rule_tokens),*],
                        &[#(#prop_tokens),*],
                        &[#(#default_tokens),*],
                    )
                })
            }
        }
    } else {
        let keyframe_tokens: Vec<TokenStream> = spec
            .keyframes
            .iter()
            .map(|kf| {
                let name = &kf.name;
                let stop_tokens: Vec<TokenStream> = kf
                    .stops
                    .iter()
                    .map(|stop| {
                        let offsets = &stop.offsets_bp;
                        let decls: Vec<TokenStream> = stop
                            .decls
                            .iter()
                            .map(|(p, v)| quote! { (#p, #v) })
                            .collect();
                        quote! {
                            #root::style::cascade::StaticLoweredKeyframeStop {
                                offsets_bp: &[#(#offsets),*],
                                decls: &[#(#decls),*],
                            }
                        }
                    })
                    .collect();
                quote! {
                    #root::style::cascade::StaticLoweredKeyframes {
                        name: #name,
                        stops: &[#(#stop_tokens),*],
                    }
                }
            })
            .collect();
        quote! {
            {
                static __ZENUI_CLASS_SHEET: ::std::sync::OnceLock<
                    &'static #root::style::cascade::Sheet,
                > = ::std::sync::OnceLock::new();
                *__ZENUI_CLASS_SHEET.get_or_init(|| {
                    #root::style::cascade::Sheet::interned_lowered_class_with_keyframes(
                        &[#(#tokens),*],
                        &[#(#rule_tokens),*],
                        &[#(#prop_tokens),*],
                        &[#(#keyframe_tokens),*],
                        &[#(#default_tokens),*],
                    )
                })
            }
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
