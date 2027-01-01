//! runtime `state` 子模块。
//!
//! 状态与归属：State 的 arena、owner/resource、树槽位、元素访问器与
//! 引擎级结算辅助。

use super::input::*;
use super::observe::*;
use super::*;

impl FlushScope {
    pub(super) fn enter(pending: &Rc<RefCell<PendingChanges>>) -> Self {
        let flushing = Rc::clone(&pending.borrow().flushing);
        flushing.set(flushing.get().saturating_add(1));
        Self { flushing }
    }
}

impl Drop for FlushScope {
    fn drop(&mut self) {
        self.flushing.set(self.flushing.get().saturating_sub(1));
    }
}

impl PendingChanges {
    pub(super) fn new(deps_dirty: Rc<Cell<bool>>) -> Self {
        Self {
            deps_dirty,
            ..Self::default()
        }
    }

    pub(super) fn record(&mut self, store: StoreId, changes: &ChangeSet, updated: &[RowId]) {
        if changes.is_empty() && updated.is_empty() {
            return;
        }
        if !changes.is_empty() {
            self.net_commits = self.net_commits.wrapping_add(1);
            self.deps_dirty.set(true);
        }
        self.log.push(PendingEntry {
            store,
            changes: changes.clone(),
            updated: updated.to_vec(),
            turn: self.turn,
            in_flush: self.flushing.get() > 0,
        });
    }

    /// 净变化非空的提交总数；与日志长度不同，等值写入不计入。
    pub(super) fn net_commits(&self) -> u64 {
        self.net_commits
    }

    /// 新 turn 开始：之后记录的提交归属这个 turn。
    ///
    /// 之前仍留在日志里的提交的等值尝试不会在新 turn 的 step 0 推进写尝试
    /// 代数，真实值变化仍会送达编辑器；它们记录的净变化与删除行照常结算。
    pub(super) fn begin_turn(&mut self) {
        self.turn = self.turn.wrapping_add(1);
    }

    pub(super) fn removed(&self) -> impl Iterator<Item = RowId> + '_ {
        self.log
            .iter()
            .flat_map(|entry| entry.changes.removed.iter().copied())
    }

    /// 成员真正迁移过的 Store。
    pub(super) fn changed_stores(&self) -> impl Iterator<Item = StoreId> + '_ {
        self.log
            .iter()
            .filter(|entry| !entry.changes.membership.is_empty())
            .map(|entry| entry.store)
    }

    /// 每次提交的 Store 归属、净变化、更新行、记录时的 turn 与 flush 归属；
    /// 字段失效按精确 `(row, field)` 应用，更新行按写尝试推进编辑器代数。
    ///
    /// 调用方应用完更新行后必须清空该切片。flush 因值阶段失败而保留整条
    /// 日志供重试时，`updated` 中的等值尝试不能重放（重试只会看到空切片），
    /// 否则过期尝试会越过后续 turn 的派发快照；`changes.fields` 与
    /// `removed` 则不在此限：重试会再次推进它们的字段/行尝试代数，这只让
    /// 已送达的真实变化重新结算，不会把等值写入冒充成新的处理器处理。
    /// 只有真正代表本 turn 处理器写入的等值尝试会推进代数，其余只清空。
    pub(super) fn entries_mut(
        &mut self,
    ) -> impl Iterator<Item = (StoreId, &ChangeSet, &mut Vec<RowId>, u64, bool)> + '_ {
        self.log.iter_mut().map(|entry| {
            let PendingEntry {
                store,
                changes,
                updated,
                turn,
                in_flush,
            } = entry;
            (*store, &*changes, updated, *turn, *in_flush)
        })
    }

    pub(super) fn mark(&self) -> usize {
        self.log.len()
    }

    /// 丢弃本次 flush 开始时已经存在的提交；之后追加的提交保留。
    ///
    /// 调用方必须先通过 `apply_pending_store_deps` 把 `..mark` 内的净变化同步到
    /// 响应式依赖图，不能静默吞掉未应用的失效通知。
    pub(super) fn drain_consumed(&mut self, mark: usize) {
        let drained = mark.min(self.log.len());
        debug_assert!(
            self.log[self.applied_deps.min(drained)..drained]
                .iter()
                .all(|e| e.changes.is_empty()),
            "drain_consumed must not discard unapplied non-empty store commits"
        );
        self.log.drain(..drained);
        self.applied_deps = self.applied_deps.saturating_sub(drained);
        let remaining_dirty = self.log[self.applied_deps..]
            .iter()
            .any(|e| !e.changes.is_empty());
        self.deps_dirty.set(remaining_dirty);
    }

    /// 刷新失败需重试时重置依赖同步游标，保证下一次 `refresh` 重新推进投影与过滤版本。
    pub(super) fn reset_applied_deps_for_retry(&mut self) {
        self.applied_deps = 0;
        let has_changes = self.log.iter().any(|e| !e.changes.is_empty());
        self.deps_dirty.set(has_changes);
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.log.len()
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.log.is_empty()
    }
}

/// 当前 runtime 的 Store 提交观察者：观察键与记录 `PendingChanges` 的回调。
///
/// 观察者按 runtime 身份注册，多个 runtime 可以同时观察同一个 Store；观察者
/// 只持弱引用，runtime 释放后返回 `false`，Store 会把它移除。
pub(super) fn current_commit_observer() -> Option<(u32, zenui_core::model::CommitObserver)> {
    let state = context::current_state()?;
    let key = state.borrow().id;
    let pending = Rc::downgrade(&state.borrow().pending);
    Some((
        key,
        Rc::new(move |store, changes, updated| {
            let Some(pending) = pending.upgrade() else {
                return false;
            };
            pending.borrow_mut().record(store, changes, updated);
            true
        }),
    ))
}

/// 把 Store 的提交累计到当前 runtime 的 `PendingChanges`。
///
/// 直接持有 Store 的字段句柄在构造时安装；`For` 的挂载路径经
/// [`zenui_view::ForDriver::commit_hook`] 安装同一回调。
pub(crate) fn observe_store_commits<R: Row>(store: &zenui_core::model::Store<R>) {
    if let Some((key, observer)) = current_commit_observer() {
        store.set_commit_observer(key, Some(observer));
    }
}

/// 供 `test-support` 差分 oracle 收集已挂载绑定槽引用的 memo 槽位。
#[cfg(feature = "test-support")]
pub(super) fn collect_slot_memo(slot: Option<ReadSlot>, live: &mut BTreeSet<u32>) {
    if let Some(ReadSlot::Memo(source)) = slot
        && source.id != crate::signal::REJECTED_SOURCE
    {
        live.insert(source.id);
    }
}

/// $O(\text{depth})$ 结构前/后 quarantine 判定上下文（消除全树 `<For>` 扫描）。
pub(crate) struct QuarantineCtx {
    removed_rows: FxHashSet<RowId>,
    changed_stores: FxHashSet<StoreId>,
    reconciled_trees: Option<Vec<TreeSlot>>,
}

impl QuarantineCtx {
    /// 结构前 quarantine：隔离全部待删行及成员变化 Store 上的全部 `<For>` 行。
    pub(crate) fn pre_structure(state: &State) -> Self {
        let mut removed_rows = fx_set();
        let mut changed_stores = fx_set();
        {
            let pending = state.pending.borrow();
            removed_rows.extend(pending.removed());
            changed_stores.extend(pending.changed_stores());
        }
        removed_rows.extend(state.pending_quarantine_rows.iter().copied());
        changed_stores.extend(state.pending_quarantine_stores.iter().copied());
        Self {
            removed_rows,
            changed_stores,
            reconciled_trees: None,
        }
    }

    /// 结构后 quarantine：待删行始终隔离；成员变化 Store 上的行仅在所属树未参与结算
    /// 或所属 `<For>` 仍脏时继续隔离，已提交幸存行立刻解除隔离。
    pub(crate) fn post_structure(state: &State, reconciled_trees: &[TreeSlot]) -> Self {
        let mut ctx = Self::pre_structure(state);
        ctx.reconciled_trees = Some(reconciled_trees.to_vec());
        ctx
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.removed_rows.is_empty() && self.changed_stores.is_empty()
    }

    #[cfg(test)]
    #[inline]
    pub(crate) fn contains_row(&self, row: RowId) -> bool {
        self.removed_rows.contains(&row)
    }

    /// 沿 owner 父链 $O(\text{depth})$ 判定指定 owner 是否位于被隔离的 `<For>` 行内。
    pub(crate) fn is_owner_quarantined(&self, state: &State, owner: u32) -> bool {
        if self.is_empty() || state.for_row_owners.is_empty() {
            return false;
        }
        let mut curr = Some(owner);
        while let Some(id) = curr {
            if let Some(&(store, row_id, for_node_ref)) = state.for_row_owners.get(&id) {
                if self.removed_rows.contains(&row_id) {
                    return true;
                }
                if self.changed_stores.contains(&store) {
                    match &self.reconciled_trees {
                        None => return true,
                        Some(reconciled) => {
                            if state.for_node_is_unreconciled(for_node_ref, reconciled) {
                                return true;
                            }
                        }
                    }
                }
            }
            curr = state.owners.get(&id).and_then(|record| record.parent);
        }
        false
    }

    /// 判定给定挂载节点是否位于被隔离的 `<For>` 行内。
    #[inline]
    pub(crate) fn is_node_quarantined(&self, state: &State, node: NodeRef) -> bool {
        if self.is_empty() || state.for_row_owners.is_empty() {
            return false;
        }
        let Some(&owner) = state.node_owners.get(node.slot() as usize) else {
            return false;
        };
        if owner == u32::MAX {
            return false;
        }
        self.is_owner_quarantined(state, owner)
    }
}

/// 声明提交语义的按钮：`type="submit"`。
///
/// 挂载期与已挂载元素共用这一条判定，避免两处各写一遍。
pub(super) fn declares_submit(tag: &str, type_attr: Option<&str>) -> bool {
    tag == "button" && type_attr == Some("submit")
}

/// 声明重置语义的按钮：`type="reset"`。
pub(super) fn declares_reset(tag: &str, type_attr: Option<&str>) -> bool {
    tag == "button" && type_attr == Some("reset")
}

/// 原生控件与显式 focus/blur 处理器决定元素的固有可聚焦性。
pub(super) fn inherent_focusable(
    state: &State,
    intrinsic: Option<zenui_style::vocabulary::Intrinsic>,
    events: &[usize],
) -> bool {
    matches!(
        intrinsic,
        Some(
            zenui_style::vocabulary::Intrinsic::Button
                | zenui_style::vocabulary::Intrinsic::TextInput
                | zenui_style::vocabulary::Intrinsic::Checkbox
        )
    ) || events.iter().any(|id| {
        state
            .events
            .get(*id)
            .and_then(Option::as_ref)
            .is_some_and(|event| matches!(event_kind(event), EventKind::Focus | EventKind::Blur))
    })
}

impl State {
    /// 结构结算完成后释放 quarantine 保留集。
    ///
    /// 删除行与成员迁移只需隔离到结构提交确认；成功一帧后放回正常
    /// memo liveness，避免保留集会随失败历史增长。
    pub(crate) fn clear_quarantine(&mut self) {
        self.pending_quarantine_rows.clear();
        self.pending_quarantine_stores.clear();
    }

    /// 仅供 `test-support` 差分 oracle 枚举全部存活挂载树直接/间接依赖的 memo 集合。
    #[cfg(feature = "test-support")]
    pub(crate) fn live_memo_set(&self, quarantined: &BTreeSet<RowId>) -> BTreeSet<u32> {
        let mut live = BTreeSet::new();
        let mut quarantined_owners = Vec::new();
        for (slot, tree) in &self.trees {
            if let Some(tree_key) = self.arena_trees.get(slot) {
                self.collect_node_memos(
                    *tree_key,
                    &tree.nodes,
                    quarantined,
                    &mut live,
                    &mut quarantined_owners,
                );
            }
        }
        for sel in &self.selectors {
            if sel.disposed || sel.source_memo == crate::signal::REJECTED_SOURCE {
                continue;
            }
            if quarantined_owners
                .iter()
                .any(|&q_owner| self.owner_is_within(sel.owner, q_owner))
            {
                continue;
            }
            if self
                .reactive
                .memos_hot
                .get(sel.source_memo as usize)
                .is_some_and(|hot| !hot.disposed() && hot.generation == sel.source_generation)
            {
                live.insert(sel.source_memo);
            }
        }
        let mut stack: Vec<u32> = live.iter().copied().collect();
        while let Some(memo) = stack.pop() {
            let Some(&hot) = self.reactive.memos_hot.get(memo as usize) else {
                live.remove(&memo);
                continue;
            };
            if hot.disposed() {
                live.remove(&memo);
                continue;
            }
            let mut link = hot.deps_head();
            while link != crate::reactive::LINK_NONE {
                let entry = self.reactive.links.get(link);
                link = entry.next_dep;
                if let Some(dep_memo) = entry.dep.and_then(|d| d.as_memo())
                    && live.insert(dep_memo)
                {
                    stack.push(dep_memo);
                }
            }
        }
        live
    }

