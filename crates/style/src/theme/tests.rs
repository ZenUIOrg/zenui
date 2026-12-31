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
        Ok([255, 255, 255, 255])
    );
    assert_eq!(light.color(ColorToken::Surface), Ok([248, 248, 248, 255]));
    assert_eq!(light.color(ColorToken::Foreground), Ok([10, 10, 10, 255]));
    assert_eq!(
        light.color(ColorToken::MutedHover),
        Ok([235, 235, 235, 255])
    );
    assert_eq!(
        light.color(ColorToken::DisabledForeground),
        Ok([185, 185, 185, 255])
    );
    assert_eq!(light.color(ColorToken::Primary), Ok([23, 23, 23, 255]));
    assert_eq!(light.color(ColorToken::PrimaryHover), Ok([69, 69, 69, 255]));
    assert_eq!(
        light.color(ColorToken::PrimaryPressed),
        Ok([93, 93, 93, 255])
    );
    assert_eq!(
        light.color(ColorToken::DestructiveHover),
        Ok([233, 51, 69, 255])
    );
    assert_eq!(light.color(ColorToken::Chart2), Ok([50, 128, 255, 255]));

    let dark = Theme::dark();
    assert_eq!(dark.color(ColorToken::Background), Ok([10, 10, 10, 255]));
    assert_eq!(dark.color(ColorToken::Surface), Ok([22, 22, 22, 255]));
    assert_eq!(dark.color(ColorToken::Foreground), Ok([250, 250, 250, 255]));
    assert_eq!(dark.color(ColorToken::MutedHover), Ok([38, 38, 38, 255]));
    assert_eq!(dark.color(ColorToken::MutedPressed), Ok([77, 77, 77, 255]));
    assert_eq!(
        dark.color(ColorToken::DisabledForeground),
        Ok([86, 86, 86, 255])
    );
    assert_eq!(dark.color(ColorToken::Primary), Ok([229, 229, 229, 255]));
    assert_eq!(
        dark.color(ColorToken::PrimaryHover),
        Ok([185, 185, 185, 255])
    );
    assert_eq!(
        dark.color(ColorToken::PrimaryPressed),
        Ok([163, 163, 163, 255])
    );
    assert_eq!(
        dark.color(ColorToken::DestructiveHover),
        Ok([206, 83, 85, 255])
    );
    assert_eq!(dark.color(ColorToken::Border), Ok([255, 255, 255, 26]));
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
    assert_eq!(color(ColorToken::MutedHover), HC.button_face);
    assert_eq!(color(ColorToken::MutedPressed), HC.button_face);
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
    assert_eq!(color(ColorToken::Card), HC.window);
    assert_eq!(color(ColorToken::CardForeground), HC.window_text);
    assert_eq!(color(ColorToken::Popover), HC.window);
    assert_eq!(color(ColorToken::Secondary), HC.button_face);
    assert_eq!(color(ColorToken::SecondaryForeground), HC.window_text);
    assert_eq!(color(ColorToken::Accent), HC.highlight);
    assert_eq!(color(ColorToken::AccentForeground), HC.highlight_text);
    assert_eq!(color(ColorToken::Chart3), HC.highlight);
    assert_eq!(color(ColorToken::Sidebar), HC.window);
    assert_eq!(color(ColorToken::SidebarPrimary), HC.highlight);
    assert_eq!(
        color(ColorToken::SidebarPrimaryForeground),
        HC.highlight_text
    );
    assert_eq!(color(ColorToken::SidebarAccent), HC.button_face);
    assert_eq!(color(ColorToken::SidebarBorder), HC.window_frame);
    assert_eq!(color(ColorToken::SidebarRing), HC.highlight);
    assert_eq!(color(ColorToken::SurfaceForeground), HC.window_text);
    assert_eq!(color(ColorToken::Code), HC.window);
    assert_eq!(color(ColorToken::CodeHighlight), HC.button_face);
    assert_eq!(color(ColorToken::CodeNumber), HC.gray_text);
    assert_eq!(color(ColorToken::Selection), HC.highlight);
    assert_eq!(color(ColorToken::SelectionForeground), HC.highlight_text);
    assert_eq!(
        theme.spacing(SpacingToken::Step8),
        Theme::light().spacing(SpacingToken::Step8)
    );
}

