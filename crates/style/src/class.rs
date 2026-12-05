//! class 字面量解析：封闭 utility 词表到类型化声明的展开。
//!
//! 展开发生在宏展开期与直接调用 [`crate::parse_class_literal`] 时；解析器只
//! 产生 [`crate::StyleDeclaration`]，不读取主题、不保存状态。token 引用在
//! 场景构建时按属性类别解析。

use crate::token::{
    BorderWidthToken, ColorToken, FontSizeToken, FontWeightToken, LetterSpacingToken,
    LineHeightToken, MotionDurationToken, MotionEasingToken, OpacityToken, RadiusToken,
    ScrollbarWidthToken, ShadowToken, SpacingToken, TokenId, TransformToken, ZLayerToken,
};
use crate::vocabulary::DataKey;
use crate::{
    AlignSelf, AspectRatio, BorderStyle, Breakpoint, Color, Condition, ContainerType, Cursor,
    Display, GridAutoFlow, GridSpan, GridTemplate, GridTrack, ImageAlignX, ImageAlignY, Layer,
    LoopAnimation, MAX_LAYERS, ObjectFit, Overflow, OverflowWrap, Position, Property,
    StyleDeclaration, StyleValue, TextAlign, TextDecoration, TextOverflow, TextWrapMode,
    Transition, WordBreak,
};

/// 一个无法解析的 class token。`offset` 是 token 在字面量中的字符偏移。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassError {
    token: String,
    offset: usize,
    message: &'static str,
}

impl ClassError {
    /// 无法解析的 token 文本。
    pub fn token(&self) -> &str {
        &self.token
    }

    /// token 在字面量中的字符偏移。
    pub const fn offset(&self) -> usize {
        self.offset
    }

    /// 稳定的诊断文本，不带 token 与偏移。
    pub const fn message(&self) -> &'static str {
        self.message
    }
}

/// 把 class 字面量解析为有顺序的类型化声明。
///
/// 字面量必须是 `'static`：数据属性条件的值直接借用字面量，使声明保持
/// `Copy` 并能进入 `&'static` 配方表。需要动态拼接时解析已登记的片段，
/// 再用 [`crate::StyleDeclaration`] 组合。
///
/// # Errors
///
/// 返回字面量中的全部坏 token；顺序与它们在字面量中出现的顺序一致。
/// 未登记的条件、超过 [`MAX_LAYERS`] 的叠加，以及状态变体里的非绘制属性
/// 都是错误。
pub fn parse_class_literal(text: &'static str) -> Result<Vec<StyleDeclaration>, Vec<ClassError>> {
    let mut declarations = Vec::new();
    let mut errors = Vec::new();
    for (token, offset) in tokens(text) {
        let mut error = |message| {
            errors.push(ClassError {
                token: token.to_owned(),
                offset,
                message,
            });
        };
        match parse_token(token) {
            Ok(parsed)
                if parsed.iter().any(|declaration| {
                    declaration.condition().is_state_variant() && !declaration.property().is_paint()
                }) =>
            {
                error("state variants may only set paint properties");
            }
            Ok(parsed)
                if parsed.iter().any(|declaration| {
                    declaration.property() == Property::Container
                        && !declaration.condition().is_base()
                }) =>
            {
                error("the container class is declared unconditionally");
            }
            Ok(mut parsed) => declarations.append(&mut parsed),
            Err(message) => error(message),
        }
    }
    if errors.is_empty() {
        Ok(declarations)
    } else {
        Err(errors)
    }
}

/// 按字符遍历，保留每个 token 的文本与字符偏移。class 字面量很小，
/// 不需要更复杂的词法分析。
fn tokens(text: &'static str) -> Vec<(&'static str, usize)> {
    let mut tokens = Vec::new();
    let mut start: Option<(usize, usize)> = None;
    for (char_offset, (byte, character)) in text.char_indices().enumerate() {
        if character.is_whitespace() {
            if let Some((start_byte, start_char)) = start.take() {
                tokens.push((&text[start_byte..byte], start_char));
            }
        } else if start.is_none() {
            start = Some((byte, char_offset));
        }
    }
    if let Some((start_byte, start_char)) = start {
        tokens.push((&text[start_byte..], start_char));
    }
    tokens
}