    /// 当前 live 数据的内存报告；诊断与内存门禁使用。
    pub(crate) fn memory_report(&self) -> MemoryReport {
        use std::mem::size_of;

        let mut projections: Vec<&RowSet> = Vec::new();
        for for_node in self.nodes.forces.live_values() {
            if let Some(rows) = &for_node.committed_rows {
                projections.push(rows);
            }
        }
        let mut unique: Vec<&RowSet> = Vec::new();
        let mut rowset_bytes = 0;
        let mut rowset_shared_count = 0;
        for set in projections {
            if unique.iter().any(|seen| seen.shares_with(set)) {
                continue;
            }
            rowset_bytes += set.heap_bytes();
            rowset_shared_count += set.shared_count();
            unique.push(set);
        }

        let mounted_node_bytes = self.nodes.slots.live() * size_of::<crate::node::NodeSlot>()
            + self.nodes.texts.live() * size_of::<TextData>()
            + self.nodes.elements.iter().flatten().count() * size_of::<crate::node::ElementData>()
            + self.nodes.shows.live() * size_of::<ShowData>()
            + self
                .components
                .len()
                .saturating_sub(self.free_components.len())
                * size_of::<MountedComponent>()
            + self.nodes.aux.memory_bytes()
            + self
                .nodes
                .binding_tables
                .values()
                .map(crate::node::BindingTable::memory_bytes)
                .sum::<usize>();
        let for_bookkeeping_bytes = self
            .nodes
            .forces
            .live_values()
            .map(ForData::bookkeeping_bytes)
            .sum();
        let signal_memo_bytes = self.reactive.signal_memo_bytes();
        let owner_bytes = self
            .owners
            .values()
            .map(|owner| {
                size_of::<OwnerRecord>()
                    + owner.resources.capacity() * size_of::<Resource>()
                    + owner.elements.capacity() * size_of::<usize>()
                    + owner.components.capacity() * size_of::<usize>()
                    + owner.children.capacity() * size_of::<usize>()
            })
            .sum::<usize>();
        let live_store_readers = self
            .store_readers
            .values()
            .filter(|reader| reader.is_live())
            .count();
        let store_reader_bytes = self
            .store_readers
            .values()
            .filter(|reader| reader.is_live())
            .map(StoreReader::memory_bytes)
            .sum::<usize>();

        MemoryReport {
            mounted_node_bytes,
            for_bookkeeping_bytes,
            signal_memo_bytes,
            owner_bytes,
            store_reader_bytes,
            rowset_bytes,
            rowset_shared_count,
            rowset_count: unique.len(),
            live_nodes: self.nodes.slots.live(),
            live_memos: self.reactive.live_memo_count(),
            live_signals: self.reactive.live_signal_count(),
            live_store_readers,
        }
    }

    /// arena 存储长度与依赖图规模；用于 churn 后的高水位比较。
    pub(crate) fn storage_report(&self) -> StorageReport {
        StorageReport {
            node_slots: self.nodes.slots.storage_len(),
            element_payloads: self.nodes.elements.len(),
            text_payloads: self.nodes.texts.storage_len(),
            show_payloads: self.nodes.shows.storage_len(),
            for_payloads: self.nodes.forces.storage_len(),
            aux_slots: self.nodes.aux.storage_slots(),
            binding_slots: self
                .nodes
                .binding_tables
                .values()
                .map(crate::node::BindingTable::storage_len)
                .sum(),
            signal_slots: self.reactive.signals_hot.len(),
            memo_slots: self.reactive.memos_hot.len(),
            free_signal_slots: self.reactive.free_signals.len(),
            free_memo_slots: self.reactive.free_memos.len(),
            owner_records: self.owners.len(),
            memo_deps_live: self.reactive.links.live_entries(),
            memo_deps_storage: self.reactive.links.storage_len(),
            memo_storage_bytes: self.reactive.memo_storage_bytes(),
            memo_deps_storage_bytes: self.reactive.links.storage_bytes(),
            dep_entries: self.reactive.active_dep_entries(),
            consumer_edges: self.reactive.links.live_entries(),
            binding_consumer_edges: self.reactive.consumers.live_edges(),
            binding_consumer_nodes: self.reactive.consumers.live_nodes(),
            field_write_entries: self.reactive.fields.write_attempt_entries(),
            write_epoch_entries: self.reactive.write_epoch_entries(),
            pending_row_purges: self.pending_row_purges.len(),
            store_readers: self
                .store_readers
                .values()
                .filter(|reader| reader.is_live())
                .count(),
            store_reader_entries: self.store_readers.len(),
        }
    }

    /// 测试/差分 oracle：全部已挂载树。
    #[cfg(feature = "test-support")]
    pub(crate) fn oracle_trees(&self) -> Vec<TreeKey> {
        self.arena_trees.values().copied().collect()
    }

    /// 测试/差分 oracle：读取一棵树的绑定表。
    #[cfg(feature = "test-support")]
    pub(crate) fn oracle_binding_table(&self, tree: TreeKey) -> Option<&BindingTable> {
        self.nodes.binding_table(tree)
    }

    /// 测试/差分 oracle：在测试里篡改绑定槽以验证 oracle 的检测能力。
    #[cfg(feature = "test-support")]
    pub(crate) fn oracle_binding_table_mut(&mut self, tree: TreeKey) -> Option<&mut BindingTable> {
        Some(self.nodes.binding_table_mut(tree))
    }

    /// 测试/差分 oracle：每棵已挂载树的可见性与已提交快照（包括隐藏窗口）。
    ///
    /// 隐藏窗口拒绝公开的 `presentation_of`，但它的树仍在结算后被推进；
    /// oracle 必须比较这些树，才能覆盖“隐藏期间共享写入仍同步刷新”的路径。
    #[cfg(feature = "test-support")]
    pub(crate) fn oracle_tree_snapshots(&self) -> Vec<(TreeSlot, bool, PresentationSnapshot)> {
        let mut slots: Vec<TreeSlot> = self.trees.keys().copied().collect();
        slots.sort();
        slots
            .into_iter()
            .filter_map(|slot| {
                let snapshot = self.snapshot(slot)?;
                Some((slot, self.tree_is_visible(slot), snapshot))
            })
            .collect()
    }

    /// 判断指定的 `<For>` 节点在结构后是否仍未完成结算（所属树未参与本轮或 `<For>` 仍脏）。
    pub(super) fn for_node_is_unreconciled(
        &self,
        for_node_ref: NodeRef,
        reconciled_trees: &[TreeSlot],
    ) -> bool {
        let Ok(slot) = self.nodes.get(for_node_ref) else {
            return true;
        };
        let Some(&tree_slot) = self.arena_tree_slots.get(&slot.tree) else {
            return true;
        };
        if !reconciled_trees.contains(&tree_slot) {
            return true;
        }
        if self
            .dirty_structure_nodes
            .contains(&(slot.tree, for_node_ref))
        {
            return true;
        }
        if slot.payload != NO_PAYLOAD
            && let Some(data) = self.nodes.for_node_opt(slot.payload)
            && let MountedForRows::Read(binding) = data.rows
            && self
                .nodes
                .binding_table(slot.tree)
                .and_then(|table| table.slot::<RowSet>(binding))
                .is_some_and(|s| s.source.is_dirty(self))
        {
            return true;
        }
        false
    }

    /// 提取单个已挂载节点直接绑定的 `Memo` 根句柄 `(memo_id, generation)`（供 Root-Driven Flush）。
    pub(crate) fn collect_single_node_memo_roots(
        &self,
        tree: TreeKey,
        node: NodeRef,
        out: &mut Vec<(u32, u32)>,
    ) {
        let Ok(slot) = self.nodes.get(node) else {
            return;
        };
        if slot.payload == NO_PAYLOAD {
            return;
        }
        let Some(table) = self.nodes.binding_table(tree) else {
            return;
        };
        let mut push_slot = |binding: BindingRef| {
            if let Some(ReadSlot::Memo(src)) = table.read_slot(binding)
                && src.id != crate::signal::REJECTED_SOURCE
                && self.reactive.memo_needs_resolve(src.id, src.generation)
            {
                out.push((src.id, src.generation));
            }
        };
        match slot.kind {
            Some(NodeKindTag::Text) => {
                if let Some(data) = self.nodes.text_opt(slot.payload) {
                    push_slot(data.binding);
                }
            }
            Some(NodeKindTag::Element) => {
                let id = slot.payload as usize;
                if self.element_aux_opt(id).is_some() {
                    for attr in self.element_attrs(id) {
                        if let Some(binding) = attr.binding {
                            push_slot(binding);
                        }
                    }
                    if let Some(dyn_class) = self.dynamic_classes.get(&id) {
                        for entry in &dyn_class.entries {
                            push_slot(entry.binding);
                        }
                    }
                    if let Some(css_styles) = self.dynamic_css_styles.get(&id) {
                        for style in css_styles {
                            if let Some(binding) = style.binding {
                                push_slot(binding);
                            }
                        }
                    }
                }
            }
            Some(NodeKindTag::Show) => {
                if let Some(show) = self.nodes.show_opt(slot.payload) {
                    push_slot(show.when);
                }
            }
            Some(NodeKindTag::For) => {
                if let Some(for_node) = self.nodes.for_node_opt(slot.payload)
                    && let MountedForRows::Read(binding) = for_node.rows
                {
                    push_slot(binding);
                }
            }
            Some(NodeKindTag::Component) | None => {}
        }
    }

    #[cfg(feature = "test-support")]
    pub(super) fn collect_node_memos(
        &self,
        tree: TreeKey,
        nodes: &[MountedNode],
        quarantined: &BTreeSet<RowId>,
        live: &mut BTreeSet<u32>,
        quarantined_owners: &mut Vec<u32>,
    ) {
        let table = self.nodes.binding_table(tree);
        for node in nodes {
            match node {
                MountedNode::Text(payload) => {
                    let data = self.nodes.text(*payload);
                    collect_slot_memo(table.and_then(|table| table.read_slot(data.binding)), live);
                }
                MountedNode::Element(id) => {
                    if let Some(table) = table {
                        for attr in self.element_attrs(*id) {
                            if let Some(binding) = attr.binding {
                                collect_slot_memo(table.read_slot(binding), live);
                            }
                        }
                        if let Some(dyn_class) = self.dynamic_classes.get(id) {
                            for entry in &dyn_class.entries {
                                collect_slot_memo(table.read_slot(entry.binding), live);
                            }
                        }
                        if let Some(css_styles) = self.dynamic_css_styles.get(id) {
                            for style in css_styles {
                                if let Some(binding) = style.binding {
                                    collect_slot_memo(table.read_slot(binding), live);
                                }
                            }
                        }
                    }
                    self.collect_node_memos(
                        tree,
                        &self.elements[*id].children,
                        quarantined,
                        live,
                        quarantined_owners,
                    );
                }
                MountedNode::Component(id) => {
                    self.collect_node_memos(
                        tree,
                        &self.components[*id].children,
                        quarantined,
                        live,
                        quarantined_owners,
                    );
                }
                MountedNode::Show(payload) => {
                    let show = self.nodes.show(*payload);
                    collect_slot_memo(table.and_then(|table| table.read_slot(show.when)), live);
                    if let Some(branch) = &show.active {
                        self.collect_node_memos(
                            tree,
                            &branch.children,
                            quarantined,
                            live,
                            quarantined_owners,
                        );
                    }
                }
                MountedNode::For(payload) => {
                    let data = self.nodes.for_node(*payload);
                    if let MountedForRows::Read(binding) = data.rows {
                        collect_slot_memo(table.and_then(|table| table.read_slot(binding)), live);
                    }
                    // quarantined 行上的绑定本轮视为 non-live：整棵行子树都不
                    // 作为 liveness 种子，只有外部消费者能把这些 memo 拉回。
                    for (row, item) in &data.items {
                        if quarantined.contains(row) {
                            quarantined_owners.push(item.owner);
                            continue;
                        }
                        self.collect_node_memos(
                            tree,
                            &item.children,
                            quarantined,
                            live,
                            quarantined_owners,
                        );
                    }
                }
            }
        }
    }

