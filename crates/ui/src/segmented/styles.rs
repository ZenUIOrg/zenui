//! `SegmentedControl` 的静态 class 表。
//!
//! 容器、分段与状态变体全部引用主题 token；状态变体只设置绘制属性，
//! `selected`、`focus-visible` 与 `disabled` 不改变布局、命中或 UIA 几何。

use std::sync::LazyLock;

use zenui_style::{StyleDeclaration, parse_class_literal};

const ROOT: &str = "flex flex-row flex-wrap gap-1 p-1 bg-control rounded-md";

const SEGMENT: &str = "flex flex-row items-center gap-1 px-3 py-1 text-sm whitespace-nowrap rounded-sm bg-surface text-muted border-0 cursor-pointer hover:bg-control focus-visible:ring outline-offset-2 selected:bg-accent selected:text-inverse disabled:opacity-50 disabled:text-disabled transition-fast";

/// 分段组根：横向排列，窄宽度下换行。
pub(crate) fn root_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(ROOT));
    STYLES.as_slice()
}

/// 单个分段：选中、悬浮、焦点与禁用都由 token 化状态变体表达。
pub(crate) fn segment_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(SEGMENT));
    STYLES.as_slice()
}

fn parse(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal SegmentedControl class literal {classes:?}: {errors:?}")
    })
}

#[cfg(test)]
mod tests {
    use zenui_style::token::ColorToken;
    use zenui_style::{Condition, Property, StyleValue};

    use super::{root_styles, segment_styles};

    #[test]
    fn selected_segments_paint_from_theme_tokens() {
        let styles = segment_styles();
        assert!(
            styles.iter().any(|declaration| {
                declaration.condition() == Condition::SELECTED
                    && declaration.property() == Property::Background
                    && matches!(
                        declaration.value(),
                        StyleValue::Token(zenui_style::token::TokenId::Color(ColorToken::Primary))
                    )
            }),
            "the selected segment uses the accent token"
        );
        assert!(
            styles.iter().any(|declaration| {
                declaration.condition() == Condition::FOCUS_VISIBLE
                    && declaration.property() == Property::OutlineWidth
            }),
            "keyboard focus keeps the ring"
        );
        assert!(
            styles.iter().any(|declaration| {
                declaration.condition() == Condition::DISABLED
                    && declaration.property() == Property::Opacity
            }),
            "disabled segments lower opacity without changing layout"
        );
        for declaration in styles {
            if declaration.condition().is_state_variant() {
                assert!(
                    declaration.property().is_paint(),
                    "state variants only set paint properties"
                );
            }
            if let StyleValue::Color(color) = declaration.value() {
                assert!(
                    matches!(color, zenui_style::Color::Token(_)),
                    "component colors come from theme tokens"
                );
            }
        }
    }

    #[test]
    fn the_root_wraps_instead_of_clipping_segments() {
        assert!(
            root_styles()
                .iter()
                .any(|declaration| declaration.property() == Property::FlexWrap),
            "a narrow group wraps; there is no overflow menu"
        );
    }
}
