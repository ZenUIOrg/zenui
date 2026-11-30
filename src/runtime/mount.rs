//! runtime `mount` 子模块。
//!
//! 挂载与结构刷新：mount plan/node、组件/Show/For 挂载、值/文本/属性刷新、
//! 释放节点与行。

use super::input::*;
use super::observe::*;
use super::state::*;
use super::turn::*;
use super::*;

impl State {
    /// 标记当前正在挂载/刷新的树；没有树上下文时无操作。
    pub(super) fn mark_building_tree_changed(&mut self) {
        if let Some(key) = self.building_tree {
            self.mark_tree_changed(key);
        }
    }

    /// 开启一个新的刷新轮次；同一 binding 每轮最多求值一次。
    pub(super) fn bump_refresh_round(&mut self) {
        self.refresh_round = self.refresh_round.wrapping_add(1);
    }

    /// 记录拟议结构的起点；被拒绝时用 [`State::rollback_speculation`] 还原。
    pub(super) fn mark_speculation(&self) -> SpeculationMark {
        let tree = self.building_tree;
        SpeculationMark {
            patches: self.binding_patches.mark(),
            tree,
            was_dirty: tree.is_some_and(|key| self.dirty_trees.contains(&key)),
        }
    }

    /// 丢弃拟议结构记录的补丁；没有其他变化时同时撤销它的 dirty 标记。
    pub(super) fn rollback_speculation(&mut self, mark: SpeculationMark) {
        self.binding_patches.rollback(mark.patches);
        if let Some(tree) = mark.tree
            && !mark.was_dirty
        {
            self.dirty_trees.remove(&tree);
        }
    }

    /// 标记一次被写入门拒绝的写入；返回是否归类为结构写入。
    ///
    /// 结构 staging 作用域内（Show/For 的 factory、`mount_plan` 与分支预
    /// 刷新）以及刷新期 `Phase::Binding` 中的写入属于结构写入。staging
    /// 期间只读作用域里的写入同样让拟议结构失败：`Signal::with` 只限制
    /// 写入时机，不能把拒绝降级成事后 `Reactive(Context)`/`Write(Context)`
    /// 错误并放过已经构造好的结构。staging 之外，只读作用域仍只是普通的
    /// context fault；cleanup 的拒绝在任何情况下都不是结构写入。
    ///
    /// 结构写入只记录这里，不再同时写 `fault`/`write_error`：调用方会把
    /// 它转成 [`TurnError::StructureWriteRejected`]，同一写入无需再以
    /// Context 错误重复报告。
    ///
    /// 标记写进当前最内层的拟议结构作用域；没有作用域时写进 turn 级的
    /// `structure_write`。作用域归属让嵌套拒绝只消费自己求值期间的标记。
    pub(crate) fn note_rejected_write(&mut self, operation: &'static str) -> bool {
        if self.disposing > 0 {
            return false;
        }
        if self.structure_staging > 0 {
            self.record_structure_write(operation);
            return true;
        }
        if self.read_only > 0 {
            return false;
        }
        if self.phase == Phase::Binding {
            self.record_structure_write(operation);
            return true;
        }
        false
    }

    pub(super) fn record_structure_write(&mut self, operation: &'static str) {
        match self.structure_write_scopes.last_mut() {
            Some(frame) => {
                frame.get_or_insert(operation);
            }
            None => {
                self.structure_write.get_or_insert(operation);
            }
        }
    }

    /// 取走 turn 级的结构写入标记（不在任何拟议结构作用域内）。
    ///
    /// 标记由写入门单独维护；其它操作留下的 `fault`/`write_error` 保持
    /// 原样，避免把同一 staging 作用域里的另一个 typed 错误一并吞掉。
    pub(super) fn take_structure_write(&mut self) -> Option<MountError> {
        let operation = self.structure_write.take()?;
        Some(MountError::StructureWriteRejected { operation })
    }

    /// 暂存一个已经取走 `fault`/`write_error`/`creation_error` 的 typed 失败。
    ///
    /// 记录带上当前 turn 的 epoch：活动 turn 收尾（普通 turn 的
    /// [`Runtime::drain_turn_state`] 或 Delivery 批次的
    /// [`State::finish_delivery_turn`]）消费属于自己的记录；不在 turn 内
    /// （公开刷新）的记录 epoch 为 0，留给下一次普通 turn。错误已经
    /// 从全局旁路取走，不能因为某条通道不收就留在 `fault`/`write_error`
    /// 里，让之后无关的操作误领。
    pub(crate) fn record_pending_mount_error(&mut self, error: MountError) {
        let epoch = self.current_turn_epoch();
        self.turn.pending_errors.push(PendingError {
            epoch,
            result: PendingResult::Mount(error),
        });
    }

    /// 暂存一个不属于当前 turn 的 typed 失败（epoch 0）。
    ///
    /// 用于没有报告通道、且即将结束 turn 归属的恢复步骤：记录必须留给
    /// 下一次普通 turn，不能被 [`State::end_turn_scope`] 按 epoch
    /// 一并丢弃。`record_pending_mount_error` 会带上当前 epoch，因此不适用。
    pub(crate) fn record_detached_mount_error(&mut self, error: MountError) {
        self.turn.pending_errors.push(PendingError {
            epoch: 0,
            result: PendingResult::Mount(error),
        });
    }

    /// 把本 turn 暂存的创建拒绝改成 detached 记录（epoch 0）。
    ///
    /// 失败的行窗口批次没有 `TurnReport` 通道：首错经
    /// [`WindowError::Mount`] 返回，其余本 turn 记录随
    /// [`State::end_turn_scope`] 结束归属。创建拒绝是应用契约违反，不能
    /// 随恢复步骤丢弃；它留给下一次普通 turn。同一批次的其它本 turn
    /// 记录（handler 错误、Context/Write 失败、排队 Intent）仍按被放弃
    /// turn 的规则结束，不在这里改写。
    pub(crate) fn detach_pending_creations(&mut self) {
        if !self.turn.active {
            return;
        }
        let epoch = self.turn.epoch;
        for pending in &mut self.turn.pending_errors {
            if pending.epoch == epoch
                && matches!(
                    pending.result,
                    PendingResult::Mount(MountError::Creation(_))
                )
            {
                pending.epoch = 0;
            }
        }
    }
}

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
            BindingType::Bool => table.bool_current(binding).map(AttrCurrent::Bool),
            _ => unreachable!("an attribute binding is text or bool"),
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
            BindingType::Bool => match self.source.evaluate::<bool>() {
                ReadValue::Value(value) => ReadValue::Value(AttrCurrent::Bool(value)),
                ReadValue::Fault(fault) => ReadValue::Fault(fault),
            },
            _ => unreachable!("an attribute binding is text or bool"),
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
            BindingType::Bool => {
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<bool>(self.binding)
                {
                    slot.fault = Some(fault);
                }
            }
            _ => unreachable!("an attribute binding is text or bool"),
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
            _ => unreachable!("an attribute binding keeps one value type"),
        }
    }
}

