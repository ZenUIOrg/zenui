//! 锚定面板的方向指示箭头。
//!
//! 声明箭头的组件在挂载时把碰撞策略固定为 `clamp`：请求边保持稳定，组件
//! 不读取已解析的放置结果也能把箭头画在朝向锚点的边上。场景的
//! `overlay_arrow` 仍独立提供瞄准锚点中心的派生几何，这个图标只是面板内
//! 的装饰叶，没有标签与角色，因此不进入辅助功能树。
//!
//! - 物理左右边（`Left`/`Right`）的箭头绝对定位在面板的物理边，RTL 不镜像；
//! - 逻辑行内边（`Start`/`InlineStart`/`End`/`InlineEnd`）使用列容器的逻辑交叉轴
//!   对齐（`self-start`/`self-end`）配合 `mirror-rtl`，在 RTL 下自动翻转到朝向锚点
//!   的一侧并镜像 chevron 朝向；
//! - 上下边（`Top`/`Bottom`）作为内容前的第一子节点居中。

use std::sync::LazyLock;

use zenui_style::vocabulary::PlacementSide;
use zenui_style::{StyleDeclaration, parse_class_literal};
use zenui_view::{PlanNode, attr, styled_element};

const ARROW_VERTICAL: &str = "w-4 h-4 text-muted self-center";
const ARROW_LEFT: &str = "absolute top-2 left-2 w-4 h-4 text-muted";
const ARROW_RIGHT: &str = "absolute top-2 right-2 w-4 h-4 text-muted";
const ARROW_INLINE_START: &str = "w-4 h-4 text-muted self-start mirror-rtl";
const ARROW_INLINE_END: &str = "w-4 h-4 text-muted self-end mirror-rtl";

static ARROW_VERTICAL_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(ARROW_VERTICAL));
static ARROW_LEFT_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ARROW_LEFT));
static ARROW_RIGHT_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ARROW_RIGHT));
static ARROW_INLINE_START_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(ARROW_INLINE_START));
static ARROW_INLINE_END_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(ARROW_INLINE_END));

fn parsed(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal overlay arrow class literal {classes:?}: {errors:?}")
    })
}

/// 物理左右边放置的箭头绝对定位，面板必须建立包含块并预留顶部内边距；
/// 逻辑行内边与上下边走常规列流对齐，不需要额外绝对定位内边距。
pub(crate) const fn uses_absolute_placement(side: PlacementSide) -> bool {
    matches!(side, PlacementSide::Left | PlacementSide::Right)
}

/// 面板内的方向指示箭头；放在内容之前。
pub(crate) fn arrow_node(side: PlacementSide) -> PlanNode {
    let (name, styles) = match side {
        PlacementSide::Bottom => ("chevron-up", ARROW_VERTICAL_STYLES.as_slice()),
        PlacementSide::Top => ("chevron-down", ARROW_VERTICAL_STYLES.as_slice()),
        PlacementSide::Right => ("chevron-left", ARROW_LEFT_STYLES.as_slice()),
        PlacementSide::Left => ("chevron-right", ARROW_RIGHT_STYLES.as_slice()),
        // End/InlineEnd 在 LTR 位于锚点右侧（箭头在面板行内起点、指向左），
        // 在 RTL 位于锚点左侧（`self-start` 移到右边缘、`mirror-rtl` 镜像为指向右）。
        PlacementSide::End | PlacementSide::InlineEnd => {
            ("chevron-left", ARROW_INLINE_START_STYLES.as_slice())
        }
        // Start/InlineStart 在 LTR 位于锚点左侧（箭头在面板行内终点、指向右），
        // 在 RTL 位于锚点右侧（`self-end` 移到左边缘、`mirror-rtl` 镜像为指向左）。
        PlacementSide::Start | PlacementSide::InlineStart => {
            ("chevron-right", ARROW_INLINE_END_STYLES.as_slice())
        }
    };
    styled_element(
        "icon",
        vec![attr("name", name)],
        styles,
        Vec::new(),
        Vec::new(),
    )
}
