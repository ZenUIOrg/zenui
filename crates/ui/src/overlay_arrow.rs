//! 锚定面板的方向指示箭头。
//!
//! 声明箭头的组件在挂载时把碰撞策略固定为 `clamp`：请求边保持稳定，组件
//! 不读取已解析的放置结果也能把箭头画在朝向锚点的物理边上。场景的
//! `overlay_arrow` 仍独立提供瞄准锚点中心的派生几何，这个图标只是面板内
//! 的装饰叶，没有标签与角色，因此不进入辅助功能树。
//!
//! 左右放置的箭头绝对定位在面板的物理侧；RTL 不镜像，因为放置边本身是
//! 物理边。上下放置的箭头作为内容前的第一子节点居中。

use std::sync::LazyLock;

use zenui_style::vocabulary::PlacementSide;
use zenui_style::{StyleDeclaration, parse_class_literal};
use zenui_view::{PlanNode, attr, styled_element};

const ARROW_VERTICAL: &str = "w-4 h-4 text-muted self-center";
const ARROW_LEFT: &str = "absolute top-2 left-2 w-4 h-4 text-muted";
const ARROW_RIGHT: &str = "absolute top-2 right-2 w-4 h-4 text-muted";

static ARROW_VERTICAL_STYLES: LazyLock<Vec<StyleDeclaration>> =
    LazyLock::new(|| parsed(ARROW_VERTICAL));
static ARROW_LEFT_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ARROW_LEFT));
static ARROW_RIGHT_STYLES: LazyLock<Vec<StyleDeclaration>> = LazyLock::new(|| parsed(ARROW_RIGHT));

fn parsed(classes: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(classes).unwrap_or_else(|errors| {
        panic!("invalid internal overlay arrow class literal {classes:?}: {errors:?}")
    })
}

/// 左右或逻辑行内放置的箭头绝对定位，面板必须建立包含块并预留顶部内边距。
pub(crate) const fn uses_absolute_placement(side: PlacementSide) -> bool {
    !side.is_vertical()
}

/// 面板内的方向指示箭头；放在内容之前。
pub(crate) fn arrow_node(side: PlacementSide) -> PlanNode {
    let (name, styles) = match side {
        PlacementSide::Bottom => ("chevron-up", ARROW_VERTICAL_STYLES.as_slice()),
        PlacementSide::Top => ("chevron-down", ARROW_VERTICAL_STYLES.as_slice()),
        PlacementSide::Right | PlacementSide::End | PlacementSide::InlineEnd => {
            ("chevron-left", ARROW_LEFT_STYLES.as_slice())
        }
        PlacementSide::Left | PlacementSide::Start | PlacementSide::InlineStart => {
            ("chevron-right", ARROW_RIGHT_STYLES.as_slice())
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