impl StylePlan {
    pub(super) fn describe(table: &BindingTable, property: Property, binding: BindingRef) -> Self {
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

    pub(super) fn evaluate(&self) -> Option<ReadValue<StyleValue>> {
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

    pub(super) fn mark_fault(&self, state: &mut State, tree: TreeKey, fault: ReadFault) {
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
    pub(super) fn commit_value(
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

/// `row_height × rows` 保持单位不变；定点乘法饱和，极端行数不会回绕。
pub(super) fn rows_height(row_height: Length, rows: usize) -> Length {
    let factor = i64::try_from(rows).unwrap_or(i64::MAX);
    let fixed = i64::from(row_height.fixed())
        .saturating_mul(factor)
        .clamp(i64::from(i32::MIN), i64::from(i32::MAX));
    Length::from_fixed(fixed as i32, row_height.unit())
}

/// 为窗口化 For 创建上下两个零高 spacer；高度由每次刷新按窗口更新。
///
/// spacer 是运行时自有的合成绑定：挂载时写入静态 `role` 与高度，之后高度由
/// [`set_spacer_height`] 作为结构几何更新直接写回槽位。
pub(super) fn ensure_spacers(
    state: &mut State,
    owner: u32,
    parent: Option<NodeRef>,
) -> (usize, usize) {
    let tree = state.building_tree_key();
    let mut make = || {
        let slot = state.reserve_element(owner);
        let id = state.mint_element_node(slot, owner, parent);
        let (role_part, role, height_part, height) = {
            let table = state.nodes.binding_table_mut(tree);
            (
                table.part_id(BindingPart::Attr("role")),
                table.insert::<String>(ReadSlot::Static, Some(String::from("spacer")), None),
                table.part_id(BindingPart::Style(Property::Height)),
                table.insert::<Length>(ReadSlot::Static, Some(Length::px(0.0)), None),
            )
        };
        let aux = state.nodes.reserve_element_aux(AuxSeed {
            attrs: vec![MountedAttr {
                name: "role",
                binding: role,
            }],
            class_styles: &[],
            inline_styles: vec![MountedInlineStyle {
                property: Property::Height,
                binding: height,
            }],
            events: Vec::new(),
            edit: LocalState::None,
            semantics: SnapshotSemantics::new(false, SnapshotActions::default()),
        });
        {
            let list = state.nodes.binding_list_mut(aux.bindings);
            debug_assert!(list.insert(role_part, role).is_none());
            debug_assert!(list.insert(height_part, height).is_none());
        }
        let tag = state.nodes.intern_tag("view");
        state.nodes.place_element_data(
            slot,
            ElementData {
                tag,
                flags: ElementFlags::NONE,
                owner,
                aux,
            },
        );
        state.place_element(
            slot,
            MountedElement {
                id,
                children: Vec::new(),
            },
        );
        slot
    };
    (make(), make())
}

/// 更新 spacer 的已提交高度；数量和单位一起保留，em 在场景里按最终字号解析。
pub(super) fn set_spacer_height(state: &mut State, spacer: usize, rows: usize, row_height: Length) {
    let height = rows_height(row_height, rows);
    let Some(binding) = state
        .element_inline_styles(spacer)
        .iter()
        .find(|style| style.property == Property::Height)
        .map(|style| style.binding)
    else {
        return;
    };
    let Some(tree) = state.element_tree(spacer) else {
        return;
    };
    let (changed, old) = {
        let Some(slot) = state
            .nodes
            .binding_table_mut(tree)
            .slot_mut::<Length>(binding)
        else {
            return;
        };
        let changed = slot.current != Some(height);
        let old = slot.current;
        slot.current = Some(height);
        slot.fault = None;
        (changed, old)
    };
    if changed {
        let node = state.elements[spacer].id.node();
        state.record_binding_patch(
            tree,
            node,
            BindingPart::Style(Property::Height),
            old,
            Some(height),
            None,
        );
        state.mark_element_changed(spacer);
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
    pub(super) fn new(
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

    pub(super) fn nodes(&mut self) -> &mut Vec<MountedNode> {
        &mut self
            .tree
            .as_mut()
            .expect("tree refresh guard owns the tree")
            .nodes
    }

    pub(super) fn restore(mut self) {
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

    pub(super) fn attrs(&self) -> &[MountedAttr] {
        self.attrs.as_deref().expect("element attrs are taken")
    }

    pub(super) fn styles(&self) -> &[MountedInlineStyle] {
        self.styles.as_deref().expect("element styles are taken")
    }

    pub(super) fn take_attrs(&mut self) -> Vec<MountedAttr> {
        self.attrs.take().expect("element attrs are taken")
    }

    pub(super) fn take_styles(&mut self) -> Vec<MountedInlineStyle> {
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
    pub(super) fn data_mut(&mut self) -> &mut ShowData {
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
    pub(super) fn data_mut(&mut self) -> &mut ForData {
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

impl Runtime {
    /// 在任何窗口 factory 运行前运行一次应用级 setup，返回值由窗口 factory 捕获。
    ///
    /// setup 中的 Signal、Memo 与 Store 归属于应用 owner；窗口关闭不会释放它们。
    /// setup 在 `Phase::Setup` 中运行，不是事件/交付写入阶段：`Transaction::finish`
    /// 这类 Store 事务会以 `Write(Context { phase: Setup })` 拒绝（即使忽略
    /// 返回值也会让 setup 失败）。需要写入模型时把工作放到事件处理器或任务
    /// continuation 里。setup 只成功运行一次；失败时只回滚**本次 setup 新登记**
    /// 到应用 owner 的资源与 cleanup，可以重试。调用方在 setup 之前经
    /// `signal_in(app_owner(), …)`/`memo_in` 创建的应用级资源不属于这次尝试，
    /// 失败后仍然存活且可读（见 [`Runtime::app_owner`]）。
    /// 失败的回滚 cleanup 若违反契约，不替换本次失败的错误：契约违反随失败
    /// 一起被消费，不留给之后的 turn/quit；cleanup 自身的 panic 仍记为开发
    /// 诊断。应用级 setup 之后不能再调用 [`Runtime::mount`]。
    pub fn setup<R>(&mut self, setup: impl FnOnce() -> R) -> Result<R, MountError> {
        {
            let state = self.state.borrow();
            if state.app_setup {
                return Err(MountError::Setup("application setup already ran"));
            }
            if state.runtime_started() {
                return Err(MountError::Setup(
                    "application setup must run before any window factory",
                ));
            }
        }
        // 失败的 setup 只撤销本次操作追加的暂存记录；更早的记录不能因为
        // 一次失败被静默丢弃（与 mount/abort_open 的收尾一致）。
        let pending_mark = self.state.borrow().turn.pending_errors.len();
        let state = self.state.clone();
        let result = context::install(&state, || {
            with_state(|state| {
                state.fault = None;
                state.write_error = None;
                state.creation_error = None;
            });
            // 只回滚本次 setup 新登记到应用 owner 的资源；调用方在 setup 之前
            // 经 `signal_in(app_owner(), …)` 创建的应用级资源不属于这次尝试。
            let resource_mark = with_state(|state| state.owner_resource_mark(0));
            let cleanup_mark = with_state(|state| state.owner_cleanup_mark(0));
            let outcome = with_owner(0, || {
                let _phase = PhaseGuard::enter(Phase::Setup);
                catch_panic(setup)
            });
            let value = match outcome {
                Ok(value) => value,
                Err(panic) => {
                    with_state(|state| {
                        state.release_root_resources_since(resource_mark, cleanup_mark);
                        // setup 的 panic 没有报告可以交付并发错误；取走并清掉，
                        // 不能把它们留给之后无关的 turn/flush。
                        state.fault = None;
                        state.write_error = None;
                        state.creation_error = None;
                    });
                    return Err(MountError::Panic(panic));
                }
            };
            if let Some(fault) = with_state(|state| state.fault.take()) {
                with_state(|state| state.release_root_resources_since(resource_mark, cleanup_mark));
                return Err(State::context_error(fault));
            }
            // setup 中首次读取的 memo 仍在 Memo 阶段计算；隐式创建被拒绝时
            // 不能静默返回死哨兵：按挂载失败撤销本次 setup 的应用资源。
            if let Some(error) = with_state(|state| state.creation_error.take()) {
                with_state(|state| state.release_root_resources_since(resource_mark, cleanup_mark));
                return Err(MountError::Creation(error));
            }
            if let Some(error) = with_state(|state| state.write_error.take()) {
                with_state(|state| state.release_root_resources_since(resource_mark, cleanup_mark));
                return Err(MountError::Write(error));
            }
            with_state(|state| state.app_setup = true);
            Ok(value)
        });
        if result.is_err() {
            // 失败的 setup 没有 turn 报告可以交付旁路错误。回滚 cleanup 在
            // `with_state` 结尾的释放批次里运行，可能新记下契约违反；这些
            // 记录必须在这里、drain 之后取走，不能冒充之后某个干净
            // turn/quit 的 cleanup 失败。失败操作自己的错误优先——回滚是它的
            // 内部副作用，契约违反不在 setup 调用点额外上浮（与 mount 和
            // abort_open 的收尾规则一致），panic 仍以开发诊断保留。
            let mut state = self.state.borrow_mut();
            state.fault = None;
            state.write_error = None;
            state.creation_error = None;
            state.structure_write = None;
            state.structure_write_scopes.clear();
            state.refresh_errors.clear();
            state.turn.pending_errors.truncate(pending_mark);
        }
        result
    }

    /// 挂载无窗口的根界面；factory 与组件 setup 在 `Phase::Setup` 中运行。
    ///
    /// 根 factory 中隐式创建的 Signal/Memo 归属于应用 owner（slot 0）。失败
    /// 的挂载只回滚**本次尝试**新登记的资源：调用方此前经
    /// `signal_in(app_owner(), …)` 创建的应用级资源保留并仍可读，owner 保持
    /// 存活，可以修正 factory 后重试。失败的根挂载还会丢弃未提交的绑定表和
    /// 已释放 Store 的读取器条目。
    pub fn mount(
        &mut self,
        root: impl FnOnce() -> MountResult<MountPlan> + 'static,
    ) -> Result<(), MountError> {
        if self.state.borrow().app_setup {
            return Err(MountError::Setup(
                "cannot mount a headless root after application setup",
            ));
        }
        if !self.state.borrow().trees.is_empty() {
            return Err(MountError::Component("root is already mounted"));
        }
        // 失败只丢弃本操作新建的暂存记录；更早的非 turn 刷新暂存项必须保留。
        let pending_mark = self.state.borrow().turn.pending_errors.len();
        let state = self.state.clone();
        let result = context::install(&state, || {
            // 失败的挂载把本 turn 已经记录的结构/值补丁一并回滚，不能把
            // 已释放节点的补丁留给后续消费者。
            let patch_mark = with_state(|state| state.binding_patches.mark());
            with_state(|state| {
                state.fault = None;
                state.write_error = None;
                state.creation_error = None;
            });
            // 只回滚这次挂载新登记到 owner 0 的资源；调用方此前经
            // `signal_in(app_owner(), …)` 创建的应用级资源必须保留。
            let resource_mark = with_state(|state| state.owner_resource_mark(0));
            let cleanup_mark = with_state(|state| state.owner_cleanup_mark(0));
            let plan = match with_owner(0, || {
                // 根挂载与组件 setup 一样是挂载期；隐式创建只在这里与结构刷新中合法。
                let _phase = PhaseGuard::enter(Phase::Setup);
                catch_panic(root)
            }) {
                Ok(Ok(plan)) => plan,
                Ok(Err(error)) => {
                    with_state(|state| {
                        state.binding_patches.rollback(patch_mark);
                        state.release_root_resources_since(resource_mark, cleanup_mark);
                    });
                    return Err(error);
                }
                Err(panic) => {
                    with_state(|state| {
                        state.binding_patches.rollback(patch_mark);
                        state.release_root_resources_since(resource_mark, cleanup_mark);
                        state.fault = None;
                        state.write_error = None;
                        state.creation_error = None;
                    });
                    return Err(MountError::Panic(panic));
                }
            };
            let mut tree =
                match with_tree_context(TreeSlot::Root, || self.mount_plan(plan, 0, None)) {
                    Ok(tree) => tree,
                    Err(error) => {
                        with_state(|state| {
                            state.binding_patches.rollback(patch_mark);
                            state.release_root_resources_since(resource_mark, cleanup_mark);
                        });
                        return Err(error);
                    }
                };
            if let Some(fault) = with_state(|state| state.fault.take()) {
                self.release_nodes(&mut tree);
                with_state(|state| {
                    state.binding_patches.rollback(patch_mark);
                    // 根 factory 的 signal/memo 挂在 owner 0 上；失败的挂载
                    // 只释放本次尝试创建的部分，同时丢弃未提交的根绑定表。
                    state.release_root_resources_since(resource_mark, cleanup_mark);
                });
                return Err(State::context_error(fault));
            }
            with_state(|state| {
                state.put_tree(
                    TreeSlot::Root,
                    MountedTree {
                        nodes: tree,
                        owner: 0,
                        focused: None,
                        focused_id: None,
                        focused_tag: None,
                        settle_before: None,
                        revision: 0,
                        snapshot: RefCell::new(None),
                        published: RefCell::new(None),
                        committed: None,
                    },
                );
                state.mark_tree_changed(TreeSlot::Root);
                state.phase = Phase::Idle;
            });
            if let Err(error) = self.refresh_internal() {
                // 首次刷新失败：根界面并未成功挂载，撤销这次提交，释放
                // 它的节点、绑定表和 owner 0 资源，允许调用方重新 mount。
                let nodes =
                    with_state(|state| state.trees.remove(&TreeSlot::Root).map(|tree| tree.nodes));
                if let Some(mut nodes) = nodes {
                    self.release_nodes(&mut nodes);
                }
                with_state(|state| {
                    state.binding_patches.rollback(patch_mark);
                    state.release_root_resources_since(resource_mark, cleanup_mark);
                    state.dirty_trees.remove(&TreeSlot::Root);
                    state.changed_trees.remove(&TreeSlot::Root);
                    state.phase = Phase::Idle;
                });
                return Err(error);
            }
            Ok(())
        });
        if result.is_err() {
            // 失败的挂载不能把工厂/结算记录的旁路错误留给下一个 turn。
            let mut state = self.state.borrow_mut();
            state.fault = None;
            state.write_error = None;
            state.creation_error = None;
            state.structure_write = None;
            state.structure_write_scopes.clear();
            state.refresh_errors.clear();
            // 只撤销本次失败挂载记录的暂存错误；更早的非 turn 刷新暂存项
            // 属于另一次操作，不能因为这次挂载失败被静默丢弃。
            state.turn.pending_errors.truncate(pending_mark);
        }
        result
    }

    /// 批量声明窗口化 `For` 的挂载窗口，一个原子结构 turn。
    ///
    /// `bands` 的每个键来自快照的 [`SnapshotRowBand::key`]，窗口目标由宿主从
    /// 行带几何和滚动偏移换算。批量先整体校验：任一行带不属于该窗口的已
    /// 提交树、不是声明了 `row-height` 的行带（[`WindowError::Stale`]），或
    /// 同一个行带出现两次（[`WindowError::DuplicateRowBand`]）时，整批请求
    /// 都不应用。
    ///
    /// 返回报告的 [`TurnReport::changed`] 为真当且仅当本 turn 推进了窗口树
    /// 的呈现版本：有行挂载/卸载、spacer 高度变化、焦点被清除或值绑定变化。
    /// 空批次和与当前请求完全相同的批次不刷新，返回 `changed == false`。
    ///
    /// 结构 turn 里任一行工厂失败时，本批改变过的请求全部回滚到调用前的
    /// 窗口；已经提交过窗口的行带逐个再刷新一次，把行搬回旧窗口。旧行本身
    /// 也挂不回去（同一个工厂故障持续）时，该行带的请求改为描述实际提交的
    /// 窗口，下一次普通刷新不会把行搬到宿主没有请求过的地方。错误以
    /// [`WindowError::Mount`] 返回，树保持最后一次可提交的结构，宿主可以
    /// 重试同一个批次。
    pub fn set_row_windows(
        &mut self,
        window: WindowCtx,
        bands: &[(u64, RowWindow)],
    ) -> Result<TurnReport, WindowError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(WindowError::WrongRuntime);
        }
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(WindowError::Stale);
            }
            // 隐藏窗口与关闭挂起窗口不接受结构输入：隐藏/挂起期间卸载焦点
            // 行会销毁必须保留的本地编辑状态。
            if !with_state(|state| state.window_is_visible(window.key)) {
                return Err(WindowError::Hidden);
            }
            if with_state(|state| state.close_epochs.contains_key(window.key)) {
                return Err(WindowError::Suspended);
            }
            let key = TreeSlot::Window(window.key);
            // 1) 预校验全部行带：任何一条失败都不应用任何请求。活行带集合
            // 每次 turn 只遍历树一次，批量大小不影响校验成本。
            let live = with_state(|state| state.tree_band_keys(key));
            let mut seen = BTreeSet::new();
            for (band, _) in bands {
                if !seen.insert(*band) {
                    return Err(WindowError::DuplicateRowBand);
                }
                if !live.contains(band) {
                    return Err(WindowError::Stale);
                }
            }
            // 2) 只记录与当前请求不同的行带；请求本身不改 revision，只有
            // 刷新真的改变了呈现（行挂载/卸载、spacer 高度、值绑定）才由
            // 刷新路径标记 dirty。
            let mut changed_bands = BTreeSet::new();
            let mut previous = Vec::new();
            for (band, request) in bands {
                let current = with_state(|state| state.row_windows.get(band).copied());
                if current == Some(*request) {
                    continue;
                }
                changed_bands.insert(*band);
                previous.push((*band, current));
                with_state(|state| {
                    state.row_windows.insert(*band, *request);
                });
            }
            if changed_bands.is_empty() {
                return Ok(TurnReport::default());
            }
            // 3) 一个求值轮次消费整批请求。批标记只在这段调用内存活：
            // refresh_for 据此记录哪些行带已经提交，调用结束即清零。
            // 行窗口请求没有响应式来源；显式标脏对应的 For 触发。
            for band in &changed_bands {
                let payload = with_state(|state| state.for_payload_for_band(key, *band));
                if let Some(payload) = payload {
                    let node = with_state(|state| state.nodes.for_node(payload).node);
                    if let Some(tree_key) = with_state(|state| state.nodes.tree_of(node)) {
                        with_state(|state| state.mark_structure_node_dirty(tree_key, node));
                    }
                }
            }
            with_state(|state| {
                state.bump_refresh_round();
                state.row_window_batch = Some(RowWindowBatch {
                    bands: changed_bands,
                    applied: BTreeSet::new(),
                });
            });
            // 结构 turn 也需要 turn 作用域：绑定读取失败、cleanup panic 与
            // 多树 flush 的其余失败属于返回的报告，而不是留到下一次公开
            // 刷新才出现。
            //
            // 它同时是一个独立的 flush：fault 去重集合从空开始，并在本
            // turn 结算后取走。宿主滚动时每个帧都调用这里，沿用上一帧的
            // 集合会让同一 fault 在第二帧被当成重复而静默丢失。
            //
            // 本轮直接调用刷新路径而不是 `refresh_internal`，必须自己进入
            // `FlushScope`：工厂/memo 在结构阶段发起的 Store 写入不是处理器
            // 对文本编辑的响应。否则它们按 `in_flush = false` 记录，下一个
            // `begin_turn` 之前（同一 turn）的 `Runtime::refresh()` 会把它
            // 当成处理器写入推进编辑器尝试代数。
            let flush_pending = Rc::clone(&state.borrow().pending);
            let _flush_scope = FlushScope::enter(&flush_pending);
            with_state(|state| {
                state.read_faults.clear();
                state.begin_turn();
            });
            let result = self.refresh_tree_once(key);
            let batch = with_state(|state| state.row_window_batch.take());
            let batch = batch.unwrap_or_default();
            match result {
                Ok(changed) => {
                    let mut report = TurnReport {
                        changed,
                        ..TurnReport::default()
                    };
                    self.drain_turn_state(&mut report);
                    self.drain_structure_turn_faults(&mut report);
                    Ok(report)
                }
                Err(error) => {
                    // 失败批次没有 TurnReport 通道（第一棵树的错误经
                    // WindowError::Mount 返回）。树刷新已经取走并暂存的创建
                    // 拒绝是应用契约违反，不能随被放弃的 turn 丢弃；先把它
                    // 转成 detached 记录，交给下一次普通 turn。修复步骤
                    // 自己产生的次要创建拒绝由 `refresh_values_once` 直接按
                    // detached 记录，不会落进这次改写。
                    with_state(State::detach_pending_creations);
                    // 原子回滚：恢复本批改变过的全部请求。行带已随 owner
                    // 释放时请求一并丢弃（它的 For 已不在树里），不能把
                    // 请求复活成没有归属的映射。
                    with_state(|state| {
                        for (band, previous) in previous {
                            if !state.tree_has_band(key, band) {
                                state.row_windows.remove(&band);
                                continue;
                            }
                            match previous {
                                Some(request) => {
                                    state.row_windows.insert(band, request);
                                }
                                None => {
                                    state.row_windows.remove(&band);
                                }
                            }
                        }
                    });
                    if !batch.applied.is_empty() {
                        // 失败前已有行带提交了新窗口：逐个把已提交的行带
                        // 刷回恢复后的旧请求。只刷新这些 For，不重跑整棵树，
                        // 避免再次撞上失败行或无关兄弟节点的错误。修复仍是
                        // 结构阶段：新行必须挂到本窗口的树，而不是根树。
                        let (previous_phase, previous_tree) = with_state(|state| {
                            let previous = (state.phase, state.building_tree);
                            // 修复刷新必须和完整刷新一样带上焦点身份：旧请求
                            // 可能只靠一行 grace 保留焦点行，去掉 grace 会把
                            // 它在回滚时卸载。
                            let focused = state.tree(key).and_then(|tree| tree.focused);
                            let focused_id = state.tree(key).and_then(|tree| tree.focused_id);
                            state.refresh_focus = focused;
                            state.refresh_focus_id = focused.zip(focused_id).map(|(_, id)| id);
                            state.phase = Phase::Binding;
                            state.building_tree = Some(key);
                            previous
                        });
                        for band in batch.applied {
                            // 每个行带一个新求值轮次：另一个行带的修复刷新
                            // 可能已经通过嵌套结构消费过这个 For，并把它的
                            // `structure_round` 记成当前轮；不换轮次会让本轮
                            // 自己的修复被跳过，请求与已提交窗口就此分叉。
                            with_state(State::bump_refresh_round);
                            let Some(payload) =
                                with_state(|state| state.for_payload_for_band(key, band))
                            else {
                                continue;
                            };
                            // 修复会求值用户结构（Show/嵌套 For 的触发）；
                            // 与完整刷新一样包在 panic 边界里，毒化 memo 等
                            // 用户代码不能穿过公开入口。修复失败按“旧结构
                            // 不可表示”处理。
                            let repaired = catch_panic(std::panic::AssertUnwindSafe(|| {
                                self.refresh_for(payload)
                            }));
                            if matches!(repaired, Ok(Ok(()))) {
                                continue;
                            }
                            // 旧行也挂不回去时，旧结构已经不可表示。让请求
                            // 映射描述实际提交的窗口，避免下一次普通刷新把
                            // 行悄悄搬到宿主没请求过的地方；原始错误仍然
                            // 返回给调用方。窗口跨度取最近提交的有效 count，
                            // 不能取 `order.len()`：静态行集里已删除的行不
                            // 挂载，但仍在窗口跨度内。
                            let committed = with_state(|state| {
                                let payload = state.for_payload_for_band(key, band)?;
                                let for_node = state.nodes.for_node(payload);
                                Some((for_node.first_row, for_node.window_count))
                            });
                            if let Some((first, count)) = committed {
                                with_state(|state| {
                                    state.row_windows.insert(band, RowWindow::new(first, count));
                                });
                            }
                        }
                        // 修复重挂的行没有已提交的绑定值；补一次值阶段，
                        // 动态文本与属性不会在失败帧后呈现为空。修复是失败
                        // 批次的恢复步骤，读失败不重复报告；但隐式创建拒绝
                        // 是应用契约违反，不能随恢复步骤丢弃——主错误是
                        // Creation 时在这里转成 detached；作为次要错误被
                        // `refresh_values_once` 暂存的 Creation 由它自己按
                        // detached 记录（同样留给下一次普通 turn）。
                        if let Err(MountError::Creation(error)) = self.refresh_values_once(key) {
                            with_state(|state| {
                                state.record_detached_mount_error(MountError::Creation(error));
                            });
                        }
                        with_state(|state| {
                            state.commit_tree_revision(key);
                            state.phase = previous_phase;
                            state.building_tree = previous_tree;
                            // 修复是失败 turn 的恢复步骤；它产生的读失败与
                            // 焦点丢弃不留给下一次普通刷新重复报告。
                            state.fault = None;
                            state.refresh_focus = None;
                            state.refresh_focus_id = None;
                            state.window_focus_dropped = None;
                        });
                    }
                    // 失败批次没有 TurnReport 通道（第一棵树的错误经
                    // WindowError::Mount 返回）；结束 turn 归属，不能把本批
                    // 的读失败/cleanup panic 留给下一次无关刷新。fault 集合
                    // 同样取走：这个 flush 已经结束，下一次刷新重新收集。
                    with_state(State::end_turn_scope);
                    with_state(|state| state.read_faults.clear());
                    Err(WindowError::Mount(error))
                }
            }
        })
    }

    /// [`Runtime::set_row_windows`] 的单带便捷形式；语义相同。
    ///
    /// `band` 来自快照的 [`SnapshotRowBand::key`]，`first`/`count` 是从行带
    /// 几何和滚动偏移换算出的目标区间。
    pub fn set_row_window(
        &mut self,
        window: WindowCtx,
        band: u64,
        first: usize,
        count: usize,
    ) -> Result<TurnReport, WindowError> {
        self.set_row_windows(window, &[(band, RowWindow::new(first, count))])
    }

    /// 把修复值刷新里的次要创建拒绝记成 detached（epoch 0）。
    ///
    /// [`Runtime::refresh_values_once`] 只被失败行窗口批次的恢复步骤调用：
    /// 该批次没有 `TurnReport` 通道，本 turn 记录会随
    /// [`State::end_turn_scope`] 结束归属。创建拒绝是应用契约违反，不能
    /// 随恢复步骤丢弃；主错误仍是同一轮更高优先级的 Context/Write/panic，
    /// 创建拒绝作为额外记录留给下一次普通 turn。
    pub(super) fn detach_repair_creation(&self, creation: Option<CreationError>) {
        let Some(error) = creation else {
            return;
        };
        self.state
            .borrow_mut()
            .record_detached_mount_error(MountError::Creation(error));
    }

    pub(super) fn mount_plan(
        &mut self,
        plan: MountPlan,
        parent: u32,
        parent_node: Option<NodeRef>,
    ) -> Result<Vec<MountedNode>, MountError> {
        // 初始挂载在 Idle 阶段构建；Children/For/Show factory 与组件 setup 一样
        // 以挂载期阶段运行，隐式 Signal/Memo 创建才按同一规则接受。
        // 结构刷新已经处于 Binding，保持原阶段。
        let ambient = with_state(|state| state.phase);
        let _phase = (ambient == Phase::Idle).then(|| PhaseGuard::enter(Phase::Setup));
        let plan_nodes = plan.into_nodes();
        let mut nodes = Vec::with_capacity(plan_nodes.len());
        for node in plan_nodes {
            let result = match node {
                PlanNode::Children(children) => {
                    match with_owner(parent, || catch_panic(|| children.mount())) {
                        Ok(Ok(plan)) => self.mount_plan(plan, parent, parent_node),
                        Ok(Err(error)) => Err(error),
                        Err(panic) => Err(MountError::Panic(panic)),
                    }
                }
                PlanNode::Factory(factory) => {
                    match with_owner(parent, || catch_panic(|| factory.mount())) {
                        Ok(Ok(plan)) => self.mount_plan(plan, parent, parent_node),
                        Ok(Err(error)) => Err(error),
                        Err(panic) => Err(MountError::Panic(panic)),
                    }
                }
                node => self
                    .mount_node(node, parent, parent_node)
                    .map(|node| vec![node]),
            };
            match result {
                Ok(mut mounted) => nodes.append(&mut mounted),
                Err(error) => {
                    self.release_nodes(&mut nodes);
                    return Err(error);
                }
            }
        }
        Ok(nodes)
    }

    /// 挂载期求值 Show/For 触发：memo 的 panic 属于挂载失败，不能穿过
    /// `Runtime::mount`/窗口挂载等公开入口；调用方负责释放 owner。
    pub(super) fn mount_refresh(
        &mut self,
        refresh: impl FnOnce(&mut Self) -> Result<(), MountError>,
    ) -> Result<(), MountError> {
        match catch_panic(std::panic::AssertUnwindSafe(|| refresh(self))) {
            Ok(result) => result,
            Err(panic) => Err(MountError::Panic(panic)),
        }
    }

    pub(super) fn mount_node(
        &mut self,
        node: PlanNode,
        parent: u32,
        parent_node: Option<NodeRef>,
    ) -> Result<MountedNode, MountError> {
        match node {
            PlanNode::Text(slot) => {
                let payload = with_state(|state| {
                    let tree = state.building_tree_key();
                    let node = state.register_node(NodeKindTag::Text, parent, parent_node);
                    let (binding, source) = {
                        let table = state.nodes.binding_table_mut(tree);
                        let binding = crate::node::read_into_binding(slot, table);
                        (binding, table.read_slot(binding))
                    };
                    let payload = state.nodes.reserve_text(TextData {
                        binding,
                        tree,
                        node,
                    });
                    state
                        .nodes
                        .set_payload(node, payload)
                        .expect("the text node is live");
                    if let Some(source) = source {
                        state.register_consumer(
                            tree,
                            node,
                            0,
                            source,
                            crate::node::ConsumerKind::Binding,
                        );
                    }
                    payload
                });
                Ok(MountedNode::Text(payload))
            }
            PlanNode::Children(_) | PlanNode::Factory(_) => {
                unreachable!("slots are spliced by mount_plan")
            }
            PlanNode::Element(plan) => {
                let owner = with_state(|state| state.create_owner(Some(parent)));
                let element_node = with_state(|state| {
                    state.register_node(NodeKindTag::Element, owner, parent_node)
                });
                // 同一种事件只允许一个槽；第二个槽永远不会被路由到。
                let mut event_kinds = Vec::new();
                for attr in &plan.attrs {
                    if let Attr::Event(event) = attr {
                        let kind = event_kind(event);
                        if event_kinds.contains(&kind) {
                            with_state(|state| state.dispose_owner(owner));
                            return Err(MountError::DuplicateHandler(event_kind_name(kind)));
                        }
                        event_kinds.push(kind);
                    }
                }
                let children =
                    match self.mount_plan(MountPlan::new(plan.children), owner, Some(element_node))
                    {
                        Ok(children) => children,
                        Err(error) => {
                            with_state(|state| state.dispose_owner(owner));
                            return Err(error);
                        }
                    };
                let tag = plan.tag;
                let id = with_state(|state| {
                    let tree = state.building_tree_key();
                    let mut attrs: Vec<MountedAttr> = Vec::new();
                    let mut events = Vec::new();
                    let mut bindings: Vec<(PartId, BindingRef)> = Vec::new();
                    for attr in plan.attrs {
                        match attr {
                            Attr::Value { name, value } => {
                                let (part, binding) = {
                                    let table = state.nodes.binding_table_mut(tree);
                                    let part = table.part_id(BindingPart::Attr(name));
                                    let binding = match value {
                                        AttrValue::Text(read) => {
                                            crate::node::read_into_binding(read, table)
                                        }
                                        AttrValue::Bool(read) => {
                                            crate::node::read_into_binding(read, table)
                                        }
                                    };
                                    (part, binding)
                                };
                                // 同名属性以最后一个声明为准；先归还被替换的
                                // 槽，保证元素分配的每个槽都在它的绑定列表里。
                                if let Some(index) = attrs.iter().position(|attr| attr.name == name)
                                {
                                    let replaced = attrs.remove(index);
                                    bindings.retain(|(item, _)| *item != part);
                                    state.nodes.release_binding(tree, replaced.binding);
                                }
                                attrs.push(MountedAttr { name, binding });
                                bindings.push((part, binding));
                            }
                            Attr::Event(event) => {
                                let id = state.reserve_event(event);
                                events.push(id);
                                if let Some(record) = state.owners.get_mut(&owner) {
                                    record.resources.push(Resource::Event(id));
                                }
                            }
                        }
                    }
                    let slot = state.reserve_element(owner);
                    let id = NodeId::mint(state.id, element_node);
                    state
                        .nodes
                        .set_payload(
                            element_node,
                            u32::try_from(slot).expect("node identity exhausted"),
                        )
                        .expect("the element node is live");
                    // 每次挂载（包括同 key 重挂载）都建立新的编辑 origin；
                    // 旧挂载的 Node ID 是 StaleNode，旧派发无法命中新编辑器。
                    let local = match tag {
                        "text-input" => {
                            let origin = id.generation();
                            state.push_text_trace(TextTrace::Remount { origin });
                            LocalState::TextInput(Box::new(TextEditing::new(origin)))
                        }
                        "checkbox" => LocalState::Checkbox { checked: false },
                        _ => LocalState::None,
                    };
                    let mut inline_styles: Vec<MountedInlineStyle> =
                        Vec::with_capacity(plan.inline_styles.len());
                    for InlineStyle { property, slot } in plan.inline_styles {
                        let (part, binding) = {
                            let table = state.nodes.binding_table_mut(tree);
                            let part = table.part_id(BindingPart::Style(property));
                            let binding = match slot {
                                StyleSlot::Color(read) => {
                                    crate::node::read_into_binding(read, table)
                                }
                                StyleSlot::Length(read) => {
                                    crate::node::read_into_binding(read, table)
                                }
                                StyleSlot::Opacity(read) => {
                                    crate::node::read_into_binding(read, table)
                                }
                            };
                            (part, binding)
                        };
                        // 同一 property 重复声明时最后一个生效，被替换的槽立即归还。
                        if let Some(index) = inline_styles
                            .iter()
                            .position(|style| style.property == property)
                        {
                            let replaced: MountedInlineStyle = inline_styles.remove(index);
                            bindings.retain(|(item, _)| *item != part);
                            state.nodes.release_binding(tree, replaced.binding);
                        }
                        bindings.push((part, binding));
                        inline_styles.push(MountedInlineStyle { property, binding });
                    }
                    // 文本输入的 value 绑定需要观察相等写入；其他绑定按值变化跳过。
                    let editor_bindings: Vec<BindingRef> = if tag == "text-input" {
                        attrs
                            .iter()
                            .filter(|attr| attr.name == "value")
                            .map(|attr| attr.binding)
                            .collect()
                    } else {
                        Vec::new()
                    };
                    // 显式 memo 与闭包降级的隐式 memo 都是 `ReadSlot::Memo`；
                    // 它们在 `on:input` 下无法用相等写入结算本地编辑，挂载时
                    // 按节点报告一次开发诊断。Signal/Field 有写入尝试代数，
                    // 不参与这条诊断。
                    let value_source = if tag == "text-input" {
                        attrs
                            .iter()
                            .find(|attr| attr.name == "value")
                            .and_then(|attr| {
                                let table = state.nodes.binding_table(tree)?;
                                if table.is_text(attr.binding) {
                                    table.read_slot(attr.binding)
                                } else {
                                    None
                                }
                            })
                    } else {
                        None
                    };
                    let semantics = SnapshotSemantics::new(
                        inherent_focusable(state, tag, &events),
                        actions_for_events(state, &events),
                    );
                    let aux = state.nodes.reserve_element_aux(AuxSeed {
                        attrs,
                        class_styles: plan.class_styles,
                        inline_styles,
                        events,
                        edit: local,
                        semantics,
                    });
                    // 绑定槽就位后登记消费者；列表里的 part 与绑定槽一一对应。
                    let consumer_sources: Vec<(u16, ReadSlot, crate::node::ConsumerKind)> =
                        match state.nodes.binding_table(tree) {
                            Some(table) => bindings
                                .iter()
                                .filter_map(|(part, binding)| {
                                    table.read_slot(*binding).map(|source| {
                                        let kind = if editor_bindings.contains(binding) {
                                            crate::node::ConsumerKind::Editor
                                        } else {
                                            crate::node::ConsumerKind::Binding
                                        };
                                        (part.raw(), source, kind)
                                    })
                                })
                                .collect(),
                            // 没有任何绑定（也没有 attribute/style）的元素不建表。
                            None => Vec::new(),
                        };
                    {
                        let mut replaced = Vec::new();
                        {
                            let list = state.nodes.binding_list_mut(aux.bindings);
                            for (part, binding) in bindings {
                                if let Some(old) = list.insert(part, binding) {
                                    replaced.push(old);
                                }
                            }
                        }
                        // 防御：任何替换都必须归还旧槽，不能留在表里。
                        for old in replaced {
                            state.nodes.release_binding(tree, old);
                        }
                    }
                    for (part, source, kind) in consumer_sources {
                        state.register_consumer(tree, element_node, part, source, kind);
                    }
                    // 编辑器/复选框的本地状态必须与绑定值对账一次；静态值
                    // 没有消费者边，也要在首次值阶段初始化。
                    if matches!(tag, "text-input" | "checkbox") {
                        state.mark_value_node_dirty(tree, element_node);
                    }
                    let tag_id = state.nodes.intern_tag(tag);
                    state.nodes.place_element_data(
                        slot,
                        ElementData {
                            tag: tag_id,
                            flags: ElementFlags::NONE,
                            owner,
                            aux,
                        },
                    );
                    state.place_element(slot, MountedElement { id, children });
                    // 只在挂载时记录一次；每次挂载都新建节点，刷新不会重新
                    // 发射，按值去重只是防御性措施。
                    if event_kinds.contains(&EventKind::Input)
                        && matches!(value_source, Some(ReadSlot::Memo(_)))
                    {
                        state.push_diagnostic(RuntimeDiagnostic::MemoValueBinding { node: id });
                    }
                    slot
                });
                Ok(MountedNode::Element(id))
            }
            PlanNode::Component(plan) => {
                let label = plan.label;
                let owner = with_state(|state| state.create_owner(Some(parent)));
                let component_node = with_state(|state| {
                    state.register_node(NodeKindTag::Component, owner, parent_node)
                });
                // 组件 setup 与它返回计划的展开是一个独立的拟议结构作用域：
                // setup 里的写入拒绝由组件自己的检查点消费，不会偷走外层
                // Show/For proposal 先前的标记。成功挂载后未消费的标记在
                // 作用域退出时并入父作用域，由外层发布前检查报告。
                let write_scope = StructureWriteScope::enter();
                let mounted = with_owner(owner, || {
                    let _phase = PhaseGuard::enter(Phase::Setup);
                    catch_panic(plan.mount)
                });
                // 组件 setup 在结构 staging 中运行用户代码。setup 内的写入
                // 拒绝必须先于 setup 返回值处理：`?` 传播会把同一个拒绝误报
                // 为 Reactive(Write(Context))，忽略返回值则完全丢失。用户
                // panic 仍然按 panic 报告，标记只被消费。
                let structure_write = write_scope.take();
                let fault = with_state(|state| state.fault.take());
                let plan = match mounted {
                    Ok(Ok(plan)) => match structure_write {
                        Some(error) => {
                            with_state(|state| state.dispose_owner(owner));
                            return Err(error);
                        }
                        None => plan,
                    },
                    Ok(Err(error)) => {
                        with_state(|state| state.dispose_owner(owner));
                        return Err(structure_write.unwrap_or(error));
                    }
                    Err(panic) => {
                        with_state(|state| state.dispose_owner(owner));
                        return Err(MountError::Panic(panic));
                    }
                };
                if let Some(fault) = fault {
                    with_state(|state| state.dispose_owner(owner));
                    return Err(State::context_error(fault));
                }
                let children = match self.mount_plan(plan, owner, Some(component_node)) {
                    Ok(children) => children,
                    Err(error) => {
                        // setup 返回计划后才展开的 Children/Factory 节点与嵌套
                        // setup 同样在本组件作用域里；它们失败的同一作用域里
                        // 已记录的写入拒绝优先于这个错误（panic 除外）。
                        with_state(|state| state.dispose_owner(owner));
                        return Err(structure_failure(error, write_scope.take()));
                    }
                };
                let id = with_state(|state| {
                    *state.setup_counts.entry(label).or_default() += 1;
                    let slot = state.reserve_component(owner);
                    state
                        .nodes
                        .set_payload(
                            component_node,
                            u32::try_from(slot).expect("component identity exhausted"),
                        )
                        .expect("the component node is live");
                    state.place_component(slot, MountedComponent { owner, children });
                    slot
                });
                Ok(MountedNode::Component(id))
            }
            PlanNode::Show(plan) => {
                let owner = with_state(|state| state.create_owner(Some(parent)));
                let show_node =
                    with_state(|state| state.register_node(NodeKindTag::Show, owner, parent_node));
                let payload = with_state(|state| {
                    let tree = state.building_tree_key();
                    let (when, source) = {
                        let table = state.nodes.binding_table_mut(tree);
                        let when = crate::node::read_into_binding(plan.when, table);
                        (when, table.read_slot(when))
                    };
                    if let Some(source) = source {
                        state.register_consumer(
                            tree,
                            show_node,
                            0,
                            source,
                            crate::node::ConsumerKind::Structural,
                        );
                    }
                    let payload = state.nodes.reserve_show(ShowData {
                        owner,
                        node: show_node,
                        when,
                        then: plan.then,
                        fallback: plan.fallback,
                        active: None,
                        structure_round: u64::MAX,
                        values_round: u64::MAX,
                    });
                    state
                        .nodes
                        .set_payload(show_node, payload)
                        .expect("the Show node is live");
                    payload
                });
                let speculation = with_state(|state| state.mark_speculation());
                if let Err(error) = self.mount_refresh(|state| state.refresh_show(payload)) {
                    // refresh_show 自己的拟议作用域已经按拒绝优先结算；
                    // 不能再消费外层作用域（或 turn 级）的标记，否则会把
                    // 外层先前的拒绝算到这次挂载错误上。
                    with_state(|state| {
                        state.rollback_speculation(speculation);
                        state.dispose_owner(owner);
                    });
                    return Err(error);
                }
                Ok(MountedNode::Show(payload))
            }
            PlanNode::For(plan) => {
                let owner = with_state(|state| state.create_owner(Some(parent)));
                let for_node =
                    with_state(|state| state.register_node(NodeKindTag::For, owner, parent_node));
                let band = with_state(|state| {
                    let band = state.next_row_band;
                    state.next_row_band += 1;
                    state.owner_bands.entry(owner).or_default().push(band);
                    band
                });
                let crate::view::ForPlan {
                    store,
                    rows,
                    driver,
                    row_height,
                } = plan;
                // 挂载期安装提交观察者：构造 `ForSource` 可以早于 runtime，
                // 只有真正挂载的行才需要进入 `PendingChanges`。
                if let Some((key, observer)) = current_commit_observer() {
                    driver
                        .commit_hook()
                        .set_commit_observer(key, Some(observer));
                }
                // 字段句柄按 StoreId 读取；行 factory 运行前完成注册。
                let reader = driver.store_reader();
                with_state(|state| state.register_store_reader(store, reader));
                let payload = with_state(|state| {
                    let tree = state.building_tree_key();
                    let rows = match rows {
                        ForRows::Read(read) => {
                            let (binding, source) = {
                                let table = state.nodes.binding_table_mut(tree);
                                let binding = crate::node::read_into_binding(read, table);
                                (binding, table.read_slot(binding))
                            };
                            if let Some(source) = source {
                                state.register_consumer(
                                    tree,
                                    for_node,
                                    0,
                                    source,
                                    crate::node::ConsumerKind::Structural,
                                );
                            }
                            MountedForRows::Read(binding)
                        }
                        ForRows::Projection(filter) => MountedForRows::Projection(filter),
                    };
                    // 任一 Store 提交都让 For 重跑一次：`refresh_for` 用
                    // `row_live` 剔除已删除行，静态快照与 `Read` 来源同样需要。
                    state.register_rows_consumer(tree, for_node, store);
                    let payload = state.nodes.reserve_for(ForData {
                        owner,
                        node: for_node,
                        store,
                        rows,
                        driver,
                        row_height,
                        non_windowed_warned: false,
                        band,
                        total_rows: 0,
                        first_row: 0,
                        window_count: 0,
                        spacers: None,
                        committed_rows: None,
                        items: BTreeMap::new(),
                        order: Vec::new(),
                        structure_round: u64::MAX,
                    });
                    state
                        .nodes
                        .set_payload(for_node, payload)
                        .expect("the For node is live");
                    payload
                });
                let speculation = with_state(|state| state.mark_speculation());
                if let Err(error) = self.mount_refresh(|state| state.refresh_for(payload)) {
                    // 与 Show 相同：refresh_for 自己的拟议作用域已经按拒绝
                    // 优先结算；外层作用域先前的标记必须留给外层检查。
                    with_state(|state| {
                        state.rollback_speculation(speculation);
                        state.dispose_owner(owner);
                    });
                    return Err(error);
                }
                Ok(MountedNode::For(payload))
            }
        }
    }

    pub(super) fn release_nodes(&mut self, nodes: &mut Vec<MountedNode>) {
        with_state(|state| clear_history_in_nodes(state, nodes));
        let nodes = std::mem::take(nodes);
        for node in nodes {
            let owner = match node {
                // 文本节点没有自己的 owner，登记在父 owner 下；根挂载失败时
                // 父 owner 不会被释放，所以这里直接归还节点身份与绑定槽。
                MountedNode::Text(payload) => {
                    with_state(|state| {
                        let node = state.nodes.text(payload).node;
                        state.retire_node(node);
                    });
                    None
                }
                MountedNode::Element(id) => with_state(|state| Some(state.element_owner(id))),
                MountedNode::Component(id) => with_state(|state| Some(state.components[id].owner)),
                MountedNode::Show(payload) => {
                    with_state(|state| Some(state.nodes.show(payload).owner))
                }
                MountedNode::For(payload) => {
                    with_state(|state| Some(state.nodes.for_node(payload).owner))
                }
            };
            if let Some(owner) = owner {
                with_state(|state| {
                    state.dispose_owner(owner);
                    state.unmounts += 1;
                });
            }
        }
    }

    /// 一个 turn 的绑定刷新：结构触发先求值并提交，然后才求值文本/属性/样式。
    ///
    /// 这保证结构补丁先于值补丁；同一 `(tree, node, part)` 的补丁在
    /// `BindingPatchLog` 里去重一次。
    pub(super) fn refresh_nodes(&mut self, nodes: &mut [MountedNode]) -> Result<(), MountError> {
        // 结构触发失败不回滚其他节点的值绑定：值阶段仍然执行，错误在最后
        // 报告。这样同一帧里已经可提交的属性（例如 disabled）不会丢失。
        let structure = self.refresh_structure_nodes(nodes);
        let values = self.refresh_value_nodes(nodes);
        if values.is_err() {
            // 值阶段中途失败：后面的绑定没有读到删除帧，删除历史与本次
            // 提交日志必须留到重试。
            with_state(|state| state.value_stage_incomplete = true);
        }
        structure.and(values)
    }

    /// 求值一个节点列表的结构触发。一个失败的分支/行只影响它自己：
    /// 后续兄弟仍在本轮求值，错误在遍历结束后统一报告。
    pub(super) fn refresh_structure_nodes(
        &mut self,
        nodes: &mut [MountedNode],
    ) -> Result<(), MountError> {
        let mut first_error = None;
        for node in nodes {
            let result = match node {
                MountedNode::Text(_) => Ok(()),
                MountedNode::Element(id) => {
                    let mut guard = ChildrenGuard::take(ChildrenOwner::Element(*id));
                    let result = self.refresh_structure_nodes(guard.children_mut());
                    guard.restore();
                    result
                }
                MountedNode::Component(id) => {
                    let mut guard = ChildrenGuard::take(ChildrenOwner::Component(*id));
                    let result = self.refresh_structure_nodes(guard.children_mut());
                    guard.restore();
                    result
                }
                MountedNode::Show(payload) => {
                    // 只有来源写入/刚挂载的触发需要重跑；分支里的值绑定由
                    // 自己的消费者边驱动，值阶段单独处理。
                    let node = with_state(|state| state.nodes.show(*payload).node);
                    let dirty = with_state(|state| {
                        state
                            .nodes
                            .tree_of(node)
                            .is_some_and(|tree| state.take_structure_dirty(tree, node))
                    });
                    if dirty {
                        let result = self.refresh_show(*payload);
                        if result.is_err()
                            && let Some(tree) = with_state(|state| state.nodes.tree_of(node))
                        {
                            with_state(|state| state.mark_structure_node_dirty(tree, node));
                        }
                        result
                    } else {
                        // 自身触发未变时仍要下钻：分支里可能有独立变脏的嵌套触发。
                        self.refresh_show_branch_structure(*payload)
                    }
                }
                MountedNode::For(payload) => {
                    let node = with_state(|state| state.nodes.for_node(*payload).node);
                    let dirty = with_state(|state| {
                        state
                            .nodes
                            .tree_of(node)
                            .is_some_and(|tree| state.take_structure_dirty(tree, node))
                    });
                    if dirty {
                        let result = self.refresh_for(*payload);
                        if result.is_err()
                            && let Some(tree) = with_state(|state| state.nodes.tree_of(node))
                        {
                            with_state(|state| state.mark_structure_node_dirty(tree, node));
                        }
                        result
                    } else {
                        // 已挂载行里的嵌套触发独立标脏，仍需遍历到它们。
                        self.refresh_for_rows_structure(*payload)
                    }
                }
            };
            if let Err(error) = result
                && first_error.is_none()
            {
                first_error = Some(error);
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// 自身触发已结算的 Show：只把已挂载分支的结构触发继续向下求值。
    pub(super) fn refresh_show_branch_structure(&mut self, payload: u32) -> Result<(), MountError> {
        let data = with_state(|state| state.nodes.take_show(payload));
        let mut guard = ShowPayloadGuard {
            payload,
            data: Some(data),
        };
        if let Some(branch) = &mut guard.data_mut().active {
            self.refresh_structure_nodes(&mut branch.children)
        } else {
            Ok(())
        }
    }

    /// 自身触发已结算的 For：只把已挂载行的结构触发继续向下求值。
    pub(super) fn refresh_for_rows_structure(&mut self, payload: u32) -> Result<(), MountError> {
        let data = with_state(|state| state.nodes.take_for(payload));
        let mut guard = ForPayloadGuard {
            payload,
            data: Some(data),
        };
        let data = guard.data_mut();
        let mut first_error = None;
        for key in &data.order {
            if let Some(item) = data.items.get_mut(key)
                && let Err(error) = self.refresh_structure_nodes(&mut item.children)
                && first_error.is_none()
            {
                first_error = Some(error);
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    pub(super) fn refresh_value_nodes(
        &mut self,
        nodes: &mut [MountedNode],
    ) -> Result<(), MountError> {
        for node in nodes {
            match node {
                MountedNode::Text(payload) => {
                    // 只有登记过的来源写入才会标脏；静态/once 文本永不重算。
                    let dirty = with_state(|state| {
                        let data = state.nodes.text(*payload);
                        state.take_value_dirty(data.tree, data.node)
                    });
                    if dirty {
                        self.refresh_text(*payload)?;
                    }
                }
                MountedNode::Element(id) => {
                    let (tree, element_node) = with_state(|state| {
                        (
                            state.element_tree(*id),
                            state.elements.get(*id).map(|element| element.id.node()),
                        )
                    });
                    if let (Some(tree), Some(element_node)) = (tree, element_node)
                        && with_state(|state| state.take_value_dirty(tree, element_node))
                    {
                        self.refresh_element(*id);
                    }
                    let mut guard = ChildrenGuard::take(ChildrenOwner::Element(*id));
                    let result = self.refresh_value_nodes(guard.children_mut());
                    guard.restore();
                    result?;
                }
                MountedNode::Component(id) => {
                    let mut guard = ChildrenGuard::take(ChildrenOwner::Component(*id));
                    let result = self.refresh_value_nodes(guard.children_mut());
                    guard.restore();
                    result?;
                }
                MountedNode::Show(payload) => self.refresh_show_values(*payload)?,
                MountedNode::For(payload) => self.refresh_for_values(*payload)?,
            }
        }
        Ok(())
    }

    /// 求值一个文本槽；`Static`/`Once` 在挂载时已提交，不再重算。
    pub(super) fn refresh_text(&mut self, payload: u32) -> Result<(), MountError> {
        let (binding, source, tree, node, skip) = with_state(|state| {
            let data = state.nodes.text(payload);
            let table = state
                .nodes
                .binding_table(data.tree)
                .expect("a mounted text node has a binding table");
            let slot = table
                .slot::<String>(data.binding)
                .expect("a mounted text binding slot is live");
            // 源的值变化代数未推进时，已提交值仍然精确；带 fault 的槽每轮重试。
            let skip = !slot.source.is_static()
                && !slot.source.is_disposed(state)
                && !table.has_fault(data.binding)
                && table.last_epoch(data.binding) == slot.source.change_epoch(state)
                && !slot.source.is_dirty(state);
            (data.binding, slot.source, data.tree, data.node, skip)
        });
        if source.is_static() || skip {
            return Ok(());
        }
        let next = source.evaluate::<String>();
        with_state(|state| {
            state.binding_evaluations = state.binding_evaluations.saturating_add(1);
            let epoch = source.change_epoch(state);
            let mut value_patch = None;
            let mut fault = None;
            {
                let table = state.nodes.binding_table_mut(tree);
                let Some(slot) = table.slot_mut::<String>(binding) else {
                    return;
                };
                match next {
                    ReadValue::Value(value) => {
                        let old = slot.current.clone();
                        if old.as_ref() != Some(&value) {
                            slot.current = Some(value.clone());
                            value_patch = Some((old, value));
                        }
                        slot.fault = None;
                        if let Some(epoch) = epoch {
                            slot.record_epoch(epoch);
                        }
                    }
                    ReadValue::Fault(next_fault) => {
                        // 读取失败保留最后已提交文本；没有最后值时呈现为空串。
                        // 不记录 epoch，下一轮继续重试。
                        slot.fault = Some(next_fault.clone());
                        fault = Some(next_fault);
                    }
                }
            }
            if let Some((old, value)) = value_patch {
                state.record_binding_patch(tree, node, BindingPart::Text, old, Some(value), None);
                state.mark_building_tree_changed();
            }
            if let Some(fault) = fault {
                state.record_read_fault(fault);
            }
        });
        let failed = with_state(|state| {
            state
                .nodes
                .binding_table(tree)
                .is_some_and(|table| table.has_fault(binding))
        });
        if failed {
            // 读取失败保留最后值；下一帧继续重试，直到来源恢复或节点卸载。
            with_state(|state| state.mark_value_node_dirty(tree, node));
        }
        Ok(())
    }

    /// 求值 Show 活动分支里的值绑定；结构阶段已经决定分支。
    pub(super) fn refresh_show_values(&mut self, payload: u32) -> Result<(), MountError> {
        let data = with_state(|state| state.nodes.take_show(payload));
        let mut guard = ShowPayloadGuard {
            payload,
            data: Some(data),
        };
        let round = with_state(|state| state.refresh_round);
        let show = guard.data_mut();
        // 结构阶段刚预刷新过这个分支时，值阶段不再把同一批 binding 求值一次。
        if show.values_round == round {
            return Ok(());
        }
        if let Some(branch) = &mut show.active {
            self.refresh_value_nodes(&mut branch.children)?;
        }
        show.values_round = round;
        Ok(())
    }

    /// 求值已挂载行的值绑定；结构阶段已经完成行的挂载/卸载。
    pub(super) fn refresh_for_values(&mut self, payload: u32) -> Result<(), MountError> {
        let data = with_state(|state| state.nodes.take_for(payload));
        let mut guard = ForPayloadGuard {
            payload,
            data: Some(data),
        };
        let data = guard.data_mut();
        for key in &data.order {
            if let Some(item) = data.items.get_mut(key) {
                self.refresh_value_nodes(&mut item.children)?;
            }
        }
        Ok(())
    }

    pub(super) fn refresh_element(&mut self, id: usize) {
        // 属性求值会读取用户 memo；panic 时 guard 把旧 attrs/styles 放回元素，
        // 已提交界面因此保持完整。
        let mut scratch = ElementScratchGuard::take(id);
        let Some(tree) = with_state(|state| state.element_tree(id)) else {
            return;
        };
        let node = with_state(|state| state.elements[id].id.node());

        // 先收集槽来源与已提交值；求值用户闭包期间不持有 State 借用。
        // 没有绑定（也没有 attribute/style）的树没有绑定表，直接跳过求值。
        let attr_plans: Vec<AttrPlan> = with_state(|state| {
            let Some(table) = state.nodes.binding_table(tree) else {
                return Vec::new();
            };
            scratch
                .attrs()
                .iter()
                .map(|attr| AttrPlan::describe(table, attr.name, attr.binding))
                .collect()
        });
        // 属性列表在 scratch 里，已提交值仍从绑定槽读取；文本编辑器据此
        // 辨认模型写入。先确定 value 绑定：文本输入用它观察每次写入尝试，
        // 其它绑定只在值变化代数推进时求值。
        let value_binding = scratch
            .attrs()
            .iter()
            .find(|attr| attr.name == "value")
            .map(|attr| attr.binding);
        let value_is_editor = with_state(|state| state.element_tag(id) == "text-input");
        let attr_evaluate: Vec<bool> = with_state(|state| {
            let Some(table) = state.nodes.binding_table(tree) else {
                return attr_plans.iter().map(|_| true).collect();
            };
            attr_plans
                .iter()
                .map(|plan| {
                    if plan.source.is_static() {
                        return false;
                    }
                    let editor_value = value_is_editor
                        && plan.name == "value"
                        && plan.value_type == BindingType::Text
                        && Some(plan.binding) == value_binding;
                    let epoch = if editor_value {
                        plan.source.epoch(state)
                    } else {
                        plan.source.change_epoch(state)
                    };
                    plan.source.is_disposed(state)
                        || table.has_fault(plan.binding)
                        || table.last_epoch(plan.binding) != epoch
                        || plan.source.is_dirty(state)
                })
                .collect()
        });
        let attr_values: Vec<Option<ReadValue<AttrCurrent>>> = attr_plans
            .iter()
            .zip(attr_evaluate)
            .map(|(plan, should_evaluate)| {
                if should_evaluate {
                    plan.evaluate()
                } else {
                    None
                }
            })
            .collect();
        let style_plans: Vec<StylePlan> = with_state(|state| {
            let Some(table) = state.nodes.binding_table(tree) else {
                return Vec::new();
            };
            scratch
                .styles()
                .iter()
                .map(|style| StylePlan::describe(table, style.property, style.binding))
                .collect()
        });
        let style_evaluate: Vec<bool> = with_state(|state| {
            let Some(table) = state.nodes.binding_table(tree) else {
                return style_plans.iter().map(|_| true).collect();
            };
            style_plans
                .iter()
                .map(|plan| {
                    if plan.source.is_static() {
                        return false;
                    }
                    plan.source.is_disposed(state)
                        || table.has_fault(plan.binding)
                        || table.last_epoch(plan.binding) != plan.source.change_epoch(state)
                        || plan.source.is_dirty(state)
                })
                .collect()
        });
        let style_values: Vec<Option<ReadValue<StyleValue>>> = style_plans
            .iter()
            .zip(style_evaluate)
            .map(|(plan, should_evaluate)| {
                if should_evaluate {
                    plan.evaluate()
                } else {
                    None
                }
            })
            .collect();

        let mut attrs_changed = false;
        let mut styles_changed = false;
        let mut had_fault = false;
        let mut faults = Vec::new();
        with_state(|state| {
            for (plan, next) in attr_plans.iter().zip(attr_values) {
                if next.is_some() {
                    state.binding_evaluations = state.binding_evaluations.saturating_add(1);
                }
                match next {
                    // 静态/once 值与跳过的动态值都保持已提交值。
                    None => {}
                    Some(ReadValue::Value(next)) => {
                        attrs_changed |= plan.commit_value(state, tree, node, next);
                        // 成功求值后记录代数；故障不记录，下一轮重试。
                        let editor_value = value_is_editor
                            && plan.name == "value"
                            && plan.value_type == BindingType::Text
                            && Some(plan.binding) == value_binding;
                        let epoch = if editor_value {
                            plan.source.epoch(state)
                        } else {
                            plan.source.change_epoch(state)
                        };
                        if let Some(epoch) = epoch {
                            state
                                .nodes
                                .binding_table_mut(tree)
                                .record_epoch(plan.binding, epoch);
                        }
                    }
                    Some(ReadValue::Fault(fault)) => {
                        // 失败不替换 current：属性保持最后已提交值，首次失败则缺席。
                        plan.mark_fault(state, tree, fault.clone());
                        faults.push(fault);
                        had_fault = true;
                    }
                }
            }
            for (plan, next) in style_plans.iter().zip(style_values) {
                if next.is_some() {
                    state.binding_evaluations = state.binding_evaluations.saturating_add(1);
                }
                match next {
                    None => {}
                    Some(ReadValue::Value(next)) => {
                        styles_changed |= plan.commit_value(state, tree, node, next);
                        if let Some(epoch) = plan.source.change_epoch(state) {
                            state
                                .nodes
                                .binding_table_mut(tree)
                                .record_epoch(plan.binding, epoch);
                        }
                    }
                    Some(ReadValue::Fault(fault)) => {
                        plan.mark_fault(state, tree, fault.clone());
                        faults.push(fault);
                        had_fault = true;
                    }
                }
            }
            for fault in faults {
                state.record_read_fault(fault);
            }
        });
        if had_fault {
            // 带 fault 的槽保留最后值，并在下一帧继续重试。
            with_state(|state| state.mark_value_node_dirty(tree, node));
        }
        let (committed, epoch) = match value_binding {
            Some(binding) => with_state(|state| {
                let Some(table) = state.element_binding_table(id) else {
                    return (String::new(), None);
                };
                let committed = table.text_current(binding).unwrap_or_default().to_owned();
                // 只有文本 `value` 绑定有编辑器写入代数；bool 绑定不参与结算。
                let epoch = if table.is_text(binding) {
                    table.read_slot(binding).and_then(|slot| slot.epoch(state))
                } else {
                    None
                };
                (committed, epoch)
            }),
            None => (String::new(), None),
        };
        let has_value_binding = value_binding.is_some();
        with_state(|state| {
            let attrs = scratch.take_attrs();
            let styles = scratch.take_styles();
            let mut local_changed = false;
            // 已提交的 `checked` 绑定先读出来，避免同时借用本地编辑状态。
            let bound = attrs
                .iter()
                .find(|attr| attr.name == "checked")
                .and_then(|attr| {
                    state
                        .element_binding_table(id)
                        .and_then(|table| table.bool_current(attr.binding))
                });
            let event = {
                if let LocalState::Checkbox { checked } = state.element_local_mut(id)
                    && let Some(value) = bound
                    && *checked != value
                {
                    *checked = value;
                    local_changed = true;
                }
                *state.element_attrs_mut(id) = attrs;
                *state.element_inline_styles_mut(id) = styles;
                let turn = state.current_turn_epoch();
                match state.element_local_mut(id) {
                    // 没有 `value` 源的输入是非受控控件：本地文本是唯一权威，
                    // 不能按空绑定把它重置为空串。
                    LocalState::TextInput(editor) if has_value_binding => {
                        editor.observe(&committed, epoch, turn)
                    }
                    _ => None,
                }
            };
            if let Some(event) = event {
                // stale settlement 与未归一化的 settlement 不改变屏幕上的文本。
                local_changed |= matches!(
                    event,
                    TextTrace::Settlement {
                        normalized: true,
                        ..
                    } | TextTrace::ExternalReset { .. }
                        | TextTrace::CompositionCancelledByReset { .. }
                );
                state.push_text_trace(event);
            }
            if attrs_changed || styles_changed || local_changed {
                state.mark_element_changed(id);
            }
        });
    }

    pub(super) fn refresh_show(&mut self, payload: u32) -> Result<(), MountError> {
        let data = with_state(|state| state.nodes.take_show(payload));
        let mut guard = ShowPayloadGuard {
            payload,
            data: Some(data),
        };
        let show = guard.data_mut();
        let round = with_state(|state| state.refresh_round);
        // 同一触发每轮最多求值一次；本轮挂载的行/分支不会在尾随结构遍历里重跑。
        if show.structure_round == round {
            return Ok(());
        }
        show.structure_round = round;
        // 本次 Show 求值的写入标记归属：从 `when` 求值到分支发布都属于同一
        // 个拟议结构；嵌套 Show/For 与组件 setup 各有自己的作用域。
        let write_scope = StructureWriteScope::enter();
        let node = show.node;
        let binding = show.when;
        let tree = with_state(|state| state.nodes.tree_of(node))
            .expect("a mounted Show node belongs to a tree");
        let (source, committed, skip) = with_state(|state| {
            let table = state
                .nodes
                .binding_table(tree)
                .expect("a mounted Show node has a binding table");
            let slot = table
                .slot::<bool>(binding)
                .expect("a mounted Show binding slot is live");
            // 值变化代数未推进且没有 fault 时，已提交分支仍然精确。
            let skip = !slot.source.is_static()
                && slot.current.is_some()
                && !slot.source.is_disposed(state)
                && !table.has_fault(binding)
                && table.last_epoch(binding) == slot.source.change_epoch(state)
                && !slot.source.is_dirty(state);
            (slot.source, slot.current, skip)
        });
        // `Static`/`Once` 在挂载时提交；动态源失败时保持当前分支。
        let active = if source.is_static() {
            let Some(active) = committed else {
                return Ok(());
            };
            active
        } else if skip {
            committed.expect("a skipped Show slot has a committed branch")
        } else {
            with_state(|state| {
                state.binding_evaluations = state.binding_evaluations.saturating_add(1);
            });
            match source.evaluate::<bool>() {
                ReadValue::Value(value) => {
                    let changed = committed != Some(value);
                    with_state(|state| {
                        let epoch = source.change_epoch(state);
                        if let Some(slot) = state
                            .nodes
                            .binding_table_mut(tree)
                            .slot_mut::<bool>(binding)
                        {
                            slot.fault = None;
                            if changed {
                                slot.current = Some(value);
                            }
                            if let Some(epoch) = epoch {
                                slot.record_epoch(epoch);
                            }
                        }
                        if changed {
                            state.record_binding_patch(
                                tree,
                                node,
                                BindingPart::ShowWhen,
                                committed,
                                Some(value),
                                None,
                            );
                        }
                    });
                    value
                }
                ReadValue::Fault(fault) => {
                    // 读取失败不伪造 false：保持当前分支，并报告 typed fault。
                    // 分支里的结构触发仍要在这一帧继续向下求值。
                    with_state(|state| {
                        if let Some(slot) = state
                            .nodes
                            .binding_table_mut(tree)
                            .slot_mut::<bool>(binding)
                        {
                            slot.fault = Some(fault.clone());
                        }
                        state.record_read_fault(fault);
                        // 带 fault 的触发保留当前分支，下一帧继续重试。
                        state.mark_structure_node_dirty(tree, node);
                    });
                    if let Some(branch) = &mut show.active {
                        self.refresh_structure_nodes(&mut branch.children)?;
                    }
                    return Ok(());
                }
            }
        };
        let wanted = if active {
            Some(true)
        } else if show.fallback.is_some() {
            Some(false)
        } else {
            None
        };
        let branch_changed = show.active.as_ref().map(|branch| branch.which) != wanted;
        if !branch_changed {
            // 分支保持挂载时，嵌套的 Show/For 触发仍属于结构阶段。
            if let Some(branch) = &mut show.active {
                self.refresh_structure_nodes(&mut branch.children)?;
            }
            return Ok(());
        }

        // 拟议分支的预挂载/预刷新会写补丁；被拒绝的分支必须把补丁和
        // dirty 标记回滚到拟议之前，快照与 revision 都保持原样。
        let speculation = with_state(|state| state.mark_speculation());
        // factory 返回的 Children/Factory 节点在 mount_plan 中运行，嵌套
        // 组件 setup 与预刷新也会执行用户代码；整个拟议结构都处于显式
        // staging 作用域，发布前统一检查写入拒绝。
        let _staging = StructureStagingGuard::enter();
        let replacement = match wanted {
            Some(which) => {
                let owner = with_state(|state| state.create_owner(Some(show.owner)));
                let factory = if which {
                    &show.then
                } else {
                    show.fallback.as_ref().expect("fallback is present")
                };
                let mounted = with_owner(owner, || catch_panic(|| factory.mount()));
                // Show 分支 factory 与行 factory 同属结构 staging；写入拒绝
                // 让拟议分支整批失败，旧分支保持挂载。用户 panic 优先于写入
                // 标记（标记仍被消费，不能泄漏），返回的 Err 则让写入拒绝
                // 胜出，避免 setup 的 `?` 把同一个拒绝误报成 Reactive(Write)。
                let structure_write = write_scope.take();
                let plan = match mounted {
                    Ok(Ok(plan)) => match structure_write {
                        Some(error) => {
                            with_state(|state| {
                                state.dispose_owner(owner);
                                state.rollback_speculation(speculation);
                            });
                            return self.reject_show_branch(show, error);
                        }
                        None => plan,
                    },
                    Ok(Err(error)) => {
                        with_state(|state| {
                            state.dispose_owner(owner);
                            state.rollback_speculation(speculation);
                        });
                        return self.reject_show_branch(show, structure_write.unwrap_or(error));
                    }
                    Err(panic) => {
                        with_state(|state| {
                            state.dispose_owner(owner);
                            state.rollback_speculation(speculation);
                        });
                        return self.reject_show_branch(show, MountError::Panic(panic));
                    }
                };
                let children = match self.mount_plan(plan, owner, Some(show.node)) {
                    Ok(children) => children,
                    Err(error) => {
                        // mount_plan 自身失败已经拒绝了拟议结构；同一作用域里
                        // 已记录的写入拒绝仍优先报告（panic 除外），不能让
                        // 后来的挂载错误把它降级成静默丢弃。
                        with_state(|state| {
                            state.dispose_owner(owner);
                            state.rollback_speculation(speculation);
                        });
                        return self.reject_show_branch(
                            show,
                            structure_failure(error, write_scope.take()),
                        );
                    }
                };
                Some(MountedBranch {
                    which,
                    owner,
                    children,
                })
            }
            None => None,
        };

        // 先刷新拟议分支；失败时释放它并保留旧分支，结构提交是最后一步。
        let mut replacement = replacement;
        if let Some(branch) = &mut replacement {
            let result = catch_panic(std::panic::AssertUnwindSafe(|| {
                self.refresh_nodes(&mut branch.children)
            }));
            let failure = match result {
                Ok(Ok(())) => None,
                Ok(Err(error)) => Some(error),
                Err(panic) => Some(MountError::Panic(panic)),
            };
            if let Some(error) = failure {
                // 预刷新失败已经拒绝拟议分支；同一分支展开里已记录的写入
                // 拒绝优先于预刷新返回的错误（panic 除外）。
                with_state(|state| {
                    clear_history_in_nodes(state, &branch.children);
                    state.dispose_owner(branch.owner);
                    state.rollback_speculation(speculation);
                    state.unmounts += 1;
                });
                return self.reject_show_branch(show, structure_failure(error, write_scope.take()));
            }
        }

        // 整个拟议分支（factory、mount_plan 展开与预刷新）已完整展开；
        // 发布前再检查一次。factory 之后才执行的 Children/Factory 节点、
        // 嵌套组件 setup 与预刷新里的嵌套结构都可能在早期检查之后写入。
        if replacement.is_some()
            && let Some(error) = write_scope.take()
        {
            if let Some(branch) = &mut replacement {
                with_state(|state| {
                    clear_history_in_nodes(state, &branch.children);
                    state.dispose_owner(branch.owner);
                    state.rollback_speculation(speculation);
                    state.unmounts += 1;
                });
            }
            return self.reject_show_branch(show, error);
        }

        if let Some(branch) = &show.active {
            with_state(|state| clear_history_in_nodes(state, &branch.children));
        }
        if let Some(branch) = show.active.take() {
            with_state(|state| {
                state.dispose_owner(branch.owner);
                state.unmounts += 1;
            });
        }
        // 拟议分支的预刷新已经提交了分支里的值；值阶段不再重跑这一轮。
        if replacement.is_some() {
            show.values_round = round;
        }
        show.active = replacement;
        if branch_changed {
            with_state(State::mark_building_tree_changed);
        }
        Ok(())
    }

    /// 拟议分支被拒绝后的收尾：保留的旧分支仍是已提交结构，它里面的
    /// Show/For 触发仍要在这一帧继续求值；拟议分支的错误保持为第一个
    /// 错误，保留分支的错误留到下一轮重新报告。
    pub(super) fn reject_show_branch(
        &mut self,
        show: &mut ShowData,
        error: MountError,
    ) -> Result<(), MountError> {
        if let Some(branch) = &mut show.active {
            let _ = self.refresh_structure_nodes(&mut branch.children);
        }
        Err(error)
    }

    /// 行集来源/投影被拒绝后的收尾。
    ///
    /// 已提交行的嵌套结构仍要在这帧继续求值；同一次求值里的用户 key
    /// 选择器或 `FilterSpec::matches` 留下的写入拒绝随这次拒绝一起结束。
    /// 标记先于已提交行刷新被丢弃：已提交行的 Show/For 不是本次拟议结构，
    /// 不能继承这次拒绝的标记。外层作用域先前的标记在更深的槽里，本层
    /// 只消费自己求值期间的记录。这条提前返回若留下标记，它会在下一次
    /// 公开刷新里冒充那一次刷新的首个错误，并让刷新在任何树被刷新之前中止。
    pub(super) fn reject_for_rows(
        &mut self,
        for_node: &mut ForData,
        write_scope: &StructureWriteScope,
        error: MountError,
    ) -> Result<(), MountError> {
        write_scope.discard();
        let _ = self.refresh_committed_for_rows(for_node);
        Err(error)
    }

    pub(super) fn refresh_for(&mut self, payload: u32) -> Result<(), MountError> {
        let data = with_state(|state| state.nodes.take_for(payload));
        let mut guard = ForPayloadGuard {
            payload,
            data: Some(data),
        };
        let for_node = guard.data_mut();
        let round = with_state(|state| state.refresh_round);
        // 同一触发每轮最多求值一次；本轮挂载的行不会在尾随结构遍历里重跑。
        if for_node.structure_round == round {
            return Ok(());
        }
        for_node.structure_round = round;
        // 本次 For 求值的写入标记归属：行集来源、key 选择器、行 factory 与
        // 行内嵌套结构都在这个作用域内。嵌套 Show/For 与组件 setup 各自
        // 压入更深的作用域，只结算自己的标记。
        let write_scope = StructureWriteScope::enter();
        let node = for_node.node;
        let tree = with_state(|state| state.nodes.tree_of(node))
            .expect("a mounted For node belongs to a tree");
        // 1) 求值行集来源。源失败时保留最后一次提交的行；首次失败视为空列表。
        let mut source_error = None;
        let rows: Option<RowSet> = match for_node.rows {
            MountedForRows::Read(binding) => {
                let (source, committed, skip) = with_state(|state| {
                    let table = state
                        .nodes
                        .binding_table(tree)
                        .expect("a mounted For node has a binding table");
                    let slot = table
                        .slot::<RowSet>(binding)
                        .expect("a mounted For binding slot is live");
                    // 行集 memo 的值变化 algebra 未推进时，投影保持不变；带
                    // fault 的槽仍每轮重试。
                    let skip = !slot.source.is_static()
                        && slot.current.is_some()
                        && !slot.source.is_disposed(state)
                        && !table.has_fault(binding)
                        && table.last_epoch(binding) == slot.source.change_epoch(state)
                        && !slot.source.is_dirty(state);
                    (slot.source, slot.current.clone(), skip)
                });
                if source.is_static() || skip {
                    committed
                } else {
                    with_state(|state| {
                        state.binding_evaluations = state.binding_evaluations.saturating_add(1);
                    });
                    match source.evaluate::<RowSet>() {
                        ReadValue::Value(next) => {
                            let changed = committed.as_ref() != Some(&next);
                            with_state(|state| {
                                let epoch = source.change_epoch(state);
                                if let Some(slot) = state
                                    .nodes
                                    .binding_table_mut(tree)
                                    .slot_mut::<RowSet>(binding)
                                {
                                    slot.fault = None;
                                    if changed {
                                        slot.current = Some(next.clone());
                                    }
                                    if let Some(epoch) = epoch {
                                        slot.record_epoch(epoch);
                                    }
                                }
                                if changed {
                                    state.record_binding_patch(
                                        tree,
                                        node,
                                        BindingPart::ForEach,
                                        committed.clone(),
                                        Some(next.clone()),
                                        None,
                                    );
                                }
                            });
                            Some(next)
                        }
                        ReadValue::Fault(fault) => {
                            with_state(|state| {
                                if let Some(slot) = state
                                    .nodes
                                    .binding_table_mut(tree)
                                    .slot_mut::<RowSet>(binding)
                                {
                                    slot.fault = Some(fault.clone());
                                }
                                state.record_read_fault(fault);
                                // 带 fault 的触发保留最后行集，下一帧继续重试。
                                state.mark_structure_node_dirty(tree, node);
                            });
                            // 槽位可能已写入一个被拒绝的拟议投影；源失败时回到
                            // 最后一次真正提交的行集，而不是那个拟议值。
                            for_node.committed_rows.clone()
                        }
                    }
                }
            }
            MountedForRows::Projection(filter) => match for_node.driver.projection_rowset(filter) {
                Ok(next) => Some(next),
                Err(error) => {
                    source_error = Some(MountError::Store(error));
                    for_node.committed_rows.clone()
                }
            },
        };
        if let Some(rows) = &rows
            && rows.store() != for_node.store
        {
            let error = MountError::WrongStore {
                expected: for_node.store,
                found: rows.store(),
            };
            return self.reject_for_rows(for_node, &write_scope, error);
        }
        if let Some(error) = source_error {
            return self.reject_for_rows(for_node, &write_scope, error);
        }
        // 2) 投影变化时用驱动快照重建键映射：重复键在任何行挂载之前拒绝。
        // 同一份投影（含等价的独立 Arc）不重复运行用户 key 选择器。
        let projection_changed = match (&rows, &for_node.committed_rows) {
            (Some(next), Some(committed)) => next != committed,
            (Some(_), None) | (None, Some(_)) => true,
            (None, None) => false,
        };
        let driver = Rc::clone(&for_node.driver);
        let mut projection_failure = None;
        if projection_changed && let Some(next) = &rows {
            let mut buckets: BTreeMap<u64, Vec<RowId>> = BTreeMap::new();
            for id in next.ids().iter().copied() {
                // key 选择器是用户代码；panic 时不改写已提交的行映射。
                let hash = match catch_panic(|| driver.key_hash(id)) {
                    Ok(Some(hash)) => hash,
                    // 已删除的行不再挂载；遗留身份的完整策略属于行身份工作。
                    Ok(None) => continue,
                    Err(panic) => {
                        projection_failure = Some(MountError::Panic(panic));
                        break;
                    }
                };
                let mut panic = None;
                let duplicate = buckets.get(&hash).is_some_and(|bucket| {
                    bucket
                        .iter()
                        .any(|other| match catch_panic(|| driver.key_eq(*other, id)) {
                            Ok(equal) => equal,
                            Err(caught) => {
                                panic = Some(caught);
                                true
                            }
                        })
                });
                if let Some(panic) = panic {
                    projection_failure = Some(MountError::Panic(panic));
                    break;
                }
                if duplicate {
                    projection_failure = Some(MountError::DuplicateKey);
                    break;
                }
                buckets.entry(hash).or_default().push(id);
            }
        }
        if let Some(error) = projection_failure {
            // 拟议行集被拒绝：已提交的行映射、窗口与 spacer 保持原样。
            // 拒绝本身的错误保持为第一个错误；key 选择器写入的标记随本次
            // 拒绝结束，不遗留到下一次刷新。
            return self.reject_for_rows(for_node, &write_scope, error);
        }
        // total 来自行集快照本身；静态快照里已删除的行不挂载，但仍计入声明范围，
        // 窗口因此保留一个空槽而不是报错或回退。
        let total = rows.as_ref().map_or(0, RowSet::len);
        if for_node.row_height.is_none()
            && total > NON_WINDOWED_FOR_WARN_ROWS
            && !for_node.non_windowed_warned
        {
            for_node.non_windowed_warned = true;
            with_state(|state| {
                state.push_diagnostic(RuntimeDiagnostic::NonWindowedFor { total_rows: total });
            });
        }
        let previous_order = for_node.order.clone();
        let previous_first = for_node.first_row;
        let previous_total = for_node.total_rows;
        let had_spacers = for_node.spacers.is_some();

        let mut first = 0;
        let mut count = total;
        if for_node.row_height.is_some() {
            if for_node.spacers.is_none() {
                let spacers =
                    with_state(|state| ensure_spacers(state, for_node.owner, Some(for_node.node)));
                for_node.spacers = Some(spacers);
            }
            let requested = with_state(|state| state.row_windows.get(&for_node.band).copied())
                .unwrap_or(RowWindow {
                    first: 0,
                    count: DEFAULT_WINDOW_ROWS,
                });
            first = requested.first.min(total);
            count = requested.count.min(total - first);
            // 聚焦行在窗口外一行以内时扩大窗口，保留它的节点、caret 与组合；
            // 更远则由宿主在应用新窗口前完成 blur 与组合取消。只在已挂载行
            // 里查找焦点所属行，因此刷新成本与总行数无关。
            let focused = with_state(|state| {
                let focused = state.refresh_focus?;
                let focused_id = state.refresh_focus_id?;
                // 槽位可能已被同帧挂载的兄弟子树复用；旧身份不再挂载时
                // 不能把新行当成本次刷新前的焦点行。
                if !state.element_is_current(focused, focused_id) {
                    return None;
                }
                for_node
                    .items
                    .iter()
                    .find(|(_, item)| contains_element(state, &item.children, focused))
                    .map(|(id, _)| *id)
            });
            if let Some(row) = focused {
                // 投影变化时按新顺序定位；未变化时用已提交行下标，保持 O(窗口)。
                let index = if projection_changed {
                    rows.as_ref()
                        .and_then(|rows| rows.ids().iter().position(|id| *id == row))
                } else {
                    for_node.items.get(&row).map(|item| item.row_index)
                };
                if let Some(index) = index {
                    if index + 1 == first {
                        first = index;
                        count += 1;
                    } else if index == first + count {
                        count += 1;
                    }
                    count = count.min(total - first);
                    if index < first || index >= first + count {
                        with_state(|state| {
                            state.window_focus_dropped = state.refresh_focus_id;
                        });
                    }
                }
            }
        }

        let mut order = Vec::with_capacity(count);
        let mut fresh = Vec::new();
        let mut row_indices = Vec::new();
        // 预挂载的 fresh 行会写入补丁和 dirty 标记；行挂载失败并释放时
        // 一起回滚，未提交的行不影响 revision。
        let speculation = with_state(|state| state.mark_speculation());
        // 整批拟议行（行 factory、每个返回计划的 mount_plan 展开）都属于
        // 结构 staging；写入拒绝在发布前统一检查。
        let _staging = StructureStagingGuard::enter();
        let mut mount_failure = None;
        if let Some(rows) = &rows {
            for index in first..first + count {
                let id = rows.ids()[index];
                // 静态快照可能早于删除：已删除的行不再挂载，也不进入已提交顺序，
                // 已挂载的旧项随普通卸载路径移除。遗留身份的完整策略属于行身份工作。
                if !driver.row_live(id) {
                    continue;
                }
                order.push(id);
                if for_node.items.contains_key(&id) {
                    row_indices.push((id, index));
                    continue;
                }
                let owner = with_state(|state| state.create_owner(Some(for_node.owner)));
                let snapshot = match catch_panic(|| driver.row_snapshot(id)) {
                    Ok(Some(snapshot)) => snapshot,
                    Ok(None) => {
                        with_state(|state| state.dispose_owner(owner));
                        order.pop();
                        continue;
                    }
                    Err(panic) => {
                        with_state(|state| state.dispose_owner(owner));
                        mount_failure = Some(MountError::Panic(panic));
                        break;
                    }
                };
                let erased = ErasedRowView {
                    id,
                    store: ErasedStore {
                        store: for_node.store,
                    },
                    row: snapshot,
                };
                let mounted = with_owner(owner, || catch_panic(|| driver.mount_row(erased)));
                // 行 factory 是结构 staging 的用户入口：返回 Ok 也不能带着
                // 被拒绝的写入提交；返回 Err 时写入拒绝优先，避免 setup 的
                // `?` 误报为 Reactive(Write)；用户 panic 优先于写入标记。
                let structure_write = write_scope.take();
                let plan = match mounted {
                    Ok(Ok(plan)) => match structure_write {
                        Some(error) => {
                            with_state(|state| state.dispose_owner(owner));
                            mount_failure = Some(error);
                            break;
                        }
                        None => plan,
                    },
                    Ok(Err(error)) => {
                        with_state(|state| state.dispose_owner(owner));
                        mount_failure = Some(
                            structure_write
                                .unwrap_or_else(|| MountError::FactoryFailed(Box::new(error))),
                        );
                        break;
                    }
                    Err(panic) => {
                        with_state(|state| state.dispose_owner(owner));
                        mount_failure = Some(MountError::FactoryPanicked(panic));
                        break;
                    }
                };
                let children = self.mount_plan(plan, owner, Some(for_node.node));
                // 行 factory 返回的计划此时才展开：Children/Factory 节点与
                // 嵌套组件 setup 都在 factory 检查之后运行。行的拟议结构
                // 完成后再检查一次；mount_plan 自身失败时消费标记，保留
                // 首个错误（包括 panic）。
                let structure_write = write_scope.take();
                let children = match children {
                    Ok(children) => match structure_write {
                        Some(error) => {
                            with_state(|state| state.dispose_owner(owner));
                            mount_failure = Some(error);
                            break;
                        }
                        None => children,
                    },
                    Err(error) => {
                        // 行 factory 返回的计划此时才展开；Children/Factory
                        // 节点与嵌套 setup 的写入拒绝记录在同一 staging 作用域，
                        // 优先于展开时遇到的错误（panic 除外）。
                        with_state(|state| state.dispose_owner(owner));
                        mount_failure = Some(structure_failure(error, structure_write));
                        break;
                    }
                };
                let instance = with_state(|state| {
                    let instance = state.next_instance;
                    state.next_instance += 1;
                    instance
                });
                fresh.push((
                    id,
                    MountedItem {
                        owner,
                        row_index: index,
                        instance,
                        children,
                    },
                ));
            }
        }
        // 最后一道发布前检查：整批拟议行已经全部展开。任何在行检查之后
        // 才落下的 staging 写入都让本批不提交，错误留在同一个 turn。
        if rows.is_some()
            && let Some(error) = write_scope.take()
        {
            mount_failure.get_or_insert(error);
        }
        if let Some(error) = mount_failure {
            // 拟议窗口没有提交：丢弃预挂载行和它们的补丁/dirty 标记。
            with_state(|state| state.rollback_speculation(speculation));
            self.release_items(&mut fresh);
            // 保留行不是拟议结构：它们里面的结构触发仍要在这一帧继续求值。
            let _ = self.refresh_committed_for_rows(for_node);
            return Err(error);
        }

        let keep: BTreeSet<RowId> = order.iter().copied().collect();
        let removed: Vec<RowId> = for_node
            .items
            .keys()
            .filter(|id| !keep.contains(id))
            .copied()
            .collect();
        for id in removed {
            if let Some(item) = for_node.items.remove(&id) {
                with_state(|state| clear_history_in_nodes(state, &item.children));
                with_state(|state| {
                    state.dispose_owner(item.owner);
                    state.unmounts += 1;
                });
            }
        }
        for (id, item) in fresh {
            for_node.items.insert(id, item);
        }
        for (id, index) in row_indices {
            if let Some(item) = for_node.items.get_mut(&id) {
                item.row_index = index;
            }
        }
        for_node.order = order;
        // 投影只在窗口挂载成功后提交：失败帧不会留下新顺序与旧行下标的分叉。
        for_node.committed_rows = rows;
        // 行带字段只在窗口化 For 上构成结构变化：未窗口化 For 的
        // `first_row`/`total_rows` 不在快照里（见 `collect_row_bands`），
        // 静态行集里从未挂载的已删除行消失不能提交新 revision。
        let row_band = for_node.host_row_band().is_some();
        let structural_changed = previous_order != for_node.order
            || (row_band && (previous_first != first || previous_total != total))
            || (!had_spacers && for_node.spacers.is_some());
        if structural_changed {
            with_state(State::mark_building_tree_changed);
        }
        // 行内嵌套的 Show/For 触发仍属于结构阶段；值绑定由值阶段求值，
        // 保证结构补丁先于值补丁。一行失败不影响后续行，错误在最后报告。
        let first_error = self.refresh_committed_for_rows(for_node);
        if let (Some(row_height), Some((top, bottom))) = (for_node.row_height, for_node.spacers) {
            let mounted = for_node.order.len().min(total - first);
            with_state(|state| {
                set_spacer_height(state, top, first, row_height);
                set_spacer_height(state, bottom, total - first - mounted, row_height);
            });
        }
        for_node.total_rows = total;
        for_node.first_row = first;
        for_node.window_count = count;
        if for_node.row_height.is_some() {
            // 本批请求的窗口已经消费并提交；失败的 turn 据此决定是否需要
            // 修复刷新。只有批量 turn 内的刷新才记录，普通刷新不留下标记。
            let band = for_node.band;
            with_state(|state| {
                if let Some(batch) = &mut state.row_window_batch
                    && batch.bands.contains(&band)
                {
                    batch.applied.insert(band);
                }
            });
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// 继续求值已提交行里的嵌套结构触发，返回第一个错误。
    ///
    /// 拟议窗口被拒绝时，已提交的行不是拟议结构：它们不能随拟议一起冻结，
    /// 否则失败行仍在行集里的每一帧都会跳过这些行里的 Show/For 触发。
    pub(super) fn refresh_committed_for_rows(
        &mut self,
        for_node: &mut ForData,
    ) -> Option<MountError> {
        let mut first_error = None;
        for key in &for_node.order {
            if let Some(item) = for_node.items.get_mut(key)
                && let Err(error) = self.refresh_structure_nodes(&mut item.children)
                && first_error.is_none()
            {
                first_error = Some(error);
            }
        }
        first_error
    }

    pub(super) fn release_items(&mut self, items: &mut Vec<(RowId, MountedItem)>) {
        for (_, item) in items.drain(..) {
            with_state(|state| {
                state.dispose_owner(item.owner);
                state.unmounts += 1;
            });
        }
    }
}

/// 释放一批已卸载节点及其子树中的编辑器文本、历史与谱系观察值。
pub(super) fn clear_history_in_nodes(state: &mut State, nodes: &[MountedNode]) {
    let mut elements = Vec::new();
    collect_elements(state, nodes, &mut elements);
    for element in elements {
        if let LocalState::TextInput(editor) = state.element_local_mut(element) {
            editor.reset();
        }
    }
}
