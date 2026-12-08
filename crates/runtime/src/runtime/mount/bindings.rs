//! 挂载与刷新期间的属性/样式绑定计划与 RAII 守卫。

use super::super::*;

impl AttrPlan {
    pub(in crate::runtime) fn describe(
        table: &BindingTable,
        name: &'static str,
        binding: BindingRef,
    ) -> Self {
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
            BindingType::Bool => table.bool_current(binding).map(AttrCurrent::Bool),
            BindingType::Role => table.role_current(binding).map(AttrCurrent::Role),
            _ => unreachable!("an attribute binding is text, bool or role"),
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
    pub(in crate::runtime) fn evaluate(&self) -> Option<ReadValue<AttrCurrent>> {
        if self.source.is_static() {
            return None;
        }
        Some(match self.value_type {
            BindingType::Text => match self.source.evaluate::<String>() {
                ReadValue::Value(value) => ReadValue::Value(AttrCurrent::Text(value)),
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
            _ => unreachable!("an attribute binding is text, bool or role"),
        })
    }

    pub(in crate::runtime) fn mark_fault(
        &self,
        state: &mut State,
        tree: TreeKey,
        fault: ReadFault,
    ) {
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
            _ => unreachable!("an attribute binding is text, bool or role"),
        }
    }

    /// 写回求值结果；返回可见值是否变化。失败从不走到这里。
    pub(in crate::runtime) fn commit_value(
        &self,
        state: &mut State,
        tree: TreeKey,
        node: NodeRef,
        next: AttrCurrent,
    ) -> bool {
        let part = BindingPart::Attr(self.name);
        match (self.committed.clone(), next) {
            (Some(AttrCurrent::Text(old)), AttrCurrent::Text(value)) => {
                let changed = old != value;
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<String>(self.binding)
                {
                    slot.fault = None;
                    if changed {
                        slot.current = Some(value.clone());
                    }
                }
                if changed {
                    state.record_binding_patch(tree, node, part, Some(old), Some(value), None);
                }
                changed
            }
            (None, AttrCurrent::Text(value)) => {
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<String>(self.binding)
                {
                    slot.fault = None;
                    slot.current = Some(value.clone());
                }
                state.record_binding_patch::<String>(tree, node, part, None, Some(value), None);
                true
            }
            (Some(AttrCurrent::Bool(old)), AttrCurrent::Bool(value)) => {
                let changed = old != value;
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
                    state.record_binding_patch(tree, node, part, Some(old), Some(value), None);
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
                let changed = old != value;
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
                    state.record_binding_patch(tree, node, part, Some(old), Some(value), None);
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
            _ => unreachable!("an attribute binding keeps one value type"),
        }
    }
}

impl StylePlan {
    pub(in crate::runtime) fn describe(
        table: &BindingTable,
        property: Property,
        binding: BindingRef,
    ) -> Self {
        let source = table
            .read_slot(binding)
            .expect("a mounted style binding is live");
        let value_type = table
            .kind(binding)
            .expect("a mounted style binding has a value type");
        let committed = table.inline_style(binding);
        Self {
            property,
            binding,
            source,
            value_type,
            committed,
        }
    }

    pub(in crate::runtime) fn evaluate(&self) -> Option<ReadValue<StyleValue>> {
        if self.source.is_static() {
            return None;
        }
        Some(match self.value_type {
            BindingType::Color => match self.source.evaluate::<Color>() {
                ReadValue::Value(value) => ReadValue::Value(StyleValue::Color(value)),
                ReadValue::Fault(fault) => ReadValue::Fault(fault),
            },
            BindingType::Length => match self.source.evaluate::<Length>() {
                ReadValue::Value(value) => ReadValue::Value(StyleValue::Length(value)),
                ReadValue::Fault(fault) => ReadValue::Fault(fault),
            },
            BindingType::Opacity => match self.source.evaluate::<Opacity>() {
                ReadValue::Value(value) => ReadValue::Value(StyleValue::Opacity(value.value())),
                ReadValue::Fault(fault) => ReadValue::Fault(fault),
            },
            _ => unreachable!("a style binding is color, length or opacity"),
        })
    }

    pub(in crate::runtime) fn mark_fault(
        &self,
        state: &mut State,
        tree: TreeKey,
        fault: ReadFault,
    ) {
        match self.value_type {
            BindingType::Color => {
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<Color>(self.binding)
                {
                    slot.fault = Some(fault);
                }
            }
            BindingType::Length => {
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<Length>(self.binding)
                {
                    slot.fault = Some(fault);
                }
            }
            BindingType::Opacity => {
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<Opacity>(self.binding)
                {
                    slot.fault = Some(fault);
                }
            }
            _ => unreachable!("a style binding is color, length or opacity"),
        }
    }

    /// 写回求值结果；返回可见样式是否变化。
    pub(in crate::runtime) fn commit_value(
        &self,
        state: &mut State,
        tree: TreeKey,
        node: NodeRef,
        next: StyleValue,
    ) -> bool {
        let part = BindingPart::Style(self.property);
        match next {
            StyleValue::Color(value) => {
                let old = match self.committed {
                    Some(StyleValue::Color(old)) => Some(old),
                    _ => None,
                };
                let changed = old != Some(value);
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<Color>(self.binding)
                {
                    slot.fault = None;
                    slot.current = Some(value);
                }
                if changed {
                    state.record_binding_patch(tree, node, part, old, Some(value), None);
                }
                changed
            }
            StyleValue::Length(value) => {
                let old = match self.committed {
                    Some(StyleValue::Length(old)) => Some(old),
                    _ => None,
                };
                let changed = old != Some(value);
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<Length>(self.binding)
                {
                    slot.fault = None;
                    slot.current = Some(value);
                }
                if changed {
                    state.record_binding_patch(tree, node, part, old, Some(value), None);
                }
                changed
            }
            StyleValue::Opacity(value) => {
                let old = match self.committed {
                    Some(StyleValue::Opacity(old)) => Some(old),
                    _ => None,
                };
                let changed = old != Some(value);
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<Opacity>(self.binding)
                {
                    slot.fault = None;
                    slot.current = Some(Opacity::percent(value));
                }
                if changed {
                    state.record_binding_patch(
                        tree,
                        node,
                        part,
                        old.map(Opacity::percent),
                        Some(Opacity::percent(value)),
                        None,
                    );
                }
                changed
            }
            _ => unreachable!("a style binding keeps one value type"),
        }
    }
}

impl StructureStagingGuard {
    pub(in crate::runtime) fn enter() -> Self {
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
    pub(in crate::runtime) fn enter() -> Self {
        let depth = with_state(|state| {
            state.structure_write_scopes.push(None);
            state.structure_write_scopes.len()
        });
        Self { depth }
    }

    /// 取走本作用域记录的第一个写入拒绝；没有标记时返回 `None`。
    pub(in crate::runtime) fn take(&self) -> Option<MountError> {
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
    pub(in crate::runtime) fn discard(&self) {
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
    pub(in crate::runtime) fn take(id: usize) -> Self {
        let (aux, attrs, styles) = with_state(|state| {
            let aux = state.element_aux(id);
            let attrs = std::mem::take(state.nodes.attrs_mut(aux.attrs));
            let styles = std::mem::take(state.nodes.inline_styles_mut(aux.inline_styles));
            (aux, attrs, styles)
        });
        Self {
            id,
            aux,
            attrs: Some(attrs),
            styles: Some(styles),
        }
    }

    pub(in crate::runtime) fn attrs(&self) -> &[MountedAttr] {
        self.attrs.as_deref().expect("element attrs are taken")
    }

    pub(in crate::runtime) fn styles(&self) -> &[MountedInlineStyle] {
        self.styles.as_deref().expect("element styles are taken")
    }

    pub(in crate::runtime) fn take_attrs(&mut self) -> Vec<MountedAttr> {
        self.attrs.take().expect("element attrs are taken")
    }

    pub(in crate::runtime) fn take_styles(&mut self) -> Vec<MountedInlineStyle> {
        self.styles.take().expect("element styles are taken")
    }
}

impl Drop for ElementScratchGuard {
    fn drop(&mut self) {
        if self.attrs.is_none() && self.styles.is_none() {
            return;
        }
        with_state(|state| {
            if state.element_aux_opt(self.id) != Some(self.aux) {
                return;
            }
            if let Some(attrs) = self.attrs.take() {
                *state.nodes.attrs_mut(self.aux.attrs) = attrs;
            }
            if let Some(styles) = self.styles.take() {
                *state.nodes.inline_styles_mut(self.aux.inline_styles) = styles;
            }
        });
    }
}

impl ShowPayloadGuard {
    pub(in crate::runtime) fn data_mut(&mut self) -> &mut ShowData {
        self.data.as_mut().expect("the Show payload is taken")
    }
}

impl Drop for ShowPayloadGuard {
    fn drop(&mut self) {
        if let Some(data) = self.data.take() {
            with_state(|state| state.nodes.put_show(self.payload, data));
        }
    }
}

impl ForPayloadGuard {
    pub(in crate::runtime) fn data_mut(&mut self) -> &mut ForData {
        self.data.as_mut().expect("the For payload is taken")
    }
}

impl Drop for ForPayloadGuard {
    fn drop(&mut self) {
        if let Some(data) = self.data.take() {
            with_state(|state| state.nodes.put_for(self.payload, data));
        }
    }
}

impl ChildrenGuard {
    pub(in crate::runtime) fn take(owner: ChildrenOwner) -> Self {
        let children = with_state(|state| match owner {
            ChildrenOwner::Element(id) => std::mem::take(&mut state.elements[id].children),
            ChildrenOwner::Component(id) => std::mem::take(&mut state.components[id].children),
        });
        Self {
            owner,
            children: Some(children),
        }
    }

    pub(in crate::runtime) fn children_mut(&mut self) -> &mut Vec<MountedNode> {
        self.children.as_mut().expect("children are taken")
    }

    pub(in crate::runtime) fn restore(mut self) {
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
