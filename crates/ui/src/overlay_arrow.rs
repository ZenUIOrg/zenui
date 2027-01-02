//! 锚定面板的方向指示箭头。
//!
//! 场景在放置 `<overlay>` 后将最终解析边以 `data-side="top|bottom|left|right"`
//! 回填到级联树，箭头据此自动跟随 `CollisionPolicy::Flip` 翻转朝向与位置，不再强制
//! 降级为 `clamp`。场景的 `overlay_arrow` 仍独立提供瞄准锚点中心的派生几何，这个
//! 图标只是面板内的装饰叶，没有标签与角色，因此不进入辅助功能树。

use zenui_style::vocabulary::{AttrKey, PlacementSide};
use zenui_view::{PlanNode, Read, keyed_attr};

#[inline]
fn arrow_bottom_styles() -> &'static ::zenui_style::cascade::Sheet {
    crate::ui_recipe!("w-4 h-4 text-muted-foreground self-center [[data-side=top]_&]:rotate-180")
}
#[inline]
fn arrow_top_styles() -> &'static ::zenui_style::cascade::Sheet {
    crate::ui_recipe!("w-4 h-4 text-muted-foreground self-center [[data-side=bottom]_&]:rotate-180")
}
#[inline]
fn arrow_left_styles() -> &'static ::zenui_style::cascade::Sheet {
    crate::ui_recipe!(
        "absolute top-2 left-2 w-4 h-4 text-muted-foreground [[data-side=left]_&]:left-auto [[data-side=left]_&]:right-2 [[data-side=left]_&]:rotate-180"
    )
}
#[inline]
fn arrow_right_styles() -> &'static ::zenui_style::cascade::Sheet {
    crate::ui_recipe!(
        "absolute top-2 right-2 w-4 h-4 text-muted-foreground [[data-side=right]_&]:right-auto [[data-side=right]_&]:left-2 [[data-side=right]_&]:rotate-180"
    )
}
#[inline]
fn arrow_inline_start_styles() -> &'static ::zenui_style::cascade::Sheet {
    crate::ui_recipe!(
        "w-4 h-4 text-muted-foreground self-start rtl:-scale-x-100 ltr:[[data-side=left]_&]:self-end ltr:[[data-side=left]_&]:rotate-180 rtl:[[data-side=right]_&]:self-end rtl:[[data-side=right]_&]:scale-x-100"
    )
}
#[inline]
fn arrow_inline_end_styles() -> &'static ::zenui_style::cascade::Sheet {
    crate::ui_recipe!(
        "w-4 h-4 text-muted-foreground self-end rtl:-scale-x-100 ltr:[[data-side=right]_&]:self-start ltr:[[data-side=right]_&]:rotate-180 rtl:[[data-side=left]_&]:self-start rtl:[[data-side=left]_&]:scale-x-100"
    )
}
/// 物理左右边放置的箭头绝对定位，面板必须建立包含块并预留顶部内边距；
/// 逻辑行内边与上下边走常规列流对齐，不需要额外绝对定位内边距。
pub(crate) const fn uses_absolute_placement(side: PlacementSide) -> bool {
    matches!(side, PlacementSide::Left | PlacementSide::Right)
}

/// 面板内的方向指示箭头；放在内容之前，随 `<overlay data-side="...">` 自动翻转。
/// 箭头由自身显式 CSS 变换响应物理/逻辑方向与碰撞翻转，因此用 `mirror={false}` 关闭方向性字形的自动镜像。
pub(crate) fn arrow_node(side: PlacementSide) -> PlanNode {
    let (glyph, styles) = match side {
        PlacementSide::Bottom => (zenui_icons_lucide::CHEVRON_UP, arrow_bottom_styles()),
        PlacementSide::Top => (zenui_icons_lucide::CHEVRON_DOWN, arrow_top_styles()),
        PlacementSide::Right => (zenui_icons_lucide::CHEVRON_LEFT, arrow_left_styles()),
        PlacementSide::Left => (zenui_icons_lucide::CHEVRON_RIGHT, arrow_right_styles()),
        PlacementSide::End | PlacementSide::InlineEnd => (
            zenui_icons_lucide::CHEVRON_LEFT,
            arrow_inline_start_styles(),
        ),
        PlacementSide::Start | PlacementSide::InlineStart => {
            (zenui_icons_lucide::CHEVRON_RIGHT, arrow_inline_end_styles())
        }
    };
    crate::ui_element(
        "icon",
        vec![
            keyed_attr("glyph", AttrKey::Glyph, glyph),
            keyed_attr("mirror", AttrKey::Mirror, Read::Static(false)),
        ],
        styles,
        Vec::new(),
        Vec::new(),
    )
}
