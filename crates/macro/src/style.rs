//! class 与样式声明的展开期降级：封闭词表解析、诊断与类型化 token。

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote, quote_spanned};
use syn::spanned::Spanned;
use zenui_style::{Condition, Layer, Property, StyleDeclaration, StyleValue};

use super::{data_position, expression, literal_string};

/// `class` 属性的展开结果。
pub(crate) struct ClassLowering {
    /// 旧路径的静态声明列表表达式（仅纯旧词表静态元素使用）。
    pub(crate) list: Option<TokenStream>,
    /// 动态 `class={expr}` 表达式（供 intrinsic 经 `with_class_input` 与组件经 `.class(...)` 使用）。
    pub(crate) dynamic_expr: Option<TokenStream>,
    /// 新引擎编译下沉后的 `&'static Sheet` 表达式（`Sheet::interned_lowered_class(...)`）。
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
            list: None,
            dynamic_expr: None,
            compiled_sheet: None,
            tokens: Vec::new(),
            hooks: Vec::new(),
            span: Span::call_site(),
        }
    }
}

/// 把 `class` 属性降成声明列表、已编译下沉表或动态 `IntoClass` 表达式。
///
/// - 表达式位置 `class={expr}`：接受 `ClassList`、`Signal<String>`、`Memo<String>`、
///   `Read<String>`、`once(...)` 或无参闭包（降为 `memo(...)`）；裸 `&str`/`String` 仍被拒绝。
/// - 纯旧封闭词表字面量且无 `css!` 作用域、无 `style="..."`、无 `group`/`peer` 标记时，
///   保留旧 `ClassList` 路径以维持既有黄金与行为零漂移；
/// - 凡触及 `css!`、`style="..."`、内置标记或新 Tailwind 4.3.5 语法的静态字面量，
///   整条 `class` 走 `DesignSystem::zenui` + `CapabilityMatrix::CURRENT` 统一级联（单元素单引擎）。
pub(crate) fn lower_class(
    attribute: &rstml::node::KeyedAttribute,
    root: &syn::Path,
    scoped: bool,
    has_raw_style: bool,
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

    let has_markers = found.iter().any(|(_, token)| is_marker(token));
    if !scoped && !has_raw_style && !has_markers {
        // 宏在编译期驻留字面量：仅当整串完全命中既有封闭词表时走零漂移旧路径。
        let leaked: &'static str = Box::leak(text.clone().into_boxed_str());
        if let Ok(parsed) = zenui_style::parse_class_literal(leaked) {
            let declarations = parsed
                .iter()
                .map(|declaration| declaration_tokens(declaration, root));
            return Ok(ClassLowering {
                list: Some(quote! {
                    #root::view::ClassList::from_static(const { &[#(#declarations),*] })
                }),
                tokens,
                span,
                ..ClassLowering::default()
            });
        }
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

/// `group`、`peer` 与它们的具名形式是内置变体标记，不是 hook。
fn is_marker(token: &str) -> bool {
    matches!(token, "group" | "peer")
        || token
            .strip_prefix("group/")
            .or_else(|| token.strip_prefix("peer/"))
            .is_some_and(|name| !name.is_empty())
}

/// 字面量里的 token 与各自的字符偏移。
fn tokens_with_offsets(text: &str) -> Vec<(usize, &str)> {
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
    let layers = condition.layers();
    match layers {
        [] => quote! { #root::style::Condition::BASE },
        [layer] => {
            let layer = layer_tokens(*layer, root);
            quote! { #root::style::Condition::single(#layer) }
        }
        layers => {
            let layers = layers.iter().map(|layer| layer_tokens(*layer, root));
            quote! { #root::style::Condition::from_layers([#(#layers),*]) }
        }
    }
}

fn layer_tokens(layer: Layer, root: &syn::Path) -> TokenStream {
    match layer {
        Layer::Attr { key, value } => {
            let key = data_key_tokens(key, root);
            match value {
                Some(value) => quote! {
                    #root::style::Layer::Attr { key: #key, value: ::core::option::Option::Some(#value) }
                },
                None => quote! {
                    #root::style::Layer::Attr { key: #key, value: ::core::option::Option::None }
                },
            }
        }
        Layer::ViewportWidth(breakpoint) => {
            let breakpoint = breakpoint_tokens(breakpoint);
            quote! { #root::style::Layer::ViewportWidth(#root::style::Breakpoint::#breakpoint) }
        }
        Layer::ViewportHeight(breakpoint) => {
            let breakpoint = breakpoint_tokens(breakpoint);
            quote! { #root::style::Layer::ViewportHeight(#root::style::Breakpoint::#breakpoint) }
        }
        Layer::ContainerWidth(breakpoint) => {
            let breakpoint = breakpoint_tokens(breakpoint);
            quote! { #root::style::Layer::ContainerWidth(#root::style::Breakpoint::#breakpoint) }
        }
        Layer::ContainerHeight(breakpoint) => {
            let breakpoint = breakpoint_tokens(breakpoint);
            quote! { #root::style::Layer::ContainerHeight(#root::style::Breakpoint::#breakpoint) }
        }
        // 其余变体没有载荷；派发 Debug 名就是变体名，重命名会让生成的代码
        // 引用不存在的变体而在编译期失败。
        layer => {
            let variant = format_ident!("{layer:?}");
            quote! { #root::style::Layer::#variant }
        }
    }
}

fn breakpoint_tokens(breakpoint: zenui_style::Breakpoint) -> TokenStream {
    match breakpoint {
        zenui_style::Breakpoint::Small => quote! { Small },
        zenui_style::Breakpoint::Medium => quote! { Medium },
        zenui_style::Breakpoint::Large => quote! { Large },
        zenui_style::Breakpoint::XLarge => quote! { XLarge },
        zenui_style::Breakpoint::ThreeXLarge => quote! { ThreeXLarge },
        zenui_style::Breakpoint::FourXLarge => quote! { FourXLarge },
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
            quote! { #root::style::StyleValue::Overflow(#root::style::Overflow::#overflow) }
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