    pub(super) fn new(source: crate::clock::ClockSource) -> Self {
        let store_readers = BTreeMap::new();
        let mut owners = BTreeMap::new();
        owners.insert(
            0,
            OwnerRecord {
                parent: None,
                children: Vec::new(),
                tree: None,
                resources: Vec::new(),
                elements: Vec::new(),
                components: Vec::new(),
                cleanups: Vec::new(),
                disposed: false,
            },
        );
        let id = NEXT_RUNTIME.fetch_add(1, Ordering::Relaxed);
        let shared = crate::clock::ClockShared::new(source);
        let pending_deps_dirty = Rc::new(Cell::new(false));
        let pending = Rc::new(RefCell::new(PendingChanges::new(Rc::clone(
            &pending_deps_dirty,
        ))));
        Self {
            id,
            clock: crate::clock::RuntimeClock::new(id, shared),
            deadline: schedule::DeadlineRegistry::default(),
            read_only: 0,
            disposing: 0,
            pending_disposals: Vec::new(),
            pending_value_drops: Vec::new(),
            building_tree: None,
            nodes: NodeArena::new(),
            dynamic_classes: BTreeMap::new(),
            dynamic_css_styles: BTreeMap::new(),
            arena_trees: BTreeMap::new(),
            arena_tree_slots: BTreeMap::new(),
            next_tree_revision: 1,
            dirty_trees: BTreeSet::new(),
            changed_trees: BTreeSet::new(),
            read_faults: Vec::new(),
            binding_patches: BindingPatchLog::new(),
            active_edit_runs: Vec::new(),
            pending,
            pending_deps_dirty,
            refresh_round: 0,
            visible_writes: 0,
            pending_row_purges: BTreeSet::new(),
            value_stage_incomplete: false,
            pending_quarantine_rows: BTreeSet::new(),
            pending_quarantine_stores: BTreeSet::new(),
            write_error: None,
            structure_write: None,
            structure_write_scopes: Vec::new(),
            structure_staging: 0,
            outgoing_staging_owners: Vec::new(),
            subtree_structure: element_ref::SubtreeStructureState::default(),
            refresh_errors: Vec::new(),
            store_readers,
            binding_evaluations: 0,
            memo_recomputes: 0,
            diagnostics: Vec::new(),
            diagnostic_window: None,
            phase: Phase::Idle,
            fault: None,
            creation_error: None,
            turn: TurnState::default(),
            next_turn_epoch: 1,
            appearance: Appearance::Light,
            reactive: ReactiveGraph::new(),
            selectors: Vec::new(),
            free_selectors: Vec::new(),
            dirty_selectors: Vec::new(),
            value_walk_scratch: Vec::new(),
            memo_roots_scratch: Vec::new(),
            selector_flips_scratch: Vec::new(),
            node_owners: Vec::new(),
            for_row_owners: fx_map(),
            modal_elements: BTreeSet::new(),
            element_ref_binding_version: 1,
            active_descendant_owners: Vec::new(),
            committed_caches: BTreeMap::new(),
            element_refs: Vec::new(),
            free_element_refs: Vec::new(),
            pending_capabilities: VecDeque::new(),
            capability_drain_active: false,
            settlement_capabilities: 0,
            pending_scroll_requests: BTreeMap::new(),
            element_geometries: BTreeMap::new(),
            pending_exit_finished: VecDeque::new(),
            modal_cache: RefCell::new(BTreeMap::new()),
            anchor_receivers: BTreeMap::new(),
            window_receivers: BTreeMap::new(),
            root_generation: 1,
            next_relation_revision: 1,
            observations: BTreeMap::new(),
            next_observation: 1,
            terminating_windows: BTreeSet::new(),
            pointer: pointer::PointerState::default(),
            dirty_value_nodes: BTreeSet::new(),
            dirty_structure_nodes: BTreeSet::new(),
            once_reads: 0,
            owners,
            next_owner: 1,
            current_owner: None,
            events: Vec::new(),
            elements: Vec::new(),
            components: Vec::new(),
            free_elements: Vec::new(),
            free_components: Vec::new(),
            free_events: Vec::new(),
            trees: BTreeMap::new(),
            app_setup: false,
            window_factory_ran: false,
            catalog: BTreeMap::new(),
            primary: None,
            catalog_declared: false,
            focused_window: None,
            windows: BTreeMap::new(),
            next_activation_slot: 1,
            window_requests: Vec::new(),
            close_handlers: BTreeMap::new(),
            drop_handlers: BTreeMap::new(),
            keydown_handlers: BTreeMap::new(),
            active_close_source: None,
            command_handlers: BTreeMap::new(),
            app_command_handlers: BTreeMap::new(),
            tray: None,
            session: SessionState::default(),
            menu_state_handlers: BTreeMap::new(),
            pending_context_menus: BTreeMap::new(),
            close_epochs: BTreeMap::new(),
            close_replies: Vec::new(),
            next_close_epoch: 1,
            window_revision: 0,
            presentation_builds: Cell::new(0),
            snapshot_nodes_copied: Cell::new(0),
            snapshot_subtrees_reused: Cell::new(0),
            snapshot_track: RefCell::new(snapshot::SnapshotTrack::default()),
            row_windows: BTreeMap::new(),
            owner_bands: BTreeMap::new(),
            next_row_band: 1,
            refresh_focus: None,
            refresh_focus_id: None,
            window_focus_dropped: None,
            row_window_batch: None,
            tasks: BTreeMap::new(),
            next_task: 1,
            pending_file_dialogs: Vec::new(),
            wake_callback: Arc::new(RwLock::new(None)),
            schedule_wake_callback: Arc::new(RwLock::new(None)),
            setup_counts: BTreeMap::new(),
            next_instance: 1,
            unmounts: 0,
            text_trace: VecDeque::new(),
        }
    }

    /// 为元素槽位分配 arena 节点；槽位复用换 generation，旧 NodeId 解析失败。
    pub(super) fn mint_element_node(
        &mut self,
        slot: usize,
        owner: u32,
        parent: Option<NodeRef>,
    ) -> NodeId {
        let node = self.register_node(NodeKindTag::Element, owner, parent);
        self.nodes
            .set_payload(node, u32::try_from(slot).expect("node identity exhausted"))
            .expect("the node was just inserted");
        NodeId::mint(self.id, node)
    }

    /// 预留一个元素槽位并登记到 owner；`place_element` 完成挂载。
    pub(super) fn reserve_element(&mut self, owner: u32) -> usize {
        let slot = self.free_elements.pop().unwrap_or(self.elements.len());
        if let Some(record) = self.owners.get_mut(&owner) {
            record.elements.push(slot);
        }
        slot
    }

    pub(super) fn place_element(&mut self, slot: usize, element: MountedElement) {
        if slot == self.elements.len() {
            self.elements.push(element);
        } else {
            debug_assert!(slot < self.elements.len(), "element slots are pinned");
            self.elements[slot] = element;
        }
    }

    /// 预留一个组件槽位并登记到 owner；组件 id 就是槽位。
    pub(super) fn reserve_component(&mut self, owner: u32) -> usize {
        let slot = self.free_components.pop().unwrap_or(self.components.len());
        if let Some(record) = self.owners.get_mut(&owner) {
            record.components.push(slot);
        }
        slot
    }

    pub(super) fn place_component(&mut self, slot: usize, component: MountedComponent) {
        if slot == self.components.len() {
            self.components.push(component);
        } else {
            debug_assert!(slot < self.components.len(), "component slots are pinned");
            self.components[slot] = component;
        }
    }

    pub(super) fn reserve_event(&mut self, event: Event) -> usize {
        let slot = self.free_events.pop().unwrap_or(self.events.len());
        if slot == self.events.len() {
            self.events.push(Some(event));
        } else {
            self.events[slot] = Some(event);
        }
        slot
    }

    /// 卸载元素：只留 NodeId 供 stale 判定；payload 已随节点释放。
    ///
    /// 元素绑定过引用时先移除自己的绑定：`ElementRef` 的当前目标因此
    /// 不会停留在已卸载节点上，之后的能力调用得到显式错误。
    pub(super) fn retire_element(&mut self, slot: usize) {
        let Some(element) = self.elements.get_mut(slot) else {
            return;
        };
        let id = element.id;
        let element_refs = std::mem::take(&mut element.element_refs);
        for (reference_slot, generation) in element_refs {
            self.release_element_ref_binding(reference_slot, generation, id.node());
        }
        // `<Show>` / `<For>` 卸载带退场动画的节点时，元素槽位先于渲染器退场幽灵结束而回收；
        // 暂存其 `on:exitfinished` 处理器，等待 `dispatch_overlay_motion` 交付后释放。
        if let Some(tree) = self.tree_for_element(slot)
            && let Some((_, event)) = self.take_element_event(slot, EventKind::ExitFinished)
        {
            const MAX_PENDING_EXIT_FINISHED: usize = 1024;
            if self.pending_exit_finished.len() >= MAX_PENDING_EXIT_FINISHED
                && let Some((_, evicted)) = self.pending_exit_finished.pop_front()
            {
                self.pending_value_drops
                    .push(PendingDrop::BoxAny(Box::new(evicted.event)));
            }
            self.pending_exit_finished
                .push_back((id, PendingExitFinished { tree, event }));
        }
        // 事实订阅与动态 class 状态随元素卸载退订；槽位复用后旧登记不会命中新元素。
        self.remove_fact_receivers(id.node());
        self.element_geometries.remove(&id);
        self.modal_elements.remove(&slot);
        self.dynamic_classes.remove(&slot);
        self.dynamic_css_styles.remove(&slot);
        self.active_edit_runs.retain(|&entry| entry != slot);
        self.active_descendant_owners.retain(|&owner| owner != slot);
        if !self.active_descendant_owners.is_empty() {
            let mut invalidated_owners = Vec::new();
            for &owner in &self.active_descendant_owners {
                if self
                    .elements
                    .get(owner)
                    .is_some_and(|e| e.active_descendant == Some(id))
                {
                    invalidated_owners.push(owner);
                }
            }
            if !invalidated_owners.is_empty() {
                self.element_ref_binding_version = self.element_ref_binding_version.wrapping_add(1);
                for owner in invalidated_owners {
                    self.mark_element_changed(owner);
                }
            }
        }
        if let Some(element) = self.elements.get_mut(slot) {
            *element = MountedElement {
                id,
                children: Vec::new(),
                element_refs: Vec::new(),
                ref_relations: false,
                active_descendant: None,
                active_descendant_dynamic: false,
            };
        }
        self.free_elements.push(slot);
    }

    pub(super) fn retire_component(&mut self, slot: usize) {
        let Some(component) = self.components.get_mut(slot) else {
            return;
        };
        component.owner = 0;
        component.children = Vec::new();
        self.free_components.push(slot);
    }

    pub(super) fn tree(&self, key: TreeSlot) -> Option<&MountedTree> {
        self.trees.get(&key)
    }

    pub(super) fn tree_mut(&mut self, key: TreeSlot) -> Option<&mut MountedTree> {
        self.trees.get_mut(&key)
    }

    /// 取走指定窗口的树供刷新使用。
    pub(super) fn take_tree(&mut self, key: TreeSlot) -> Option<MountedTree> {
        // 模态根按 revision 缓存；树在刷新期间离场时槽位可能被复用，
        // 缓存必须一起失效，重新放入后从新 revision 重算。
        self.modal_cache.borrow_mut().remove(&key);
        self.trees.remove(&key)
    }

    pub(super) fn put_tree(&mut self, key: TreeSlot, tree: MountedTree) {
        self.trees.insert(key, tree);
    }

    /// 当前接收输入的窗口；没有焦点窗口时退到目录中的第一个可见窗口或 headless 根。
    pub(super) fn active_tree_key(&self) -> Option<TreeSlot> {
        if let Some(key) = self.focused_window
            && self.tree_is_visible(TreeSlot::Window(key))
        {
            return Some(TreeSlot::Window(key));
        }
        self.windows
            .keys()
            .copied()
            .find(|key| self.window_is_visible(key))
            .map(TreeSlot::Window)
            .or_else(|| {
                self.trees
                    .contains_key(&TreeSlot::Root)
                    .then_some(TreeSlot::Root)
            })
    }

    /// 标记一棵树的已提交呈现需要推进 revision。
    ///
    /// 刷新期间树暂时不在 `trees` 中，标记仍必须生效，因此使用独立集合。
    pub(super) fn mark_tree_changed(&mut self, key: TreeSlot) {
        self.dirty_trees.insert(key);
    }

    /// 标记元素所属的树；元素已释放或尚未挂载时是静默无操作。
    ///
    /// 同时把元素及其祖先记入快照脏路径与增量已提交影子脏集：本地编辑、复选
    /// 与属性刷新都经这里，构建与影子提交只处理脏节点。
    pub(super) fn mark_element_changed(&mut self, element: usize) {
        if let Some(node) = self.elements.get(element).map(|element| element.id.node()) {
            self.mark_snapshot_node(node);
        }
        if let Some(key) = self.tree_for_element(element) {
            self.mark_tree_changed(key);
            if let Some(cache) = self.committed_caches.get_mut(&key)
                && cache.initialized
                && !cache.structure_dirty
            {
                cache.dirty_elements.push(element);
            }
        }
    }

    /// 标记纯文本节点值变化：同时记入树脏集与增量已提交影子脏集。
    pub(super) fn mark_text_changed(&mut self, payload: u32) {
        if let Some(key) = self.building_tree {
            self.mark_tree_changed(key);
            if let Some(cache) = self.committed_caches.get_mut(&key)
                && cache.initialized
                && !cache.structure_dirty
            {
                cache.dirty_texts.push(payload);
            }
        }
    }

    /// 标记一棵树的已提交影子结构变脏；下次提交重建结构指纹与节点哈希表。
    pub(super) fn mark_committed_structure_dirty(&mut self, key: TreeSlot) {
        if let Some(cache) = self.committed_caches.get_mut(&key) {
            cache.structure_dirty = true;
            cache.dirty_elements.clear();
            cache.dirty_texts.clear();
        }
    }

    /// 重置一棵树的增量已提交影子缓存（新挂载或重新打开窗口时调用）。
    pub(super) fn reset_committed_cache(&mut self, key: TreeSlot) {
        self.committed_caches.remove(&key);
    }

    /// 本地编辑改变了编辑器文本：值阶段必须重新观察模型值，即使在 handler
    /// panic、没有任何 Signal/Store 写入的情况下也要回滚未结算的本地文本。
    pub(super) fn mark_element_value_dirty(&mut self, element: usize) {
        let Some(tree) = self
            .tree_for_element(element)
            .and_then(|slot| self.arena_trees.get(&slot).copied())
        else {
            return;
        };
        let Some(element) = self.elements.get(element) else {
            return;
        };
        self.mark_value_node_dirty(tree, element.id.node());
    }

