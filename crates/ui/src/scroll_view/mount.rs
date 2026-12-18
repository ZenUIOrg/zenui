//! `ScrollView` 的挂载：逐轴溢出、滚动条宽度、视口尺寸与语义投影。
//!
//! 组件只构造一个 intrinsic `view`：滚动容器、裁剪、覆盖式滚动条、滚轮链、
//! 键盘翻页、显露与 UIA Scroll 全部由引擎按这个元素的声明派生。组件不
//! 读取或保存偏移，也不复制宿主路径。

use std::sync::LazyLock;

use zenui_runtime::{MountPlan, MountResult, Read};
use zenui_style::vocabulary::Role;
use zenui_style::{StyleDeclaration, parse_class_literal};
use zenui_view::{
    BlurEvent, Children, FocusEvent, InlineStyle, PlanNode, on_blur, on_focus, semantic_label,
    semantic_role, style_height, style_max_height, style_max_width, style_width, styled_element,
    styled_element_with_ref,
};

use super::props::{ScrollViewAxes, ScrollViewOptions, ScrollViewScrollbar};

/// 挂载一个滚动视口并把 `children` 放进容器。
pub(super) fn mount_scroll_view(
    label: String,
    options: ScrollViewOptions,
    children: Children,
) -> MountResult<MountPlan> {
    options.validate("ScrollView")?;
    let mut attrs = vec![
        semantic_role(Role::ScrollView),
        semantic_label(Read::Static(label)),
    ];
    if options.get_focusable() {
        // 运行时的可聚焦性来自 intrinsic 或 focus/blur 处理器；视口即使没有
        // 可聚焦子节点也必须能接收 PageUp/PageDown/Home/End。
        attrs.push(on_focus(|_: &mut FocusEvent| {}));
        attrs.push(on_blur(|_: &mut BlurEvent| {}));
    }
    let inline = inline_styles(&options);
    let classes = classes(options.get_axes(), options.get_scrollbar());
    // 内容包在不可收缩的内容视图里：视口高度由 max-height 夹住时，直接作为
    // flex 子节点的内容会被压缩到视口高度，内容范围随之消失，滚动失败。
    // 内容视图保持声明尺寸，裁剪与滚动仍由外层视口负责；它没有语义角色，
    // 辅助功能树会跳过它。
    let content = styled_element(
        "view",
        Vec::new(),
        content_classes(options.get_axes()),
        Vec::new(),
        vec![PlanNode::Children(children)],
    );
    let plan = match options.get_control() {
        Some(control) => {
            styled_element_with_ref("view", control, attrs, classes, inline, vec![content])
        }
        None => styled_element("view", attrs, classes, inline, vec![content]),
    };
    Ok(MountPlan::new(vec![plan]))
}

/// 内容视图的排布方向跟随可滚动轴：水平视口按行排布内容。
fn content_classes(axes: ScrollViewAxes) -> &'static [StyleDeclaration] {
    match axes {
        ScrollViewAxes::Horizontal => content_row_styles(),
        ScrollViewAxes::Vertical | ScrollViewAxes::Both => content_styles(),
    }
}

/// 视口尺寸是显式逻辑长度；`max-*` 让视口随内容收缩并在上界处裁剪。
fn inline_styles(options: &ScrollViewOptions) -> Vec<InlineStyle> {
    let mut styles = Vec::new();
    if let Some(height) = options.get_height() {
        styles.push(style_height(Read::Static(height)));
    }
    if let Some(max_height) = options.get_max_height() {
        styles.push(style_max_height(Read::Static(max_height)));
    }
    if let Some(width) = options.get_width() {
        styles.push(style_width(Read::Static(width)));
    }
    if let Some(max_width) = options.get_max_width() {
        styles.push(style_max_width(Read::Static(max_width)));
    }
    styles
}

fn classes(axes: ScrollViewAxes, scrollbar: ScrollViewScrollbar) -> &'static [StyleDeclaration] {
    match (axes, scrollbar) {
        (ScrollViewAxes::Vertical, ScrollViewScrollbar::Auto) => vertical_auto(),
        (ScrollViewAxes::Vertical, ScrollViewScrollbar::Thin) => vertical_thin(),
        (ScrollViewAxes::Vertical, ScrollViewScrollbar::Hidden) => vertical_hidden(),
        (ScrollViewAxes::Horizontal, ScrollViewScrollbar::Auto) => horizontal_auto(),
        (ScrollViewAxes::Horizontal, ScrollViewScrollbar::Thin) => horizontal_thin(),
        (ScrollViewAxes::Horizontal, ScrollViewScrollbar::Hidden) => horizontal_hidden(),
        (ScrollViewAxes::Both, ScrollViewScrollbar::Auto) => both_auto(),
        (ScrollViewAxes::Both, ScrollViewScrollbar::Thin) => both_thin(),
        (ScrollViewAxes::Both, ScrollViewScrollbar::Hidden) => both_hidden(),
    }
}

fn classes_from_literal(literal: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(literal).unwrap_or_else(|errors| {
        panic!("invalid internal ScrollView class literal {literal:?}: {errors:?}")
    })
}

macro_rules! class_styles {
    ($name:ident, $literal:literal) => {
        fn $name() -> &'static [StyleDeclaration] {
            static PARSED: LazyLock<Vec<StyleDeclaration>> =
                LazyLock::new(|| classes_from_literal($literal));
            PARSED.as_slice()
        }
    };
}

