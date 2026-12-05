//! `Toolbar` 的静态 class 表。
//!
//! 容器与分组只声明布局和表面色；成员视觉沿用动作组件自己的 token 化
//! 样式表，不在工具栏里复制变体。字面量在首次使用时经
//! `parse_class_literal` 校验一次，坏 token 是内部错误。

use std::sync::LazyLock;

use zenui_style::{StyleDeclaration, parse_class_literal};

const ROOT: &str = "flex flex-row flex-wrap items-center gap-1 p-1 bg-control rounded-md";

const GROUP: &str = "flex flex-row items-center gap-1";

const SEPARATOR: &str = "border-l border-default h-6";

/// 工具栏根：横向排列，空间不足时换行而不是裁掉成员。
pub(crate) fn root_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(ROOT));
    STYLES.as_slice()
}

/// 一个动作分组：成员之间保持同一间距。
pub(crate) fn group_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(GROUP));
    STYLES.as_slice()
}

/// 分组之间的竖直分隔线；几何由边框与高度声明表达。
pub(crate) fn separator_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(SEPARATOR));
    STYLES.as_slice()
}

fn parse(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal Toolbar class literal {classes:?}: {errors:?}")
    })
}

#[cfg(test)]
mod tests {
    use zenui_style::{Condition, Property};

    use super::{group_styles, root_styles, separator_styles};

    #[test]
    fn the_toolbar_wraps_instead_of_clipping_members() {
        assert!(
            root_styles()
                .iter()
                .any(|declaration| declaration.property() == Property::FlexWrap),
            "a narrow toolbar wraps; there is no overflow menu yet"
        );
    }

    #[test]
    fn container_styles_are_theme_tokens_without_state_variants() {
        for styles in [root_styles(), group_styles(), separator_styles()] {
            assert!(!styles.is_empty());
            for declaration in styles {
                assert_eq!(
                    declaration.condition(),
                    Condition::BASE,
                    "container styles do not depend on interaction state"
                );
                if let zenui_style::StyleValue::Color(color) = declaration.value() {
                    assert!(
                        matches!(color, zenui_style::Color::Token(_)),
                        "toolbar colors come from theme tokens"
                    );
                }
            }
        }
    }
}