/// shadcn `:root` 与 `.dark` 的 oklch 源值，按变量顺序；`var(--x)` 引用
/// 取目标角色的源值。
const SHADCN_SOURCES: &[(ColorToken, Oklch, Oklch)] = &[
    (
        ColorToken::Background,
        Oklch::new(1.0, 0.0, 0.0),
        Oklch::new(0.145, 0.0, 0.0),
    ),
    (
        ColorToken::Foreground,
        Oklch::new(0.145, 0.0, 0.0),
        Oklch::new(0.985, 0.0, 0.0),
    ),
    (
        ColorToken::Card,
        Oklch::new(1.0, 0.0, 0.0),
        Oklch::new(0.205, 0.0, 0.0),
    ),
    (
        ColorToken::CardForeground,
        Oklch::new(0.145, 0.0, 0.0),
        Oklch::new(0.985, 0.0, 0.0),
    ),
    (
        ColorToken::Popover,
        Oklch::new(1.0, 0.0, 0.0),
        Oklch::new(0.205, 0.0, 0.0),
    ),
    (
        ColorToken::PopoverForeground,
        Oklch::new(0.145, 0.0, 0.0),
        Oklch::new(0.985, 0.0, 0.0),
    ),
    (
        ColorToken::Primary,
        Oklch::new(0.205, 0.0, 0.0),
        Oklch::new(0.922, 0.0, 0.0),
    ),
    (
        ColorToken::PrimaryForeground,
        Oklch::new(0.985, 0.0, 0.0),
        Oklch::new(0.205, 0.0, 0.0),
    ),
    (
        ColorToken::Secondary,
        Oklch::new(0.97, 0.0, 0.0),
        Oklch::new(0.269, 0.0, 0.0),
    ),
    (
        ColorToken::SecondaryForeground,
        Oklch::new(0.205, 0.0, 0.0),
        Oklch::new(0.985, 0.0, 0.0),
    ),
    (
        ColorToken::Muted,
        Oklch::new(0.97, 0.0, 0.0),
        Oklch::new(0.269, 0.0, 0.0),
    ),
    (
        ColorToken::MutedForeground,
        Oklch::new(0.556, 0.0, 0.0),
        Oklch::new(0.708, 0.0, 0.0),
    ),
    (
        ColorToken::Accent,
        Oklch::new(0.97, 0.0, 0.0),
        Oklch::new(0.269, 0.0, 0.0),
    ),
    (
        ColorToken::AccentForeground,
        Oklch::new(0.205, 0.0, 0.0),
        Oklch::new(0.985, 0.0, 0.0),
    ),
    (
        ColorToken::Destructive,
        Oklch::new(0.577, 0.245, 27.325),
        Oklch::new(0.704, 0.191, 22.216),
    ),
    (
        ColorToken::DestructiveForeground,
        Oklch::new(0.97, 0.01, 17.0),
        Oklch::new(0.985, 0.0, 0.0),
    ),
    (
        ColorToken::Border,
        Oklch::new(0.922, 0.0, 0.0),
        Oklch::with_alpha(1.0, 0.0, 0.0, 0.1),
    ),
    (
        ColorToken::Input,
        Oklch::new(0.922, 0.0, 0.0),
        Oklch::with_alpha(1.0, 0.0, 0.0, 0.15),
    ),
    (
        ColorToken::Ring,
        Oklch::new(0.708, 0.0, 0.0),
        Oklch::new(0.556, 0.0, 0.0),
    ),
    (
        ColorToken::Chart1,
        Oklch::new(0.809, 0.105, 251.813),
        Oklch::new(0.809, 0.105, 251.813),
    ),
    (
        ColorToken::Chart2,
        Oklch::new(0.623, 0.214, 259.815),
        Oklch::new(0.623, 0.214, 259.815),
    ),
    (
        ColorToken::Chart3,
        Oklch::new(0.546, 0.245, 262.881),
        Oklch::new(0.546, 0.245, 262.881),
    ),
    (
        ColorToken::Chart4,
        Oklch::new(0.488, 0.243, 264.376),
        Oklch::new(0.488, 0.243, 264.376),
    ),
    (
        ColorToken::Chart5,
        Oklch::new(0.424, 0.199, 265.638),
        Oklch::new(0.424, 0.199, 265.638),
    ),
    (
        ColorToken::Sidebar,
        Oklch::new(0.985, 0.0, 0.0),
        Oklch::new(0.205, 0.0, 0.0),
    ),
    (
        ColorToken::SidebarForeground,
        Oklch::new(0.145, 0.0, 0.0),
        Oklch::new(0.985, 0.0, 0.0),
    ),
    (
        ColorToken::SidebarPrimary,
        Oklch::new(0.205, 0.0, 0.0),
        Oklch::new(0.488, 0.243, 264.376),
    ),
    (
        ColorToken::SidebarPrimaryForeground,
        Oklch::new(0.985, 0.0, 0.0),
        Oklch::new(0.985, 0.0, 0.0),
    ),
    (
        ColorToken::SidebarAccent,
        Oklch::new(0.97, 0.0, 0.0),
        Oklch::new(0.269, 0.0, 0.0),
    ),
    (
        ColorToken::SidebarAccentForeground,
        Oklch::new(0.205, 0.0, 0.0),
        Oklch::new(0.985, 0.0, 0.0),
    ),
    (
        ColorToken::SidebarBorder,
        Oklch::new(0.922, 0.0, 0.0),
        Oklch::with_alpha(1.0, 0.0, 0.0, 0.1),
    ),
    (
        ColorToken::SidebarRing,
        Oklch::new(0.708, 0.0, 0.0),
        Oklch::new(0.556, 0.0, 0.0),
    ),
    (
        ColorToken::Surface,
        Oklch::new(0.98, 0.0, 0.0),
        Oklch::new(0.2, 0.0, 0.0),
    ),
    (
        ColorToken::SurfaceForeground,
        Oklch::new(0.145, 0.0, 0.0),
        Oklch::new(0.708, 0.0, 0.0),
    ),
    (
        ColorToken::Code,
        Oklch::new(0.98, 0.0, 0.0),
        Oklch::new(0.2, 0.0, 0.0),
    ),
    (
        ColorToken::CodeForeground,
        Oklch::new(0.145, 0.0, 0.0),
        Oklch::new(0.708, 0.0, 0.0),
    ),
    (
        ColorToken::CodeHighlight,
        Oklch::new(0.96, 0.0, 0.0),
        Oklch::new(0.27, 0.0, 0.0),
    ),
    (
        ColorToken::CodeNumber,
        Oklch::new(0.56, 0.0, 0.0),
        Oklch::new(0.72, 0.0, 0.0),
    ),
    (
        ColorToken::Selection,
        Oklch::new(0.205, 0.0, 0.0),
        Oklch::new(0.922, 0.0, 0.0),
    ),
    (
        ColorToken::SelectionForeground,
        Oklch::new(1.0, 0.0, 0.0),
        Oklch::new(0.205, 0.0, 0.0),
    ),
];