// 单轴滚动视图必须显式把另一轴声明为 hidden：只声明 `overflow-y-auto` 会让
// 仍为 visible 的水平轴按 CSS 规则计算成 auto，从而意外变成双轴滚动。
// 焦点环只在键盘模态下绘制，颜色与宽度来自主题 ring token。
class_styles!(
    vertical_auto,
    "relative flex flex-col overflow-x-hidden overflow-y-auto scrollbar-auto focus-visible:ring focus-visible:outline-offset-2"
);
class_styles!(
    vertical_thin,
    "relative flex flex-col overflow-x-hidden overflow-y-auto scrollbar-thin focus-visible:ring focus-visible:outline-offset-2"
);
class_styles!(
    vertical_hidden,
    "relative flex flex-col overflow-x-hidden overflow-y-auto scrollbar-none focus-visible:ring focus-visible:outline-offset-2"
);
class_styles!(
    horizontal_auto,
    "relative flex flex-row overflow-y-hidden overflow-x-auto scrollbar-auto focus-visible:ring focus-visible:outline-offset-2"
);
class_styles!(
    horizontal_thin,
    "relative flex flex-row overflow-y-hidden overflow-x-auto scrollbar-thin focus-visible:ring focus-visible:outline-offset-2"
);
class_styles!(
    horizontal_hidden,
    "relative flex flex-row overflow-y-hidden overflow-x-auto scrollbar-none focus-visible:ring focus-visible:outline-offset-2"
);
class_styles!(
    both_auto,
    "relative flex flex-col overflow-auto scrollbar-auto focus-visible:ring focus-visible:outline-offset-2"
);
class_styles!(
    both_thin,
    "relative flex flex-col overflow-auto scrollbar-thin focus-visible:ring focus-visible:outline-offset-2"
);
class_styles!(
    both_hidden,
    "relative flex flex-col overflow-auto scrollbar-none focus-visible:ring focus-visible:outline-offset-2"
);
// 内容视图不参与视口方向的压缩。水平视口的内容按行排列，并由内容宽度
// 自然决定滚动范围；视口本身的 flex 方向已经由上面的 `flex-row` 固定。
class_styles!(content_styles, "flex flex-col shrink-0");
class_styles!(content_row_styles, "flex shrink-0 flex-row");

#[cfg(test)]
mod tests {
    use super::*;
    use zenui_style::{Overflow, Property, StyleValue};

    fn overflow(classes: &[StyleDeclaration], property: Property) -> Option<Overflow> {
        classes.iter().find_map(|declaration| {
            if declaration.property() != property {
                return None;
            }
            match declaration.value() {
                StyleValue::Overflow(overflow) => Some(overflow),
                _ => None,
            }
        })
    }

    #[test]
    fn the_vertical_axis_hides_the_horizontal_axis() {
        let classes = classes(ScrollViewAxes::Vertical, ScrollViewScrollbar::Auto);
        assert_eq!(
            overflow(classes, Property::OverflowX),
            Some(Overflow::Hidden)
        );
        assert_eq!(overflow(classes, Property::OverflowY), Some(Overflow::Auto));
    }

    #[test]
    fn the_horizontal_axis_lays_rows_out_and_hides_the_vertical_axis() {
        let classes = classes(ScrollViewAxes::Horizontal, ScrollViewScrollbar::Auto);
        assert_eq!(overflow(classes, Property::OverflowX), Some(Overflow::Auto));
        assert_eq!(
            overflow(classes, Property::OverflowY),
            Some(Overflow::Hidden)
        );
        assert!(classes.iter().any(|declaration| {
            declaration.property() == Property::FlexDirection
                && declaration.value() == StyleValue::Row
        }));
    }

    #[test]
    fn both_axes_scroll_independently() {
        let classes = classes(ScrollViewAxes::Both, ScrollViewScrollbar::Auto);
        assert_eq!(overflow(classes, Property::OverflowX), Some(Overflow::Auto));
        assert_eq!(overflow(classes, Property::OverflowY), Some(Overflow::Auto));
    }

    #[test]
    fn every_axis_and_scrollbar_combination_parses() {
        for axes in [
            ScrollViewAxes::Vertical,
            ScrollViewAxes::Horizontal,
            ScrollViewAxes::Both,
        ] {
            for scrollbar in [
                ScrollViewScrollbar::Auto,
                ScrollViewScrollbar::Thin,
                ScrollViewScrollbar::Hidden,
            ] {
                let classes = classes(axes, scrollbar);
                assert!(
                    !classes.is_empty(),
                    "{axes:?}/{scrollbar:?} must produce declarations"
                );
                assert!(
                    overflow(classes, Property::OverflowX).is_some()
                        && overflow(classes, Property::OverflowY).is_some(),
                    "{axes:?} declares both axes"
                );
            }
        }
    }

    #[test]
    fn scrollbar_variants_map_to_width_tokens() {
        use zenui_style::token::{ScrollbarWidthToken, TokenId};

        for (scrollbar, token) in [
            (ScrollViewScrollbar::Auto, ScrollbarWidthToken::Default),
            (ScrollViewScrollbar::Thin, ScrollbarWidthToken::Thin),
            (ScrollViewScrollbar::Hidden, ScrollbarWidthToken::None),
        ] {
            let classes = classes(ScrollViewAxes::Vertical, scrollbar);
            let width = classes.iter().find_map(|declaration| {
                (declaration.property() == Property::ScrollbarWidth).then(|| declaration.value())
            });
            assert_eq!(
                width,
                Some(StyleValue::Token(TokenId::ScrollbarWidth(token))),
                "{scrollbar:?}"
            );
        }
    }
}
