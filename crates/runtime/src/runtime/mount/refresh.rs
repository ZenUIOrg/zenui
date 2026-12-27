//! 挂载树的增量结构刷新与值刷新。

use super::super::state::*;
use super::super::turn::*;
use super::super::*;
use super::bindings::{
    ChildrenGuard, ChildrenOwner, ForPayloadGuard, OutgoingOwnersGuard, ShowPayloadGuard,
    StructureSourceEvalGuard,
};
use super::clear_history_in_nodes;

/// Phase 2 值阶段复用的单栈遍历缓冲（退出或 panic 时归还 `State::value_walk_scratch` 保留容量）。
pub(in crate::runtime) struct ValueWalkBuf {
    pub(in crate::runtime) buf: Vec<MountedNode>,
}

impl ValueWalkBuf {
    pub(in crate::runtime) fn take() -> Self {
        let mut buf = with_state(|state| std::mem::take(&mut state.value_walk_scratch));
        buf.clear();
        Self { buf }
    }
}

impl Drop for ValueWalkBuf {
    fn drop(&mut self) {
        self.buf.clear();
        let buf = std::mem::take(&mut self.buf);
        with_state(|state| {
            if buf.capacity() > state.value_walk_scratch.capacity() {
                state.value_walk_scratch = buf;
            }
        });
    }
}

