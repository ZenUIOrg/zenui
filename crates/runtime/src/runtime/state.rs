//! runtime `state` 子模块。
//!
//! 状态与归属：State 的 arena、owner/resource、树槽位、元素访问器与
//! 引擎级结算辅助。

use super::input::*;
use super::observe::*;
use super::*;

impl NodeArena {
    pub(super) fn new() -> Self {
        Self {
            slots: SlotArena::new(),
            next_tree: 1,
            tags: Vec::new(),
            tag_ids: BTreeMap::new(),
            elements: Vec::new(),
            texts: Pool::new(),
            shows: Pool::new(),
            forces: Pool::new(),
            aux: AuxArenas::new(),
            binding_tables: BTreeMap::new(),
        }
    }

    pub(super) fn binding_table(&self, tree: TreeKey) -> Option<&BindingTable> {
        self.binding_tables.get(&tree)
    }

    pub(super) fn binding_table_mut(&mut self, tree: TreeKey) -> &mut BindingTable {
        self.binding_tables
            .entry(tree)
            .or_insert_with(BindingTable::new)
    }

    /// 树的全部节点释放后丢弃绑定表；重新打开同一个树槽位会建立空表。
    pub(super) fn drop_binding_table(&mut self, tree: TreeKey) {
        if let Some(table) = self.binding_tables.remove(&tree) {
            debug_assert_eq!(
                table.live(),
                0,
                "a retired tree releases every binding slot"
            );
        }
    }

    pub(super) fn tree_of(&self, node: NodeRef) -> Option<TreeKey> {
        self.slots.get(node).ok().map(|slot| slot.tree)
    }

    pub(super) fn binding_list_mut(&mut self, id: BindingListId) -> &mut BindingList {
        self.aux
            .binding_lists
            .get_mut(id.raw())
            .expect("element binding-list handles stay live until the element is retired")
    }

    /// 释放一个直接引用；绑定表已随树丢弃时是静默无操作。
    pub(super) fn release_binding(&mut self, tree: TreeKey, reference: BindingRef) {
        if let Some(table) = self.binding_tables.get_mut(&tree) {
            let released = table.release(reference);
            debug_assert!(released, "a mounted binding slot is live");
        }
    }

    /// 释放元素的整张绑定列表和其中每个槽，列表本身由 `AuxArenas` 归还。
    pub(super) fn release_binding_list(&mut self, tree: TreeKey, id: BindingListId) {
        let Some(list) = self.aux.binding_lists.get(id.raw()) else {
            return;
        };
        if let Some(table) = self.binding_tables.get_mut(&tree) {
            for (_, reference) in list.iter() {
                let released = table.release(reference);
                debug_assert!(released, "a mounted element binding slot is live");
            }
        }
    }

    /// 分配一棵树的稳定键；耗尽时是 fatal 开发期错误。
    pub(super) fn allocate_tree(&mut self) -> TreeKey {
        let key = TreeKey::from_raw(self.next_tree);
        self.next_tree = self
            .next_tree
            .checked_add(1)
            .expect("tree key space exhausted");
        key
    }

    pub(super) fn insert(
        &mut self,
        kind: NodeKindTag,
        payload: u32,
        tree: TreeKey,
        parent: Option<NodeRef>,
    ) -> Result<NodeRef, crate::node::NodeError> {
        self.slots.insert(kind, payload, tree, parent)
    }

    pub(super) fn get(
        &self,
        node: NodeRef,
    ) -> Result<&crate::node::NodeSlot, crate::node::NodeError> {
        self.slots.get(node)
    }

    pub(super) fn require_kind(
        &self,
        node: NodeRef,
        kind: NodeKindTag,
    ) -> Result<&crate::node::NodeSlot, crate::node::NodeError> {
        self.slots.require_kind(node, kind)
    }

    pub(super) fn set_payload(
        &mut self,
        node: NodeRef,
        payload: u32,
    ) -> Result<(), crate::node::NodeError> {
        self.slots.set_payload(node, payload)
    }

    pub(super) fn propagate_dirty(&mut self, node: NodeRef, flag: crate::node::DirtyFlags) {
        self.slots.propagate_dirty(node, flag);
    }

    pub(super) fn propagate_dirty_to_root(&mut self, node: NodeRef, flag: crate::node::DirtyFlags) {
        self.slots.propagate_dirty_to_root(node, flag);
    }

    #[inline]
    pub(super) fn has_dirty(&self, node: NodeRef, flag: crate::node::DirtyFlags) -> bool {
        self.slots.has_dirty(node, flag)
    }

    #[inline]
    pub(super) fn clear_dirty(&mut self, node: NodeRef, flag: crate::node::DirtyFlags) {
        self.slots.clear_dirty(node, flag);
    }

