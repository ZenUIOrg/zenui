//! `view!` 与 `component` 的过程宏实现（Tier 1）。
//!
//! 宏只依赖 `zenui-style` 的编译期词表，生成 `::zenui::view::*`、
//! `::zenui::style::*` 与 facade 根类型/函数（`MountPlan`、`MountError`、
//! `MountResult`、`memo`、`once`）的绝对路径。它不依赖 runtime、view、render、
//! host 或 facade，也不在展开期执行用户代码；语法错误经 `syn::Error` 变成
//! 编译错误，不产生运行时常量或全局状态。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

use proc_macro::TokenStream as TokenStream1;
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote, quote_spanned};
use rstml::node::{
    KVAttributeValue, KeyedAttributeValue, Node, NodeAttribute, NodeBlock, NodeElement,
};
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
pub fn component(_attribute: TokenStream1, item: TokenStream1) -> TokenStream1 {
    expand_component(item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

fn expand(input: TokenStream) -> syn::Result<TokenStream> {
    let nodes = rstml::parse2(input)?;
    let nodes = nodes
        .iter()
        .map(lower_node)
        .collect::<syn::Result<Vec<_>>>()?;
    Ok(quote! {
        ::core::result::Result::Ok(::zenui::view::MountPlan::new(::std::vec![#(#nodes),*]))
    })
}

fn lower_node(node: &Node) -> syn::Result<TokenStream> {
    match node {
        Node::Element(element) => lower_element(element),
        Node::Text(text) => {
            let literal = text.value_string();
            Ok(quote! { ::zenui::view::text_static(#literal) })
        }
        Node::Block(NodeBlock::ValidBlock(block)) => lower_block(block),
        other => Err(syn::Error::new_spanned(
            other,
            "view! does not implement comments, doctypes, raw text or dynamic fragments",
        )),
    }
}

fn lower_block(block: &Block) -> syn::Result<TokenStream> {
    let Some(expression) = single_expression(block)? else {
        return Err(syn::Error::new_spanned(
            block,
            "view! text content expects one expression",
        ));
    };
    match expression {
        Expr::Lit(literal) if matches!(literal.lit, syn::Lit::Str(_)) => {
            Ok(quote_spanned! {literal.span()=>
                ::zenui::view::text_static(#literal)
            })
        }
        expression => {
            let value = data_position(expression)?;
            Ok(quote_spanned! {expression.span()=>
                ::zenui::view::child(#value)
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

fn lower_element(element: &NodeElement<rstml::Infallible>) -> syn::Result<TokenStream> {
    let tag = element.name().to_string();
    match tag.as_str() {
        "Show" => lower_show(element),
        "For" => lower_for(element),
        _ if tag.chars().next().is_some_and(char::is_uppercase) => lower_component(element, &tag),
        _ => lower_intrinsic(element, &tag),
    }
}

fn lower_intrinsic(
    element: &NodeElement<rstml::Infallible>,
    tag: &str,
) -> syn::Result<TokenStream> {
    // 小写标签只有词汇登记里的 intrinsic；`Show`/`For` 与组件已在分派前
    // 处理。未登记标签不再生成场景元素，而是指名报错。
    let intrinsic = Intrinsic::from_name(tag)
        .map_err(|error| syn::Error::new_spanned(element.name(), error.to_string()))?;
    let intrinsic_tokens = intrinsic_tokens(intrinsic);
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
                inline_styles.push(lower_style(&key, attribute)?);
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
        attributes.push(lower_attribute(attribute)?);
    }
    let children = element
        .children
        .iter()
        .map(lower_node)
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
            ::zenui::view::#plain(
                #intrinsic_tokens #element_ref,
                ::std::vec![#(#attributes),*],
                ::std::vec![#(#children),*],
            )
        });
    }
    let declarations = styles.iter().map(declaration_tokens);
    Ok(quote! {
        ::zenui::view::#styled(
            #intrinsic_tokens #element_ref,
            ::std::vec![#(#attributes),*],
            const { &[#(#declarations),*] },
            ::std::vec![#(#inline_styles),*],
            ::std::vec![#(#children),*],
        )
    })
}

/// intrinsic 枚举值到 facade 路径的 token；展开只引用规范路径。
fn intrinsic_tokens(intrinsic: Intrinsic) -> TokenStream {
    let variant = match intrinsic {
        Intrinsic::View => quote! { View },
        Intrinsic::Form => quote! { Form },
        Intrinsic::Text => quote! { Text },
        Intrinsic::Button => quote! { Button },
        Intrinsic::Checkbox => quote! { Checkbox },
        Intrinsic::TextInput => quote! { TextInput },
        Intrinsic::Overlay => quote! { Overlay },
    };
    quote! { ::zenui::style::vocabulary::Intrinsic::#variant }
}

/// 属性键枚举值到 facade 路径的 token。
fn attr_key_tokens(key: AttrKey) -> TokenStream {
    let variant = match key {
        AttrKey::Value => quote! { Value },
        AttrKey::Checked => quote! { Checked },
        AttrKey::Disabled => quote! { Disabled },
        AttrKey::Role => quote! { Role },
        AttrKey::Id => quote! { Id },
        AttrKey::Type => quote! { Type },
        AttrKey::Label => quote! { Label },
        AttrKey::Pressed => quote! { Pressed },
        AttrKey::Highlighted => quote! { Highlighted },
        AttrKey::Indeterminate => quote! { Indeterminate },
        AttrKey::Selected => quote! { Selected },
        AttrKey::Expanded => quote! { Expanded },
        AttrKey::ReadOnly => quote! { ReadOnly },
        AttrKey::Required => quote! { Required },
        AttrKey::Invalid => quote! { Invalid },
        AttrKey::ValueMin => quote! { ValueMin },
        AttrKey::ValueMax => quote! { ValueMax },
        AttrKey::Level => quote! { Level },
        AttrKey::Orientation => quote! { Orientation },
        AttrKey::LabelledBy => quote! { LabelledBy },
        AttrKey::DescribedBy => quote! { DescribedBy },
        AttrKey::Controls => quote! { Controls },
        AttrKey::ActiveDescendant => quote! { ActiveDescendant },
        AttrKey::Anchor => quote! { Anchor },
        AttrKey::Open => quote! { Open },
        AttrKey::Side => quote! { Side },
        AttrKey::Align => quote! { Align },
        AttrKey::Offset => quote! { Offset },
        AttrKey::Collision => quote! { Collision },
        AttrKey::AnchorX => quote! { AnchorX },
        AttrKey::AnchorY => quote! { AnchorY },
    };
    quote! { ::zenui::style::vocabulary::AttrKey::#variant }
}

/// 把 `style:<property>` 降到对应的类型化构造器；属性名与字面量类型在展开期校验。
fn lower_style(key: &str, attribute: &rstml::node::KeyedAttribute) -> syn::Result<TokenStream> {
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
    let value = data_position(expression)?;
    Ok(quote_spanned! {expression.span()=>
        ::zenui::view::#constructor(#value)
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

fn declaration_tokens(declaration: &StyleDeclaration) -> TokenStream {
    let property = property_tokens(declaration.property());
    let value = style_value_tokens(declaration.value());
    let condition = condition_tokens(declaration.condition());
    quote! {
        ::zenui::style::StyleDeclaration::new(
            ::zenui::style::Property::#property,
            #value,
            ::zenui::style::Condition::#condition,
        )
    }
}

fn condition_tokens(condition: Condition) -> TokenStream {
    match condition {
        Condition::Base => quote! { Base },
        Condition::Dark => quote! { Dark },
        Condition::Hover => quote! { Hover },
        Condition::Focus => quote! { Focus },
        Condition::FocusVisible => quote! { FocusVisible },
        Condition::Active => quote! { Active },
        Condition::Disabled => quote! { Disabled },
        Condition::Checked => quote! { Checked },
        Condition::AriaPressed => quote! { AriaPressed },
        Condition::DragOver => quote! { DragOver },
        Condition::Selected => quote! { Selected },
        Condition::Open => quote! { Open },
        Condition::Highlighted => quote! { Highlighted },
        Condition::Placeholder => quote! { Placeholder },
        Condition::ReadOnly => quote! { ReadOnly },
        Condition::Indeterminate => quote! { Indeterminate },
        Condition::Invalid => quote! { Invalid },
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
        Property::Radius => quote! { Radius },
        Property::Opacity => quote! { Opacity },
        Property::FontSize => quote! { FontSize },
        Property::FontWeight => quote! { FontWeight },
        Property::LineHeight => quote! { LineHeight },
        Property::TextAlign => quote! { TextAlign },
        Property::MirrorInRtl => quote! { MirrorInRtl },
    }
}

fn style_value_tokens(value: StyleValue) -> TokenStream {
    match value {
        StyleValue::Points(points) => quote! { ::zenui::style::StyleValue::Points(#points) },
        StyleValue::Row => quote! { ::zenui::style::StyleValue::Row },
        StyleValue::Column => quote! { ::zenui::style::StyleValue::Column },
        StyleValue::Wrap => quote! { ::zenui::style::StyleValue::Wrap },
        StyleValue::CenterItems => quote! { ::zenui::style::StyleValue::CenterItems },
        StyleValue::SpaceBetween => quote! { ::zenui::style::StyleValue::SpaceBetween },
        StyleValue::FullWidth => quote! { ::zenui::style::StyleValue::FullWidth },
        StyleValue::FullHeight => quote! { ::zenui::style::StyleValue::FullHeight },
        StyleValue::Position(position) => {
            let position = position_tokens(position);
            quote! { ::zenui::style::StyleValue::Position(::zenui::style::Position::#position) }
        }
        StyleValue::ZIndex(layer) => {
            quote! { ::zenui::style::StyleValue::ZIndex(#layer) }
        }
        StyleValue::AspectRatio(ratio) => {
            let numerator = ratio.numerator();
            let denominator = ratio.denominator();
            quote! {
                ::zenui::style::StyleValue::AspectRatio(
                    ::zenui::style::AspectRatio::new(#numerator, #denominator)
                )
            }
        }
        StyleValue::Grow => quote! { ::zenui::style::StyleValue::Grow },
        StyleValue::Color(color) => {
            let color = color_tokens(color);
            quote! { ::zenui::style::StyleValue::Color(#color) }
        }
        StyleValue::Length(length) => {
            let fixed = length.fixed();
            let unit = length_unit_tokens(length.unit());
            quote! {
                ::zenui::style::StyleValue::Length(
                    ::zenui::style::Length::from_fixed(
                        #fixed,
                        ::zenui::style::LengthUnit::#unit,
                    )
                )
            }
        }
        StyleValue::Opacity(percent) => {
            quote! { ::zenui::style::StyleValue::Opacity(#percent) }
        }
        StyleValue::Weight(weight) => {
            quote! { ::zenui::style::StyleValue::Weight(#weight) }
        }
        StyleValue::Token(token) => {
            let token = token_tokens(token);
            quote! { ::zenui::style::StyleValue::Token(#token) }
        }
        StyleValue::Radius(radius) => {
            let value = match radius {
                zenui_style::token::RadiusValue::Points(points) => {
                    quote! { ::zenui::style::token::RadiusValue::Points(#points) }
                }
                zenui_style::token::RadiusValue::Full => {
                    quote! { ::zenui::style::token::RadiusValue::Full }
                }
            };
            quote! { ::zenui::style::StyleValue::Radius(#value) }
        }
        StyleValue::LineHeight(line) => {
            let fixed = line.fixed();
            quote! {
                ::zenui::style::StyleValue::LineHeight(
                    ::zenui::style::token::LineHeight::from_fixed(#fixed)
                )
            }
        }
        StyleValue::AlignSelf(value) => {
            let value = align_self_tokens(value);
            quote! { ::zenui::style::StyleValue::AlignSelf(::zenui::style::AlignSelf::#value) }
        }
        StyleValue::TextAlign(value) => {
            let value = text_align_tokens(value);
            quote! { ::zenui::style::StyleValue::TextAlign(::zenui::style::TextAlign::#value) }
        }
        StyleValue::BorderStyle(value) => {
            let value = border_style_tokens(value);
            quote! { ::zenui::style::StyleValue::BorderStyle(::zenui::style::BorderStyle::#value) }
        }
        StyleValue::MirrorInRtl => quote! { ::zenui::style::StyleValue::MirrorInRtl },
    }
}

fn position_tokens(value: zenui_style::Position) -> TokenStream {
    match value {
        zenui_style::Position::Static => quote! { Static },
        zenui_style::Position::Relative => quote! { Relative },
        zenui_style::Position::Absolute => quote! { Absolute },
    }
}

fn align_self_tokens(value: zenui_style::AlignSelf) -> TokenStream {
    match value {
        zenui_style::AlignSelf::Start => quote! { Start },
        zenui_style::AlignSelf::Center => quote! { Center },
        zenui_style::AlignSelf::End => quote! { End },
        zenui_style::AlignSelf::Stretch => quote! { Stretch },
    }
}

fn text_align_tokens(value: zenui_style::TextAlign) -> TokenStream {
    match value {
        zenui_style::TextAlign::Start => quote! { Start },
        zenui_style::TextAlign::Left => quote! { Left },
        zenui_style::TextAlign::Center => quote! { Center },
        zenui_style::TextAlign::Right => quote! { Right },
        zenui_style::TextAlign::End => quote! { End },
    }
}

fn border_style_tokens(value: zenui_style::BorderStyle) -> TokenStream {
    match value {
        zenui_style::BorderStyle::Solid => quote! { Solid },
        zenui_style::BorderStyle::None => quote! { None },
    }
}

/// class 词表只产生布局、绘制、排版与层叠 token；其它类别不经过宏展开。
fn token_tokens(token: zenui_style::token::TokenId) -> TokenStream {
    use zenui_style::token::TokenId;
    let (variant_of_id, category, variant) = match token {
        TokenId::Color(token) => ("Color", "ColorToken", color_token_variant(token)),
        TokenId::Spacing(token) => (
            "Spacing",
            "SpacingToken",
            match token {
                zenui_style::token::SpacingToken::Step0 => "Step0",
                zenui_style::token::SpacingToken::Step1 => "Step1",
                zenui_style::token::SpacingToken::Step2 => "Step2",
                zenui_style::token::SpacingToken::Step3 => "Step3",
                zenui_style::token::SpacingToken::Step4 => "Step4",
                zenui_style::token::SpacingToken::Step6 => "Step6",
                zenui_style::token::SpacingToken::Step8 => "Step8",
                zenui_style::token::SpacingToken::Step10 => "Step10",
                zenui_style::token::SpacingToken::Step12 => "Step12",
                zenui_style::token::SpacingToken::Step16 => "Step16",
                zenui_style::token::SpacingToken::Step20 => "Step20",
                zenui_style::token::SpacingToken::Step24 => "Step24",
            },
        ),
        TokenId::Radius(token) => (
            "Radius",
            "RadiusToken",
            match token {
                zenui_style::token::RadiusToken::None => "None",
                zenui_style::token::RadiusToken::Small => "Small",
                zenui_style::token::RadiusToken::Medium => "Medium",
                zenui_style::token::RadiusToken::Large => "Large",
                zenui_style::token::RadiusToken::XLarge => "XLarge",
                zenui_style::token::RadiusToken::Full => "Full",
            },
        ),
        TokenId::FontSize(token) => (
            "FontSize",
            "FontSizeToken",
            match token {
                zenui_style::token::FontSizeToken::XSmall => "XSmall",
                zenui_style::token::FontSizeToken::Small => "Small",
                zenui_style::token::FontSizeToken::Base => "Base",
                zenui_style::token::FontSizeToken::Large => "Large",
                zenui_style::token::FontSizeToken::XLarge => "XLarge",
                zenui_style::token::FontSizeToken::XXLarge => "XXLarge",
            },
        ),
        TokenId::FontWeight(token) => (
            "FontWeight",
            "FontWeightToken",
            match token {
                zenui_style::token::FontWeightToken::Normal => "Normal",
                zenui_style::token::FontWeightToken::Medium => "Medium",
                zenui_style::token::FontWeightToken::Semibold => "Semibold",
                zenui_style::token::FontWeightToken::Bold => "Bold",
            },
        ),
        TokenId::LineHeight(token) => (
            "LineHeight",
            "LineHeightToken",
            match token {
                zenui_style::token::LineHeightToken::Tight => "Tight",
                zenui_style::token::LineHeightToken::Normal => "Normal",
                zenui_style::token::LineHeightToken::Relaxed => "Relaxed",
                zenui_style::token::LineHeightToken::Loose => "Loose",
            },
        ),
        TokenId::BorderWidth(token) => (
            "BorderWidth",
            "BorderWidthToken",
            match token {
                zenui_style::token::BorderWidthToken::None => "None",
                zenui_style::token::BorderWidthToken::Thin => "Thin",
                zenui_style::token::BorderWidthToken::Thick => "Thick",
            },
        ),
        TokenId::ZLayer(token) => (
            "ZLayer",
            "ZLayerToken",
            match token {
                zenui_style::token::ZLayerToken::Base => "Base",
                zenui_style::token::ZLayerToken::Raised => "Raised",
                zenui_style::token::ZLayerToken::Sticky => "Sticky",
                zenui_style::token::ZLayerToken::Overlay => "Overlay",
                zenui_style::token::ZLayerToken::Modal => "Modal",
                zenui_style::token::ZLayerToken::Toast => "Toast",
                zenui_style::token::ZLayerToken::Tooltip => "Tooltip",
            },
        ),
        _ => unreachable!("the class vocabulary only emits style-shaped tokens"),
    };
    let variant_of_id = format_ident!("{variant_of_id}");
    let category = format_ident!("{category}");
    let variant = format_ident!("{variant}");
    quote! {
        ::zenui::style::token::TokenId::#variant_of_id(
            ::zenui::style::token::#category::#variant
        )
    }
}

fn length_unit_tokens(unit: zenui_style::LengthUnit) -> TokenStream {
    match unit {
        zenui_style::LengthUnit::Points => quote! { Points },
        zenui_style::LengthUnit::Em => quote! { Em },
    }
}

fn color_token_variant(token: zenui_style::token::ColorToken) -> &'static str {
    use zenui_style::token::ColorToken;
    match token {
        ColorToken::Background => "Background",
        ColorToken::Surface => "Surface",
        ColorToken::Foreground => "Foreground",
        ColorToken::Muted => "Muted",
        ColorToken::MutedHover => "MutedHover",
        ColorToken::MutedPressed => "MutedPressed",
        ColorToken::MutedForeground => "MutedForeground",
        ColorToken::DisabledForeground => "DisabledForeground",
        ColorToken::Border => "Border",
        ColorToken::Input => "Input",
        ColorToken::Primary => "Primary",
        ColorToken::PrimaryHover => "PrimaryHover",
        ColorToken::PrimaryPressed => "PrimaryPressed",
        ColorToken::PrimaryForeground => "PrimaryForeground",
        ColorToken::Destructive => "Destructive",
        ColorToken::DestructiveHover => "DestructiveHover",
        ColorToken::DestructiveForeground => "DestructiveForeground",
        ColorToken::Ring => "Ring",
        ColorToken::RingBorder => "RingBorder",
        ColorToken::Overlay => "Overlay",
        ColorToken::Shadow => "Shadow",
        ColorToken::Success => "Success",
        ColorToken::Warning => "Warning",
        ColorToken::Info => "Info",
    }
}

fn color_tokens(color: zenui_style::Color) -> TokenStream {
    match color {
        zenui_style::Color::Token(token) => {
            let variant = format_ident!("{}", color_token_variant(token));
            quote! {
                ::zenui::style::Color::Token(::zenui::style::token::ColorToken::#variant)
            }
        }
        zenui_style::Color::Literal(bytes) => {
            let [red, green, blue, alpha] = bytes;
            quote! { ::zenui::style::Color::Literal([#red, #green, #blue, #alpha]) }
        }
    }
}

fn lower_attribute(attribute: &NodeAttribute) -> syn::Result<TokenStream> {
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
            let payload = event_payload(event);
            quote! {{
                let mut zenui_zero_argument = #expression;
                ::zenui::view::#constructor(move |_event: &mut #payload| zenui_zero_argument())
            }}
        } else {
            quote! { ::zenui::view::#constructor(#expression) }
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
        return lower_role(attribute);
    }
    if attr_key.is_semantic() {
        return lower_semantic(attribute, attr_key);
    }
    let key_tokens = attr_key_tokens(attr_key);
    match literal_string(attribute) {
        Some(string) => Ok(quote! { ::zenui::view::keyed_attr(#key, #key_tokens, #string) }),
        None => {
            let expression = expression(attribute)?;
            if let Some(literal) = bool_literal(expression) {
                // 布尔字面量是字面量数据位；显式 once 保留“快照”语义，
                // 变量/表达式仍必须自己选择 once 或读句柄。
                return Ok(quote_spanned! {literal.span()=>
                    ::zenui::view::keyed_attr(#key, #key_tokens, ::zenui::once(#literal))
                });
            }
            let value = if closure_sugar_attribute(attr_key) {
                data_position(expression)?
            } else {
                quote! { #expression }
            };
            Ok(quote_spanned! {expression.span()=>
                ::zenui::view::keyed_attr(#key, #key_tokens, #value)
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
fn lower_role(attribute: &rstml::node::KeyedAttribute) -> syn::Result<TokenStream> {
    if let Some(literal) = role_literal(attribute) {
        let role = Role::from_name(&literal)
            .map_err(|error| syn::Error::new_spanned(&attribute.key, error.to_string()))?;
        let role = vocabulary_role_tokens(role);
        return Ok(quote! { ::zenui::view::semantic_role(#role) });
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
        ::zenui::view::semantic_role(#expression)
    })
}

/// 一条类型化语义属性；值形状在展开期按登记键选择。
fn lower_semantic(
    attribute: &rstml::node::KeyedAttribute,
    key: AttrKey,
) -> syn::Result<TokenStream> {
    let expression = expression(attribute)?;
    match key {
        AttrKey::Label => {
            reject_non_text_literal(key, expression)?;
            let value = semantic_value(expression, key)?;
            Ok(quote_spanned! {expression.span()=>
                ::zenui::view::semantic_label(#value)
            })
        }
        AttrKey::Pressed
        | AttrKey::Highlighted
        | AttrKey::Indeterminate
        | AttrKey::Selected
        | AttrKey::Expanded
        | AttrKey::ReadOnly
        | AttrKey::Required
        | AttrKey::Invalid => {
            let key_tokens = attr_key_tokens(key);
            if let Some(literal) = bool_literal(expression) {
                // 裸布尔与数据属性一致：显式 once 保留“快照”语义。
                return Ok(quote_spanned! {literal.span()=>
                    ::zenui::view::semantic_state(#key_tokens, ::zenui::once(#literal))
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
            let value = semantic_value(expression, key)?;
            Ok(quote_spanned! {expression.span()=>
                ::zenui::view::semantic_state(#key_tokens, #value)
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
            let key_tokens = attr_key_tokens(key);
            Ok(quote_spanned! {expression.span()=>
                ::zenui::view::semantic_relation(#key_tokens, #value)
            })
        }
        AttrKey::Orientation | AttrKey::Level | AttrKey::ValueMin | AttrKey::ValueMax => {
            reject_non_text_literal(key, expression)?;
            let key_tokens = attr_key_tokens(key);
            let value = semantic_value(expression, key)?;
            Ok(quote_spanned! {expression.span()=>
                ::zenui::view::semantic_text(#key_tokens, #value)
            })
        }
        AttrKey::Role
        | AttrKey::Value
        | AttrKey::Checked
        | AttrKey::Disabled
        | AttrKey::Id
        | AttrKey::Type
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
fn semantic_value(expression: &Expr, key: AttrKey) -> syn::Result<TokenStream> {
    if closure_sugar_attribute(key) {
        data_position(expression)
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

/// 登记角色到 facade 路径的 token；展开只引用规范路径。
fn vocabulary_role_tokens(role: Role) -> TokenStream {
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
        Role::ScrollView => quote! { ScrollView },
        Role::Image => quote! { Image },
        Role::Link => quote! { Link },
        Role::Menu => quote! { Menu },
        Role::MenuItem => quote! { MenuItem },
        Role::Main => quote! { Main },
        Role::Spacer => quote! { Spacer },
    };
    quote! { ::zenui::style::vocabulary::Role::#variant }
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
fn event_payload(event: &str) -> TokenStream {
    match event {
        "click" | "click_capture" | "click_bubble" | "dblclick" => {
            quote! { ::zenui::view::ClickEvent }
        }
        "contextmenu" | "contextmenu_capture" | "contextmenu_bubble" => {
            quote! { ::zenui::view::ContextMenuEvent }
        }
        "input" => quote! { ::zenui::view::InputEvent },
        "change" => quote! { ::zenui::view::ChangeEvent },
        "submit" => quote! { ::zenui::view::SubmitEvent },
        "keydown" | "keydown_capture" | "keydown_bubble" => quote! { ::zenui::view::KeyEvent },
        "focus" => quote! { ::zenui::view::FocusEvent },
        "blur" => quote! { ::zenui::view::BlurEvent },
        "compositionstart" | "compositionupdate" | "compositionend" | "compositioncancel" => {
            quote! { ::zenui::view::CompositionEvent }
        }
        event if event.starts_with("pointer") => quote! { ::zenui::view::PointerEvent },
        event if event.starts_with("wheel") => quote! { ::zenui::view::WheelEvent },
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
fn data_position(expression: &Expr) -> syn::Result<TokenStream> {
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
        ::zenui::memo(#closure)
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
        let plan = children_plan(element)?;
        quote! { .children(#plan) }
    };
    Ok(quote! {
        ::zenui::view::component(#label, move || {
            #component::builder() #(#setters)* #children .mount()
        })
    })
}

fn lower_show(element: &NodeElement<rstml::Infallible>) -> syn::Result<TokenStream> {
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
        Some(literal) => quote! { ::zenui::once(#literal) },
        None => data_position(when)?,
    };
    let then = children_plan(element)?;
    let fallback = match fallback {
        Some(expression) => quote! {
            ::core::option::Option::Some(::core::convert::Into::into(#expression))
        },
        None => quote! { ::core::option::Option::None },
    };
    Ok(quote_spanned! {element.span()=>
        ::zenui::view::show(#when, #then, #fallback)
    })
}

fn lower_for(element: &NodeElement<rstml::Infallible>) -> syn::Result<TokenStream> {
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
                ::zenui::view::for_each_windowed(
                    ::zenui::view::for_source(&#store, #each),
                    #key,
                    #row_height,
                    #block,
                )
            }
        }
        (Some(store), None) => {
            let store = block_tail(store);
            quote_spanned! {element.span()=>
                ::zenui::view::for_each(
                    ::zenui::view::for_source(&#store, #each),
                    #key,
                    #block,
                )
            }
        }
        (None, Some(row_height)) => quote_spanned! {element.span()=>
            ::zenui::view::for_each_windowed(#each, #key, #row_height, #block)
        },
        (None, None) => quote_spanned! {element.span()=>
            ::zenui::view::for_each(#each, #key, #block)
        },
    })
}

fn children_plan(element: &NodeElement<rstml::Infallible>) -> syn::Result<TokenStream> {
    let nodes = element
        .children
        .iter()
        .map(lower_node)
        .collect::<syn::Result<Vec<_>>>()?;
    Ok(quote! {
        move || ::core::result::Result::Ok(
            ::zenui::view::MountPlan::new(::std::vec![#(#nodes),*])
        )
    })
}

fn expand_component(item: TokenStream) -> syn::Result<TokenStream> {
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
            self.#field.ok_or_else(|| ::zenui::MountError::missing_prop(stringify!(#field)))?
        });
    }

    let body = &function.block;
    Ok(quote! {
        #visibility struct #name;

        #[allow(non_camel_case_types)]
        #visibility struct #builder_name {
            #(#fields),*
        }

        impl #name {
            pub fn builder() -> #builder_name {
                #builder_name { #(#defaults),* }
            }
        }

        impl #builder_name {
            #(#setters)*

            pub fn mount(self) -> ::zenui::MountResult<::zenui::MountPlan> {
                #render_name(#(#arguments),*)
            }
        }

        fn #render_name(#(#parameters),*) -> ::zenui::MountResult<::zenui::MountPlan> {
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
mod tests {
    use super::*;
    use quote::quote;

    #[test]
    fn unsupported_events_are_rejected() {
        let error = expand(quote! { <button on:paste={move || {}} /> }).unwrap_err();
        assert_eq!(error.to_string(), "unknown event `paste`");
    }

    #[test]
    fn unknown_intrinsic_tags_name_the_bad_token() {
        let error = expand(quote! { <widget>"Add"</widget> }).unwrap_err();
        assert_eq!(error.to_string(), "unknown intrinsic `widget`");
    }

    #[test]
    fn unknown_attributes_name_the_bad_token() {
        let error = expand(quote! { <button bogus="Add">"Add"</button> }).unwrap_err();
        assert_eq!(error.to_string(), "unknown attribute `bogus`");
    }

    #[test]
    fn unknown_literal_roles_name_the_bad_token() {
        let error = expand(quote! { <view role="marquee" /> }).unwrap_err();
        assert_eq!(error.to_string(), "unknown role `marquee`");
        let error = expand(quote! { <view role={"marquee"} /> }).unwrap_err();
        assert_eq!(error.to_string(), "unknown role `marquee`");
    }

    #[test]
    fn registered_roles_and_aliases_lower_to_typed_semantics() {
        let expanded = expand(quote! {
            <view role="treeitem" aria:label="row" aria:pressed={true} selected={true} />
        })
        .expect("registered roles and aliases lower");
        let tokens = expanded.to_string();
        assert!(tokens.contains("semantic_role"), "{tokens}");
        assert!(tokens.contains("Role :: TreeItem"), "{tokens}");
        assert!(tokens.contains("semantic_label"), "{tokens}");
        assert!(tokens.contains("semantic_state"), "{tokens}");
        assert!(tokens.contains("AttrKey :: Pressed"), "{tokens}");
        assert!(tokens.contains("AttrKey :: Selected"), "{tokens}");
        assert!(!tokens.contains("keyed_attr"), "no attribute data path");
        assert!(
            tokens.contains("intrinsic_element") || tokens.contains("intrinsic_styled_element"),
            "{tokens}"
        );
        assert!(tokens.contains("Intrinsic :: View"), "{tokens}");
    }

    #[test]
    fn dynamic_role_keeps_the_expression_path() {
        let expanded = expand(quote! { <view role={role} /> })
            .expect("a dynamic role keeps the non-closure path");
        let tokens = expanded.to_string();
        assert!(tokens.contains("semantic_role"), "{tokens}");
        assert!(tokens.contains("role"), "{tokens}");
        assert!(!tokens.contains("memo"), "{tokens}");
    }

    #[test]
    fn unknown_aria_attributes_name_the_bad_token_and_the_migration() {
        let error = expand(quote! { <view aria:modal="true" /> }).unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains("unknown aria attribute `aria:modal`"),
            "{message}"
        );
        assert!(message.contains("aria:label"), "{message}");
        assert!(message.contains("selected"), "{message}");
    }

    #[test]
    fn state_and_text_semantics_reject_wrong_literal_shapes() {
        let error = expand(quote! { <view selected="yes" /> }).unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains("selected expects a bool, not a string literal"),
            "{message}"
        );
        assert!(message.contains("Signal<bool>"), "{message}");

        let error = expand(quote! { <view level={2} /> }).unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains("level expects text, not an integer literal"),
            "{message}"
        );
        assert!(message.contains("Read<String>"), "{message}");

        let error = expand(quote! { <view role={42} /> }).unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains("role expects a registered role name"),
            "{message}"
        );
        assert!(message.contains("Role::Dialog"), "{message}");
    }

    #[test]
    fn focus_and_blur_events_are_supported() {
        expand(quote! {
            <button
                on:focus={move |_event: FocusEvent| {}}
                on:blur={move |_event: BlurEvent| {}}
            />
        })
        .expect("focus and blur lower to typed handlers");
    }

    #[test]
    fn composition_events_are_supported() {
        expand(quote! {
            <text-input
                on:compositionstart={move |_event: CompositionEvent| {}}
                on:compositionupdate={move |_event: CompositionEvent| {}}
                on:compositionend={move |_event: CompositionEvent| {}}
                on:compositioncancel={move |_event: CompositionEvent| {}}
            />
        })
        .expect("composition events lower to typed handlers");
    }

    #[test]
    fn context_menu_events_are_supported() {
        expand(quote! {
            <view
                on:contextmenu={move |_event: &mut ContextMenuEvent| {}}
                on:contextmenu_capture={move |_event: &mut ContextMenuEvent| {}}
                on:contextmenu_bubble={move || {}}
            />
        })
        .expect("context menu events lower to typed handlers");
    }

    #[test]
    fn ref_binds_intrinsic_elements_through_the_typed_constructor() {
        let expanded = expand(quote! {
            <button ref={handle} aria:label="action">"Run"</button>
        })
        .expect("a ref lowers to the typed constructor");
        let tokens = expanded.to_string();
        assert!(tokens.contains("intrinsic_element_with_ref"), "{tokens}");
        assert!(tokens.contains("handle"), "{tokens}");
        assert!(!tokens.contains("keyed_attr"), "ref is not an attribute");
        assert!(
            !tokens.contains("\"ref\""),
            "ref never reaches the snapshot"
        );

        let expanded = expand(quote! {
            <view ref={handle} class="p-2" />
        })
        .expect("a styled ref keeps the styled constructor");
        let tokens = expanded.to_string();
        assert!(
            tokens.contains("intrinsic_styled_element_with_ref"),
            "{tokens}"
        );
    }

    #[test]
    fn duplicate_refs_and_component_refs_are_rejected() {
        let error = expand(quote! {
            <view ref={first} ref={second} />
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "duplicate ref attribute");

        let error = expand(quote! {
            <Widget ref={handle} />
        })
        .unwrap_err();
        assert!(
            error.to_string().contains("`ref` binds intrinsic elements"),
            "{error}"
        );

        let error = expand(quote! {
            <view ref="node-id" />
        })
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("ref expects an ElementRef created in component setup"),
            "{error}"
        );
    }

    #[test]
    fn relation_attributes_accept_only_element_refs() {
        let expanded = expand(quote! {
            <view labelled-by={title} described-by={caption} controls={toggle} />
        })
        .expect("relations lower through the unified constructor");
        let tokens = expanded.to_string();
        assert_eq!(tokens.matches("semantic_relation").count(), 3, "{tokens}");
        assert!(!tokens.contains("semantic_text"), "{tokens}");
        assert!(!tokens.contains("zenui :: memo"), "{tokens}");
    }

    #[test]
    fn relation_attributes_reject_text_and_closures() {
        let error = expand(quote! {
            <view labelled-by="caption" />
        })
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("labelled-by expects an ElementRef, not a string literal"),
            "{error}"
        );

        let error = expand(quote! {
            <view controls={|| ids.get()} />
        })
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("controls expects an ElementRef, not a closure"),
            "{error}"
        );
    }

    #[test]
    fn show_requires_when() {
        let error = expand(quote! { <Show><text>"x"</text></Show> }).unwrap_err();
        assert!(error.to_string().contains("Show needs `when`"));
    }

    #[test]
    fn components_must_return_a_mount_result() {
        let error = expand_component(quote! { fn Bad() -> u8 { 0 } }).unwrap_err();
        assert!(error.to_string().contains("MountResult"));
    }

    #[test]
    fn data_position_closures_lower_to_implicit_memos() {
        let expanded = expand(quote! {
            <view>
                <text>{|| format!("{}", count.get())}</text>
                <button disabled={|| count.get() == 0}>"Clear"</button>
                <view style:color={|| tint.get()} />
                <Show when={|| shown.get()}><text>"Shown"</text></Show>
            </view>
        })
        .expect("data closures lower");
        let tokens = expanded.to_string();
        assert_eq!(
            tokens.matches("zenui :: memo").count(),
            4,
            "text, attribute, style and Show positions each become a memo: {tokens}"
        );
    }

    #[test]
    fn event_and_factory_closures_are_not_data_memos() {
        let expanded = expand(quote! {
            <button on:click={|| save()}>"Save"</button>
        })
        .expect("event closures lower as handlers");
        assert!(
            !expanded.to_string().contains("memo"),
            "an event handler is not a data position"
        );

        let expanded = expand(quote! {
            <For each={rows} key={|row| row.id}>
                {|row| Ok(MountPlan::new(vec![]))}
            </For>
        })
        .expect("For key and row factory lower as closures");
        assert!(
            !expanded.to_string().contains("memo"),
            "For key and the row factory are not data positions"
        );
    }

    #[test]
    fn zero_argument_event_closures_wrap_every_payload_slot() {
        let expanded = expand(quote! {
            <view>
                <button
                    on:dblclick={|| save()}
                    on:click_capture={|| save()}
                    on:click_bubble={|| save()}
                >"Click"</button>
                <checkbox on:change={|| save()} />
                <text-input
                    on:input={|| save()}
                    on:keydown={|| save()}
                    on:keydown_capture={|| save()}
                    on:focus={|| save()}
                    on:blur={|| save()}
                    on:compositionstart={|| save()}
                />
                <form on:submit={|| save()} />
            </view>
        })
        .expect("zero-argument event closures lower to typed handlers");
        let tokens = expanded.to_string();
        assert_eq!(
            tokens.matches("move | _event : & mut").count(),
            11,
            "each non-click event slot wraps the zero-argument closure: {tokens}"
        );
        assert!(
            !tokens.contains("on_input_string"),
            "a zero-argument input handler takes the typed payload path: {tokens}"
        );
    }

    #[test]
    fn role_is_not_a_closure_position() {
        let expanded = expand(quote! {
            <view role={|| Role::Group} />
        })
        .expect("role keeps the expression; the type check rejects a closure");
        assert!(
            !expanded.to_string().contains("memo"),
            "role needs a typed Role read source, not an implicit memo"
        );
    }

    #[test]
    fn data_position_closures_must_take_no_arguments() {
        let error = expand(quote! {
            <button disabled={|value: bool| value}>"Blocked"</button>
        })
        .unwrap_err();
        assert!(error.to_string().contains("take no arguments"));
    }

    #[test]
    fn style_literals_name_the_expected_type_and_constructor() {
        let error = expand(quote! { <view style:height="tall" /> }).unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains("style:height expects a Length, not a string literal"),
            "{message}"
        );
        assert!(message.contains("px(12.0)"), "{message}");

        let error = expand(quote! { <view style:width=12 /> }).unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains("style:width expects a Length, not an integer literal"),
            "{message}"
        );

        let error = expand(quote! { <view style:opacity=-1.0 /> }).unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains("style:opacity expects an Opacity, not a float literal"),
            "{message}"
        );
        assert!(message.contains("Opacity::percent(50)"), "{message}");

        let error = expand(quote! { <view style:color="red" /> }).unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains("style:color expects a Color, not a string literal"),
            "{message}"
        );
        assert!(message.contains("Color::Token"), "{message}");
        assert!(!message.contains("plan.rs"), "{message}");
    }

    #[test]
    fn stacking_classes_lower_to_z_layer_declarations() {
        let expanded =
            expand(quote! { <view class="absolute z-overlay" /> }).expect("stacking classes lower");
        let tokens = expanded.to_string();
        assert!(tokens.contains("ZIndex"), "{tokens}");
        assert!(tokens.contains("ZLayerToken :: Overlay"), "{tokens}");
    }

    #[test]
    fn class_errors_mark_the_bad_token_in_the_message() {
        let error = expand(quote! {
            <button class="p-2 nope gap-4">"Add"</button>
        })
        .unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains("unknown class token `nope` at 0-based character offset 4"),
            "{message}"
        );
        assert!(message.contains("^^^^"), "{message}");
        assert!(message.contains("p-2 nope gap-4"), "{message}");
    }
}
