use super::*;
use crate::theme::Theme;
use crate::token::{
    BorderWidthToken, BreakpointToken, FontSizeToken, FontWeightToken, LetterSpacingToken,
    LineHeightToken, MotionDurationToken, MotionEasingToken, OpacityToken, RadiusToken,
    ScrollbarWidthToken, ShadowToken, SpacingToken, TokenId, TokenKind, TokenValue, TransformToken,
    ZLayerToken,
};

fn declaration(property: Property, value: StyleValue) -> StyleDeclaration {
    StyleDeclaration::new(property, value, Condition::BASE)
}

fn token(property: Property, token: TokenId) -> StyleDeclaration {
    declaration(property, StyleValue::Token(token))
}

/// 测试专用的 token 解析：与场景用同一套属性到值类别的对应关系。
fn resolve(value: StyleValue, theme: &Theme) -> StyleValue {
    let StyleValue::Token(token) = value else {
        return value;
    };
    match theme.get(token).expect("builtin themes cover every token") {
        TokenValue::Color(color) => StyleValue::Color(Color::Literal(color)),
        TokenValue::Spacing(points) => StyleValue::Points(points),
        TokenValue::Radius(radius) => StyleValue::Radius(radius),
        TokenValue::FontSize(points) => StyleValue::Points(points),
        TokenValue::FontWeight(weight) => StyleValue::Weight(weight),
        TokenValue::LineHeight(line) => StyleValue::LineHeight(line),
        TokenValue::LetterSpacing(spacing) => StyleValue::LetterSpacing(spacing),
        TokenValue::BorderWidth(points) => StyleValue::Points(points),
        TokenValue::ZLayer(layer) => StyleValue::ZIndex(layer),
        TokenValue::Opacity(percent) => StyleValue::Opacity(percent),
        TokenValue::Transform(transform) => StyleValue::Transform(transform),
        other => panic!("class tokens never resolve to {other:?}"),
    }
}

#[test]
fn spacing_shorthands_expand_to_per_side_longhands() {
    let parsed = parse_class_literal("p-2 px-3 py-1 pt-4 gap-6").expect("parse");
    assert_eq!(
        parsed,
        vec![
            token(Property::PaddingTop, TokenId::Spacing(SpacingToken::Step2)),
            token(
                Property::PaddingRight,
                TokenId::Spacing(SpacingToken::Step2)
            ),
            token(
                Property::PaddingBottom,
                TokenId::Spacing(SpacingToken::Step2)
            ),
            token(Property::PaddingLeft, TokenId::Spacing(SpacingToken::Step2)),
            token(Property::PaddingLeft, TokenId::Spacing(SpacingToken::Step3)),
            token(
                Property::PaddingRight,
                TokenId::Spacing(SpacingToken::Step3)
            ),
            token(Property::PaddingTop, TokenId::Spacing(SpacingToken::Step1)),
            token(
                Property::PaddingBottom,
                TokenId::Spacing(SpacingToken::Step1)
            ),
            token(Property::PaddingTop, TokenId::Spacing(SpacingToken::Step4)),
            token(Property::Gap, TokenId::Spacing(SpacingToken::Step6)),
        ]
    );
}

#[test]
fn layout_utilities_map_to_their_properties() {
    let parsed = parse_class_literal(
        "flex-row flex-col flex-wrap items-center justify-between justify-center w-full flex-1 shrink-0",
    )
    .expect("parse");
    assert_eq!(
        parsed,
        vec![
            declaration(Property::FlexDirection, StyleValue::Row),
            declaration(Property::FlexDirection, StyleValue::Column),
            declaration(Property::FlexWrap, StyleValue::Wrap),
            declaration(Property::AlignItems, StyleValue::CenterItems),
            declaration(Property::JustifyContent, StyleValue::SpaceBetween),
            declaration(Property::JustifyContent, StyleValue::Center),
            declaration(Property::Width, StyleValue::FullWidth),
            declaration(Property::FlexGrow, StyleValue::Grow),
            declaration(Property::FlexShrink, StyleValue::Shrink),
        ]
    );
}

#[test]
fn paint_utilities_map_to_tokens() {
    let parsed =
        parse_class_literal("bg-accent text-inverse border border-accent rounded-md opacity-50")
            .expect("parse");
    let thin = StyleValue::Token(TokenId::BorderWidth(BorderWidthToken::Thin));
    assert_eq!(
        parsed,
        vec![
            token(Property::Background, TokenId::Color(ColorToken::Primary)),
            token(
                Property::TextColor,
                TokenId::Color(ColorToken::PrimaryForeground)
            ),
            declaration(Property::BorderTop, thin),
            declaration(Property::BorderRight, thin),
            declaration(Property::BorderBottom, thin),
            declaration(Property::BorderLeft, thin),
            token(Property::BorderColor, TokenId::Color(ColorToken::Primary)),
            token(Property::Radius, TokenId::Radius(RadiusToken::Medium)),
            token(Property::Opacity, TokenId::Opacity(OpacityToken::Half)),
        ]
    );
}

#[test]
fn text_utilities_map_to_size_weight_line_height_and_alignment() {
    let parsed = parse_class_literal(
        "text-sm text-base text-lg font-normal font-semibold leading-tight text-center",
    )
    .expect("parse");
    assert_eq!(
        parsed,
        vec![
            token(Property::FontSize, TokenId::FontSize(FontSizeToken::Small)),
            token(Property::FontSize, TokenId::FontSize(FontSizeToken::Base)),
            token(Property::FontSize, TokenId::FontSize(FontSizeToken::Large)),
            token(
                Property::FontWeight,
                TokenId::FontWeight(FontWeightToken::Normal)
            ),
            token(
                Property::FontWeight,
                TokenId::FontWeight(FontWeightToken::Semibold)
            ),
            token(
                Property::LineHeight,
                TokenId::LineHeight(LineHeightToken::Tight)
            ),
            declaration(
                Property::TextAlign,
                StyleValue::TextAlign(TextAlign::Center)
            ),
        ]
    );
}

#[test]
fn direction_utilities_stay_logical_until_the_scene_resolves_them() {
    let parsed =
        parse_class_literal("text-start text-end text-left text-right mirror-rtl").expect("parse");
    assert_eq!(
        parsed,
        vec![
            declaration(Property::TextAlign, StyleValue::TextAlign(TextAlign::Start)),
            declaration(Property::TextAlign, StyleValue::TextAlign(TextAlign::End)),
            declaration(Property::TextAlign, StyleValue::TextAlign(TextAlign::Left)),
            declaration(Property::TextAlign, StyleValue::TextAlign(TextAlign::Right)),
            declaration(Property::MirrorInRtl, StyleValue::MirrorInRtl),
        ]
    );
    assert_eq!(Direction::default(), Direction::Ltr);
    assert!(Direction::Ltr.inline_start_is_left());
    assert!(!Direction::Rtl.inline_start_is_left());
}

#[test]
fn box_and_alignment_utilities_carry_their_tokens() {
    let parsed = parse_class_literal(
        "min-w-4 max-h-12 self-center border-t-2 rounded-full border-solid border-none",
    )
    .expect("parse");
    assert_eq!(
        parsed,
        vec![
            token(Property::MinWidth, TokenId::Spacing(SpacingToken::Step4)),
            token(Property::MaxHeight, TokenId::Spacing(SpacingToken::Step12)),
            declaration(
                Property::AlignSelf,
                StyleValue::AlignSelf(AlignSelf::Center)
            ),
            token(
                Property::BorderTop,
                TokenId::BorderWidth(BorderWidthToken::Thick)
            ),
            token(Property::Radius, TokenId::Radius(RadiusToken::Full)),
            declaration(
                Property::BorderStyle,
                StyleValue::BorderStyle(BorderStyle::Solid)
            ),
            declaration(
                Property::BorderStyle,
                StyleValue::BorderStyle(BorderStyle::None)
            ),
        ]
    );
}