    /// 释放节点并丢弃它在本 turn 的补丁；日志只保留仍挂载的节点。
    ///
    /// Show/For payload 持有用户 factory；它们随 payload 一起登记到
    /// `pending_value_drops`，在 State 借用之外析构。
    pub(super) fn retire_node(&mut self, node: NodeRef) {
        if let Some(tree) = self.nodes.tree_of(node) {
            self.binding_patches.remove_node(tree, node);
            self.unregister_node_consumers(tree, node);
            self.record_snapshot_retirement(node);
        }
        if let Some(slot_owner) = self.node_owners.get_mut(node.slot() as usize) {
            *slot_owner = u32::MAX;
        }
        let deferred = self.nodes.release(node);
        self.pending_value_drops
            .extend(deferred.into_iter().map(PendingDrop::BoxAny));
    }

    /// 应用级变化（例如 appearance）影响所有已提交树。
    pub(super) fn mark_all_trees_changed(&mut self) {
        let keys: Vec<TreeSlot> = self.trees.keys().copied().collect();
        for key in keys {
            self.mark_tree_changed(key);
        }
    }

    /// 分配一个全局唯一的树 revision；只用于让不同树/重新打开的窗口不撞号。
    pub(super) fn allocate_tree_revision(&mut self) -> u64 {
        let revision = self.next_tree_revision;
        self.next_tree_revision = self.next_tree_revision.wrapping_add(1).max(1);
        revision
    }

    /// 在刷新末提交本树的有效变化；返回是否推进了 revision。
    pub(super) fn commit_tree_revision(&mut self, key: TreeSlot) -> bool {
        if !self.dirty_trees.remove(&key) {
            return false;
        }
        if !self.trees.contains_key(&key) {
            return false;
        }
        let revision = self.allocate_tree_revision();
        if let Some(tree) = self.trees.get_mut(&key) {
            tree.revision = revision;
        }
        self.changed_trees.insert(key);
        // 提交之后本地帧就是宿主看到的帧：重建已发布影子，下一次 turn 的
        // 基线不会读到失败的 turn 留下的未发布本地状态。
        self.refresh_committed_presentation(key);
        true
    }

    pub(crate) fn tree_for_element(&self, element: usize) -> Option<TreeSlot> {
        let node = self.elements.get(element)?.id.node();
        let slot = self.nodes.get(node).ok()?;
        self.arena_tree_slots.get(&slot.tree).copied()
    }

    pub(super) fn element_data(&self, element: usize) -> &ElementData {
        let payload = self
            .element_payload(element)
            .expect("a mounted element has a live arena payload");
        self.nodes
            .element_data(payload)
            .expect("a mounted element has live element data")
    }

    pub(super) fn element_payload(&self, element: usize) -> Option<usize> {
        let node = self.elements.get(element)?.id.node();
        let slot = self.nodes.get(node).ok()?;
        Some(slot.payload as usize)
    }

    /// 已提交文本；首次求值失败、没有最后值时呈现为空串。
    pub(super) fn text_value(&self, payload: u32) -> String {
        let data = self.nodes.text(payload);
        self.nodes
            .binding_table(data.tree)
            .and_then(|table| table.slot::<String>(data.binding))
            .and_then(|slot| slot.current.clone())
            .unwrap_or_default()
    }

    /// 当前挂载/刷新树的绑定表键；没有树上下文时使用根树。
    pub(super) fn building_tree_key(&mut self) -> TreeKey {
        let slot = self.building_tree.unwrap_or(TreeSlot::Root);
        self.arena_tree(slot)
    }

    /// 记录一次已提交的绑定变化；补丁按 `(tree, node, part)` 去重。
    ///
    /// 同时把已提交变化转成快照变更集：值 part 标记节点与祖先路径，结构
    /// part 标记结构节点的祖先与行带。构建快照时不再重新求值来源。
    pub(super) fn record_binding_patch<T: BindingValue>(
        &mut self,
        tree: TreeKey,
        node: NodeRef,
        part: BindingPart,
        old: Option<T>,
        new: Option<T>,
        fault: Option<ReadFault>,
    ) {
        self.binding_patches
            .record(tree, node, part, old, new, fault);
        match part {
            BindingPart::Text
            | BindingPart::Attr(_)
            | BindingPart::CssStyle(_, _)
            | BindingPart::Class(_) => {
                self.mark_snapshot_node(node);
            }
            BindingPart::ShowWhen | BindingPart::ForEach => {
                self.mark_snapshot_structure(node);
            }
        }
    }

    pub(super) fn has_event(&self, element: usize, kind: EventKind) -> bool {
        self.element_events(element).iter().any(|id| {
            self.events
                .get(*id)
                .and_then(Option::as_ref)
                .is_some_and(|event| event_kind(event) == kind)
        })
    }

    /// `type="submit"` 的按钮由 click/Enter 默认提交最近 form。
    pub(super) fn is_submit_button(&self, element: usize) -> bool {
        declares_submit(
            self.element_tag(element),
            self.element_attr_text(element, "type"),
        )
    }

    /// `type="reset"` 的按钮由 click/Enter 默认重置最近 form。
    pub(super) fn is_reset_button(&self, element: usize) -> bool {
        declares_reset(
            self.element_tag(element),
            self.element_attr_text(element, "type"),
        )
    }

    /// 当前树的 `:focus-visible` 状态。
    pub(crate) fn focus_visible_in(&self, key: TreeSlot) -> bool {
        self.tree(key).is_some_and(|tree| tree.focus_visible)
    }

    /// 更新树的 `:focus-visible` 状态。
    pub(crate) fn set_focus_visible_in(&mut self, key: TreeSlot, visible: bool) {
        if let Some(tree) = self.tree_mut(key) {
            tree.focus_visible = visible;
        }
    }

    /// 读取 `<text-input>` 的归一化字符选区。
    pub(crate) fn element_text_selection(&self, element: usize) -> Option<(usize, usize)> {
        match self.element_local(element) {
            LocalState::TextInput(editor) => editor.selection,
            _ => None,
        }
    }

    /// 读取 `<text-input>` 的当前光标字符偏移。
    pub(crate) fn element_text_caret(&self, element: usize) -> Option<usize> {
        match self.element_local(element) {
            LocalState::TextInput(editor) => Some(editor.caret),
            _ => None,
        }
    }

    /// 元素自己是否挂载了普通 click handler。
    pub(super) fn has_click_handler(&self, element: usize) -> bool {
        self.element_events(element).iter().any(|id| {
            self.events
                .get(*id)
                .and_then(Option::as_ref)
                .is_some_and(|event| event_kind(event) == EventKind::Click)
        })
    }

    /// 原生交互控件即使没有 handler 也阻断 closest-wins 的祖先穿透。
    pub(super) fn is_interactive_control(&self, element: usize) -> bool {
        matches!(
            self.element_tag(element),
            "button" | "checkbox" | "text-input"
        )
    }

    /// 从命中元素沿父链找最近的可处理 click；交互控件无 handler 时停止。
    ///
    /// 自身或祖先 `disabled` / `aria-disabled` 让整个派发成为空操作；按钮与复选框即使没有
    /// `on:click` 也是激活目标，因为它们有内建默认动作。
    pub(super) fn closest_click_target(&self, hit: NodeId) -> Result<Option<usize>, DispatchError> {
        let element = self.element_for_node(hit)?;
        let path = self.element_path(element);
        if path
            .iter()
            .any(|slot| self.element_is_disabled(*slot) || self.element_is_aria_disabled(*slot))
        {
            return Ok(None);
        }
        for payload in path.into_iter().rev() {
            if self.has_click_handler(payload)
                || self.is_submit_button(payload)
                || self.is_reset_button(payload)
                || self.is_activation_control(payload)
            {
                return Ok(Some(payload));
            }
            if self.is_interactive_control(payload) {
                return Ok(None);
            }
        }
        Ok(None)
    }

    /// 从命中元素沿父链找最近的 dblclick handler；交互控件无 handler 时停止。
    ///
    /// 与 click 的 closest-wins 相同：嵌套按钮或文本输入即使没有双击处理器
    /// 也阻断外层行，避免一次双击同时触发控件与行两个动作。
    pub(super) fn closest_dblclick_target(&self, element: usize) -> Option<usize> {
        for payload in self.element_path(element).into_iter().rev() {
            if self.has_event(payload, EventKind::DblClick) {
                return Some(payload);
            }
            if self.is_interactive_control(payload) {
                return None;
            }
        }
        None
    }

    /// 从命中元素沿父链找最近的 contextmenu 处理器。
    ///
    /// 右键没有控件内建默认，因此按钮或文本输入没有 contextmenu 处理器时
    /// 不阻断祖先的行处理器；禁用子树由路由入口整次拒绝。
    pub(super) fn closest_context_menu_target(&self, element: usize) -> Option<usize> {
        self.element_path(element)
            .into_iter()
            .rev()
            .find(|slot| self.has_event(*slot, EventKind::ContextMenu))
    }

    /// 内建可激活控件；没有 handler 时仍有默认动作。
    pub(super) fn is_activation_control(&self, element: usize) -> bool {
        matches!(self.element_tag(element), "button" | "checkbox")
    }

    /// 从根到命中元素的元素路径；结构节点透明。
    pub(super) fn element_path(&self, hit: usize) -> Vec<usize> {
        let mut path = Vec::new();
        let mut node = self.elements[hit].id.node();
        while let Ok(slot) = self.nodes.get(node) {
            if slot.kind == Some(NodeKindTag::Element) {
                let payload = slot.payload as usize;
                if self
                    .elements
                    .get(payload)
                    .is_some_and(|element| element.id.node() == node)
                {
                    path.push(payload);
                }
            }
            let Some(parent) = slot.parent else {
                break;
            };
            node = parent;
        }
        path.reverse();
        path
    }

    pub(super) fn ancestor_form(&self, element: usize) -> Option<usize> {
        let mut node = self.elements.get(element)?.id.node();
        loop {
            let slot = self.nodes.get(node).ok()?;
            if slot.kind == Some(NodeKindTag::Element) {
                let payload = slot.payload as usize;
                if self.elements.get(payload).is_some_and(|element| {
                    element.id.node() == node && self.element_tag(payload) == "form"
                }) {
                    return Some(payload);
                }
            }
            node = slot.parent?;
        }
    }

    pub(super) fn element_is_disabled(&self, element: usize) -> bool {
        let Some(binding) = self
            .element_attrs(element)
            .iter()
            .find(|attr| attr.name == "disabled")
            .and_then(|attr| attr.binding)
        else {
            return false;
        };
        self.element_binding_table(element)
            .is_some_and(|table| table.bool_current(binding) == Some(true))
    }

    /// 自身或任一祖先禁用；整个子树不参与输入、焦点与事件派发。
    ///
    /// 目标解析必须先看完整路径，不能只看命中元素自己的 `disabled`。
    pub(super) fn element_effectively_disabled(&self, element: usize) -> bool {
        let mut node = self.elements[element].id.node();
        loop {
            let Ok(slot) = self.nodes.get(node) else {
                // 路径已失效时按禁用处理，避免把旧节点重新变成可激活目标。
                return true;
            };
            if slot.kind == Some(NodeKindTag::Element) {
                let payload = slot.payload as usize;
                if self
                    .elements
                    .get(payload)
                    .is_some_and(|held| held.id.node() == node)
                    && self.element_is_disabled(payload)
                {
                    return true;
                }
            }
            let Some(parent) = slot.parent else {
                return false;
            };
            node = parent;
        }
    }

    /// `value` 绑定的写入代数；静态值与缺失绑定返回 `None`。
    pub(super) fn element_value_epoch(&self, element: usize) -> Option<u64> {
        let binding = self
            .element_attrs(element)
            .iter()
            .find(|attr| attr.name == "value")
            .and_then(|attr| attr.binding)?;
        let table = self.element_binding_table(element)?;
        if !table.is_text(binding) {
            return None;
        }
        let source = table.read_slot(binding)?;
        source.epoch(self)
    }

    /// 取得或分配一棵树的 arena 键；同一个 runtime 树槽位在存续期间保持稳定。
    pub(super) fn arena_tree(&mut self, slot: TreeSlot) -> TreeKey {
        if let Some(key) = self.arena_trees.get(&slot) {
            return *key;
        }
        let key = self.nodes.allocate_tree();
        self.arena_trees.insert(slot, key);
        self.arena_tree_slots.insert(key, slot);
        key
    }

    /// 在 arena 中登记一个已挂载节点，并把回收责任交给指定 owner。
    pub(super) fn register_node(
        &mut self,
        kind: NodeKindTag,
        owner: u32,
        parent: Option<NodeRef>,
    ) -> NodeRef {
        let tree_key = self.arena_tree(self.building_tree.unwrap_or(TreeSlot::Root));
        let node = self
            .nodes
            .insert(kind, NO_PAYLOAD, tree_key, parent)
            .expect("a mounted parent node is live");
        let idx = node.slot() as usize;
        if self.node_owners.len() <= idx {
            self.node_owners.resize(idx + 1, u32::MAX);
        }
        self.node_owners[idx] = owner;
        if let Some(record) = self.owners.get_mut(&owner) {
            record.resources.push(Resource::Node(node));
        }
        node
    }

    pub(super) fn element_is_visible(&self, element: usize) -> bool {
        self.tree_for_element(element)
            .is_some_and(|key| self.tree_is_visible(key))
    }

