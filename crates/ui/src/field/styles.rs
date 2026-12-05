//! 字段组合的静态 class 表。
//!
//! 颜色、间距、圆角、字号与焦点环全部来自主题 token；错误文本与无效边框
//! 用 inline 颜色 token 表达，不写具体 RGBA 字节。class 字面量在首次使用
//! 时解析一次，坏 token 是内部错误，不会等到用户挂载时才变成场景失败。

use std::sync::LazyLock;

use zenui_style::{StyleDeclaration, parse_class_literal};

const ROOT: &str = "flex flex-col gap-1";

const LABEL: &str = "text-sm text-default font-medium disabled:opacity-50";

const DESCRIPTION: &str = "text-sm text-muted";

const ERROR: &str = "text-sm";

/// 文本输入控件的 class 字面量；组合框在它之上追加自己的内边距。
pub(crate) const CONTROL_CLASSES: &str =
    "w-full px-3 py-2 rounded-sm text-sm focus-visible:ring outline-offset-2 disabled:opacity-50";

/// 字段根：标签、描述、控件与错误纵向排列。
pub(crate) fn root_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(ROOT));
    STYLES.as_slice()
}

/// 可见标签文本。
pub(crate) fn label_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(LABEL));
    STYLES.as_slice()
}

/// 描述文本。
pub(crate) fn description_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(DESCRIPTION));
    STYLES.as_slice()
}

/// 错误文本；颜色经 inline token 表达。
pub(crate) fn error_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(ERROR));
    STYLES.as_slice()
}

/// 输入控件：占满字段宽度，保留焦点环与禁用外观。
pub(crate) fn control_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(CONTROL_CLASSES));
    STYLES.as_slice()
}

fn parse(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal field class literal {classes:?}: {errors:?}")
    })
}

#[cfg(test)]
mod tests {
    use zenui_style::{Condition, Property, StyleValue};

    use super::{control_styles, label_styles, root_styles};

    #[test]
    fn control_state_variants_only_set_paint() {
        for declaration in control_styles() {
            if declaration.condition().is_state_variant() {
                assert!(
                    declaration.property().is_paint(),
                    "state variants must not change layout or hit geometry"
                );
            }
            assert!(
                !matches!(declaration.value(), StyleValue::Color(_)),
                "component colors come from theme tokens"
            );
        }
        assert!(
            control_styles().iter().any(|declaration| {
                declaration.condition() == Condition::FOCUS_VISIBLE
                    && declaration.property() == Property::OutlineWidth
            }),
            "keyboard focus keeps the ring"
        );
    }

    #[test]
    fn label_and_root_use_theme_tokens() {
        assert!(!root_styles().is_empty());
        for declaration in label_styles() {
            if declaration.condition().is_state_variant() {
                assert!(
                    declaration.property().is_paint(),
                    "the disabled label only lowers opacity"
                );
                assert_eq!(declaration.condition(), Condition::DISABLED);
            }
        }
    }
}
