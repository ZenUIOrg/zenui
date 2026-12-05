//! `Accordion` 与 `Collapsible` 的静态 class 表。
//!
//! 展开态只通过绘制属性表达：标题在 `open:` 下切换控件底色，图标名称随
//! 状态换成上下箭头；面板本体没有布局动画。颜色、间距与动效时长全部来自
//! 主题 token，状态变体因此不会改变布局、命中或 UIA 几何。

use std::sync::LazyLock;

use zenui_style::{StyleDeclaration, parse_class_literal};

const ROOT: &str = "flex flex-col gap-1";

const HEADER: &str = "flex flex-row items-center gap-2 w-full px-3 py-2 text-sm bg-surface text-default rounded-sm border-0 cursor-pointer hover:bg-control focus-visible:ring outline-offset-2 open:bg-control disabled:opacity-50 disabled:text-disabled transition-fast";

const ICON: &str = "w-4 h-4 text-muted";

const PANEL: &str = "p-3 bg-surface rounded-sm transition-fast";

/// 组件根：标题与面板纵向排列。
pub(crate) fn root_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(ROOT));
    STYLES.as_slice()
}

/// 展开标题：按按钮语义呈现，展开态来自 `open:` 状态变体。
pub(crate) fn header_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(HEADER));
    STYLES.as_slice()
}

/// 展开指示图标：装饰叶，不进入辅助功能树。
pub(crate) fn icon_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(ICON));
    STYLES.as_slice()
}

/// 展开面板。
pub(crate) fn panel_styles() -> &'static [StyleDeclaration] {
    static STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parse(PANEL));
    STYLES.as_slice()
}

fn parse(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal disclosure class literal {classes:?}: {errors:?}")
    })
}

#[cfg(test)]
mod tests {
    use zenui_style::token::ColorToken;
    use zenui_style::{Condition, Property, StyleValue};

    use super::header_styles;

    #[test]
    fn the_header_expresses_open_state_with_paint_only() {
        let styles = header_styles();
        assert!(
            styles.iter().any(|declaration| {
                declaration.condition() == Condition::OPEN
                    && declaration.property() == Property::Background
                    && matches!(
                        declaration.value(),
                        StyleValue::Token(zenui_style::token::TokenId::Color(
                            ColorToken::Muted | ColorToken::MutedHover
                        ))
                    )
            }),
            "the expanded header paints from a control token"
        );
        assert!(
            styles.iter().any(|declaration| {
                declaration.property() == Property::Transition
                    && declaration.condition() == Condition::BASE
            }),
            "state paint goes through the motion duration tokens"
        );
        for declaration in styles {
            if declaration.condition().is_state_variant() {
                assert!(
                    declaration.property().is_paint(),
                    "state variants only set paint properties"
                );
            }
        }
    }
}