    /// 窗口仍存活且其树属于同一 Owner。
    /// 第一个窗口 factory 或根树已经启动；应用级命令注册在此之前关闭。
    pub(crate) fn runtime_started(&self) -> bool {
        self.window_factory_ran || !self.trees.is_empty()
    }

    /// 当前焦点目标；焦点属于树，而不是整个应用。
    pub(crate) fn focused_in(&self, key: TreeSlot) -> Option<usize> {
        let tree = self.tree(key)?;
        let slot = tree.focused?;
        let id = tree.focused_id?;
        self.element_is_current(slot, id).then_some(slot)
    }

    /// 原始焦点记录，不检查槽位是否已被复用；结算需要看到旧身份。
    pub(super) fn focused_record(&self, key: TreeSlot) -> Option<(usize, NodeId)> {
        let tree = self.tree(key)?;
        Some((tree.focused?, tree.focused_id?))
    }

    pub(super) fn set_focused_in(&mut self, key: TreeSlot, focused: Option<usize>) {
        let id = focused.and_then(|element| self.elements.get(element).map(|held| held.id));
        let tag = focused.and_then(|element| self.element_tag_opt(element));
        let changed = self.tree_mut(key).is_some_and(|tree| {
            if tree.focused == focused && tree.focused_id == id {
                return false;
            }
            tree.focused = focused;
            tree.focused_id = id;
            tree.focused_tag = tag;
            true
        });
        if !changed {
            return;
        }
        self.mark_tree_changed(key);
        // 焦点变化仅结束确实带有连续输入 run 的文本输入，避免 O(elements.len()) 全槽扫描。
        for element in std::mem::take(&mut self.active_edit_runs) {
            if self.element_aux_opt(element).is_some()
                && let LocalState::TextInput(editor) = self.element_local_mut(element)
            {
                editor.history.break_run();
            }
        }
    }

    /// owner 槽位是否仍存活；显式 `Owner` 的存活校验入口。
    pub(crate) fn owner_is_live(&self, owner: u32) -> bool {
        self.owners
            .get(&owner)
            .is_some_and(|record| !record.disposed)
    }

    /// 把资源登记到指定 owner；显式 owner 创建路径使用它。
    pub(crate) fn attach_to_owner_id(&mut self, owner: u32, resource: Resource) {
        if let Some(record) = self.owners.get_mut(&owner)
            && !record.disposed
        {
            record.resources.push(resource);
        }
    }

    /// 在显式 owner 上登记 cleanup；校验 runtime、存活与 disposing。
    ///
    /// 被拒绝的 `cleanup` 不在借用内析构：它登记到
    /// [`State::pending_value_drops`]，由公开入口在借用之外析构。cleanup
    /// 闭包捕获的用户 `Drop` 可能重入 runtime，单条 panic 收敛为
    /// `CleanupPanicked` 而不是穿过登记入口。
    pub(crate) fn push_cleanup_in(
        &mut self,
        owner: crate::owner::Owner,
        cleanup: Cleanup,
    ) -> Result<(), crate::owner::CreationError> {
        if let Err(error) = self.validate_owner(owner) {
            self.defer_value_drop(Some(cleanup));
            return Err(error);
        }
        if let Some(record) = self.owners.get_mut(&owner.slot()) {
            record.cleanups.push(cleanup);
        }
        Ok(())
    }

    /// 登记当前 owner 的 cleanup 回调；必须在挂载/结构阶段调用。
    pub(crate) fn push_cleanup(&mut self, cleanup: Cleanup) {
        assert_eq!(
            self.disposing, 0,
            "on_cleanup() cannot run during owner cleanup"
        );
        let Some(owner) = self.current_owner else {
            panic!(
                "on_cleanup() must run under an owner (phase {:?})",
                self.phase
            );
        };
        if let Some(record) = self.owners.get_mut(&owner) {
            record.cleanups.push(cleanup);
        }
    }

    /// 记录一次绑定读取失败；同一刷新内相同 fault 只报告一次。
    ///
    /// turn 活动期间同时归入该 turn 的 [`TurnError::FieldFault`]；公开
    /// [`Runtime::refresh`] 的 `RefreshReport::faults` 仍由 `read_faults`
    /// 提供，两条通道互不替代。
    ///
    /// 去重按值而不是按树：`ReadFault` 不携带树/窗口身份，两个窗口读到
    /// 相同 fault 时报告一份。这是 flush 级契约，不是遗漏；需要窗口身份
    /// 的调用方从 `RefreshReport::changed_windows` 与各自的 snapshot 判断。
    ///
    /// 每个 flush 必须在开始时清空去重集合、结束时取走它。结构 turn
    /// （`set_row_windows`）也自己承担这个括号：宿主每个滚动帧都调用它，
    /// 若沿用上一个 turn 的集合，连续两帧读到同一个 fault 时第二帧会
    /// 被当成重复而静默丢失。
    pub(crate) fn record_read_fault(&mut self, fault: ReadFault) {
        if !self.read_faults.contains(&fault) {
            self.read_faults.push(fault.clone());
            if self.turn.active && !self.turn.field_faults.contains(&fault) {
                self.turn.field_faults.push(fault);
            }
        }
    }

    /// 登记一个绑定来源的消费者，并把节点标脏以完成首次求值。
    pub(crate) fn register_consumer(
        &mut self,
        tree: TreeKey,
        node: NodeRef,
        part: u16,
        source: crate::node::ReadSlot,
        kind: crate::node::ConsumerKind,
    ) {
        if source.is_static() {
            return;
        }
        let Some(dep) = source.compact_dep(self) else {
            // 被拒绝创建的哨兵句柄（`REJECTED_SOURCE`）没有可订阅源槽，但节点仍需标脏一次，
            // 以便首次求值产出 `ReadFault::Disposed`。
            match kind {
                crate::node::ConsumerKind::Binding | crate::node::ConsumerKind::Editor => {
                    self.mark_value_node_dirty(tree, node);
                }
                crate::node::ConsumerKind::Structural => {
                    self.mark_structure_node_dirty(tree, node);
                }
            }
            return;
        };
        self.register_source_key(tree, node, part, dep, kind);
    }

    /// `For` 直接投影某个 Store 时，任一提交都保守地标脏它的结构触发。
    pub(crate) fn register_rows_consumer(&mut self, tree: TreeKey, node: NodeRef, store: StoreId) {
        let proj = self.reactive.projections.intern(store);
        self.register_source_key(
            tree,
            node,
            0,
            CompactDep::projection(proj),
            crate::node::ConsumerKind::Structural,
        );
    }

    #[inline]
    pub(crate) fn node_tree_of(&self, node: NodeRef) -> Option<TreeKey> {
        self.nodes.tree_of(node)
    }

    pub(super) fn register_source_key(
        &mut self,
        tree: TreeKey,
        node: NodeRef,
        part: u16,
        dep: CompactDep,
        kind: crate::node::ConsumerKind,
    ) {
        {
            let (arena, mut view) = self.reactive.consumers_view();
            let _ = arena.register(node, part, dep, kind, &mut view);
        }
        // 挂载期初次登记不推进响应式 `structure_invalidation_epoch`，避免新建结构节点误触发额外收敛轮次。
        match kind {
            crate::node::ConsumerKind::Binding | crate::node::ConsumerKind::Editor => {
                self.mark_value_node_dirty(tree, node);
            }
            crate::node::ConsumerKind::Structural => {
                self.mark_structure_node_dirty(tree, node);
            }
        }
    }

    /// 节点卸载时 O(node_bindings) 零分配移除其全部消费者边与脏标记，并按需回收未观察字段。
    pub(crate) fn unregister_node_consumers(&mut self, tree: TreeKey, node: NodeRef) {
        let mut removed_fields: Vec<CompactDep> = Vec::new();
        {
            let (arena, mut view) = self.reactive.consumers_view();
            arena.unregister_node(node, &mut view, |_store, dep, _was_editor| {
                if dep.as_field().is_some() {
                    removed_fields.push(dep);
                }
            });
        }
        for dep in removed_fields {
            self.release_unobserved_field_history(dep);
        }
        self.dirty_value_nodes.remove(&(tree, node));
        self.dirty_structure_nodes.remove(&(tree, node));
    }

    /// 来源释放时移除它的全部消费者边，并标脏这些节点以读到 `Disposed`。
    pub(crate) fn detach_source_consumers(&mut self, dep: CompactDep) {
        let mut detached: Vec<(NodeRef, crate::node::ConsumerKind)> = Vec::new();
        {
            let (arena, mut view) = self.reactive.consumers_view();
            arena.detach_source(dep, &mut view, |node, kind| {
                detached.push((node, kind));
            });
        }
        for (node, kind) in detached {
            if let Some(tree) = self.nodes.tree_of(node) {
                self.mark_node_dirty(tree, node, kind);
            }
        }
    }

    pub(super) fn mark_node_dirty(
        &mut self,
        tree: TreeKey,
        node: NodeRef,
        kind: crate::node::ConsumerKind,
    ) {
        match kind {
            crate::node::ConsumerKind::Binding | crate::node::ConsumerKind::Editor => {
                self.mark_value_node_dirty(tree, node);
            }
            crate::node::ConsumerKind::Structural => {
                self.invalidate_structure_node(tree, node);
            }
        }
    }

    /// 处理器写入证据；在派发前取一次、在 turn 的收尾 flush 之后比较。
    ///
    /// 真实值失效在传播到已挂载绑定的一刻记入 `visible_writes`（直接消
    /// 费者，或 memo 链重算出不同值的那一跳）；被本 runtime 观察的 Store
    /// 的非空提交进入 `PendingChanges` 并计入 `net_commits`。本地默认只标
    /// 元素，不改变这两项；等值写入与相等重算同样不计入。收尾 flush 会继续
    /// 传播 memo 链，所以证据窗口必须覆盖到 flush 之后，不能只看 handler
    /// 返回的时刻。
    pub(super) fn write_witness(&mut self) -> WriteWitness {
        WriteWitness {
            visible_writes: self.visible_writes,
            net_commits: self.pending.borrow().net_commits(),
        }
    }

    /// 登记一个通用行 Store 的类型擦除读取器；同一 Store 重复登记覆盖。
    pub(crate) fn register_store_reader(&mut self, store: StoreId, reader: StoreReader) {
        self.store_readers.insert(store, reader);
    }

    /// 把 `pending` 中尚未同步的 Store 净变化推进到响应式依赖图（投影、过滤与精确字段），
    /// 保证处理器内写后即读 `memo` 与 flush step 0 共享同一幂等同步路径且不重复推进版本。
    pub(crate) fn apply_pending_store_deps(&mut self) {
        if !self.pending_deps_dirty.get() {
            return;
        }
        let pending = Rc::clone(&self.pending);
        let entries: Vec<(StoreId, ChangeSet)> = {
            let mut pending = pending.borrow_mut();
            let start = pending.applied_deps.min(pending.log.len());
            let entries = pending.log[start..]
                .iter()
                .filter(|entry| !entry.changes.is_empty())
                .map(|entry| (entry.store, entry.changes.clone()))
                .collect();
            pending.applied_deps = pending.log.len();
            pending.deps_dirty.set(false);
            entries
        };
        let runtime = self.id;
        for (store, changes) in entries {
            if let Some(proj_id) = self.reactive.projections.lookup(store) {
                self.bump_compact(CompactDep::projection(proj_id));
            }
            if !changes.inserted.is_empty() || !changes.removed.is_empty() || changes.order {
                let filter_ids: Vec<u32> = self.reactive.filters.ids_for_store(store).to_vec();
                for fid in filter_ids {
                    self.bump_compact(CompactDep::filter(fid));
                }
            } else {
                let mut filter_ids: Vec<u32> = Vec::new();
                for filter in &changes.membership {
                    if let Some(fid) = self.reactive.filters.lookup(store, *filter) {
                        filter_ids.push(fid);
                    }
                }
                for fid in filter_ids {
                    self.bump_compact(CompactDep::filter(fid));
                }
            }
            // 仅对已有行的变更字段与删除行推进字段依赖；新插入行的 `RowId` 在提交前
            // 尚未返回给调用方，不存在可观察到该新行字段的既有 `Field` 依赖条目。
            for (row, field) in &changes.fields {
                let key = crate::node::FieldKey::new(runtime, store, Some(*row), *field);
                self.bump_field_if_observed(key);
            }
            let store_idx = store.index();
            for row in &changes.removed {
                let observed: Vec<u32> = self.reactive.fields.observed_ids_for_row(*row).to_vec();
                for fid in observed {
                    let matches_store = self
                        .reactive
                        .fields
                        .get(fid)
                        .is_some_and(|e| e.key.store == store_idx);
                    if matches_store {
                        self.bump_compact(CompactDep::field(fid));
                    }
                }
            }
        }
    }

    /// 回收已释放 Store 的读取器条目与无订阅过滤依赖槽位。
    ///
    /// `Field` 句柄按 `StoreId` 读取；Store 的最后一个句柄释放后，条目不再
    /// 命中任何行，保留它只会让映射随 Store churn 增长。读取器只持弱引用，
    /// 这里按存活探测剔除，并同步回收已无订阅者的过滤依赖槽。
    ///
    /// 回收会改变已释放 Store 的读取分类：条目存在时未知字段返回
    /// [`ModelFieldRead::UnknownField`]，回收后同一句柄返回
    /// [`ModelFieldRead::MissingRow`]。两者都是“读不到值”的 typed fault；
    /// 已释放 Store 的句柄不具备可观察的 schema，因此不承诺区分。
    pub(crate) fn prune_store_readers(&mut self) {
        let mut dead_stores = Vec::new();
        self.store_readers.retain(|&store, reader| {
            if reader.is_live() {
                true
            } else {
                dead_stores.push(store);
                false
            }
        });
        for store in dead_stores {
            self.reactive.filters.prune_store(store);
        }
    }

