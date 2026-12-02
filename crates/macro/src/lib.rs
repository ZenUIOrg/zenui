//! `view!` 与 `component` 的过程宏实现（Tier 1）。
//!
//! 宏只依赖 `zenui-style` 的编译期词表，生成宏根下的 `view::*`、`style::*`
//! 与根类型/函数（`MountPlan`、`MountError`、`MountResult`、`memo`、`once`）
//! 的绝对路径。默认宏根是 `::zenui` facade；内部 crate 用 `view! { root =
//! ::zenui_runtime; … }` 或 `#[component(root = ::zenui_runtime)]` 显式指定
//! 自己的根，不需要 `extern crate … as zenui` 别名。宏不依赖 runtime、view、
//! render、host 或 facade，也不在展开期执行用户代码；语法错误经 `syn::Error`
//! 变成编译错误，不产生运行时常量或全局状态。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

use proc_macro::TokenStream as TokenStream1;
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote, quote_spanned};
use rstml::node::{
    KVAttributeValue, KeyedAttributeValue, Node, NodeAttribute, NodeBlock, NodeElement,
};
use syn::parse::{Parse, ParseStream};
use syn::{Block, Expr, FnArg, ItemFn, Pat, ReturnType, Stmt, Type, spanned::Spanned};
use zenui_style::vocabulary::{AttrKey, EventKey, Intrinsic, Role};
use zenui_style::{Condition, Property, StyleDeclaration, StyleValue};