#[test]
fn position_inset_size_and_ratio_utilities_map_to_their_properties() {
    let parsed = parse_class_literal(
        "static relative absolute h-full aspect-square aspect-video \
         top-2 right-3 bottom-4 left-6 inset-1 inset-x-2 inset-y-3",
    )
    .expect("parse");
    let inset = |property, step| token(property, TokenId::Spacing(step));
    assert_eq!(
        parsed,
        vec![
            declaration(Property::Position, StyleValue::Position(Position::Static)),
            declaration(Property::Position, StyleValue::Position(Position::Relative)),
            declaration(Property::Position, StyleValue::Position(Position::Absolute)),
            declaration(Property::Height, StyleValue::FullHeight),
            declaration(
                Property::AspectRatio,
                StyleValue::AspectRatio(AspectRatio::new(1, 1))
            ),
            declaration(
                Property::AspectRatio,
                StyleValue::AspectRatio(AspectRatio::new(16, 9))
            ),
            inset(Property::InsetTop, SpacingToken::Step2),
            inset(Property::InsetRight, SpacingToken::Step3),
            inset(Property::InsetBottom, SpacingToken::Step4),
            inset(Property::InsetLeft, SpacingToken::Step6),
            inset(Property::InsetTop, SpacingToken::Step1),
            inset(Property::InsetRight, SpacingToken::Step1),
            inset(Property::InsetBottom, SpacingToken::Step1),
            inset(Property::InsetLeft, SpacingToken::Step1),
            inset(Property::InsetLeft, SpacingToken::Step2),
            inset(Property::InsetRight, SpacingToken::Step2),
            inset(Property::InsetTop, SpacingToken::Step3),
            inset(Property::InsetBottom, SpacingToken::Step3),
        ]
    );
}

#[test]
fn icon_size_and_stroke_utilities_use_tokens() {
    let parsed = parse_class_literal("w-4 h-6 stroke stroke-0 stroke-2").expect("parse");
    assert_eq!(
        parsed,
        vec![
            token(Property::Width, TokenId::Spacing(SpacingToken::Step4)),
            token(Property::Height, TokenId::Spacing(SpacingToken::Step6)),
            token(
                Property::IconStroke,
                TokenId::BorderWidth(BorderWidthToken::Thin)
            ),
            token(
                Property::IconStroke,
                TokenId::BorderWidth(BorderWidthToken::None)
            ),
            token(
                Property::IconStroke,
                TokenId::BorderWidth(BorderWidthToken::Thick)
            ),
        ]
    );
    let theme = Theme::light();
    assert_eq!(
        resolve(parsed[0].value(), &theme),
        StyleValue::Points(16),
        "w-4 is the spacing token in logical points"
    );
    assert_eq!(
        resolve(parsed[2].value(), &theme),
        StyleValue::Points(1),
        "stroke reads the border-width token scale"
    );
}

#[test]
fn object_fit_and_position_utilities_map_to_typed_values() {
    let parsed = parse_class_literal(
        "object-contain object-cover object-fill object-none object-scale-down \
         object-center object-start object-end object-left object-right object-top object-bottom",
    )
    .expect("parse");
    assert_eq!(
        parsed,
        vec![
            declaration(
                Property::ObjectFit,
                StyleValue::ObjectFit(ObjectFit::Contain)
            ),
            declaration(Property::ObjectFit, StyleValue::ObjectFit(ObjectFit::Cover)),
            declaration(Property::ObjectFit, StyleValue::ObjectFit(ObjectFit::Fill)),
            declaration(Property::ObjectFit, StyleValue::ObjectFit(ObjectFit::None)),
            declaration(
                Property::ObjectFit,
                StyleValue::ObjectFit(ObjectFit::ScaleDown)
            ),
            declaration(
                Property::ObjectPositionX,
                StyleValue::ImageAlignX(ImageAlignX::Center)
            ),
            declaration(
                Property::ObjectPositionY,
                StyleValue::ImageAlignY(ImageAlignY::Center)
            ),
            declaration(
                Property::ObjectPositionX,
                StyleValue::ImageAlignX(ImageAlignX::Start)
            ),
            declaration(
                Property::ObjectPositionX,
                StyleValue::ImageAlignX(ImageAlignX::End)
            ),
            declaration(
                Property::ObjectPositionX,
                StyleValue::ImageAlignX(ImageAlignX::Left)
            ),
            declaration(
                Property::ObjectPositionX,
                StyleValue::ImageAlignX(ImageAlignX::Right)
            ),
            declaration(
                Property::ObjectPositionY,
                StyleValue::ImageAlignY(ImageAlignY::Start)
            ),
            declaration(
                Property::ObjectPositionY,
                StyleValue::ImageAlignY(ImageAlignY::End)
            ),
        ]
    );
    let overridden = parse_class_literal("object-center object-top object-left").expect("parse");
    assert_eq!(
        overridden.len(),
        4,
        "center expands to both axes; later tokens override one axis"
    );
}

#[test]
fn outline_and_ring_utilities_map_to_tokens() {
    let parsed = parse_class_literal(
        "outline outline-0 outline-2 outline-default outline-accent outline-ring \
         outline-ring-border outline-offset-2 outline-radius-lg ring ring-0 ring-2 ring-border",
    )
    .expect("parse");
    assert_eq!(
        parsed,
        vec![
            token(
                Property::OutlineWidth,
                TokenId::BorderWidth(BorderWidthToken::Thin)
            ),
            token(
                Property::OutlineWidth,
                TokenId::BorderWidth(BorderWidthToken::None)
            ),
            token(
                Property::OutlineWidth,
                TokenId::BorderWidth(BorderWidthToken::Thick)
            ),
            token(Property::OutlineColor, TokenId::Color(ColorToken::Border)),
            token(Property::OutlineColor, TokenId::Color(ColorToken::Primary)),
            token(Property::OutlineColor, TokenId::Color(ColorToken::Ring)),
            token(
                Property::OutlineColor,
                TokenId::Color(ColorToken::RingBorder)
            ),
            token(
                Property::OutlineOffset,
                TokenId::Spacing(SpacingToken::Step2)
            ),
            token(Property::OutlineRadius, TokenId::Radius(RadiusToken::Large)),
            token(
                Property::OutlineWidth,
                TokenId::BorderWidth(BorderWidthToken::Thin)
            ),
            token(Property::OutlineColor, TokenId::Color(ColorToken::Ring)),
            token(
                Property::OutlineWidth,
                TokenId::BorderWidth(BorderWidthToken::None)
            ),
            token(
                Property::OutlineWidth,
                TokenId::BorderWidth(BorderWidthToken::Thick)
            ),
            token(Property::OutlineColor, TokenId::Color(ColorToken::Ring)),
            token(
                Property::OutlineColor,
                TokenId::Color(ColorToken::RingBorder)
            ),
        ]
    );
    let theme = Theme::light();
    assert_eq!(
        resolve(parsed[0].value(), &theme),
        StyleValue::Points(1),
        "outline width uses the border-width scale"
    );
    assert_eq!(
        resolve(parsed[7].value(), &theme),
        StyleValue::Points(8),
        "outline offset uses the spacing scale"
    );
    assert_eq!(
        resolve(parsed[8].value(), &theme),
        StyleValue::Radius(RadiusValue::Points(10)),
        "outline radius uses the radius scale"
    );
    assert_eq!(
        resolve(parsed[5].value(), &theme),
        StyleValue::Color(Color::Literal([161, 161, 161, 255])),
        "outline-ring resolves the ring token through the theme"
    );
}

#[test]
fn outline_state_variants_are_paint_and_bad_steps_are_errors() {
    let parsed = parse_class_literal(
        "focus-visible:ring focus-visible:outline-offset-2 focus:outline-ring-border",
    )
    .expect("outline is paint");
    assert_eq!(
        parsed
            .iter()
            .map(|declaration| declaration.condition())
            .collect::<Vec<_>>(),
        vec![
            Condition::FOCUS_VISIBLE,
            Condition::FOCUS_VISIBLE,
            Condition::FOCUS_VISIBLE,
            Condition::FOCUS,
        ],
        "ring expands to width and color declarations under the same condition"
    );
    let offset = parse_class_literal("outline-offset-5").expect_err("bad offset step");
    assert_eq!(offset[0].message(), "unknown spacing step");
    let radius = parse_class_literal("outline-radius-huge").expect_err("bad radius step");
    assert_eq!(radius[0].message(), "unknown outline radius step");
    let literal = parse_class_literal("outline-[3px]").expect_err("hardcoded width");
    assert_eq!(literal[0].message(), "unknown class token");
}