    /// 按 StoreId 读取字段；未登记 Store 视为行不存在，未注册字段单独报告。
    pub(crate) fn read_model_field(
        &self,
        store: StoreId,
        row: RowId,
        field: FieldId,
    ) -> ModelFieldRead {
        let Some(reader) = self.store_readers.get(&store) else {
            return ModelFieldRead::MissingRow;
        };
        if !reader.field_ids.contains(&field) {
            return ModelFieldRead::UnknownField;
        }
        match reader.read(row, field) {
            Some(value) => ModelFieldRead::Value(value),
            None => ModelFieldRead::MissingRow,
        }
    }

    /// 取走一个值节点的脏标记；求值失败时调用方会重新标脏。
    pub(crate) fn take_value_dirty(&mut self, tree: TreeKey, node: NodeRef) -> bool {
        self.dirty_value_nodes.remove(&(tree, node))
    }

    pub(crate) fn mark_value_node_dirty(&mut self, tree: TreeKey, node: NodeRef) {
        self.dirty_value_nodes.insert((tree, node));
        self.nodes
            .propagate_dirty(node, crate::node::DirtyFlags::SUBTREE_VALUE);
        self.invalidate_ancestor_show_values_round(node);
    }

    /// 取走一个结构触发节点的脏标记。
    pub(crate) fn take_structure_dirty(&mut self, tree: TreeKey, node: NodeRef) -> bool {
        self.dirty_structure_nodes.remove(&(tree, node))
    }

    /// 仅保留结构脏标记与 `structure_round`（用于失败/fault 后的延后重试，不在同一轮死循环）。
    pub(crate) fn mark_structure_node_dirty(&mut self, tree: TreeKey, node: NodeRef) {
        self.dirty_structure_nodes.insert((tree, node));
        self.nodes
            .propagate_dirty(node, crate::node::DirtyFlags::SUBTREE_STRUCTURE);
    }

    /// 响应式依赖变化引起的结构失效：标脏并清除本轮 `structure_round` 跳过标记，
    /// 使由 `SubtreeStructure` 观察者新触发的 `<Show>`/`<For>` 能在同一 turn 内立即收敛。
    pub(crate) fn invalidate_structure_node(&mut self, tree: TreeKey, node: NodeRef) {
        self.mark_structure_node_dirty(tree, node);
        let self_eval = self.subtree_structure.evaluating_structure_source == Some(node);
        if !self_eval {
            self.subtree_structure.structure_invalidation_epoch = self
                .subtree_structure
                .structure_invalidation_epoch
                .wrapping_add(1);
        }
        if let Ok(slot) = self.nodes.get(node)
            && slot.payload != NO_PAYLOAD
        {
            match slot.kind {
                Some(NodeKindTag::Show) => {
                    if let Some(show) = self.nodes.show_mut_opt(slot.payload) {
                        show.structure_round = u64::MAX;
                    } else if !self_eval {
                        self.subtree_structure
                            .pending_structure_round_resets
                            .insert(node);
                    }
                }
                Some(NodeKindTag::For) => {
                    if let Some(for_node) = self.nodes.for_node_mut_opt(slot.payload) {
                        for_node.structure_round = u64::MAX;
                    } else if !self_eval {
                        self.subtree_structure
                            .pending_structure_round_resets
                            .insert(node);
                    }
                }
                _ => {}
            }
        }
    }

    /// 刷新期发生跳过、fault 保留或 panic 后按剩余脏集无条件修复至根节点的祖先链标志。
    pub(crate) fn repropagate_dirty_flags(&mut self) {
        let structure: Vec<NodeRef> = self
            .dirty_structure_nodes
            .iter()
            .map(|(_, node)| *node)
            .collect();
        for node in structure {
            self.nodes
                .propagate_dirty(node, crate::node::DirtyFlags::SUBTREE_STRUCTURE);
        }
        let values: Vec<NodeRef> = self
            .dirty_value_nodes
            .iter()
            .map(|(_, node)| *node)
            .collect();
        for node in values {
            self.nodes
                .propagate_dirty(node, crate::node::DirtyFlags::SUBTREE_VALUE);
        }
    }

    /// 获取已挂载节点在 `SlotArena` 中的身份句柄，用于 O(1) 检查子树脏位。
    pub(crate) fn mounted_node_ref(&self, node: &MountedNode) -> Option<NodeRef> {
        match node {
            MountedNode::Text(payload) => Some(self.nodes.text(*payload).node),
            MountedNode::Element(id) => self.elements.get(*id).map(|e| e.id.node()),
            MountedNode::Component(id) => self.components.get(*id).map(|c| c.node),
            MountedNode::Show(payload) => Some(self.nodes.show(*payload).node),
            MountedNode::For(payload) => Some(self.nodes.for_node(*payload).node),
        }
    }

    /// 判断节点切片中是否存在任意带有指定子树脏位的节点。
    pub(crate) fn any_node_dirty(
        &self,
        nodes: &[MountedNode],
        flag: crate::node::DirtyFlags,
    ) -> bool {
        nodes.iter().any(|node| {
            self.mounted_node_ref(node)
                .is_some_and(|node_ref| self.nodes.has_dirty(node_ref, flag))
        })
    }

    /// 注册一个按键扇出选择器到当前 owner 并接入侵入式 `source_memo` 选择器链表。
    pub(crate) fn create_selector(
        &mut self,
        source_memo: u32,
        source_generation: u32,
        reconcile: crate::selector::SelectorReconcile,
    ) -> Result<(u32, u32), CreationError> {
        let owner = match self.implicit_creation_owner() {
            Ok(owner) => owner,
            Err(error) => {
                self.record_creation_error(error);
                if let Some(drop_item) = PendingDrop::from_selector(reconcile) {
                    self.pending_value_drops.push(drop_item);
                }
                return Err(error);
            }
        };
        let source_live = source_memo != crate::signal::REJECTED_SOURCE
            && self
                .reactive
                .memos_hot
                .get(source_memo as usize)
                .is_some_and(|hot| !hot.disposed() && hot.generation == source_generation);
        let last_synced_value_rev = if source_live {
            let hot = self.reactive.memos_hot[source_memo as usize];
            if hot.state() == crate::reactive::graph::MemoState::Clean
                && hot.outcome() == crate::reactive::graph::MemoOutcome::Value
            {
                Some(self.reactive.memos_value[source_memo as usize].value_rev)
            } else {
                None
            }
        } else {
            None
        };
        let needs_initial_sync = source_live && last_synced_value_rev.is_none();
        let (slot, generation) = if let Some(slot) = self.free_selectors.pop() {
            let cell = &mut self.selectors[slot as usize];
            let generation = cell.generation.wrapping_add(1);
            *cell = crate::selector::SelectorCell {
                disposed: false,
                owner,
                generation,
                source_memo,
                source_generation,
                last_synced_value_rev,
                prev_for_memo: SELECTOR_NONE,
                next_for_memo: SELECTOR_NONE,
                in_dirty_queue: needs_initial_sync,
                reconcile: Some(reconcile),
            };
            (slot, generation)
        } else {
            let slot = u32::try_from(self.selectors.len()).expect("selector arena exhausted");
            self.selectors.push(crate::selector::SelectorCell {
                disposed: false,
                owner,
                generation: 0,
                source_memo,
                source_generation,
                last_synced_value_rev,
                prev_for_memo: SELECTOR_NONE,
                next_for_memo: SELECTOR_NONE,
                in_dirty_queue: needs_initial_sync,
                reconcile: Some(reconcile),
            });
            (slot, 0)
        };
        if source_live {
            let old_head = self
                .reactive
                .memo_selectors_head
                .insert(source_memo, slot)
                .unwrap_or(SELECTOR_NONE);
            self.selectors[slot as usize].next_for_memo = old_head;
            if old_head != SELECTOR_NONE {
                self.selectors[old_head as usize].prev_for_memo = slot;
            }
            self.reactive.memos_hot[source_memo as usize].set_has_selectors(true);
            if needs_initial_sync {
                self.dirty_selectors.push((slot, generation));
            }
        }
        self.attach_to_owner_id(owner, Resource::Selector(slot, generation));
        Ok((slot, generation))
    }

    /// 从所属 `source_memo` 的侵入式链表中 O(1) 摘除单个选择器。
    pub(crate) fn unlink_selector_from_memo(&mut self, slot: u32) {
        let Some(cell) = self.selectors.get_mut(slot as usize) else {
            return;
        };
        let source_memo = cell.source_memo;
        let prev = cell.prev_for_memo;
        let next = cell.next_for_memo;
        cell.prev_for_memo = SELECTOR_NONE;
        cell.next_for_memo = SELECTOR_NONE;

        if prev != SELECTOR_NONE {
            if let Some(prev_cell) = self.selectors.get_mut(prev as usize) {
                prev_cell.next_for_memo = next;
            }
        } else if self.reactive.memo_selectors_head.get(&source_memo) == Some(&slot) {
            if next != SELECTOR_NONE {
                self.reactive.memo_selectors_head.insert(source_memo, next);
            } else {
                self.reactive.memo_selectors_head.remove(&source_memo);
                if let Some(hot) = self.reactive.memos_hot.get_mut(source_memo as usize) {
                    hot.set_has_selectors(false);
                }
            }
        }
        if next != SELECTOR_NONE
            && let Some(next_cell) = self.selectors.get_mut(next as usize)
        {
            next_cell.prev_for_memo = prev;
        }
    }

    /// 当某个 `Memo` 释放时，将其挂接的全部选择器从侵入式链表中解绑，防止复用槽位误接。
    pub(crate) fn detach_all_selectors_for_memo(&mut self, memo: u32) {
        let Some(mut curr) = self.reactive.memo_selectors_head.remove(&memo) else {
            return;
        };
        if let Some(hot) = self.reactive.memos_hot.get_mut(memo as usize) {
            hot.set_has_selectors(false);
        }
        while curr != SELECTOR_NONE {
            let cell = &mut self.selectors[curr as usize];
            let next = cell.next_for_memo;
            cell.prev_for_memo = SELECTOR_NONE;
            cell.next_for_memo = SELECTOR_NONE;
            curr = next;
        }
    }

    /// 存活选择器数量，用于限制选择器驱动的波次上限并捕获真正环路。
    pub(crate) fn live_selector_count(&self) -> usize {
        self.selectors.iter().filter(|sel| !sel.disposed).count()
    }

    /// 应用一批选择器计算出的布尔信号翻转；返回是否有至少一个存活信号值真正变化。
    pub(crate) fn apply_selector_flips(&mut self, flips: &[(u32, u32, bool)]) -> bool {
        let mut any_changed = false;
        for &(id, generation, value) in flips {
            if self.write_bool_signal_internal(id, generation, value) {
                any_changed = true;
            }
        }
        any_changed
    }

    pub(crate) fn create_owner(&mut self, parent: Option<u32>) -> u32 {
        let id = self.next_owner;
        self.next_owner += 1;
        // 组件来源按创建时挂载的树决定隐藏/待决关闭时是否参与聚合；窗口根
        // owner 在 factory 的窗口树上下文中创建，同样按该窗口门控。
        let tree = self.building_tree;
        self.owners.insert(
            id,
            OwnerRecord {
                parent,
                children: Vec::new(),
                tree,
                resources: Vec::new(),
                elements: Vec::new(),
                components: Vec::new(),
                cleanups: Vec::new(),
                disposed: false,
            },
        );
        if let Some(parent) = parent
            && let Some(record) = self.owners.get_mut(&parent)
        {
            record.children.push(id);
        }
        id
    }

    /// 从树上摘除一个 owner 子树，把资源释放与 cleanup 交给
    /// [`drain_disposals`] 在 State 借用之外执行。
    ///
    /// 子 owner 先入队，批次按后序执行：子 cleanup 先于父 cleanup，且全部
    /// cleanup 都在本批次资源释放之前运行，因此仍可读取存活状态。这样
    /// 已卸载分支的旧回调不会命中新一代界面，用户代码也不会在
    /// `RefCell<State>` 被借用时重入 runtime。
    pub(crate) fn dispose_owner(&mut self, id: u32) {
        let Some(record) = self.owners.get_mut(&id) else {
            return;
        };
        if record.disposed {
            return;
        }
        record.disposed = true;
        let children = std::mem::take(&mut record.children);
        let resources = std::mem::take(&mut record.resources);
        let elements = std::mem::take(&mut record.elements);
        let components = std::mem::take(&mut record.components);
        let cleanups = std::mem::take(&mut record.cleanups);
        let parent = record.parent;
        // 观察登记与 `<For>` 行索引属于 owner；释放后旧句柄不命中任何条目。
        self.remove_owner_observations(id);
        self.for_row_owners.remove(&id);

        // 随 owner 释放的行带请求不会再有宿主读取；同时丢弃，避免窗口化
        // For 反复挂载/卸载时累积失效请求。
        if let Some(bands) = self.owner_bands.remove(&id) {
            for band in bands {
                self.row_windows.remove(&band);
            }
        }
        for child in children {
            self.dispose_owner(child);
        }
        // 槽位只保留 NodeId tombstone：旧 NodeId 仍是 Stale，新挂载换
        // generation 后复用槽位，挂载次数不再决定常驻内存。
        for slot in elements {
            self.retire_element(slot);
        }
        for slot in components {
            self.retire_component(slot);
        }
        if id == 0 {
            for (_, parked) in self.pending_exit_finished.drain(..) {
                self.pending_value_drops
                    .push(PendingDrop::BoxAny(Box::new(parked.event)));
            }
        }
        if id != 0 {
            if let Some(parent) = parent
                && let Some(record) = self.owners.get_mut(&parent)
            {
                record.children.retain(|child| *child != id);
            }
            self.owners.remove(&id);
        }
        self.pending_disposals.push(Disposal {
            cleanups,
            resources,
        });
    }

