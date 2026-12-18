//! `Tree` 的静态 class 表。
//!
//! 颜色、间距、圆角与动效时长全部来自主题 token；状态变体只设置绘制属性，
//! 因此 `selected`、`focus-visible` 与 `disabled` 不改变布局、命中或 UIA
//! 几何。行高与缩进是显式布局值：行槽高度来自 [`TreeOptions`]，缩进由
//! 前序挂载的顺序（逻辑首个子元素）表达，在 RTL 中随 flex 行方向自动
//! 出现在行首。
//!
//! [`TreeOptions`]: super::TreeOptions

use std::sync::LazyLock;

use zenui_style::{StyleDeclaration, parse_class_literal};

const PANEL: &str = "flex flex-col overflow-y-auto p-1 bg-surface rounded-md border border-default";

const ROW: &str = "flex flex-row items-center gap-2 px-2 shrink-0 overflow-hidden rounded-sm text-sm text-default cursor-pointer hover:bg-control focus-visible:ring outline-offset-2 selected:bg-accent selected:text-inverse disabled:opacity-50 disabled:text-disabled transition-fast";

const ICON: &str = "w-4 h-4 text-muted";

const CHEVRON: &str = "w-4 h-4 text-muted mirror-rtl";

const CHECKBOX: &str = "w-4 h-4 flex flex-row items-center justify-center rounded-sm border border-default bg-surface checked:bg-accent checked:border-accent indeterminate:bg-accent indeterminate:border-accent disabled:opacity-50";

const CHECKBOX_MARK: &str = "w-3 h-3 text-inverse";

const STATUS: &str =
    "flex flex-row items-center gap-2 px-2 shrink-0 overflow-hidden text-sm text-muted";

/// 树容器：有界视口的纵向滚动容器与辅助功能 Tree 根。
pub(crate) fn panel_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(PANEL));
    STYLES.as_slice()
}

/// 单个树行：选中、悬浮、焦点与禁用都由 token 化状态变体表达。
pub(crate) fn row_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(ROW));
    STYLES.as_slice()
}

/// 展开箭头与节点图标共用的装饰叶样式。
pub(crate) fn icon_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(ICON));
    STYLES.as_slice()
}

/// 展开箭头：方向性图标在 RTL 中随行内方向镜像。
pub(crate) fn chevron_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(CHEVRON));
    STYLES.as_slice()
}

/// 可勾选行的复选框：选中与部分选中都从 accent token 取色。
pub(crate) fn checkbox_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(CHECKBOX));
    STYLES.as_slice()
}

/// 复选框内的对勾/减号：前景色由 inverse token 提供。
pub(crate) fn checkbox_mark_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(CHECKBOX_MARK));
    STYLES.as_slice()
}

/// 延迟节点的加载/错误状态行：只读文本，不进入焦点或选择。
pub(crate) fn status_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(STATUS));
    STYLES.as_slice()
}

fn parse(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal Tree class literal {classes:?}: {errors:?}")
    })
}

#[cfg(test)]
mod tests {
    use zenui_style::token::ColorToken;
    use zenui_style::{Condition, Property, StyleOrigin, StyleValue};

    use super::{icon_styles, panel_styles, row_styles};

    #[test]
    fn rows_paint_selection_focus_and_disabled_from_tokens() {
        let styles = row_styles();
        assert!(
            styles.iter().any(|declaration| {
                declaration.condition() == Condition::SELECTED
                    && declaration.property() == Property::Background
                    && matches!(
                        declaration.value(),
                        StyleValue::Token(zenui_style::token::TokenId::Color(ColorToken::Primary))
                    )
            }),
            "the selected row paints from the accent token"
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
            "disabled rows lower opacity instead of removing layout"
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
            if let StyleValue::Color(color) = declaration.value() {
                assert!(
                    matches!(color, zenui_style::Color::Token(_)),
                    "component colors come from theme tokens"
                );
            }
        }
    }

    #[test]
    fn the_panel_owns_scrolling_and_the_icon_stays_decorative() {
        let panel = panel_styles();
        assert!(
            panel
                .iter()
                .any(|declaration| declaration.property() == Property::OverflowY),
            "the tree is its own vertical scroll viewport"
        );
        for declaration in icon_styles() {
            assert!(
                declaration.property().is_paint()
                    || declaration.property() == Property::Width
                    || declaration.property() == Property::Height,
                "icons only carry paint and fixed size"
            );
        }
    }
}
