//! 挂载与刷新期间的属性/样式绑定计划与 RAII 守卫。

use super::super::*;

impl AttrPlan {
    pub(super) fn describe(table: &BindingTable, name: &'static str, binding: BindingRef) -> Self {
        let source = table
            .read_slot(binding)
            .expect("a mounted attribute binding is live");
        let value_type = table
            .kind(binding)
            .expect("a mounted attribute binding has a value type");
        let committed = match value_type {
            BindingType::Text => table
                .text_current(binding)
                .map(|value| AttrCurrent::Text(value.to_owned())),
            BindingType::OptText => table
                .opt_text_current(binding)
                .map(|value| AttrCurrent::OptText(value.map(str::to_owned))),
            BindingType::Bool => table.bool_current(binding).map(AttrCurrent::Bool),
            BindingType::Role => table.role_current(binding).map(AttrCurrent::Role),
            BindingType::Icon => table.icon_current(binding).map(AttrCurrent::Icon),
            BindingType::Image => table.image_current(binding).map(AttrCurrent::Image),
            _ => unreachable!("an attribute binding is text, opt-text, bool, role, icon or image"),
        };
        Self {
            name,
            binding,
            source,
            value_type,
            committed,
        }
    }

    /// 静态/once 槽返回 `None`：值已在挂载时提交，永不重算。
    pub(super) fn evaluate(&self) -> Option<ReadValue<AttrCurrent>> {
        if self.source.is_static() {
            return None;
        }
        Some(match self.value_type {
            BindingType::Text => match self.source.evaluate::<String>() {
                ReadValue::Value(value) => ReadValue::Value(AttrCurrent::Text(value)),
                ReadValue::Fault(fault) => ReadValue::Fault(fault),
            },
            BindingType::OptText => match self.source.evaluate::<Option<String>>() {
                ReadValue::Value(value) => ReadValue::Value(AttrCurrent::OptText(value)),
                ReadValue::Fault(fault) => ReadValue::Fault(fault),
            },
            BindingType::Bool => match self.source.evaluate::<bool>() {
                ReadValue::Value(value) => ReadValue::Value(AttrCurrent::Bool(value)),
                ReadValue::Fault(fault) => ReadValue::Fault(fault),
            },
            BindingType::Role => match self.source.evaluate::<Role>() {
                ReadValue::Value(value) => ReadValue::Value(AttrCurrent::Role(value)),
                ReadValue::Fault(fault) => ReadValue::Fault(fault),
            },
            BindingType::Icon => match self.source.evaluate::<zenui_asset::IconGlyph>() {
                ReadValue::Value(value) => ReadValue::Value(AttrCurrent::Icon(value)),
                ReadValue::Fault(fault) => ReadValue::Fault(fault),
            },
            BindingType::Image => match self.source.evaluate::<zenui_asset::ImageHandle>() {
                ReadValue::Value(value) => ReadValue::Value(AttrCurrent::Image(value)),
                ReadValue::Fault(fault) => ReadValue::Fault(fault),
            },
            _ => unreachable!("an attribute binding is text, opt-text, bool, role, icon or image"),
        })
    }

    pub(super) fn mark_fault(&self, state: &mut State, tree: TreeKey, fault: ReadFault) {
        match self.value_type {
            BindingType::Text => {
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<String>(self.binding)
                {
                    slot.fault = Some(fault);
                }
            }
            BindingType::OptText => {
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<Option<String>>(self.binding)
                {
                    slot.fault = Some(fault);
                }
            }
            BindingType::Bool => {
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<bool>(self.binding)
                {
                    slot.fault = Some(fault);
                }
            }
            BindingType::Role => {
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<Role>(self.binding)
                {
                    slot.fault = Some(fault);
                }
            }
            BindingType::Icon => {
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<zenui_asset::IconGlyph>(self.binding)
                {
                    slot.fault = Some(fault);
                }
            }
            BindingType::Image => {
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<zenui_asset::ImageHandle>(self.binding)
                {
                    slot.fault = Some(fault);
                }
            }
            _ => unreachable!("an attribute binding is text, opt-text, bool, role, icon or image"),
        }
    }

