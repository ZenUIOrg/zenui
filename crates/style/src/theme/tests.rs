use super::*;
use crate::PaintTransform;
use crate::token::{
    ColorToken, CubicBezier, FontSizeToken, FontWeightToken, LineHeightToken, MotionDurationToken,
    MotionEasingToken, OpacityToken, RadiusToken, RadiusValue, ShadowToken, ShadowValue,
    SpacingToken, TOKENS, TokenId, TokenKind, TokenValue, TransformToken, ZLayerToken,
};

/// 一组可区分的系统颜色样本。
const HC: HighContrastColors = HighContrastColors {
    window: [1, 2, 3, 255],
    window_text: [4, 5, 6, 255],
    button_face: [7, 8, 9, 255],
    button_highlight: [10, 11, 12, 255],
    button_shadow: [13, 14, 15, 255],
    gray_text: [16, 17, 18, 255],
    highlight: [19, 20, 21, 255],
    highlight_text: [22, 23, 24, 255],
    window_frame: [25, 26, 27, 255],
};

#[test]
fn the_default_theme_is_the_light_theme() {
    assert_eq!(Theme::default(), Theme::light());
    assert_eq!(Theme::default().mode(), ThemeMode::Light);
}

#[test]
fn built_in_themes_resolve_every_token() {
    let themes = [Theme::light(), Theme::dark(), Theme::high_contrast(HC)];
    for theme in themes {
        for descriptor in TOKENS {
            let value = theme
                .get(descriptor.id())
                .unwrap_or_else(|_| panic!("{} misses `{}`", theme.mode(), descriptor.name()));
            assert_eq!(
                value.kind(),
                descriptor.id().kind(),
                "{} value kind of `{}`",
                theme.mode(),
                descriptor.name()
            );
        }
    }
}

#[test]
fn theme_modes_are_reported() {
    assert_eq!(Theme::light().mode(), ThemeMode::Light);
    assert_eq!(Theme::dark().mode(), ThemeMode::Dark);
    assert_eq!(Theme::high_contrast(HC).mode(), ThemeMode::HighContrast);
    assert_eq!(Theme::empty().mode(), ThemeMode::Custom);
    assert_eq!(ThemeMode::HighContrast.to_string(), "high-contrast");
}

#[test]
fn light_and_dark_carry_their_own_colors() {
    let light = Theme::light();
    assert_eq!(
        light.color(ColorToken::Background),
        Ok([244, 244, 245, 255])
    );
    assert_eq!(light.color(ColorToken::Surface), Ok([255, 255, 255, 255]));
    assert_eq!(light.color(ColorToken::Foreground), Ok([24, 24, 27, 255]));
    assert_eq!(
        light.color(ColorToken::MutedHover),
        Ok([212, 212, 216, 255])
    );
    assert_eq!(
        light.color(ColorToken::DisabledForeground),
        Ok([161, 161, 170, 255])
    );
    assert_eq!(light.color(ColorToken::Primary), Ok([37, 99, 235, 255]));
    assert_eq!(
        light.color(ColorToken::PrimaryHover),
        Ok([29, 78, 216, 255])
    );
    assert_eq!(
        light.color(ColorToken::PrimaryPressed),
        Ok([30, 64, 175, 255])
    );
    assert_eq!(
        light.color(ColorToken::DestructiveHover),
        Ok([185, 28, 28, 255])
    );

    let dark = Theme::dark();
    assert_eq!(dark.color(ColorToken::Background), Ok([9, 9, 11, 255]));
    assert_eq!(dark.color(ColorToken::Surface), Ok([24, 24, 27, 255]));
    assert_eq!(dark.color(ColorToken::Foreground), Ok([250, 250, 250, 255]));
    assert_eq!(dark.color(ColorToken::MutedHover), Ok([63, 63, 70, 255]));
    assert_eq!(dark.color(ColorToken::MutedPressed), Ok([82, 82, 91, 255]));
    assert_eq!(
        dark.color(ColorToken::DisabledForeground),
        Ok([82, 82, 91, 255])
    );
    assert_eq!(dark.color(ColorToken::Primary), Ok([96, 165, 250, 255]));
    assert_eq!(
        dark.color(ColorToken::PrimaryHover),
        Ok([59, 130, 246, 255])
    );
    assert_eq!(
        dark.color(ColorToken::PrimaryPressed),
        Ok([37, 99, 235, 255])
    );
    assert_eq!(
        dark.color(ColorToken::DestructiveHover),
        Ok([239, 68, 68, 255])
    );
    assert_ne!(
        light.color(ColorToken::Background),
        dark.color(ColorToken::Background)
    );
    assert_eq!(
        light.spacing(SpacingToken::Step4),
        dark.spacing(SpacingToken::Step4),
        "non-color tokens are shared by the built-in appearances"
    );
}