impl Runtime {
    /// 一个 turn 的绑定刷新：结构触发先求值并提交，然后才求值文本/属性/样式。
    ///
    /// 这保证结构补丁先于值补丁；同一 `(tree, node, part)` 的补丁在
    /// `BindingPatchLog` 里去重一次。
    pub(in crate::runtime) fn refresh_nodes(
        &mut self,
        nodes: &mut [MountedNode],
    ) -> Result<(), MountError> {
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
    pub(in crate::runtime) fn refresh_structure_nodes(
        &mut self,
        nodes: &mut [MountedNode],
    ) -> Result<(), MountError> {
        let dirty_indices: Vec<usize> = with_state(|state| {
            if state.dirty_structure_nodes.is_empty() {
                return Vec::new();
            }
            let mut out = Vec::new();
            for (index, node) in nodes.iter().enumerate() {
                if matches!(node, MountedNode::Text(_)) {
                    continue;
                }
                if let Some(node_ref) = state.mounted_node_ref(node)
                    && state
                        .nodes
                        .has_dirty(node_ref, crate::node::DirtyFlags::SUBTREE_STRUCTURE)
                {
                    state
                        .nodes
                        .clear_dirty(node_ref, crate::node::DirtyFlags::SUBTREE_STRUCTURE);
                    out.push(index);
                }
            }
            out
        });
        if dirty_indices.is_empty() {
            return Ok(());
        }
        let mut first_error = None;
        for index in dirty_indices {
            let result = match &mut nodes[index] {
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
                    // 只有来源写入/刚挂载且本轮尚未求值的触发需要重跑；
                    // 本轮因失败/fault 保留在脏集里的节点不得消耗其下一轮重试标记，直接下钻保留分支。
                    let (node, dirty) = with_state(|state| {
                        let show = state.nodes.show(*payload);
                        let node = show.node;
                        if show.structure_round == state.refresh_round {
                            return (node, false);
                        }
                        let dirty = state
                            .nodes
                            .tree_of(node)
                            .is_some_and(|tree| state.take_structure_dirty(tree, node));
                        (node, dirty)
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
                        // 自身触发未变或本轮已求值时仍要下钻：分支里可能有独立变脏的嵌套触发。
                        self.refresh_show_branch_structure(*payload)
                    }
                }
                MountedNode::For(payload) => {
                    let (node, dirty) = with_state(|state| {
                        let for_node = state.nodes.for_node(*payload);
                        let node = for_node.node;
                        if for_node.structure_round == state.refresh_round {
                            return (node, false);
                        }
                        let dirty = state
                            .nodes
                            .tree_of(node)
                            .is_some_and(|tree| state.take_structure_dirty(tree, node));
                        (node, dirty)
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
    fn refresh_show_branch_structure(&mut self, payload: u32) -> Result<(), MountError> {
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
    fn refresh_for_rows_structure(&mut self, payload: u32) -> Result<(), MountError> {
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

    /// Zero-Take Phase 2 值绑定刷新：不借出任何树、元素、组件或 Show/For 载荷，
    /// 仅复制脏 `MountedNode: Copy` 句柄并在原地更新状态，保证已提交树全程可读。
    ///
    /// 复用 `State::value_walk_scratch` 单栈缓冲，稳态下整棵树的 Phase 2 遍历零堆分配。
    pub(in crate::runtime) fn refresh_value_nodes(
        &mut self,
        nodes: &[MountedNode],
    ) -> Result<(), MountError> {
        let mut walk = ValueWalkBuf::take();
        with_state(|state| {
            if state.dirty_value_nodes.is_empty() {
                return;
            }
            for &node in nodes {
                if let Some(node_ref) = state.mounted_node_ref(&node)
                    && state
                        .nodes
                        .has_dirty(node_ref, crate::node::DirtyFlags::SUBTREE_VALUE)
                {
                    if !matches!(node, MountedNode::Show(_)) {
                        state
                            .nodes
                            .clear_dirty(node_ref, crate::node::DirtyFlags::SUBTREE_VALUE);
                    }
                    walk.buf.push(node);
                }
            }
        });
        if walk.buf.is_empty() {
            return Ok(());
        }
        self.refresh_value_range(&mut walk.buf, 0)
    }

    /// 复用单栈缓冲遍历 `buf[start..]` 区间内的脏节点，递归子级追加至栈尾并原位截断。
    pub(in crate::runtime) fn refresh_value_range(
        &mut self,
        buf: &mut Vec<MountedNode>,
        start: usize,
    ) -> Result<(), MountError> {
        let end = buf.len();
        for idx in start..end {
            match buf[idx] {
                MountedNode::Text(payload) => {
                    let dirty = with_state(|state| {
                        let data = state.nodes.text(payload);
                        state.take_value_dirty(data.tree, data.node)
                    });
                    if dirty {
                        self.refresh_text(payload)?;
                    }
                }
                MountedNode::Element(id) => {
                    let elem_dirty = with_state(|state| {
                        let tree = state.element_tree(id)?;
                        let element_node = state.elements.get(id)?.id.node();
                        Some(state.take_value_dirty(tree, element_node))
                    })
                    .unwrap_or(false);
                    if elem_dirty {
                        self.refresh_element(id);
                    }
                    let child_start = buf.len();
                    with_state(|state| {
                        if state.dirty_value_nodes.is_empty() {
                            return;
                        }
                        let Some(el) = state.elements.get(id) else {
                            return;
                        };
                        for &child in &el.children {
                            if let Some(node_ref) = state.mounted_node_ref(&child)
                                && state
                                    .nodes
                                    .has_dirty(node_ref, crate::node::DirtyFlags::SUBTREE_VALUE)
                            {
                                buf.push(child);
                            }
                        }
                        for &child in &buf[child_start..] {
                            if !matches!(child, MountedNode::Show(_))
                                && let Some(node_ref) = state.mounted_node_ref(&child)
                            {
                                state
                                    .nodes
                                    .clear_dirty(node_ref, crate::node::DirtyFlags::SUBTREE_VALUE);
                            }
                        }
                    });
                    if buf.len() > child_start {
                        self.refresh_value_range(buf, child_start)?;
                        buf.truncate(child_start);
                    }
                }
                MountedNode::Component(id) => {
                    let child_start = buf.len();
                    with_state(|state| {
                        if state.dirty_value_nodes.is_empty() {
                            return;
                        }
                        let Some(comp) = state.components.get(id) else {
                            return;
                        };
                        for &child in &comp.children {
                            if let Some(node_ref) = state.mounted_node_ref(&child)
                                && state
                                    .nodes
                                    .has_dirty(node_ref, crate::node::DirtyFlags::SUBTREE_VALUE)
                            {
                                buf.push(child);
                            }
                        }
                        for &child in &buf[child_start..] {
                            if !matches!(child, MountedNode::Show(_))
                                && let Some(node_ref) = state.mounted_node_ref(&child)
                            {
                                state
                                    .nodes
                                    .clear_dirty(node_ref, crate::node::DirtyFlags::SUBTREE_VALUE);
                            }
                        }
                    });
                    if buf.len() > child_start {
                        self.refresh_value_range(buf, child_start)?;
                        buf.truncate(child_start);
                    }
                }
                MountedNode::Show(payload) => self.refresh_show_values(payload, buf)?,
                MountedNode::For(payload) => self.refresh_for_values(payload, buf)?,
            }
        }
        Ok(())
    }

    /// 求值一个文本槽；`Static`/`Once` 在挂载时已提交，不再重算。
    fn refresh_text(&mut self, payload: u32) -> Result<(), MountError> {
        let (binding, source, tree, node) = with_state(|state| {
            let data = state.nodes.text(payload);
            let table = state
                .nodes
                .binding_table(data.tree)
                .expect("a mounted text node has a binding table");
            let slot = table
                .slot::<String>(data.binding)
                .expect("a mounted text binding slot is live");
            (data.binding, slot.source, data.tree, data.node)
        });
        if source.is_static() {
            return Ok(());
        }
        source.ensure_clean();
        let skip = with_state(|state| {
            let table = state
                .nodes
                .binding_table(tree)
                .expect("a mounted text node has a binding table");
            !source.is_disposed(state)
                && !table.has_fault(binding)
                && table.last_epoch(binding) == source.change_epoch(state)
                && !source.is_dirty(state)
        });
        if skip {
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
                state.mark_text_changed(payload);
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

    /// Zero-Take 求值 Show 活动分支里的值绑定；结构阶段已经决定分支。
    fn refresh_show_values(
        &mut self,
        payload: u32,
        buf: &mut Vec<MountedNode>,
    ) -> Result<(), MountError> {
        let child_start = buf.len();
        let (round, run) = with_state(|state| {
            let round = state.refresh_round;
            let Some(show) = state.nodes.show_opt(payload) else {
                return (round, false);
            };
            let show_node = show.node;
            let already_done = show.values_round == round;
            if !already_done && let Some(branch) = &show.active {
                for &child in &branch.children {
                    if let Some(node_ref) = state.mounted_node_ref(&child)
                        && state
                            .nodes
                            .has_dirty(node_ref, crate::node::DirtyFlags::SUBTREE_VALUE)
                    {
                        buf.push(child);
                    }
                }
            }
            state
                .nodes
                .clear_dirty(show_node, crate::node::DirtyFlags::SUBTREE_VALUE);
            if already_done {
                return (round, false);
            }
            for &child in &buf[child_start..] {
                if !matches!(child, MountedNode::Show(_))
                    && let Some(node_ref) = state.mounted_node_ref(&child)
                {
                    state
                        .nodes
                        .clear_dirty(node_ref, crate::node::DirtyFlags::SUBTREE_VALUE);
                }
            }
            (round, true)
        });
        if !run {
            return Ok(());
        }
        if buf.len() > child_start {
            self.refresh_value_range(buf, child_start)?;
            buf.truncate(child_start);
        }
        with_state(|state| {
            if let Some(show) = state.nodes.show_mut_opt(payload) {
                show.values_round = round;
            }
        });
        Ok(())
    }

    /// Zero-Take 求值已挂载行的值绑定；结构阶段已经完成行的挂载/卸载。
    fn refresh_for_values(
        &mut self,
        payload: u32,
        buf: &mut Vec<MountedNode>,
    ) -> Result<(), MountError> {
        let child_start = buf.len();
        with_state(|state| {
            if state.dirty_value_nodes.is_empty() {
                return;
            }
            let Some(for_node) = state.nodes.for_node_opt(payload) else {
                return;
            };
            for key in &for_node.order {
                if let Some(item) = for_node.items.get(key) {
                    for &child in &item.children {
                        if let Some(node_ref) = state.mounted_node_ref(&child)
                            && state
                                .nodes
                                .has_dirty(node_ref, crate::node::DirtyFlags::SUBTREE_VALUE)
                        {
                            buf.push(child);
                        }
                    }
                }
            }
            for &child in &buf[child_start..] {
                if !matches!(child, MountedNode::Show(_))
                    && let Some(node_ref) = state.mounted_node_ref(&child)
                {
                    state
                        .nodes
                        .clear_dirty(node_ref, crate::node::DirtyFlags::SUBTREE_VALUE);
                }
            }
        });
        if buf.len() > child_start {
            self.refresh_value_range(buf, child_start)?;
            buf.truncate(child_start);
        }
        Ok(())
    }

    fn refresh_element(&mut self, id: usize) {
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
                .filter_map(|attr| {
                    let binding = attr.binding?;
                    Some(AttrPlan::describe(table, attr.name, binding))
                })
                .collect()
        });
        // 属性列表在 scratch 里，已提交值仍从绑定槽读取；文本编辑器据此
        // 辨认模型写入。先确定 value 绑定：文本输入用它观察每次写入尝试，
        // 其它绑定只在值变化代数推进时求值。
        let value_binding = scratch
            .attrs()
            .iter()
            .find(|attr| attr.name == "value")
            .and_then(|attr| attr.binding);
        let value_is_editor = with_state(|state| state.element_tag(id) == "text-input");
        for plan in &attr_plans {
            plan.source.ensure_clean();
        }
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
        let mut attrs_changed = false;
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
            for fault in faults {
                state.record_read_fault(fault);
            }
        });
        let (class_changed, class_fault) =
            style_mount::refresh_element_dynamic_class(tree, node, id);
        let (css_styles_changed, css_styles_fault) =
            style_mount::refresh_element_dynamic_css_styles(tree, node, id);
        if had_fault || class_fault || css_styles_fault {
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
            let mut local_changed = false;
            // 已提交的 `checked` 绑定先读出来，避免同时借用本地编辑状态。
            let bound = attrs
                .iter()
                .find(|attr| attr.name == "checked")
                .and_then(|attr| attr.binding)
                .and_then(|binding| {
                    state
                        .element_binding_table(id)
                        .and_then(|table| table.bool_current(binding))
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
                // 编辑配置跟随已提交属性；只读/多行/上限变化在下一帧生效。
                let config = state.editor_config(id);
                if let LocalState::TextInput(editor) = state.element_local_mut(id) {
                    editor.set_config(config);
                }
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
            if attrs_changed || local_changed || class_changed || css_styles_changed {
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
        // 同一触发每轮最多求值一次；本轮已求值（或直接挂载完成）的节点只下钻其保留分支。
        if show.structure_round == round {
            if let Some(branch) = &mut show.active {
                self.refresh_structure_nodes(&mut branch.children)?;
            }
            return Ok(());
        }
        show.structure_round = round;
        // 本次 Show 求值的写入标记归属：从 `when` 求值到分支发布都属于同一
        // 个拟议结构；嵌套 Show/For 与组件 setup 各有自己的作用域。
        let write_scope = StructureWriteScope::enter();
        let node = show.node;
        let binding = show.when;
        let tree = with_state(|state| {
            let tree = state
                .nodes
                .tree_of(node)
                .expect("a mounted Show node belongs to a tree");
            // 直接挂载入口（`mount_node`）跳过 `refresh_structure_nodes`，在此统一清除本节点脏位。
            state.take_structure_dirty(tree, node);
            tree
        });
        let (source, committed) = with_state(|state| {
            let table = state
                .nodes
                .binding_table(tree)
                .expect("a mounted Show node has a binding table");
            let slot = table
                .slot::<bool>(binding)
                .expect("a mounted Show binding slot is live");
            (slot.source, slot.current)
        });
        {
            let _eval = StructureSourceEvalGuard::enter(node);
            source.ensure_clean();
        }
        let skip = with_state(|state| {
            let table = state
                .nodes
                .binding_table(tree)
                .expect("a mounted Show node has a binding table");
            !source.is_static()
                && committed.is_some()
                && !source.is_disposed(state)
                && !table.has_fault(binding)
                && table.last_epoch(binding) == source.change_epoch(state)
                && !source.is_dirty(state)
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
            let eval_result = {
                let _eval = StructureSourceEvalGuard::enter(node);
                source.evaluate::<bool>()
            };
            match eval_result {
                ReadValue::Value(value) => {
                    let changed = committed != Some(value);
                    // 若条件源是延迟重算的 memo，其 `finish_memo` 可能顺带重新标脏本节点；
                    // 本轮正在按该新值提交分支，恢复本轮戳记避免下一次无意义重入。
                    show.structure_round = round;
                    with_state(|state| {
                        state.take_structure_dirty(tree, node);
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
        // 严格把 staging 与 `OutgoingOwnersGuard` 限定在拟议构建与预刷新内：
        // 任一失败路径在释放拟议分支或刷新幸存旧分支之前必须先释放 `outgoing_guard`，
        // 避免幸存旧分支里的组件误判 `owner.is_being_replaced() == true`。
        let staged = {
            let _staging = StructureStagingGuard::enter();
            let outgoing_owner = show.active.as_ref().map(|branch| branch.owner);
            let _outgoing_guard = OutgoingOwnersGuard::enter(outgoing_owner.as_slice());
            let mut build_result: Result<
                Option<MountedBranch>,
                (Option<MountedBranch>, Option<u32>, MountError),
            > = match wanted {
                Some(which) => {
                    let owner = with_state(|state| state.create_owner(Some(show.owner)));
                    let factory = if which {
                        &show.then
                    } else {
                        show.fallback.as_ref().expect("fallback is present")
                    };
                    let mounted = with_owner(owner, || catch_panic(|| factory.mount()));
                    let structure_write = write_scope.take();
                    let plan = match mounted {
                        Ok(Ok(plan)) => match structure_write {
                            Some(error) => Err((None, Some(owner), error)),
                            None => Ok(plan),
                        },
                        Ok(Err(error)) => {
                            Err((None, Some(owner), structure_write.unwrap_or(error)))
                        }
                        Err(panic) => Err((None, Some(owner), MountError::Panic(panic))),
                    };
                    match plan {
                        Ok(plan) => match self.mount_plan(plan, owner, Some(show.node)) {
                            Ok(children) => Ok(Some(MountedBranch {
                                which,
                                owner,
                                children,
                            })),
                            Err(error) => Err((
                                None,
                                Some(owner),
                                structure_failure(error, write_scope.take()),
                            )),
                        },
                        Err(err) => Err(err),
                    }
                }
                None => Ok(None),
            };

            // 先刷新拟议分支；失败时释放它并保留旧分支，结构提交是最后一步。
            if let Ok(Some(mut branch)) = build_result {
                let result = catch_panic(std::panic::AssertUnwindSafe(|| {
                    self.refresh_nodes(&mut branch.children)
                }));
                let failure = match result {
                    Ok(Ok(())) => None,
                    Ok(Err(error)) => Some(error),
                    Err(panic) => Some(MountError::Panic(panic)),
                };
                if let Some(error) = failure {
                    build_result = Err((
                        Some(branch),
                        None,
                        structure_failure(error, write_scope.take()),
                    ));
                } else if let Some(error) = write_scope.take() {
                    // 整个拟议分支（factory、mount_plan 展开与预刷新）已完整展开；
                    // 发布前再检查一次 staging 写入拒绝。
                    build_result = Err((Some(branch), None, error));
                } else {
                    build_result = Ok(Some(branch));
                }
            }
            build_result
        };
        let replacement = match staged {
            Ok(replacement) => replacement,
            Err((failed_branch, failed_owner, error)) => {
                if let Some(branch) = failed_branch {
                    with_state(|state| {
                        clear_history_in_nodes(state, &branch.children);
                        state.dispose_owner(branch.owner);
                        state.rollback_speculation(speculation);
                        state.unmounts += 1;
                    });
                } else if let Some(owner) = failed_owner {
                    with_state(|state| {
                        state.dispose_owner(owner);
                        state.rollback_speculation(speculation);
                    });
                }
                return self.reject_show_branch(show, error);
            }
        };

        // 拟议分支的预刷新已经提交了分支里的值；先写入 `values_round` 并清除暂存期间
        // 记录的本节点标记，再释放旧分支，使旧分支释放所触发的后代值失效在归还守卫时
        // 能把 `values_round` 复原为 `u64::MAX` 并由 Phase 2 补跑。
        let node = show.node;
        if replacement.is_some() {
            show.values_round = round;
            with_state(|state| {
                state
                    .subtree_structure
                    .pending_values_round_resets
                    .remove(&node);
            });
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
        show.active = replacement;
        if branch_changed {
            with_state(|state| {
                state.mark_building_tree_changed();
                state.mark_snapshot_structure(node);
                state.note_subtree_structure_changed(node);
            });
        }
        Ok(())
    }

    /// 拟议分支被拒绝后的收尾：保留的旧分支仍是已提交结构，它里面的
    /// Show/For 触发仍要在这一帧继续求值；拟议分支的错误保持为第一个
    /// 错误，保留分支的错误留到下一轮重新报告。
    fn reject_show_branch(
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
    fn reject_for_rows(
        &mut self,
        for_node: &mut ForData,
        write_scope: &StructureWriteScope,
        error: MountError,
    ) -> Result<(), MountError> {
        write_scope.discard();
        let _ = self.refresh_committed_for_rows(for_node);
        Err(error)
    }

    pub(in crate::runtime) fn refresh_for(&mut self, payload: u32) -> Result<(), MountError> {
        let data = with_state(|state| state.nodes.take_for(payload));
        let mut guard = ForPayloadGuard {
            payload,
            data: Some(data),
        };
        let for_node = guard.data_mut();
        let round = with_state(|state| state.refresh_round);
        // 同一触发每轮最多求值一次；本轮已求值（或直接挂载完成）的节点只下钻其已提交行。
        if for_node.structure_round == round {
            return match self.refresh_committed_for_rows(for_node) {
                Some(error) => Err(error),
                None => Ok(()),
            };
        }
        for_node.structure_round = round;
        // 本次 For 求值的写入标记归属：行集来源、key 选择器、行 factory 与
        // 行内嵌套结构都在这个作用域内。嵌套 Show/For 与组件 setup 各自
        // 压入更深的作用域，只结算自己的标记。
        let write_scope = StructureWriteScope::enter();
        let node = for_node.node;
        let tree = with_state(|state| {
            let tree = state
                .nodes
                .tree_of(node)
                .expect("a mounted For node belongs to a tree");
            state.take_structure_dirty(tree, node);
            tree
        });
        // 1) 求值行集来源。源失败时保留最后一次提交的行；首次失败视为空列表。
        let mut source_error = None;
        let rows: Option<RowSet> = match for_node.rows {
            MountedForRows::Read(binding) => {
                let (source, committed) = with_state(|state| {
                    let table = state
                        .nodes
                        .binding_table(tree)
                        .expect("a mounted For node has a binding table");
                    let slot = table
                        .slot::<RowSet>(binding)
                        .expect("a mounted For binding slot is live");
                    (slot.source, slot.current.clone())
                });
                {
                    let _eval = StructureSourceEvalGuard::enter(node);
                    source.ensure_clean();
                }
                let skip = with_state(|state| {
                    let table = state
                        .nodes
                        .binding_table(tree)
                        .expect("a mounted For node has a binding table");
                    !source.is_static()
                        && committed.is_some()
                        && !source.is_disposed(state)
                        && !table.has_fault(binding)
                        && table.last_epoch(binding) == source.change_epoch(state)
                        && !source.is_dirty(state)
                });
                if source.is_static() || skip {
                    committed
                } else {
                    with_state(|state| {
                        state.binding_evaluations = state.binding_evaluations.saturating_add(1);
                    });
                    let eval_result = {
                        let _eval = StructureSourceEvalGuard::enter(node);
                        source.evaluate::<RowSet>()
                    };
                    match eval_result {
                        ReadValue::Value(next) => {
                            let changed = committed.as_ref() != Some(&next);
                            // 若行集源是延迟重算的 memo，其 `finish_memo` 可能顺带重新标脏本节点；
                            // 本轮正在按该新行集提交投影，恢复本轮戳记避免无意义重入。
                            for_node.structure_round = round;
                            with_state(|state| {
                                state.take_structure_dirty(tree, node);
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
        // 严格把 staging 与 `OutgoingOwnersGuard` 限定在拟议行挂载与发布前检查内，
        // 失败路径释放拟议行和刷新保留行之前先卸下守卫，避免保留行误判 `is_being_replaced`。
        let mount_failure = {
            let _staging = StructureStagingGuard::enter();
            let outgoing_owners: Vec<u32> = if for_node.items.is_empty() {
                Vec::new()
            } else if let Some(rows) = &rows {
                let mut next_live_ids = BTreeSet::new();
                for index in first..first + count {
                    let id = rows.ids()[index];
                    if driver.row_live(id) {
                        next_live_ids.insert(id);
                    }
                }
                for_node
                    .items
                    .iter()
                    .filter(|(id, _)| !next_live_ids.contains(id))
                    .map(|(_, item)| item.owner)
                    .collect()
            } else {
                for_node.items.values().map(|item| item.owner).collect()
            };
            let _outgoing_guard = OutgoingOwnersGuard::enter(&outgoing_owners);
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
            if rows.is_some()
                && let Some(error) = write_scope.take()
            {
                mount_failure.get_or_insert(error);
            }
            mount_failure
        };
        if let Some(error) = mount_failure {
            // 先释放拟议预挂载行（释放过程中可能记录 `release_element_ref_binding`），
            // 再统一回滚补丁、dirty 标记与待派发子树结构队列。
            self.release_items(&mut fresh);
            with_state(|state| state.rollback_speculation(speculation));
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
            let item_owner = item.owner;
            for_node.items.insert(id, item);
            with_state(|state| {
                state
                    .for_row_owners
                    .insert(item_owner, (for_node.store, id, for_node.node));
            });
        }
        let mut row_indices_changed = false;
        for (id, index) in row_indices {
            if let Some(item) = for_node.items.get_mut(&id)
                && item.row_index != index
            {
                item.row_index = index;
                row_indices_changed = true;
            }
        }
        let order_changed = previous_order != order;
        for_node.order = order;
        // 投影只在窗口挂载成功后提交：失败帧不会留下新顺序与旧行下标的分叉。
        for_node.committed_rows = rows;
        // 行带字段只在窗口化 For 上构成结构变化：未窗口化 For 的
        // `first_row`/`total_rows` 不在快照里（见 `collect_row_bands`），
        // 静态行集里从未挂载的已删除行消失不能提交新 revision。
        let row_band = for_node.host_row_band().is_some();
        let structural_changed = order_changed
            || (row_band
                && (previous_first != first || previous_total != total || row_indices_changed))
            || (!had_spacers && for_node.spacers.is_some());
        if structural_changed {
            let node = for_node.node;
            with_state(|state| {
                state.mark_building_tree_changed();
                state.mark_snapshot_structure(node);
                if order_changed {
                    state.note_subtree_structure_changed(node);
                }
            });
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
            if !for_node.sibling_relation_warned {
                let offender =
                    with_state(|state| find_windowed_row_root_sibling_relation(state, for_node));
                if let Some(node) = offender {
                    for_node.sibling_relation_warned = true;
                    let band = for_node.band;
                    with_state(|state| {
                        state.push_diagnostic(RuntimeDiagnostic::WindowedForSiblingRelation {
                            node,
                            band,
                            total_rows: total,
                        });
                    });
                }
            }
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
    fn refresh_committed_for_rows(&mut self, for_node: &mut ForData) -> Option<MountError> {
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

    fn release_items(&mut self, items: &mut Vec<(RowId, MountedItem)>) {
        for (_, item) in items.drain(..) {
            with_state(|state| {
                state.dispose_owner(item.owner);
                state.unmounts += 1;
            });
        }
    }
}

/// 扫描窗口化 `For` 已挂载行的直接行根元素（穿透透明控制流 `Component`/`Show`/`For`，绝不进入元素子树），
/// 返回首个实际声明跨行兄弟关系选择器的行根 [`NodeId`]。
fn find_windowed_row_root_sibling_relation(state: &State, for_node: &ForData) -> Option<NodeId> {
    fn walk_direct_row_roots(state: &State, nodes: &[MountedNode]) -> Option<NodeId> {
        for node in nodes {
            match node {
                MountedNode::Text(_) => {}
                MountedNode::For(payload) => {
                    let inner_for = state.nodes.for_node(*payload);
                    for key in &inner_for.order {
                        if let Some(item) = inner_for.items.get(key)
                            && let Some(found) = walk_direct_row_roots(state, &item.children)
                        {
                            return Some(found);
                        }
                    }
                }
                MountedNode::Element(element) => {
                    let style_set = state.element_style_set(*element);
                    if style_set.has_sibling_relation_selectors() {
                        let elem_attrs = crate::runtime::observe::snapshot_attrs(state, *element);
                        if style_mount::element_has_effective_sibling_relation(
                            state.element_tag(*element),
                            &elem_attrs.attrs,
                            &elem_attrs.semantics,
                            state.element_is_disabled(*element),
                            style_set,
                        ) {
                            return Some(state.elements[*element].id);
                        }
                    }
                }
                MountedNode::Component(id) => {
                    if let Some(found) =
                        walk_direct_row_roots(state, &state.components[*id].children)
                    {
                        return Some(found);
                    }
                }
                MountedNode::Show(payload) => {
                    let show = state.nodes.show(*payload);
                    if let Some(branch) = &show.active
                        && let Some(found) = walk_direct_row_roots(state, &branch.children)
                    {
                        return Some(found);
                    }
                }
            }
        }
        None
    }
    for key in &for_node.order {
        if let Some(item) = for_node.items.get(key)
            && let Some(found) = walk_direct_row_roots(state, &item.children)
        {
            return Some(found);
        }
    }
    None
}