    /// 释放 owner 直接持有的资源。
    /// 应用 owner 当前登记的资源数；失败的 setup/挂载用它做回滚检查点。
    pub(crate) fn owner_resource_mark(&self, owner: u32) -> usize {
        self.owners
            .get(&owner)
            .map_or(0, |record| record.resources.len())
    }

    /// 该 owner 当前登记的 cleanup 数；失败尝试只回滚此后新增的回调。
    pub(crate) fn owner_cleanup_mark(&self, owner: u32) -> usize {
        self.owners
            .get(&owner)
            .map_or(0, |record| record.cleanups.len())
    }

    /// 把应用 owner 回滚到检查点。
    ///
    /// 只释放本次失败的 setup/挂载**新登记**到 owner 0 的资源；attempt 之前
    /// 由应用显式创建（`Runtime::signal_in(app_owner(), …)`）的资源保留并
    /// 继续可读，因为失败的是挂载尝试，不是应用 owner 本身。本次尝试登记的
    /// cleanup 与资源一起进入释放批次：cleanup 先在 State 借用之外按逆序
    /// 运行，之后才释放本次尝试的资源。失败的根挂载把未提交的绑定表一并
    /// 丢弃；已提交的根树保留自己的表。已释放 Store 的类型擦除读取器也
    /// 在这里回收，反复失败的重试不会让原始映射增长。
    pub(super) fn release_root_resources_since(&mut self, mark: usize, cleanup_mark: usize) {
        let (resources, cleanups) = self
            .owners
            .get_mut(&0)
            .map(|record| {
                let mark = mark.min(record.resources.len());
                let cleanup_mark = cleanup_mark.min(record.cleanups.len());
                (
                    record.resources.split_off(mark),
                    record.cleanups.split_off(cleanup_mark),
                )
            })
            .unwrap_or_default();
        // 失败尝试登记的 cleanup 属于这次回滚：与资源一起进入释放批次，
        // 在 State 借用之外按注册逆序运行，然后才释放本次尝试的资源。
        // cleanup 因此仍能读取失败前创建、尚未释放的 Signal/Memo；应用
        // owner 本身保持存活，后续 retry 不受影响。
        if !resources.is_empty() || !cleanups.is_empty() {
            self.pending_disposals.push(Disposal {
                cleanups,
                resources,
            });
        }
        if !self.trees.contains_key(&TreeSlot::Root)
            && let Some(tree) = self.arena_trees.get(&TreeSlot::Root).copied()
        {
            self.nodes.drop_binding_table(tree);
        }
        self.prune_store_readers();
    }

    /// 树的所有节点释放后丢弃它的绑定表；重新打开窗口会建立新表。
    pub(super) fn drop_tree_binding_table(&mut self, slot: TreeSlot) {
        if let Some(tree) = self.arena_trees.get(&slot).copied() {
            self.nodes.drop_binding_table(tree);
        }
    }

    /// 读取外观；memo 计算期间记为依赖。
    pub(crate) fn read_appearance(&mut self) -> Appearance {
        if self.phase == Phase::Memo {
            self.reactive.note_dep_if_eval(CompactDep::appearance());
        }
        self.appearance
    }

    /// 更新外观；变化时只失效依赖外观的 memo。
    pub(crate) fn set_appearance(&mut self, appearance: Appearance) {
        if self.appearance == appearance {
            return;
        }
        self.appearance = appearance;
        self.mark_all_trees_changed();
        self.bump_compact(CompactDep::appearance());
    }

    pub(crate) fn owner_is_within(&self, owner: u32, ancestor: u32) -> bool {
        let mut current = Some(owner);
        while let Some(id) = current {
            if id == ancestor {
                return true;
            }
            current = self.owners.get(&id).and_then(|record| record.parent);
        }
        false
    }

    /// 把一个已经从槽位或任务记录摘除的用户值登记到延迟析构队列。
    ///
    /// 窗口处理器闭包、任务的 continuation 与完成值都可能捕获带 `Drop`
    /// 的用户值；被拒绝的窗口处理器、cleanup 与 Signal 写入值同样经由这里
    /// 入队。取消任务、注册处理器与公开 API 的拒绝都发生在 `State` 借用内，
    /// 不能就地析构：析构放在同一借用之外，与 owner 资源释放使用同一条
    /// panic 收敛路径（单条 panic 记为 `CleanupPanicked`，其余值继续析构）。
    pub(crate) fn defer_value_drop<T: 'static>(&mut self, value: Option<T>) {
        if let Some(value) = value
            && let Some(drop_item) = PendingDrop::from_box(value)
        {
            self.pending_value_drops.push(drop_item);
        }
    }

    pub(crate) fn has_tree(&mut self) -> bool {
        !self.trees.is_empty()
    }

    pub(super) fn context_error(fault: ContextFault) -> MountError {
        MountError::Context {
            operation: fault.operation,
            phase: fault.phase,
        }
    }

    pub(super) fn find_element(&self, target: &FindTarget) -> Option<usize> {
        let active = self.active_tree_key();
        if let Some(tree) = active.and_then(|key| self.trees.get(&key))
            && let Some(element) = find_element(self, &tree.nodes, target)
        {
            return Some(element);
        }
        self.trees
            .iter()
            .filter(|(key, _)| Some(**key) != active)
            .find_map(|(_, tree)| find_element(self, &tree.nodes, target))
    }

    pub(super) fn put_event(&mut self, id: usize, event: Event) {
        // 派发期间元素可能已被卸载并复用槽位；只有槽位仍为空时才放回，
        // 否则交给新挂载的处理器。
        if self.events.get(id).is_some_and(Option::is_none) {
            self.events[id] = Some(event);
        }
    }

    pub(super) fn update_local(&mut self, element: usize, value: LocalUpdate) {
        match (self.element_local_mut(element), value) {
            (LocalState::TextInput(editor), LocalUpdate::Input(value)) => {
                let length = value.chars().count();
                editor.value = value;
                editor.caret = length;
                editor.anchor = length;
                editor.selection = None;
                // 整体替换是外部编辑：丢弃在途派发，等待绑定确认新值。
                editor.lineage.discard_pending();
            }
            (LocalState::Checkbox { checked }, LocalUpdate::Change(value)) => {
                *checked = value;
            }
            _ => return,
        }
        self.mark_element_changed(element);
        // 受控控件的本地值必须与绑定值对账；处理器没有写入时也要回滚。
        self.mark_element_value_dirty(element);
    }

    pub(super) fn text_input(&self, target: &FindTarget) -> Option<usize> {
        let element = self.find_element(target)?;
        match self.element_local(element) {
            LocalState::TextInput(editor) => Some(editor.caret),
            _ => None,
        }
    }

    /// 只校验控件类型：组合中的取消必须对已禁用的输入仍然可用。
    pub(super) fn require_text_input(
        &self,
        node: NodeId,
        element: usize,
        operation: NodeOperation,
    ) -> Result<(), DispatchError> {
        if matches!(self.element_local(element), LocalState::TextInput(_)) {
            Ok(())
        } else {
            Err(DispatchError::WrongKind { node, operation })
        }
    }

    /// 文本输入且未禁用；不检查组合状态。
    pub(super) fn require_enabled_text_input(
        &self,
        node: NodeId,
        element: usize,
        operation: NodeOperation,
    ) -> Result<(), DispatchError> {
        self.require_text_input(node, element, operation)?;
        if self.element_effectively_disabled(element) {
            return Err(DispatchError::Rejected {
                node,
                operation,
                reason: "text input is disabled",
            });
        }
        Ok(())
    }

    /// 可编辑的文本输入：文本输入、未禁用、未只读、未在组合中。
    ///
    /// 只阻止本地编辑；程序化整体替换（`input`）与外部值重置不受影响。
    pub(super) fn require_editable_text_input(
        &self,
        node: NodeId,
        element: usize,
        operation: NodeOperation,
    ) -> Result<(), DispatchError> {
        self.require_selectable_text_input(node, element, operation)?;
        if self.editor_config(element).read_only {
            return Err(DispatchError::Rejected {
                node,
                operation,
                reason: "text input is read-only",
            });
        }
        Ok(())
    }

    /// 可进入组合的文本输入：启用且未只读。
    ///
    /// 只读输入不接受 IME 组合；组合期间切换只读会让更新与提交被拒绝，
    /// 已存在的 preedit 保持到下一次取消或焦点移动。
    pub(super) fn require_composable_text_input(
        &self,
        node: NodeId,
        element: usize,
        operation: NodeOperation,
    ) -> Result<(), DispatchError> {
        self.require_enabled_text_input(node, element, operation)?;
        if self.editor_config(element).read_only {
            return Err(DispatchError::Rejected {
                node,
                operation,
                reason: "text input is read-only",
            });
        }
        Ok(())
    }

    /// 可放置 caret/selection 的文本输入：文本输入、未禁用、未在组合中。
    ///
    /// 只读输入仍可选择、复制与通过 UIA 读取，因此选择原语不走可编辑门禁。
    pub(super) fn require_selectable_text_input(
        &self,
        node: NodeId,
        element: usize,
        operation: NodeOperation,
    ) -> Result<(), DispatchError> {
        self.require_enabled_text_input(node, element, operation)?;
        if self.element_local(element).is_composing() {
            return Err(DispatchError::Rejected {
                node,
                operation,
                reason: "text input is composing",
            });
        }
        Ok(())
    }

    /// 组合中的文本输入；操作必须是组合终态或更新。
    pub(super) fn require_composing_text_input(
        &self,
        node: NodeId,
        element: usize,
        operation: NodeOperation,
    ) -> Result<(), DispatchError> {
        if self.element_local(element).is_composing() {
            Ok(())
        } else {
            Err(DispatchError::Rejected {
                node,
                operation,
                reason: "text input is not composing",
            })
        }
    }

    /// 把一个已分配过的 Node ID 解析回旧的元素存储槽位；不检查可见性。
    ///
    /// `NodeId` 的 arena 槽位与元素存储下标是两套空间，任何需要元素数据的
    /// 路径都必须经过这里，不能把 `slot()` 当下标使用。
    pub(crate) fn element_slot(&self, node: NodeId) -> Option<usize> {
        if node.runtime_id() != self.id {
            return None;
        }
        let slot = self
            .nodes
            .require_kind(node.node(), NodeKindTag::Element)
            .ok()?;
        let element = slot.payload as usize;
        self.elements
            .get(element)
            .is_some_and(|element| element.id == node)
            .then_some(element)
    }

    /// 解析一个存活的 Node ID；未知、已卸载与隐藏窗口分别报错，绝不猜测替代目标。
    pub(crate) fn element_for_node(&self, node: NodeId) -> Result<usize, DispatchError> {
        self.element_for_node_with(node, false)
    }

    /// 与 [`State::element_for_node`] 相同；`allow_suspended` 仅供取消 IME 组合使用，
    /// 否则用户无法从模态关闭提示中取消父窗口里已经开始的组合。
    pub(crate) fn element_for_node_with(
        &self,
        node: NodeId,
        allow_suspended: bool,
    ) -> Result<usize, DispatchError> {
        if node.runtime_id() != self.id {
            return Err(DispatchError::UnknownNode(node));
        }
        if !self.nodes.slot_exists(node.node()) {
            return Err(DispatchError::UnknownNode(node));
        }
        let Some(element) = self.element_slot(node) else {
            return Err(DispatchError::StaleNode(node));
        };
        match self.tree_for_element(element) {
            Some(key) if self.tree_is_visible(key) => {
                // 模态背景不接收任何目标级操作：焦点、指针、键盘与 UIA
                // 动作都在解析目标时统一拒绝。恢复路径按槽位直接写焦点，
                // 不经过这里。
                if self.element_is_inert(element) {
                    return Err(DispatchError::Inert(node));
                }
                if allow_suspended || self.element_accepts_input(element) {
                    Ok(element)
                } else {
                    Err(DispatchError::Suspended(node))
                }
            }
            Some(_) => Err(DispatchError::Hidden(node)),
            None => Err(DispatchError::StaleNode(node)),
        }
    }

    /// 原生控件、显式挂接 focus/blur 或声明有效 `tab-index` 的元素参与焦点管理；禁用与 `inert` 子树除外。
    pub(crate) fn is_focusable(&self, element: usize) -> bool {
        !self.element_effectively_disabled(element)
            && !self.element_has_inert_ancestor(element)
            && (self.element_is_inherently_focusable(element)
                || self.element_tab_index(element).is_some())
    }

    /// 元素本身的键盘可聚焦语义；`disabled` 与可见性由调用方另行组合。
    ///
    /// 挂载时已按类型化 intrinsic 与 focus/blur 槽写入语义投影，这里读取
    /// 同一份结果，不再按标签字符串重新判断。
    pub(super) fn element_is_inherently_focusable(&self, element: usize) -> bool {
        self.element_semantics(element).focusable()
    }

    /// 结算快照包含旧一代的全部挂载元素；某个控件当时禁用、本帧重新启用时仍可接任。
    pub(super) fn element_order(&self, key: TreeSlot) -> Vec<usize> {
        let mut order = Vec::new();
        if let Some(tree) = self.tree(key) {
            collect_elements(self, &tree.nodes, &mut order);
        }
        order
    }

    pub(super) fn element_is_mounted(&self, element: usize) -> bool {
        self.tree_for_element(element).is_some()
    }

    /// 元素索引是否仍代表同一个已挂载的 NodeId。
    ///
    /// 结算可能卸载触发事件的元素并在同一轮刷新中复用它的槽位；只检查
    /// “仍挂载”会把旧元素的本地状态读到新占用者身上。
    pub(super) fn element_is_current(&self, element: usize, node: NodeId) -> bool {
        self.elements
            .get(element)
            .is_some_and(|held| held.id == node)
            && self.element_is_mounted(element)
    }
}

