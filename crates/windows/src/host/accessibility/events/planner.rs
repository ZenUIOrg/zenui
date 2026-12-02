//! 相邻发布比较的规划辅助：焦点目标、滚动属性与选中子项。
//!
//! 这些读取只比较两棵已发布树，不接触场景、呈现瞬态或 provider。

use super::super::{AccessibilityTree, AccessibleNode, ScrollGeometry};
use super::{Event, PropertyChange};

pub(super) fn focused_runtime(tree: &AccessibilityTree) -> Option<i32> {
    tree.iter()
        .find(|node| node.focused)
        .and_then(|node| node.runtime_id)
}

/// 规划滚动容器的可滚动性与百分比变化；翻转只投递可滚动性，`None` 表示该轴没有可滚动内容。
pub(super) fn plan_scroll(
    old: Option<ScrollGeometry>,
    new: Option<ScrollGeometry>,
    target: Option<i32>,
    events: &mut Vec<Event>,
) {
    if old.is_none() && new.is_none() {
        return;
    }
    let old_vertical = old.is_some_and(|scroll| scroll.vertically_scrollable());
    let new_vertical = new.is_some_and(|scroll| scroll.vertically_scrollable());
    if old_vertical != new_vertical {
        events.push(Event::Property {
            target,
            change: PropertyChange::VerticallyScrollable {
                old: old_vertical,
                new: new_vertical,
            },
        });
    }
    let old_horizontal = old.is_some_and(|scroll| scroll.horizontally_scrollable());
    let new_horizontal = new.is_some_and(|scroll| scroll.horizontally_scrollable());
    if old_horizontal != new_horizontal {
        events.push(Event::Property {
            target,
            change: PropertyChange::HorizontallyScrollable {
                old: old_horizontal,
                new: new_horizontal,
            },
        });
    }
    if old_vertical
        && new_vertical
        && let (Some(old), Some(new)) = (
            old.and_then(|scroll| scroll.vertical_scroll_percent()),
            new.and_then(|scroll| scroll.vertical_scroll_percent()),
        )
        && old != new
    {
        events.push(Event::Property {
            target,
            change: PropertyChange::VerticalScrollPercent { old, new },
        });
    }
    if old_horizontal
        && new_horizontal
        && let (Some(old), Some(new)) = (
            old.and_then(|scroll| scroll.horizontal_scroll_percent()),
            new.and_then(|scroll| scroll.horizontal_scroll_percent()),
        )
        && old != new
    {
        events.push(Event::Property {
            target,
            change: PropertyChange::HorizontalScrollPercent { old, new },
        });
    }
}

/// 容器直接子节点中已选中的 runtime ID，按呈现顺序。
pub(super) fn selected_children(tree: &AccessibilityTree, container: &AccessibleNode) -> Vec<i32> {
    tree.children(container)
        .filter(|child| child.selected() == Some(true))
        .filter_map(AccessibleNode::runtime_id)
        .collect()
}
