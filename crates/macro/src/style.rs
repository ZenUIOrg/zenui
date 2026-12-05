//! class 与样式声明的展开期降级：封闭词表解析、诊断与类型化 token。

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote, quote_spanned};
use syn::spanned::Spanned;
use zenui_style::{Condition, Property, StyleDeclaration, StyleValue};

use super::{expression, literal_string};

/// 把 `class` 属性降成 `ClassList` 表达式。
///
/// 字面量在展开期按封闭词表解析；表达式位置只接受能转成 `ClassList` 的类型
/// （`ClassList`、`&'static [StyleDeclaration]` 或 `Vec<StyleDeclaration>`），
/// 字符串不是其中之一，因此运行时仍然没有 CSS 字符串入口。
pub(crate) fn lower_class(
    attribute: &rstml::node::KeyedAttribute,
    root: &syn::Path,
) -> syn::Result<TokenStream> {
    let expression = expression(attribute)?;
    let Some(text) = literal_string(attribute) else {
        return Ok(quote_spanned! {expression.span()=> #expression });
    };
    // 宏在编译期驻留字面量：展开后的数据属性条件值是 `&'static str`，驻留量
    // 等于被编译单元里的 class 字面量数，不进入产物运行时。
    let text: &'static str = Box::leak(text.into_boxed_str());
    let declarations = zenui_style::parse_class_literal(text)
        .map_err(|errors| class_errors(expression.span(), text, &errors))?;
    let declarations = declarations
        .iter()
        .map(|declaration| declaration_tokens(declaration, root));
    Ok(quote! {
        #root::view::ClassList::from_static(const { &[#(#declarations),*] })
    })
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

fn data_key_tokens(key: zenui_style::vocabulary::DataKey, root: &syn::Path) -> TokenStream {
    // DataKey 的派发 Debug 名就是变体名；重命名会让生成的代码引用不存在的
    // 变体而在编译期失败。
    let variant = format_ident!("{key:?}");
    quote! { #root::style::vocabulary::DataKey::#variant }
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
        Condition::Closed => quote! { #root::style::Condition::Closed },
        Condition::Unchecked => quote! { #root::style::Condition::Unchecked },
        Condition::Attr { key, value } => {
            let key = data_key_tokens(key, root);
            match value {
                Some(value) => quote! {
                    #root::style::Condition::Attr { key: #key, value: Some(#value) }
                },
                None => quote! {
                    #root::style::Condition::Attr { key: #key, value: None }
                },
            }
        }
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

/// 属性到同名 token 标识符的映射：每个 `Property` 变体与它生成的标识符同名。
fn property_tokens(property: Property) -> TokenStream {
    let variant = format_ident!("{property:?}");
    quote! { #variant }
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
        StyleValue::Center => quote! { #root::style::StyleValue::Center },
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
        StyleValue::Shrink => quote! { #root::style::StyleValue::Shrink },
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
        StyleValue::Animation(value) => {
            let variant = variant_tokens!(value, zenui_style::LoopAnimation, None, Spin, Pulse);
            quote! {
                #root::style::StyleValue::Animation(
                    #root::style::LoopAnimation::#variant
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

/// class 词表产生的 token 类别；类别枚举与变体名来自 token 类型派生的
/// `Debug`。生成的路径写回配置宏根的 `style::token`，因此重命名 token 变体
/// 会让宏展开在编译期失败，而不是静默生成旧名称。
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
        TokenId::Opacity(token) => ("OpacityToken", format!("{token:?}")),
        TokenId::Transform(token) => ("TransformToken", format!("{token:?}")),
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
        zenui_style::LengthUnit::Percent => quote! { Percent },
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
        zenui_style::Color::TokenAlpha(token, percent) => {
            let variant = format_ident!("{token:?}");
            quote! {
                #root::style::Color::TokenAlpha(
                    #root::style::token::ColorToken::#variant,
                    #percent,
                )
            }
        }
        zenui_style::Color::Literal(bytes) => {
            let [red, green, blue, alpha] = bytes;
            quote! { #root::style::Color::Literal([#red, #green, #blue, #alpha]) }
        }
    }
}