#[test]
fn overflow_utilities_map_to_per_axis_declarations() {
    let parsed =
        parse_class_literal("overflow-hidden overflow-x-auto overflow-y-scroll overflow-visible")
            .expect("parse");
    assert_eq!(
        parsed,
        vec![
            declaration(Property::OverflowX, StyleValue::Overflow(Overflow::Hidden)),
            declaration(Property::OverflowY, StyleValue::Overflow(Overflow::Hidden)),
            declaration(Property::OverflowX, StyleValue::Overflow(Overflow::Auto)),
            declaration(Property::OverflowY, StyleValue::Overflow(Overflow::Scroll)),
            declaration(Property::OverflowX, StyleValue::Overflow(Overflow::Visible)),
            declaration(Property::OverflowY, StyleValue::Overflow(Overflow::Visible)),
        ]
    );
    assert_eq!(Overflow::default(), Overflow::Visible);
    assert!(!Overflow::Visible.clips());
    assert!(Overflow::Hidden.clips());
    assert!(!Overflow::Hidden.is_scrollable());
    assert!(Overflow::Auto.is_scrollable());
    assert!(Overflow::Scroll.is_scrollable());
    let state = parse_class_literal("hover:overflow-hidden").expect_err("state variant");
    assert_eq!(
        state[0].message(),
        "state variants may only set paint properties"
    );
}

#[test]
fn scrollbar_width_utilities_carry_their_tokens() {
    let parsed =
        parse_class_literal("scrollbar-auto scrollbar-thin scrollbar-none").expect("parse");
    assert_eq!(
        parsed,
        vec![
            token(
                Property::ScrollbarWidth,
                TokenId::ScrollbarWidth(ScrollbarWidthToken::Default)
            ),
            token(
                Property::ScrollbarWidth,
                TokenId::ScrollbarWidth(ScrollbarWidthToken::Thin)
            ),
            token(
                Property::ScrollbarWidth,
                TokenId::ScrollbarWidth(ScrollbarWidthToken::None)
            ),
        ]
    );
    let theme = Theme::light();
    assert_eq!(theme.scrollbar_width(ScrollbarWidthToken::Default), Ok(8));
    assert_eq!(theme.scrollbar_width(ScrollbarWidthToken::Thin), Ok(4));
    assert_eq!(theme.scrollbar_width(ScrollbarWidthToken::None), Ok(0));
}

#[test]
fn stacking_utilities_map_to_z_layer_tokens() {
    let parsed =
        parse_class_literal("z-base z-raised z-sticky z-overlay z-modal z-toast z-tooltip")
            .expect("parse");
    let expected: Vec<StyleDeclaration> = [
        ZLayerToken::Base,
        ZLayerToken::Raised,
        ZLayerToken::Sticky,
        ZLayerToken::Overlay,
        ZLayerToken::Modal,
        ZLayerToken::Toast,
        ZLayerToken::Tooltip,
    ]
    .into_iter()
    .map(|layer| token(Property::ZIndex, TokenId::ZLayer(layer)))
    .collect();
    assert_eq!(parsed, expected);
}

#[test]
fn z_index_resolves_through_the_theme_and_is_base_only() {
    let theme = Theme::light();
    let resolved = |text: &'static str| {
        parse_class_literal(text)
            .expect("parse")
            .into_iter()
            .map(|declaration| (declaration.property(), resolve(declaration.value(), &theme)))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        resolved("z-overlay"),
        vec![(Property::ZIndex, StyleValue::ZIndex(30))]
    );
    let state = parse_class_literal("hover:z-modal").expect_err("state variant");
    assert_eq!(
        state[0].message(),
        "state variants may only set paint properties"
    );
}

#[test]
fn inset_utilities_resolve_against_the_theme() {
    let theme = Theme::light();
    let resolved = |text: &'static str| -> Vec<(Property, StyleValue)> {
        parse_class_literal(text)
            .expect("parse")
            .into_iter()
            .map(|declaration| (declaration.property(), resolve(declaration.value(), &theme)))
            .collect()
    };
    assert_eq!(
        resolved("inset-2"),
        vec![
            (Property::InsetTop, StyleValue::Points(8)),
            (Property::InsetRight, StyleValue::Points(8)),
            (Property::InsetBottom, StyleValue::Points(8)),
            (Property::InsetLeft, StyleValue::Points(8)),
        ]
    );
    assert_eq!(
        resolved("inset-y-1"),
        vec![
            (Property::InsetTop, StyleValue::Points(4)),
            (Property::InsetBottom, StyleValue::Points(4)),
        ]
    );
    assert_eq!(
        resolved("left-6"),
        vec![(Property::InsetLeft, StyleValue::Points(24))]
    );
}

#[test]
fn invalid_layout_values_and_state_variants_are_errors() {
    let step = parse_class_literal("top-9").expect_err("bad inset step");
    assert_eq!(step[0].message(), "unknown spacing step");
    let ratio = parse_class_literal("aspect-ultrawide").expect_err("unknown ratio");
    assert_eq!(ratio[0].message(), "unknown class token");
    let state = parse_class_literal("hover:absolute").expect_err("layout state variant");
    assert_eq!(
        state[0].message(),
        "state variants may only set paint properties"
    );
    let state_inset = parse_class_literal("open:top-2").expect_err("layout state variant");
    assert_eq!(
        state_inset[0].message(),
        "state variants may only set paint properties"
    );
}

#[test]
fn aspect_ratios_are_positive_fractions() {
    assert_eq!(AspectRatio::new(16, 9).numerator(), 16);
    assert_eq!(AspectRatio::new(16, 9).denominator(), 9);
    assert!((AspectRatio::new(16, 9).ratio() - 16.0 / 9.0).abs() < f32::EPSILON);
    assert!((AspectRatio::new(1, 1).ratio() - 1.0).abs() < f32::EPSILON);
}

#[test]
fn migrated_utilities_resolve_to_the_previous_defaults() {
    let theme = Theme::light();
    let resolved = |text: &'static str| -> Vec<(Property, StyleValue)> {
        parse_class_literal(text)
            .expect("parse")
            .into_iter()
            .map(|declaration| (declaration.property(), resolve(declaration.value(), &theme)))
            .collect()
    };
    let color = |rgba| StyleValue::Color(Color::Literal(rgba));
    assert_eq!(
        resolved("bg-surface"),
        vec![(Property::Background, color([248, 248, 248, 255]))]
    );
    assert_eq!(
        resolved("bg-control"),
        vec![(Property::Background, color([245, 245, 245, 255]))]
    );
    assert_eq!(
        resolved("bg-control-hover"),
        vec![(Property::Background, color([235, 235, 235, 255]))]
    );
    assert_eq!(
        resolved("bg-control-pressed"),
        vec![(Property::Background, color([222, 222, 222, 255]))]
    );
    assert_eq!(
        resolved("bg-accent"),
        vec![(Property::Background, color([23, 23, 23, 255]))]
    );
    assert_eq!(
        resolved("bg-accent-hover"),
        vec![(Property::Background, color([69, 69, 69, 255]))]
    );
    assert_eq!(
        resolved("bg-accent-pressed"),
        vec![(Property::Background, color([93, 93, 93, 255]))]
    );
    assert_eq!(
        resolved("bg-danger"),
        vec![(Property::Background, color([228, 0, 22, 255]))]
    );
    assert_eq!(
        resolved("bg-danger-hover"),
        vec![(Property::Background, color([233, 51, 69, 255]))]
    );
    assert_eq!(
        resolved("text-default"),
        vec![(Property::TextColor, color([10, 10, 10, 255]))]
    );
    assert_eq!(
        resolved("text-muted"),
        vec![(Property::TextColor, color([115, 115, 115, 255]))]
    );
    assert_eq!(
        resolved("text-inverse"),
        vec![(Property::TextColor, color([250, 250, 250, 255]))]
    );
    assert_eq!(
        resolved("text-disabled"),
        vec![(Property::TextColor, color([185, 185, 185, 255]))]
    );
    assert_eq!(
        resolved("border-default"),
        vec![(Property::BorderColor, color([229, 229, 229, 255]))]
    );
    assert_eq!(
        resolved("border-accent"),
        vec![(Property::BorderColor, color([23, 23, 23, 255]))]
    );
    assert_eq!(
        resolved("p-2"),
        vec![
            (Property::PaddingTop, StyleValue::Points(8)),
            (Property::PaddingRight, StyleValue::Points(8)),
            (Property::PaddingBottom, StyleValue::Points(8)),
            (Property::PaddingLeft, StyleValue::Points(8)),
        ]
    );
    assert_eq!(
        resolved("px-3"),
        vec![
            (Property::PaddingLeft, StyleValue::Points(12)),
            (Property::PaddingRight, StyleValue::Points(12)),
        ]
    );
    assert_eq!(
        resolved("py-1"),
        vec![
            (Property::PaddingTop, StyleValue::Points(4)),
            (Property::PaddingBottom, StyleValue::Points(4)),
        ]
    );
    assert_eq!(
        resolved("gap-4"),
        vec![(Property::Gap, StyleValue::Points(16))]
    );
    for (utility, points) in [
        ("rounded-sm", 6),
        ("rounded-md", 8),
        ("rounded-lg", 10),
        ("rounded-2xl", 18),
        ("rounded-3xl", 22),
        ("rounded-4xl", 26),
    ] {
        assert_eq!(
            resolved(utility),
            vec![(
                Property::Radius,
                StyleValue::Radius(RadiusValue::Points(points))
            )],
            "{utility}"
        );
    }
    for (utility, points) in [("text-sm", 12), ("text-base", 14), ("text-lg", 16)] {
        assert_eq!(
            resolved(utility),
            vec![(Property::FontSize, StyleValue::Points(points))],
            "{utility}"
        );
    }
    for (utility, weight) in [("font-normal", 400), ("font-semibold", 600)] {
        assert_eq!(
            resolved(utility),
            vec![(Property::FontWeight, StyleValue::Weight(weight))],
            "{utility}"
        );
    }
    let borders = resolved("border");
    assert_eq!(borders.len(), 4, "the shorthand covers every side");
    for (_, value) in borders {
        assert_eq!(value, StyleValue::Points(1), "border is one point");
    }
    assert_eq!(
        resolved("border-t-2"),
        vec![(Property::BorderTop, StyleValue::Points(2))]
    );
    assert_eq!(
        resolved("opacity-50"),
        vec![(Property::Opacity, StyleValue::Opacity(50))]
    );
}