/// 一组真实比例的系统高对比度样本：黑底白字、黄色高亮。
const HC_SAMPLE: HighContrastColors = HighContrastColors {
    window: [0, 0, 0, 255],
    window_text: [255, 255, 255, 255],
    button_face: [0, 0, 0, 255],
    button_highlight: [255, 255, 255, 255],
    button_shadow: [128, 128, 128, 255],
    gray_text: [128, 128, 128, 255],
    highlight: [255, 255, 0, 255],
    highlight_text: [0, 0, 0, 255],
    window_frame: [255, 255, 255, 255],
};

/// 正文角色与它所在的表面；主题承诺这些组合达到 WCAG AA。
const TEXT_PAIRS: &[(ColorToken, ColorToken)] = &[
    (ColorToken::Foreground, ColorToken::Background),
    (ColorToken::CardForeground, ColorToken::Card),
    (ColorToken::PopoverForeground, ColorToken::Popover),
    (ColorToken::PrimaryForeground, ColorToken::Primary),
    (ColorToken::SecondaryForeground, ColorToken::Secondary),
    (ColorToken::AccentForeground, ColorToken::Accent),
    (ColorToken::SidebarForeground, ColorToken::Sidebar),
    (
        ColorToken::SidebarPrimaryForeground,
        ColorToken::SidebarPrimary,
    ),
    (
        ColorToken::SidebarAccentForeground,
        ColorToken::SidebarAccent,
    ),
    (ColorToken::SurfaceForeground, ColorToken::Surface),
    (ColorToken::CodeForeground, ColorToken::Code),
    (ColorToken::SelectionForeground, ColorToken::Selection),
    (ColorToken::MutedForeground, ColorToken::Background),
    (ColorToken::Foreground, ColorToken::MutedHover),
    (ColorToken::Foreground, ColorToken::MutedPressed),
];