impl ForData {
    /// 宿主可见行带的几何参数：声明的行高与上下 spacer 元素槽位。
    ///
    /// 只有窗口化 For 才发布行带（[`SnapshotRowBand`]）：行高与 spacer
    /// 同时存在时，快照才携带 `first_row`/`total_rows`，这两个字段也才
    /// 是已提交呈现的一部分。未窗口化 For 的 `total_rows` 会随静态行集
    /// 里从未挂载的已删除行变化，宿主看不到，不构成呈现变化。
    pub(super) fn host_row_band(&self) -> Option<(Length, usize, usize)> {
        let row_height = self.row_height?;
        let (top, bottom) = self.spacers?;
        Some((row_height, top, bottom))
    }

    /// For 持久簿记：驱动、已挂载行身份与窗口元数据。
    ///
    /// 行元素本身按挂载节点计；`committed_rows` 只持有共享投影的句柄，
    /// `RowSet` 数据在内存报告里单列。
    pub(super) fn bookkeeping_bytes(&self) -> usize {
        let per_item = std::mem::size_of::<RowId>()
            + std::mem::size_of::<MountedItem>()
            + std::mem::size_of::<Vec<MountedNode>>();
        std::mem::size_of::<Self>()
            + self.items.len() * per_item
            + self.order.capacity() * std::mem::size_of::<RowId>()
            + std::mem::size_of::<Option<RowSet>>()
    }
}

/// factory 在挂载期间创建的资源归 slot/分支自己的 Owner，而不是上一个组件。
///
/// 恢复通过 RAII guard 完成：factory panic 时 `current_owner` 也回到调用前的值。
pub(super) fn with_owner<R>(owner: u32, f: impl FnOnce() -> R) -> R {
    let _guard = OwnerGuard::enter(owner);
    f()
}

impl OwnerGuard {
    pub(super) fn enter(owner: u32) -> Self {
        let previous = with_state(|state| {
            let previous = state.current_owner;
            state.current_owner = Some(owner);
            previous
        });
        Self { previous }
    }
}

impl Drop for OwnerGuard {
    fn drop(&mut self) {
        with_state(|state| state.current_owner = self.previous);
    }
}

impl TreeContextGuard {
    pub(super) fn enter(key: TreeSlot) -> Self {
        let previous = with_state(|state| {
            let previous = state.building_tree;
            state.building_tree = Some(key);
            previous
        });
        Self { previous }
    }
}

impl Drop for TreeContextGuard {
    fn drop(&mut self) {
        with_state(|state| state.building_tree = self.previous);
    }
}

pub(super) fn with_tree_context<R>(key: TreeSlot, f: impl FnOnce() -> R) -> R {
    let _guard = TreeContextGuard::enter(key);
    f()
}

pub(super) fn find_element(
    state: &State,
    nodes: &[MountedNode],
    target: &FindTarget,
) -> Option<usize> {
    for node in nodes {
        match node {
            MountedNode::Text(_) => {}
            MountedNode::Element(id) => {
                let element = &state.elements[*id];
                let matches = match target {
                    FindTarget::Label(label) => state
                        .element_label_text(*id)
                        .is_some_and(|value| value == label),
                    FindTarget::Text(text) => element.children.iter().any(|child| {
                        matches!(
                            child,
                            MountedNode::Text(node)
                                if state.text_value(*node) == *text
                        )
                    }),
                };
                if matches {
                    return Some(*id);
                }
                if let Some(found) = find_element(state, &element.children, target) {
                    return Some(found);
                }
            }
            MountedNode::Component(id) => {
                if let Some(found) = find_element(state, &state.components[*id].children, target) {
                    return Some(found);
                }
            }
            MountedNode::Show(payload) => {
                let show = state.nodes.show(*payload);
                if let Some(branch) = &show.active
                    && let Some(found) = find_element(state, &branch.children, target)
                {
                    return Some(found);
                }
            }
            MountedNode::For(payload) => {
                let for_node = state.nodes.for_node(*payload);
                for key in &for_node.order {
                    if let Some(item) = for_node.items.get(key)
                        && let Some(found) = find_element(state, &item.children, target)
                    {
                        return Some(found);
                    }
                }
            }
        }
    }
    None
}

impl Runtime {
    /// 创建一个没有窗口、没有已挂载界面的运行时；使用生产单调时钟。
    pub fn new() -> Self {
        Self {
            state: Rc::new(RefCell::new(State::new(crate::clock::ClockSource::real()))),
        }
    }

    /// 用可推进的假时钟创建 runtime；headless 测试与确定性编排使用。
    ///
    /// 来源在构造时固定，挂载后不替换。调用方保留 [`crate::FakeClock`]
    /// 句柄推进读数，再通过 [`Runtime::dispatch_tick`] 结算到期工作；所有
    /// 行为适配器经 [`Runtime::clock`] 读到同一个来源。
    pub fn with_clock(clock: crate::FakeClock) -> Self {
        Self {
            state: Rc::new(RefCell::new(State::new(crate::clock::ClockSource::fake(
                clock,
            )))),
        }
    }

    /// 应用 owner：`Runtime::setup` 创建的 Signal、Memo 与 Store 归属它，
    /// 窗口关闭后仍存活；`Runtime::quit` 结束时释放它并运行它的 cleanup。
    pub fn app_owner(&self) -> Owner {
        Owner::new(self.state.borrow().id, 0)
    }

    /// 以显式 owner 创建 Signal。
    ///
    /// 用于事件处理器、任务 continuation 与 memo 计算等不以隐式 `signal()`
    /// 创建资源的阶段；owner 必须属于本 runtime 且尚未释放，cleanup 期间
    /// 一律拒绝。资源随该 owner 释放。
    pub fn signal_in<T: crate::signal::ReactiveValue>(
        &self,
        owner: Owner,
        value: T,
    ) -> Result<crate::signal::Signal<T>, CreationError> {
        let state = self.state.clone();
        context::install(&state, || crate::signal::signal_in(owner, value))
    }

    /// 以显式 owner 创建 Memo；规则同 [`Runtime::signal_in`]。
    pub fn memo_in<T: crate::signal::ReactiveValue>(
        &self,
        owner: Owner,
        compute: impl Fn() -> T + 'static,
    ) -> Result<crate::signal::Memo<T>, CreationError> {
        let state = self.state.clone();
        context::install(&state, || crate::signal::memo_in(owner, compute))
    }

    /// 当前挂载上下文：组件 setup、窗口 factory 与结构 factory 期间
    /// （`Phase::Setup`/`Phase::Binding`）可用。
    ///
    /// 把 `cx.owner()` 交给之后的事件处理器或任务 continuation，再用
    /// [`Runtime::signal_in`]/[`Runtime::memo_in`] 显式创建资源。没有当前
    /// owner（例如事件与空闲阶段）返回 [`CreationError::NoOwner`]；有 owner
    /// 但阶段禁止（memo、任务交付）返回 [`CreationError::ForbiddenPhase`]；
    /// cleanup 期间返回 [`CreationError::Cleanup`]。显式创建能力必须从挂载期
    /// 传出去，不能在 memo/事件阶段现场取得。
    pub fn mount_cx(&self) -> Result<MountCx<'_>, CreationError> {
        let state = self.state.borrow();
        if state.disposing > 0 {
            return Err(CreationError::Cleanup);
        }
        let Some(slot) = state.current_owner else {
            return Err(CreationError::NoOwner { phase: state.phase });
        };
        if !matches!(state.phase, Phase::Setup | Phase::Binding) {
            return Err(CreationError::ForbiddenPhase { phase: state.phase });
        }
        Ok(MountCx::new(Owner::new(state.id, slot)))
    }
}

impl Default for Runtime {
    fn default() -> Self {
        Self::new()
    }
}

pub(super) fn contains_element(state: &State, nodes: &[MountedNode], wanted: usize) -> bool {
    nodes.iter().any(|node| match node {
        MountedNode::Text(_) => false,
        MountedNode::Element(id) => {
            *id == wanted || contains_element(state, &state.elements[*id].children, wanted)
        }
        MountedNode::Component(id) => {
            contains_element(state, &state.components[*id].children, wanted)
        }
        MountedNode::Show(payload) => {
            let show = state.nodes.show(*payload);
            show.active
                .as_ref()
                .is_some_and(|branch| contains_element(state, &branch.children, wanted))
        }
        MountedNode::For(payload) => {
            let for_node = state.nodes.for_node(*payload);
            if for_node
                .spacers
                .is_some_and(|(top, bottom)| top == wanted || bottom == wanted)
            {
                return true;
            }
            for_node.order.iter().any(|key| {
                for_node
                    .items
                    .get(key)
                    .is_some_and(|item| contains_element(state, &item.children, wanted))
            })
        }
    })
}

pub(super) fn collect_band_keys(state: &State, nodes: &[MountedNode], out: &mut BTreeSet<u64>) {
    for node in nodes {
        match node {
            MountedNode::Text(_) => {}
            MountedNode::Element(id) => {
                collect_band_keys(state, &state.elements[*id].children, out);
            }
            MountedNode::Component(id) => {
                collect_band_keys(state, &state.components[*id].children, out);
            }
            MountedNode::Show(payload) => {
                let show = state.nodes.show(*payload);
                if let Some(branch) = &show.active {
                    collect_band_keys(state, &branch.children, out);
                }
            }
            MountedNode::For(payload) => {
                let for_node = state.nodes.for_node(*payload);
                // 只有声明了 `row-height` 的 For 才发布行带；其他 For 的键
                // 不是宿主可以寻址的窗口。
                if for_node.row_height.is_some() {
                    out.insert(for_node.band);
                }
                for key in &for_node.order {
                    if let Some(item) = for_node.items.get(key) {
                        collect_band_keys(state, &item.children, out);
                    }
                }
            }
        }
    }
}

pub(super) fn find_for_payload(state: &State, nodes: &[MountedNode], band: u64) -> Option<u32> {
    for node in nodes {
        match node {
            MountedNode::Text(_) => {}
            MountedNode::Element(id) => {
                if let Some(payload) = find_for_payload(state, &state.elements[*id].children, band)
                {
                    return Some(payload);
                }
            }
            MountedNode::Component(id) => {
                if let Some(payload) =
                    find_for_payload(state, &state.components[*id].children, band)
                {
                    return Some(payload);
                }
            }
            MountedNode::Show(payload) => {
                let show = state.nodes.show(*payload);
                if let Some(branch) = &show.active
                    && let Some(payload) = find_for_payload(state, &branch.children, band)
                {
                    return Some(payload);
                }
            }
            MountedNode::For(payload) => {
                let for_node = state.nodes.for_node(*payload);
                if for_node.band == band && for_node.row_height.is_some() {
                    return Some(*payload);
                }
                for key in &for_node.order {
                    if let Some(item) = for_node.items.get(key)
                        && let Some(payload) = find_for_payload(state, &item.children, band)
                    {
                        return Some(payload);
                    }
                }
            }
        }
    }
    None
}

pub(super) fn contains_band(state: &State, nodes: &[MountedNode], band: u64) -> bool {
    nodes.iter().any(|node| match node {
        MountedNode::Text(_) => false,
        MountedNode::Element(id) => contains_band(state, &state.elements[*id].children, band),
        MountedNode::Component(id) => contains_band(state, &state.components[*id].children, band),
        MountedNode::Show(payload) => {
            let show = state.nodes.show(*payload);
            show.active
                .as_ref()
                .is_some_and(|branch| contains_band(state, &branch.children, band))
        }
        MountedNode::For(payload) => {
            let for_node = state.nodes.for_node(*payload);
            // 只有声明了 `row-height` 的 For 才发布行带；其他 For 的键
            // 不是宿主可以寻址的窗口。
            (for_node.band == band && for_node.row_height.is_some())
                || for_node.order.iter().any(|key| {
                    for_node
                        .items
                        .get(key)
                        .is_some_and(|item| contains_band(state, &item.children, band))
                })
        }
    })
}