/// 把 `view!` 输入展开为挂载计划构造代码。
#[proc_macro]
pub fn view(input: TokenStream1) -> TokenStream1 {
    expand(input.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// 把带 `#[component]` 的函数展开为挂载入口。
#[proc_macro_attribute]
pub fn component(attribute: TokenStream1, item: TokenStream1) -> TokenStream1 {
    expand_component(attribute.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// 公共调用的默认宏根：facade 的绝对路径。
fn default_root() -> syn::Path {
    syn::parse_quote!(::zenui)
}

/// `view!` 的输入：可选的 `root = <path>;` 前缀与模板。
struct ViewInput {
    root: syn::Path,
    nodes: TokenStream,
}

impl Parse for ViewInput {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        Ok(Self {
            root: parse_view_root(input)?.unwrap_or_else(default_root),
            nodes: input.parse()?,
        })
    }
}

/// 解析 `root = <path>;` 前缀；没有前缀时返回 `None`，交给 rstml。
fn parse_view_root(input: ParseStream<'_>) -> syn::Result<Option<syn::Path>> {
    if !input.peek(syn::Ident) {
        return Ok(None);
    }
    let fork = input.fork();
    let ident: syn::Ident = fork.parse()?;
    if ident != "root" || !fork.peek(syn::Token![=]) {
        return Ok(None);
    }
    let _: syn::Ident = input.parse()?;
    let _: syn::Token![=] = input.parse()?;
    let path = input.parse::<syn::Path>().map_err(|error| {
        syn::Error::new(
            error.span(),
            "`root` expects a path, e.g. `root = ::zenui;`",
        )
    })?;
    if !input.peek(syn::Token![;]) {
        return Err(syn::Error::new(
            input.span(),
            "macro root configuration must end with `;` before the view body",
        ));
    }
    input.parse::<syn::Token![;]>()?;
    Ok(Some(path))
}

/// `#[component]` 的配置：空属性使用默认根，否则只接受 `root = <path>`。
struct ComponentOptions {
    root: syn::Path,
}

impl Parse for ComponentOptions {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        if input.is_empty() {
            return Ok(Self {
                root: default_root(),
            });
        }
        let ident: syn::Ident = input.parse().map_err(|error| {
            syn::Error::new(error.span(), "`#[component]` options are `root = <path>`")
        })?;
        if ident != "root" {
            return Err(syn::Error::new(
                ident.span(),
                format!(
                    "unknown `#[component]` option `{ident}`; only `root = <path>` is supported"
                ),
            ));
        }
        if !input.peek(syn::Token![=]) {
            return Err(syn::Error::new(
                ident.span(),
                "`root` expects `root = <path>`",
            ));
        }
        input.parse::<syn::Token![=]>()?;
        let path = input.parse::<syn::Path>().map_err(|error| {
            syn::Error::new(error.span(), "`root` expects a path, e.g. `root = ::zenui`")
        })?;
        if !input.is_empty() {
            return Err(input.error("unexpected tokens after `root = <path>`"));
        }
        Ok(Self { root: path })
    }
}

fn expand(input: TokenStream) -> syn::Result<TokenStream> {
    let ViewInput { root, nodes } = syn::parse2(input)?;
    let nodes = rstml::parse2(nodes)?;
    let nodes = nodes
        .iter()
        .map(|node| lower_node(node, &root))
        .collect::<syn::Result<Vec<_>>>()?;
    Ok(quote! {
        ::core::result::Result::Ok(#root::view::MountPlan::new(::std::vec![#(#nodes),*]))
    })
}

fn lower_node(node: &Node, root: &syn::Path) -> syn::Result<TokenStream> {
    match node {
        Node::Element(element) => lower_element(element, root),
        Node::Text(text) => {
            let literal = text.value_string();
            Ok(quote! { #root::view::text_static(#literal) })
        }
        Node::Block(NodeBlock::ValidBlock(block)) => lower_block(block, root),
        other => Err(syn::Error::new_spanned(
            other,
            "view! does not implement comments, doctypes, raw text or dynamic fragments",
        )),
    }
}

fn lower_block(block: &Block, root: &syn::Path) -> syn::Result<TokenStream> {
    let Some(expression) = single_expression(block)? else {
        return Err(syn::Error::new_spanned(
            block,
            "view! text content expects one expression",
        ));
    };
    match expression {
        Expr::Lit(literal) if matches!(literal.lit, syn::Lit::Str(_)) => {
            Ok(quote_spanned! {literal.span()=>
                #root::view::text_static(#literal)
            })
        }
        expression => {
            let value = data_position(expression, root)?;
            Ok(quote_spanned! {expression.span()=>
                #root::view::child(#value)
            })
        }
    }
}

fn single_expression(block: &Block) -> syn::Result<Option<&Expr>> {
    if block.stmts.len() != 1 {
        return Ok(None);
    }
    let syn::Stmt::Expr(expression, None) = &block.stmts[0] else {
        return Ok(None);
    };
    Ok(Some(expression))
}

fn lower_element(
    element: &NodeElement<rstml::Infallible>,
    root: &syn::Path,
) -> syn::Result<TokenStream> {
    let tag = element.name().to_string();
    match tag.as_str() {
        "Show" => lower_show(element, root),
        "For" => lower_for(element, root),
        _ if tag.chars().next().is_some_and(char::is_uppercase) => {
            lower_component(element, &tag, root)
        }
        _ => lower_intrinsic(element, &tag, root),
    }
}

fn lower_intrinsic(
    element: &NodeElement<rstml::Infallible>,
    tag: &str,
    root: &syn::Path,
) -> syn::Result<TokenStream> {
    // 小写标签只有词汇登记里的 intrinsic；`Show`/`For` 与组件已在分派前
    // 处理。未登记标签不再生成场景元素，而是指名报错。
    let intrinsic = Intrinsic::from_name(tag)
        .map_err(|error| syn::Error::new_spanned(element.name(), error.to_string()))?;
    let intrinsic_tokens = intrinsic_tokens(intrinsic, root);
    let mut attributes = Vec::new();
    let mut element_ref = None;
    let mut styles = Vec::new();
    let mut inline_styles = Vec::new();
    let mut class_seen = false;
    let mut style_names = Vec::new();
    let mut event_names = Vec::new();
    for attribute in element.attributes() {
        if let NodeAttribute::Attribute(attribute) = attribute {
            let key = attribute.key.to_string();
            // `ref` 不是数据属性：它绑定元素引用，不进入属性列表或快照属性。
            if key == "ref" {
                if element_ref.is_some() {
                    return Err(syn::Error::new_spanned(
                        &attribute.key,
                        "duplicate ref attribute",
                    ));
                }
                let expression = expression(attribute)?;
                if let Some(kind) = literal_kind(unbraced(expression)) {
                    return Err(syn::Error::new_spanned(
                        unbraced(expression),
                        format!("ref expects an ElementRef created in component setup, not {kind}"),
                    ));
                }
                element_ref = Some(quote_spanned! {expression.span()=> #expression });
                continue;
            }
            if key == "class" {
                if class_seen {
                    return Err(syn::Error::new_spanned(
                        &attribute.key,
                        "duplicate class attribute",
                    ));
                }
                class_seen = true;
                styles = lower_class(attribute)?;
                continue;
            }
            if key.starts_with("style:") {
                if style_names.contains(&key) {
                    return Err(syn::Error::new_spanned(
                        &attribute.key,
                        format!("duplicate style attribute `{key}`"),
                    ));
                }
                style_names.push(key.clone());
                inline_styles.push(lower_style(&key, attribute, root)?);
                continue;
            }
            if key.starts_with("on:") {
                if event_names.contains(&key) {
                    return Err(syn::Error::new_spanned(
                        &attribute.key,
                        format!("duplicate event handler `{key}`"),
                    ));
                }
                event_names.push(key);
            }
        }
        attributes.push(lower_attribute(attribute, root)?);
    }
    let children = element
        .children
        .iter()
        .map(|child| lower_node(child, root))
        .collect::<syn::Result<Vec<_>>>()?;
    // `ref={handle}` 选择带引用的构造器；没有引用时保持原有构造路径。
    let (plain, styled, element_ref) = match element_ref {
        Some(element_ref) => (
            quote! { intrinsic_element_with_ref },
            quote! { intrinsic_styled_element_with_ref },
            quote! { , #element_ref },
        ),
        None => (
            quote! { intrinsic_element },
            quote! { intrinsic_styled_element },
            quote! {},
        ),
    };
    if styles.is_empty() && inline_styles.is_empty() {
        return Ok(quote! {
            #root::view::#plain(
                #intrinsic_tokens #element_ref,
                ::std::vec![#(#attributes),*],
                ::std::vec![#(#children),*],
            )
        });
    }
    let declarations = styles
        .iter()
        .map(|declaration| declaration_tokens(declaration, root));
    Ok(quote! {
        #root::view::#styled(
            #intrinsic_tokens #element_ref,
            ::std::vec![#(#attributes),*],
            const { &[#(#declarations),*] },
            ::std::vec![#(#inline_styles),*],
            ::std::vec![#(#children),*],
        )
    })
}

/// intrinsic 枚举值到宏根路径的 token；展开只引用根下的路径。
fn intrinsic_tokens(intrinsic: Intrinsic, root: &syn::Path) -> TokenStream {
    let variant = match intrinsic {
        Intrinsic::View => quote! { View },
        Intrinsic::Form => quote! { Form },
        Intrinsic::Text => quote! { Text },
        Intrinsic::Button => quote! { Button },
        Intrinsic::Checkbox => quote! { Checkbox },
        Intrinsic::TextInput => quote! { TextInput },
        Intrinsic::Overlay => quote! { Overlay },
        Intrinsic::Icon => quote! { Icon },
        Intrinsic::Image => quote! { Image },
    };
    quote! { #root::style::vocabulary::Intrinsic::#variant }
}

/// 属性键枚举值到宏根路径的 token。
fn attr_key_tokens(key: AttrKey, root: &syn::Path) -> TokenStream {
    let variant = match key {
        AttrKey::Value => quote! { Value },
        AttrKey::Checked => quote! { Checked },
        AttrKey::Disabled => quote! { Disabled },
        AttrKey::Role => quote! { Role },
        AttrKey::Id => quote! { Id },
        AttrKey::Type => quote! { Type },
        AttrKey::Name => quote! { Name },
        AttrKey::Alt => quote! { Alt },
        AttrKey::Multiline => quote! { Multiline },
        AttrKey::Rows => quote! { Rows },
        AttrKey::Placeholder => quote! { Placeholder },
        AttrKey::Password => quote! { Password },
        AttrKey::MaxLength => quote! { MaxLength },
        AttrKey::TabIndex => quote! { TabIndex },
        AttrKey::AccessKey => quote! { AccessKey },
        AttrKey::Label => quote! { Label },
        AttrKey::Pressed => quote! { Pressed },
        AttrKey::Highlighted => quote! { Highlighted },
        AttrKey::Indeterminate => quote! { Indeterminate },
        AttrKey::Selected => quote! { Selected },
        AttrKey::MultiSelectable => quote! { MultiSelectable },
        AttrKey::Expanded => quote! { Expanded },
        AttrKey::ReadOnly => quote! { ReadOnly },
        AttrKey::Required => quote! { Required },
        AttrKey::Invalid => quote! { Invalid },
        AttrKey::ValueMin => quote! { ValueMin },
        AttrKey::ValueMax => quote! { ValueMax },
        AttrKey::ValueStep => quote! { ValueStep },
        AttrKey::Level => quote! { Level },
        AttrKey::Orientation => quote! { Orientation },
        AttrKey::LabelledBy => quote! { LabelledBy },
        AttrKey::DescribedBy => quote! { DescribedBy },
        AttrKey::Controls => quote! { Controls },
        AttrKey::ActiveDescendant => quote! { ActiveDescendant },
        AttrKey::Anchor => quote! { Anchor },
        AttrKey::Modal => quote! { Modal },
        AttrKey::Open => quote! { Open },
        AttrKey::Side => quote! { Side },
        AttrKey::Align => quote! { Align },
        AttrKey::Offset => quote! { Offset },
        AttrKey::Collision => quote! { Collision },
        AttrKey::AnchorX => quote! { AnchorX },
        AttrKey::AnchorY => quote! { AnchorY },
    };
    quote! { #root::style::vocabulary::AttrKey::#variant }
}

/// 把 `style:<property>` 降到对应的类型化构造器；属性名与字面量类型在展开期校验。
fn lower_style(
    key: &str,
    attribute: &rstml::node::KeyedAttribute,
    root: &syn::Path,
) -> syn::Result<TokenStream> {
    let (constructor, expected, example) = match key {
        "style:background" => (
            quote! { style_background },
            "a Color",
            "`Color::Token(ColorToken::Primary)` or `Color::Literal([r, g, b, a])`",
        ),
        "style:color" => (
            quote! { style_color },
            "a Color",
            "`Color::Token(ColorToken::Primary)` or `Color::Literal([r, g, b, a])`",
        ),
        "style:border-color" => (
            quote! { style_border_color },
            "a Color",
            "`Color::Token(ColorToken::Primary)` or `Color::Literal([r, g, b, a])`",
        ),
        "style:opacity" => (
            quote! { style_opacity },
            "an Opacity",
            "`Opacity::percent(50)`",
        ),
        "style:width" => (
            quote! { style_width },
            "a Length",
            "`px(12.0)` or `em(1.5)`",
        ),
        "style:height" => (
            quote! { style_height },
            "a Length",
            "`px(12.0)` or `em(1.5)`",
        ),
        other => {
            return Err(syn::Error::new_spanned(
                &attribute.key,
                format!("unsupported style property `{other}`"),
            ));
        }
    };
    let expression = unbraced(expression(attribute)?);
    reject_style_literal(key, expression, expected, example)?;
    let value = data_position(expression, root)?;
    Ok(quote_spanned! {expression.span()=>
        #root::view::#constructor(#value)
    })
}

/// 字面量无法转换成任何类型化样式值。这里给出自包含的展开期诊断，
/// 避免把 `Read`/`Into` 的内部 trait 错误与定义文件路径暴露给调用方。
fn reject_style_literal(
    key: &str,
    expression: &Expr,
    expected: &str,
    example: &str,
) -> syn::Result<()> {
    let Some(kind) = literal_kind(expression) else {
        return Ok(());
    };
    Err(syn::Error::new_spanned(
        expression,
        format!("{key} expects {expected}, not {kind}; use {example}"),
    ))
}

/// 识别字面量（含一元负号、括号与宏分组），返回面向用户的字面量种类。
fn literal_kind(expression: &Expr) -> Option<&'static str> {
    match expression {
        Expr::Lit(literal) => Some(match &literal.lit {
            syn::Lit::Str(_) => "a string literal",
            syn::Lit::ByteStr(_) => "a byte string literal",
            syn::Lit::CStr(_) => "a C string literal",
            syn::Lit::Byte(_) => "a byte literal",
            syn::Lit::Char(_) => "a character literal",
            syn::Lit::Int(_) => "an integer literal",
            syn::Lit::Float(_) => "a float literal",
            syn::Lit::Bool(_) => "a boolean literal",
            _ => "a literal",
        }),
        Expr::Paren(paren) => literal_kind(&paren.expr),
        Expr::Group(group) => literal_kind(&group.expr),
        Expr::Unary(unary) if matches!(unary.op, syn::UnOp::Neg(_)) => literal_kind(&unary.expr),
        _ => None,
    }
}

/// `style:width={value}` 的块表达式只包一层；直接传递内层表达式，
/// 避免生成代码触发 `unused_braces`。
fn unbraced(expression: &Expr) -> &Expr {
    if let Expr::Block(block) = expression
        && let [syn::Stmt::Expr(inner, None)] = block.block.stmts.as_slice()
    {
        inner
    } else {
        expression
    }
}

/// 把 `class="..."` 字面量解析成类型化声明；不是字面量时给出定位到表达式的错误。
fn lower_class(attribute: &rstml::node::KeyedAttribute) -> syn::Result<Vec<StyleDeclaration>> {
    let span = expression(attribute)?.span();
    let Some(text) = literal_string(attribute) else {
        return Err(syn::Error::new(span, "class must be a string literal"));
    };
    zenui_style::parse_class_literal(&text).map_err(|errors| class_errors(span, &text, &errors))
}

/// 字面量里的全部坏 token 合成一条诊断，保持它们在字面量中的顺序。
/// 所有消息共享同一个字面量 span；表达式位置的 `view!` 不能展开成多条
/// 并列的 `compile_error!`，否则后续 token 会被当成宏展开的一部分解析。
fn class_errors(span: Span, text: &str, errors: &[zenui_style::ClassError]) -> syn::Error {
    let message = errors
        .iter()
        .map(class_error_message)
        .collect::<Vec<_>>()
        .join("\n");
    syn::Error::new(span, format!("{message}\n{}", class_snippet(text, errors)))
}

fn class_error_message(error: &zenui_style::ClassError) -> String {
    format!(
        "{} `{}` at 0-based character offset {} in the class string",
        error.message(),
        error.token(),
        error.offset()
    )
}

/// 在诊断文本里重复 class 原文，并用 `^` 标出全部坏 token。
///
/// 稳定的 `proc_macro` 没有字面量子范围 span，源码下划线只能覆盖整个字面量；
/// 这里是 token 级定位的呈现层补充，不虚构 proc_macro span。
fn class_snippet(text: &str, errors: &[zenui_style::ClassError]) -> String {
    let characters: Vec<char> = text.chars().collect();
    let mut marks = vec![' '; characters.len()];
    for error in errors {
        let start = error.offset().min(characters.len());
        let end = (error.offset() + error.token().chars().count()).min(characters.len());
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
    format!("  {}\n  {}", display.trim_end(), caret.trim_end())
}

fn declaration_tokens(declaration: &StyleDeclaration, root: &syn::Path) -> TokenStream {
    let property = property_tokens(declaration.property());
    let value = style_value_tokens(declaration.value(), root);
    let condition = condition_tokens(declaration.condition(), root);
    quote! {
        #root::style::StyleDeclaration::new(
            #root::style::Property::#property,
            #value,
            #condition,
        )
    }
}

fn condition_tokens(condition: Condition, root: &syn::Path) -> TokenStream {
    match condition {
        Condition::Base => quote! { #root::style::Condition::Base },
        Condition::Dark => quote! { #root::style::Condition::Dark },
        Condition::Hover => quote! { #root::style::Condition::Hover },
        Condition::Focus => quote! { #root::style::Condition::Focus },
        Condition::FocusVisible => quote! { #root::style::Condition::FocusVisible },
        Condition::Active => quote! { #root::style::Condition::Active },
        Condition::Disabled => quote! { #root::style::Condition::Disabled },
        Condition::Checked => quote! { #root::style::Condition::Checked },
        Condition::AriaPressed => quote! { #root::style::Condition::AriaPressed },
        Condition::DragOver => quote! { #root::style::Condition::DragOver },
        Condition::Selected => quote! { #root::style::Condition::Selected },
        Condition::Open => quote! { #root::style::Condition::Open },
        Condition::Highlighted => quote! { #root::style::Condition::Highlighted },
        Condition::Placeholder => quote! { #root::style::Condition::Placeholder },
        Condition::ReadOnly => quote! { #root::style::Condition::ReadOnly },
        Condition::Indeterminate => quote! { #root::style::Condition::Indeterminate },
        Condition::Invalid => quote! { #root::style::Condition::Invalid },
        Condition::ViewportWidth(bp) => {
            let bp = breakpoint_tokens(bp);
            quote! { #root::style::Condition::ViewportWidth(#root::style::Breakpoint::#bp) }
        }
        Condition::ViewportHeight(bp) => {
            let bp = breakpoint_tokens(bp);
            quote! { #root::style::Condition::ViewportHeight(#root::style::Breakpoint::#bp) }
        }
        Condition::ContainerWidth(bp) => {
            let bp = breakpoint_tokens(bp);
            quote! { #root::style::Condition::ContainerWidth(#root::style::Breakpoint::#bp) }
        }
        Condition::ContainerHeight(bp) => {
            let bp = breakpoint_tokens(bp);
            quote! { #root::style::Condition::ContainerHeight(#root::style::Breakpoint::#bp) }
        }
    }
}

fn breakpoint_tokens(breakpoint: zenui_style::Breakpoint) -> TokenStream {
    match breakpoint {
        zenui_style::Breakpoint::Small => quote! { Small },
        zenui_style::Breakpoint::Medium => quote! { Medium },
        zenui_style::Breakpoint::Large => quote! { Large },
        zenui_style::Breakpoint::XLarge => quote! { XLarge },
    }
}

fn property_tokens(property: Property) -> TokenStream {
    match property {
        Property::PaddingX => quote! { PaddingX },
        Property::PaddingY => quote! { PaddingY },
        Property::PaddingTop => quote! { PaddingTop },
        Property::PaddingRight => quote! { PaddingRight },
        Property::PaddingBottom => quote! { PaddingBottom },
        Property::PaddingLeft => quote! { PaddingLeft },
        Property::Gap => quote! { Gap },
        Property::RowGap => quote! { RowGap },
        Property::ColumnGap => quote! { ColumnGap },
        Property::Display => quote! { Display },
        Property::GridTemplateColumns => quote! { GridTemplateColumns },
        Property::GridTemplateRows => quote! { GridTemplateRows },
        Property::GridAutoColumns => quote! { GridAutoColumns },
        Property::GridAutoRows => quote! { GridAutoRows },
        Property::GridAutoFlow => quote! { GridAutoFlow },
        Property::GridColumn => quote! { GridColumn },
        Property::GridRow => quote! { GridRow },
        Property::FlexDirection => quote! { FlexDirection },
        Property::FlexWrap => quote! { FlexWrap },
        Property::AlignItems => quote! { AlignItems },
        Property::AlignSelf => quote! { AlignSelf },
        Property::JustifyContent => quote! { JustifyContent },
        Property::Width => quote! { Width },
        Property::Height => quote! { Height },
        Property::MinWidth => quote! { MinWidth },
        Property::MinHeight => quote! { MinHeight },
        Property::MaxWidth => quote! { MaxWidth },
        Property::MaxHeight => quote! { MaxHeight },
        Property::Position => quote! { Position },
        Property::OverflowX => quote! { OverflowX },
        Property::OverflowY => quote! { OverflowY },
        Property::ScrollbarWidth => quote! { ScrollbarWidth },
        Property::InsetTop => quote! { InsetTop },
        Property::InsetRight => quote! { InsetRight },
        Property::InsetBottom => quote! { InsetBottom },
        Property::InsetLeft => quote! { InsetLeft },
        Property::AspectRatio => quote! { AspectRatio },
        Property::FlexGrow => quote! { FlexGrow },
        Property::ZIndex => quote! { ZIndex },
        Property::Background => quote! { Background },
        Property::TextColor => quote! { TextColor },
        Property::BorderColor => quote! { BorderColor },
        Property::BorderWidth => quote! { BorderWidth },
        Property::BorderTop => quote! { BorderTop },
        Property::BorderRight => quote! { BorderRight },
        Property::BorderBottom => quote! { BorderBottom },
        Property::BorderLeft => quote! { BorderLeft },
        Property::BorderStyle => quote! { BorderStyle },
        Property::OutlineWidth => quote! { OutlineWidth },
        Property::OutlineColor => quote! { OutlineColor },
        Property::OutlineOffset => quote! { OutlineOffset },
        Property::OutlineRadius => quote! { OutlineRadius },
        Property::Radius => quote! { Radius },
        Property::Opacity => quote! { Opacity },
        Property::FontSize => quote! { FontSize },
        Property::FontWeight => quote! { FontWeight },
        Property::LineHeight => quote! { LineHeight },
        Property::TextAlign => quote! { TextAlign },
        Property::TextDecoration => quote! { TextDecoration },
        Property::TextOverflow => quote! { TextOverflow },
        Property::LineClamp => quote! { LineClamp },
        Property::LetterSpacing => quote! { LetterSpacing },
        Property::WordBreak => quote! { WordBreak },
        Property::TextWrap => quote! { TextWrap },
        Property::OverflowWrap => quote! { OverflowWrap },
        Property::MirrorInRtl => quote! { MirrorInRtl },
        Property::IconStroke => quote! { IconStroke },
        Property::ObjectFit => quote! { ObjectFit },
        Property::ObjectPositionX => quote! { ObjectPositionX },
        Property::ObjectPositionY => quote! { ObjectPositionY },
        Property::Container => quote! { Container },
        Property::Cursor => quote! { Cursor },
        Property::Shadow => quote! { Shadow },
        Property::Transform => quote! { Transform },
        Property::Transition => quote! { Transition },
    }
}

/// 枚举值到同名 token 标识符的映射；所有列出的变体名与 token 名一致。
macro_rules! variant_tokens {
    ($value:expr, $ty:path, $($variant:ident),+ $(,)?) => {
        match $value {
            $(<$ty>::$variant => quote! { $variant },)+
        }
    };
}

/// 网格模板到同值构造调用；`const` 块里可求值。
fn grid_template_tokens(template: zenui_style::GridTemplate, root: &syn::Path) -> TokenStream {
    match template {
        zenui_style::GridTemplate::None => quote! { #root::style::GridTemplate::none() },
        zenui_style::GridTemplate::Single(track) => {
            let track = grid_track_tokens(track, root);
            quote! { #root::style::GridTemplate::single(#track) }
        }
        zenui_style::GridTemplate::Repeat { count, track } => {
            let track = grid_track_tokens(track, root);
            quote! { #root::style::GridTemplate::repeat(#count, #track) }
        }
    }
}

/// 网格轨道尺寸到同值枚举构造；`const` 块里可求值。
fn grid_track_tokens(track: zenui_style::GridTrack, root: &syn::Path) -> TokenStream {
    match track {
        zenui_style::GridTrack::Auto => quote! { #root::style::GridTrack::Auto },
        zenui_style::GridTrack::MinContent => quote! { #root::style::GridTrack::MinContent },
        zenui_style::GridTrack::MaxContent => quote! { #root::style::GridTrack::MaxContent },
        zenui_style::GridTrack::Fixed(points) => {
            quote! { #root::style::GridTrack::Fixed(#points) }
        }
        zenui_style::GridTrack::Fraction(fraction) => {
            quote! { #root::style::GridTrack::Fraction(#fraction) }
        }
    }
}

fn style_value_tokens(value: StyleValue, root: &syn::Path) -> TokenStream {
    match value {
        StyleValue::Points(points) => quote! { #root::style::StyleValue::Points(#points) },
        StyleValue::Row => quote! { #root::style::StyleValue::Row },
        StyleValue::Column => quote! { #root::style::StyleValue::Column },
        StyleValue::Wrap => quote! { #root::style::StyleValue::Wrap },
        StyleValue::CenterItems => quote! { #root::style::StyleValue::CenterItems },
        StyleValue::SpaceBetween => quote! { #root::style::StyleValue::SpaceBetween },
        StyleValue::FullWidth => quote! { #root::style::StyleValue::FullWidth },
        StyleValue::FullHeight => quote! { #root::style::StyleValue::FullHeight },
        StyleValue::Display(display) => {
            let display = variant_tokens!(display, zenui_style::Display, Flex, Grid);
            quote! { #root::style::StyleValue::Display(#root::style::Display::#display) }
        }
        StyleValue::GridTemplate(template) => {
            let template = grid_template_tokens(template, root);
            quote! { #root::style::StyleValue::GridTemplate(#template) }
        }
        StyleValue::GridTrack(track) => {
            let track = grid_track_tokens(track, root);
            quote! { #root::style::StyleValue::GridTrack(#track) }
        }
        StyleValue::GridAutoFlow(flow) => {
            let flow = variant_tokens!(
                flow,
                zenui_style::GridAutoFlow,
                Row,
                Column,
                RowDense,
                ColumnDense
            );
            quote! {
                #root::style::StyleValue::GridAutoFlow(#root::style::GridAutoFlow::#flow)
            }
        }
        StyleValue::GridSpan(span) => {
            let span = match span {
                zenui_style::GridSpan::Tracks(tracks) => {
                    quote! { #root::style::GridSpan::Tracks(#tracks) }
                }
                zenui_style::GridSpan::Full => quote! { #root::style::GridSpan::Full },
            };
            quote! { #root::style::StyleValue::GridSpan(#span) }
        }
        StyleValue::Position(position) => {
            let position = position_tokens(position);
            quote! { #root::style::StyleValue::Position(#root::style::Position::#position) }
        }
        StyleValue::ZIndex(layer) => {
            quote! { #root::style::StyleValue::ZIndex(#layer) }
        }
        StyleValue::Overflow(overflow) => {
            let overflow = variant_tokens!(
                overflow,
                zenui_style::Overflow,
                Visible,
                Hidden,
                Scroll,
                Auto
            );
            quote! { ::zenui::style::StyleValue::Overflow(::zenui::style::Overflow::#overflow) }
        }
        StyleValue::AspectRatio(ratio) => {
            let numerator = ratio.numerator();
            let denominator = ratio.denominator();
            quote! {
                #root::style::StyleValue::AspectRatio(
                    #root::style::AspectRatio::new(#numerator, #denominator)
                )
            }
        }
        StyleValue::Grow => quote! { #root::style::StyleValue::Grow },
        StyleValue::Color(color) => {
            let color = color_tokens(color, root);
            quote! { #root::style::StyleValue::Color(#color) }
        }
        StyleValue::Length(length) => {
            let fixed = length.fixed();
            let unit = length_unit_tokens(length.unit());
            quote! {
                #root::style::StyleValue::Length(
                    #root::style::Length::from_fixed(
                        #fixed,
                        #root::style::LengthUnit::#unit,
                    )
                )
            }
        }
        StyleValue::Opacity(percent) => {
            quote! { #root::style::StyleValue::Opacity(#percent) }
        }
        StyleValue::Weight(weight) => {
            quote! { #root::style::StyleValue::Weight(#weight) }
        }
        StyleValue::Token(token) => {
            let token = token_tokens(token, root);
            quote! { #root::style::StyleValue::Token(#token) }
        }
        StyleValue::Radius(radius) => {
            let value = match radius {
                zenui_style::token::RadiusValue::Points(points) => {
                    quote! { #root::style::token::RadiusValue::Points(#points) }
                }
                zenui_style::token::RadiusValue::Full => {
                    quote! { #root::style::token::RadiusValue::Full }
                }
            };
            quote! { #root::style::StyleValue::Radius(#value) }
        }
        StyleValue::LineHeight(line) => {
            let fixed = line.fixed();
            quote! {
                #root::style::StyleValue::LineHeight(
                    #root::style::token::LineHeight::from_fixed(#fixed)
                )
            }
        }
        StyleValue::AlignSelf(value) => {
            let value = align_self_tokens(value);
            quote! { #root::style::StyleValue::AlignSelf(#root::style::AlignSelf::#value) }
        }
        StyleValue::TextAlign(value) => {
            let value = text_align_tokens(value);
            quote! { #root::style::StyleValue::TextAlign(#root::style::TextAlign::#value) }
        }
        StyleValue::TextDecoration(value) => {
            let value = variant_tokens!(
                value,
                zenui_style::TextDecoration,
                None,
                Underline,
                LineThrough
            );
            quote! {
                #root::style::StyleValue::TextDecoration(#root::style::TextDecoration::#value)
            }
        }
        StyleValue::TextOverflow(value) => {
            let value = variant_tokens!(value, zenui_style::TextOverflow, Clip, Ellipsis);
            quote! {
                #root::style::StyleValue::TextOverflow(#root::style::TextOverflow::#value)
            }
        }
        StyleValue::LineClamp(lines) => {
            quote! { #root::style::StyleValue::LineClamp(#lines) }
        }
        StyleValue::LetterSpacing(value) => {
            let fixed = value.fixed();
            quote! {
                #root::style::StyleValue::LetterSpacing(
                    #root::style::LetterSpacing::from_fixed(#fixed)
                )
            }
        }
        StyleValue::WordBreak(value) => {
            let value = variant_tokens!(value, zenui_style::WordBreak, Normal, BreakAll, KeepAll);
            quote! { #root::style::StyleValue::WordBreak(#root::style::WordBreak::#value) }
        }
        StyleValue::TextWrap(value) => {
            let value = variant_tokens!(value, zenui_style::TextWrapMode, Wrap, NoWrap);
            quote! {
                #root::style::StyleValue::TextWrap(#root::style::TextWrapMode::#value)
            }
        }
        StyleValue::OverflowWrap(value) => {
            let value = variant_tokens!(
                value,
                zenui_style::OverflowWrap,
                Normal,
                BreakWord,
                Anywhere
            );
            quote! {
                #root::style::StyleValue::OverflowWrap(#root::style::OverflowWrap::#value)
            }
        }
        StyleValue::BorderStyle(value) => {
            let value = border_style_tokens(value);
            quote! { #root::style::StyleValue::BorderStyle(#root::style::BorderStyle::#value) }
        }
        StyleValue::MirrorInRtl => quote! { #root::style::StyleValue::MirrorInRtl },
        StyleValue::ObjectFit(value) => {
            let value = variant_tokens!(
                value,
                zenui_style::ObjectFit,
                Contain,
                Cover,
                Fill,
                None,
                ScaleDown
            );
            quote! { #root::style::StyleValue::ObjectFit(#root::style::ObjectFit::#value) }
        }
        StyleValue::ImageAlignX(value) => {
            let value = variant_tokens!(
                value,
                zenui_style::ImageAlignX,
                Start,
                Center,
                End,
                Left,
                Right
            );
            quote! { #root::style::StyleValue::ImageAlignX(#root::style::ImageAlignX::#value) }
        }
        StyleValue::ImageAlignY(value) => {
            let value = variant_tokens!(value, zenui_style::ImageAlignY, Start, Center, End);
            quote! { #root::style::StyleValue::ImageAlignY(#root::style::ImageAlignY::#value) }
        }
        StyleValue::Container(value) => {
            let value = variant_tokens!(value, zenui_style::ContainerType, InlineSize, Size);
            quote! { #root::style::StyleValue::Container(#root::style::ContainerType::#value) }
        }
        StyleValue::Cursor(value) => {
            let value = cursor_tokens(value);
            quote! { #root::style::StyleValue::Cursor(#root::style::Cursor::#value) }
        }
        StyleValue::Shadow(value) => {
            let offset_x = value.offset_x();
            let offset_y = value.offset_y();
            let blur = value.blur();
            let spread = value.spread();
            let color = color_token_tokens(value.color(), root);
            quote! {
                #root::style::StyleValue::Shadow(
                    #root::style::token::ShadowValue::new(
                        #offset_x,
                        #offset_y,
                        #blur,
                        #spread,
                        #color,
                    )
                )
            }
        }
        StyleValue::Transform(value) => {
            let translate_x = (value.translate_x() * 64.0).round() as i32;
            let translate_y = (value.translate_y() * 64.0).round() as i32;
            let scale_x = (value.scale_x() * 1_000.0).round() as i16;
            let scale_y = (value.scale_y() * 1_000.0).round() as i16;
            let rotate = (value.rotate_degrees() * 64.0).round() as i32;
            quote! {
                #root::style::StyleValue::Transform(
                    #root::style::PaintTransform::from_fixed(
                        #translate_x,
                        #translate_y,
                        #scale_x,
                        #scale_y,
                        #rotate,
                    )
                )
            }
        }
        StyleValue::Transition(value) => {
            let duration = variant_tokens!(
                value.duration(),
                zenui_style::token::MotionDurationToken,
                Instant,
                Fast,
                Normal,
                Slow
            );
            let easing = variant_tokens!(
                value.easing(),
                zenui_style::token::MotionEasingToken,
                Standard,
                Decelerate,
                Accelerate
            );
            quote! {
                #root::style::StyleValue::Transition(
                    #root::style::Transition::new(
                        #root::style::token::MotionDurationToken::#duration,
                        #root::style::token::MotionEasingToken::#easing,
                    )
                )
            }
        }
    }
}

/// 颜色来源 token 的标识符路径；class 词表只产生主题 token 引用。
fn color_token_tokens(color: zenui_style::token::ColorToken, root: &syn::Path) -> TokenStream {
    let variant = format_ident!("{color:?}");
    quote! { #root::style::token::ColorToken::#variant }
}

fn cursor_tokens(value: zenui_style::Cursor) -> TokenStream {
    variant_tokens!(
        value,
        zenui_style::Cursor,
        Default,
        Text,
        Pointer,
        Grab,
        Grabbing,
        ResizeHorizontal,
        ResizeVertical,
        NotAllowed,
    )
}

fn position_tokens(value: zenui_style::Position) -> TokenStream {
    variant_tokens!(value, zenui_style::Position, Static, Relative, Absolute)
}

fn align_self_tokens(value: zenui_style::AlignSelf) -> TokenStream {
    variant_tokens!(value, zenui_style::AlignSelf, Start, Center, End, Stretch)
}

fn text_align_tokens(value: zenui_style::TextAlign) -> TokenStream {
    variant_tokens!(
        value,
        zenui_style::TextAlign,
        Start,
        Left,
        Center,
        Right,
        End
    )
}

fn border_style_tokens(value: zenui_style::BorderStyle) -> TokenStream {
    variant_tokens!(value, zenui_style::BorderStyle, Solid, None)
}

/// class 词表只产生布局、绘制、排版与层叠 token；其它类别不经过宏展开。
///
/// 类别枚举与变体名来自 token 类型派生的 `Debug`；生成的路径写回
/// 配置宏根的 `style::token`，因此重命名 token 变体会让宏展开在编译期失败，而
/// 不是静默生成旧名称。
fn token_tokens(token: zenui_style::token::TokenId, root: &syn::Path) -> TokenStream {
    use zenui_style::token::TokenId;
    let (category, variant) = match token {
        TokenId::Color(token) => ("ColorToken", format!("{token:?}")),
        TokenId::Spacing(token) => ("SpacingToken", format!("{token:?}")),
        TokenId::Radius(token) => ("RadiusToken", format!("{token:?}")),
        TokenId::FontSize(token) => ("FontSizeToken", format!("{token:?}")),
        TokenId::FontWeight(token) => ("FontWeightToken", format!("{token:?}")),
        TokenId::LineHeight(token) => ("LineHeightToken", format!("{token:?}")),
        TokenId::LetterSpacing(token) => ("LetterSpacingToken", format!("{token:?}")),
        TokenId::BorderWidth(token) => ("BorderWidthToken", format!("{token:?}")),
        TokenId::Shadow(token) => ("ShadowToken", format!("{token:?}")),
        TokenId::MotionDuration(token) => ("MotionDurationToken", format!("{token:?}")),
        TokenId::MotionEasing(token) => ("MotionEasingToken", format!("{token:?}")),
        TokenId::ZLayer(token) => ("ZLayerToken", format!("{token:?}")),
        TokenId::ScrollbarWidth(token) => ("ScrollbarWidthToken", format!("{token:?}")),
        TokenId::Breakpoint(token) => ("BreakpointToken", format!("{token:?}")),
    };
    let variant_of_id = category
        .strip_suffix("Token")
        .expect("every token category ends in Token");
    let variant_of_id = format_ident!("{variant_of_id}");
    let category = format_ident!("{category}");
    let variant = format_ident!("{variant}");
    quote! {
        #root::style::token::TokenId::#variant_of_id(
            #root::style::token::#category::#variant
        )
    }
}

fn length_unit_tokens(unit: zenui_style::LengthUnit) -> TokenStream {
    match unit {
        zenui_style::LengthUnit::Points => quote! { Points },
        zenui_style::LengthUnit::Em => quote! { Em },
    }
}

fn color_tokens(color: zenui_style::Color, root: &syn::Path) -> TokenStream {
    match color {
        zenui_style::Color::Token(token) => {
            // ColorToken 的派发 Debug 名就是变体名；重命名会让生成的代码
            // 引用不存在的变体而在编译期失败。
            let variant = format_ident!("{token:?}");
            quote! {
                #root::style::Color::Token(#root::style::token::ColorToken::#variant)
            }
        }
        zenui_style::Color::Literal(bytes) => {
            let [red, green, blue, alpha] = bytes;
            quote! { #root::style::Color::Literal([#red, #green, #blue, #alpha]) }
        }
    }
}

fn lower_attribute(attribute: &NodeAttribute, root: &syn::Path) -> syn::Result<TokenStream> {
    let NodeAttribute::Attribute(attribute) = attribute else {
        return Err(syn::Error::new_spanned(
            attribute,
            "view! does not implement spread attributes",
        ));
    };
    let key = attribute.key.to_string();
    if let Some(event) = key.strip_prefix("on:") {
        // `on:` 属于属性语法，不进事件键；登记校验只接受名字，事件名到
        // 构造器与参数形状的分派仍在下面按既有规则进行。
        EventKey::from_name(event)
            .map_err(|error| syn::Error::new_spanned(&attribute.key, error.to_string()))?;
        let expression = expression(attribute)?;
        let param = closure_param(expression);
        let constructor = match event {
            "click" if closure_arity(expression) == Some(0) => quote! { on_click0 },
            "click" => quote! { on_click },
            "click_capture" => quote! { on_click_capture },
            "click_bubble" => quote! { on_click_bubble },
            "dblclick" => quote! { on_dblclick },
            "contextmenu" => quote! { on_contextmenu },
            "contextmenu_capture" => quote! { on_contextmenu_capture },
            "contextmenu_bubble" => quote! { on_contextmenu_bubble },
            "input" if matches!(&param, Some(Param::Value(name)) if name == "String") => {
                quote! { on_input_string }
            }
            "input" => quote! { on_input },
            "change" if matches!(&param, Some(Param::Value(name)) if name == "bool") => {
                quote! { on_change_bool }
            }
            "change" => quote! { on_change },
            "submit" => quote! { on_submit },
            "keydown" => quote! { on_keydown },
            "keydown_capture" => quote! { on_keydown_capture },
            "keydown_bubble" => quote! { on_keydown_bubble },
            "focus" if matches!(&param, Some(Param::Value(name)) if name == "FocusEvent") => {
                quote! { on_focus_value }
            }
            "focus" => quote! { on_focus },
            "blur" if matches!(&param, Some(Param::Value(name)) if name == "BlurEvent") => {
                quote! { on_blur_value }
            }
            "blur" => quote! { on_blur },
            "compositionstart" if matches!(&param, Some(Param::Value(name)) if name == "CompositionEvent") =>
            {
                quote! { on_composition_start_value }
            }
            "compositionstart" => quote! { on_composition_start },
            "compositionupdate" if matches!(&param, Some(Param::Value(name)) if name == "CompositionEvent") =>
            {
                quote! { on_composition_update_value }
            }
            "compositionupdate" => quote! { on_composition_update },
            "compositionend" if matches!(&param, Some(Param::Value(name)) if name == "CompositionEvent") =>
            {
                quote! { on_composition_end_value }
            }
            "compositionend" => quote! { on_composition_end },
            "compositioncancel" if matches!(&param, Some(Param::Value(name)) if name == "CompositionEvent") =>
            {
                quote! { on_composition_cancel_value }
            }
            "compositioncancel" => quote! { on_composition_cancel },
            "tap" => quote! { on_tap },
            "longpress" => quote! { on_long_press },
            "panstart" => quote! { on_pan_start },
            "panmove" => quote! { on_pan_move },
            "panend" => quote! { on_pan_end },
            "pancancel" => quote! { on_pan_cancel },
            "pinchstart" => quote! { on_pinch_start },
            "pinchmove" => quote! { on_pinch_move },
            "pinchend" => quote! { on_pinch_end },
            "pinchcancel" => quote! { on_pinch_cancel },
            // 指针与滚轮构造器名由事件名机械派生：`pointerdown` →
            // `on_pointer_down`，`wheel_capture` → `on_wheel_capture`。
            other if other.starts_with("pointer") => {
                let constructor = format_ident!("on_{}", other.replacen("pointer", "pointer_", 1));
                quote! { #constructor }
            }
            other if other.starts_with("wheel") => {
                let constructor = format_ident!("on_{other}");
                quote! { #constructor }
            }
            other => {
                return Err(syn::Error::new_spanned(
                    &attribute.key,
                    format!("unsupported event `{other}`"),
                ));
            }
        };
        // 零参数处理器按实际事件类型包装；包装后的闭包仍只在事件派发时调用
        // 用户闭包，且不能 consume/prevent_default。`on:click` 使用专门的
        // `on_click0`，其余事件槽在这里包一层 `&mut Payload`。
        let zero_argument = closure_arity(expression) == Some(0) && event != "click";
        // 按值 payload 的兼容适配器已废弃（按值副本无法传播 flow）；
        // `view!` 的兼容写法继续可用，因此只在它们上面局部压制废弃警告。
        let value_adapter = match (&event, &param) {
            (&"focus", Some(Param::Value(name))) => name == "FocusEvent",
            (&"blur", Some(Param::Value(name))) => name == "BlurEvent",
            (
                &"compositionstart" | &"compositionupdate" | &"compositionend"
                | &"compositioncancel",
                Some(Param::Value(name)),
            ) => name == "CompositionEvent",
            _ => false,
        };
        let call = if zero_argument {
            let payload = event_payload(event, root);
            quote! {{
                let mut zenui_zero_argument = #expression;
                #root::view::#constructor(move |_event: &mut #payload| zenui_zero_argument())
            }}
        } else {
            quote! { #root::view::#constructor(#expression) }
        };
        return Ok(if value_adapter {
            quote_spanned! {expression.span()=>
                {
                    #[allow(deprecated)]
                    let zenui_event_attr = #call;
                    zenui_event_attr
                }
            }
        } else {
            quote_spanned! {expression.span()=> #call }
        });
    }
    // 其余键必须是词汇登记里的数据/语义属性；`class` 与 `style:*` 已在
    // 调用方分流，不会到达这里。
    let attr_key = match AttrKey::from_name(&key) {
        Ok(key) => key,
        // 未登记的 `aria:*` 给出迁移指引，而不是把它当成普通未知属性。
        Err(_) if key.starts_with("aria:") => {
            return Err(syn::Error::new_spanned(
                &attribute.key,
                aria_name_error(&key),
            ));
        }
        Err(error) => {
            return Err(syn::Error::new_spanned(&attribute.key, error.to_string()));
        }
    };
    // 角色与状态/名称等语义键使用独立的类型化值形状；数据键继续走
    // `keyed_attr`，其源码拼写保留在快照属性列表里。
    if attr_key == AttrKey::Role {
        return lower_role(attribute, root);
    }
    if attr_key.is_semantic() {
        return lower_semantic(attribute, attr_key, root);
    }
    let key_tokens = attr_key_tokens(attr_key, root);
    match literal_string(attribute) {
        Some(string) => Ok(quote! { #root::view::keyed_attr(#key, #key_tokens, #string) }),
        None => {
            let expression = expression(attribute)?;
            if let Some(literal) = bool_literal(expression) {
                // 布尔字面量是字面量数据位；显式 once 保留“快照”语义，
                // 变量/表达式仍必须自己选择 once 或读句柄。
                return Ok(quote_spanned! {literal.span()=>
                    #root::view::keyed_attr(#key, #key_tokens, #root::once(#literal))
                });
            }
            let value = if closure_sugar_attribute(attr_key) {
                data_position(expression, root)?
            } else {
                quote! { #expression }
            };
            Ok(quote_spanned! {expression.span()=>
                #root::view::keyed_attr(#key, #key_tokens, #value)
            })
        }
    }
}

/// 未登记 `aria:*` 的迁移诊断：已知的 ARIA 拼写只有名称与按下状态，
/// 其余语义使用不带前缀的类型化键。
fn aria_name_error(key: &str) -> String {
    format!(
        "unknown aria attribute `{key}`; only `aria:label` and `aria:pressed` map to typed semantics, other state uses typed keys such as `selected`, `expanded` or `level`"
    )
}

/// `role` 的字面量值：直接字符串字面量或单表达式块里的字符串字面量。
fn role_literal(attribute: &rstml::node::KeyedAttribute) -> Option<String> {
    if let Some(literal) = literal_string(attribute) {
        return Some(literal);
    }
    match unbraced(expression(attribute).ok()?) {
        Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(string),
            ..
        }) => Some(string.value()),
        _ => None,
    }
}

/// 角色数据位置：登记字面量降为类型化 `Role`，其他表达式必须是 `Role`
/// 读源。字符串表达式不再接受，类型错误由 `IntoRoleRead` 的诊断给出。
fn lower_role(
    attribute: &rstml::node::KeyedAttribute,
    root: &syn::Path,
) -> syn::Result<TokenStream> {
    if let Some(literal) = role_literal(attribute) {
        let role = Role::from_name(&literal)
            .map_err(|error| syn::Error::new_spanned(&attribute.key, error.to_string()))?;
        let role = vocabulary_role_tokens(role, root);
        return Ok(quote! { #root::view::semantic_role(#role) });
    }
    let expression = expression(attribute)?;
    if let Some(kind) = literal_kind(unbraced(expression)) {
        return Err(syn::Error::new_spanned(
            unbraced(expression),
            format!(
                "role expects a registered role name or a typed `Role`, not {kind}; use `role=\"dialog\"` or `Role::Dialog`"
            ),
        ));
    }
    Ok(quote_spanned! {expression.span()=>
        #root::view::semantic_role(#expression)
    })
}

/// 一条类型化语义属性；值形状在展开期按登记键选择。
fn lower_semantic(
    attribute: &rstml::node::KeyedAttribute,
    key: AttrKey,
    root: &syn::Path,
) -> syn::Result<TokenStream> {
    let expression = expression(attribute)?;
    match key {
        AttrKey::Label => {
            reject_non_text_literal(key, expression)?;
            let value = semantic_value(expression, key, root)?;
            Ok(quote_spanned! {expression.span()=>
                #root::view::semantic_label(#value)
            })
        }
        AttrKey::Pressed
        | AttrKey::Highlighted
        | AttrKey::Indeterminate
        | AttrKey::Selected
        | AttrKey::MultiSelectable
        | AttrKey::Expanded
        | AttrKey::ReadOnly
        | AttrKey::Required
        | AttrKey::Invalid
        | AttrKey::Modal => {
            let key_tokens = attr_key_tokens(key, root);
            if let Some(literal) = bool_literal(expression) {
                // 裸布尔与数据属性一致：显式 once 保留“快照”语义。
                return Ok(quote_spanned! {literal.span()=>
                    #root::view::semantic_state(#key_tokens, #root::once(#literal))
                });
            }
            if let Some(kind) = literal_kind(unbraced(expression)) {
                return Err(syn::Error::new_spanned(
                    unbraced(expression),
                    format!(
                        "{} expects a bool, not {kind}; use `true`, `once(true)` or a `Signal<bool>`",
                        key.name()
                    ),
                ));
            }
            let value = semantic_value(expression, key, root)?;
            Ok(quote_spanned! {expression.span()=>
                #root::view::semantic_state(#key_tokens, #value)
            })
        }
        AttrKey::LabelledBy
        | AttrKey::DescribedBy
        | AttrKey::Controls
        | AttrKey::ActiveDescendant
        | AttrKey::Anchor => {
            // 关系目标只有元素引用：字符串、布尔、数字与闭包都不是身份，
            // 展开期直接拒绝，避免运行期按文本或结构猜测目标。
            let value = unbraced(expression);
            if let Some(kind) = literal_kind(value) {
                return Err(syn::Error::new_spanned(
                    value,
                    format!(
                        "{} expects an ElementRef, not {kind}; create one with element_ref() in component setup and pass the same handle",
                        key.name()
                    ),
                ));
            }
            if matches!(value, Expr::Closure(_)) {
                return Err(syn::Error::new_spanned(
                    value,
                    format!(
                        "{} expects an ElementRef, not a closure; bind the reference with a ref attribute and pass the handle",
                        key.name()
                    ),
                ));
            }
            let key_tokens = attr_key_tokens(key, root);
            Ok(quote_spanned! {expression.span()=>
                #root::view::semantic_relation(#key_tokens, #value)
            })
        }
        AttrKey::Orientation
        | AttrKey::Level
        | AttrKey::ValueMin
        | AttrKey::ValueMax
        | AttrKey::ValueStep => {
            reject_non_text_literal(key, expression)?;
            let key_tokens = attr_key_tokens(key, root);
            let value = semantic_value(expression, key, root)?;
            Ok(quote_spanned! {expression.span()=>
                #root::view::semantic_text(#key_tokens, #value)
            })
        }
        AttrKey::Role
        | AttrKey::Value
        | AttrKey::Checked
        | AttrKey::Disabled
        | AttrKey::Id
        | AttrKey::Type
        | AttrKey::Name
        | AttrKey::Alt
        | AttrKey::Multiline
        | AttrKey::Rows
        | AttrKey::Placeholder
        | AttrKey::Password
        | AttrKey::MaxLength
        | AttrKey::TabIndex
        | AttrKey::AccessKey
        | AttrKey::Open
        | AttrKey::Side
        | AttrKey::Align
        | AttrKey::Offset
        | AttrKey::Collision
        | AttrKey::AnchorX
        | AttrKey::AnchorY => unreachable!("data and role keys have dedicated paths"),
    }
}

/// 文本语义的数据位置；闭包字面量降为隐式 memo。
fn semantic_value(expression: &Expr, key: AttrKey, root: &syn::Path) -> syn::Result<TokenStream> {
    if closure_sugar_attribute(key) {
        data_position(expression, root)
    } else {
        Ok(quote! { #expression })
    }
}

/// 文本语义键拒绝除字符串之外的字面量；非字面量表达式交给类型检查。
fn reject_non_text_literal(key: AttrKey, expression: &Expr) -> syn::Result<()> {
    let expression = unbraced(expression);
    let Some(kind) = literal_kind(expression) else {
        return Ok(());
    };
    if kind == "a string literal" {
        return Ok(());
    }
    Err(syn::Error::new_spanned(
        expression,
        format!(
            "{} expects text, not {kind}; use a string literal or a `Read<String>` source",
            key.name()
        ),
    ))
}

/// 数据键与语义键闭包位置：`value`/`checked`/`disabled` 与文本/状态语义键
/// 把零参数闭包降为隐式 memo；`role`/`id`/`type` 只接受 read 句柄，关系键
/// 只接受 `ElementRef`，都不走闭包降级。
fn closure_sugar_attribute(key: AttrKey) -> bool {
    matches!(key, AttrKey::Value | AttrKey::Checked | AttrKey::Disabled)
        || (key.is_semantic()
            && !matches!(
                key,
                AttrKey::Role
                    | AttrKey::LabelledBy
                    | AttrKey::DescribedBy
                    | AttrKey::Controls
                    | AttrKey::ActiveDescendant
                    | AttrKey::Anchor
            ))
}

/// 登记角色到宏根路径的 token；展开只引用根下的路径。
fn vocabulary_role_tokens(role: Role, root: &syn::Path) -> TokenStream {
    let variant = match role {
        Role::Presentation => quote! { Presentation },
        Role::Button => quote! { Button },
        Role::Checkbox => quote! { Checkbox },
        Role::Radio => quote! { Radio },
        Role::Switch => quote! { Switch },
        Role::Combobox => quote! { Combobox },
        Role::List => quote! { List },
        Role::ListItem => quote! { ListItem },
        Role::TabList => quote! { TabList },
        Role::Tab => quote! { Tab },
        Role::TabPanel => quote! { TabPanel },
        Role::Dialog => quote! { Dialog },
        Role::AlertDialog => quote! { AlertDialog },
        Role::Tooltip => quote! { Tooltip },
        Role::ProgressBar => quote! { ProgressBar },
        Role::Slider => quote! { Slider },
        Role::Separator => quote! { Separator },
        Role::Group => quote! { Group },
        Role::Toolbar => quote! { Toolbar },
        Role::Text => quote! { Text },
        Role::Heading => quote! { Heading },
        Role::Status => quote! { Status },
        Role::Alert => quote! { Alert },
        Role::Tree => quote! { Tree },
        Role::TreeItem => quote! { TreeItem },
        Role::Table => quote! { Table },
        Role::Row => quote! { Row },
        Role::Cell => quote! { Cell },
        Role::RowHeader => quote! { RowHeader },
        Role::ColumnHeader => quote! { ColumnHeader },
        Role::ScrollView => quote! { ScrollView },
        Role::Image => quote! { Image },
        Role::Link => quote! { Link },
        Role::Menu => quote! { Menu },
        Role::MenuItem => quote! { MenuItem },
        Role::Main => quote! { Main },
        Role::Spacer => quote! { Spacer },
    };
    quote! { #root::style::vocabulary::Role::#variant }
}

/// 闭包第一个参数的类型形状；用于兼容旧的按值 payload 与 `String`/`bool` 签名。
enum Param {
    Value(String),
    Reference,
}

fn closure_param(expression: &Expr) -> Option<Param> {
    let closure = closure_expression(expression)?;
    let syn::Pat::Type(typed) = closure.inputs.first()? else {
        return None;
    };
    match typed.ty.as_ref() {
        syn::Type::Path(path) => path
            .path
            .segments
            .last()
            .map(|segment| Param::Value(segment.ident.to_string())),
        syn::Type::Reference(reference) => match reference.elem.as_ref() {
            syn::Type::Path(_) => Some(Param::Reference),
            _ => None,
        },
        _ => None,
    }
}

/// 闭包字面量的参数个数；命名函数与其它表达式返回 `None`。
fn closure_arity(expression: &Expr) -> Option<usize> {
    closure_expression(expression).map(|closure| closure.inputs.len())
}

/// 事件槽的 `&mut` payload 类型；零参数闭包按它包装成 typed handler。
fn event_payload(event: &str, root: &syn::Path) -> TokenStream {
    match event {
        "click" | "click_capture" | "click_bubble" | "dblclick" => {
            quote! { #root::view::ClickEvent }
        }
        "contextmenu" | "contextmenu_capture" | "contextmenu_bubble" => {
            quote! { #root::view::ContextMenuEvent }
        }
        "input" => quote! { #root::view::InputEvent },
        "change" => quote! { #root::view::ChangeEvent },
        "submit" => quote! { #root::view::SubmitEvent },
        "keydown" | "keydown_capture" | "keydown_bubble" => quote! { #root::view::KeyEvent },
        "focus" => quote! { #root::view::FocusEvent },
        "blur" => quote! { #root::view::BlurEvent },
        "compositionstart" | "compositionupdate" | "compositionend" | "compositioncancel" => {
            quote! { #root::view::CompositionEvent }
        }
        "tap" | "longpress" | "panstart" | "panmove" | "panend" | "pancancel" | "pinchstart"
        | "pinchmove" | "pinchend" | "pinchcancel" => {
            quote! { #root::view::GestureEvent }
        }
        event if event.starts_with("pointer") => quote! { #root::view::PointerEvent },
        event if event.starts_with("wheel") => quote! { #root::view::WheelEvent },
        other => unreachable!("every supported event has a payload: {other}"),
    }
}

fn closure_expression(expression: &Expr) -> Option<&syn::ExprClosure> {
    match unbraced(expression) {
        Expr::Closure(closure) => Some(closure),
        Expr::Block(block) => match block.block.stmts.last()? {
            syn::Stmt::Expr(expr, _) => closure_expression(expr),
            _ => None,
        },
        _ => None,
    }
}

/// 数据位置的闭包字面量在挂载时按位置表降为隐式 `memo`。
///
/// 只认字面闭包本身；带语句或多语句的块保持原表达式，交给类型检查。
/// 闭包按 `move` 捕获：`memo` 要求 `'static`，而句柄（Signal/Memo/Field）
/// 是 `Copy`，移动捕获后仍可在其他位置使用。
fn data_position(expression: &Expr, root: &syn::Path) -> syn::Result<TokenStream> {
    let Some(closure) = closure_literal(expression) else {
        return Ok(quote! { #expression });
    };
    if !closure.inputs.is_empty() {
        return Err(syn::Error::new_spanned(
            closure,
            "data-position closures take no arguments; use `on:*` for event payloads",
        ));
    }
    let mut closure = closure.clone();
    closure.capture = Some(syn::token::Move::default());
    Ok(quote_spanned! {expression.span()=>
        #root::memo(#closure)
    })
}

/// 严格匹配闭包字面量：只解一层单表达式块，不进入多语句块。
fn closure_literal(expression: &Expr) -> Option<&syn::ExprClosure> {
    match unbraced(expression) {
        Expr::Closure(closure) => Some(closure),
        _ => None,
    }
}

/// `{true}` 与裸 `true` 都是布尔字面量；其他表达式返回 `None`。
fn bool_literal(expression: &Expr) -> Option<syn::LitBool> {
    match unbraced(expression) {
        Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Bool(value),
            ..
        }) => Some(value.clone()),
        _ => None,
    }
}

fn literal_string(attribute: &rstml::node::KeyedAttribute) -> Option<String> {
    match &attribute.possible_value {
        KeyedAttributeValue::Value(value) => match &value.value {
            KVAttributeValue::Expr(Expr::Lit(literal)) => match &literal.lit {
                syn::Lit::Str(string) => Some(string.value()),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}

fn expression(attribute: &rstml::node::KeyedAttribute) -> syn::Result<&Expr> {
    match &attribute.possible_value {
        KeyedAttributeValue::Value(value) => match &value.value {
            KVAttributeValue::Expr(expression) => Ok(expression),
            _ => Err(syn::Error::new_spanned(
                value,
                "view! attributes must be Rust expressions",
            )),
        },
        _ => Err(syn::Error::new_spanned(
            attribute,
            "view! attributes must have a value",
        )),
    }
}

/// `attr={expr}` 解析为单表达式块；取出尾部表达式，让 `&expr` 借用变量本身，
/// 而不是把变量移动进块临时值。带语句的块保持原样。
fn block_tail(expression: &Expr) -> &Expr {
    let Expr::Block(block) = expression else {
        return expression;
    };
    if block.label.is_some() || block.block.stmts.len() != 1 {
        return expression;
    }
    match &block.block.stmts[0] {
        Stmt::Expr(tail, None) => tail,
        _ => expression,
    }
}

fn lower_component(
    element: &NodeElement<rstml::Infallible>,
    tag: &str,
    root: &syn::Path,
) -> syn::Result<TokenStream> {
    let mut setters = Vec::new();
    for attribute in element.attributes() {
        let NodeAttribute::Attribute(attribute) = attribute else {
            return Err(syn::Error::new_spanned(
                attribute,
                "view! does not implement spread attributes",
            ));
        };
        if attribute.key.to_string() == "ref" {
            return Err(syn::Error::new_spanned(
                &attribute.key,
                "`ref` binds intrinsic elements; a component exposes refs through its own props",
            ));
        }
        let key = format_ident!("{}", attribute.key.to_string());
        if let Some(string) = literal_string(attribute) {
            setters.push(quote! { .#key(#string) });
        } else {
            let expression = expression(attribute)?;
            setters.push(quote_spanned! {expression.span()=> .#key(#expression) });
        }
    }
    let component = format_ident!("{tag}");
    let label = tag;
    let children = if element.children.is_empty() {
        quote! {}
    } else {
        let plan = children_plan(element, root)?;
        quote! { .children(#plan) }
    };
    Ok(quote! {
        #root::view::component(#label, move || {
            #component::builder() #(#setters)* #children .mount()
        })
    })
}

fn lower_show(
    element: &NodeElement<rstml::Infallible>,
    root: &syn::Path,
) -> syn::Result<TokenStream> {
    let mut when = None;
    let mut fallback = None;
    for attribute in element.attributes() {
        let NodeAttribute::Attribute(attribute) = attribute else {
            return Err(syn::Error::new_spanned(
                attribute,
                "Show does not implement spread attributes",
            ));
        };
        match attribute.key.to_string().as_str() {
            "when" => when = Some(expression(attribute)?),
            "fallback" => fallback = Some(expression(attribute)?),
            other => {
                return Err(syn::Error::new_spanned(
                    &attribute.key,
                    format!("unsupported Show attribute `{other}`"),
                ));
            }
        }
    }
    let when = when.ok_or_else(|| syn::Error::new_spanned(element.name(), "Show needs `when`"))?;
    let when = match bool_literal(when) {
        Some(literal) => quote! { #root::once(#literal) },
        None => data_position(when, root)?,
    };
    let then = children_plan(element, root)?;
    let fallback = match fallback {
        Some(expression) => quote! {
            ::core::option::Option::Some(::core::convert::Into::into(#expression))
        },
        None => quote! { ::core::option::Option::None },
    };
    Ok(quote_spanned! {element.span()=>
        #root::view::show(#when, #then, #fallback)
    })
}

fn lower_for(
    element: &NodeElement<rstml::Infallible>,
    root: &syn::Path,
) -> syn::Result<TokenStream> {
    let mut each = None;
    let mut key = None;
    let mut row_height = None;
    let mut store = None;
    for attribute in element.attributes() {
        let NodeAttribute::Attribute(attribute) = attribute else {
            return Err(syn::Error::new_spanned(
                attribute,
                "For does not implement spread attributes",
            ));
        };
        let name = attribute.key.to_string();
        let slot = match name.as_str() {
            "each" => &mut each,
            "key" => &mut key,
            "row-height" => &mut row_height,
            "store" => &mut store,
            other => {
                return Err(syn::Error::new_spanned(
                    &attribute.key,
                    format!("unsupported For attribute `{other}`"),
                ));
            }
        };
        if slot.replace(expression(attribute)?).is_some() {
            return Err(syn::Error::new_spanned(
                &attribute.key,
                format!("duplicate For attribute `{name}`"),
            ));
        }
    }
    let each = each.ok_or_else(|| syn::Error::new_spanned(element.name(), "For needs `each`"))?;
    let key = key.ok_or_else(|| syn::Error::new_spanned(element.name(), "For needs `key`"))?;
    if element.children.len() != 1 {
        return Err(syn::Error::new_spanned(
            element.name(),
            "For expects one row factory child",
        ));
    }
    let Node::Block(NodeBlock::ValidBlock(block)) = &element.children[0] else {
        return Err(syn::Error::new_spanned(
            &element.children[0],
            "For expects one row factory closure",
        ));
    };
    let Some(Expr::Closure(_)) = single_expression(block)? else {
        return Err(syn::Error::new_spanned(
            block,
            "For expects one row factory closure",
        ));
    };
    Ok(match (store, row_height) {
        (Some(store), Some(row_height)) => {
            let store = block_tail(store);
            quote_spanned! {element.span()=>
                #root::view::for_each_windowed(
                    #root::view::for_source(&#store, #each),
                    #key,
                    #row_height,
                    #block,
                )
            }
        }
        (Some(store), None) => {
            let store = block_tail(store);
            quote_spanned! {element.span()=>
                #root::view::for_each(
                    #root::view::for_source(&#store, #each),
                    #key,
                    #block,
                )
            }
        }
        (None, Some(row_height)) => quote_spanned! {element.span()=>
            #root::view::for_each_windowed(#each, #key, #row_height, #block)
        },
        (None, None) => quote_spanned! {element.span()=>
            #root::view::for_each(#each, #key, #block)
        },
    })
}

fn children_plan(
    element: &NodeElement<rstml::Infallible>,
    root: &syn::Path,
) -> syn::Result<TokenStream> {
    let nodes = element
        .children
        .iter()
        .map(|child| lower_node(child, root))
        .collect::<syn::Result<Vec<_>>>()?;
    Ok(quote! {
        move || ::core::result::Result::Ok(
            #root::view::MountPlan::new(::std::vec![#(#nodes),*])
        )
    })
}

fn expand_component(attribute: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let ComponentOptions { root } = syn::parse2(attribute)?;
    let function: ItemFn = syn::parse2(item)?;
    if !function.sig.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &function.sig.generics,
            "#[component] does not support generic parameters",
        ));
    }
    if let ReturnType::Type(_, ty) = &function.sig.output
        && !matches!(&**ty, Type::Path(path) if path.path.segments.last().is_some_and(|segment| segment.ident == "MountResult"))
    {
        return Err(syn::Error::new_spanned(
            ty,
            "#[component] expects a MountResult<MountPlan> return type",
        ));
    }

    let name = &function.sig.ident;
    let visibility = &function.vis;
    let builder_name = format_ident!("{name}Builder");
    let render_name = format_ident!("__zenui_render_{name}");
    // 组件的 rustdoc 属于生成的类型；函数头本身被替换，文档必须搬到
    // 组件结构上，否则 `deny(missing_docs)` 的内部 crate 无法公开组件。
    let docs = function
        .attrs
        .iter()
        .filter(|attribute| attribute.path().is_ident("doc"));

    let mut fields = Vec::new();
    let mut defaults = Vec::new();
    let mut setters = Vec::new();
    let mut arguments = Vec::new();
    let mut parameters = Vec::new();
    for input in &function.sig.inputs {
        let FnArg::Typed(argument) = input else {
            return Err(syn::Error::new_spanned(
                input,
                "#[component] does not accept a receiver",
            ));
        };
        let Pat::Ident(pattern) = &*argument.pat else {
            return Err(syn::Error::new_spanned(
                &argument.pat,
                "#[component] parameters must be identifiers",
            ));
        };
        let field = format_ident!("{}", pattern.ident);
        let field_type = builder_type(&argument.ty)?;
        fields.push(quote! { #field: ::core::option::Option<#field_type> });
        defaults.push(quote! { #field: ::core::option::Option::None });
        setters.push(quote! {
            pub fn #field(mut self, value: impl ::core::convert::Into<#field_type>) -> Self {
                self.#field = ::core::option::Option::Some(value.into());
                self
            }
        });
        parameters.push(quote! { #argument });
        arguments.push(quote! {
            self.#field.ok_or_else(|| #root::MountError::missing_prop(stringify!(#field)))?
        });
    }

    let body = &function.block;
    Ok(quote! {
        #(#docs)*
        #visibility struct #name;

        // 生成的 builder 是组件宏的固定 API 面；作者写的文档落在组件结构上。
        #[allow(missing_docs)]
        #[allow(non_camel_case_types)]
        #visibility struct #builder_name {
            #(#fields),*
        }

        #[allow(missing_docs)]
        impl #name {
            pub fn builder() -> #builder_name {
                #builder_name { #(#defaults),* }
            }
        }

        #[allow(missing_docs)]
        impl #builder_name {
            #(#setters)*

            pub fn mount(self) -> #root::MountResult<#root::MountPlan> {
                #render_name(#(#arguments),*)
            }
        }

        fn #render_name(#(#parameters),*) -> #root::MountResult<#root::MountPlan> {
            #body
        }
    })
}

fn builder_type(ty: &Type) -> syn::Result<Type> {
    if let Type::ImplTrait(impl_trait) = ty {
        if impl_trait.bounds.len() == 1
            && let syn::TypeParamBound::Trait(bound) = &impl_trait.bounds[0]
            && bound
                .path
                .segments
                .last()
                .is_some_and(|segment| segment.ident == "Into")
            && let syn::PathArguments::AngleBracketed(arguments) =
                &bound.path.segments.last().unwrap().arguments
            && arguments.args.len() == 1
            && let syn::GenericArgument::Type(inner) = &arguments.args[0]
        {
            return Ok(inner.clone());
        }
        return Err(syn::Error::new_spanned(
            ty,
            "#[component] supports only `impl Into<T>` parameters",
        ));
    }
    Ok(ty.clone())
}

#[cfg(test)]
mod tests;