    /// 释放节点身份、它的 payload、绑定槽与辅助列表；重复释放无操作。
    ///
    /// 返回随 payload 一起摘除、需要调用方在 State 借用之外析构的用户值
    /// （Show/For 的 factory 与行驱动）。文本与元素 payload 只含绑定句柄与
    /// 静态数据，直接在这里释放。
    pub(super) fn release(&mut self, node: NodeRef) -> Vec<Box<dyn Any>> {
        let mut deferred: Vec<Box<dyn Any>> = Vec::new();
        if let Ok(slot) = self.slots.get(node) {
            let kind = slot.kind;
            let payload = slot.payload;
            let tree = slot.tree;
            match kind {
                Some(NodeKindTag::Element) => {
                    if let Some(data) = self
                        .elements
                        .get_mut(payload as usize)
                        .and_then(Option::take)
                    {
                        self.release_binding_list(tree, data.aux.bindings);
                        self.aux.release(data.aux);
                    }
                }
                Some(NodeKindTag::Text) => {
                    if let Some(data) = self.texts.release(payload) {
                        self.release_binding(data.tree, data.binding);
                    }
                }
                Some(NodeKindTag::Show) => {
                    if let Some(data) = self.shows.release(payload) {
                        self.release_binding(tree, data.when);
                        deferred.push(Box::new(data));
                    }
                }
                Some(NodeKindTag::For) => {
                    if let Some(data) = self.forces.release(payload) {
                        if let MountedForRows::Read(binding) = &data.rows {
                            self.release_binding(tree, *binding);
                        }
                        deferred.push(Box::new(data));
                    }
                }
                _ => {}
            }
        }
        self.slots.release(node);
        deferred
    }

    pub(super) fn reserve_text(&mut self, data: TextData) -> u32 {
        self.texts.reserve(data)
    }

    pub(super) fn text(&self, payload: u32) -> &TextData {
        self.texts
            .get(payload)
            .expect("a live text node has a text payload")
    }

    pub(super) fn reserve_show(&mut self, data: ShowData) -> u32 {
        self.shows.reserve(data)
    }

    pub(super) fn show(&self, payload: u32) -> &ShowData {
        self.shows
            .get(payload)
            .expect("a live Show node has a Show payload")
    }

    pub(super) fn take_show(&mut self, payload: u32) -> ShowData {
        self.shows
            .take(payload)
            .expect("a live Show node has a Show payload")
    }

    pub(super) fn put_show(&mut self, payload: u32, data: ShowData) {
        self.shows.put(payload, data);
    }

    pub(super) fn reserve_for(&mut self, data: ForData) -> u32 {
        self.forces.reserve(data)
    }

    pub(super) fn for_node(&self, payload: u32) -> &ForData {
        self.forces
            .get(payload)
            .expect("a live For node has a For payload")
    }

    pub(super) fn take_for(&mut self, payload: u32) -> ForData {
        self.forces
            .take(payload)
            .expect("a live For node has a For payload")
    }

    pub(super) fn put_for(&mut self, payload: u32, data: ForData) {
        self.forces.put(payload, data);
    }

    pub(super) fn slot_exists(&self, node: NodeRef) -> bool {
        self.slots.slot_exists(node)
    }

    pub(super) fn live(&self) -> usize {
        self.slots.live()
    }

    pub(super) fn storage_len(&self) -> usize {
        self.slots.storage_len()
    }

    pub(super) fn intern_tag(&mut self, tag: &'static str) -> TagId {
        if let Some(id) = self.tag_ids.get(tag) {
            return *id;
        }
        let id = TagId::from_index(self.tags.len());
        self.tags.push(tag);
        self.tag_ids.insert(tag, id);
        id
    }

    pub(super) fn tag(&self, id: TagId) -> &'static str {
        self.tags
            .get(id.raw() as usize)
            .copied()
            .expect("tag ids come from this registry")
    }

    pub(super) fn place_element_data(&mut self, slot: usize, data: ElementData) {
        if slot == self.elements.len() {
            self.elements.push(Some(data));
        } else {
            debug_assert!(slot < self.elements.len(), "element slots are pinned");
            self.elements[slot] = Some(data);
        }
    }

    pub(super) fn element_data(&self, slot: usize) -> Option<&ElementData> {
        self.elements.get(slot).and_then(Option::as_ref)
    }

    pub(super) fn element_data_mut(&mut self, slot: usize) -> Option<&mut ElementData> {
        self.elements.get_mut(slot).and_then(Option::as_mut)
    }

    pub(super) fn reserve_element_aux(&mut self, seed: AuxSeed) -> AuxHandles {
        self.aux.reserve(seed)
    }

    pub(super) fn attrs(&self, id: AttrListId) -> &[MountedAttr] {
        self.aux.attrs.get(id.raw()).map_or(&[], Vec::as_slice)
    }

    pub(super) fn attrs_mut(&mut self, id: AttrListId) -> &mut Vec<MountedAttr> {
        self.aux
            .attrs
            .get_mut(id.raw())
            .expect("element attr handles stay live until the element is retired")
    }

    pub(super) fn events(&self, id: EventListId) -> &[usize] {
        self.aux.events.get(id.raw()).map_or(&[], Vec::as_slice)
    }

    pub(super) fn edit(&self, id: EditStateId) -> &LocalState {
        self.aux
            .edits
            .get(id.raw())
            .expect("element edit handles stay live")
    }

    pub(super) fn edit_mut(&mut self, id: EditStateId) -> &mut LocalState {
        self.aux
            .edits
            .get_mut(id.raw())
            .expect("element edit handles stay live")
    }

    pub(super) fn semantics(&self, id: SemanticsId) -> SnapshotSemantics {
        self.aux
            .semantics
            .get(id.raw())
            .cloned()
            .unwrap_or_default()
    }

    /// 当前存活的辅助句柄总数；测试用它验证元素卸载时的释放。
    #[cfg(test)]
    pub(super) fn aux_live(&self) -> usize {
        self.aux.live()
    }
}