fn parse_token(token: &'static str) -> Result<Vec<StyleDeclaration>, &'static str> {
    let (condition, token) = split_condition(token)?;
    let (token, alpha) = split_alpha(token)?;
    let mut declarations = Vec::new();
    let mut push = |property, value| {
        declarations.push(StyleDeclaration::new(property, value, condition));
    };
    match token {
        "flex" => push(Property::Display, StyleValue::Display(Display::Flex)),
        "grid" => push(Property::Display, StyleValue::Display(Display::Grid)),
        "flex-row" => push(Property::FlexDirection, StyleValue::Row),
        "flex-col" => push(Property::FlexDirection, StyleValue::Column),
        "flex-wrap" => push(Property::FlexWrap, StyleValue::Wrap),
        "items-center" => push(Property::AlignItems, StyleValue::CenterItems),
        "justify-between" => push(Property::JustifyContent, StyleValue::SpaceBetween),
        "justify-center" => push(Property::JustifyContent, StyleValue::Center),
        "w-full" => push(Property::Width, StyleValue::FullWidth),
        "h-full" => push(Property::Height, StyleValue::FullHeight),
        "overflow-visible" => push_overflow(&mut push, Overflow::Visible, (true, true)),
        "overflow-hidden" => push_overflow(&mut push, Overflow::Hidden, (true, true)),
        "overflow-scroll" => push_overflow(&mut push, Overflow::Scroll, (true, true)),
        "overflow-auto" => push_overflow(&mut push, Overflow::Auto, (true, true)),
        "overflow-x-visible" => push_overflow(&mut push, Overflow::Visible, (true, false)),
        "overflow-x-hidden" => push_overflow(&mut push, Overflow::Hidden, (true, false)),
        "overflow-x-scroll" => push_overflow(&mut push, Overflow::Scroll, (true, false)),
        "overflow-x-auto" => push_overflow(&mut push, Overflow::Auto, (true, false)),
        "overflow-y-visible" => push_overflow(&mut push, Overflow::Visible, (false, true)),
        "overflow-y-hidden" => push_overflow(&mut push, Overflow::Hidden, (false, true)),
        "overflow-y-scroll" => push_overflow(&mut push, Overflow::Scroll, (false, true)),
        "overflow-y-auto" => push_overflow(&mut push, Overflow::Auto, (false, true)),
        "scrollbar-auto" => push_scrollbar_width(&mut push, ScrollbarWidthToken::Default),
        "scrollbar-thin" => push_scrollbar_width(&mut push, ScrollbarWidthToken::Thin),
        "scrollbar-none" => push_scrollbar_width(&mut push, ScrollbarWidthToken::None),
        // 尺寸条件的查询容器：`container` 只响应宽度条件，`container-size`
        // 同时响应宽度与高度条件。容器声明是基础样式，条件变体在展开期拒绝。
        "container" => push(
            Property::Container,
            StyleValue::Container(ContainerType::InlineSize),
        ),
        "container-size" => push(
            Property::Container,
            StyleValue::Container(ContainerType::Size),
        ),
        "static" => push(Property::Position, StyleValue::Position(Position::Static)),
        "relative" => push(Property::Position, StyleValue::Position(Position::Relative)),
        "absolute" => push(Property::Position, StyleValue::Position(Position::Absolute)),
        "z-base" => push_layer(&mut push, ZLayerToken::Base),
        "z-raised" => push_layer(&mut push, ZLayerToken::Raised),
        "z-sticky" => push_layer(&mut push, ZLayerToken::Sticky),
        "z-overlay" => push_layer(&mut push, ZLayerToken::Overlay),
        "z-modal" => push_layer(&mut push, ZLayerToken::Modal),
        "z-toast" => push_layer(&mut push, ZLayerToken::Toast),
        "z-tooltip" => push_layer(&mut push, ZLayerToken::Tooltip),
        "aspect-square" => push(
            Property::AspectRatio,
            StyleValue::AspectRatio(AspectRatio::new(1, 1)),
        ),
        "aspect-video" => push(
            Property::AspectRatio,
            StyleValue::AspectRatio(AspectRatio::new(16, 9)),
        ),
        "flex-1" => push(Property::FlexGrow, StyleValue::Grow),
        "shrink-0" => push(Property::FlexShrink, StyleValue::Shrink),
        "self-start" => push(Property::AlignSelf, StyleValue::AlignSelf(AlignSelf::Start)),
        "self-center" => push(
            Property::AlignSelf,
            StyleValue::AlignSelf(AlignSelf::Center),
        ),
        "self-end" => push(Property::AlignSelf, StyleValue::AlignSelf(AlignSelf::End)),
        "self-stretch" => push(
            Property::AlignSelf,
            StyleValue::AlignSelf(AlignSelf::Stretch),
        ),
        "text-start" => push(Property::TextAlign, StyleValue::TextAlign(TextAlign::Start)),
        "text-left" => push(Property::TextAlign, StyleValue::TextAlign(TextAlign::Left)),
        "text-center" => push(
            Property::TextAlign,
            StyleValue::TextAlign(TextAlign::Center),
        ),
        "text-right" => push(Property::TextAlign, StyleValue::TextAlign(TextAlign::Right)),
        "text-end" => push(Property::TextAlign, StyleValue::TextAlign(TextAlign::End)),
        // `truncate` 是单行截断的复合写法：不换行，并以省略号收尾。
        "truncate" => {
            push(
                Property::TextWrap,
                StyleValue::TextWrap(TextWrapMode::NoWrap),
            );
            push(
                Property::TextOverflow,
                StyleValue::TextOverflow(TextOverflow::Ellipsis),
            );
        }
        "text-ellipsis" => push(
            Property::TextOverflow,
            StyleValue::TextOverflow(TextOverflow::Ellipsis),
        ),
        "text-clip" => push(
            Property::TextOverflow,
            StyleValue::TextOverflow(TextOverflow::Clip),
        ),
        "whitespace-normal" => push(Property::TextWrap, StyleValue::TextWrap(TextWrapMode::Wrap)),
        "whitespace-nowrap" => push(
            Property::TextWrap,
            StyleValue::TextWrap(TextWrapMode::NoWrap),
        ),
        "break-normal" => push(
            Property::WordBreak,
            StyleValue::WordBreak(WordBreak::Normal),
        ),
        "break-all" => push(
            Property::WordBreak,
            StyleValue::WordBreak(WordBreak::BreakAll),
        ),
        "break-keep" => push(
            Property::WordBreak,
            StyleValue::WordBreak(WordBreak::KeepAll),
        ),
        "break-words" => push(
            Property::OverflowWrap,
            StyleValue::OverflowWrap(OverflowWrap::BreakWord),
        ),
        "underline" => push(
            Property::TextDecoration,
            StyleValue::TextDecoration(TextDecoration::Underline),
        ),
        "line-through" => push(
            Property::TextDecoration,
            StyleValue::TextDecoration(TextDecoration::LineThrough),
        ),
        "no-underline" => push(
            Property::TextDecoration,
            StyleValue::TextDecoration(TextDecoration::None),
        ),
        "mirror-rtl" => push(Property::MirrorInRtl, StyleValue::MirrorInRtl),
        "object-contain" => push(
            Property::ObjectFit,
            StyleValue::ObjectFit(ObjectFit::Contain),
        ),
        "object-cover" => push(Property::ObjectFit, StyleValue::ObjectFit(ObjectFit::Cover)),
        "object-fill" => push(Property::ObjectFit, StyleValue::ObjectFit(ObjectFit::Fill)),
        "object-none" => push(Property::ObjectFit, StyleValue::ObjectFit(ObjectFit::None)),
        "object-scale-down" => push(
            Property::ObjectFit,
            StyleValue::ObjectFit(ObjectFit::ScaleDown),
        ),
        // `object-center` 同时重置两个轴；`object-left` 等只改一个轴，后面的
        // token 覆盖前面的同属性声明。
        "object-center" => {
            push(
                Property::ObjectPositionX,
                StyleValue::ImageAlignX(ImageAlignX::Center),
            );
            push(
                Property::ObjectPositionY,
                StyleValue::ImageAlignY(ImageAlignY::Center),
            );
        }
        "object-start" => push(
            Property::ObjectPositionX,
            StyleValue::ImageAlignX(ImageAlignX::Start),
        ),
        "object-end" => push(
            Property::ObjectPositionX,
            StyleValue::ImageAlignX(ImageAlignX::End),
        ),
        "object-left" => push(
            Property::ObjectPositionX,
            StyleValue::ImageAlignX(ImageAlignX::Left),
        ),
        "object-right" => push(
            Property::ObjectPositionX,
            StyleValue::ImageAlignX(ImageAlignX::Right),
        ),
        "object-top" => push(
            Property::ObjectPositionY,
            StyleValue::ImageAlignY(ImageAlignY::Start),
        ),
        "object-bottom" => push(
            Property::ObjectPositionY,
            StyleValue::ImageAlignY(ImageAlignY::End),
        ),
        "stroke" => push_stroke(&mut push, BorderWidthToken::Thin),
        "stroke-0" => push_stroke(&mut push, BorderWidthToken::None),
        "stroke-2" => push_stroke(&mut push, BorderWidthToken::Thick),
        "bg-surface" => push_color(&mut push, Property::Background, ColorToken::Surface),
        "bg-control" => push_color(&mut push, Property::Background, ColorToken::Muted),
        "bg-control-hover" => push_color(&mut push, Property::Background, ColorToken::MutedHover),
        "bg-control-pressed" => {
            push_color(&mut push, Property::Background, ColorToken::MutedPressed)
        }
        "bg-accent" => push_color(&mut push, Property::Background, ColorToken::Primary),
        "bg-accent-hover" => push_color(&mut push, Property::Background, ColorToken::PrimaryHover),
        "bg-accent-pressed" => {
            push_color(&mut push, Property::Background, ColorToken::PrimaryPressed)
        }
        "bg-danger" => push_color(&mut push, Property::Background, ColorToken::Destructive),
        "bg-danger-hover" => push_color(
            &mut push,
            Property::Background,
            ColorToken::DestructiveHover,
        ),
        "text-default" => push_color(&mut push, Property::TextColor, ColorToken::Foreground),
        "text-muted" => push_color(&mut push, Property::TextColor, ColorToken::MutedForeground),
        "text-inverse" => push_color(
            &mut push,
            Property::TextColor,
            ColorToken::PrimaryForeground,
        ),
        "text-disabled" => push_color(
            &mut push,
            Property::TextColor,
            ColorToken::DisabledForeground,
        ),
        "border" => push_border(&mut push, BorderWidthToken::Thin),
        "border-0" => push_border(&mut push, BorderWidthToken::None),
        "border-2" => push_border(&mut push, BorderWidthToken::Thick),
        "border-solid" => push(
            Property::BorderStyle,
            StyleValue::BorderStyle(BorderStyle::Solid),
        ),
        "border-none" => push(
            Property::BorderStyle,
            StyleValue::BorderStyle(BorderStyle::None),
        ),
        "border-default" => push_color(&mut push, Property::BorderColor, ColorToken::Border),
        "border-accent" => push_color(&mut push, Property::BorderColor, ColorToken::Primary),
        "outline" => push_outline_width(&mut push, BorderWidthToken::Thin),
        "outline-0" => push_outline_width(&mut push, BorderWidthToken::None),
        "outline-2" => push_outline_width(&mut push, BorderWidthToken::Thick),
        "outline-default" => push_color(&mut push, Property::OutlineColor, ColorToken::Border),
        "outline-accent" => push_color(&mut push, Property::OutlineColor, ColorToken::Primary),
        "outline-ring" => push_color(&mut push, Property::OutlineColor, ColorToken::Ring),
        "outline-ring-border" => {
            push_color(&mut push, Property::OutlineColor, ColorToken::RingBorder)
        }
        // `ring` 是焦点环的便利写法：一次给出环宽与主题 ring 颜色，
        // `focus-visible:ring` 因此不需要再配一条颜色声明。
        "ring" => {
            push_outline_width(&mut push, BorderWidthToken::Thin);
            push_color(&mut push, Property::OutlineColor, ColorToken::Ring);
        }
        "ring-0" => push_outline_width(&mut push, BorderWidthToken::None),
        "ring-2" => {
            push_outline_width(&mut push, BorderWidthToken::Thick);
            push_color(&mut push, Property::OutlineColor, ColorToken::Ring);
        }
        "ring-border" => push_color(&mut push, Property::OutlineColor, ColorToken::RingBorder),
        "rounded-none" => push_radius(&mut push, RadiusToken::None),
        "rounded-sm" => push_radius(&mut push, RadiusToken::Small),
        "rounded-md" => push_radius(&mut push, RadiusToken::Medium),
        "rounded-lg" => push_radius(&mut push, RadiusToken::Large),
        "rounded-xl" => push_radius(&mut push, RadiusToken::XLarge),
        "rounded-2xl" => push_radius(&mut push, RadiusToken::TwoXLarge),
        "rounded-3xl" => push_radius(&mut push, RadiusToken::ThreeXLarge),
        "rounded-4xl" => push_radius(&mut push, RadiusToken::FourXLarge),
        "rounded-full" => push_radius(&mut push, RadiusToken::Full),
        "text-xs" => push_token(
            &mut push,
            Property::FontSize,
            TokenId::FontSize(FontSizeToken::XSmall),
        ),
        "text-sm" => push_token(
            &mut push,
            Property::FontSize,
            TokenId::FontSize(FontSizeToken::Small),
        ),
        "text-base" => push_token(
            &mut push,
            Property::FontSize,
            TokenId::FontSize(FontSizeToken::Base),
        ),
        "text-lg" => push_token(
            &mut push,
            Property::FontSize,
            TokenId::FontSize(FontSizeToken::Large),
        ),
        "text-xl" => push_token(
            &mut push,
            Property::FontSize,
            TokenId::FontSize(FontSizeToken::XLarge),
        ),
        "text-2xl" => push_token(
            &mut push,
            Property::FontSize,
            TokenId::FontSize(FontSizeToken::XXLarge),
        ),
        "font-normal" => push_token(
            &mut push,
            Property::FontWeight,
            TokenId::FontWeight(FontWeightToken::Normal),
        ),
        "font-medium" => push_token(
            &mut push,
            Property::FontWeight,
            TokenId::FontWeight(FontWeightToken::Medium),
        ),
        "font-semibold" => push_token(
            &mut push,
            Property::FontWeight,
            TokenId::FontWeight(FontWeightToken::Semibold),
        ),
        "font-bold" => push_token(
            &mut push,
            Property::FontWeight,
            TokenId::FontWeight(FontWeightToken::Bold),
        ),
        "leading-tight" => push_leading(&mut push, LineHeightToken::Tight),
        "leading-normal" => push_leading(&mut push, LineHeightToken::Normal),
        "leading-relaxed" => push_leading(&mut push, LineHeightToken::Relaxed),
        "leading-loose" => push_leading(&mut push, LineHeightToken::Loose),
        "tracking-tight" => push_tracking(&mut push, LetterSpacingToken::Tight),
        "tracking-normal" => push_tracking(&mut push, LetterSpacingToken::Normal),
        "tracking-wide" => push_tracking(&mut push, LetterSpacingToken::Wide),
        "opacity-25" => push_token(
            &mut push,
            Property::Opacity,
            TokenId::Opacity(OpacityToken::Quarter),
        ),
        "opacity-50" => push_token(
            &mut push,
            Property::Opacity,
            TokenId::Opacity(OpacityToken::Half),
        ),
        "opacity-75" => push_token(
            &mut push,
            Property::Opacity,
            TokenId::Opacity(OpacityToken::ThreeQuarters),
        ),
        "opacity-100" => push_token(
            &mut push,
            Property::Opacity,
            TokenId::Opacity(OpacityToken::Full),
        ),
        "shadow-none" => push_shadow(&mut push, ShadowToken::None),
        "shadow-sm" => push_shadow(&mut push, ShadowToken::Small),
        "shadow-md" => push_shadow(&mut push, ShadowToken::Medium),
        "shadow-lg" => push_shadow(&mut push, ShadowToken::Large),
        "transition-none" => push(
            Property::Transition,
            StyleValue::Transition(Transition::new(
                MotionDurationToken::Instant,
                MotionEasingToken::Standard,
            )),
        ),
        "transition-fast" => push(
            Property::Transition,
            StyleValue::Transition(Transition::FAST),
        ),
        "transition" => push(
            Property::Transition,
            StyleValue::Transition(Transition::NORMAL),
        ),
        "transition-slow" => push(
            Property::Transition,
            StyleValue::Transition(Transition::SLOW),
        ),
        // 循环动画是封闭集合；与过渡一样只允许基础声明，状态变体会因为
        // 非绘制属性被展开期拒绝。
        "animate-none" => push(
            Property::Animation,
            StyleValue::Animation(LoopAnimation::None),
        ),
        "animate-spin" => push(
            Property::Animation,
            StyleValue::Animation(LoopAnimation::Spin),
        ),
        "animate-pulse" => push(
            Property::Animation,
            StyleValue::Animation(LoopAnimation::Pulse),
        ),
        "translate-x-1" => push_transform(&mut push, TransformToken::TranslateX1),
        "translate-x-2" => push_transform(&mut push, TransformToken::TranslateX2),
        "translate-y-1" => push_transform(&mut push, TransformToken::TranslateY1),
        "translate-y-2" => push_transform(&mut push, TransformToken::TranslateY2),
        "scale-95" => push_transform(&mut push, TransformToken::Scale95),
        "scale-100" => push_transform(&mut push, TransformToken::Scale100),
        "scale-105" => push_transform(&mut push, TransformToken::Scale105),
        "rotate-90" => push_transform(&mut push, TransformToken::Rotate90),
        "rotate-180" => push_transform(&mut push, TransformToken::Rotate180),
        "rotate-270" => push_transform(&mut push, TransformToken::Rotate270),
        _ => {
            if let Some(cursor) = Cursor::from_class_token(token) {
                push(Property::Cursor, StyleValue::Cursor(cursor));
            } else if let Some(lines) = line_clamp(token)? {
                push(Property::LineClamp, StyleValue::LineClamp(lines));
                push(
                    Property::TextOverflow,
                    StyleValue::TextOverflow(TextOverflow::Ellipsis),
                );
            } else if let Some((property, width)) = border_side(token)? {
                push(property, token_value(TokenId::BorderWidth(width)));
            } else if let Some(template) = grid_template(token, "grid-cols-")? {
                push(Property::GridTemplateColumns, template);
            } else if let Some(template) = grid_template(token, "grid-rows-")? {
                push(Property::GridTemplateRows, template);
            } else if let Some(track) = auto_track(token, "auto-cols-")? {
                push(Property::GridAutoColumns, track);
            } else if let Some(track) = auto_track(token, "auto-rows-")? {
                push(Property::GridAutoRows, track);
            } else if let Some(flow) = grid_auto_flow(token) {
                push(Property::GridAutoFlow, StyleValue::GridAutoFlow(flow));
            } else if let Some(span) = grid_span(token, "col-span-")? {
                push(Property::GridColumn, span);
            } else if let Some(span) = grid_span(token, "row-span-")? {
                push(Property::GridRow, span);
            } else if let Some((property, value)) = grid_gap(token)? {
                push(property, value);
            } else if let Some(step) = spacing(token, "px-")? {
                let value = token_value(TokenId::Spacing(step));
                push(Property::PaddingLeft, value);
                push(Property::PaddingRight, value);
            } else if let Some(step) = spacing(token, "py-")? {
                let value = token_value(TokenId::Spacing(step));
                push(Property::PaddingTop, value);
                push(Property::PaddingBottom, value);
            } else if let Some(step) = spacing(token, "pt-")? {
                push(Property::PaddingTop, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "pr-")? {
                push(Property::PaddingRight, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "pb-")? {
                push(Property::PaddingBottom, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "pl-")? {
                push(Property::PaddingLeft, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "p-")? {
                let value = token_value(TokenId::Spacing(step));
                push(Property::PaddingTop, value);
                push(Property::PaddingRight, value);
                push(Property::PaddingBottom, value);
                push(Property::PaddingLeft, value);
            } else if let Some(step) = spacing(token, "gap-")? {
                push(Property::Gap, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "w-")? {
                push(Property::Width, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "h-")? {
                push(Property::Height, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "min-w-")? {
                push(Property::MinWidth, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "min-h-")? {
                push(Property::MinHeight, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "max-w-")? {
                push(Property::MaxWidth, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "max-h-")? {
                push(Property::MaxHeight, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "inset-x-")? {
                let value = token_value(TokenId::Spacing(step));
                push(Property::InsetLeft, value);
                push(Property::InsetRight, value);
            } else if let Some(step) = spacing(token, "inset-y-")? {
                let value = token_value(TokenId::Spacing(step));
                push(Property::InsetTop, value);
                push(Property::InsetBottom, value);
            } else if let Some(step) = spacing(token, "inset-")? {
                let value = token_value(TokenId::Spacing(step));
                push(Property::InsetTop, value);
                push(Property::InsetRight, value);
                push(Property::InsetBottom, value);
                push(Property::InsetLeft, value);
            } else if let Some(step) = spacing(token, "top-")? {
                push(Property::InsetTop, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "right-")? {
                push(Property::InsetRight, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "bottom-")? {
                push(Property::InsetBottom, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "left-")? {
                push(Property::InsetLeft, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "outline-offset-")? {
                push(Property::OutlineOffset, token_value(TokenId::Spacing(step)));
            } else if let Some(step) = spacing(token, "ring-offset-")? {
                push(Property::OutlineOffset, token_value(TokenId::Spacing(step)));
            } else if let Some(radius) = outline_radius(token)? {
                push_token(&mut push, Property::OutlineRadius, TokenId::Radius(radius));
            } else {
                return Err("unknown class token");
            }
        }
    }
    if let Some(percent) = alpha {
        apply_alpha(&mut declarations, percent)?;
    }
    Ok(declarations)
}

/// 拆出 alpha 修饰：`bg-accent/50` 的 `/50` 是 0–100 的百分比。
///
/// 修饰只作用于颜色声明；没有颜色声明的 token 带修饰是错误。
fn split_alpha(token: &'static str) -> Result<(&'static str, Option<u8>), &'static str> {
    let Some((utility, alpha)) = token.rsplit_once('/') else {
        return Ok((token, None));
    };
    let percent: u8 = alpha
        .parse()
        .map_err(|_| "alpha modifier expects a percentage")?;
    if percent > 100 {
        return Err("alpha modifier expects a percentage between 0 and 100");
    }
    Ok((utility, Some(percent)))
}

/// 把 token 产生的颜色声明换成按百分比缩放 alpha 的颜色 token。
fn apply_alpha(declarations: &mut [StyleDeclaration], percent: u8) -> Result<(), &'static str> {
    let mut applied = false;
    for declaration in declarations.iter_mut() {
        let StyleValue::Token(TokenId::Color(token)) = declaration.value() else {
            continue;
        };
        *declaration = StyleDeclaration::new(
            declaration.property(),
            StyleValue::Color(Color::TokenAlpha(token, percent)),
            declaration.condition(),
        );
        applied = true;
    }
    if applied {
        Ok(())
    } else {
        Err("alpha modifiers apply to color utilities")
    }
}

fn token_value(token: TokenId) -> StyleValue {
    StyleValue::Token(token)
}

/// 溢出简写在两个轴或单轴上展开；`axes` 分别选择水平与垂直轴。
fn push_overflow(
    push: &mut impl FnMut(Property, StyleValue),
    overflow: Overflow,
    axes: (bool, bool),
) {
    let (x_axis, y_axis) = axes;
    if x_axis {
        push(Property::OverflowX, StyleValue::Overflow(overflow));
    }
    if y_axis {
        push(Property::OverflowY, StyleValue::Overflow(overflow));
    }
}

fn push_scrollbar_width(push: &mut impl FnMut(Property, StyleValue), token: ScrollbarWidthToken) {
    push(
        Property::ScrollbarWidth,
        token_value(TokenId::ScrollbarWidth(token)),
    );
}

fn push_token(push: &mut impl FnMut(Property, StyleValue), property: Property, token: TokenId) {
    push(property, token_value(token));
}

fn push_color(push: &mut impl FnMut(Property, StyleValue), property: Property, token: ColorToken) {
    push_token(push, property, TokenId::Color(token));
}

fn push_radius(push: &mut impl FnMut(Property, StyleValue), token: RadiusToken) {
    push_token(push, Property::Radius, TokenId::Radius(token));
}

fn push_stroke(push: &mut impl FnMut(Property, StyleValue), token: BorderWidthToken) {
    push_token(push, Property::IconStroke, TokenId::BorderWidth(token));
}

fn push_outline_width(push: &mut impl FnMut(Property, StyleValue), token: BorderWidthToken) {
    push_token(push, Property::OutlineWidth, TokenId::BorderWidth(token));
}

/// 解析 `outline-radius-<step>`；半径刻度与元素圆角共用。
fn outline_radius(token: &str) -> Result<Option<RadiusToken>, &'static str> {
    let Some(step) = token.strip_prefix("outline-radius-") else {
        return Ok(None);
    };
    let token = match step {
        "none" => RadiusToken::None,
        "sm" => RadiusToken::Small,
        "md" => RadiusToken::Medium,
        "lg" => RadiusToken::Large,
        "xl" => RadiusToken::XLarge,
        "2xl" => RadiusToken::TwoXLarge,
        "3xl" => RadiusToken::ThreeXLarge,
        "4xl" => RadiusToken::FourXLarge,
        "full" => RadiusToken::Full,
        _ => return Err("unknown outline radius step"),
    };
    Ok(Some(token))
}

fn push_layer(push: &mut impl FnMut(Property, StyleValue), token: ZLayerToken) {
    push_token(push, Property::ZIndex, TokenId::ZLayer(token));
}

fn push_shadow(push: &mut impl FnMut(Property, StyleValue), token: ShadowToken) {
    push_token(push, Property::Shadow, TokenId::Shadow(token));
}

fn push_transform(push: &mut impl FnMut(Property, StyleValue), token: TransformToken) {
    push_token(push, Property::Transform, TokenId::Transform(token));
}

fn push_leading(push: &mut impl FnMut(Property, StyleValue), token: LineHeightToken) {
    push_token(push, Property::LineHeight, TokenId::LineHeight(token));
}

fn push_tracking(push: &mut impl FnMut(Property, StyleValue), token: LetterSpacingToken) {
    push_token(push, Property::LetterSpacing, TokenId::LetterSpacing(token));
}

/// class 词表允许的最大显式轨道数与跨度；超过它的模板是展开期错误。
pub const MAX_GRID_TRACK_COUNT: u8 = 12;

/// 解析 `grid-cols-*` / `grid-rows-*`；不是该前缀时返回 `Ok(None)`。
///
/// 数字后缀是等宽弹性轨道（`repeat(n, minmax(0, 1fr))`），`auto`、`min`、
/// `max` 是单个内容尺寸轨道，`fixed-<步长>` 是单个固定轨道（间距 token
/// 在场景构建时解析）。模板只覆盖显式轨道。
fn grid_template(token: &str, prefix: &str) -> Result<Option<StyleValue>, &'static str> {
    let Some(step) = token.strip_prefix(prefix) else {
        return Ok(None);
    };
    let value = match step {
        "none" => StyleValue::GridTemplate(GridTemplate::none()),
        "auto" => StyleValue::GridTemplate(GridTemplate::single(GridTrack::Auto)),
        "min" => StyleValue::GridTemplate(GridTemplate::single(GridTrack::MinContent)),
        "max" => StyleValue::GridTemplate(GridTemplate::single(GridTrack::MaxContent)),
        _ => {
            if let Some(fixed) = step.strip_prefix("fixed-") {
                let step = spacing_step(fixed).ok_or("unknown grid track step")?;
                StyleValue::Token(TokenId::Spacing(step))
            } else {
                let count = grid_track_count(step)?;
                StyleValue::GridTemplate(GridTemplate::repeat(count, GridTrack::Fraction(1)))
            }
        }
    };
    Ok(Some(value))
}

/// 解析 `auto-cols-*` / `auto-rows-*` 隐式轨道尺寸；不是该前缀时返回 `Ok(None)`。
fn auto_track(token: &str, prefix: &str) -> Result<Option<StyleValue>, &'static str> {
    let Some(step) = token.strip_prefix(prefix) else {
        return Ok(None);
    };
    let track = match step {
        "auto" => GridTrack::Auto,
        "min" => GridTrack::MinContent,
        "max" => GridTrack::MaxContent,
        "fr" => GridTrack::Fraction(1),
        other => {
            let step = spacing_step(other).ok_or("unknown grid track step")?;
            return Ok(Some(StyleValue::Token(TokenId::Spacing(step))));
        }
    };
    Ok(Some(StyleValue::GridTrack(track)))
}

/// 解析 `grid-flow-*`；其它 token 返回 `None`。
fn grid_auto_flow(token: &str) -> Option<GridAutoFlow> {
    match token {
        "grid-flow-row" => Some(GridAutoFlow::Row),
        "grid-flow-col" => Some(GridAutoFlow::Column),
        "grid-flow-row-dense" => Some(GridAutoFlow::RowDense),
        "grid-flow-col-dense" => Some(GridAutoFlow::ColumnDense),
        _ => None,
    }
}

/// 解析 `col-span-*` / `row-span-*`；不是该前缀时返回 `Ok(None)`。
fn grid_span(token: &str, prefix: &str) -> Result<Option<StyleValue>, &'static str> {
    let Some(step) = token.strip_prefix(prefix) else {
        return Ok(None);
    };
    if step == "full" {
        return Ok(Some(StyleValue::GridSpan(GridSpan::Full)));
    }
    let count: u16 = step.parse().map_err(|_| "unknown grid span")?;
    if !(1..=u16::from(MAX_GRID_TRACK_COUNT)).contains(&count) {
        return Err("grid span is outside 1..=12");
    }
    Ok(Some(StyleValue::GridSpan(GridSpan::Tracks(count))))
}

/// 解析 `gap-x-*` / `gap-y-*`；其它 `gap-*` 由通用间距分支处理。
fn grid_gap(token: &str) -> Result<Option<(Property, StyleValue)>, &'static str> {
    let Some(rest) = token.strip_prefix("gap-") else {
        return Ok(None);
    };
    let (property, step) = if let Some(step) = rest.strip_prefix("x-") {
        (Property::ColumnGap, step)
    } else if let Some(step) = rest.strip_prefix("y-") {
        (Property::RowGap, step)
    } else {
        return Ok(None);
    };
    let step = spacing_step(step).ok_or("unknown grid gap step")?;
    Ok(Some((property, StyleValue::Token(TokenId::Spacing(step)))))
}

/// 显式模板的数字后缀；只接受 1–12。
fn grid_track_count(step: &str) -> Result<u8, &'static str> {
    let count: u8 = step.parse().map_err(|_| "unknown grid track count")?;
    if !(1..=MAX_GRID_TRACK_COUNT).contains(&count) {
        return Err("grid track count is outside 1..=12");
    }
    Ok(count)
}

/// class 词表允许的最大行数；超过它的 `line-clamp-*` 是展开期错误。
pub const MAX_LINE_CLAMP: u16 = 32;

/// 解析 `line-clamp-<行数>`；行数是 1..=32 的整数。
fn line_clamp(token: &str) -> Result<Option<u16>, &'static str> {
    let Some(lines) = token.strip_prefix("line-clamp-") else {
        return Ok(None);
    };
    let lines: u16 = lines.parse().map_err(|_| "line clamp is a whole number")?;
    if lines == 0 || lines > MAX_LINE_CLAMP {
        return Err("line clamp is outside 1..=32");
    }
    Ok(Some(lines))
}

/// 四边统一的边框简写；展开到每个副作用边，源码顺序在混合写法下保持成立。
fn push_border(push: &mut impl FnMut(Property, StyleValue), token: BorderWidthToken) {
    let value = token_value(TokenId::BorderWidth(token));
    push(Property::BorderTop, value);
    push(Property::BorderRight, value);
    push(Property::BorderBottom, value);
    push(Property::BorderLeft, value);
}

/// 解析 `border-<side>` 与 `border-<side>-<width>`。
fn border_side(token: &str) -> Result<Option<(Property, BorderWidthToken)>, &'static str> {
    let Some(rest) = token.strip_prefix("border-") else {
        return Ok(None);
    };
    let (side, width) = match rest.split_once('-') {
        Some((side, width)) => (side, Some(width)),
        None => (rest, None),
    };
    let property = match side {
        "t" => Property::BorderTop,
        "r" => Property::BorderRight,
        "b" => Property::BorderBottom,
        "l" => Property::BorderLeft,
        _ => return Ok(None),
    };
    let width = match width {
        None => BorderWidthToken::Thin,
        Some("0") => BorderWidthToken::None,
        Some("2") => BorderWidthToken::Thick,
        Some(_) => return Err("unknown border width step"),
    };
    Ok(Some((property, width)))
}

/// 把 `[<条件>:]*utility` 拆成条件与 utility。
///
/// 切分只看括号外的冒号：`data-[size=sm]:[--card-spacing:--spacing(3)]` 的
/// 第二个冒号在方括号内，不算叠加。条件按书写顺序叠成 [`Condition`]，每一层
/// 取自封闭词表；层数超过 [`MAX_LAYERS`] 是展开期错误。
fn split_condition(token: &'static str) -> Result<(Condition, &'static str), &'static str> {
    let mut boundaries = Vec::new();
    let mut depth = 0usize;
    for (index, byte) in token.bytes().enumerate() {
        match byte {
            b'[' | b'(' => depth += 1,
            b']' | b')' => {
                depth = depth
                    .checked_sub(1)
                    .ok_or("unbalanced brackets in class token")?;
            }
            b':' if depth == 0 => boundaries.push(index),
            _ => {}
        }
    }
    if depth != 0 {
        return Err("unbalanced brackets in class token");
    }
    if boundaries.is_empty() {
        return Ok((Condition::BASE, token));
    }
    let mut layers = [Layer::Dark; MAX_LAYERS];
    let mut count = 0;
    let mut start = 0;
    for boundary in boundaries {
        if count == MAX_LAYERS {
            return Err("too many stacked conditions");
        }
        layers[count] = layer_from_name(&token[start..boundary])?;
        count += 1;
        start = boundary + 1;
    }
    let condition = Condition::from_slice(&layers[..count]).ok_or("too many stacked conditions")?;
    Ok((condition, &token[start..]))
}

/// 一层条件的写法。
///
/// 尺寸条件的写法：`sm:`/`md:`/`lg:`/`xl:` 是视口最小宽度；`h-sm:` 等是
/// 视口最小高度；`@sm:` 等是最近的 `container` 祖先宽度；`@h-sm:` 等是
/// 最近的 `container-size` 祖先高度。
fn layer_from_name(name: &'static str) -> Result<Layer, &'static str> {
    let layer = match name {
        "hover" => Layer::Hover,
        "focus" => Layer::Focus,
        "focus-visible" => Layer::FocusVisible,
        "active" => Layer::Active,
        "disabled" => Layer::Disabled,
        "checked" => Layer::Checked,
        "aria-pressed" => Layer::AriaPressed,
        "dark" => Layer::Dark,
        "drag-over" => Layer::DragOver,
        "selected" => Layer::Selected,
        "open" => Layer::Open,
        "highlighted" => Layer::Highlighted,
        "placeholder" => Layer::Placeholder,
        "read-only" => Layer::ReadOnly,
        "indeterminate" => Layer::Indeterminate,
        "invalid" => Layer::Invalid,
        _ => {
            if let Some(layer) = data_condition(name)? {
                layer
            } else if let Some(layer) = size_condition(name) {
                layer
            } else {
                return Err("unknown class condition");
            }
        }
    };
    Ok(layer)
}

/// 解析 `data-*` 条件前缀；不是 data 前缀时返回 `Ok(None)`。
///
/// 三种写法：`data-<键>`、`data-[<键>]` 与 `data-[<键>=<值>]`。类型化状态
/// 键（open、checked、selected…）映射到状态条件，其余键查封闭的
/// [`DataKey`] 词表。
fn data_condition(name: &'static str) -> Result<Option<Layer>, &'static str> {
    let Some(rest) = name.strip_prefix("data-") else {
        return Ok(None);
    };
    let (key, value) = match rest
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
    {
        Some(inner) => match inner.split_once('=') {
            Some((key, value)) => (key, Some(value)),
            None => (inner, None),
        },
        None => (rest, None),
    };
    if key.is_empty() {
        return Err("data conditions need a key");
    }
    if let Some(layer) = state_data_condition(key, value)? {
        return Ok(Some(layer));
    }
    let attribute = format!("data-{key}");
    let key = DataKey::from_name(&attribute).map_err(|_| "unknown data attribute key")?;
    Ok(Some(Layer::Attr { key, value }))
}

/// 类型化状态键的条件映射；未登记的键返回 `Ok(None)`。
///
/// 状态条件读已提交的类型化语义，不读属性文本，因此不接受值。
fn state_data_condition(key: &str, value: Option<&str>) -> Result<Option<Layer>, &'static str> {
    if key == "state" {
        return Err(
            "state conditions read typed semantics; write data-open, data-checked or another typed state",
        );
    }
    let layer = match key {
        "open" | "expanded" => Some(Layer::Open),
        "closed" => Some(Layer::Closed),
        "checked" => Some(Layer::Checked),
        "unchecked" => Some(Layer::Unchecked),
        "indeterminate" => Some(Layer::Indeterminate),
        "selected" => Some(Layer::Selected),
        "highlighted" => Some(Layer::Highlighted),
        "disabled" => Some(Layer::Disabled),
        "invalid" => Some(Layer::Invalid),
        "placeholder" => Some(Layer::Placeholder),
        "read-only" => Some(Layer::ReadOnly),
        "pressed" => Some(Layer::AriaPressed),
        "focused" => Some(Layer::Focus),
        "focus-visible" => Some(Layer::FocusVisible),
        _ => None,
    };
    if layer.is_some() && value.is_some() {
        return Err("state conditions read typed semantics and take no value");
    }
    Ok(layer)
}

/// 解析视口与 container 尺寸条件前缀；不是尺寸前缀时返回 `None`。
fn size_condition(token: &str) -> Option<Layer> {
    if let Some(step) = token.strip_prefix("@h-") {
        return Breakpoint::from_name(step).map(Layer::ContainerHeight);
    }
    if let Some(step) = token.strip_prefix('@') {
        return Breakpoint::from_name(step).map(Layer::ContainerWidth);
    }
    if let Some(step) = token.strip_prefix("h-") {
        return Breakpoint::from_name(step).map(Layer::ViewportHeight);
    }
    Breakpoint::from_name(token).map(Layer::ViewportWidth)
}

/// 解析 `<前缀><步长>`；步长在 token 刻度里查找。不是该前缀时返回 `Ok(None)`。
fn spacing(token: &str, prefix: &str) -> Result<Option<SpacingToken>, &'static str> {
    let Some(step) = token.strip_prefix(prefix) else {
        return Ok(None);
    };
    spacing_step(step).map(Some).ok_or("unknown spacing step")
}

/// 一个间距步长的 token；不在刻度里时返回 `None`。
fn spacing_step(step: &str) -> Option<SpacingToken> {
    Some(match step {
        "0" => SpacingToken::Step0,
        "1" => SpacingToken::Step1,
        "2" => SpacingToken::Step2,
        "3" => SpacingToken::Step3,
        "4" => SpacingToken::Step4,
        "6" => SpacingToken::Step6,
        "8" => SpacingToken::Step8,
        "10" => SpacingToken::Step10,
        "12" => SpacingToken::Step12,
        "16" => SpacingToken::Step16,
        "20" => SpacingToken::Step20,
        "24" => SpacingToken::Step24,
        _ => return None,
    })
}
