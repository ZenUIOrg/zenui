use std::collections::HashSet;

use super::*;

/// 颜色 token，按登记顺序。
const COLOR_TOKENS: &[(&str, ColorToken)] = &[
    ("color.background", ColorToken::Background),
    ("color.surface", ColorToken::Surface),
    ("color.foreground", ColorToken::Foreground),
    ("color.muted", ColorToken::Muted),
    ("color.muted-hover", ColorToken::MutedHover),
    ("color.muted-pressed", ColorToken::MutedPressed),
    ("color.muted-foreground", ColorToken::MutedForeground),
    ("color.disabled-foreground", ColorToken::DisabledForeground),
    ("color.border", ColorToken::Border),
    ("color.input", ColorToken::Input),
    ("color.primary", ColorToken::Primary),
    ("color.primary-hover", ColorToken::PrimaryHover),
    ("color.primary-pressed", ColorToken::PrimaryPressed),
    ("color.primary-foreground", ColorToken::PrimaryForeground),
    ("color.destructive", ColorToken::Destructive),
    ("color.destructive-hover", ColorToken::DestructiveHover),
    (
        "color.destructive-foreground",
        ColorToken::DestructiveForeground,
    ),
    ("color.ring", ColorToken::Ring),
    ("color.ring-border", ColorToken::RingBorder),
    ("color.overlay", ColorToken::Overlay),
    ("color.shadow", ColorToken::Shadow),
    ("color.success", ColorToken::Success),
    ("color.warning", ColorToken::Warning),
    ("color.info", ColorToken::Info),
    ("color.card", ColorToken::Card),
    ("color.card-foreground", ColorToken::CardForeground),
    ("color.popover", ColorToken::Popover),
    ("color.popover-foreground", ColorToken::PopoverForeground),
    ("color.secondary", ColorToken::Secondary),
    (
        "color.secondary-foreground",
        ColorToken::SecondaryForeground,
    ),
    ("color.accent", ColorToken::Accent),
    ("color.accent-foreground", ColorToken::AccentForeground),
    ("color.chart-1", ColorToken::Chart1),
    ("color.chart-2", ColorToken::Chart2),
    ("color.chart-3", ColorToken::Chart3),
    ("color.chart-4", ColorToken::Chart4),
    ("color.chart-5", ColorToken::Chart5),
    ("color.sidebar", ColorToken::Sidebar),
    ("color.sidebar-foreground", ColorToken::SidebarForeground),
    ("color.sidebar-primary", ColorToken::SidebarPrimary),
    (
        "color.sidebar-primary-foreground",
        ColorToken::SidebarPrimaryForeground,
    ),
    ("color.sidebar-accent", ColorToken::SidebarAccent),
    (
        "color.sidebar-accent-foreground",
        ColorToken::SidebarAccentForeground,
    ),
    ("color.sidebar-border", ColorToken::SidebarBorder),
    ("color.sidebar-ring", ColorToken::SidebarRing),
    ("color.surface-foreground", ColorToken::SurfaceForeground),
    ("color.code", ColorToken::Code),
    ("color.code-foreground", ColorToken::CodeForeground),
    ("color.code-highlight", ColorToken::CodeHighlight),
    ("color.code-number", ColorToken::CodeNumber),
    ("color.selection", ColorToken::Selection),
    (
        "color.selection-foreground",
        ColorToken::SelectionForeground,
    ),
];

/// 间距 token，按登记顺序。
const SPACING_TOKENS: &[(&str, SpacingToken)] = &[
    ("space.0", SpacingToken::Step0),
    ("space.1", SpacingToken::Step1),
    ("space.2", SpacingToken::Step2),
    ("space.3", SpacingToken::Step3),
    ("space.4", SpacingToken::Step4),
    ("space.6", SpacingToken::Step6),
    ("space.8", SpacingToken::Step8),
    ("space.10", SpacingToken::Step10),
    ("space.12", SpacingToken::Step12),
    ("space.16", SpacingToken::Step16),
    ("space.20", SpacingToken::Step20),
    ("space.24", SpacingToken::Step24),
];