impl fmt::Debug for NodeArena {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeArena")
            .field("live", &self.live())
            .field("storage", &self.storage_len())
            .field("aux_live", &self.aux.live())
            .finish()
    }
}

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
    pub(super) fn record(&mut self, store: StoreId, changes: &ChangeSet, updated: &[RowId]) {
        if changes.is_empty() && updated.is_empty() {
            return;
        }
        if !changes.is_empty() {
            self.net_commits = self.net_commits.wrapping_add(1);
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

    /// 净变化非空的提交所属 Store；通用投影 `For` 据此保守重跑。
    ///
    /// 只有相等写入的提交不改变成员、顺序或行数据，不重跑结构触发。
    pub(super) fn stores(&self) -> impl Iterator<Item = StoreId> + '_ {
        self.log
            .iter()
            .filter(|entry| !entry.changes.is_empty())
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
    pub(super) fn drain_consumed(&mut self, mark: usize) {
        self.log.drain(..mark.min(self.log.len()));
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

/// 在 State 借用之外执行已摘除 owner 的 cleanup、资源释放与用户值析构。
///
/// `with_state`/`with_state_of` 在闭包返回、释放借用后调用；cleanup 因此
/// 可以安全地通过公开句柄读取仍存活的 Signal/Memo。批次内先按后序执行
/// 全部 cleanup，再释放资源，保证父/子 cleanup 都能看到本批次的存活状态。
///
/// 资源释放只把 Signal/Memo 值、memo 计算闭包、事件处理器与 Show/For
/// factory 从槽位取出并放进 [`State::pending_value_drops`]；被拒绝的 API
/// 参数（创建值、memo 计算闭包、写入值、窗口处理器与 cleanup）同样在那里
/// 排队。真正的用户 `Drop` 在同一个借用之外逐个执行。单条 panic 收敛为
/// [`RuntimeDiagnostic::CleanupPanicked`]，同批次其余值继续析构，槽位已经
/// 回到 free list。
pub(crate) fn drain_disposals(state: &Rc<RefCell<State>>) {
    loop {
        let mut batch = {
            let mut borrowed = state.borrow_mut();
            if borrowed.pending_disposals.is_empty() {
                break;
            }
            std::mem::take(&mut borrowed.pending_disposals)
        };
        state.borrow_mut().disposing += 1;
        for disposal in &mut batch {
            // 同层 cleanup 按注册逆序执行；每条独立捕获 panic。
            for cleanup in disposal.cleanups.drain(..).rev() {
                if let Err(panic) = catch_panic(cleanup) {
                    state.borrow_mut().record_cleanup_panic(panic);
                }
            }
        }
        {
            let mut borrowed = state.borrow_mut();
            for disposal in &mut batch {
                borrowed.release_resources(std::mem::take(&mut disposal.resources));
            }
        }
        drop_pending_values(state);
        state.borrow_mut().disposing -= 1;
    }
    // 防御性收尾：析构登记不依赖释放批次的存在；登记后即使批次已经被
    // 内层 drain 取走，也要在借用之外执行。
    drop_pending_values(state);
}

/// 在 State 借用之外析构释放批次取出的用户值。
///
/// 每条 `Drop` 独立捕获 panic；panic 记为 `CleanupPanicked` 后继续析构
/// 同批次其余值。`Drop` 里重新进入 runtime（读取存活 Signal、cleanup）
/// 时借用已经释放，不会再触发 `RefCell` borrow panic。
pub(super) fn drop_pending_values(state: &Rc<RefCell<State>>) {
    loop {
        let values = std::mem::take(&mut state.borrow_mut().pending_value_drops);
        if values.is_empty() {
            return;
        }
        for value in values {
            if let Err(panic) = catch_panic(move || drop(value)) {
                state.borrow_mut().record_cleanup_panic(panic);
            }
        }
    }
}

/// 记录一个绑定来源的 memo 槽位；其他来源与惰性哨兵没有 memo 依赖。
pub(super) fn collect_slot_memo(slot: Option<ReadSlot>, live: &mut BTreeSet<u32>) {
    if let Some(ReadSlot::Memo(source)) = slot
        && source.id != crate::signal::REJECTED_SOURCE
    {
        live.insert(source.id);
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

    /// 已挂载绑定与结构触发直接引用的 memo，加上它们的 memo 依赖闭包。
    ///
    /// liveness 从每棵树的绑定槽出发；被卸载分支的槽已经归还绑定表，因此不会
    /// 把只被处理器或废弃节点读取的派生值提前结算。`quarantined` 行上的绑定
    /// 在本轮视为 non-live：它们的子树不再作为种子，只服务这些行的 memo
    /// （包括上游依赖）因此不会进入 worklist，边与订阅保留到结构提交。
    pub(crate) fn live_memo_set(&self, quarantined: &BTreeSet<RowId>) -> BTreeSet<u32> {
        let mut live = BTreeSet::new();
        for (slot, tree) in &self.trees {
            if let Some(tree_key) = self.arena_trees.get(slot) {
                self.collect_node_memos(*tree_key, &tree.nodes, quarantined, &mut live);
            }
        }
        for sel in &self.selectors {
            if !sel.disposed && sel.source_memo != crate::signal::REJECTED_SOURCE {
                live.insert(sel.source_memo);
            }
        }
        let mut stack: Vec<u32> = live.iter().copied().collect();
        while let Some(memo) = stack.pop() {
            let Some(cell) = self.memos.get(memo as usize) else {
                // 绑定槽可能保留已释放或被拒绝的来源；它没有可结算的依赖。
                live.remove(&memo);
                continue;
            };
            let list = cell.word.list();
            for key in self.memo_deps.slice(list) {
                if let DepKey::Memo(dep) = key
                    && live.insert(*dep)
                {
                    stack.push(*dep);
                }
            }
        }
        live
    }

    /// 当前 live 数据的内存报告；诊断与内存门禁使用。
    pub(crate) fn memory_report(&self) -> MemoryReport {
        use std::mem::size_of;

        let mut projections: Vec<&RowSet> = self
            .rowset_cache
            .iter()
            .flatten()
            .map(|cached| &cached.set)
            .collect();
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
        let signal_memo_bytes = self
            .signals
            .iter()
            .filter(|signal| !signal.disposed)
            .map(|signal| size_of::<crate::signal::SignalCell>() + signal.value_bytes)
            .sum::<usize>()
            + self
                .memos
                .iter()
                .filter(|memo| !memo.word.disposed())
                .map(|memo| {
                    size_of::<crate::signal::MemoCell>()
                        + memo.value_bytes()
                        // 依赖条目连续存放在 arena；按该列表的区间容量计。
                        + self.memo_deps.list_bytes(memo.word.list())
                })
                .sum::<usize>();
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
            live_memos: self
                .memos
                .iter()
                .filter(|memo| !memo.word.disposed())
                .count(),
            live_signals: self
                .signals
                .iter()
                .filter(|signal| !signal.disposed)
                .count(),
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
            signal_slots: self.signals.len(),
            memo_slots: self.memos.len(),
            free_signal_slots: self.free_signals.len(),
            free_memo_slots: self.free_memos.len(),
            owner_records: self.owners.len(),
            memo_deps_live: self.memo_deps.live_entries(),
            memo_deps_storage: self.memo_deps.storage_len(),
            memo_storage_bytes: self.memos.capacity()
                * std::mem::size_of::<crate::signal::MemoCell>(),
            memo_deps_storage_bytes: self.memo_deps.storage_bytes(),
            dep_entries: self.reverse.len(),
            consumer_edges: self.reverse.values().map(BTreeSet::len).sum(),
            binding_consumer_edges: self.consumer_edges.values().map(Vec::len).sum(),
            binding_consumer_nodes: self.consumer_nodes.len(),
            field_write_entries: self.field_writes.len(),
            write_epoch_entries: self.write_epochs.len(),
            pending_row_purges: self.pending_row_purges.len(),
            cached_row_sets: self.rowset_cache.iter().flatten().count(),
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

    /// flush step 0：本帧需要 quarantine 的行。
    ///
    /// 已删除行来自累计的 `ChangeSet.removed`；成员迁移只带 filter 身份，
    /// 因此对成员变化的 Store 上的所有已挂载行做保守隔离，结构提交确认后
    /// 保留的行自然恢复（它们的 memo 在值阶段按需求值）。提交日志在值阶段
    /// 完成后就会丢弃，结构错误的重试期间由 `pending_quarantine_*` 继续
    /// 提供同一组隔离行。
    pub(super) fn quarantined_rows(&self) -> BTreeSet<RowId> {
        let pending = self.pending.borrow();
        let mut rows: BTreeSet<RowId> = pending.removed().collect();
        let mut changed_stores: BTreeSet<StoreId> = pending.changed_stores().collect();
        drop(pending);
        rows.extend(self.pending_quarantine_rows.iter().copied());
        changed_stores.extend(self.pending_quarantine_stores.iter().copied());
        if changed_stores.is_empty() {
            return rows;
        }
        for tree in self.trees.values() {
            self.walk_for_rows(&tree.nodes, &mut |store, row| {
                if changed_stores.contains(&store) {
                    rows.insert(row);
                }
            });
        }
        rows
    }

    /// 遍历所有已挂载的 For 行：`(行 Store, RowId)`；嵌套 For 一并遍历。
    pub(super) fn walk_for_rows(
        &self,
        nodes: &[MountedNode],
        visit: &mut impl FnMut(StoreId, RowId),
    ) {
        for node in nodes {
            match node {
                MountedNode::Text(_) => {}
                MountedNode::Element(id) => {
                    self.walk_for_rows(&self.elements[*id].children, visit);
                }
                MountedNode::Component(id) => {
                    self.walk_for_rows(&self.components[*id].children, visit);
                }
                MountedNode::Show(payload) => {
                    if let Some(branch) = &self.nodes.show(*payload).active {
                        self.walk_for_rows(&branch.children, visit);
                    }
                }
                MountedNode::For(payload) => {
                    let data = self.nodes.for_node(*payload);
                    for (row, item) in &data.items {
                        visit(data.store, *row);
                        self.walk_for_rows(&item.children, visit);
                    }
                }
            }
        }
    }

    pub(super) fn collect_node_memos(
        &self,
        tree: TreeKey,
        nodes: &[MountedNode],
        quarantined: &BTreeSet<RowId>,
        live: &mut BTreeSet<u32>,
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
                    self.collect_node_memos(tree, &self.elements[*id].children, quarantined, live);
                }
                MountedNode::Component(id) => {
                    self.collect_node_memos(
                        tree,
                        &self.components[*id].children,
                        quarantined,
                        live,
                    );
                }
                MountedNode::Show(payload) => {
                    let show = self.nodes.show(*payload);
                    collect_slot_memo(table.and_then(|table| table.read_slot(show.when)), live);
                    if let Some(branch) = &show.active {
                        self.collect_node_memos(tree, &branch.children, quarantined, live);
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
                            continue;
                        }
                        self.collect_node_memos(tree, &item.children, quarantined, live);
                    }
                }
            }
        }
    }

    pub(super) fn new(source: crate::clock::ClockSource) -> Self {
        let todo_store = zenui_core::model::Store::new(crate::store::todo_schema());
        let mut store_readers = BTreeMap::new();
        store_readers.insert(todo_store.id(), StoreReader::of(todo_store.clone()));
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
            pending: Rc::new(RefCell::new(PendingChanges::default())),
            refresh_round: 0,
            write_epochs: BTreeMap::new(),
            visible_writes: 0,
            field_writes: BTreeMap::new(),
            pending_row_purges: BTreeSet::new(),
            value_stage_incomplete: false,
            pending_quarantine_rows: BTreeSet::new(),
            pending_quarantine_stores: BTreeSet::new(),
            write_error: None,
            structure_write: None,
            structure_write_scopes: Vec::new(),
            structure_staging: 0,
            refresh_errors: Vec::new(),
            todo_store: todo_store.clone(),
            store_readers,
            next_todo_key: 1,
            rowset_cache: [None, None, None],
            store_counters: Counters::default(),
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
            signals: Vec::new(),
            memos: Vec::new(),
            bool_false: Rc::new(false),
            bool_true: Rc::new(true),
            selectors: Vec::new(),
            free_selectors: Vec::new(),
            dirty_memos: Vec::new(),
            modal_elements: BTreeSet::new(),
            element_ref_binding_version: 1,
            committed_caches: BTreeMap::new(),
            inv_walk_stack: Vec::new(),
            inv_walk_seen: Vec::new(),
            inv_walk_stamp: 0,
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
            memo_deps: crate::runtime::memo_deps::MemoDepsArena::new(),
            memo_panics: BTreeMap::new(),
            free_signals: Vec::new(),
            free_memos: Vec::new(),
            reverse: BTreeMap::new(),
            consumer_edges: BTreeMap::new(),
            consumer_nodes: BTreeMap::new(),
            dirty_value_nodes: BTreeSet::new(),
            dirty_structure_nodes: BTreeSet::new(),
            memo_walk_stack: RefCell::new(Vec::new()),
            memo_walk_seen: RefCell::new(Vec::new()),
            memo_walk_stamp: Cell::new(0),
            computing: Vec::new(),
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
                self.pending_value_drops.push(Box::new(evicted.event));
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
        let deferred = self.nodes.release(node);
        self.pending_value_drops.extend(deferred);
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
        let Some(key) = source.dep_key() else {
            return;
        };
        self.register_source_key(tree, node, part, key, kind);
    }

    /// `For` 直接投影某个 Store 时，任一提交都保守地标脏它的结构触发。
    ///
    /// 通用 Store 的 filter 不共享 Todo 的三个 `Rows` 槽；按 StoreId 登记
    /// 避免不同 Store 的同名 filter 槽互相触发，也不需要逐字段反向索引。
    pub(crate) fn register_rows_consumer(&mut self, tree: TreeKey, node: NodeRef, store: StoreId) {
        self.register_source_key(
            tree,
            node,
            0,
            DepKey::Projection(store),
            crate::node::ConsumerKind::Structural,
        );
    }

    pub(super) fn register_source_key(
        &mut self,
        tree: TreeKey,
        node: NodeRef,
        part: u16,
        key: DepKey,
        kind: crate::node::ConsumerKind,
    ) {
        let consumer = crate::node::ConsumerRef::new(node, part, kind);
        let edges = self.consumer_edges.entry(key).or_default();
        if !edges.contains(&consumer) {
            edges.push(consumer);
        }
        let deps = self.consumer_nodes.entry((tree, node)).or_default();
        if !deps.contains(&key) {
            deps.push(key);
        }
        self.mark_node_dirty(tree, node, kind);
    }

    /// 节点卸载时移除它登记的全部消费者边与脏标记。
    ///
    /// 最后一条编辑器边随节点一起离开时，该字段的写尝试不再有读者，立即
    /// 回收；Store 可能在卸载后继续存活，不能只依赖行删除清理。
    pub(crate) fn unregister_node_consumers(&mut self, tree: TreeKey, node: NodeRef) {
        if let Some(keys) = self.consumer_nodes.remove(&(tree, node)) {
            for key in keys {
                if let Some(edges) = self.consumer_edges.get_mut(&key) {
                    edges.retain(|consumer| consumer.node() != node);
                    if edges.is_empty() {
                        self.consumer_edges.remove(&key);
                    }
                }
                self.release_unobserved_field_history(key);
            }
        }
        self.dirty_value_nodes.remove(&(tree, node));
        self.dirty_structure_nodes.remove(&(tree, node));
    }

    /// 来源释放时移除它的消费者边，并让这些绑定重新求值以读到 `Disposed`。
    pub(crate) fn detach_source_consumers(&mut self, key: DepKey) {
        let Some(edges) = self.consumer_edges.remove(&key) else {
            return;
        };
        for consumer in edges {
            let node = consumer.node();
            let Some(tree) = self.nodes.tree_of(node) else {
                continue;
            };
            if let Some(keys) = self.consumer_nodes.get_mut(&(tree, node)) {
                keys.retain(|dep| *dep != key);
                if keys.is_empty() {
                    self.consumer_nodes.remove(&(tree, node));
                }
            }
            self.mark_node_dirty(tree, node, consumer.kind());
        }
    }

    /// 来源写入后标脏依赖它的节点；树遍历只求值这些节点。
    ///
    /// 返回是否有仍挂载的消费者边被标脏：写入证据只统计会进入呈现的失效，
    /// 已卸载节点残留的边只影响遍历集合，不代表任何可见变化。
    pub(crate) fn mark_consumers_dirty(&mut self, key: DepKey) -> bool {
        let Some(edges) = self.consumer_edges.remove(&key) else {
            return false;
        };
        let mut hit = false;
        for consumer in &edges {
            let node = consumer.node();
            if let Some(tree) = self.nodes.tree_of(node) {
                hit = true;
                match consumer.kind() {
                    crate::node::ConsumerKind::Binding | crate::node::ConsumerKind::Editor => {
                        self.dirty_value_nodes.insert((tree, node));
                        self.nodes
                            .propagate_dirty(node, crate::node::DirtyFlags::SUBTREE_VALUE);
                    }
                    crate::node::ConsumerKind::Structural => {
                        self.dirty_structure_nodes.insert((tree, node));
                        self.nodes
                            .propagate_dirty(node, crate::node::DirtyFlags::SUBTREE_STRUCTURE);
                    }
                }
            }
        }
        self.consumer_edges.insert(key, edges);
        hit
    }

    /// 相等写入：只有文本输入的 `value` 绑定需要重新观察以结算本地编辑。
    ///
    /// 普通值绑定按值变化代数跳过，不必为一次相等写入标脏整张共享绑定表。
    pub(crate) fn mark_editor_consumers_dirty(&mut self, key: DepKey) {
        let Some(edges) = self.consumer_edges.remove(&key) else {
            return;
        };
        for consumer in &edges {
            if consumer.kind() != crate::node::ConsumerKind::Editor {
                continue;
            }
            let node = consumer.node();
            if let Some(tree) = self.nodes.tree_of(node) {
                self.dirty_value_nodes.insert((tree, node));
                self.nodes
                    .propagate_dirty(node, crate::node::DirtyFlags::SUBTREE_VALUE);
            }
        }
        self.consumer_edges.insert(key, edges);
    }

    pub(super) fn mark_node_dirty(
        &mut self,
        tree: TreeKey,
        node: NodeRef,
        kind: crate::node::ConsumerKind,
    ) {
        match kind {
            crate::node::ConsumerKind::Binding | crate::node::ConsumerKind::Editor => {
                self.dirty_value_nodes.insert((tree, node));
                self.nodes
                    .propagate_dirty(node, crate::node::DirtyFlags::SUBTREE_VALUE);
            }
            crate::node::ConsumerKind::Structural => {
                self.dirty_structure_nodes.insert((tree, node));
                self.nodes
                    .propagate_dirty(node, crate::node::DirtyFlags::SUBTREE_STRUCTURE);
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

    /// 回收已释放 Store 的读取器条目。
    ///
    /// `Field` 句柄按 `StoreId` 读取；Store 的最后一个句柄释放后，条目不再
    /// 命中任何行，保留它只会让映射随 Store churn 增长。读取器只持弱引用，
    /// 这里按存活探测剔除。
    ///
    /// 回收会改变已释放 Store 的读取分类：条目存在时未知字段返回
    /// [`ModelFieldRead::UnknownField`]，回收后同一句柄返回
    /// [`ModelFieldRead::MissingRow`]。两者都是“读不到值”的 typed fault；
    /// 已释放 Store 的句柄不具备可观察的 schema，因此不承诺区分。
    pub(crate) fn prune_store_readers(&mut self) {
        self.store_readers.retain(|_, reader| reader.is_live());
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

    /// 该 Store 的 schema 字段；删除行时用来失效全部字段绑定。
    pub(crate) fn store_field_ids(&self, store: StoreId) -> Option<Rc<[FieldId]>> {
        self.store_readers
            .get(&store)
            .map(|reader| Rc::clone(&reader.field_ids))
    }

    /// 取走一个值节点的脏标记；求值失败时调用方会重新标脏。
    pub(crate) fn take_value_dirty(&mut self, tree: TreeKey, node: NodeRef) -> bool {
        self.dirty_value_nodes.remove(&(tree, node))
    }

    pub(crate) fn mark_value_node_dirty(&mut self, tree: TreeKey, node: NodeRef) {
        self.dirty_value_nodes.insert((tree, node));
        self.nodes
            .propagate_dirty(node, crate::node::DirtyFlags::SUBTREE_VALUE);
    }

    /// 取走一个结构触发节点的脏标记。
    pub(crate) fn take_structure_dirty(&mut self, tree: TreeKey, node: NodeRef) -> bool {
        self.dirty_structure_nodes.remove(&(tree, node))
    }

    pub(crate) fn mark_structure_node_dirty(&mut self, tree: TreeKey, node: NodeRef) {
        self.dirty_structure_nodes.insert((tree, node));
        self.nodes
            .propagate_dirty(node, crate::node::DirtyFlags::SUBTREE_STRUCTURE);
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
                .propagate_dirty_to_root(node, crate::node::DirtyFlags::SUBTREE_STRUCTURE);
        }
        let values: Vec<NodeRef> = self
            .dirty_value_nodes
            .iter()
            .map(|(_, node)| *node)
            .collect();
        for node in values {
            self.nodes
                .propagate_dirty_to_root(node, crate::node::DirtyFlags::SUBTREE_VALUE);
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

    /// 注册一个按键扇出选择器到当前 owner；返回槽位与代际。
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
                self.pending_value_drops.push(Box::new(reconcile));
                return Err(error);
            }
        };
        let last_revision = self
            .memos
            .get(source_memo as usize)
            .filter(|cell| !cell.word.disposed() && cell.generation == source_generation)
            .map_or(0, |cell| cell.revision);
        let (slot, generation) = if let Some(slot) = self.free_selectors.pop() {
            let cell = &mut self.selectors[slot as usize];
            let generation = cell.generation.wrapping_add(1);
            *cell = crate::selector::SelectorCell {
                disposed: false,
                generation,
                source_memo,
                source_generation,
                last_revision,
                reconcile: Some(reconcile),
            };
            (slot, generation)
        } else {
            let slot = u32::try_from(self.selectors.len()).expect("selector arena exhausted");
            self.selectors.push(crate::selector::SelectorCell {
                disposed: false,
                generation: 0,
                source_memo,
                source_generation,
                last_revision,
                reconcile: Some(reconcile),
            });
            (slot, 0)
        };
        self.attach_to_owner_id(owner, Resource::Selector(slot, generation));
        Ok((slot, generation))
    }

    /// 是否存在上游 memo 版本已前进、尚未扇出的选择器。
    pub(crate) fn has_pending_selectors(&self) -> bool {
        self.selectors.iter().any(|sel| {
            !sel.disposed
                && self
                    .memos
                    .get(sel.source_memo as usize)
                    .is_some_and(|cell| {
                        !cell.word.disposed()
                            && cell.generation == sel.source_generation
                            && cell.revision != sel.last_revision
                            && cell.value.is_some()
                    })
        })
    }

    /// 结算全部上游版本前进的选择器；返回是否有任一选择器执行了扇出更新。
    pub(crate) fn settle_selectors(&mut self) -> bool {
        if self.selectors.is_empty() {
            return false;
        }
        let mut ran = false;
        let len = self.selectors.len();
        for idx in 0..len {
            let (source_memo, source_gen, last_rev) = {
                let sel = &self.selectors[idx];
                if sel.disposed {
                    continue;
                }
                (sel.source_memo, sel.source_generation, sel.last_revision)
            };
            let Some((rev, value)) = self
                .memos
                .get(source_memo as usize)
                .filter(|cell| {
                    !cell.word.disposed()
                        && cell.generation == source_gen
                        && cell.revision != last_rev
                })
                .and_then(|cell| cell.value.as_ref().map(|v| (cell.revision, Rc::clone(v))))
            else {
                continue;
            };
            let Some(reconcile) = self.selectors[idx].reconcile.clone() else {
                continue;
            };
            self.selectors[idx].last_revision = rev;
            reconcile(self, &*value);
            ran = true;
        }
        ran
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
        // 观察登记属于 owner；释放后旧句柄不命中任何条目。
        self.remove_owner_observations(id);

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
                self.pending_value_drops.push(Box::new(parked.event));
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
    ///
    /// Signal/Memo 槽位回收复用：释放时先与所有消费方互相解绑（消费方的
    /// `deps` 与反向边两向清理），再把槽位放回 free list。这样复用槽位不会
    /// 让新值的写入沿旧订阅边失效无关 memo，旧绑定也不会读到新代际的值；
    /// 代际校验兜住残留句柄。
    ///
    /// 用户值不在这里析构：Signal/Memo 值、memo 计算闭包、事件处理器与
    /// Show/For factory 只是从槽位取出并登记到
    /// [`State::pending_value_drops`]，由 [`drop_pending_values`] 在 State
    /// 借用之外执行。`Drop` 里的重入读取因此不会命中 `RefCell` borrow
    /// panic；单条析构 panic 也不会中止同批次的槽位回收。
    pub(super) fn release_resources(&mut self, resources: Vec<Resource>) {
        for resource in resources {
            match resource {
                Resource::Selector(slot, generation) => {
                    let Some(cell) = self.selectors.get_mut(slot as usize) else {
                        continue;
                    };
                    if cell.generation != generation || cell.disposed {
                        continue;
                    }
                    cell.disposed = true;
                    if let Some(reconcile) = cell.reconcile.take() {
                        self.pending_value_drops.push(Box::new(reconcile));
                    }
                    if cell.generation != u32::MAX {
                        self.free_selectors.push(slot);
                    }
                }
                Resource::ElementRef(slot, generation) => {
                    self.release_element_ref(slot, generation);
                }
                Resource::Signal(signal, generation) => {
                    let Some(cell) = self.signals.get_mut(signal as usize) else {
                        continue;
                    };
                    if cell.generation != generation {
                        continue;
                    }
                    cell.disposed = true;
                    // 释放值的堆分配；disposed 保证任何旧句柄都不能读它。
                    let value = std::mem::replace(
                        &mut cell.value,
                        std::rc::Rc::new(()) as std::rc::Rc<dyn Any>,
                    );
                    cell.value_bytes = 0;
                    // generation 用尽的槽位 retire，不回绕复用；旧句柄永远失效。
                    let retired = cell.generation == u32::MAX;
                    self.pending_value_drops.push(Box::new(value));
                    let key = DepKey::Signal(signal);
                    self.unlink_consumers(key);
                    self.detach_source_consumers(key);
                    self.write_epochs.remove(&key);
                    if !retired {
                        self.free_signals.push(signal);
                    }
                }
                Resource::Memo(memo, generation) => {
                    let Some(cell) = self.memos.get_mut(memo as usize) else {
                        continue;
                    };
                    if cell.generation != generation {
                        continue;
                    }
                    cell.word.set_disposed(true);
                    let compute = cell.compute.take();
                    let value = cell.value.take();
                    cell.word.set_dirty(true);
                    cell.word.set_poisoned(false);
                    cell.word.set_cycle(false);
                    // generation 用尽的槽位同样 retire，不回绕复用。
                    let retired = cell.generation == u32::MAX;
                    // 句柄先改回哨兵再归还列表：列表 id 会被新 memo 复用，
                    // 已释放槽位此后只能读到空列表。
                    let list = cell.word.list();
                    cell.word.set_list(crate::runtime::memo_deps::EMPTY_LIST);
                    let deps_len = self.memo_deps.len(list);
                    if let Some(compute) = compute {
                        self.pending_value_drops.push(Box::new(compute));
                    }
                    if let Some(value) = value {
                        self.pending_value_drops.push(Box::new(value));
                    }
                    for offset in 0..deps_len {
                        let dep = self.memo_deps.entry(list, offset);
                        let empty = self.reverse.get_mut(&dep).is_some_and(|consumers| {
                            consumers.remove(&memo);
                            consumers.is_empty()
                        });
                        if empty {
                            self.reverse.remove(&dep);
                        }
                    }
                    self.memo_deps.release(list);
                    self.memo_panics.remove(&memo);
                    let key = DepKey::Memo(memo);
                    self.unlink_consumers(key);
                    self.detach_source_consumers(key);
                    self.write_epochs.remove(&key);
                    if !retired {
                        self.free_memos.push(memo);
                    }
                }
                Resource::Event(event) => {
                    if let Some(cell) = self.events.get_mut(event) {
                        let handler = cell.take();
                        self.free_events.push(event);
                        if let Some(handler) = handler {
                            self.pending_value_drops.push(Box::new(handler));
                        }
                    }
                }
                Resource::Node(node) => self.retire_node(node),
                Resource::Deadline(slot, generation) => {
                    // 代际不匹配说明槽位已经复用给新登记；旧资源项只丢弃
                    // 自己的记录，不能移除新登记。
                    if let Some(source) = self.deadline.remove(slot, generation) {
                        self.pending_value_drops.push(Box::new(source));
                        self.bump_deadline_revision();
                    }
                }
                Resource::Observation(tree, id) => {
                    if let Some(entries) = self.observations.get_mut(&tree)
                        && let Some(index) = entries.iter().position(|entry| entry.id == id)
                    {
                        let entry = entries.remove(index);
                        self.pending_value_drops.push(Box::new(entry.callback));
                    }
                }
            }
        }
    }

    /// 移除一个来源的反向边，并从每个消费方 memo 的依赖表中删掉该来源。
    pub(super) fn unlink_consumers(&mut self, key: DepKey) {
        let Some(consumers) = self.reverse.remove(&key) else {
            return;
        };
        for consumer in consumers {
            if let Some(cell) = self.memos.get_mut(consumer as usize) {
                let list = cell.word.list();
                self.memo_deps.retain(list, |dep| *dep != key);
            }
        }
    }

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
            self.note_dep(DepKey::Appearance);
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
        self.bump(DepKey::Appearance);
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
        if let Some(value) = value {
            self.pending_value_drops.push(Box::new(value));
        }
    }

    /// 登记一个在 State 借用内被拒绝的、已类型擦除的调用参数。
    ///
    /// 创建入口的 `Box<dyn Any>` 参数不能在被拒绝时就地析构：用户 `Drop`
    /// 可能重入 runtime（读取仍存活的 Signal/Memo），在借用内会得到
    /// `BorrowMutError`。这里只入队，[`drop_pending_values`] 在同一借用之外
    /// 析构并收敛单条 panic。
    pub(crate) fn defer_rejected_value(&mut self, value: Box<dyn Any>) {
        self.pending_value_drops.push(value);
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
