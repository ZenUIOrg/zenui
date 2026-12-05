//! 组件样式表与 props 的内部契约。

use zenui_style::token::{ColorToken, TokenId};
use zenui_style::{Condition, Property, StyleValue};

use super::{BoolProp, ButtonSize, ButtonVariant, button_styles, icon_button_styles, link_styles};

const VARIANTS: [ButtonVariant; 4] = [
    ButtonVariant::Primary,
    ButtonVariant::Secondary,
    ButtonVariant::Ghost,
    ButtonVariant::Destructive,
];

const SIZES: [ButtonSize; 3] = [ButtonSize::Small, ButtonSize::Medium, ButtonSize::Large];

fn base_background(styles: &[zenui_style::StyleDeclaration]) -> Option<ColorToken> {
    styles
        .iter()
        .find(|declaration| {
            declaration.property() == Property::Background
                && declaration.condition() == Condition::BASE
        })
        .and_then(|declaration| match declaration.value() {
            StyleValue::Token(TokenId::Color(token)) => Some(token),
            _ => None,
        })
}

fn has_pressed_background(styles: &[zenui_style::StyleDeclaration]) -> bool {
    styles.iter().any(|declaration| {
        declaration.condition() == Condition::ARIA_PRESSED
            && declaration.property() == Property::Background
            && declaration.value() == StyleValue::Token(TokenId::Color(ColorToken::Primary))
    })
}

fn has_focus_ring(styles: &[zenui_style::StyleDeclaration]) -> bool {
    styles.iter().any(|declaration| {
        declaration.condition() == Condition::FOCUS_VISIBLE
            && declaration.property() == Property::OutlineWidth
    })
}

fn has_disabled_paint(styles: &[zenui_style::StyleDeclaration]) -> bool {
    styles.iter().any(|declaration| {
        declaration.condition() == Condition::DISABLED
            && declaration.property() == Property::Opacity
    })
}

#[test]
fn every_button_variant_and_size_parses_to_its_variant_token() {
    // class 字面量在首次访问时经 `parse_class_literal` 校验；坏 token 会在
    // 这里 panic，而不是等某个用户挂载时才失败。
    let expected = [
        ColorToken::Primary,
        ColorToken::Muted,
        ColorToken::Surface,
        ColorToken::Destructive,
    ];
    for variant in VARIANTS {
        for size in SIZES {
            let styles = button_styles(variant, size);
            assert!(
                !styles.is_empty(),
                "{variant:?}/{size:?} must carry declarations"
            );
            assert_eq!(
                base_background(styles),
                Some(expected[variant.index()]),
                "{variant:?} selects its tokenized background"
            );
            assert!(
                has_pressed_background(styles),
                "every button can express the pressed semantic"
            );
            assert!(
                has_focus_ring(styles),
                "every button carries the keyboard focus ring"
            );
            assert!(
                has_disabled_paint(styles),
                "every button carries the disabled paint"
            );

            let icon_styles = icon_button_styles(variant, size);
            assert_eq!(
                base_background(icon_styles),
                Some(expected[variant.index()]),
                "icon buttons share the variant vocabulary"
            );
            assert!(has_focus_ring(icon_styles));
            assert!(has_disabled_paint(icon_styles));
        }
    }
}

#[test]
fn link_styles_stay_paint_only_under_state_variants() {
    let styles = link_styles();
    assert!(
        styles.iter().any(|declaration| {
            declaration.property() == Property::TextDecoration
                && declaration.condition() == Condition::BASE
        }),
        "links are underlined by default"
    );
    assert!(has_focus_ring(styles), "links share the focus ring");
    for declaration in styles {
        if declaration.condition().is_state_variant() {
            assert!(
                declaration.property().is_paint(),
                "state variants only set paint properties"
            );
        }
    }
}

#[test]
fn bool_props_accept_static_and_read_sources() {
    assert!(!BoolProp::from(false).get());
    assert!(BoolProp::from(true).get());
    assert!(!BoolProp::from(zenui_runtime::once(false)).get());
    assert!(!BoolProp::default().get());
}