/// 圆角 token，按登记顺序。
const RADIUS_TOKENS: &[(&str, RadiusToken)] = &[
    ("radius.none", RadiusToken::None),
    ("radius.sm", RadiusToken::Small),
    ("radius.md", RadiusToken::Medium),
    ("radius.lg", RadiusToken::Large),
    ("radius.xl", RadiusToken::XLarge),
    ("radius.2xl", RadiusToken::TwoXLarge),
    ("radius.3xl", RadiusToken::ThreeXLarge),
    ("radius.4xl", RadiusToken::FourXLarge),
    ("radius.full", RadiusToken::Full),
];

/// 字号 token，按登记顺序。
const FONT_SIZE_TOKENS: &[(&str, FontSizeToken)] = &[
    ("font.size.xs", FontSizeToken::XSmall),
    ("font.size.sm", FontSizeToken::Small),
    ("font.size.base", FontSizeToken::Base),
    ("font.size.lg", FontSizeToken::Large),
    ("font.size.xl", FontSizeToken::XLarge),
    ("font.size.2xl", FontSizeToken::XXLarge),
];

/// 字重 token，按登记顺序。
const FONT_WEIGHT_TOKENS: &[(&str, FontWeightToken)] = &[
    ("font.weight.normal", FontWeightToken::Normal),
    ("font.weight.medium", FontWeightToken::Medium),
    ("font.weight.semibold", FontWeightToken::Semibold),
    ("font.weight.bold", FontWeightToken::Bold),
];

/// 行高 token，按登记顺序。
const LINE_HEIGHT_TOKENS: &[(&str, LineHeightToken)] = &[
    ("font.line-height.tight", LineHeightToken::Tight),
    ("font.line-height.normal", LineHeightToken::Normal),
    ("font.line-height.relaxed", LineHeightToken::Relaxed),
    ("font.line-height.loose", LineHeightToken::Loose),
];

/// 不透明度 token，按登记顺序。
const OPACITY_TOKENS: &[(&str, OpacityToken)] = &[
    ("opacity.25", OpacityToken::Quarter),
    ("opacity.50", OpacityToken::Half),
    ("opacity.75", OpacityToken::ThreeQuarters),
    ("opacity.100", OpacityToken::Full),
];

/// 绘制变换 token，按登记顺序。
const TRANSFORM_TOKENS: &[(&str, TransformToken)] = &[
    ("transform.translate-x.1", TransformToken::TranslateX1),
    ("transform.translate-x.2", TransformToken::TranslateX2),
    ("transform.translate-y.1", TransformToken::TranslateY1),
    ("transform.translate-y.2", TransformToken::TranslateY2),
    ("transform.scale.95", TransformToken::Scale95),
    ("transform.scale.100", TransformToken::Scale100),
    ("transform.scale.105", TransformToken::Scale105),
    ("transform.rotate.90", TransformToken::Rotate90),
    ("transform.rotate.180", TransformToken::Rotate180),
    ("transform.rotate.270", TransformToken::Rotate270),
];

/// 字距 token，按登记顺序。
const LETTER_SPACING_TOKENS: &[(&str, LetterSpacingToken)] = &[
    ("font.letter-spacing.tight", LetterSpacingToken::Tight),
    ("font.letter-spacing.normal", LetterSpacingToken::Normal),
    ("font.letter-spacing.wide", LetterSpacingToken::Wide),
];

/// 滚动条宽度 token，按登记顺序。
const SCROLLBAR_WIDTH_TOKENS: &[(&str, ScrollbarWidthToken)] = &[
    ("scrollbar.width.none", ScrollbarWidthToken::None),
    ("scrollbar.width.thin", ScrollbarWidthToken::Thin),
    ("scrollbar.width.default", ScrollbarWidthToken::Default),
];