#[test]
fn the_dark_theme_changes_only_color_tokens() {
    let light = Theme::light();
    let dark = Theme::dark();
    let resolve_color = |text: &'static str, theme: &Theme| {
        let declaration = parse_class_literal(text).expect("parse").remove(0);
        resolve(declaration.value(), theme)
    };
    assert_eq!(
        resolve_color("bg-accent", &dark),
        StyleValue::Color(Color::Literal([229, 229, 229, 255]))
    );
    assert_eq!(
        resolve_color("text-muted", &dark),
        StyleValue::Color(Color::Literal([161, 161, 161, 255]))
    );
    for utility in ["p-2", "rounded-md", "text-sm", "font-semibold", "border"] {
        assert_eq!(
            resolve_color(utility, &light),
            resolve_color(utility, &dark),
            "{utility} is not a color token"
        );
    }
}

#[test]
fn unknown_tokens_report_their_character_offset() {
    let errors = parse_class_literal("p-3 nope").expect_err("bad token");
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].token(), "nope");
    assert_eq!(errors[0].offset(), 4);
    assert_eq!(errors[0].message(), "unknown class token");
}

#[test]
fn hardcoded_visual_values_are_not_class_utilities() {
    // class 词表是封闭的 token 名表；任意颜色、长度与字号字面值都必须
    // 在展开期失败，不能成为绕过主题的旁路。
    for literal in [
        "bg-[#ff0000]",
        "p-[7px]",
        "gap-[3px]",
        "rounded-[3px]",
        "text-[13px]",
        "border-[3px]",
    ] {
        let errors = parse_class_literal(literal).expect_err("hardcoded value");
        assert_eq!(errors[0].token(), literal);
        assert!(
            !errors[0].message().is_empty(),
            "{literal} must carry a diagnostic"
        );
    }
}

#[test]
fn every_bad_token_is_reported() {
    let errors = parse_class_literal("nope also-bad p-9").expect_err("bad tokens");
    assert_eq!(
        errors.iter().map(ClassError::token).collect::<Vec<_>>(),
        vec!["nope", "also-bad", "p-9"]
    );
    assert_eq!(errors[2].message(), "unknown spacing step");
}

#[test]
fn semantic_conditions_select_their_declarations() {
    let parsed = parse_class_literal(
        "disabled:bg-control-hover checked:bg-accent focus:opacity-75 aria-pressed:text-inverse",
    )
    .expect("parse");
    assert_eq!(
        parsed,
        vec![
            StyleDeclaration::new(
                Property::Background,
                StyleValue::Token(TokenId::Color(ColorToken::MutedHover)),
                Condition::DISABLED
            ),
            StyleDeclaration::new(
                Property::Background,
                StyleValue::Token(TokenId::Color(ColorToken::Primary)),
                Condition::CHECKED
            ),
            StyleDeclaration::new(
                Property::Opacity,
                StyleValue::Token(TokenId::Opacity(OpacityToken::ThreeQuarters)),
                Condition::FOCUS,
            ),
            StyleDeclaration::new(
                Property::TextColor,
                StyleValue::Token(TokenId::Color(ColorToken::PrimaryForeground)),
                Condition::ARIA_PRESSED
            ),
        ]
    );
    assert!(Condition::FOCUS.rank() < Condition::DISABLED.rank());
    assert!(Condition::DISABLED.rank() < Condition::CHECKED.rank());
    assert!(Condition::CHECKED.rank() < Condition::ARIA_PRESSED.rank());
}

#[test]
fn the_extended_state_conditions_parse_with_the_documented_rank() {
    let parsed = parse_class_literal(
        "selected:bg-accent open:bg-control highlighted:bg-control-hover \
         placeholder:text-muted read-only:text-disabled indeterminate:bg-danger \
         invalid:border-accent drag-over:bg-accent-pressed",
    )
    .expect("parse");
    assert_eq!(
        parsed
            .iter()
            .map(|declaration| declaration.condition())
            .collect::<Vec<_>>(),
        vec![
            Condition::SELECTED,
            Condition::OPEN,
            Condition::HIGHLIGHTED,
            Condition::PLACEHOLDER,
            Condition::READ_ONLY,
            Condition::INDETERMINATE,
            Condition::INVALID,
            Condition::DRAG_OVER,
        ]
    );
    assert!(Condition::BASE.rank() < Condition::DARK.rank());
    assert!(Condition::DARK.rank() < Condition::HOVER.rank());
    assert!(Condition::HOVER.rank() < Condition::FOCUS.rank());
    assert!(Condition::FOCUS.rank() < Condition::FOCUS_VISIBLE.rank());
    assert!(Condition::FOCUS_VISIBLE.rank() < Condition::ACTIVE.rank());
    assert!(Condition::ACTIVE.rank() < Condition::DRAG_OVER.rank());
    assert!(Condition::DRAG_OVER.rank() < Condition::DISABLED.rank());
    assert!(Condition::DISABLED.rank() < Condition::CHECKED.rank());
    assert!(Condition::CHECKED.rank() < Condition::ARIA_PRESSED.rank());
    assert!(Condition::ARIA_PRESSED.rank() < Condition::SELECTED.rank());
    assert!(Condition::SELECTED.rank() < Condition::OPEN.rank());
    assert!(Condition::OPEN.rank() < Condition::HIGHLIGHTED.rank());
    assert!(Condition::HIGHLIGHTED.rank() < Condition::PLACEHOLDER.rank());
    assert!(Condition::PLACEHOLDER.rank() < Condition::READ_ONLY.rank());
    assert!(Condition::READ_ONLY.rank() < Condition::INDETERMINATE.rank());
    assert!(Condition::INDETERMINATE.rank() < Condition::INVALID.rank());
}

#[test]
fn new_state_conditions_still_reject_layout_properties() {
    let errors =
        parse_class_literal("selected:w-full open:p-2 invalid:min-w-4 drag-over:leading-tight")
            .expect_err("layout properties");
    assert_eq!(errors.len(), 4);
    for error in &errors {
        assert_eq!(
            error.message(),
            "state variants may only set paint properties",
            "{}",
            error.token()
        );
    }
}

#[test]
fn state_variants_may_only_set_paint_properties() {
    let errors = parse_class_literal("disabled:px-2 disabled:w-full").expect_err("layout");
    assert_eq!(errors.len(), 2);
    assert_eq!(
        errors[0].message(),
        "state variants may only set paint properties"
    );
    let paint = parse_class_literal("disabled:border disabled:opacity-50 disabled:rounded-md")
        .expect("border width, opacity and radius are paint");
    assert_eq!(
        paint.len(),
        6,
        "border expands to one paint declaration per side"
    );
}

