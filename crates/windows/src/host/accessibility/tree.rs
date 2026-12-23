//! 中立辅助功能树到 Windows provider 树的投影：附加每窗口 runtime ID，
//! 保留节点身份、结构、语义与场景几何。

use super::*;

/// 从快照与场景派生一棵只读树，并附加 provider 本地运行时 ID。
pub(crate) fn build_tree(
    snapshot: &PresentationSnapshot,
    scene: &Scene,
    title: &str,
    window_enabled: bool,
    ids: &mut AccessibilityIds,
) -> AccessibilityTree {
    let neutral = accessibility::build(snapshot, scene, title, window_enabled);
    let mut by_node = HashMap::with_capacity(neutral.node_count());
    let nodes: Vec<AccessibleNode> = neutral
        .iter()
        .enumerate()
        .map(|(index, node)| {
            let node_id = node.node_id();
            if let Some(id) = node_id {
                by_node.insert(id, index);
            }
            AccessibleNode {
                node_id,
                runtime_id: node_id.map(|id| ids.id_for(id)),
                control_type: node.control_type(),
                role: node.role(),
                modal: node.modal(),
                live: node.live_region(),
                live_text: node.live_text().unwrap_or_default().to_owned(),
                tag: node.tag(),
                name: node.name().to_owned(),
                automation_id: node.automation_id().to_owned(),
                access_key: node.access_key(),
                enabled: node.enabled(),
                aria_disabled: node.aria_disabled(),
                focusable: node.focusable(),
                focused: node.focused(),
                active_descendant: node.active_descendant(),
                offscreen: node.offscreen(),
                toggle_state: node.toggle_state(),
                indeterminate: node.indeterminate(),
                selected: node.selected(),
                expanded: node.expanded(),
                multi_selectable: node.multi_selectable(),
                required: node.required(),
                invalid: node.invalid(),
                help_text: node.help_text().map(ToOwned::to_owned),
                range: node.range_value(),
                selection_container: node.is_selection_container(),
                level: node.level(),
                position_in_set: node.position_in_set(),
                size_of_set: node.size_of_set(),
                orientation: node.orientation(),
                sort_direction: node.sort_direction(),
                column_index: node.column_index(),
                column_count: node.column_count(),
                grid: node.grid(),
                grid_item: node.grid_item(),
                table: node.table().cloned(),
                table_item: node.table_item().cloned(),
                actions: node.actions(),
                value: node.value().map(ToOwned::to_owned),
                composing: node.composing(),
                password: node.is_password(),
                read_only: node.is_read_only(),
                text: node.text_geometry().cloned(),
                scroll: node.scroll_geometry(),
                rect: node.rect(),
                parent: node.parent_index(),
                children: node.child_indices().to_vec(),
            }
        })
        .collect();
    ids.retain(&by_node);
    AccessibilityTree {
        nodes,
        by_node,
        scale: scene.viewport().scale(),
    }
}