/// 尺寸条件断点 token，按登记顺序。
const BREAKPOINT_TOKENS: &[(&str, BreakpointToken)] = &[
    ("breakpoint.sm", BreakpointToken::Small),
    ("breakpoint.md", BreakpointToken::Medium),
    ("breakpoint.lg", BreakpointToken::Large),
    ("breakpoint.xl", BreakpointToken::XLarge),
    ("breakpoint.3xl", BreakpointToken::ThreeXLarge),
    ("breakpoint.4xl", BreakpointToken::FourXLarge),
];

/// 边框宽度 token，按登记顺序。
const BORDER_WIDTH_TOKENS: &[(&str, BorderWidthToken)] = &[
    ("border-width.none", BorderWidthToken::None),
    ("border-width.thin", BorderWidthToken::Thin),
    ("border-width.thick", BorderWidthToken::Thick),
];

/// 阴影 token，按登记顺序。
const SHADOW_TOKENS: &[(&str, ShadowToken)] = &[
    ("shadow.none", ShadowToken::None),
    ("shadow.sm", ShadowToken::Small),
    ("shadow.md", ShadowToken::Medium),
    ("shadow.lg", ShadowToken::Large),
];

/// 动效时长 token，按登记顺序。
const MOTION_DURATION_TOKENS: &[(&str, MotionDurationToken)] = &[
    ("motion.duration.instant", MotionDurationToken::Instant),
    ("motion.duration.fast", MotionDurationToken::Fast),
    ("motion.duration.normal", MotionDurationToken::Normal),
    ("motion.duration.slow", MotionDurationToken::Slow),
];

/// 动效曲线 token，按登记顺序。
const MOTION_EASING_TOKENS: &[(&str, MotionEasingToken)] = &[
    ("motion.easing.standard", MotionEasingToken::Standard),
    ("motion.easing.decelerate", MotionEasingToken::Decelerate),
    ("motion.easing.accelerate", MotionEasingToken::Accelerate),
];

/// z 层级 token，按登记顺序。
const Z_LAYER_TOKENS: &[(&str, ZLayerToken)] = &[
    ("z.base", ZLayerToken::Base),
    ("z.raised", ZLayerToken::Raised),
    ("z.sticky", ZLayerToken::Sticky),
    ("z.overlay", ZLayerToken::Overlay),
    ("z.modal", ZLayerToken::Modal),
    ("z.toast", ZLayerToken::Toast),
    ("z.tooltip", ZLayerToken::Tooltip),
];