#[test]
fn transient_conditions_parse_with_the_documented_rank() {
    let parsed = parse_class_literal(
        "hover:bg-control-hover active:bg-control-pressed focus-visible:border-accent",
    )
    .expect("parse");
    assert_eq!(
        parsed,
        vec![
            StyleDeclaration::new(
                Property::Background,
                StyleValue::Token(TokenId::Color(ColorToken::MutedHover)),
                Condition::HOVER
            ),
            StyleDeclaration::new(
                Property::Background,
                StyleValue::Token(TokenId::Color(ColorToken::MutedPressed)),
                Condition::ACTIVE
            ),
            StyleDeclaration::new(
                Property::BorderColor,
                StyleValue::Token(TokenId::Color(ColorToken::Primary)),
                Condition::FOCUS_VISIBLE
            ),
        ]
    );
    assert!(Condition::HOVER.rank() < Condition::FOCUS.rank());
    assert!(Condition::FOCUS_VISIBLE.rank() < Condition::ACTIVE.rank());
    assert!(Condition::ACTIVE.rank() < Condition::DISABLED.rank());
}

#[test]
fn the_dark_condition_has_the_lowest_rank() {
    let parsed = parse_class_literal("dark:bg-surface hover:bg-control-hover").expect("parse");
    assert_eq!(
        parsed,
        vec![
            StyleDeclaration::new(
                Property::Background,
                StyleValue::Token(TokenId::Color(ColorToken::Surface)),
                Condition::DARK
            ),
            StyleDeclaration::new(
                Property::Background,
                StyleValue::Token(TokenId::Color(ColorToken::MutedHover)),
                Condition::HOVER
            ),
        ]
    );
    assert!(Condition::DARK.rank() < Condition::HOVER.rank());
}

#[test]
fn stacked_conditions_parse_and_unregistered_layers_are_errors() {
    let stacked = parse_class_literal("dark:hover:bg-accent").expect("stacked conditions");
    assert_eq!(
        stacked[0].condition(),
        Condition::from_layers([Layer::Dark, Layer::Hover])
    );
    let unknown = parse_class_literal("pressed:bg-accent").expect_err("unknown");
    assert_eq!(unknown[0].message(), "unknown class condition");
    let unknown_layer = parse_class_literal("dark:pressed:bg-accent").expect_err("unknown layer");
    assert_eq!(unknown_layer[0].message(), "unknown class condition");
    let too_many = parse_class_literal("dark:hover:focus:active:disabled:bg-accent")
        .expect_err("more layers than the bound");
    assert_eq!(too_many[0].message(), "too many stacked conditions");
}

#[test]
fn condition_splitting_ignores_colons_inside_brackets() {
    let errors = parse_class_literal("data-[size=sm]:[--card-spacing:--spacing(3)]")
        .expect_err("arbitrary values are not in the vocabulary yet");
    assert_eq!(
        errors[0].message(),
        "unknown class token",
        "括号内的冒号不算叠加；条件只有 data-[size=sm] 一层"
    );
    let parens = parse_class_literal("hover:items-(a:b)").expect_err("unknown utility");
    assert_eq!(
        parens[0].message(),
        "unknown class token",
        "圆括号内的冒号同样不算叠加"
    );
    let unbalanced = parse_class_literal("data-[size=sm:bg-accent").expect_err("unbalanced");
    assert_eq!(
        unbalanced[0].message(),
        "unbalanced brackets in class token"
    );
}

#[test]
fn stacked_conditions_keep_their_written_order() {
    let dark_first = Condition::from_layers([Layer::Dark, Layer::Hover]);
    let hover_first = Condition::from_layers([Layer::Hover, Layer::Dark]);
    assert_ne!(dark_first, hover_first);
    assert_eq!(dark_first.layers(), &[Layer::Dark, Layer::Hover]);
    assert_eq!(hover_first.layers(), &[Layer::Hover, Layer::Dark]);
    assert_eq!(
        dark_first.rank(),
        hover_first.rank(),
        "书写顺序不改变 rank；同 rank 的冲突按源码顺序决胜"
    );
}

#[test]
fn a_stack_outranks_each_of_its_layers() {
    let stacked = Condition::from_layers([Layer::Dark, Layer::Hover]);
    assert!(stacked.rank() > Condition::HOVER.rank());
    assert!(stacked.rank() > Condition::DARK.rank());
    assert!(
        stacked.rank() < Condition::DISABLED.rank(),
        "叠加不越过条件链：disabled 仍然高于 hover"
    );
    let invalid = Condition::from_layers([Layer::Hover, Layer::Invalid]);
    assert!(invalid.rank() > Condition::INVALID.rank());
    assert!(invalid.rank() > stacked.rank());
    let deeper = Condition::from_layers([Layer::Dark, Layer::Hover, Layer::Focus]);
    assert!(
        deeper.rank() > stacked.rank(),
        "同最大值时层数多的一方更具体"
    );
}

#[test]
fn any_state_layer_makes_the_stack_a_state_variant() {
    assert!(
        Condition::from_layers([Layer::Dark]).is_state_variant(),
        "dark 是环境条件，但与状态一样只允许绘制属性"
    );
    assert!(Condition::from_layers([Layer::Dark, Layer::Hover]).is_state_variant());
    assert!(
        !Condition::from_layers([Layer::Attr {
            key: DataKey::Size,
            value: None
        }])
        .is_state_variant()
    );
    assert!(
        Condition::from_layers([
            Layer::Attr {
                key: DataKey::Size,
                value: None
            },
            Layer::Hover
        ])
        .is_state_variant(),
        "数据属性条件不限制属性，但叠加里的状态层仍然只允许绘制属性"
    );
}

#[test]
fn dynamic_lengths_are_fixed_point_and_resolve_against_the_font_size() {
    assert!((px(12.5).resolve(14.0) - 12.5).abs() < 0.01);
    assert!((em(2.0).resolve(14.0) - 28.0).abs() < 0.01);
    assert_eq!(px(1.0).unit(), LengthUnit::Points);
    assert_eq!(em(1.0).unit(), LengthUnit::Em);
    assert_eq!(px(1.0).percent_value(), None);
    // 百分比只由布局按包含块解析；resolve 没有包含块可参照。
    assert_eq!(Length::percent(42.5).resolve(14.0), 0.0);
    assert_eq!(Length::percent(42.5).percent_value(), Some(42.5));
    assert_eq!(Length::percent(150.0).percent_value(), Some(100.0));
    assert_eq!(Length::percent(-3.0).percent_value(), Some(0.0));
    assert_eq!(
        Length::percent(f32::NAN).percent_value(),
        Some(0.0),
        "a non-finite percent degrades to zero instead of trapping"
    );
    assert_eq!(Opacity::percent(50).value(), 50);
    assert_eq!(Opacity::percent(150).value(), 100, "opacity clamps to 100");
    assert_eq!(
        px(f32::NAN).resolve(14.0),
        0.0,
        "a non-finite length degrades to zero instead of trapping"
    );
}

#[test]
fn inline_declarations_carry_the_inline_origin() {
    let color = StyleValue::Color(Color::Token(ColorToken::Primary));
    let inline = StyleDeclaration::inline(Property::Background, color);
    assert_eq!(inline.origin(), StyleOrigin::Inline);
    assert_eq!(inline.condition(), Condition::BASE);
    assert_eq!(
        declaration(Property::Background, color).origin(),
        StyleOrigin::Class
    );
}

#[test]
fn an_empty_literal_has_no_declarations() {
    assert!(parse_class_literal("   ").expect("parse").is_empty());
}

#[test]
fn shadow_utilities_map_to_shadow_tokens_and_allow_state_variants() {
    let parsed = parse_class_literal("shadow-none shadow-sm shadow-md shadow-lg hover:shadow-lg")
        .expect("parse");
    assert_eq!(
        parsed,
        [
            ShadowToken::None,
            ShadowToken::Small,
            ShadowToken::Medium,
            ShadowToken::Large,
        ]
        .into_iter()
        .map(|shadow| token(Property::Shadow, TokenId::Shadow(shadow)))
        .chain([StyleDeclaration::new(
            Property::Shadow,
            StyleValue::Token(TokenId::Shadow(ShadowToken::Large)),
            Condition::HOVER,
        )])
        .collect::<Vec<_>>()
    );
    assert!(Property::Shadow.is_paint());
    assert_eq!(
        parse_class_literal("shadow-xl").expect_err("unknown shadow")[0].message(),
        "unknown class token"
    );
}

