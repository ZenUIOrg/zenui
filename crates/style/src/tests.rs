use crate::token::ColorToken;
use crate::{AspectRatio, Color, Direction, Length, LengthUnit, Opacity, em, px};

#[test]
fn dynamic_lengths_are_fixed_point_and_resolve_against_the_font_size() {
    assert_eq!(px(12.5).unit(), LengthUnit::Points);
    assert_eq!(px(12.5).resolve(14.0), 12.5);
    assert_eq!(em(2.0).unit(), LengthUnit::Em);
    assert_eq!(em(2.0).resolve(14.0), 28.0);
    assert_eq!(Length::percent(50.0).unit(), LengthUnit::Percent);
    assert_eq!(Length::percent(50.0).percent_value(), Some(50.0));
    assert_eq!(Length::percent(150.0).percent_value(), Some(100.0));
    assert_eq!(Length::percent(f32::NAN).percent_value(), Some(0.0));
    assert_eq!(px(16.0).to_css_value(), "16px");
    assert_eq!(em(1.5).to_css_value(), "1.5em");
    assert_eq!(Length::percent(50.0).to_css_value(), "50%");
}

#[test]
fn color_and_opacity_serialize_to_standard_css_values() {
    assert_eq!(
        Color::Token(ColorToken::Primary).to_css_value(),
        "var(--color-primary)"
    );
    assert_eq!(
        Color::TokenAlpha(ColorToken::Primary, 50).to_css_value(),
        "color-mix(in srgb, var(--color-primary) 50%, transparent)"
    );
    assert_eq!(Color::Literal([16, 32, 48, 255]).to_css_value(), "#102030");
    assert_eq!(
        Color::Literal([16, 32, 48, 128]).to_css_value(),
        "#10203080"
    );
    assert_eq!(Opacity::percent(50).value(), 50);
    assert_eq!(Opacity::percent(150).value(), 100);
    assert_eq!(Opacity::percent(75).to_css_value(), "0.75");
}

#[test]
fn aspect_ratios_and_direction_helpers() {
    let ratio = AspectRatio::new(16, 9);
    assert_eq!(ratio.numerator(), 16);
    assert_eq!(ratio.denominator(), 9);
    assert!((ratio.ratio() - 16.0 / 9.0).abs() < 1e-6);

    assert!(Direction::Ltr.is_ltr());
    assert!(Direction::Ltr.inline_start_is_left());
    assert!(Direction::Rtl.is_rtl());
    assert!(!Direction::Rtl.inline_start_is_left());
}