    /// 写回求值结果；返回可见值是否变化。失败从不走到这里。
    pub(super) fn commit_value(
        &self,
        state: &mut State,
        tree: TreeKey,
        node: NodeRef,
        next: AttrCurrent,
    ) -> bool {
        let part = BindingPart::Attr(self.name);
        match (&self.committed, next) {
            (Some(AttrCurrent::Text(old)), AttrCurrent::Text(value)) => {
                let changed = *old != value;
                #[cfg(test)]
                let patch_pair = changed.then(|| (old.clone(), value.clone()));
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<String>(self.binding)
                {
                    slot.fault = None;
                    if changed {
                        slot.current = Some(value);
                    }
                }
                if changed {
                    #[cfg(test)]
                    let (patch_old, patch_new) = patch_pair.expect("changed");
                    #[cfg(not(test))]
                    let (patch_old, patch_new) = (String::new(), String::new());
                    state.record_binding_patch(
                        tree,
                        node,
                        part,
                        Some(patch_old),
                        Some(patch_new),
                        None,
                    );
                }
                changed
            }
            (None, AttrCurrent::Text(value)) => {
                #[cfg(test)]
                let patch_new = value.clone();
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<String>(self.binding)
                {
                    slot.fault = None;
                    slot.current = Some(value);
                }
                #[cfg(not(test))]
                let patch_new = String::new();
                state.record_binding_patch::<String>(tree, node, part, None, Some(patch_new), None);
                true
            }
            (Some(AttrCurrent::OptText(old)), AttrCurrent::OptText(value)) => {
                let changed = *old != value;
                #[cfg(test)]
                let patch_pair = changed.then(|| (old.clone(), value.clone()));
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<Option<String>>(self.binding)
                {
                    slot.fault = None;
                    if changed {
                        slot.current = Some(value);
                    }
                }
                if changed {
                    #[cfg(test)]
                    let (patch_old, patch_new) = patch_pair.expect("changed");
                    #[cfg(not(test))]
                    let (patch_old, patch_new) = (None, None);
                    state.record_binding_patch(
                        tree,
                        node,
                        part,
                        Some(patch_old),
                        Some(patch_new),
                        None,
                    );
                }
                changed
            }
            (None, AttrCurrent::OptText(value)) => {
                #[cfg(test)]
                let patch_new = value.clone();
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<Option<String>>(self.binding)
                {
                    slot.fault = None;
                    slot.current = Some(value);
                }
                #[cfg(not(test))]
                let patch_new = None;
                state.record_binding_patch::<Option<String>>(
                    tree,
                    node,
                    part,
                    None,
                    Some(patch_new),
                    None,
                );
                true
            }
            (Some(AttrCurrent::Bool(old)), AttrCurrent::Bool(value)) => {
                let changed = *old != value;
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<bool>(self.binding)
                {
                    slot.fault = None;
                    if changed {
                        slot.current = Some(value);
                    }
                }
                if changed {
                    state.record_binding_patch(tree, node, part, Some(*old), Some(value), None);
                }
                changed
            }
            (None, AttrCurrent::Bool(value)) => {
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<bool>(self.binding)
                {
                    slot.fault = None;
                    slot.current = Some(value);
                }
                state.record_binding_patch::<bool>(tree, node, part, None, Some(value), None);
                true
            }
            (Some(AttrCurrent::Role(old)), AttrCurrent::Role(value)) => {
                let changed = *old != value;
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<Role>(self.binding)
                {
                    slot.fault = None;
                    if changed {
                        slot.current = Some(value);
                    }
                }
                if changed {
                    state.record_binding_patch(tree, node, part, Some(*old), Some(value), None);
                }
                changed
            }
            (None, AttrCurrent::Role(value)) => {
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<Role>(self.binding)
                {
                    slot.fault = None;
                    slot.current = Some(value);
                }
                state.record_binding_patch::<Role>(tree, node, part, None, Some(value), None);
                true
            }
            (Some(AttrCurrent::Icon(old)), AttrCurrent::Icon(value)) => {
                let changed = *old != value;
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<zenui_asset::IconGlyph>(self.binding)
                {
                    slot.fault = None;
                    if changed {
                        slot.current = Some(value);
                    }
                }
                if changed {
                    state.record_binding_patch(tree, node, part, Some(*old), Some(value), None);
                }
                changed
            }
            (None, AttrCurrent::Icon(value)) => {
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<zenui_asset::IconGlyph>(self.binding)
                {
                    slot.fault = None;
                    slot.current = Some(value);
                }
                state.record_binding_patch::<zenui_asset::IconGlyph>(
                    tree,
                    node,
                    part,
                    None,
                    Some(value),
                    None,
                );
                true
            }
            (Some(AttrCurrent::Image(old)), AttrCurrent::Image(value)) => {
                let changed = *old != value;
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<zenui_asset::ImageHandle>(self.binding)
                {
                    slot.fault = None;
                    if changed {
                        slot.current = Some(value);
                    }
                }
                if changed {
                    state.record_binding_patch(tree, node, part, Some(*old), Some(value), None);
                }
                changed
            }
            (None, AttrCurrent::Image(value)) => {
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<zenui_asset::ImageHandle>(self.binding)
                {
                    slot.fault = None;
                    slot.current = Some(value);
                }
                state.record_binding_patch::<zenui_asset::ImageHandle>(
                    tree,
                    node,
                    part,
                    None,
                    Some(value),
                    None,
                );
                true
            }
            _ => unreachable!("an attribute binding keeps one value type"),
        }
    }
}