#[test]
fn transition_utilities_are_base_only_paint_declarations() {
    let parsed = parse_class_literal("transition-none transition-fast transition transition-slow")
        .expect("parse");
    assert_eq!(
        parsed,
        [
            Transition::new(MotionDurationToken::Instant, MotionEasingToken::Standard),
            Transition::FAST,
            Transition::NORMAL,
            Transition::SLOW,
        ]
        .into_iter()
        .map(|transition| declaration(Property::Transition, StyleValue::Transition(transition)))
        .collect::<Vec<_>>()
    );
    assert!(
        !Property::Transition.is_paint(),
        "a transition declaration describes animation, not a paint value"
    );
    let state = parse_class_literal("hover:transition-fast").expect_err("base only");
    assert_eq!(
        state[0].message(),
        "state variants may only set paint properties"
    );
}

#[test]
fn loop_animation_utilities_are_base_only_closed_classes() {
    let parsed = parse_class_literal("animate-none animate-spin animate-pulse").expect("parse");
    assert_eq!(
        parsed,
        [
            LoopAnimation::None,
            LoopAnimation::Spin,
            LoopAnimation::Pulse
        ]
        .into_iter()
        .map(|animation| { declaration(Property::Animation, StyleValue::Animation(animation),) })
        .collect::<Vec<_>>()
    );
    assert!(
        !Property::Animation.is_paint(),
        "a loop animation declaration describes motion, not a paint value"
    );
    let state = parse_class_literal("hover:animate-spin").expect_err("base only");
    assert_eq!(
        state[0].message(),
        "state variants may only set paint properties"
    );
    let unknown = parse_class_literal("animate-bounce").expect_err("closed set");
    assert_eq!(unknown[0].message(), "unknown class token");
}

#[test]
fn transform_utilities_map_to_tokens_and_allow_state_variants() {
    let parsed = parse_class_literal(
        "translate-x-1 translate-y-2 scale-95 rotate-90 hover:scale-105 hover:rotate-180",
    )
    .expect("parse");
    let transform = |token: TransformToken, condition: Condition| {
        StyleDeclaration::new(
            Property::Transform,
            StyleValue::Token(TokenId::Transform(token)),
            condition,
        )
    };
    assert_eq!(
        parsed,
        vec![
            transform(TransformToken::TranslateX1, Condition::BASE),
            transform(TransformToken::TranslateY2, Condition::BASE),
            transform(TransformToken::Scale95, Condition::BASE),
            transform(TransformToken::Rotate90, Condition::BASE),
            transform(TransformToken::Scale105, Condition::HOVER),
            transform(TransformToken::Rotate180, Condition::HOVER),
        ]
    );
    assert!(Property::Transform.is_paint());
    for (class, expected) in [
        ("translate-x-1", PaintTransform::translate(4.0, 0.0)),
        ("translate-y-2", PaintTransform::translate(0.0, 8.0)),
        ("scale-95", PaintTransform::scale(0.95)),
        ("rotate-90", PaintTransform::rotate(90.0)),
    ] {
        let declaration = parse_class_literal(class).expect("parse").remove(0);
        assert_eq!(
            resolve(declaration.value(), &Theme::light()),
            StyleValue::Transform(expected),
            "{class} resolves through its transform token"
        );
    }
    let unknown = parse_class_literal("translate-z-1").expect_err("unknown transform");
    assert_eq!(unknown[0].message(), "unknown class token");
}

#[test]
fn opacity_and_transform_utilities_never_embed_literal_values() {
    // 守卫封闭档位本身也必须走 token；只拒绝 `[..]` 任意字面量覆盖不到
    // 这些数值已经写进词表的情况。
    for (class, expected) in [
        ("opacity-25", TokenId::Opacity(OpacityToken::Quarter)),
        ("opacity-50", TokenId::Opacity(OpacityToken::Half)),
        ("opacity-75", TokenId::Opacity(OpacityToken::ThreeQuarters)),
        ("opacity-100", TokenId::Opacity(OpacityToken::Full)),
        (
            "translate-x-1",
            TokenId::Transform(TransformToken::TranslateX1),
        ),
        (
            "translate-x-2",
            TokenId::Transform(TransformToken::TranslateX2),
        ),
        (
            "translate-y-1",
            TokenId::Transform(TransformToken::TranslateY1),
        ),
        (
            "translate-y-2",
            TokenId::Transform(TransformToken::TranslateY2),
        ),
        ("scale-95", TokenId::Transform(TransformToken::Scale95)),
        ("scale-100", TokenId::Transform(TransformToken::Scale100)),
        ("scale-105", TokenId::Transform(TransformToken::Scale105)),
        ("rotate-90", TokenId::Transform(TransformToken::Rotate90)),
        ("rotate-180", TokenId::Transform(TransformToken::Rotate180)),
        ("rotate-270", TokenId::Transform(TransformToken::Rotate270)),
    ] {
        let declaration = parse_class_literal(class).expect("parse").remove(0);
        assert_eq!(
            declaration.value(),
            StyleValue::Token(expected),
            "{class} must reference its token instead of a literal value"
        );
    }
}

#[test]
fn cursor_utilities_map_to_the_closed_vocabulary_and_are_base_only() {
    let parsed = parse_class_literal(
        "cursor-default cursor-text cursor-pointer cursor-grab cursor-grabbing \
         cursor-col-resize cursor-row-resize cursor-not-allowed",
    )
    .expect("parse");
    assert_eq!(
        parsed,
        [
            Cursor::Default,
            Cursor::Text,
            Cursor::Pointer,
            Cursor::Grab,
            Cursor::Grabbing,
            Cursor::ResizeHorizontal,
            Cursor::ResizeVertical,
            Cursor::NotAllowed,
        ]
        .into_iter()
        .map(|cursor| declaration(Property::Cursor, StyleValue::Cursor(cursor)))
        .collect::<Vec<_>>()
    );
    let state = parse_class_literal("hover:cursor-pointer").expect_err("cursor is not paint");
    assert_eq!(
        state[0].message(),
        "state variants may only set paint properties"
    );
    let unknown = parse_class_literal("cursor-bogus").expect_err("unknown cursor");
    assert_eq!(unknown[0].message(), "unknown class token");
}

#[test]
fn text_layout_utilities_map_to_the_new_properties() {
    let parsed = parse_class_literal(
        "truncate line-clamp-2 underline line-through no-underline tracking-wide \
         whitespace-nowrap break-all break-words break-normal",
    )
    .expect("parse");
    let decoration =
        |value| declaration(Property::TextDecoration, StyleValue::TextDecoration(value));
    assert_eq!(
        parsed,
        vec![
            declaration(
                Property::TextWrap,
                StyleValue::TextWrap(TextWrapMode::NoWrap)
            ),
            declaration(
                Property::TextOverflow,
                StyleValue::TextOverflow(TextOverflow::Ellipsis)
            ),
            declaration(Property::LineClamp, StyleValue::LineClamp(2)),
            declaration(
                Property::TextOverflow,
                StyleValue::TextOverflow(TextOverflow::Ellipsis)
            ),
            decoration(TextDecoration::Underline),
            decoration(TextDecoration::LineThrough),
            decoration(TextDecoration::None),
            token(
                Property::LetterSpacing,
                TokenId::LetterSpacing(LetterSpacingToken::Wide)
            ),
            declaration(
                Property::TextWrap,
                StyleValue::TextWrap(TextWrapMode::NoWrap)
            ),
            declaration(
                Property::WordBreak,
                StyleValue::WordBreak(WordBreak::BreakAll)
            ),
            declaration(
                Property::OverflowWrap,
                StyleValue::OverflowWrap(OverflowWrap::BreakWord)
            ),
            declaration(
                Property::WordBreak,
                StyleValue::WordBreak(WordBreak::Normal)
            ),
        ]
    );
    let theme = Theme::light();
    assert_eq!(
        resolve(parsed[7].value(), &theme),
        StyleValue::LetterSpacing(LetterSpacing::from_fixed(2)),
        "tracking reads the letter-spacing token scale"
    );
}