/// 相对亮度（WCAG 2.x）。
fn relative_luminance(rgb: [u8; 3]) -> f64 {
    let channel = |value: u8| {
        let value = f64::from(value) / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(rgb[0]) + 0.7152 * channel(rgb[1]) + 0.0722 * channel(rgb[2])
}

/// 两个颜色之间的对比度；半透明前景先与表面合成。
fn contrast(foreground: [u8; 4], surface: [u8; 4]) -> f64 {
    let alpha = f64::from(foreground[3]) / 255.0;
    let composited = [0, 1, 2].map(|index| {
        let value =
            f64::from(foreground[index]) * alpha + f64::from(surface[index]) * (1.0 - alpha);
        value.round() as u8
    });
    let first = relative_luminance(composited);
    let second = relative_luminance([surface[0], surface[1], surface[2]]);
    let (lighter, darker) = if first > second {
        (first, second)
    } else {
        (second, first)
    };
    (lighter + 0.05) / (darker + 0.05)
}

/// 前景按百分比与背景合成；ZenUI 专有角色的派生规则用它。
fn composite(foreground: [u8; 4], background: [u8; 4], percent: u8) -> [u8; 4] {
    let mix = |index: usize| {
        let value = u32::from(foreground[index]) * u32::from(percent)
            + u32::from(background[index]) * u32::from(100 - percent)
            + 50;
        (value / 100) as u8
    };
    [mix(0), mix(1), mix(2), 255]
}

#[test]
fn shadcn_sources_convert_to_the_registered_light_and_dark_values() {
    let light = Theme::light();
    let dark = Theme::dark();
    assert_eq!(SHADCN_SOURCES.len(), 40, "shadcn 的 40 个颜色变量");
    for &(token, light_source, dark_source) in SHADCN_SOURCES {
        assert_eq!(
            light.color(token),
            Ok(light_source.to_rgba()),
            "light {}",
            token.name()
        );
        assert_eq!(
            dark.color(token),
            Ok(dark_source.to_rgba()),
            "dark {}",
            token.name()
        );
    }
}

#[test]
fn derived_roles_follow_their_documented_rules() {
    for theme in [Theme::light(), Theme::dark()] {
        let color = |token| theme.color(token).expect("built-in themes are complete");
        let background = color(ColorToken::Background);
        assert_eq!(
            color(ColorToken::PrimaryHover),
            composite(color(ColorToken::Primary), background, 80),
            "{} primary-hover",
            theme.mode()
        );
        assert_eq!(
            color(ColorToken::PrimaryPressed),
            composite(color(ColorToken::Primary), background, 70),
            "{} primary-pressed",
            theme.mode()
        );
        assert_eq!(
            color(ColorToken::DestructiveHover),
            composite(color(ColorToken::Destructive), background, 80),
            "{} destructive-hover",
            theme.mode()
        );
        assert_eq!(
            color(ColorToken::DisabledForeground),
            composite(color(ColorToken::MutedForeground), background, 50),
            "{} disabled-foreground",
            theme.mode()
        );
        assert_eq!(
            color(ColorToken::RingBorder),
            composite(color(ColorToken::Ring), background, 50),
            "{} ring-border",
            theme.mode()
        );
    }
    let light = Theme::light();
    assert_eq!(
        light.color(ColorToken::MutedHover),
        Ok(Oklch::new(0.94, 0.0, 0.0).to_rgba())
    );
    assert_eq!(
        light.color(ColorToken::MutedPressed),
        Ok(Oklch::new(0.90, 0.0, 0.0).to_rgba())
    );
    let dark = Theme::dark();
    assert_eq!(
        dark.color(ColorToken::MutedHover),
        dark.color(ColorToken::Accent),
        "深色下控件悬停表面就是 accent"
    );
    assert_eq!(
        dark.color(ColorToken::MutedPressed),
        Ok(Oklch::new(0.42, 0.0, 0.0).to_rgba())
    );
}

#[test]
fn roles_without_a_shadcn_variable_keep_their_own_values() {
    let light = Theme::light();
    let dark = Theme::dark();
    for (token, light_value, dark_value) in [
        (ColorToken::Overlay, [0, 0, 0, 128], [0, 0, 0, 128]),
        (ColorToken::Shadow, [0, 0, 0, 64], [0, 0, 0, 128]),
        (ColorToken::Success, [22, 163, 74, 255], [74, 222, 128, 255]),
        (ColorToken::Warning, [217, 119, 6, 255], [250, 204, 21, 255]),
        (ColorToken::Info, [8, 145, 178, 255], [34, 211, 238, 255]),
    ] {
        assert_eq!(
            light.color(token),
            Ok(light_value),
            "light {}",
            token.name()
        );
        assert_eq!(dark.color(token), Ok(dark_value), "dark {}", token.name());
    }
}

#[test]
fn text_roles_meet_aa_contrast_on_their_surfaces() {
    for theme in [
        Theme::light(),
        Theme::dark(),
        Theme::high_contrast(HC_SAMPLE),
    ] {
        for &(foreground, surface) in TEXT_PAIRS {
            let ratio = contrast(
                theme.color(foreground).expect("theme color"),
                theme.color(surface).expect("theme color"),
            );
            assert!(
                ratio >= 4.5,
                "{} {} on {} is {ratio:.2}",
                theme.mode(),
                foreground.name(),
                surface.name()
            );
        }
    }
}

#[test]
fn recorded_contrast_readings_stay_pinned() {
    // 这三组在 shadcn 的取值下低于 AA；皮肤不应依赖它们，读数固定在这里，
    // 改动取值时必须同步更新记录。
    for (theme, readings) in [
        (
            Theme::light(),
            [
                (ColorToken::MutedForeground, ColorToken::Muted, 4.3492),
                (
                    ColorToken::DestructiveForeground,
                    ColorToken::Destructive,
                    4.4668,
                ),
                (ColorToken::CodeNumber, ColorToken::Code, 4.4011),
            ],
        ),
        (
            Theme::dark(),
            [
                (ColorToken::MutedForeground, ColorToken::Muted, 5.8574),
                (
                    ColorToken::DestructiveForeground,
                    ColorToken::Destructive,
                    2.7511,
                ),
                (ColorToken::CodeNumber, ColorToken::Code, 7.2598),
            ],
        ),
    ] {
        for (foreground, surface, expected) in readings {
            let ratio = contrast(
                theme.color(foreground).expect("theme color"),
                theme.color(surface).expect("theme color"),
            );
            assert!(
                (ratio - expected).abs() < 0.001,
                "{} {} on {} is {ratio:.4}, recorded {expected}",
                theme.mode(),
                foreground.name(),
                surface.name()
            );
        }
    }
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
        Ok([23, 23, 23, 255]),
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
    assert_eq!(theme.color(ColorToken::Foreground), Ok([10, 10, 10, 255]));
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
        Ok(RadiusValue::Points(8))
    );
    assert_eq!(
        theme.radius(RadiusToken::FourXLarge),
        Ok(RadiusValue::Points(26))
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

#[test]
fn spacing_unit_fixed_point_serialization_and_eq_hash() {
    use std::collections::HashSet;

    use crate::token::{SpacingLengthUnit, SpacingUnit};

    assert_eq!(SpacingUnit::default(), SpacingUnit::default_rem());
    assert_eq!(SpacingUnit::default_rem().unit(), SpacingLengthUnit::Rem);
    assert_eq!(SpacingUnit::default_rem().q64(), 16);
    assert_eq!(SpacingUnit::rem_q64(16).to_css_value(), "0.25rem");
    assert_eq!(SpacingUnit::rem_q64(14).to_css_value(), "0.21875rem");
    assert_eq!(SpacingUnit::rem_q64(18).to_css_value(), "0.28125rem");
    assert_eq!(SpacingUnit::px_q64(256).to_css_value(), "4px");
    assert_eq!(SpacingUnit::px_q64(224).to_css_value(), "3.5px");
    assert_eq!(SpacingUnit::px_q64(0).to_css_value(), "0px");

    let mut set = HashSet::new();
    assert!(set.insert(SpacingUnit::rem_q64(14)));
    assert!(!set.insert(SpacingUnit::rem_q64(14)));
    assert!(set.insert(SpacingUnit::px_q64(14)));
}

#[test]
fn style_presets_are_pure_data_and_compose_orthogonally_with_modes() {
    use crate::token::SpacingUnit;

    assert_eq!(Theme::nova(), Theme::light());
    assert_eq!(
        Theme::light().with_style_preset(StylePreset::Nova),
        Theme::light()
    );
    assert_eq!(
        Theme::maia().with_style_preset(StylePreset::Nova),
        Theme::light()
    );

    let vega = Theme::vega();
    assert_eq!(vega.spacing_unit(), Some(SpacingUnit::rem_q64(18)));
    assert_eq!(vega.radius(RadiusToken::Large), Ok(RadiusValue::Points(10)));
    assert_eq!(vega.control_radius(), None);
    assert_eq!(vega.focus_ring_width(), 3);

    let maia = Theme::maia();
    assert_eq!(maia.radius(RadiusToken::Large), Ok(RadiusValue::Points(12)));
    assert_eq!(maia.spacing_unit(), Some(SpacingUnit::rem_q64(18)));
    assert_eq!(maia.control_radius(), Some(RadiusValue::Full));
    assert_eq!(maia.focus_ring_width(), 3);

    let lyra = Theme::lyra();
    assert_eq!(lyra.radius(RadiusToken::Large), Ok(RadiusValue::Points(0)));
    assert_eq!(lyra.spacing_unit(), None);
    assert_eq!(lyra.control_radius(), None);
    assert_eq!(lyra.focus_ring_width(), 1);

    let mira = Theme::mira();
    assert_eq!(mira.radius(RadiusToken::Large), Ok(RadiusValue::Points(8)));
    assert_eq!(mira.spacing_unit(), Some(SpacingUnit::rem_q64(14)));
    assert_eq!(mira.control_radius(), None);
    assert_eq!(mira.focus_ring_width(), 2);

    let dark_maia = Theme::dark().with_style_preset(StylePreset::Maia);
    assert_eq!(dark_maia.mode(), ThemeMode::Dark);
    assert_eq!(
        dark_maia.color(ColorToken::Background),
        Theme::dark().color(ColorToken::Background)
    );
    assert_eq!(dark_maia.control_radius(), Some(RadiusValue::Full));
}

#[test]
fn cascade_theme_vars_emit_derived_radius_control_focus_ring_and_open_custom_vars() {
    use crate::cascade::{CustomPropId, PropertyId};
    use crate::token::SpacingUnit;

    let lookup = |vars: &crate::cascade::ThemeVars, name: &str| -> Option<String> {
        let PropertyId::Custom(id) = PropertyId::try_from_css_name(name).expect("valid custom")
        else {
            panic!("expected custom prop");
        };
        vars.get(id).map(str::to_owned)
    };

    // Default Nova emits single-knob derived calc expressions and control/ring hooks.
    let nova_vars = Theme::nova().to_cascade_theme_vars();
    assert_eq!(lookup(&nova_vars, "--spacing").as_deref(), Some("0.25rem"));
    assert_eq!(lookup(&nova_vars, "--radius").as_deref(), Some("10px"));
    assert_eq!(
        lookup(&nova_vars, "--radius-sm").as_deref(),
        Some("calc(var(--radius) * 0.6)")
    );
    assert_eq!(
        lookup(&nova_vars, "--radius-md").as_deref(),
        Some("calc(var(--radius) * 0.8)")
    );
    assert_eq!(
        lookup(&nova_vars, "--radius-lg").as_deref(),
        Some("var(--radius)")
    );
    assert_eq!(
        lookup(&nova_vars, "--radius-xl").as_deref(),
        Some("calc(var(--radius) * 1.4)")
    );
    assert_eq!(
        lookup(&nova_vars, "--radius-control").as_deref(),
        Some("var(--radius-lg)")
    );
    assert_eq!(
        lookup(&nova_vars, "--focus-ring-width").as_deref(),
        Some("3px")
    );
    assert_eq!(
        lookup(&nova_vars, "--ring-width-focus").as_deref(),
        Some("var(--focus-ring-width)")
    );

    // Explicit per-tier override pins only that tier while siblings remain derived.
    let mut custom = Theme::light()
        .with_radius(RadiusValue::Points(0))
        .with_control_radius(RadiusValue::Full)
        .with_focus_ring_width(1)
        .with_spacing_unit(SpacingUnit::rem_q64(14));
    custom
        .set(
            TokenId::Radius(RadiusToken::Medium),
            TokenValue::Radius(RadiusValue::Points(20)),
        )
        .expect("override radius.md");
    custom
        .set_custom_var("--brand-surface", "rgb(12, 34, 56)")
        .expect("valid open var");
    assert_eq!(
        custom
            .custom_vars()
            .get("--brand-surface")
            .map(String::as_str),
        Some("rgb(12, 34, 56)")
    );

    // Invalid names and overlong values are rejected without mutating theme or global interner.
    assert!(matches!(
        custom.set_custom_var("not-custom-prop", "1px"),
        Err(InvalidThemeVarError::InvalidName(_))
    ));
    assert!(matches!(
        custom.set_custom_var("--", "1px"),
        Err(InvalidThemeVarError::InvalidName(_))
    ));
    let long_val = "x".repeat(crate::cascade::MAX_INTERNED_VALUE_BYTES + 1);
    assert!(matches!(
        custom.set_custom_var("--z-too-long-sentinel-940", long_val),
        Err(InvalidThemeVarError::TooLong { .. })
    ));
    assert!(CustomPropId::lookup_existing("--z-too-long-sentinel-940").is_none());

    let vars = custom.to_cascade_theme_vars();
    assert_eq!(lookup(&vars, "--spacing").as_deref(), Some("0.21875rem"));
    assert_eq!(lookup(&vars, "--radius").as_deref(), Some("0px"));
    assert_eq!(
        lookup(&vars, "--radius-sm").as_deref(),
        Some("calc(var(--radius) * 0.6)")
    );
    assert_eq!(lookup(&vars, "--radius-md").as_deref(), Some("20px"));
    assert_eq!(
        lookup(&vars, "--radius-control").as_deref(),
        Some("calc(infinity * 1px)")
    );
    assert_eq!(lookup(&vars, "--focus-ring-width").as_deref(), Some("1px"));
    assert_eq!(
        lookup(&vars, "--brand-surface").as_deref(),
        Some("rgb(12, 34, 56)")
    );

    assert_eq!(
        custom.remove_custom_var("--brand-surface").as_deref(),
        Some("rgb(12, 34, 56)")
    );
    assert!(custom.remove_custom_var("--brand-surface").is_none());
}

#[test]
fn theme_equality_is_canonical_across_roundtrips_presets_and_derived_radius_pins() {
    use std::sync::Arc;

    // 1. Round-tripping any non-derived token via Theme::set restores exact equality & cache hit.
    let mut roundtrip = Theme::light();
    let orig_primary = roundtrip
        .get(TokenId::Color(ColorToken::Primary))
        .expect("light primary");
    roundtrip
        .set(
            TokenId::Color(ColorToken::Primary),
            TokenValue::Color([1, 2, 3, 255]),
        )
        .expect("set custom primary");
    assert_ne!(roundtrip, Theme::light());
    roundtrip
        .set(TokenId::Color(ColorToken::Primary), orig_primary)
        .expect("restore primary");
    assert_eq!(roundtrip, Theme::light());
    assert!(Arc::ptr_eq(
        &roundtrip.to_cascade_theme_vars_cached(),
        &Theme::light().to_cascade_theme_vars_cached()
    ));

    // 2. with_radius / with_focus_ring_width idempotency and preset equivalence.
    assert_eq!(
        Theme::light().with_radius(RadiusValue::Points(10)),
        Theme::light()
    );
    assert_eq!(
        Theme::empty().with_radius(RadiusValue::Points(10)),
        Theme::empty().with_style_preset(StylePreset::Nova)
    );
    assert_eq!(Theme::light().with_focus_ring_width(3), Theme::light());
    assert_eq!(
        Theme::lyra()
            .with_radius(RadiusValue::Points(10))
            .with_focus_ring_width(3),
        Theme::light()
    );
    assert!(Arc::ptr_eq(
        &Theme::light()
            .with_radius(RadiusValue::Points(10))
            .with_focus_ring_width(3)
            .to_cascade_theme_vars_cached(),
        &Theme::light().to_cascade_theme_vars_cached()
    ));

    // 3. Pinning a derived radius tier IS semantically observable (`6px` vs `calc(var(--radius) * 0.6)`),
    //    so it must remain unequal to Theme::light() and miss the canonical light cache.
    let mut pinned = Theme::light();
    pinned
        .set(
            TokenId::Radius(RadiusToken::Small),
            TokenValue::Radius(RadiusValue::Points(6)),
        )
        .expect("pin radius.sm");
    assert_ne!(pinned, Theme::light());
    assert!(!Arc::ptr_eq(
        &pinned.to_cascade_theme_vars_cached(),
        &Theme::light().to_cascade_theme_vars_cached()
    ));
}