/// 一个类别内的每个 token 恰有一条登记，名称往返成立，登记顺序稳定。
fn assert_category<T>(
    expected: &[(&'static str, T)],
    kind: TokenKind,
    id_of: fn(T) -> TokenId,
    name_of: fn(T) -> &'static str,
    descriptor_of: fn(T) -> &'static TokenDescriptor,
    from_name: fn(&str) -> Result<T, UnknownToken>,
) where
    T: Copy + std::fmt::Debug + PartialEq,
{
    for &(name, token) in expected {
        let id = id_of(token);
        assert_eq!(id.kind(), kind, "category of `{name}`");
        assert_eq!(name_of(token), name, "canonical name of `{name}`");
        assert_eq!(id.name(), name, "TokenId name of `{name}`");
        assert_eq!(
            descriptor_of(token),
            id.descriptor(),
            "descriptor of `{name}`"
        );
        assert_eq!(from_name(name), Ok(token), "category lookup of `{name}`");
        assert_eq!(
            TokenId::from_name(name),
            Ok(id),
            "global lookup of `{name}`"
        );
        assert_eq!(id.descriptor().id(), id);
    }
    let registered = TOKENS
        .iter()
        .filter(|descriptor| descriptor.id.kind() == kind)
        .map(|descriptor| descriptor.id)
        .collect::<Vec<_>>();
    let expected_ids = expected
        .iter()
        .map(|&(_, token)| id_of(token))
        .collect::<Vec<_>>();
    assert_eq!(registered, expected_ids, "registry order for {kind}");
}

#[test]
fn every_token_has_exactly_one_registry_entry() {
    assert_category(
        COLOR_TOKENS,
        TokenKind::Color,
        TokenId::Color,
        ColorToken::name,
        ColorToken::descriptor,
        ColorToken::from_name,
    );
    assert_category(
        SPACING_TOKENS,
        TokenKind::Spacing,
        TokenId::Spacing,
        SpacingToken::name,
        SpacingToken::descriptor,
        SpacingToken::from_name,
    );
    assert_category(
        RADIUS_TOKENS,
        TokenKind::Radius,
        TokenId::Radius,
        RadiusToken::name,
        RadiusToken::descriptor,
        RadiusToken::from_name,
    );
    assert_category(
        FONT_SIZE_TOKENS,
        TokenKind::FontSize,
        TokenId::FontSize,
        FontSizeToken::name,
        FontSizeToken::descriptor,
        FontSizeToken::from_name,
    );
    assert_category(
        FONT_WEIGHT_TOKENS,
        TokenKind::FontWeight,
        TokenId::FontWeight,
        FontWeightToken::name,
        FontWeightToken::descriptor,
        FontWeightToken::from_name,
    );
    assert_category(
        LINE_HEIGHT_TOKENS,
        TokenKind::LineHeight,
        TokenId::LineHeight,
        LineHeightToken::name,
        LineHeightToken::descriptor,
        LineHeightToken::from_name,
    );
    assert_category(
        BORDER_WIDTH_TOKENS,
        TokenKind::BorderWidth,
        TokenId::BorderWidth,
        BorderWidthToken::name,
        BorderWidthToken::descriptor,
        BorderWidthToken::from_name,
    );
    assert_category(
        SHADOW_TOKENS,
        TokenKind::Shadow,
        TokenId::Shadow,
        ShadowToken::name,
        ShadowToken::descriptor,
        ShadowToken::from_name,
    );
    assert_category(
        MOTION_DURATION_TOKENS,
        TokenKind::MotionDuration,
        TokenId::MotionDuration,
        MotionDurationToken::name,
        MotionDurationToken::descriptor,
        MotionDurationToken::from_name,
    );
    assert_category(
        MOTION_EASING_TOKENS,
        TokenKind::MotionEasing,
        TokenId::MotionEasing,
        MotionEasingToken::name,
        MotionEasingToken::descriptor,
        MotionEasingToken::from_name,
    );
    assert_category(
        Z_LAYER_TOKENS,
        TokenKind::ZLayer,
        TokenId::ZLayer,
        ZLayerToken::name,
        ZLayerToken::descriptor,
        ZLayerToken::from_name,
    );
    assert_category(
        SCROLLBAR_WIDTH_TOKENS,
        TokenKind::ScrollbarWidth,
        TokenId::ScrollbarWidth,
        ScrollbarWidthToken::name,
        ScrollbarWidthToken::descriptor,
        ScrollbarWidthToken::from_name,
    );
    assert_category(
        OPACITY_TOKENS,
        TokenKind::Opacity,
        TokenId::Opacity,
        OpacityToken::name,
        OpacityToken::descriptor,
        OpacityToken::from_name,
    );
    assert_category(
        TRANSFORM_TOKENS,
        TokenKind::Transform,
        TokenId::Transform,
        TransformToken::name,
        TransformToken::descriptor,
        TransformToken::from_name,
    );
}

#[test]
fn category_iterators_cover_their_whole_category() {
    assert_eq!(ColorToken::tokens().count(), COLOR_TOKENS.len());
    assert_eq!(SpacingToken::tokens().count(), SPACING_TOKENS.len());
    assert_eq!(RadiusToken::tokens().count(), RADIUS_TOKENS.len());
    assert_eq!(FontSizeToken::tokens().count(), FONT_SIZE_TOKENS.len());
    assert_eq!(FontWeightToken::tokens().count(), FONT_WEIGHT_TOKENS.len());
    assert_eq!(LineHeightToken::tokens().count(), LINE_HEIGHT_TOKENS.len());
    assert_eq!(
        LetterSpacingToken::tokens().count(),
        LETTER_SPACING_TOKENS.len()
    );
    assert_eq!(
        BorderWidthToken::tokens().count(),
        BORDER_WIDTH_TOKENS.len()
    );
    assert_eq!(ShadowToken::tokens().count(), SHADOW_TOKENS.len());
    assert_eq!(
        MotionDurationToken::tokens().count(),
        MOTION_DURATION_TOKENS.len()
    );
    assert_eq!(
        MotionEasingToken::tokens().count(),
        MOTION_EASING_TOKENS.len()
    );
    assert_eq!(ZLayerToken::tokens().count(), Z_LAYER_TOKENS.len());
    assert_eq!(
        ScrollbarWidthToken::tokens().count(),
        SCROLLBAR_WIDTH_TOKENS.len()
    );
    assert_eq!(BreakpointToken::tokens().count(), BREAKPOINT_TOKENS.len());
    assert_eq!(OpacityToken::tokens().count(), OPACITY_TOKENS.len());
    assert_eq!(TransformToken::tokens().count(), TRANSFORM_TOKENS.len());
}

#[test]
fn registry_names_are_unique_and_grouped_by_category() {
    let mut expected = Vec::new();
    expected.extend(COLOR_TOKENS.iter().map(|&(name, _)| name));
    expected.extend(SPACING_TOKENS.iter().map(|&(name, _)| name));
    expected.extend(RADIUS_TOKENS.iter().map(|&(name, _)| name));
    expected.extend(FONT_SIZE_TOKENS.iter().map(|&(name, _)| name));
    expected.extend(FONT_WEIGHT_TOKENS.iter().map(|&(name, _)| name));
    expected.extend(LINE_HEIGHT_TOKENS.iter().map(|&(name, _)| name));
    expected.extend(LETTER_SPACING_TOKENS.iter().map(|&(name, _)| name));
    expected.extend(BORDER_WIDTH_TOKENS.iter().map(|&(name, _)| name));
    expected.extend(SHADOW_TOKENS.iter().map(|&(name, _)| name));
    expected.extend(MOTION_DURATION_TOKENS.iter().map(|&(name, _)| name));
    expected.extend(MOTION_EASING_TOKENS.iter().map(|&(name, _)| name));
    expected.extend(Z_LAYER_TOKENS.iter().map(|&(name, _)| name));
    expected.extend(SCROLLBAR_WIDTH_TOKENS.iter().map(|&(name, _)| name));
    expected.extend(BREAKPOINT_TOKENS.iter().map(|&(name, _)| name));
    expected.extend(OPACITY_TOKENS.iter().map(|&(name, _)| name));
    expected.extend(TRANSFORM_TOKENS.iter().map(|&(name, _)| name));
    let registered = TOKENS
        .iter()
        .map(|descriptor| descriptor.name())
        .collect::<Vec<_>>();
    assert_eq!(registered, expected);
    let unique = registered.iter().copied().collect::<HashSet<_>>();
    assert_eq!(unique.len(), registered.len(), "duplicate token name");
    assert_eq!(TOKENS.len(), TOKEN_COUNT);
    assert_eq!(TokenId::all().count(), TOKEN_COUNT);
}

#[test]
fn unknown_names_are_explicit_errors() {
    let error = TokenId::from_name("color.missing").expect_err("unknown token");
    assert_eq!(error.name(), "color.missing");
    assert_eq!(error.to_string(), "unknown token `color.missing`");

    assert!(TokenId::from_name("").is_err());
    assert!(TokenId::from_name("Color.Primary").is_err());
    assert!(TokenId::from_name("primary").is_err());
    assert!(ColorToken::from_name("space.4").is_err());
    assert!(SpacingToken::from_name("color.primary").is_err());
    assert!(ColorToken::from_name("color.primary-foreground").is_ok());
    assert_eq!(
        ColorToken::from_name("color.primary").expect("color"),
        ColorToken::Primary
    );
}

#[test]
fn base_values_match_their_token_kinds() {
    for descriptor in TOKENS {
        assert_eq!(
            descriptor.base().kind(),
            descriptor.id().kind(),
            "base value kind of `{}`",
            descriptor.name()
        );
    }
}

fn base(id: TokenId) -> TokenValue {
    id.descriptor().base()
}

fn spacing_points(id: TokenId) -> i32 {
    match base(id) {
        TokenValue::Spacing(points) => points,
        other => panic!("expected spacing value, found {other:?}"),
    }
}

fn font_size_points(id: TokenId) -> i32 {
    match base(id) {
        TokenValue::FontSize(points) => points,
        other => panic!("expected font size value, found {other:?}"),
    }
}

fn font_weights(id: TokenId) -> u16 {
    match base(id) {
        TokenValue::FontWeight(weight) => weight,
        other => panic!("expected font weight value, found {other:?}"),
    }
}

fn line_heights(id: TokenId) -> LineHeight {
    match base(id) {
        TokenValue::LineHeight(height) => height,
        other => panic!("expected line height value, found {other:?}"),
    }
}

fn letter_spacings(id: TokenId) -> crate::LetterSpacing {
    match base(id) {
        TokenValue::LetterSpacing(spacing) => spacing,
        other => panic!("expected letter spacing value, found {other:?}"),
    }
}

fn border_widths(id: TokenId) -> i32 {
    match base(id) {
        TokenValue::BorderWidth(width) => width,
        other => panic!("expected border width value, found {other:?}"),
    }
}

fn shadows(id: TokenId) -> ShadowValue {
    match base(id) {
        TokenValue::Shadow(shadow) => shadow,
        other => panic!("expected shadow value, found {other:?}"),
    }
}

fn durations(id: TokenId) -> u16 {
    match base(id) {
        TokenValue::MotionDuration(duration) => duration,
        other => panic!("expected motion duration value, found {other:?}"),
    }
}

fn easings(id: TokenId) -> CubicBezier {
    match base(id) {
        TokenValue::MotionEasing(easing) => easing,
        other => panic!("expected motion easing value, found {other:?}"),
    }
}

fn z_layers(id: TokenId) -> i16 {
    match base(id) {
        TokenValue::ZLayer(layer) => layer,
        other => panic!("expected z layer value, found {other:?}"),
    }
}

#[test]
fn spacing_scale_is_strictly_monotonic() {
    let points = SPACING_TOKENS
        .iter()
        .map(|&(_, token)| spacing_points(TokenId::Spacing(token)))
        .collect::<Vec<_>>();
    assert_eq!(points, [0, 4, 8, 12, 16, 24, 32, 40, 48, 64, 80, 96]);
    assert!(points.windows(2).all(|pair| pair[0] < pair[1]));
}

#[test]
fn radius_scale_grows_to_the_pill() {
    let values = RADIUS_TOKENS
        .iter()
        .map(|&(_, token)| match base(TokenId::Radius(token)) {
            TokenValue::Radius(radius) => radius,
            other => panic!("expected radius value, found {other:?}"),
        })
        .collect::<Vec<_>>();
    assert_eq!(
        values[..8],
        [
            RadiusValue::Points(0),
            RadiusValue::Points(6),
            RadiusValue::Points(8),
            RadiusValue::Points(10),
            RadiusValue::Points(14),
            RadiusValue::Points(18),
            RadiusValue::Points(22),
            RadiusValue::Points(26),
        ]
    );
    assert_eq!(values[8], RadiusValue::Full);
    let points = values[..8]
        .iter()
        .map(|value| match value {
            RadiusValue::Points(points) => *points,
            RadiusValue::Full => panic!("the pill radius is not a point value"),
        })
        .collect::<Vec<_>>();
    assert!(points.windows(2).all(|pair| pair[0] < pair[1]));
}

#[test]
fn font_scales_are_strictly_monotonic() {
    let sizes = FONT_SIZE_TOKENS
        .iter()
        .map(|&(_, token)| font_size_points(TokenId::FontSize(token)))
        .collect::<Vec<_>>();
    assert_eq!(sizes, [11, 12, 14, 16, 20, 24]);
    assert!(sizes.windows(2).all(|pair| pair[0] < pair[1]));

    let weights = FONT_WEIGHT_TOKENS
        .iter()
        .map(|&(_, token)| font_weights(TokenId::FontWeight(token)))
        .collect::<Vec<_>>();
    assert_eq!(weights, [400, 500, 600, 700]);
    assert!(weights.windows(2).all(|pair| pair[0] < pair[1]));

    let heights = LINE_HEIGHT_TOKENS
        .iter()
        .map(|&(_, token)| line_heights(TokenId::LineHeight(token)).fixed())
        .collect::<Vec<_>>();
    assert_eq!(heights, [80, 96, 112, 128]);
    assert!(heights.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(LineHeight::from_fixed(96).resolve(14), 21);

    let spacings = LETTER_SPACING_TOKENS
        .iter()
        .map(|&(_, token)| letter_spacings(TokenId::LetterSpacing(token)))
        .collect::<Vec<_>>();
    assert_eq!(
        spacings
            .iter()
            .map(|spacing| spacing.fixed())
            .collect::<Vec<_>>(),
        [-2, 0, 2]
    );
    assert_eq!(spacings[0].resolve(16.0), -0.5);
    assert_eq!(spacings[2].resolve(16.0), 0.5);
}

#[test]
fn border_widths_are_ordered() {
    let widths = BORDER_WIDTH_TOKENS
        .iter()
        .map(|&(_, token)| border_widths(TokenId::BorderWidth(token)))
        .collect::<Vec<_>>();
    assert_eq!(widths, [0, 1, 2]);
    assert!(widths.windows(2).all(|pair| pair[0] < pair[1]));
}

#[test]
fn shadow_levels_add_depth() {
    let values = SHADOW_TOKENS
        .iter()
        .map(|&(_, token)| shadows(TokenId::Shadow(token)))
        .collect::<Vec<_>>();
    assert_eq!(values[0], ShadowValue::new(0, 0, 0, 0, ColorToken::Shadow));
    for shadow in &values {
        assert_eq!(shadow.color(), ColorToken::Shadow);
        assert_eq!(shadow.offset_x(), 0);
        assert_eq!(shadow.spread(), 0);
    }
    for pair in values[1..].windows(2) {
        assert!(pair[0].offset_y() < pair[1].offset_y());
        assert!(pair[0].blur() < pair[1].blur());
    }
}

#[test]
fn motion_tokens_are_ordered_and_bounded() {
    let durations = MOTION_DURATION_TOKENS
        .iter()
        .map(|&(_, token)| durations(TokenId::MotionDuration(token)))
        .collect::<Vec<_>>();
    assert_eq!(durations, [0, 100, 200, 300]);
    assert!(durations.windows(2).all(|pair| pair[0] < pair[1]));

    let easings = MOTION_EASING_TOKENS
        .iter()
        .map(|&(_, token)| easings(TokenId::MotionEasing(token)))
        .collect::<Vec<_>>();
    assert_eq!(
        easings,
        [
            CubicBezier::new(400, 0, 200, 1000),
            CubicBezier::new(0, 0, 200, 1000),
            CubicBezier::new(400, 0, 1000, 1000),
        ]
    );
    for easing in easings {
        assert!((0..=1000).contains(&easing.x1()));
        assert!((0..=1000).contains(&easing.x2()));
    }
}

#[test]
fn z_layers_are_strictly_ordered() {
    let layers = Z_LAYER_TOKENS
        .iter()
        .map(|&(_, token)| z_layers(TokenId::ZLayer(token)))
        .collect::<Vec<_>>();
    assert_eq!(layers, [0, 10, 20, 30, 40, 50, 60]);
    assert!(layers.windows(2).all(|pair| pair[0] < pair[1]));
}