#[test]
fn line_clamp_is_bounded_and_ellipsis_is_a_paint_free_marker() {
    assert_eq!(
        parse_class_literal("line-clamp-1").expect("parse"),
        vec![
            declaration(Property::LineClamp, StyleValue::LineClamp(1)),
            declaration(
                Property::TextOverflow,
                StyleValue::TextOverflow(TextOverflow::Ellipsis)
            ),
        ]
    );
    for bad in ["line-clamp-0", "line-clamp-33", "line-clamp-many"] {
        let errors = parse_class_literal(bad).expect_err("invalid clamp");
        assert_eq!(
            errors[0].message(),
            match bad {
                "line-clamp-0" | "line-clamp-33" => "line clamp is outside 1..=32",
                _ => "line clamp is a whole number",
            }
        );
    }
    assert!(Property::TextDecoration.is_paint());
    for property in [
        Property::TextOverflow,
        Property::LineClamp,
        Property::LetterSpacing,
        Property::WordBreak,
        Property::TextWrap,
        Property::OverflowWrap,
    ] {
        assert!(!property.is_paint(), "{property:?} changes layout");
    }
}

#[test]
fn text_decoration_is_the_only_stateful_text_property() {
    assert!(
        parse_class_literal("hover:underline focus-visible:line-through").is_ok(),
        "decoration changes paint only"
    );
    for class in [
        "hover:truncate",
        "focus:line-clamp-2",
        "active:tracking-wide",
    ] {
        let errors = parse_class_literal(class).expect_err("layout in a state variant");
        assert_eq!(
            errors[0].message(),
            "state variants may only set paint properties"
        );
    }
}

#[test]
fn grid_display_templates_and_spans_map_to_the_closed_vocabulary() {
    let parsed = parse_class_literal(
        "grid flex grid-cols-none grid-cols-3 grid-rows-2 grid-cols-auto grid-cols-min \
         grid-cols-max grid-rows-none grid-cols-fixed-4 grid-rows-fixed-2 \
         col-span-2 row-span-3 col-span-full row-span-full",
    )
    .expect("parse");
    assert_eq!(
        parsed,
        vec![
            declaration(Property::Display, StyleValue::Display(Display::Grid)),
            declaration(Property::Display, StyleValue::Display(Display::Flex)),
            declaration(
                Property::GridTemplateColumns,
                StyleValue::GridTemplate(GridTemplate::none())
            ),
            declaration(
                Property::GridTemplateColumns,
                StyleValue::GridTemplate(GridTemplate::repeat(3, GridTrack::Fraction(1)))
            ),
            declaration(
                Property::GridTemplateRows,
                StyleValue::GridTemplate(GridTemplate::repeat(2, GridTrack::Fraction(1)))
            ),
            declaration(
                Property::GridTemplateColumns,
                StyleValue::GridTemplate(GridTemplate::single(GridTrack::Auto))
            ),
            declaration(
                Property::GridTemplateColumns,
                StyleValue::GridTemplate(GridTemplate::single(GridTrack::MinContent))
            ),
            declaration(
                Property::GridTemplateColumns,
                StyleValue::GridTemplate(GridTemplate::single(GridTrack::MaxContent))
            ),
            declaration(
                Property::GridTemplateRows,
                StyleValue::GridTemplate(GridTemplate::none())
            ),
            token(
                Property::GridTemplateColumns,
                TokenId::Spacing(SpacingToken::Step4)
            ),
            token(
                Property::GridTemplateRows,
                TokenId::Spacing(SpacingToken::Step2)
            ),
            declaration(
                Property::GridColumn,
                StyleValue::GridSpan(GridSpan::Tracks(2))
            ),
            declaration(Property::GridRow, StyleValue::GridSpan(GridSpan::Tracks(3))),
            declaration(Property::GridColumn, StyleValue::GridSpan(GridSpan::Full)),
            declaration(Property::GridRow, StyleValue::GridSpan(GridSpan::Full)),
        ]
    );
    let theme = Theme::light();
    assert_eq!(
        resolve(parsed[9].value(), &theme),
        StyleValue::Points(16),
        "a fixed template carries the spacing token; the theme resolves it to 16 points"
    );
}

#[test]
fn grid_auto_tracks_flow_and_gaps_map_to_their_properties() {
    let parsed = parse_class_literal(
        "auto-cols-auto auto-cols-min auto-cols-max auto-cols-fr auto-rows-auto \
         auto-rows-fr auto-cols-6 auto-rows-3 grid-flow-row grid-flow-col \
         grid-flow-row-dense grid-flow-col-dense gap-x-2 gap-y-6 gap-4",
    )
    .expect("parse");
    let track = |property, value| declaration(property, StyleValue::GridTrack(value));
    assert_eq!(
        parsed,
        vec![
            track(Property::GridAutoColumns, GridTrack::Auto),
            track(Property::GridAutoColumns, GridTrack::MinContent),
            track(Property::GridAutoColumns, GridTrack::MaxContent),
            track(Property::GridAutoColumns, GridTrack::Fraction(1)),
            track(Property::GridAutoRows, GridTrack::Auto),
            track(Property::GridAutoRows, GridTrack::Fraction(1)),
            token(
                Property::GridAutoColumns,
                TokenId::Spacing(SpacingToken::Step6)
            ),
            token(
                Property::GridAutoRows,
                TokenId::Spacing(SpacingToken::Step3)
            ),
            declaration(
                Property::GridAutoFlow,
                StyleValue::GridAutoFlow(GridAutoFlow::Row)
            ),
            declaration(
                Property::GridAutoFlow,
                StyleValue::GridAutoFlow(GridAutoFlow::Column)
            ),
            declaration(
                Property::GridAutoFlow,
                StyleValue::GridAutoFlow(GridAutoFlow::RowDense)
            ),
            declaration(
                Property::GridAutoFlow,
                StyleValue::GridAutoFlow(GridAutoFlow::ColumnDense)
            ),
            token(Property::ColumnGap, TokenId::Spacing(SpacingToken::Step2)),
            token(Property::RowGap, TokenId::Spacing(SpacingToken::Step6)),
            token(Property::Gap, TokenId::Spacing(SpacingToken::Step4)),
        ]
    );
}

#[test]
fn grid_templates_and_spans_are_bounded_and_layout_only() {
    for (bad, message) in [
        ("grid-cols-0", "grid track count is outside 1..=12"),
        ("grid-rows-13", "grid track count is outside 1..=12"),
        ("grid-cols-many", "unknown grid track count"),
        ("grid-cols-fixed-9", "unknown grid track step"),
        ("col-span-0", "grid span is outside 1..=12"),
        ("row-span-13", "grid span is outside 1..=12"),
        ("col-span-many", "unknown grid span"),
        ("gap-x-9", "unknown grid gap step"),
        ("auto-rows-9", "unknown grid track step"),
    ] {
        let errors = parse_class_literal(bad).expect_err("invalid grid utility");
        assert_eq!(errors[0].message(), message, "{bad}");
    }
    for class in [
        "hover:grid",
        "focus:grid-cols-2",
        "active:col-span-2",
        "checked:grid-flow-col",
    ] {
        let errors = parse_class_literal(class).expect_err("layout in a state variant");
        assert_eq!(
            errors[0].message(),
            "state variants may only set paint properties"
        );
    }
    for property in [
        Property::Display,
        Property::GridTemplateColumns,
        Property::GridTemplateRows,
        Property::GridAutoColumns,
        Property::GridAutoRows,
        Property::GridAutoFlow,
        Property::GridColumn,
        Property::GridRow,
        Property::RowGap,
        Property::ColumnGap,
    ] {
        assert!(!property.is_paint(), "{property:?} changes layout");
    }
}