#[test]
fn high_contrast_maps_host_colors_to_roles() {
    let theme = Theme::high_contrast(HC);
    let color = |token| theme.color(token).expect("high contrast color");
    assert_eq!(color(ColorToken::Background), HC.window);
    assert_eq!(color(ColorToken::Surface), HC.window);
    assert_eq!(color(ColorToken::Input), HC.window);
    assert_eq!(color(ColorToken::Foreground), HC.window_text);
    assert_eq!(color(ColorToken::Muted), HC.button_face);
    assert_eq!(color(ColorToken::MutedHover), HC.button_highlight);
    assert_eq!(color(ColorToken::MutedPressed), HC.button_shadow);
    assert_eq!(color(ColorToken::MutedForeground), HC.gray_text);
    assert_eq!(color(ColorToken::DisabledForeground), HC.gray_text);
    assert_eq!(color(ColorToken::Border), HC.window_frame);
    assert_eq!(color(ColorToken::Primary), HC.highlight);
    assert_eq!(color(ColorToken::PrimaryHover), HC.highlight);
    assert_eq!(color(ColorToken::PrimaryPressed), HC.highlight);
    assert_eq!(color(ColorToken::PrimaryForeground), HC.highlight_text);
    assert_eq!(color(ColorToken::Destructive), HC.highlight);
    assert_eq!(color(ColorToken::DestructiveHover), HC.highlight);
    assert_eq!(color(ColorToken::DestructiveForeground), HC.highlight_text);
    assert_eq!(color(ColorToken::Ring), HC.highlight);
    assert_eq!(color(ColorToken::RingBorder), HC.highlight);
    assert_eq!(color(ColorToken::Overlay), [4, 5, 6, 80]);
    assert_eq!(color(ColorToken::Shadow), HC.window_frame);
    assert_eq!(color(ColorToken::Success), HC.highlight);
    assert_eq!(color(ColorToken::Warning), HC.highlight);
    assert_eq!(color(ColorToken::Info), HC.highlight);
    assert_eq!(
        theme.spacing(SpacingToken::Step8),
        Theme::light().spacing(SpacingToken::Step8)
    );
}

#[test]
fn missing_tokens_are_explicit_errors() {
    let theme = Theme::empty();
    let token = TokenId::Color(ColorToken::Primary);
    let error = theme.get(token).expect_err("empty theme");
    assert_eq!(error.token(), token);
    assert_eq!(
        error.to_string(),
        "theme has no value for token `color.primary`"
    );
    assert!(theme.color(ColorToken::Primary).is_err());
    assert!(theme.spacing(SpacingToken::Step4).is_err());
}

#[test]
fn set_rejects_a_value_of_the_wrong_kind() {
    let mut theme = Theme::light();
    let token = TokenId::Color(ColorToken::Primary);
    let error = theme
        .set(token, TokenValue::Spacing(4))
        .expect_err("spacing is not a color");
    assert_eq!(error.token(), token);
    assert_eq!(error.expected(), TokenKind::Color);
    assert_eq!(error.found(), TokenKind::Spacing);
    assert_eq!(
        error.to_string(),
        "token `color.primary` expects a color value, found spacing"
    );
    assert_eq!(
        theme.color(ColorToken::Primary),
        Ok([37, 99, 235, 255]),
        "a rejected write leaves the theme unchanged"
    );
}

#[test]
fn app_overrides_keep_the_mode_and_other_tokens() {
    let mut theme = Theme::light();
    theme
        .set(
            TokenId::Color(ColorToken::Primary),
            TokenValue::Color([10, 20, 30, 255]),
        )
        .expect("color value for a color token");
    assert_eq!(theme.mode(), ThemeMode::Light);
    assert_eq!(theme.color(ColorToken::Primary), Ok([10, 20, 30, 255]));
    assert_eq!(theme.color(ColorToken::Foreground), Ok([24, 24, 27, 255]));
}

#[test]
fn custom_themes_fill_tokens_one_at_a_time() {
    let mut theme = Theme::empty();
    assert!(theme.get(TokenId::Color(ColorToken::Primary)).is_err());
    theme
        .set(
            TokenId::Color(ColorToken::Primary),
            TokenValue::Color([1, 2, 3, 255]),
        )
        .expect("color value for a color token");
    assert_eq!(
        theme.get(TokenId::Color(ColorToken::Primary)),
        Ok(TokenValue::Color([1, 2, 3, 255]))
    );
    assert!(
        theme.get(TokenId::Color(ColorToken::Foreground)).is_err(),
        "unfilled tokens stay missing"
    );
}

#[test]
fn typed_accessors_return_the_theme_values() {
    let theme = Theme::light();
    assert_eq!(theme.spacing(SpacingToken::Step4), Ok(16));
    assert_eq!(theme.radius(RadiusToken::Full), Ok(RadiusValue::Full));
    assert_eq!(
        theme.radius(RadiusToken::Medium),
        Ok(RadiusValue::Points(6))
    );
    assert_eq!(theme.font_size(FontSizeToken::Base), Ok(14));
    assert_eq!(theme.font_weight(FontWeightToken::Semibold), Ok(600));
    assert_eq!(
        theme
            .line_height(LineHeightToken::Normal)
            .map(LineHeight::fixed),
        Ok(96)
    );
    assert_eq!(theme.border_width(BorderWidthToken::Thin), Ok(1));
    assert_eq!(
        theme.shadow(ShadowToken::Medium),
        Ok(ShadowValue::new(0, 2, 4, 0, ColorToken::Shadow))
    );
    assert_eq!(theme.motion_duration(MotionDurationToken::Fast), Ok(100));
    assert_eq!(
        theme.motion_easing(MotionEasingToken::Standard),
        Ok(CubicBezier::new(400, 0, 200, 1000))
    );
    assert_eq!(theme.z_layer(ZLayerToken::Modal), Ok(40));
    assert_eq!(theme.opacity(OpacityToken::Half), Ok(50));
    assert_eq!(
        theme.transform(TransformToken::TranslateY2),
        Ok(PaintTransform::translate(0.0, 8.0))
    );

    let custom = Theme::high_contrast(HC);
    assert_eq!(
        custom.color(ColorToken::Destructive),
        Ok(HC.highlight),
        "the accessor reads the mode-specific theme"
    );
}