impl StructureStagingGuard {
    pub(super) fn enter() -> Self {
        with_state(|state| state.structure_staging = state.structure_staging.saturating_add(1));
        Self
    }
}

impl Drop for StructureStagingGuard {
    fn drop(&mut self) {
        with_state(|state| {
            state.structure_staging = state.structure_staging.saturating_sub(1);
        });
    }
}

impl StructureWriteScope {
    pub(super) fn enter() -> Self {
        let depth = with_state(|state| {
            state.structure_write_scopes.push(None);
            state.structure_write_scopes.len()
        });
        Self { depth }
    }

    /// 取走本作用域记录的第一个写入拒绝；没有标记时返回 `None`。
    pub(super) fn take(&self) -> Option<MountError> {
        with_state(|state| {
            debug_assert_eq!(
                state.structure_write_scopes.len(),
                self.depth,
                "structure-write scopes must be consumed in LIFO order"
            );
            let operation = state.structure_write_scopes.last_mut()?.take()?;
            Some(MountError::StructureWriteRejected { operation })
        })
    }

    /// 放弃本作用域的标记（例如行集投影失败已经拒绝了拟议行集）。
    pub(super) fn discard(&self) {
        let _ = self.take();
    }
}

impl Drop for StructureWriteScope {
    fn drop(&mut self) {
        with_state(|state| {
            // 作用域栈被 turn 边界防御性清空后，析构不能再误弹别人的槽。
            if state.structure_write_scopes.len() != self.depth {
                return;
            }
            let Some(marker) = state.structure_write_scopes.pop().flatten() else {
                return;
            };
            match state.structure_write_scopes.last_mut() {
                Some(parent) => {
                    parent.get_or_insert(marker);
                }
                None => {
                    state.structure_write.get_or_insert(marker);
                }
            }
        });
    }
}

impl TreeRefreshGuard {
    pub(in crate::runtime) fn new(
        key: TreeSlot,
        tree: MountedTree,
        previous_phase: Phase,
        previous_tree: Option<TreeSlot>,
    ) -> Self {
        Self {
            key,
            tree: Some(tree),
            previous_phase,
            previous_tree,
        }
    }

    pub(in crate::runtime) fn nodes(&mut self) -> &mut Vec<MountedNode> {
        &mut self
            .tree
            .as_mut()
            .expect("tree refresh guard owns the tree")
            .nodes
    }

    pub(in crate::runtime) fn restore(mut self) {
        if let Some(tree) = self.tree.take() {
            with_state(|state| {
                state.put_tree(self.key, tree);
                state.building_tree = self.previous_tree;
            });
        }
    }
}

impl Drop for TreeRefreshGuard {
    fn drop(&mut self) {
        if let Some(tree) = self.tree.take() {
            with_state(|state| {
                state.put_tree(self.key, tree);
                state.building_tree = self.previous_tree;
                state.refresh_focus = None;
                state.refresh_focus_id = None;
                state.window_focus_dropped = None;
                state.phase = self.previous_phase;
            });
        }
    }
}

impl ElementScratchGuard {
    pub(super) fn take(id: usize) -> Self {
        let (aux, attrs) = with_state(|state| {
            let aux = state.element_aux(id);
            let attrs = std::mem::take(state.nodes.attrs_mut(aux.attrs));
            (aux, attrs)
        });
        Self {
            id,
            aux,
            attrs: Some(attrs),
        }
    }

    pub(super) fn attrs(&self) -> &[MountedAttr] {
        self.attrs.as_deref().expect("element attrs are taken")
    }

    pub(super) fn take_attrs(&mut self) -> Vec<MountedAttr> {
        self.attrs.take().expect("element attrs are taken")
    }
}

impl Drop for ElementScratchGuard {
    fn drop(&mut self) {
        let Some(attrs) = self.attrs.take() else {
            return;
        };
        with_state(|state| {
            if state.element_aux_opt(self.id) != Some(self.aux) {
                return;
            }
            *state.nodes.attrs_mut(self.aux.attrs) = attrs;
        });
    }
}

/// 标记 `<Show>`/`<For>` 正在求值自身 `when`/`each` 来源的 RAII 守卫。
pub(super) struct StructureSourceEvalGuard {
    previous: Option<NodeRef>,
}