#[test]
fn viewport_and_container_conditions_parse_with_breakpoint_ranks() {
    let parsed = parse_class_literal(
        "sm:flex-row md:flex-row lg:flex-row xl:flex-row 3xl:flex-row 4xl:flex-row h-sm:h-full h-md:h-full @sm:flex-col @h-md:flex-col",
    )
    .expect("size conditions may set layout properties");
    assert_eq!(
        parsed
            .iter()
            .map(|declaration| declaration.condition())
            .collect::<Vec<_>>(),
        vec![
            Condition::viewport_width(Breakpoint::Small),
            Condition::viewport_width(Breakpoint::Medium),
            Condition::viewport_width(Breakpoint::Large),
            Condition::viewport_width(Breakpoint::XLarge),
            Condition::viewport_width(Breakpoint::ThreeXLarge),
            Condition::viewport_width(Breakpoint::FourXLarge),
            Condition::viewport_height(Breakpoint::Small),
            Condition::viewport_height(Breakpoint::Medium),
            Condition::container_width(Breakpoint::Small),
            Condition::container_height(Breakpoint::Medium),
        ]
    );
    assert!(Condition::viewport_width(Breakpoint::Small).is_size());
    assert!(Condition::viewport_width(Breakpoint::Small).is_viewport_size());
    assert!(!Condition::viewport_width(Breakpoint::Small).is_state_variant());
    assert!(Condition::container_height(Breakpoint::Medium).is_container_size());
    assert!(!Condition::container_height(Breakpoint::Medium).is_state_variant());
    assert!(!Condition::HOVER.is_size());
    assert!(Condition::HOVER.is_state_variant());
    assert_eq!(
        Layer::ViewportWidth(Breakpoint::Small).rank(),
        2,
        "the smallest viewport breakpoint ranks above dark"
    );
    assert!(Condition::DARK.rank() < Condition::viewport_width(Breakpoint::Small).rank());
    assert!(Condition::viewport_width(Breakpoint::XLarge).rank() < Condition::HOVER.rank());
    assert!(
        Condition::container_width(Breakpoint::FourXLarge).rank() < Condition::HOVER.rank(),
        "the widest container breakpoint still ranks below transient states"
    );
    assert!(
        Condition::viewport_width(Breakpoint::Small).rank()
            < Condition::container_width(Breakpoint::Small).rank(),
        "container conditions outrank viewport conditions at the same breakpoint"
    );
    assert!(
        Condition::container_width(Breakpoint::Small).rank()
            < Condition::viewport_width(Breakpoint::Medium).rank(),
        "a larger breakpoint outranks a smaller one across query sources"
    );
    assert!(
        Condition::container_width(Breakpoint::Small).rank()
            < Condition::container_width(Breakpoint::Medium).rank(),
        "larger breakpoints outrank smaller ones"
    );
}

#[test]
fn container_declarations_are_unconditional_and_size_conditions_are_closed() {
    let parsed = parse_class_literal("container @sm:flex-row container-size").expect("parse");
    assert_eq!(
        parsed
            .iter()
            .map(|declaration| (declaration.property(), declaration.value()))
            .collect::<Vec<_>>(),
        vec![
            (
                Property::Container,
                StyleValue::Container(ContainerType::InlineSize)
            ),
            (Property::FlexDirection, StyleValue::Row),
            (
                Property::Container,
                StyleValue::Container(ContainerType::Size)
            ),
        ]
    );
    assert!(!Property::Container.is_paint());
    let conditional = parse_class_literal("@sm:container").expect_err("conditional container");
    assert_eq!(
        conditional[0].message(),
        "the container class is declared unconditionally"
    );
    let state = parse_class_literal("hover:@sm:flex-row").expect_err("state layer over layout");
    assert_eq!(
        state[0].message(),
        "state variants may only set paint properties"
    );
    for class in [
        "xxl:flex-row",
        "2xl:flex-row",
        "h-xxl:flex-row",
        "@xxl:flex-row",
        "@h-xxl:flex-row",
    ] {
        let errors = parse_class_literal(class).expect_err("unknown breakpoint");
        assert_eq!(errors[0].message(), "unknown class condition", "{class}");
    }
    assert_eq!(Breakpoint::from_name("sm"), Some(Breakpoint::Small));
    assert_eq!(Breakpoint::from_name("xl"), Some(Breakpoint::XLarge));
    assert_eq!(Breakpoint::from_name("3xl"), Some(Breakpoint::ThreeXLarge));
    assert_eq!(Breakpoint::from_name("4xl"), Some(Breakpoint::FourXLarge));
    assert_eq!(Breakpoint::from_name("xxl"), None);
    assert_eq!(Breakpoint::from_name("2xl"), None);
}

#[test]
fn breakpoint_tokens_carry_the_min_size_policy() {
    let theme = Theme::light();
    assert_eq!(theme.breakpoint(BreakpointToken::Small), Ok(640));
    assert_eq!(theme.breakpoint(BreakpointToken::Medium), Ok(768));
    assert_eq!(theme.breakpoint(BreakpointToken::Large), Ok(1024));
    assert_eq!(theme.breakpoint(BreakpointToken::XLarge), Ok(1280));
    assert_eq!(theme.breakpoint(BreakpointToken::ThreeXLarge), Ok(1600));
    assert_eq!(theme.breakpoint(BreakpointToken::FourXLarge), Ok(2000));
    assert_eq!(Breakpoint::Small.token(), BreakpointToken::Small);
    assert_eq!(Breakpoint::ALL.len(), 6);
    assert_eq!(
        TokenId::from_name("breakpoint.md"),
        Ok(TokenId::Breakpoint(BreakpointToken::Medium))
    );
    assert_eq!(
        TokenId::Breakpoint(BreakpointToken::Large).name(),
        "breakpoint.lg"
    );
    assert_eq!(
        TokenId::Breakpoint(BreakpointToken::Large).kind(),
        TokenKind::Breakpoint
    );
}

#[test]
fn data_state_conditions_map_to_typed_state_conditions() {
    let parsed = parse_class_literal("data-open:bg-accent data-closed:bg-surface")
        .expect("state data conditions parse");
    assert_eq!(parsed[0].condition(), Condition::OPEN);
    assert_eq!(parsed[1].condition(), Condition::CLOSED);

    let parsed = parse_class_literal("data-checked:bg-accent data-unchecked:bg-surface")
        .expect("checkbox data conditions parse");
    assert_eq!(parsed[0].condition(), Condition::CHECKED);
    assert_eq!(parsed[1].condition(), Condition::UNCHECKED);

    let parsed = parse_class_literal("data-pressed:bg-accent data-expanded:bg-surface")
        .expect("pressed and expanded data conditions parse");
    assert_eq!(parsed[0].condition(), Condition::ARIA_PRESSED);
    assert_eq!(parsed[1].condition(), Condition::OPEN);
}

#[test]
fn data_attribute_conditions_carry_the_key_and_optional_value() {
    let parsed = parse_class_literal("data-[size=lg]:w-4 data-slot:w-2 data-[inset]:w-1")
        .expect("data attribute conditions parse");
    assert_eq!(
        parsed[0].condition(),
        Condition::attr(DataKey::Size, Some("lg"))
    );
    assert_eq!(parsed[1].condition(), Condition::attr(DataKey::Slot, None));
    assert_eq!(parsed[2].condition(), Condition::attr(DataKey::Inset, None));
}

#[test]
fn data_conditions_reject_unknown_keys_and_state_values() {
    let errors = parse_class_literal("data-[nope]:p-4").expect_err("unknown data key");
    assert_eq!(errors[0].message(), "unknown data attribute key");

    let errors = parse_class_literal("data-[state=open]:p-4").expect_err("state attribute");
    assert!(
        errors[0].message().contains("typed semantics"),
        "{errors:?}"
    );

    let errors = parse_class_literal("data-[open=true]:p-4").expect_err("state with value");
    assert!(errors[0].message().contains("take no value"), "{errors:?}");

    let errors = parse_class_literal("data-[]:p-4").expect_err("empty key");
    assert_eq!(errors[0].message(), "data conditions need a key");
}

#[test]
fn data_attribute_conditions_may_set_layout_properties() {
    let parsed = parse_class_literal("data-[size=lg]:p-4").expect("attribute condition parses");
    assert!(
        !parsed[0].condition().is_state_variant(),
        "属性条件描述组件变体，可以改变几何"
    );
    assert!(
        parsed[0].condition().rank() < Condition::HOVER.rank(),
        "属性条件低于交互瞬态"
    );
}

#[test]
fn alpha_modifiers_scale_the_color_token() {
    let parsed = parse_class_literal("bg-accent/50 text-inverse/0").expect("alpha modifiers parse");
    assert_eq!(
        parsed[0].value(),
        StyleValue::Color(Color::TokenAlpha(ColorToken::Primary, 50))
    );
    assert_eq!(
        parsed[1].value(),
        StyleValue::Color(Color::TokenAlpha(ColorToken::PrimaryForeground, 0))
    );
}

#[test]
fn alpha_modifiers_reject_non_colors_and_out_of_range_percentages() {
    let errors = parse_class_literal("p-4/50").expect_err("alpha on a spacing token");
    assert_eq!(
        errors[0].message(),
        "alpha modifiers apply to color utilities"
    );

    let errors = parse_class_literal("bg-accent/150").expect_err("percentage above 100");
    assert_eq!(
        errors[0].message(),
        "alpha modifier expects a percentage between 0 and 100"
    );

    let errors = parse_class_literal("bg-accent/half").expect_err("non numeric percentage");
    assert_eq!(errors[0].message(), "alpha modifier expects a percentage");
}
