//! 相邻发布比较的规划辅助：焦点目标、滚动属性与选中子项。
//!
//! 这些读取只比较两棵已发布树，不接触场景、呈现瞬态或 provider。

use super::super::{AccessibilityTree, AccessibleNode, ScrollGeometry};
use super::{Event, PropertyChange};

pub(super) fn focused_runtime(tree: &AccessibilityTree) -> Option<i32> {
    let focused = tree.iter().find(|node| node.focused)?;
    if let Some(ad_id) = focused.active_descendant
        && let Some(ad_node) = tree.node(ad_id)
    {
        return ad_node.runtime_id;
    }
    focused.runtime_id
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

/// 容器拥有的已选中项 runtime ID，按前序。
///
/// 选择项可以是容器后代（表格行下的单元格）；嵌套选择容器拥有自己的项，
/// 外层不再重复收集。声明 `selected` 的容器本身仍可以是外层容器的一项，
/// 但它的内部项只归它自己。
pub(super) fn selected_items(tree: &AccessibilityTree, container: &AccessibleNode) -> Vec<i32> {
    fn collect(tree: &AccessibilityTree, node: &AccessibleNode, items: &mut Vec<i32>) {
        for child in tree.children(node) {
            if child.selected() == Some(true)
                && let Some(runtime_id) = child.runtime_id
            {
                items.push(runtime_id);
            }
            if !child.is_selection_container() {
                collect(tree, child, items);
            }
        }
    }
    let mut items = Vec::new();
    collect(tree, container, &mut items);
    items
}
