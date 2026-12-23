//! 锚定面板的方向指示箭头。
//!
//! 场景在放置 `<overlay>` 后将最终解析边以 `data-side="top|bottom|left|right"`
//! 回填到级联树，箭头据此自动跟随 `CollisionPolicy::Flip` 翻转朝向与位置，不再强制
//! 降级为 `clamp`。场景的 `overlay_arrow` 仍独立提供瞄准锚点中心的派生几何，这个
//! 图标只是面板内的装饰叶，没有标签与角色，因此不进入辅助功能树。

use zenui_style::vocabulary::PlacementSide;
use zenui_view::{PlanNode, attr};

static ARROW_BOTTOM_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| {
        crate::ui_recipe!(
            "w-4 h-4 text-muted-foreground self-center [[data-side=top]_&]:rotate-180"
        )
    });
static ARROW_TOP_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| {
        crate::ui_recipe!(
            "w-4 h-4 text-muted-foreground self-center [[data-side=bottom]_&]:rotate-180"
        )
    });
static ARROW_LEFT_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| {
        crate::ui_recipe!(
            "absolute top-2 left-2 w-4 h-4 text-muted-foreground [[data-side=left]_&]:left-auto [[data-side=left]_&]:right-2 [[data-side=left]_&]:rotate-180"
        )
    });
static ARROW_RIGHT_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| {
        crate::ui_recipe!(
            "absolute top-2 right-2 w-4 h-4 text-muted-foreground [[data-side=right]_&]:right-auto [[data-side=right]_&]:left-2 [[data-side=right]_&]:rotate-180"
        )
    });
static ARROW_INLINE_START_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| {
        crate::ui_recipe!(
            "w-4 h-4 text-muted-foreground self-start rtl:-scale-x-100 ltr:[[data-side=left]_&]:self-end ltr:[[data-side=left]_&]:rotate-180 rtl:[[data-side=right]_&]:self-end rtl:[[data-side=right]_&]:scale-x-100"
        )
    });
static ARROW_INLINE_END_STYLES: ::std::sync::LazyLock<&'static ::zenui_style::cascade::Sheet> =
    ::std::sync::LazyLock::new(|| {
        crate::ui_recipe!(
            "w-4 h-4 text-muted-foreground self-end rtl:-scale-x-100 ltr:[[data-side=right]_&]:self-start ltr:[[data-side=right]_&]:rotate-180 rtl:[[data-side=left]_&]:self-start rtl:[[data-side=left]_&]:scale-x-100"
        )
    });

/// 物理左右边放置的箭头绝对定位，面板必须建立包含块并预留顶部内边距；
/// 逻辑行内边与上下边走常规列流对齐，不需要额外绝对定位内边距。
pub(crate) const fn uses_absolute_placement(side: PlacementSide) -> bool {
    matches!(side, PlacementSide::Left | PlacementSide::Right)
}

/// 面板内的方向指示箭头；放在内容之前，随 `<overlay data-side="...">` 自动翻转。
pub(crate) fn arrow_node(side: PlacementSide) -> PlanNode {
    let (name, styles) = match side {
        PlacementSide::Bottom => ("chevron-up", *ARROW_BOTTOM_STYLES),
        PlacementSide::Top => ("chevron-down", *ARROW_TOP_STYLES),
        PlacementSide::Right => ("chevron-left", *ARROW_LEFT_STYLES),
        PlacementSide::Left => ("chevron-right", *ARROW_RIGHT_STYLES),
        PlacementSide::End | PlacementSide::InlineEnd => {
            ("chevron-left", *ARROW_INLINE_START_STYLES)
        }
        PlacementSide::Start | PlacementSide::InlineStart => {
            ("chevron-right", *ARROW_INLINE_END_STYLES)
        }
    };
    crate::ui_element(
        "icon",
        vec![attr("name", name)],
        styles,
        Vec::new(),
        Vec::new(),
    )
}
