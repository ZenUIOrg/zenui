//! `class` 属性的编译期降级：统一走 Tailwind 4.3.5 + Cascade `Sheet` 单引擎。

use proc_macro2::{Span, TokenStream};
use quote::quote_spanned;
use syn::spanned::Spanned;

use super::{data_position, expression, literal_string};

/// `class` 属性的展开结果。
pub(crate) struct ClassLowering {
    /// 动态 `class={expr}` 表达式（供 intrinsic 经 `with_class_input` 与组件经 `.class(...)` 使用）。
    pub(crate) dynamic_expr: Option<TokenStream>,
    /// Tailwind 4.3.5 编译下沉后的 `&'static Sheet` 表达式（`Sheet::interned_compiled_blob(...)`）。
    pub(crate) compiled_sheet: Option<TokenStream>,
    /// 字面量里的全部 token，按书写顺序。
    pub(crate) tokens: Vec<String>,
    /// 需要 const 断言的 class hook。
    pub(crate) hooks: Vec<String>,
    /// class 表达式的 span。
    pub(crate) span: Span,
}

impl Default for ClassLowering {
    fn default() -> Self {
        Self {
            dynamic_expr: None,
            compiled_sheet: None,
            tokens: Vec::new(),
            hooks: Vec::new(),
            span: Span::call_site(),
        }
    }
}

/// 把 `class` 属性统一降级为编译期 `&'static Sheet` 或动态 `IntoClass` 表达式。
///
/// - 静态字符串字面量 `class="..."`：全部经 [`DesignSystem::zenui`] + [`CapabilityMatrix::CURRENT`]
///   编译下沉为 `Sheet::interned_compiled_blob(...)`，不再回落到任何旧封闭词表。
/// - 动态表达式 `class={expr}`：接受 `&'static Sheet`、`SheetRef`、`ClassInput`、
///   `Signal`/`Memo`/`Read` of `SheetRef`/`String`、`once(...)` 或无参闭包（降为 `memo(...)`）。
pub(crate) fn lower_class(
    attribute: &rstml::node::KeyedAttribute,
    root: &syn::Path,
    scoped: bool,
) -> syn::Result<ClassLowering> {
    let expr = expression(attribute)?;
    let span = expr.span();
    let Some(text) = literal_string(attribute) else {
        let value = data_position(expr, root)?;
        return Ok(ClassLowering {
            dynamic_expr: Some(quote_spanned! {span=> #value }),
            span,
            ..ClassLowering::default()
        });
    };
    let found = tokens_with_offsets(&text);
    let tokens: Vec<String> = found.iter().map(|(_, token)| (*token).to_owned()).collect();
    if tokens.is_empty() {
        return Ok(ClassLowering {
            span,
            ..ClassLowering::default()
        });
    }

    let lowered = crate::inline_style::lower_tailwind_class_sheet(
        &text, &found, &tokens, root, scoped, span,
    )?;
    Ok(ClassLowering {
        compiled_sheet: Some(lowered.sheet_expr),
        tokens,
        hooks: lowered.hooks,
        span,
        ..ClassLowering::default()
    })
}

/// 字面量里的 token 与各自的字符偏移。
pub(crate) fn tokens_with_offsets(text: &str) -> Vec<(usize, &str)> {
    let mut found = Vec::new();
    let mut start: Option<(usize, usize)> = None;
    for (character, (byte, symbol)) in text.char_indices().enumerate() {
        if symbol.is_whitespace() {
            if let Some((begin, begin_byte)) = start.take() {
                found.push((begin, &text[begin_byte..byte]));
            }
        } else if start.is_none() {
            start = Some((character, byte));
        }
    }
    if let Some((begin, begin_byte)) = start {
        found.push((begin, &text[begin_byte..]));
    }
    found
}
