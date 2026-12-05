//! `Pagination` 的静态 class 表。
//!
//! 控件与页码都使用 token 化表面色和状态变体；当前页只通过 `selected`
//! 绘制属性表达，不改变布局、命中或 UIA 几何。

use std::sync::LazyLock;

use zenui_style::{StyleDeclaration, parse_class_literal};

const ROOT: &str = "flex flex-row flex-wrap items-center gap-1";

const CONTROL: &str = "p-1 min-w-6 min-h-6 rounded-sm bg-surface text-default border-0 cursor-pointer hover:bg-control focus-visible:ring outline-offset-2 disabled:opacity-50 disabled:text-disabled";

const PAGE: &str = "px-2 py-1 min-w-6 text-sm rounded-sm bg-surface text-muted border-0 cursor-pointer hover:bg-control focus-visible:ring outline-offset-2 selected:bg-accent selected:text-inverse disabled:opacity-50 disabled:text-disabled";

const SUMMARY: &str = "text-xs text-muted";

const GAP: &str = "px-2 py-1 text-sm text-muted";

/// 分页根：控件与页码横向排列，窄宽度下换行。
pub(crate) fn root_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(ROOT));
    STYLES.as_slice()
}

/// 首页/上一页/下一页/末页控件。
pub(crate) fn control_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(CONTROL));
    STYLES.as_slice()
}

/// 页码按钮。
pub(crate) fn page_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(PAGE));
    STYLES.as_slice()
}

/// 紧凑模式的页码摘要。
pub(crate) fn summary_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(SUMMARY));
    STYLES.as_slice()
}

/// 省略号：可见但不可聚焦、不可激活。
pub(crate) fn gap_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(GAP));
    STYLES.as_slice()
}

fn parse(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal Pagination class literal {classes:?}: {errors:?}")
    })
}

#[cfg(test)]
mod tests {
    use zenui_style::{Condition, Property, StyleValue};

    use super::{control_styles, gap_styles, page_styles, root_styles, summary_styles};

    #[test]
    fn the_current_page_paints_from_the_accent_token() {
        assert!(
            page_styles().iter().any(|declaration| {
                declaration.condition() == Condition::SELECTED
                    && declaration.property() == Property::Background
                    && matches!(
                        declaration.value(),
                        StyleValue::Token(zenui_style::token::TokenId::Color(
                            zenui_style::token::ColorToken::Primary
                        ))
                    )
            }),
            "the current page uses the accent token"
        );
    }

    #[test]
    fn every_style_uses_theme_colors_and_base_conditions_where_needed() {
        for styles in [
            root_styles(),
            control_styles(),
            page_styles(),
            summary_styles(),
            gap_styles(),
        ] {
            assert!(!styles.is_empty());
            for declaration in styles {
                if let StyleValue::Color(color) = declaration.value() {
                    assert!(
                        matches!(color, zenui_style::Color::Token(_)),
                        "pagination colors come from theme tokens"
                    );
                }
                if declaration.condition() == Condition::SELECTED {
                    assert!(
                        declaration.property().is_paint(),
                        "selection only sets paint properties"
                    );
                }
            }
        }
    }

    #[test]
    fn disabled_controls_lower_opacity_instead_of_collapsing() {
        assert!(
            control_styles().iter().any(|declaration| {
                declaration.condition() == Condition::DISABLED
                    && declaration.property() == Property::Opacity
            }),
            "bound controls stay in layout when disabled"
        );
    }
}
