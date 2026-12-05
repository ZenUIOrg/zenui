//! `Tabs` 的静态 class 表。
//!
//! 所有颜色、间距、圆角与动效时长都来自主题 token；状态变体只设置绘制
//! 属性，因此 `selected`、`focus-visible` 与 `disabled` 不改变布局、命中或
//! UIA 几何。字面量在首次使用时经 `parse_class_literal` 校验一次，坏 token
//! 是内部错误，不会等到某个用户挂载时才变成场景失败。

use std::sync::LazyLock;

use zenui_style::{StyleDeclaration, parse_class_literal};

const ROOT: &str = "flex flex-col gap-2";

const TABLIST: &str = "flex flex-row flex-wrap gap-1 border-b border-default";

const TAB: &str = "px-3 py-2 text-sm whitespace-nowrap rounded-sm bg-surface text-muted border-0 cursor-pointer hover:bg-control focus-visible:ring outline-offset-2 selected:bg-control selected:text-default disabled:opacity-50 disabled:text-disabled transition-fast";

const PANEL: &str = "p-3 bg-surface rounded-sm transition-fast";

/// 组件根：标签页与其面板纵向排列。
pub(crate) fn root_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(ROOT));
    STYLES.as_slice()
}

/// 标签条：横向排列，并带一条主题色分隔线。
pub(crate) fn tablist_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(TABLIST));
    STYLES.as_slice()
}

/// 单个标签：选中、悬浮、焦点与禁用都由 token 化状态变体表达。
pub(crate) fn tab_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(TAB));
    STYLES.as_slice()
}

/// 标签面板。
pub(crate) fn panel_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(PANEL));
    STYLES.as_slice()
}

fn parse(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal Tabs class literal {classes:?}: {errors:?}")
    })
}

#[cfg(test)]
mod tests {
    use zenui_style::token::ColorToken;
    use zenui_style::{Condition, Property, StyleOrigin, StyleValue};

    use super::{panel_styles, tab_styles, tablist_styles};

    fn has_state_paint(styles: &[zenui_style::StyleDeclaration], condition: Condition) -> bool {
        styles.iter().any(|declaration| {
            declaration.condition() == condition
                && declaration.property() == Property::Background
                && matches!(
                    declaration.value(),
                    StyleValue::Token(zenui_style::token::TokenId::Color(
                        ColorToken::Muted | ColorToken::MutedHover
                    ))
                )
        })
    }

    #[test]
    fn tab_paints_selected_focus_and_disabled_from_tokens() {
        let styles = tab_styles();
        assert!(
            has_state_paint(styles, Condition::SELECTED),
            "the selected tab paints its background from the control token"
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
            "disabled tabs lower opacity instead of removing layout"
        );
        assert!(
            styles.iter().any(|declaration| {
                declaration.property() == Property::Transition
                    && declaration.origin() == StyleOrigin::Class
            }),
            "state changes animate through the motion tokens"
        );
        for declaration in styles {
            if declaration.condition().is_state_variant() {
                assert!(
                    declaration.property().is_paint(),
                    "state variants only set paint properties"
                );
            }
        }
        // 角色/状态不是样式；这里只校验样式表没有字面颜色。
        for declaration in styles {
            if let StyleValue::Color(color) = declaration.value() {
                assert!(
                    matches!(color, zenui_style::Color::Token(_)),
                    "component colors come from theme tokens"
                );
            }
        }
    }

    #[test]
    fn tablist_and_panel_carry_only_base_declarations() {
        for styles in [tablist_styles(), panel_styles()] {
            assert!(!styles.is_empty());
            for declaration in styles {
                assert_eq!(
                    declaration.condition(),
                    Condition::BASE,
                    "container styles do not depend on interaction state"
                );
            }
        }
    }

    #[test]
    fn the_tablist_wraps_instead_of_clipping_overflow() {
        assert!(
            tablist_styles()
                .iter()
                .any(|declaration| declaration.property() == Property::FlexWrap),
            "a narrow tablist wraps so no tab disappears without an overflow menu"
        );
    }
}