impl StructureSourceEvalGuard {
    pub(super) fn enter(node: NodeRef) -> Self {
        let previous = with_state(|state| {
            state
                .subtree_structure
                .evaluating_structure_source
                .replace(node)
        });
        Self { previous }
    }
}

impl Drop for StructureSourceEvalGuard {
    fn drop(&mut self) {
        with_state(|state| {
            state.subtree_structure.evaluating_structure_source = self.previous;
        });
    }
}

/// 刷新期间临时借出 Show payload；返回或 unwind 时放回同一个槽位。
pub(super) struct ShowPayloadGuard {
    pub(super) payload: u32,
    pub(super) data: Option<ShowData>,
}

impl ShowPayloadGuard {
    pub(super) fn data_mut(&mut self) -> &mut ShowData {
        self.data.as_mut().expect("the Show payload is taken")
    }
}

impl Drop for ShowPayloadGuard {
    fn drop(&mut self) {
        if let Some(mut data) = self.data.take() {
            with_state(|state| {
                if state
                    .subtree_structure
                    .pending_structure_round_resets
                    .remove(&data.node)
                {
                    data.structure_round = u64::MAX;
                }
                if state
                    .subtree_structure
                    .pending_values_round_resets
                    .remove(&data.node)
                {
                    data.values_round = u64::MAX;
                }
                state.nodes.put_show(self.payload, data);
            });
        }
    }
}

/// 刷新期间临时借出 For payload；返回或 unwind 时放回同一个槽位。
pub(super) struct ForPayloadGuard {
    pub(super) payload: u32,
    pub(super) data: Option<ForData>,
}

impl ForPayloadGuard {
    pub(super) fn data_mut(&mut self) -> &mut ForData {
        self.data.as_mut().expect("the For payload is taken")
    }
}

impl Drop for ForPayloadGuard {
    fn drop(&mut self) {
        if let Some(mut data) = self.data.take() {
            with_state(|state| {
                if state
                    .subtree_structure
                    .pending_structure_round_resets
                    .remove(&data.node)
                {
                    data.structure_round = u64::MAX;
                }
                state.nodes.put_for(self.payload, data);
            });
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum ChildrenOwner {
    Element(usize),
    Component(usize),
}

/// 刷新子节点期间临时借出 children；unwind 时放回，旧结构不会丢。
pub(super) struct ChildrenGuard {
    owner: ChildrenOwner,
    children: Option<Vec<MountedNode>>,
}

impl ChildrenGuard {
    pub(super) fn take(owner: ChildrenOwner) -> Self {
        let children = with_state(|state| match owner {
            ChildrenOwner::Element(id) => std::mem::take(&mut state.elements[id].children),
            ChildrenOwner::Component(id) => std::mem::take(&mut state.components[id].children),
        });
        Self {
            owner,
            children: Some(children),
        }
    }

    pub(super) fn children_mut(&mut self) -> &mut Vec<MountedNode> {
        self.children.as_mut().expect("children are taken")
    }

    pub(super) fn restore(mut self) {
        if let Some(children) = self.children.take() {
            with_state(|state| match self.owner {
                ChildrenOwner::Element(id) => state.elements[id].children = children,
                ChildrenOwner::Component(id) => state.components[id].children = children,
            });
        }
    }
}

impl Drop for ChildrenGuard {
    fn drop(&mut self) {
        if let Some(children) = self.children.take() {
            with_state(|state| match self.owner {
                ChildrenOwner::Element(id) => {
                    if let Some(element) = state.elements.get_mut(id) {
                        element.children = children;
                    }
                }
                ChildrenOwner::Component(id) => {
                    if let Some(component) = state.components.get_mut(id) {
                        component.children = children;
                    }
                }
            });
        }
    }
}

/// 在 `<Show>` 分支切换与 `<For>` 行替换的事务暂存期记录即将被原子替换的旧 owner 根。
pub(super) struct OutgoingOwnersGuard {
    prev_len: usize,
}

impl OutgoingOwnersGuard {
    pub(super) fn enter(owners: &[u32]) -> Self {
        let prev_len = with_state(|state| {
            let prev = state.outgoing_staging_owners.len();
            if !owners.is_empty() {
                state.outgoing_staging_owners.extend_from_slice(owners);
            }
            prev
        });
        Self { prev_len }
    }
}

impl Drop for OutgoingOwnersGuard {
    fn drop(&mut self) {
        with_state(|state| {
            state.outgoing_staging_owners.truncate(self.prev_len);
        });
    }
}
