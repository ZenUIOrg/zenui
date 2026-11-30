//! runtime `state` 子模块。
//!
//! 状态与归属：State 的 arena、owner/resource、树槽位、元素访问器，
//! 以及 Runtime 的窗口、会话与请求结算。

use super::input::*;
use super::observe::*;
use super::turn::*;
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

    pub(super) fn class_styles(&self, id: StyleListId) -> &'static [zenui_style::StyleDeclaration] {
        self.aux.class_styles.get(id.raw()).copied().unwrap_or(&[])
    }

    pub(super) fn inline_styles(&self, id: StyleListId) -> &[MountedInlineStyle] {
        self.aux
            .inline_styles
            .get(id.raw())
            .map_or(&[], Vec::as_slice)
    }

    pub(super) fn inline_styles_mut(&mut self, id: StyleListId) -> &mut Vec<MountedInlineStyle> {
        self.aux
            .inline_styles
            .get_mut(id.raw())
            .expect("element inline-style handles stay live until the element is retired")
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
            .copied()
            .unwrap_or_default()
    }

    /// 当前存活的辅助句柄总数；测试用它验证元素卸载时的释放。
    #[cfg(test)]
    pub(super) fn aux_live(&self) -> usize {
        self.aux.live()
    }
}

impl AuxArenas {
    pub(super) const fn new() -> Self {
        Self {
            attrs: Pool::new(),
            class_styles: Pool::new(),
            inline_styles: Pool::new(),
            events: Pool::new(),
            edits: Pool::new(),
            binding_lists: Pool::new(),
            semantics: Pool::new(),
        }
    }

    pub(super) fn reserve(&mut self, seed: AuxSeed) -> AuxHandles {
        AuxHandles {
            attrs: AttrListId::from_raw(self.attrs.reserve(seed.attrs)),
            class_styles: StyleListId::from_raw(self.class_styles.reserve(seed.class_styles)),
            inline_styles: StyleListId::from_raw(self.inline_styles.reserve(seed.inline_styles)),
            events: EventListId::from_raw(self.events.reserve(seed.events)),
            edit: EditStateId::from_raw(self.edits.reserve(seed.edit)),
            bindings: BindingListId::from_raw(self.binding_lists.reserve(BindingList::default())),
            semantics: SemanticsId::from_raw(self.semantics.reserve(seed.semantics)),
        }
    }

    pub(super) fn release(&mut self, handles: AuxHandles) {
        self.attrs.release(handles.attrs.raw());
        self.class_styles.release(handles.class_styles.raw());
        self.inline_styles.release(handles.inline_styles.raw());
        self.events.release(handles.events.raw());
        self.edits.release(handles.edit.raw());
        self.binding_lists.release(handles.bindings.raw());
        self.semantics.release(handles.semantics.raw());
    }

    pub(super) fn live(&self) -> usize {
        self.attrs.live()
            + self.class_styles.live()
            + self.inline_styles.live()
            + self.events.live()
            + self.edits.live()
            + self.binding_lists.live()
            + self.semantics.live()
    }

    /// live 辅助列表的堆字节；class 样式切片是进程级静态数据，只计句柄。
    pub(super) fn memory_bytes(&self) -> usize {
        let attrs: usize = self
            .attrs
            .live_values()
            .map(|list| {
                std::mem::size_of::<Vec<MountedAttr>>()
                    + list.capacity() * std::mem::size_of::<MountedAttr>()
            })
            .sum();
        let class_styles = self.class_styles.live()
            * std::mem::size_of::<&'static [zenui_style::StyleDeclaration]>();
        let inline_styles: usize = self
            .inline_styles
            .live_values()
            .map(|list| {
                std::mem::size_of::<Vec<MountedInlineStyle>>()
                    + list.capacity() * std::mem::size_of::<MountedInlineStyle>()
            })
            .sum();
        let events: usize = self
            .events
            .live_values()
            .map(|list| {
                std::mem::size_of::<Vec<usize>>() + list.capacity() * std::mem::size_of::<usize>()
            })
            .sum();
        let edits: usize = self
            .edits
            .live_values()
            .map(|local| {
                std::mem::size_of::<LocalState>()
                    + match local {
                        LocalState::TextInput(editor) => {
                            editor.value.capacity()
                                + editor.history.undo_bytes
                                + editor.history.redo_bytes
                        }
                        LocalState::None | LocalState::Checkbox { .. } => 0,
                    }
            })
            .sum();
        let binding_lists: usize = self
            .binding_lists
            .live_values()
            .map(crate::node::BindingList::heap_bytes)
            .sum();
        let semantics = self.semantics.live() * std::mem::size_of::<SnapshotSemantics>();
        attrs + class_styles + inline_styles + events + edits + binding_lists + semantics
    }

    pub(super) fn storage_slots(&self) -> usize {
        self.attrs.storage_len()
            + self.class_styles.storage_len()
            + self.inline_styles.storage_len()
            + self.events.storage_len()
            + self.edits.storage_len()
            + self.binding_lists.storage_len()
            + self.semantics.storage_len()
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

impl RowWindow {
    /// 从 `first` 行开始挂载 `count` 行。
    pub const fn new(first: usize, count: usize) -> Self {
        Self { first, count }
    }

    /// 请求的起始行。
    pub const fn first(self) -> usize {
        self.first
    }

    /// 请求挂载的行数。
    pub const fn count(self) -> usize {
        self.count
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
/// [`crate::view::ForDriver::commit_hook`] 安装同一回调。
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

impl CloseFailure {
    pub(super) fn at(window: &'static str, error: WindowError) -> Self {
        Self { window, error }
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

/// 原生控件与显式 focus/blur 处理器决定元素的固有可聚焦性。
pub(super) fn inherent_focusable(state: &State, tag: &str, events: &[usize]) -> bool {
    matches!(tag, "button" | "text-input" | "checkbox")
        || events.iter().any(|id| {
            state
                .events
                .get(*id)
                .and_then(Option::as_ref)
                .is_some_and(|event| {
                    matches!(event_kind(event), EventKind::Focus | EventKind::Blur)
                })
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
        let mut stack: Vec<u32> = live.iter().copied().collect();
        while let Some(memo) = stack.pop() {
            let Some(cell) = self.memos.get(memo as usize) else {
                // 绑定槽可能保留已释放或被拒绝的来源；它没有可结算的依赖。
                live.remove(&memo);
                continue;
            };
            for key in &cell.deps {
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
                .filter(|memo| !memo.disposed)
                .map(|memo| {
                    size_of::<crate::signal::MemoCell>()
                        + memo.value_bytes
                        + memo.deps.capacity() * size_of::<crate::context::DepKey>()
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
            live_memos: self.memos.iter().filter(|memo| !memo.disposed).count(),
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
            memo_deps_live: self.memos.iter().map(|memo| memo.deps.len()).sum(),
            memo_deps_storage: self.memos.iter().map(|memo| memo.deps.capacity()).sum(),
            memo_storage_bytes: self.memos.capacity()
                * std::mem::size_of::<crate::signal::MemoCell>(),
            memo_deps_storage_bytes: self
                .memos
                .iter()
                .map(|memo| memo.deps.capacity())
                .sum::<usize>()
                * std::mem::size_of::<crate::context::DepKey>(),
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
    #[cfg(test)]
    pub(crate) fn oracle_trees(&self) -> Vec<TreeKey> {
        self.arena_trees.values().copied().collect()
    }

    /// 测试/差分 oracle：读取一棵树的绑定表。
    #[cfg(test)]
    pub(crate) fn oracle_binding_table(&self, tree: TreeKey) -> Option<&BindingTable> {
        self.nodes.binding_table(tree)
    }

    /// 测试/差分 oracle：在测试里篡改绑定槽以验证 oracle 的检测能力。
    #[cfg(test)]
    pub(crate) fn oracle_binding_table_mut(&mut self, tree: TreeKey) -> Option<&mut BindingTable> {
        Some(self.nodes.binding_table_mut(tree))
    }

    /// 测试/差分 oracle：每棵已挂载树的可见性与已提交快照（包括隐藏窗口）。
    ///
    /// 隐藏窗口拒绝公开的 `presentation_of`，但它的树仍在结算后被推进；
    /// oracle 必须比较这些树，才能覆盖“隐藏期间共享写入仍同步刷新”的路径。
    #[cfg(test)]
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
                            collect_slot_memo(table.read_slot(attr.binding), live);
                        }
                        for style in self.element_inline_styles(*id) {
                            collect_slot_memo(table.read_slot(style.binding), live);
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

    pub(super) fn new() -> Self {
        let todo_store = zenui_core::model::Store::new(crate::store::todo_schema());
        let mut store_readers = BTreeMap::new();
        store_readers.insert(todo_store.id(), StoreReader::of(todo_store.clone()));
        let mut owners = BTreeMap::new();
        owners.insert(
            0,
            OwnerRecord {
                parent: None,
                children: Vec::new(),
                resources: Vec::new(),
                elements: Vec::new(),
                components: Vec::new(),
                cleanups: Vec::new(),
                disposed: false,
            },
        );
        Self {
            id: NEXT_RUNTIME.fetch_add(1, Ordering::Relaxed),
            read_only: 0,
            disposing: 0,
            pending_disposals: Vec::new(),
            pending_value_drops: Vec::new(),
            building_tree: None,
            nodes: NodeArena::new(),
            arena_trees: BTreeMap::new(),
            arena_tree_slots: BTreeMap::new(),
            next_tree_revision: 1,
            dirty_trees: BTreeSet::new(),
            changed_trees: BTreeSet::new(),
            read_faults: Vec::new(),
            binding_patches: BindingPatchLog::default(),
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
            close_epochs: BTreeMap::new(),
            close_replies: Vec::new(),
            next_close_epoch: 1,
            window_revision: 0,
            presentation_builds: Cell::new(0),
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
    pub(super) fn retire_element(&mut self, slot: usize) {
        let Some(element) = self.elements.get_mut(slot) else {
            return;
        };
        let id = element.id;
        *element = MountedElement {
            id,
            children: Vec::new(),
        };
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

    pub(super) fn window_ctx(&self, key: &'static str) -> Option<WindowCtx> {
        let record = self.windows.get(key)?;
        let live = self.window_is_live(key, record.activation, record.owner)
            && self.trees.contains_key(&TreeSlot::Window(key));
        live.then(|| WindowCtx::new(self.id, key, record.activation, record.owner, record.id))
    }

    pub(crate) fn window_is_visible(&self, key: &'static str) -> bool {
        self.windows
            .get(key)
            .is_some_and(|record| record.open && record.visible)
            && self.trees.contains_key(&TreeSlot::Window(key))
    }

    pub(super) fn tree_is_visible(&self, key: TreeSlot) -> bool {
        match key {
            TreeSlot::Root => self.trees.contains_key(&key),
            TreeSlot::Window(key) => self.window_is_visible(key),
        }
    }

    pub(super) fn first_visible_window(&self) -> Option<&'static str> {
        self.windows
            .keys()
            .copied()
            .find(|key| self.window_is_visible(key))
    }

    pub(super) fn hide_window(&mut self, key: &'static str) {
        let Some(record) = self.windows.get_mut(key) else {
            return;
        };
        if record.visible {
            record.visible = false;
            self.bump_window_revision();
            self.mark_tree_changed(TreeSlot::Window(key));
            self.commit_tree_revision(TreeSlot::Window(key));
            // 隐藏窗口不再发布呈现：清空发布基线，重新显示后的首次发布
            // 必须是完整根，不能用隐藏期间的旧 revision 猜 delta。
            if let Some(tree) = self.trees.get(&TreeSlot::Window(key)) {
                *tree.published.borrow_mut() = None;
            }
        }
    }

    pub(super) fn show_window(&mut self, key: &'static str) {
        let Some(record) = self.windows.get_mut(key) else {
            return;
        };
        if !record.visible {
            record.visible = true;
            self.bump_window_revision();
            self.mark_tree_changed(TreeSlot::Window(key));
            self.commit_tree_revision(TreeSlot::Window(key));
        }
    }

    pub(super) fn bump_window_revision(&mut self) {
        self.window_revision = self.window_revision.wrapping_add(1);
    }

    /// 标记一棵树的已提交呈现需要推进 revision。
    ///
    /// 刷新期间树暂时不在 `trees` 中，标记仍必须生效，因此使用独立集合。
    pub(super) fn mark_tree_changed(&mut self, key: TreeSlot) {
        self.dirty_trees.insert(key);
    }

    /// 标记元素所属的树；元素已释放或尚未挂载时是静默无操作。
    pub(super) fn mark_element_changed(&mut self, element: usize) {
        if let Some(key) = self.tree_for_element(element) {
            self.mark_tree_changed(key);
        }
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

    pub(super) fn tree_for_element(&self, element: usize) -> Option<TreeSlot> {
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

    pub(super) fn element_tag(&self, element: usize) -> &'static str {
        self.element_tag_opt(element)
            .expect("a mounted element has a tag")
    }

    pub(super) fn element_tag_opt(&self, element: usize) -> Option<&'static str> {
        let payload = self.element_payload(element)?;
        self.nodes
            .element_data(payload)
            .map(|data| self.nodes.tag(data.tag))
    }

    pub(super) fn element_owner(&self, element: usize) -> u32 {
        self.element_data(element).owner
    }

    pub(super) fn element_aux(&self, element: usize) -> AuxHandles {
        self.element_data(element).aux
    }

    pub(super) fn element_aux_opt(&self, element: usize) -> Option<AuxHandles> {
        let node = self.elements.get(element)?.id.node();
        let slot = self.nodes.get(node).ok()?;
        self.nodes
            .element_data(slot.payload as usize)
            .map(|data| data.aux)
    }

    pub(super) fn element_attrs(&self, element: usize) -> &[MountedAttr] {
        self.nodes.attrs(self.element_aux(element).attrs)
    }

    pub(super) fn element_attrs_mut(&mut self, element: usize) -> &mut Vec<MountedAttr> {
        let aux = self.element_aux(element);
        self.nodes.attrs_mut(aux.attrs)
    }

    pub(super) fn element_class_styles(
        &self,
        element: usize,
    ) -> &'static [zenui_style::StyleDeclaration] {
        self.nodes
            .class_styles(self.element_aux(element).class_styles)
    }

    pub(super) fn element_inline_styles(&self, element: usize) -> &[MountedInlineStyle] {
        self.nodes
            .inline_styles(self.element_aux(element).inline_styles)
    }

    pub(super) fn element_inline_styles_mut(
        &mut self,
        element: usize,
    ) -> &mut Vec<MountedInlineStyle> {
        let aux = self.element_aux(element);
        self.nodes.inline_styles_mut(aux.inline_styles)
    }

    pub(super) fn element_events(&self, element: usize) -> &[usize] {
        self.nodes.events(self.element_aux(element).events)
    }

    pub(super) fn element_local(&self, element: usize) -> &LocalState {
        self.nodes.edit(self.element_aux(element).edit)
    }

    pub(super) fn element_local_mut(&mut self, element: usize) -> &mut LocalState {
        let aux = self.element_aux(element);
        self.nodes.edit_mut(aux.edit)
    }

    pub(super) fn element_semantics(&self, element: usize) -> SnapshotSemantics {
        self.nodes.semantics(self.element_aux(element).semantics)
    }

    pub(super) fn element_label_text(&self, element: usize) -> Option<&str> {
        self.element_attr_text(element, "aria:label")
    }

    /// 已提交的文本属性；`type` 等标记只读取当前值。
    pub(super) fn element_attr_text(&self, element: usize, name: &str) -> Option<&str> {
        let attr = self
            .element_attrs(element)
            .iter()
            .find(|attr| attr.name == name)?;
        self.element_binding_table(element)?
            .text_current(attr.binding)
    }

    /// 元素所属树的绑定表；元素已释放时返回 `None`。
    pub(super) fn element_binding_table(&self, element: usize) -> Option<&BindingTable> {
        let node = self.elements.get(element)?.id.node();
        self.nodes.binding_table(self.nodes.tree_of(node)?)
    }

    /// 元素所属的 arena 树键。
    pub(super) fn element_tree(&self, element: usize) -> Option<TreeKey> {
        let node = self.elements.get(element)?.id.node();
        self.nodes.tree_of(node)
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
        self.element_tag(element) == "button"
            && self.element_attr_text(element, "type") == Some("submit")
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
    /// 自身或祖先 `disabled` 让整个派发成为空操作；按钮与复选框即使没有
    /// `on:click` 也是激活目标，因为它们有内建默认动作。
    pub(super) fn closest_click_target(&self, hit: NodeId) -> Result<Option<usize>, DispatchError> {
        let element = self.element_for_node(hit)?;
        let path = self.element_path(element);
        if path.iter().any(|slot| self.element_is_disabled(*slot)) {
            return Ok(None);
        }
        for payload in path.into_iter().rev() {
            if self.has_click_handler(payload)
                || self.is_submit_button(payload)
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

    /// 按事件目标解析当前 activation 的窗口句柄。
    ///
    /// 目标属于另一个 runtime、窗口已关闭或同一目录键已重新打开（activation
    /// 换新）时返回 `None`；不回退到 nearest-target。
    pub(super) fn window_ctx_for_target(&self, target: WindowTarget) -> Option<WindowCtx> {
        if target.runtime_id() != self.id {
            return None;
        }
        let activation = target.activation_id();
        let (key, record) = self.windows.iter().find(|(_, record)| {
            record.id.slot() == activation.slot()
                && record.id.generation() == activation.generation()
        })?;
        Some(WindowCtx::new(
            self.id,
            key,
            record.activation,
            record.owner,
            record.id,
        ))
    }

    /// 窗口/activation 目标仍可接收输入；不做 nearest-target 回退。
    pub(super) fn intent_window_usable(&self, target: WindowTarget) -> bool {
        let Some(window) = self.window_ctx_for_target(target) else {
            return false;
        };
        self.window_live_in_tree(window)
            && self.window_is_visible(window.key)
            && !self.close_epochs.contains_key(window.key)
    }

    pub(super) fn element_is_disabled(&self, element: usize) -> bool {
        let Some(attr) = self
            .element_attrs(element)
            .iter()
            .find(|attr| attr.name == "disabled")
        else {
            return false;
        };
        self.element_binding_table(element)
            .is_some_and(|table| table.bool_current(attr.binding) == Some(true))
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
        let attr = self
            .element_attrs(element)
            .iter()
            .find(|attr| attr.name == "value")?;
        let table = self.element_binding_table(element)?;
        if !table.is_text(attr.binding) {
            return None;
        }
        let source = table.read_slot(attr.binding)?;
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

    /// 指定树里是否还有这个行带的行窗口化 For；过期行带由宿主忽略。
    pub(super) fn tree_has_band(&self, key: TreeSlot, band: u64) -> bool {
        self.tree(key)
            .is_some_and(|tree| contains_band(self, &tree.nodes, band))
    }

    /// 一棵树里全部可寻址窗口的行带键；一次遍历服务整批校验。
    pub(super) fn tree_band_keys(&self, key: TreeSlot) -> BTreeSet<u64> {
        let mut bands = BTreeSet::new();
        if let Some(tree) = self.tree(key) {
            collect_band_keys(self, &tree.nodes, &mut bands);
        }
        bands
    }

    /// 行带所属的 `For` payload；行带已随 owner 释放时返回 `None`。
    pub(super) fn for_payload_for_band(&self, key: TreeSlot, band: u64) -> Option<u32> {
        self.tree(key)
            .and_then(|tree| find_for_payload(self, &tree.nodes, band))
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

    pub(super) fn window_live_in_tree(&self, window: WindowCtx) -> bool {
        self.trees
            .get(&TreeSlot::Window(window.key))
            .is_some_and(|tree| {
                tree.owner == window.owner
                    && self.window_is_live(window.key, window.activation, window.owner)
            })
    }

    /// 当前焦点目标；焦点属于树，而不是整个应用。
    pub(super) fn focused_in(&self, key: TreeSlot) -> Option<usize> {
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
        // 焦点变化结束所有输入的连续输入 run。
        for element in 0..self.elements.len() {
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
        let Some(edges) = self.consumer_edges.get(&key) else {
            return false;
        };
        let mut hit = false;
        for consumer in edges {
            let node = consumer.node();
            if let Some(tree) = self.nodes.tree_of(node) {
                hit = true;
                match consumer.kind() {
                    crate::node::ConsumerKind::Binding | crate::node::ConsumerKind::Editor => {
                        self.dirty_value_nodes.insert((tree, node));
                    }
                    crate::node::ConsumerKind::Structural => {
                        self.dirty_structure_nodes.insert((tree, node));
                    }
                }
            }
        }
        hit
    }

    /// 相等写入：只有文本输入的 `value` 绑定需要重新观察以结算本地编辑。
    ///
    /// 普通值绑定按值变化代数跳过，不必为一次相等写入标脏整张共享绑定表。
    pub(crate) fn mark_editor_consumers_dirty(&mut self, key: DepKey) {
        let Some(edges) = self.consumer_edges.get(&key) else {
            return;
        };
        for consumer in edges {
            if consumer.kind() != crate::node::ConsumerKind::Editor {
                continue;
            }
            let node = consumer.node();
            if let Some(tree) = self.nodes.tree_of(node) {
                self.dirty_value_nodes.insert((tree, node));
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
                self.dirty_value_nodes.insert((tree, node));
            }
            crate::node::ConsumerKind::Structural => {
                self.dirty_structure_nodes.insert((tree, node));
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
    }

    /// 取走一个结构触发节点的脏标记。
    pub(crate) fn take_structure_dirty(&mut self, tree: TreeKey, node: NodeRef) -> bool {
        self.dirty_structure_nodes.remove(&(tree, node))
    }

    pub(crate) fn mark_structure_node_dirty(&mut self, tree: TreeKey, node: NodeRef) {
        self.dirty_structure_nodes.insert((tree, node));
    }

    pub(crate) fn create_owner(&mut self, parent: Option<u32>) -> u32 {
        let id = self.next_owner;
        self.next_owner += 1;
        self.owners.insert(
            id,
            OwnerRecord {
                parent,
                children: Vec::new(),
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
                    cell.disposed = true;
                    let compute = cell.compute.take();
                    let value = cell.value.take();
                    cell.value_bytes = 0;
                    cell.dirty = true;
                    cell.poisoned = None;
                    cell.cycle = false;
                    // generation 用尽的槽位同样 retire，不回绕复用。
                    let retired = cell.generation == u32::MAX;
                    let deps = std::mem::take(&mut cell.deps);
                    if let Some(compute) = compute {
                        self.pending_value_drops.push(Box::new(compute));
                    }
                    if let Some(value) = value {
                        self.pending_value_drops.push(Box::new(value));
                    }
                    for dep in deps {
                        let empty = self.reverse.get_mut(&dep).is_some_and(|consumers| {
                            consumers.remove(&memo);
                            consumers.is_empty()
                        });
                        if empty {
                            self.reverse.remove(&dep);
                        }
                    }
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
                cell.deps.retain(|dep| *dep != key);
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

    pub(crate) fn window_is_live(&self, key: &'static str, activation: u32, owner: u32) -> bool {
        let open = self.windows.get(key).is_some_and(|record| {
            record.open && record.activation == activation && record.owner == owner
        });
        open && self
            .owners
            .get(&owner)
            .is_some_and(|record| !record.disposed)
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

    pub(crate) fn begin_window(&mut self, key: &'static str) -> (ActivationId, u32) {
        self.window_factory_ran = true;
        // 旧 activation 的处理器不能进入新 factory；正常关闭已经清理过。
        let drop_handler = self.drop_handlers.remove(key);
        self.defer_value_drop(drop_handler);
        let keydown = self.keydown_handlers.remove(key);
        self.defer_value_drop(keydown);
        let commands = self.command_handlers.remove(key);
        self.defer_value_drop(commands);
        let menu_state = self.menu_state_handlers.remove(key);
        self.defer_value_drop(menu_state);
        let generation = self
            .windows
            .get(key)
            .map_or(1, |record| record.activation + 1);
        // 槽位是 runtime 全局的：同一次目录打开得到不同令牌，重新打开换新槽。
        let slot = self.next_activation_slot;
        self.next_activation_slot = self.next_activation_slot.saturating_add(1).max(1);
        let id = ActivationId::new(slot, generation);
        let owner = self.create_owner(Some(0));
        self.windows.insert(
            key,
            WindowRecord {
                activation: generation,
                id,
                owner,
                open: true,
                visible: true,
            },
        );
        self.bump_window_revision();
        (id, owner)
    }

    pub(crate) fn mark_window_closed(&mut self, key: &'static str) {
        // 处理器闭包是用户代码；摘除后在 State 借用之外析构，单条 panic
        // 不能穿过 close_window/quit。
        let close = self.close_handlers.remove(key);
        self.defer_value_drop(close);
        let drop_handler = self.drop_handlers.remove(key);
        self.defer_value_drop(drop_handler);
        let keydown = self.keydown_handlers.remove(key);
        self.defer_value_drop(keydown);
        let commands = self.command_handlers.remove(key);
        self.defer_value_drop(commands);
        let menu_state = self.menu_state_handlers.remove(key);
        self.defer_value_drop(menu_state);
        let Some(record) = self.windows.get_mut(key) else {
            return;
        };
        if record.open || record.visible {
            record.open = false;
            record.visible = false;
            self.bump_window_revision();
        }
    }

    /// 记录 UI 处理期的窗口请求；只允许来自仍存活窗口的 Event/Delivery 处理器。
    /// 当前命令 handler 内发起的关闭来源；普通 UI 回调是程序化关闭。
    pub(crate) fn close_request_source(&self) -> Option<CloseSource> {
        self.active_close_source
    }

    pub(crate) fn queue_window_request(
        &mut self,
        request: WindowRequest,
    ) -> Result<(), WindowError> {
        if !matches!(self.phase, Phase::Event | Phase::Delivery) {
            return Err(WindowError::State(
                "window requests are only available during event or delivery handlers",
            ));
        }
        if !self.window_live_in_tree(request.from) {
            return Err(WindowError::Stale);
        }
        if let WindowAction::Show(key) = request.action
            && !self.catalog.contains_key(key)
        {
            return Err(WindowError::UnknownWindow(key));
        }
        if self.turn.window_requests >= TurnBudget::DEFAULT.window_requests {
            self.turn.budget_exceeded = true;
            return Err(WindowError::BudgetExceeded);
        }
        self.turn.window_requests += 1;
        self.window_requests.push(request);
        Ok(())
    }

    /// 会话动作与窗口请求共用 Event/Delivery 阶段门，但只按目录键打开窗口。
    pub(crate) fn queue_session_request(
        &mut self,
        action: SessionAction,
    ) -> Result<(), SessionError> {
        if !matches!(self.phase, Phase::Event | Phase::Delivery) {
            return Err(SessionError::State(
                "session requests are only available during event or delivery handlers",
            ));
        }
        if self.session.quitting {
            return Err(SessionError::Ended);
        }
        if let SessionAction::Show(key) = action
            && !self.catalog.contains_key(key)
        {
            return Err(SessionError::UnknownWindow(key));
        }
        if self.turn.window_requests >= TurnBudget::DEFAULT.window_requests {
            self.turn.budget_exceeded = true;
            return Err(SessionError::BudgetExceeded);
        }
        self.turn.window_requests += 1;
        self.session.requests.push(action);
        Ok(())
    }

    /// factory 注册入口共用的阶段、owner 与 activation 校验。
    pub(super) fn ensure_factory_registration(
        &self,
        window: WindowCtx,
        message: &'static str,
    ) -> Result<(), WindowError> {
        if self.phase != Phase::Setup || self.current_owner != Some(window.owner) {
            return Err(WindowError::State(message));
        }
        if !self.window_is_live(window.key, window.activation, window.owner) {
            return Err(WindowError::Stale);
        }
        Ok(())
    }

    /// 在窗口 factory 中登记关闭处理器；必须是该 activation 自己的 Setup。
    ///
    /// 被拒绝的 `handler` 登记到 [`State::pending_value_drops`]，由公开入口
    /// `WindowCtx::on_close` 在借用之外析构；处理器闭包捕获的用户 `Drop`
    /// 因此不会在 State 借用内重入 runtime。
    pub(crate) fn register_close_handler(
        &mut self,
        window: WindowCtx,
        handler: CloseHandler,
    ) -> Result<(), WindowError> {
        if let Err(error) = self.ensure_factory_registration(
            window,
            "close handlers must be registered during the window factory",
        ) {
            self.defer_value_drop(Some(handler));
            return Err(error);
        }
        if self.close_handlers.contains_key(window.key) {
            self.defer_value_drop(Some(handler));
            return Err(WindowError::State(
                "a close handler is already registered for this activation",
            ));
        }
        self.close_handlers.insert(window.key, handler);
        Ok(())
    }

    /// 在窗口 factory 中登记文件拖放处理器；必须是该 activation 自己的 Setup。
    ///
    /// 拒绝路径的处理器析构规则同 [`State::register_close_handler`]。
    pub(crate) fn register_drop_handler(
        &mut self,
        window: WindowCtx,
        handler: DropHandler,
    ) -> Result<(), WindowError> {
        if let Err(error) = self.ensure_factory_registration(
            window,
            "drop handlers must be registered during the window factory",
        ) {
            self.defer_value_drop(Some(handler));
            return Err(error);
        }
        if self.drop_handlers.contains_key(window.key) {
            self.defer_value_drop(Some(handler));
            return Err(WindowError::State(
                "a drop handler is already registered for this activation",
            ));
        }
        self.drop_handlers.insert(window.key, handler);
        Ok(())
    }

    /// 在窗口 factory 中登记窗口根 keydown fallback；每个 activation 一次。
    ///
    /// 拒绝路径的处理器析构规则同 [`State::register_close_handler`]。
    pub(crate) fn register_keydown_handler(
        &mut self,
        window: WindowCtx,
        handler: WindowKeyDownHandler,
    ) -> Result<(), WindowError> {
        if let Err(error) = self.ensure_factory_registration(
            window,
            "keydown handlers must be registered during the window factory",
        ) {
            self.defer_value_drop(Some(handler));
            return Err(error);
        }
        if self.keydown_handlers.contains_key(window.key) {
            self.defer_value_drop(Some(handler));
            return Err(WindowError::State(
                "a keydown handler is already registered for this activation",
            ));
        }
        self.keydown_handlers.insert(window.key, handler);
        Ok(())
    }

    /// 在窗口 factory 中登记命令处理器；只接受该 activation 自己的 Setup。
    ///
    /// 拒绝路径的处理器析构规则同 [`State::register_close_handler`]。
    pub(crate) fn register_command_handler(
        &mut self,
        window: WindowCtx,
        id: &'static str,
        handler: CommandHandler,
    ) -> Result<(), WindowError> {
        if let Err(error) = self.ensure_factory_registration(
            window,
            "command handlers must be registered during the window factory",
        ) {
            self.defer_value_drop(Some(handler));
            return Err(error);
        }
        if !self.menu_declares(window.key, id) {
            self.defer_value_drop(Some(handler));
            return Err(WindowError::Command(CommandError::UnknownCommand(id)));
        }
        let handlers = self.command_handlers.entry(window.key).or_default();
        if handlers.contains_key(id) {
            self.defer_value_drop(Some(handler));
            return Err(WindowError::Command(CommandError::AlreadyRegistered(id)));
        }
        handlers.insert(id, handler);
        Ok(())
    }

    /// 在窗口 factory 中登记只读菜单状态回调；每个 activation 一次。
    ///
    /// 拒绝路径的处理器析构规则同 [`State::register_close_handler`]。
    pub(crate) fn register_menu_state_handler(
        &mut self,
        window: WindowCtx,
        handler: MenuStateHandler,
    ) -> Result<(), WindowError> {
        if let Err(error) = self.ensure_factory_registration(
            window,
            "menu state handlers must be registered during the window factory",
        ) {
            self.defer_value_drop(Some(handler));
            return Err(error);
        }
        if self.menu_state_handlers.contains_key(window.key) {
            self.defer_value_drop(Some(handler));
            return Err(WindowError::State(
                "a menu state handler is already registered for this activation",
            ));
        }
        self.menu_state_handlers.insert(window.key, handler);
        Ok(())
    }

    /// 菜单声明但既没有窗口处理器也没有应用级处理器的第一个命令 id。
    ///
    /// 打开窗口前必须为空。应用级处理器可以被多个窗口的菜单共享，因此声明
    /// 项不要求在 factory 里重复注册。
    pub(crate) fn missing_command_handler(&self, key: &'static str) -> Option<&'static str> {
        let entry = self.catalog.get(key)?;
        let handlers = self.command_handlers.get(key);
        entry
            .menu
            .iter()
            .chain(entry.context_menu.iter())
            .flat_map(MenuSpec::command_ids)
            .find(|id| {
                !self.app_command_handlers.contains_key(id)
                    && handlers.is_none_or(|handlers| !handlers.contains_key(id))
            })
    }

    /// 窗口的菜单栏或上下文菜单是否声明了这个命令 id。
    pub(crate) fn menu_declares(&self, key: &'static str, id: &str) -> bool {
        self.catalog.get(key).is_some_and(|entry| {
            entry
                .menu
                .iter()
                .chain(entry.context_menu.iter())
                .any(|menu| menu.contains_command(id))
        })
    }

    /// 当前 activation 注册的命令处理器。
    pub(crate) fn command_handler(&self, key: &'static str, id: &str) -> Option<CommandHandler> {
        self.command_handlers
            .get(key)
            .and_then(|handlers| handlers.get(id))
            .cloned()
    }

    /// 应用级命令处理器；窗口关闭不影响它。
    pub(crate) fn app_command_handler(&self, id: &str) -> Option<CommandHandler> {
        self.app_command_handlers.get(id).cloned()
    }

    /// 确认窗口读取父窗口当前 epoch 的请求；普通窗口或没有待决请求时为 `None`。
    pub(crate) fn close_request_for(
        &self,
        window: WindowCtx,
    ) -> Result<Option<CloseRequest>, WindowError> {
        if !self.window_is_live(window.key, window.activation, window.owner) {
            return Err(WindowError::Stale);
        }
        let Some(entry) = self.catalog.get(window.key) else {
            return Err(WindowError::UnknownWindow(window.key));
        };
        let WindowRole::CloseConfirmation { parent } = entry.spec.role() else {
            return Ok(None);
        };
        let Some(epoch) = self.close_epochs.get(parent) else {
            return Ok(None);
        };
        if epoch.confirmation != window.key
            || !self.window_is_live(
                epoch.parent.key,
                epoch.parent.activation,
                epoch.parent.owner,
            )
        {
            return Ok(None);
        }
        Ok(Some(CloseRequest::new(self.id, epoch.parent, epoch.id)))
    }

    /// 记录一次回复；第一个有效回复赢得 epoch，其余返回 `Stale`。
    pub(crate) fn queue_close_reply(
        &mut self,
        request: CloseRequest,
        reply: CloseReply,
    ) -> Result<(), WindowError> {
        if !matches!(self.phase, Phase::Event | Phase::Delivery) {
            return Err(WindowError::State(
                "close replies are only available during event or delivery handlers",
            ));
        }
        let epoch = self.close_epochs.get(request.parent.key);
        let valid = epoch.is_some_and(|epoch| {
            epoch.id == request.epoch
                && epoch.parent == request.parent
                && epoch.reply.is_none()
                && self.window_is_live(
                    request.parent.key,
                    request.parent.activation,
                    request.parent.owner,
                )
        });
        if !valid {
            return Err(WindowError::Stale);
        }
        let Some(epoch) = self.close_epochs.get_mut(request.parent.key) else {
            return Err(WindowError::Stale);
        };
        epoch.reply = Some(reply);
        self.close_replies
            .push(CloseReplyRequest { request, reply });
        Ok(())
    }

    /// 目录中绑定到 `parent` 的确认窗口；目录校验保证至多一个。
    pub(crate) fn confirmation_window(&self, parent: &'static str) -> Option<&'static str> {
        self.catalog.iter().find_map(|(key, entry)| {
            (entry.spec.confirmation_parent() == Some(parent)).then_some(*key)
        })
    }

    /// 作为某个待决 epoch 确认窗口的父窗口 identity。
    pub(crate) fn pending_parent_for_confirmation(&self, key: &'static str) -> Option<WindowCtx> {
        self.close_epochs
            .values()
            .find(|epoch| epoch.confirmation == key)
            .map(|epoch| epoch.parent)
    }

    /// 可见且没有待决关闭的窗口才接收输入。
    pub(crate) fn window_accepts_input(&self, key: &'static str) -> bool {
        self.window_is_visible(key) && !self.close_epochs.contains_key(key)
    }

    /// 该 activation 是否有待决关闭；待决期间窗口所有权交付延迟到 epoch 解除。
    ///
    /// 只匹配同一 activation：旧 epoch 不会拦住重开后的新窗口。
    pub(crate) fn window_close_pending(&self, window: WindowCtx) -> bool {
        self.close_epochs
            .get(window.key)
            .is_some_and(|epoch| epoch.parent == window)
    }

    pub(super) fn element_accepts_input(&self, element: usize) -> bool {
        self.tree_for_element(element).is_some_and(|key| match key {
            TreeSlot::Root => true,
            TreeSlot::Window(key) => self.window_accepts_input(key),
        })
    }

    /// 正常关闭只取消窗口所有权交付；app 所有权任务按声明继续存活。
    pub(crate) fn cancel_window(&mut self, key: &'static str, activation: u32) {
        self.cancel_window_tasks(key, activation);
        self.mark_window_closed(key);
    }

    /// 失败的挂载还取消在该 setup 子树中启动的任务，包括 app 所有权任务。
    pub(crate) fn abort_window(&mut self, key: &'static str, activation: u32, owner: u32) {
        self.cancel_window_tasks(key, activation);
        self.cancel_tasks_started_under(owner);
        self.mark_window_closed(key);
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

    /// 可编辑的文本输入：文本输入、未禁用、未在组合中。
    pub(super) fn require_editable_text_input(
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
    pub(super) fn element_slot(&self, node: NodeId) -> Option<usize> {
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
    pub(super) fn element_for_node(&self, node: NodeId) -> Result<usize, DispatchError> {
        self.element_for_node_with(node, false)
    }

    /// 与 [`State::element_for_node`] 相同；`allow_suspended` 仅供取消 IME 组合使用，
    /// 否则用户无法从模态关闭提示中取消父窗口里已经开始的组合。
    pub(super) fn element_for_node_with(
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

    /// 原生控件与显式挂接 focus/blur 的元素参与遍历；禁用元素不参与接任或 Tab 顺序。
    pub(super) fn is_focusable(&self, element: usize) -> bool {
        !self.element_effectively_disabled(element) && self.element_is_inherently_focusable(element)
    }

    /// 元素本身的键盘可聚焦语义；`disabled` 与可见性由调用方另行组合。
    pub(super) fn element_is_inherently_focusable(&self, element: usize) -> bool {
        inherent_focusable(
            self,
            self.element_tag(element),
            self.element_events(element),
        )
    }

    /// Tab/方向键共用的确定性前序：控件先于自己的子树，Show 只看活动分支，For 按业务顺序。
    pub(super) fn focus_order(&self, key: TreeSlot) -> Vec<usize> {
        let mut order = Vec::new();
        if let Some(tree) = self.tree(key) {
            collect_focusable(self, &tree.nodes, &mut order);
        }
        order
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

impl LocalState {
    pub(super) fn is_composing(&self) -> bool {
        matches!(self, Self::TextInput(editor) if editor.is_composing())
    }
}

impl TextEditing {
    pub(super) fn new(origin: u64) -> Self {
        Self {
            value: String::new(),
            caret: 0,
            anchor: 0,
            selection: None,
            composition: None,
            history: TextHistory::default(),
            lineage: EditLineage::new(origin),
        }
    }

    pub(super) fn is_composing(&self) -> bool {
        self.composition.is_some()
    }

    /// 记一次本地派发并把编辑器文本推进到派发值；处理器随后运行。
    ///
    /// `attempt` 是派发快照里的值绑定写入代数，`turn` 是派发所在 turn 的
    /// epoch。两者一起界定结算窗口：只有同一 turn 的值阶段可以把代数差异
    /// 当作处理器写入。
    pub(super) fn dispatch(&mut self, value: &str, attempt: Option<u64>, turn: u64) -> TextTrace {
        self.adopt(value);
        let lineage = &mut self.lineage;
        lineage.revision = lineage.revision.wrapping_add(1);
        lineage.in_flight.push_back(DispatchedEdit {
            revision: lineage.revision,
            digest: text_digest(value),
        });
        while lineage.in_flight.len() > TEXT_IN_FLIGHT {
            lineage.in_flight.pop_front();
        }
        lineage.pending_turn = Some(PendingTurn { turn, attempt });
        TextTrace::LocalEdit {
            origin: lineage.origin,
            revision: lineage.revision,
        }
    }

    /// 归约刷新看到的已提交值；返回需要写入 trace 的分类事件。
    ///
    /// 模型是值的权威，但模型可能滞后于本地编辑。分类依据是编辑谱系而不是
    /// 单纯的“值变了”：同一 turn 内处理器写过的绑定按结算处理（包括归一化、
    /// 截断或写回原值）；晚到的旧 revision 结算被忽略；其余变化是外部替换。
    /// 命令失败后保留的 turn 身份不能跨 turn 结算：之后 turn 的删除是投递
    /// 滞后，本地文本保留到卸载。
    pub(super) fn observe(
        &mut self,
        committed: &str,
        epoch: Option<u64>,
        turn: u64,
    ) -> Option<TextTrace> {
        let origin = self.lineage.origin;
        if self.lineage.observed.is_none() {
            // 挂载后的第一次刷新：以绑定值初始化编辑器，没有可分类的编辑。
            self.adopt(committed);
            self.lineage.observed = Some(committed.to_owned());
            return None;
        }
        let observed_changed = self.lineage.observed.as_deref() != Some(committed);
        // 只有派发所在 turn 的值阶段消费 turn 身份；其它 turn 的刷新保留它，
        // 因而代数差异不会把之后 turn 的删除误判成同一命令内的处理器写入。
        let same_turn = self
            .lineage
            .pending_turn
            .filter(|pending| pending.turn == turn);
        if same_turn.is_some() {
            self.lineage.pending_turn = None;
        }
        // 只有高于结算水位的派发才是当前编辑；更早的记录只用于辨认晚到值。
        let pending = self
            .lineage
            .in_flight
            .back()
            .filter(|edit| edit.revision > self.lineage.settled)
            .map(|edit| edit.revision);
        let digest = text_digest(committed);
        let stale = self
            .lineage
            .in_flight
            .iter()
            .rev()
            .find(|edit| Some(edit.revision) != pending && edit.digest == digest)
            .map(|edit| edit.revision);
        let event = match pending {
            None => {
                if self.value == committed {
                    None
                } else if let Some(stale) = stale {
                    // 已结算 revision 的晚到或重复值：本地文本与历史保持不变。
                    Some(TextTrace::StaleSettlement {
                        origin,
                        current: self.lineage.revision,
                        stale,
                    })
                } else {
                    Some(self.external_reset(committed))
                }
            }
            Some(revision) => {
                let matched = self
                    .lineage
                    .in_flight
                    .back()
                    .is_some_and(|edit| edit.revision == revision && edit.digest == digest);
                if matched {
                    let normalized = self.settle_committed(committed, revision);
                    Some(TextTrace::Settlement {
                        origin,
                        revision,
                        normalized,
                    })
                } else if let Some(stale) = stale {
                    // 旧 revision 的结算晚到：保留最新本地文本与历史。
                    Some(TextTrace::StaleSettlement {
                        origin,
                        current: revision,
                        stale,
                    })
                } else if let Some(pending) = same_turn {
                    let written = match (pending.attempt, epoch) {
                        (None, _) | (Some(_), None) => true,
                        (Some(base), Some(current)) => base != current,
                    };
                    // 同一 turn 的刷新：处理器已经处理过这次编辑，写入值
                    // 即使等于旧值或被归一化，也仍是这次编辑的结算。
                    if written || observed_changed {
                        let normalized = self.settle_committed(committed, revision);
                        Some(TextTrace::Settlement {
                            origin,
                            revision,
                            normalized,
                        })
                    } else {
                        None
                    }
                } else if !observed_changed {
                    // 模型仍停在编辑前的值：处理器把写入推迟到了之后的命令。
                    None
                } else {
                    Some(self.external_reset(committed))
                }
            }
        };
        self.note_observed(committed);
        event
    }

    /// 结算当前派发：采用提交值、夹取偏移并推进结算水位。
    pub(super) fn settle_committed(&mut self, committed: &str, revision: u64) -> bool {
        let normalized = self.value != committed;
        self.settle_value(committed);
        self.lineage.settled = self.lineage.settled.max(revision);
        self.lineage.in_flight.pop_back();
        self.lineage.pending_turn = None;
        normalized
    }

    /// 外部替换：丢弃在途派发、清空历史、采用模型值并确定 selection 结果。
    ///
    /// 组合中到达的替换取消组合：preedit 被丢弃且不派发 `on:input`，caret
    /// 落到新值末尾。非组合替换按下述规则夹取：空值归零并清空选择；非空值
    /// 夹取 caret/anchor，完整落在新值内的 selection 保留，越界的收拢到末尾。
    pub(super) fn external_reset(&mut self, committed: &str) -> TextTrace {
        let origin = self.lineage.origin;
        let revision = self.lineage.revision;
        self.history.clear();
        self.lineage.in_flight.clear();
        self.lineage.pending_turn = None;
        self.lineage.settled = self.lineage.revision;
        self.adopt(committed);
        let length = self.value.chars().count();
        if self.composition.take().is_some() {
            self.caret = length;
            self.anchor = length;
            self.selection = None;
            return TextTrace::CompositionCancelledByReset { origin, revision };
        }
        if length == 0 {
            self.caret = 0;
            self.anchor = 0;
            self.selection = None;
        } else if self.selection.is_some_and(|(_, end)| end > length) {
            self.caret = length;
            self.anchor = length;
            self.selection = None;
        } else {
            self.caret = self.caret.min(length);
            self.anchor = self.anchor.min(length);
        }
        TextTrace::ExternalReset { origin, revision }
    }

    /// handler 拒绝一次 undo/redo 后恢复派发前的本地快照。
    ///
    /// 不能只丢弃谱系记录：本地文本若停在拒绝的目标值，flush 会把它当成
    /// 外部替换并清空历史；恢复后模型值与本地值一致，历史与 caret 保留。
    pub(super) fn restore_dispatch(&mut self, snapshot: &TextSnapshot) {
        self.adopt(&snapshot.value);
        self.caret = snapshot.caret;
        self.anchor = snapshot.anchor;
        self.selection = snapshot.selection;
        self.clamp_offsets();
    }

    /// 采用模型值并把 caret/anchor/selection 夹回文本范围。
    pub(super) fn settle_value(&mut self, value: &str) {
        self.adopt(value);
        self.clamp_offsets();
    }

    pub(super) fn adopt(&mut self, value: &str) {
        if self.value != value {
            self.value.clear();
            self.value.push_str(value);
        }
    }

    pub(super) fn note_observed(&mut self, committed: &str) {
        if self.lineage.observed.as_deref() != Some(committed) {
            self.lineage.observed = Some(committed.to_owned());
        }
    }

    pub(super) fn clamp_offsets(&mut self) {
        let length = self.value.chars().count();
        self.caret = self.caret.min(length);
        self.anchor = self.anchor.min(length);
        if let Some((start, end)) = self.selection {
            self.selection = Some(text_edit::normalized_range(start, end, length));
        }
    }

    /// 元素卸载时释放编辑器文本、历史与谱系观察值。
    pub(super) fn reset(&mut self) {
        self.value = String::new();
        self.history.clear();
        self.lineage.discard_pending();
        self.lineage.observed = None;
    }
}

impl EditLineage {
    pub(super) fn new(origin: u64) -> Self {
        Self {
            origin,
            revision: 0,
            settled: 0,
            in_flight: VecDeque::new(),
            observed: None,
            pending_turn: None,
        }
    }

    /// 丢弃在途派发与结算窗口；外部整体替换或卸载使用。
    pub(super) fn discard_pending(&mut self) {
        self.in_flight.clear();
        self.pending_turn = None;
    }

    /// 处理器 panic：这次编辑不再等待结算。
    ///
    /// 命令错误不放弃派发；只有本地帧已经回滚的入口（组合提交在发布之前
    /// 失败）在回滚时一并放弃。
    pub(super) fn abort_dispatch(&mut self) {
        self.pending_turn = None;
        self.in_flight.pop_back();
    }
}

/// 编辑值的稳定摘要；同一进程内的相等比较足够，不用于持久化或跨进程。
pub(super) fn text_digest(value: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

impl Composition {
    /// 组合替换的字符区间；没有范围选择时折叠在组合开始的 caret。
    pub(super) fn base_range(&self) -> (usize, usize) {
        match self.base_selection {
            Some((start, end)) => (start.min(end), start.max(end)),
            None => (self.base_caret, self.base_caret),
        }
    }
}

impl TextFrame {
    pub(super) fn of(editor: &TextEditing) -> Self {
        Self {
            value: editor.value.clone(),
            caret: editor.caret,
            anchor: editor.anchor,
            // 折叠选择的 `None` 与 `Some((c, c))` 是同一位置；比较前统一。
            selection: editor.selection.filter(|(start, end)| start != end),
            preedit: editor
                .composition
                .as_ref()
                .map(|composition| composition.preedit.clone()),
        }
    }
}

/// 当前仍挂载的输入帧；槽位已卸载或复用时不读取旧本地状态。
pub(super) fn text_frame(state: &State, node: NodeId, element: usize) -> Option<TextFrame> {
    if !state.element_is_current(element, node) {
        return None;
    }
    match state.element_local(element) {
        LocalState::TextInput(editor) => Some(TextFrame::of(editor)),
        LocalState::Checkbox { .. } | LocalState::None => None,
    }
}

impl TextEntry {
    pub(super) fn bytes(&self) -> usize {
        self.before.value.len() + self.after.value.len()
    }
}

impl TextHistory {
    pub(super) fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.undo_bytes = 0;
        self.redo_bytes = 0;
        self.run = None;
    }

    /// 结束当前连续输入；下一次单字符插入开启新的撤销步。
    pub(super) fn break_run(&mut self) {
        self.run = None;
    }

    /// 记录一次已提交编辑；提交前后值相同则不记录，也不清空 redo。
    ///
    /// 相邻单字符插入在同一个 run 内合并：保留最早的 `before`，只推进
    /// `after`。空白并入前一个 run，下一个非空白字符、其它编辑种类、
    /// 移动、焦点变化或撤销/重做都会结束 run。
    pub(super) fn record(&mut self, before: TextSnapshot, after: TextSnapshot, kind: EditKind) {
        if before.value == after.value {
            return;
        }
        self.redo.clear();
        self.redo_bytes = 0;
        let EditKind::Typing(scalar) = kind else {
            self.run = None;
            self.push_undo(TextEntry { before, after });
            return;
        };
        if self.can_extend_run(scalar, &before) {
            let entry = self.undo.back_mut().expect("an open run has an entry");
            self.undo_bytes = self.undo_bytes.saturating_sub(entry.bytes());
            entry.after = after;
            self.undo_bytes += entry.bytes();
            let run = self.run.as_mut().expect("an open run has state");
            run.scalars += 1;
            run.last = scalar;
            trim_history(&mut self.undo, &mut self.undo_bytes);
            if self.undo.is_empty() {
                self.run = None;
            }
            return;
        }
        self.run = Some(InsertRun {
            scalars: 1,
            last: scalar,
        });
        self.push_undo(TextEntry { before, after });
    }

    pub(super) fn can_extend_run(&self, scalar: char, before: &TextSnapshot) -> bool {
        let Some(run) = self.run else {
            return false;
        };
        if run.scalars >= INSERT_RUN_SCALARS {
            return false;
        }
        // 空白附在前一个词上；下一个词的首字符开启新步。
        if run.last.is_whitespace() && !scalar.is_whitespace() {
            return false;
        }
        // run 必须仍指向栈顶，且这次插入紧接在它记录的状态之后。
        self.undo.back().is_some_and(|entry| entry.after == *before)
    }

    pub(super) fn push_undo(&mut self, entry: TextEntry) {
        self.undo_bytes += entry.bytes();
        self.undo.push_back(entry);
        trim_history(&mut self.undo, &mut self.undo_bytes);
    }

    pub(super) fn push_redo(&mut self, entry: TextEntry) {
        self.redo_bytes += entry.bytes();
        self.redo.push_back(entry);
        trim_history(&mut self.redo, &mut self.redo_bytes);
    }

    /// 取走 undo 栈顶，并同步扣减它占用的字节预算。
    pub(super) fn pop_undo(&mut self) -> Option<TextEntry> {
        let entry = self.undo.pop_back()?;
        self.undo_bytes = self.undo_bytes.saturating_sub(entry.bytes());
        if self.undo.is_empty() {
            self.undo_bytes = 0;
        }
        Some(entry)
    }

    /// 取走 redo 栈顶，并同步扣减它占用的字节预算。
    pub(super) fn pop_redo(&mut self) -> Option<TextEntry> {
        let entry = self.redo.pop_back()?;
        self.redo_bytes = self.redo_bytes.saturating_sub(entry.bytes());
        if self.redo.is_empty() {
            self.redo_bytes = 0;
        }
        Some(entry)
    }
}

/// 淘汰最旧条目，直到条目数与快照文本字节数都回到上限内。
pub(super) fn trim_history(stack: &mut VecDeque<TextEntry>, bytes: &mut usize) {
    while stack.len() > HISTORY_ENTRIES || (*bytes > HISTORY_BYTES && !stack.is_empty()) {
        if let Some(entry) = stack.pop_front() {
            *bytes -= entry.bytes();
        }
    }
}

pub(super) fn text_snapshot(local: &LocalState) -> Option<TextSnapshot> {
    let LocalState::TextInput(editor) = local else {
        return None;
    };
    Some(TextSnapshot {
        value: editor.value.clone(),
        caret: editor.caret,
        anchor: editor.anchor,
        selection: editor.selection,
    })
}

impl ForData {
    /// 宿主可见行带的几何参数：声明的行高与顶部 spacer 元素槽位。
    ///
    /// 只有窗口化 For 才发布行带（[`SnapshotRowBand`]）：行高与 spacer
    /// 同时存在时，快照才携带 `first_row`/`total_rows`，这两个字段也才
    /// 是已提交呈现的一部分。未窗口化 For 的 `total_rows` 会随静态行集
    /// 里从未挂载的已删除行变化，宿主看不到，不构成呈现变化。
    pub(super) fn host_row_band(&self) -> Option<(Length, usize)> {
        let row_height = self.row_height?;
        let (top, _) = self.spacers?;
        Some((row_height, top))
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

impl CloseSourceGuard {
    pub(super) fn enter(source: CloseSource) -> Self {
        let previous = with_state(|state| {
            let previous = state.active_close_source;
            state.active_close_source = Some(source);
            previous
        });
        Self {
            previous,
            restored: false,
        }
    }

    pub(super) fn restore(&mut self) {
        if !self.restored {
            with_state(|state| state.active_close_source = self.previous);
            self.restored = true;
        }
    }
}

impl Drop for CloseSourceGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

/// 排队窗口/会话请求中可由诊断承载的应用契约失败。
///
/// 创建守卫、挂载/首帧刷新与关闭协议失败都只描述应用代码违反契约；失败
/// 发生在关闭之前时窗口保持失败前状态，关闭/quit 的 cleanup 失败则在窗口
/// 已经关闭之后报告。目标级拒绝（`Stale`、`WrongRuntime`、`State` 等）仍由
/// 入口错误表达。宿主用同一分类决定是否继续消息循环。
///
/// 与宿主 `zenui-windows` 的同名分类器必须保持同步：新增或移除受
/// containment 的变体时两边一起改。
pub(super) fn contained_request_error(error: &WindowError) -> bool {
    matches!(
        error,
        WindowError::Creation(_) | WindowError::Mount(_) | WindowError::Close(_)
    )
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
    /// 创建一个没有窗口、没有已挂载界面的运行时。
    pub fn new() -> Self {
        Self {
            state: Rc::new(RefCell::new(State::new())),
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

    /// 失败的计划先撤销交付，再释放已创建的界面与 Owner。
    ///
    /// `pending_mark` 是打开操作开始时的暂存队列长度：收尾只撤销本次打开
    /// 追加的记录。更早的公开刷新暂存项属于另一个操作，必须保留给下一次
    /// 普通 turn，不能被一次失败的打开静默清空。
    pub(super) fn abort_open(
        &mut self,
        key: &'static str,
        activation: u32,
        owner: u32,
        tree: Option<Vec<MountedNode>>,
        pending_mark: usize,
    ) {
        with_state(|state| state.abort_window(key, activation, owner));
        if let Some(mut nodes) = tree {
            self.release_nodes(&mut nodes);
        }
        // `with_state` 在返回前 drain 释放批次，因此 dispose_owner 登记的
        // cleanup 已经运行完毕，包括它们新记录的错误。
        with_state(|state| {
            state.dispose_owner(owner);
            state.drop_tree_binding_table(TreeSlot::Window(key));
        });
        // 被放弃的 activation 不能把 factory/memo/cleanup 的错误旁路留给
        // 后续 turn：在收尾之后取走并清掉。失败的打开没有 turn 报告可以
        // 交付它们；已释放 Store 的读取器也在这里一并回收。
        with_state(|state| {
            state.fault = None;
            state.write_error = None;
            state.creation_error = None;
            state.structure_write = None;
            state.structure_write_scopes.clear();
            state.refresh_errors.clear();
            state.turn.pending_errors.truncate(pending_mark);
            state.prune_store_readers();
        });
        // 被放弃的挂载是最后一棵树时，之后没有绑定会再运行刷新 step 0 与
        // 值阶段：与其它无窗口入口一样立即结算延迟清理并丢弃已消费的提交
        // 日志。仍存活的树还要在下一步值阶段消费这份日志，不能提前丢弃。
        if with_state(|state| state.trees.is_empty()) {
            self.settle_windowless_cleanup();
        }
    }

    /// 声明静态窗口目录；声明本身不运行 factory，也不挂载界面。
    ///
    /// 目录必须先于任何窗口 factory，并且只声明一次。重复键在
    /// [`WindowCatalog::window`] 立即报错；缺失或多个 primary 在这里报错。
    pub fn declare_windows(
        &mut self,
        declare: impl FnOnce(&mut WindowCatalog) -> Result<(), CatalogError>,
    ) -> Result<(), CatalogError> {
        {
            let state = self.state.borrow();
            if state.catalog_declared {
                return Err(CatalogError::AlreadyDeclared);
            }
            if state.runtime_started() {
                return Err(CatalogError::DeclaredAfterWindow);
            }
        }
        let mut catalog = WindowCatalog::new();
        declare(&mut catalog)?;
        let (entries, primary) = catalog.finish()?;
        let mut state = self.state.borrow_mut();
        state.catalog = entries;
        state.primary = Some(primary);
        state.catalog_declared = true;
        Ok(())
    }

    /// 目录声明的 primary 键；尚未声明目录时为 `None`。
    pub fn primary_key(&self) -> Option<&'static str> {
        self.state.borrow().primary
    }

    /// 窗口打开、关闭、隐藏或显示时递增的修订号；无变化时宿主可跳过扫描。
    pub fn window_revision(&self) -> u64 {
        self.state.borrow().window_revision
    }

    /// 当前仍存活的窗口及目录描述，按目录键排序。
    ///
    /// 原生宿主用它增量同步 HWND；headless 调用方通常直接按键操作。
    pub fn windows(&self) -> Vec<WindowInfo> {
        let state = self.state.borrow();
        state
            .windows
            .keys()
            .filter_map(|key| {
                let window = state.window_ctx(key)?;
                let spec = state.catalog.get(key)?.spec;
                Some(WindowInfo {
                    window,
                    spec,
                    visible: state.window_is_visible(key),
                })
            })
            .collect()
    }

    /// 窗口目录声明的静态菜单；没有菜单、窗口已关闭或属于另一个 Runtime 时为 `None`。
    ///
    /// 原生宿主在创建 HWND 时读取这份声明；菜单命令仍经运行时命令路径派发。
    pub fn window_menu(&self, window: WindowCtx) -> Option<MenuSpec> {
        if !self.window_alive(window) {
            return None;
        }
        let state = self.state.borrow();
        state.catalog.get(window.key)?.menu.clone()
    }

    /// 窗口声明的窗口级上下文菜单；没有声明、窗口已关闭或属于另一个 Runtime
    /// 时为 `None`。菜单在打开时由宿主构建，命令仍经运行时命令路径派发。
    pub fn window_context_menu(&self, window: WindowCtx) -> Option<MenuSpec> {
        if !self.window_alive(window) {
            return None;
        }
        let state = self.state.borrow();
        state.catalog.get(window.key)?.context_menu.clone()
    }

    /// 在只读作用域内求值窗口的菜单状态回调。
    ///
    /// 没有注册回调时返回 `Ok(None)`，宿主使用命令的声明默认状态。回调内的
    /// Signal 写与 Store 事务被拒绝并作为 typed error 返回，模型保持已提交值；
    /// 回调 panic 被 contain。宿主在 `WM_INITMENU`/`WM_INITMENUPOPUP` 与命令
    /// 派发前调用。
    ///
    /// 回调可能同时记录创建拒绝、Context fault 与写入错误；本入口只有一个
    /// typed 错误通道，按 **Creation → Context → Write** 的优先级返回，其余
    /// 错误在本次调用内消费，不会留给之后无关的 turn/刷新。（flush 的入口
    /// 主错误优先级是 StructureWriteRejected → Context → Write → Creation，
    /// 并把其余错误以 typed 记录并入本轮报告；两者都不静默丢弃并发错误。）
    pub fn menu_state(
        &self,
        window: WindowCtx,
        command: &MenuCommand,
    ) -> Result<Option<MenuCommandState>, MenuStateError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(MenuStateError::WrongRuntime);
        }
        let handler = {
            let state = state.borrow();
            if !state.window_is_live(window.key, window.activation, window.owner) {
                return Err(MenuStateError::Stale);
            }
            state.menu_state_handlers.get(window.key).cloned()
        };
        let Some(handler) = handler else {
            return Ok(None);
        };
        context::install(&state, || {
            let previous_phase = with_state(|state| {
                state.fault = None;
                state.write_error = None;
                state.creation_error = None;
                state.read_only += 1;
                state.phase
            });
            let outcome = catch_panic(|| handler(command));
            with_state(|state| {
                state.phase = previous_phase;
                state.read_only = state.read_only.saturating_sub(1);
            });
            let value = match outcome {
                Ok(value) => value,
                Err(panic) => {
                    // 展开前记录的部分 fault 不属于任何调用方，丢弃后再报告 panic。
                    with_state(|state| {
                        state.fault = None;
                        state.write_error = None;
                        state.creation_error = None;
                    });
                    return Err(MenuStateError::HandlerPanicked(panic));
                }
            };
            // 回调可能同时记录创建拒绝、上下文 fault 与写入错误；一次
            // 回调只能返回一个 typed 错误，但三类都必须取走，不能把并发
            // 错误留给后续无关的 turn/刷新。Creation 优先，因为它说明回调
            // 违反了创建契约；其余错误已消费。
            let (creation, fault, write_error) = with_state(|state| {
                (
                    state.creation_error.take(),
                    state.fault.take(),
                    state.write_error.take(),
                )
            });
            if let Some(error) = creation {
                return Err(MenuStateError::Creation(error));
            }
            if let Some(fault) = fault {
                return Err(MenuStateError::Context {
                    operation: fault.operation,
                    phase: fault.phase,
                });
            }
            if let Some(error) = write_error {
                return Err(MenuStateError::Write(error));
            }
            Ok(Some(value))
        })
    }

    /// 在 `window` 的诊断归属下运行一个窗口生命周期动作。
    ///
    /// 期间记录的开发诊断（包括 `with_state` 末尾 disposals 里的 cleanup
    /// panic）带上该窗口键，宿主排空时不再按 turn 猜测归属。嵌套调用恢复
    /// 外层归属；guard 在 unwind 时同样恢复。处理器 panic 已在各自的边界
    /// 内收敛，但用户值的析构 panic 仍可能穿过生命周期入口。
    pub(super) fn with_diagnostic_window<R>(
        &mut self,
        window: &'static str,
        action: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let _guard = DiagnosticWindowGuard::enter(&self.state, window);
        action(self)
    }

    /// 把一条已结算的请求失败记录为诊断，而不是留给宿主级错误通道。
    ///
    /// `window` 是请求的目标（`Show`）、来源（`Hide`）或实际发生故障的
    /// 窗口：关闭协议按故障位置归属，组内另一扇窗口的 cleanup 失败记到
    /// 那扇窗口，而不是发起关闭或回复的窗口。应用级 `Quit` 失败没有单一
    /// 窗口。`Pending` 关闭没有显示确认窗口时使用专用变体，保留父窗口
    /// activation 与目录键。
    ///
    /// 记录的变体不去重，运行时队列也没有条数上限（见
    /// [`State::push_diagnostic`]）；headless 调用方在重试之间应排空诊断，
    /// 否则每条失败都会留在队列里。
    pub(super) fn record_request_failure(
        &mut self,
        window: Option<&'static str>,
        error: &WindowError,
    ) {
        if !contained_request_error(error) {
            return;
        }
        let state = self.state.clone();
        let diagnostic = match (error, window) {
            (WindowError::Close(CloseError::ConfirmationNotShown), Some(key)) => {
                let activation = state.borrow().window_ctx(key).map(WindowCtx::activation_id);
                match activation {
                    Some(window) => RuntimeDiagnostic::CloseConfirmationNotShown {
                        window,
                        key: key.to_owned(),
                    },
                    None => RuntimeDiagnostic::WindowRequestFailed(error.clone()),
                }
            }
            _ => RuntimeDiagnostic::WindowRequestFailed(error.clone()),
        };
        let _guard = window.map(|key| DiagnosticWindowGuard::enter(&state, key));
        state.borrow_mut().push_diagnostic(diagnostic);
    }

    /// 显示目录中的窗口：未打开时运行 factory 产生新 activation；已打开时只聚焦，
    /// 隐藏的窗口恢复可见且不重跑 factory。
    ///
    /// factory 失败仍消耗这一代 activation；下一次成功打开使用新一代。
    /// 挂载或首帧刷新失败会释放新窗口并让它保持关闭。
    /// primary 窗口由 Host 首次显示；headless 调用方按目录键选择。
    /// 显式退出之后返回 [`WindowError::State`]，不再打开窗口。
    /// 挂载与首帧刷新产生的开发诊断归到这个窗口；确认窗口由内部 `show`
    /// 覆盖为它自己的键。
    pub fn show(&mut self, key: &'static str) -> Result<WindowCtx, WindowError> {
        self.with_diagnostic_window(key, |runtime| runtime.show_inner(key))
    }

    pub(super) fn show_inner(&mut self, key: &'static str) -> Result<WindowCtx, WindowError> {
        if self.state.borrow().session.quitting {
            return Err(WindowError::State("the application session has ended"));
        }
        let factory = {
            let state = self.state.borrow();
            let entry = state
                .catalog
                .get(key)
                .ok_or(WindowError::UnknownWindow(key))?;
            Rc::clone(&entry.factory)
        };
        if self.state.borrow().trees.contains_key(&TreeSlot::Root) {
            return Err(WindowError::State(
                "cannot show a window while a headless root is mounted",
            ));
        }
        let live = self.state.borrow().window_ctx(key);
        if let Some(window) = live {
            let mut state = self.state.borrow_mut();
            state.show_window(key);
            state.focused_window = Some(key);
            drop(state);
            return Ok(window);
        }
        self.open_window_at(key, move |window| factory(window))
    }

    /// 该 activation 是否在 factory 中注册了 `on_drop` 处理器。
    ///
    /// 原生宿主只在窗口可见且这里返回 `true` 时注册 OLE drop target；已关闭、
    /// 过期或外部 Runtime 的窗口返回 `false`。
    pub fn window_has_drop_handler(&self, window: WindowCtx) -> bool {
        let state = self.state.borrow();
        window.runtime == state.id
            && state.window_live_in_tree(window)
            && state.drop_handlers.contains_key(window.key)
    }

    /// 隐藏窗口：保留 activation、树、焦点与本地编辑状态，只停止输入与呈现。
    ///
    /// 参与待决关闭的窗口先按 Deny 结算：隐藏父窗口会恢复其输入与焦点后再隐藏；
    /// 隐藏确认窗口等于关闭确认窗口，父窗口回到可编辑状态。Deny 释放确认
    /// 窗口产生的诊断归到被释放的确认窗口，其余归到这个窗口。
    pub fn hide(&mut self, window: WindowCtx) -> Result<(), WindowError> {
        self.with_diagnostic_window(window.key(), |runtime| runtime.hide_inner(window))
    }

    pub(super) fn hide_inner(&mut self, window: WindowCtx) -> Result<(), WindowError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(WindowError::WrongRuntime);
        }
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(WindowError::Stale);
            }
            // 隐藏任何参与待决关闭的窗口都先按 Deny 结算，绝不隐式丢弃编辑。
            // Deny 的 cleanup 错误不能阻止隐藏本身：错误在窗口已经按 Deny
            // 结算后返回给调用方，原生可见性仍与运行时状态同步。
            let mut first_error = None;
            if let Some(parent) =
                with_state(|state| state.pending_parent_for_confirmation(window.key))
                && let Err(failure) = self.deny_close(parent)
            {
                first_error.get_or_insert(failure.error);
            }
            if !with_state(|state| state.window_live_in_tree(window)) {
                return match first_error {
                    Some(error) => Err(error),
                    None => Ok(()),
                };
            }
            if with_state(|state| state.close_epochs.contains_key(window.key))
                && let Err(failure) = self.deny_close(window)
            {
                first_error.get_or_insert(failure.error);
            }
            if with_state(|state| state.window_live_in_tree(window)) {
                let mut state = state.borrow_mut();
                state.hide_window(window.key);
                if state.focused_window == Some(window.key) {
                    state.focused_window = state.first_visible_window();
                }
            }
            match first_error {
                Some(error) => Err(error),
                None => Ok(()),
            }
        })
    }

    /// 向窗口投递一次已接受的文件拖放。
    ///
    /// 路径按给定顺序交给该 activation 在 factory 中注册的 `on_drop` 处理器；
    /// 处理器在 `Phase::Event` 中运行一次，可以写 Store/Signal、排队窗口请求与
    /// 启动任务。重复路径与 Unicode 原样保留，不做去重或规范化。
    ///
    /// 外部 Runtime 的窗口、已关闭/过期的 activation、隐藏窗口、等待关闭确认的
    /// 窗口、空路径与没有处理器的窗口都在进入事件阶段前拒绝。处理器返回的
    /// `Err` 或 panic 不成为入口错误：它们和 flush 失败一起进入返回的
    /// [`TurnReport::errors`]，已提交写入保留。
    ///
    /// `changed` 与 `reveal` 按 turn 开始时的已提交影子与收尾之后比较全部树：
    /// 收尾 flush 发布早先失败 turn 保留的帧同样置位，等值提交与快照不可见
    /// 的状态不置位。拖放没有单一目标树，显露标志合并所有受影响的树。
    pub fn drop_files(
        &mut self,
        window: WindowCtx,
        paths: Vec<PathBuf>,
    ) -> Result<TurnReport, DropError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(DropError::WrongRuntime);
        }
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(DropError::Stale);
            }
            if paths.is_empty() {
                return Err(DropError::Empty);
            }
            if !with_state(|state| state.window_is_visible(window.key)) {
                return Err(DropError::Hidden);
            }
            if with_state(|state| {
                state.close_epochs.contains_key(window.key)
                    || state.pending_parent_for_confirmation(window.key).is_some()
            }) {
                return Err(DropError::Suspended);
            }
            let Some(handler) = with_state(|state| state.drop_handlers.get(window.key).cloned())
            else {
                return Err(DropError::NoHandler);
            };
            with_state(State::begin_turn);
            let _turn = TurnScopeGuard::adopt(Rc::clone(&state));
            let _phase = self.enter_event_phase();
            // 拖放没有单一目标树：收尾与排队 Intent 可能发布任一树的保留
            // 帧并结算焦点，changed 与 reveal 都按 turn 开始时的已提交影子
            // 比较全部树。
            let frames = CommittedFrameBaseline::capture();
            let writes_before = with_state(State::write_witness);
            let revision_before = with_state(|state| state.next_tree_revision);
            let outcome = if self.charge_handler() {
                Ok(HandlerOutcome::Ok)
            } else {
                let mut handler = handler.borrow_mut();
                catch_panic(|| handler(DropEvent::new(window, paths)))
            };
            // 回到 Idle 再收尾：本 turn 排队的 Intent 在收尾里按 FIFO
            // 执行，turn 内重入会被拒绝。guard 在出口恢复进入前的阶段。
            with_state(|state| state.phase = Phase::Idle);
            let mut report = TurnReport::default();
            record_handler_outcome(outcome, &mut report);
            self.finish_turn_committed(&mut report);
            let turn_committed = with_state(|state| state.next_tree_revision) != revision_before;
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since_all();
            if diff.moved || (turn_committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 打开一个 headless 窗口 activation；factory 每次打开都会重新执行。
    ///
    /// 这是 stage-one 的单窗口兼容入口，声明窗口目录后不再可用；
    /// 多窗口使用 [`Runtime::declare_windows`] 与 [`Runtime::show`]。
    /// factory 失败仍消耗 activation，下一次打开使用新一代。
    pub fn open_window(
        &mut self,
        key: &'static str,
        factory: impl Fn(WindowCtx) -> MountResult<MountPlan> + 'static,
    ) -> Result<WindowCtx, WindowError> {
        {
            let state = self.state.borrow();
            if state.session.quitting {
                return Err(WindowError::State("the application session has ended"));
            }
            if state.catalog_declared {
                return Err(WindowError::State(
                    "open_window cannot be used after a catalog is declared",
                ));
            }
            if !state.trees.is_empty() {
                return Err(WindowError::Unsupported(
                    "a second headless window while one is mounted",
                ));
            }
        }
        self.with_diagnostic_window(key, |runtime| runtime.open_window_at(key, factory))
    }

    pub(super) fn open_window_at(
        &mut self,
        key: &'static str,
        factory: impl Fn(WindowCtx) -> MountResult<MountPlan> + 'static,
    ) -> Result<WindowCtx, WindowError> {
        let state = self.state.clone();
        context::install(&state, || {
            // 失败的窗口挂载回滚本次挂载记录的补丁，不把已释放节点的
            // 记录留给后续消费者。
            let patch_mark = with_state(|state| state.binding_patches.mark());
            // 失败的打开只撤销本次操作追加的暂存错误。
            let pending_mark = with_state(|state| state.turn.pending_errors.len());
            with_state(|state| {
                state.fault = None;
                state.write_error = None;
                state.creation_error = None;
            });
            let (activation_id, owner) = with_state(|state| state.begin_window(key));
            let activation = activation_id.generation();
            let window = WindowCtx::new(state.borrow().id, key, activation, owner, activation_id);
            let plan = with_owner(owner, || {
                let _phase = PhaseGuard::enter(Phase::Setup);
                catch_panic(|| factory(window))
            });
            let plan = match plan {
                Ok(Ok(plan)) => plan,
                Ok(Err(error)) => {
                    with_state(|state| state.binding_patches.rollback(patch_mark));
                    self.abort_open(key, activation, owner, None, pending_mark);
                    return Err(WindowError::Mount(error));
                }
                Err(panic) => {
                    with_state(|state| state.binding_patches.rollback(patch_mark));
                    self.abort_open(key, activation, owner, None, pending_mark);
                    return Err(WindowError::Mount(MountError::Panic(panic)));
                }
            };
            if let Some(id) = with_state(|state| state.missing_command_handler(key)) {
                with_state(|state| state.binding_patches.rollback(patch_mark));
                self.abort_open(key, activation, owner, None, pending_mark);
                return Err(WindowError::Command(CommandError::MissingHandler(id)));
            }
            let tree = match with_tree_context(TreeSlot::Window(key), || {
                self.mount_plan(plan, owner, None)
            }) {
                Ok(tree) => tree,
                Err(error) => {
                    with_state(|state| state.binding_patches.rollback(patch_mark));
                    self.abort_open(key, activation, owner, None, pending_mark);
                    return Err(WindowError::Mount(error));
                }
            };
            if let Some(fault) = with_state(|state| state.fault.take()) {
                with_state(|state| state.binding_patches.rollback(patch_mark));
                self.abort_open(key, activation, owner, Some(tree), pending_mark);
                return Err(WindowError::Mount(MountError::Context {
                    operation: fault.operation,
                    phase: fault.phase,
                }));
            }
            with_state(|state| {
                state.put_tree(
                    TreeSlot::Window(key),
                    MountedTree {
                        nodes: tree,
                        owner,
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
                state.mark_tree_changed(TreeSlot::Window(key));
                state.phase = Phase::Idle;
            });
            if let Err(error) = self.refresh_internal() {
                let nodes = with_state(|state| {
                    state
                        .trees
                        .remove(&TreeSlot::Window(key))
                        .map(|tree| tree.nodes)
                });
                self.abort_open(key, activation, owner, nodes, pending_mark);
                return Err(WindowError::Mount(error));
            }
            with_state(|state| state.focused_window = Some(key));
            Ok(window)
        })
    }

    /// 关闭 activation：释放窗口 UI、取消窗口所有权交付；应用级模型保留。
    ///
    /// 参数是待决关闭的确认窗口时按 Deny 结算；参数是有待决 epoch 的父窗口时，
    /// 确认窗口与父窗口作为一组释放，不留悬挂提示。释放 owner 的 cleanup
    /// panic 等诊断归到实际被释放的那个窗口。
    ///
    /// 这条入口绕过目录关闭策略，不调用 close handler。owner cleanup 中隐式
    /// 创建被拒绝时返回 [`WindowError::Creation`]——此时窗口**已经关闭**，
    /// 错误只描述 cleanup 契约违反；cleanup 里并发的 Context/Write 错误以
    /// [`WindowError::Mount`] 返回。三类错误同时出现时按 Creation →
    /// Context → Write 的优先级返回，其余已消费。调用方必须把窗口视为
    /// 已释放，不能重试。
    pub fn close_window(&mut self, window: WindowCtx) -> Result<(), WindowError> {
        self.with_diagnostic_window(window.key(), |runtime| runtime.close_window_inner(window))
    }

    pub(super) fn close_window_inner(&mut self, window: WindowCtx) -> Result<(), WindowError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(WindowError::WrongRuntime);
        }
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(WindowError::Stale);
            }
            if let Some(parent) =
                with_state(|state| state.pending_parent_for_confirmation(window.key))
            {
                return self.deny_close(parent).map_err(|failure| failure.error);
            }
            if with_state(|state| state.close_epochs.contains_key(window.key)) {
                return self
                    .release_close_group(window.key)
                    .map_err(|failure| failure.error);
            }
            self.close_window_now(window)
        })
    }

    /// 走目录声明的关闭策略；程序化关闭的来源是 [`CloseSource::Programmatic`]。
    pub fn request_close(&mut self, window: WindowCtx) -> Result<(), WindowError> {
        self.request_close_from(window, CloseSource::Programmatic)
    }

    /// 走目录声明的关闭策略：Immediate 直接释放；Confirm 建立或复用 epoch。
    ///
    /// 隐藏的 Confirm 窗口先恢复可见，再走关闭协议，避免不可见的确认提示；
    /// 确认窗口在待决 epoch 中的关闭请求等价于 Deny。关闭 turn 产生的诊断
    /// 按故障位置归属：请求窗口自己的失败归到请求窗口，Deny/Allow 释放的
    /// 确认窗口 cleanup 失败归到确认窗口；挂载确认窗口的诊断归到确认窗口。
    ///
    /// close handler 中隐式创建被拒绝时返回 [`WindowError::Creation`]：epoch
    /// 被撤销，窗口**保持打开**且可继续交互，错误只描述处理器契约违反。
    /// 这与 [`Runtime::close_window`] 的 cleanup 拒绝相反——后者发生在窗口
    /// 已经关闭之后。处理器同时记录 Context/Write 错误时，本入口只返回一个
    /// typed 错误，优先级 Creation → Context → Write；其余错误已消费，不会
    /// 留给之后无关的刷新。处理器自身的创建拒绝走顶层
    /// [`WindowError::Creation`]；[`WindowError::Mount`] 仍可能因确认窗口
    /// 的 show/首帧刷新失败而携带内层 `MountError::Creation`（Pending 分支）。
    ///
    /// close handler panic 被 contain 为
    /// [`CloseError::HandlerPanicked`]：epoch 撤销、窗口保持打开，panic 前
    /// 已提交的写入仍在这个关闭 turn 内 flush。该错误携带的 [`TurnReport`]
    /// 首项是同一个 `HandlerPanicked`，其后按固定顺序是：处理器创建拒绝、
    /// 处理器 Context/Write、处理器预算、首个 flush 失败、收尾残留
    /// Context/Write、收尾暂存的焦点/blur 处理器结果与创建拒绝、结构写入
    /// 标记、绑定 fault、cleanup panic、多树其余失败与收尾预算。关闭入口
    /// 运行在既有 turn 内（内部路径）时，处理器创建拒绝与处理器预算留给
    /// 外层 turn，Context/Write 经收尾通道进入本报告。非 panic 的关闭结果
    /// 仍只走 `WindowError` 通道。
    ///
    /// 可由诊断承载的失败（`Creation`、`Mount`、`Close`）同时记录为
    /// [`RuntimeDiagnostic::WindowRequestFailed`]；`Pending` 关闭没有显示
    /// 确认窗口时改用 [`RuntimeDiagnostic::CloseConfirmationNotShown`]。
    /// Deny 的焦点恢复失败与确认窗口 cleanup 失败可以同时发生：确认窗口的
    /// 错误保持返回并记录的优先级，焦点失败在发生处记录为父窗口的诊断，
    /// 两条失败各自恰好记录一次。原生宿主据此继续消息循环，headless
    /// 调用方仍从返回值读取 typed 错误。
    pub fn request_close_from(
        &mut self,
        window: WindowCtx,
        source: CloseSource,
    ) -> Result<(), WindowError> {
        let result = self.with_diagnostic_window(window.key(), |runtime| {
            runtime.request_close_from_inner(window, source)
        });
        match result {
            Ok(()) => Ok(()),
            Err(failure) => {
                self.record_request_failure(Some(failure.window), &failure.error);
                Err(failure.error)
            }
        }
    }

    pub(super) fn request_close_from_inner(
        &mut self,
        window: WindowCtx,
        source: CloseSource,
    ) -> Result<(), CloseFailure> {
        let state = self.state.clone();
        let at_source = |error| CloseFailure::at(window.key(), error);
        if window.runtime != state.borrow().id {
            return Err(at_source(WindowError::WrongRuntime));
        }
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(at_source(WindowError::Stale));
            }
            if let Some(parent) =
                with_state(|state| state.pending_parent_for_confirmation(window.key))
            {
                return self.deny_close(parent);
            }
            let Some(policy) = with_state(|state| {
                state
                    .catalog
                    .get(window.key)
                    .map(|entry| entry.spec.policy())
            }) else {
                return Err(at_source(WindowError::UnknownWindow(window.key)));
            };
            if policy == ClosePolicy::Confirm {
                if !with_state(|state| state.window_is_visible(window.key)) {
                    self.show(window.key).map_err(at_source)?;
                }
                if let Some(confirmation) = with_state(|state| {
                    state
                        .close_epochs
                        .get(window.key)
                        .map(|epoch| epoch.confirmation)
                }) {
                    // 确认窗口的 factory/首帧失败仍归到发起关闭的窗口：
                    // 它描述的是这次关闭请求，而不是确认窗口自己的 cleanup。
                    self.show(confirmation).map_err(at_source)?;
                    return Ok(());
                }
                return self.begin_confirm_close(window, source);
            }
            self.close_window_now(window).map_err(at_source)
        })
    }

    /// 确认窗口的工厂读取父窗口当前关闭请求。
    pub fn confirmation_request(
        &self,
        window: WindowCtx,
    ) -> Result<Option<CloseRequest>, WindowError> {
        let state = self.state.borrow();
        if window.runtime != state.id {
            return Err(WindowError::WrongRuntime);
        }
        state.close_request_for(window)
    }

    /// 窗口当前是否接收输入；待决关闭的父窗口在 Deny/Allow 前保持挂起。
    pub fn window_accepts_input(&self, window: WindowCtx) -> bool {
        let state = self.state.borrow();
        window.runtime == state.id
            && state.window_is_live(window.key, window.activation, window.owner)
            && state.window_accepts_input(window.key)
    }

    /// 注册应用级命令处理器；必须在运行时打开窗口或挂载根树之前调用。
    ///
    /// 应用级处理器不依赖 activation，窗口全部关闭后仍可派发。托盘与共享
    /// 动作使用 [`Runtime::dispatch_app_command`]；窗口目标派发只在窗口没有
    /// 注册同一 id 时回退到这里。返回 `()`、`Result<(), E>` 或
    /// [`HandlerOutcome`]；`Err` 与 panic 进入派发返回的 `TurnReport::errors`。
    /// 重复 id 与启动后注册都返回 typed error，不覆盖已有处理器。
    pub fn on_app_command<R>(
        &mut self,
        id: &'static str,
        mut handler: impl FnMut(&mut CommandEvent) -> R + 'static,
    ) -> Result<(), CommandError>
    where
        R: crate::view::IntoHandlerOutcome,
    {
        let mut state = self.state.borrow_mut();
        if state.runtime_started() {
            return Err(CommandError::RegistrationClosed);
        }
        if state.app_command_handlers.contains_key(id) {
            return Err(CommandError::AlreadyRegistered(id));
        }
        state.app_command_handlers.insert(
            id,
            Rc::new(std::cell::RefCell::new(Box::new(
                move |event: &mut CommandEvent| handler(event).into_handler_outcome(),
            ))),
        );
        Ok(())
    }

    /// 声明应用托盘；每个 Runtime 一次，必须在运行时启动前调用。
    ///
    /// 菜单命令由应用级处理器承接；宿主启动时用
    /// [`Runtime::missing_tray_handler`] 校验每个命令都有处理器。tooltip、
    /// 重复命令 id、快捷键与菜单上限在这里校验，失败不保留声明。
    pub fn declare_tray(&mut self, tray: TraySpec) -> Result<(), TrayError> {
        let mut state = self.state.borrow_mut();
        if state.tray.is_some() {
            return Err(TrayError::AlreadyDeclared);
        }
        if state.runtime_started() {
            return Err(TrayError::RegistrationClosed);
        }
        tray.validate()?;
        state.tray = Some(tray);
        Ok(())
    }

    /// 应用托盘声明；没有声明时为 `None`。宿主在启动时读取。
    pub fn tray(&self) -> Option<TraySpec> {
        self.state.borrow().tray.clone()
    }

    /// 托盘菜单声明但还没有应用级处理器的第一个命令 id。
    ///
    /// 宿主在创建图标前调用；没有托盘声明或全部命令都有处理器时返回
    /// `None`。
    pub fn missing_tray_handler(&self) -> Option<&'static str> {
        let state = self.state.borrow();
        state
            .tray
            .as_ref()?
            .first_missing_handler(|id| state.app_command_handler(id).is_some())
    }

    /// 声明最后一个窗口关闭后的会话策略；每个 Runtime 一次。
    ///
    /// 必须在首个窗口打开或根树挂载之前调用。未声明时使用
    /// [`SessionPolicy::QuitOnLastClose`]；`StayResident` 的原生宿主要求同时
    /// 声明托盘，否则 `zenui-windows` 的 `Host::open` 拒绝启动。
    pub fn declare_session(&mut self, policy: SessionPolicy) -> Result<(), SessionError> {
        let mut state = self.state.borrow_mut();
        if state.session.declared {
            return Err(SessionError::AlreadyDeclared);
        }
        if state.runtime_started() {
            return Err(SessionError::RegistrationClosed);
        }
        state.session.policy = policy;
        state.session.declared = true;
        Ok(())
    }

    /// 当前应用会话策略；未声明时为 [`SessionPolicy::QuitOnLastClose`]。
    pub fn session_policy(&self) -> SessionPolicy {
        self.state.borrow().session.policy
    }

    /// 应用会话的 Copy handle；可在命令处理器中捕获并排队 show/quit。
    pub fn session(&self) -> SessionCtx {
        SessionCtx::new(self.state.borrow().id)
    }

    /// 应用会话是否仍在运行；显式退出后为 `false`。
    ///
    /// 关闭最后一个窗口是否结束宿主会话由 [`Runtime::session_policy`] 决定；
    /// Runtime 本身仍可由嵌入方重新打开窗口，除非已经显式退出。
    pub fn session_alive(&self) -> bool {
        !self.state.borrow().session.quitting
    }

    /// 通过窗口的静态菜单派发一个命令。
    ///
    /// 菜单栏、快捷键、上下文菜单与辅助技术共用这条路径。处理器在
    /// `Phase::Event` 中恰好运行一次，可以写 Store/Signals 并排队窗口请求；
    /// 窗口已关闭、隐藏、等待关闭确认或属于另一个 Runtime 时返回 typed
    /// error。处理器返回的 `Err` 与 panic 不成为入口错误：它们和 flush 失败
    /// 一起进入返回的 [`TurnReport::errors`]，已提交写入保留。
    ///
    /// 窗口没有为 `id` 注册处理器时回退到应用级处理器，事件暴露目标窗口。
    /// `CommandSource::Tray` 从不运行窗口处理器，只查找应用级处理器。
    ///
    /// `changed` 与 `reveal` 按 turn 开始时的已提交影子与收尾之后比较全部树：
    /// 收尾或排队 Intent 发布早先失败 turn 保留的帧同样置位，等值提交与快照
    /// 不可见的状态不置位。命令没有单一目标树，显露标志合并所有受影响的树。
    pub fn dispatch_command(
        &mut self,
        window: WindowCtx,
        id: &'static str,
        source: CommandSource,
    ) -> Result<TurnReport, CommandError> {
        self.dispatch_command_on(window, id, source, None)
    }

    /// 与 [`Runtime::dispatch_command`] 相同，并携带可选的上下文目标节点。
    ///
    /// `target` 必须是这个窗口里仍然存活的 Node ID；菜单栏与快捷键通常不传
    /// 目标，上下文菜单与辅助动作用它表达被操作的元素。
    pub fn dispatch_command_on(
        &mut self,
        window: WindowCtx,
        id: &'static str,
        source: CommandSource,
        target: Option<NodeId>,
    ) -> Result<TurnReport, CommandError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(CommandError::WrongRuntime);
        }
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(CommandError::Stale);
            }
            let window_handler = with_state(|state| state.command_handler(window.key, id));
            let app_handler = with_state(|state| state.app_command_handler(id));
            // 托盘动作不归任何 activation 所有；窗口来源先用自己的 activation
            // 处理器，只有它没有注册同一 id 时才回退到应用级表。
            let (handler, from_app) = if source == CommandSource::Tray {
                (app_handler.ok_or(CommandError::MissingHandler(id))?, true)
            } else if let Some(handler) = window_handler {
                (handler, false)
            } else if let Some(handler) = app_handler {
                (handler, true)
            } else if with_state(|state| state.menu_declares(window.key, id)) {
                return Err(CommandError::MissingHandler(id));
            } else {
                return Err(CommandError::UnknownCommand(id));
            };
            if source != CommandSource::Tray {
                if !with_state(|state| state.window_is_visible(window.key)) {
                    return Err(CommandError::Hidden);
                }
                if with_state(|state| state.close_epochs.contains_key(window.key)) {
                    return Err(CommandError::Suspended);
                }
            }
            if let Some(target) = target {
                let valid = with_state(|state| {
                    state.node_status(target) == NodeStatus::Live
                        && state
                            .element_slot(target)
                            .and_then(|element| state.tree_for_element(element))
                            == Some(TreeSlot::Window(window.key))
                });
                if !valid {
                    return Err(CommandError::InvalidTarget(target));
                }
            }

            let event = if from_app {
                CommandEvent::new(source, target).with_window(window)
            } else {
                CommandEvent::new(source, target)
            };
            self.run_command_handler(handler, event)
        })
    }

    /// 派发应用级命令；没有窗口时也能运行。
    ///
    /// 只查找应用级处理器，从不回退到窗口处理器。`target` 必须是存活的
    /// activation：另一个 Runtime 返回 [`CommandError::WrongRuntime`]，关闭或
    /// 被新一代替换的 activation 返回 [`CommandError::Stale`]，不运行处理器。
    /// 隐藏与等待关闭确认的窗口仍是合法目标，托盘可借此恢复或关闭窗口。
    ///
    /// 目标窗口通过 [`CommandEvent::window`] 暴露；处理器可以排队
    /// show/hide/close 请求，由 [`Runtime::apply_window_requests`] 结算。
    ///
    /// `changed` 与 `reveal` 与 [`Runtime::dispatch_command`] 相同，按已提交
    /// 影子比较全部树；没有挂载界面时的写入不产生帧，报告保持未改变。
    pub fn dispatch_app_command(
        &mut self,
        id: &'static str,
        source: CommandSource,
        target: Option<WindowCtx>,
    ) -> Result<TurnReport, CommandError> {
        let state = self.state.clone();
        if target.is_some_and(|target| target.runtime != state.borrow().id) {
            return Err(CommandError::WrongRuntime);
        }
        context::install(&state, || {
            if let Some(target) = target
                && !with_state(|state| {
                    state.window_is_live(target.key, target.activation, target.owner)
                })
            {
                return Err(CommandError::Stale);
            }
            let handler = with_state(|state| state.app_command_handler(id))
                .ok_or(CommandError::MissingHandler(id))?;
            self.run_command_handler(handler, CommandEvent::for_app(source, target))
        })
    }

    /// 在 Event 阶段运行一个处理器并提交结果；`Err` 与 panic 进入 turn 报告。
    pub(super) fn run_command_handler(
        &mut self,
        handler: CommandHandler,
        mut event: CommandEvent,
    ) -> Result<TurnReport, CommandError> {
        with_state(State::begin_turn);
        let _turn = TurnScopeGuard::adopt(Rc::clone(&self.state));
        let mut close_source = CloseSourceGuard::enter(CloseSource::Command);
        let _phase = self.enter_event_phase();
        // 窗口命令没有单一目标树：收尾与排队 Intent 可能发布任一树的保留
        // 帧并结算焦点，changed 与 reveal 都按 turn 开始时的已提交影子比较
        // 全部树。
        let frames = CommittedFrameBaseline::capture();
        let writes_before = with_state(State::write_witness);
        let revision_before = with_state(|state| state.next_tree_revision);
        let outcome = if self.charge_handler() {
            Ok(HandlerOutcome::Ok)
        } else {
            let mut handler = handler.borrow_mut();
            catch_panic(|| handler(&mut event))
        };
        // 收尾 drain 的排队 Intent 是独立 turn：关闭来源与阶段一样先恢复，
        // 不能把命令 handler 的来源继承给嵌套关闭请求。guard 在出口兜住
        // unwind；显式恢复后它不再覆盖收尾期间的设置。
        close_source.restore();
        // 回到 Idle 再收尾：本 turn 排队的 Intent 在收尾里按 FIFO 执行，
        // turn 内重入会被拒绝。
        with_state(|state| state.phase = Phase::Idle);
        let mut report = TurnReport::default();
        record_handler_outcome(outcome, &mut report);
        if self.tree_keys().is_empty() {
            if let Err(error) = self.finish_command_without_ui() {
                report.push_error(turn_error_from_mount(error));
            }
            self.drain_turn_state(&mut report);
            // 没有树时处理器同样可能排队 Intent（例如测试或宿主注入）；
            // 公开命令入口结束前按 FIFO 执行，目标失效按正常竞态忽略。
            self.drain_queued_intents(&mut report);
        } else {
            self.finish_turn_committed(&mut report);
        }
        let turn_committed = with_state(|state| state.next_tree_revision) != revision_before;
        let handler_wrote = with_state(State::write_witness) != writes_before;
        let diff = frames.diff_since_all();
        if diff.moved || (turn_committed && handler_wrote) {
            report.mark_changed();
        }
        report.merge_reveal(diff.reveal);
        Ok(report)
    }

    /// 结算 UI 处理器排队的窗口请求与关闭回复，返回已应用的数量。
    ///
    /// 原生宿主在每条输入消息与每次任务交付后自动调用；headless 驱动在
    /// 派发事件后调用。来源窗口在结算前关闭时请求被静默丢弃；其余错误
    /// 继续应用后续动作，再返回第一个错误。可由诊断承载的契约失败同时写入
    /// [`RuntimeDiagnostic::WindowRequestFailed`]（确认窗口缺失时为
    /// [`RuntimeDiagnostic::CloseConfirmationNotShown`]）；关闭回复按实际
    /// 发生故障的窗口归属，组内确认窗口的 cleanup 失败记到确认窗口，
    /// Deny 回复的焦点恢复失败记到父窗口（两条同时失败时各自记录一次）。
    /// 宿主据此继续消息循环而不是结束会话。关闭处理器可能在结算中要求
    /// 显示确认窗口，因此 Confirm 的 request_close 内部也会结算这些 show
    /// 请求。
    pub fn apply_window_requests(&mut self) -> Result<usize, WindowError> {
        let replies = std::mem::take(&mut self.state.borrow_mut().close_replies);
        let mut applied = 0;
        let mut first_error = None;
        for reply in replies {
            match self.apply_close_reply(reply) {
                Ok(()) => applied += 1,
                Err(failure) => {
                    if matches!(failure.error, WindowError::Stale) {
                        continue;
                    }
                    self.record_request_failure(Some(failure.window), &failure.error);
                    first_error.get_or_insert(failure.error);
                }
            }
        }
        let settled = self.settle_show_requests(true);
        applied += settled.applied;
        if let Some(error) = settled.first_error {
            first_error.get_or_insert(error);
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(applied),
        }
    }

    /// 结算 UI 处理器排队的会话动作，返回已应用的数量。
    ///
    /// 原生宿主在窗口请求之后调用；headless 驱动在同一 turn 的
    /// [`Runtime::apply_window_requests`] 之后调用。`Show` 按目录键重新打开
    /// 已关闭窗口；`Quit` 关闭全部 activation 并拒绝之后的窗口打开，排在同
    /// 一批次 `Quit` 之后的动作随之丢弃。显式退出不运行逐窗口的关闭确认。
    ///
    /// `Quit` 之前的动作按排队顺序应用；单个动作失败时继续应用后续动作，
    /// 再返回第一个错误。窗口契约失败同时记录为诊断，宿主继续消息循环；
    /// `Quit` 仍按其显式语义结束会话。
    pub fn apply_session_requests(&mut self) -> Result<usize, SessionError> {
        let requests = std::mem::take(&mut self.state.borrow_mut().session.requests);
        let mut applied = 0;
        let mut first_error = None;
        for action in requests {
            if !self.session_alive() {
                // quit 已在应用过程中结束会话；同一批次的后续动作不再有目标。
                break;
            }
            match action {
                SessionAction::Show(key) => {
                    if let Err(error) = self.show(key) {
                        self.record_request_failure(Some(key), &error);
                        first_error.get_or_insert(SessionError::Window(error));
                    } else {
                        applied += 1;
                    }
                }
                SessionAction::Quit => {
                    match self.quit() {
                        Ok(()) => applied += 1,
                        Err(error) => {
                            if let SessionError::Window(error) = &error {
                                self.record_request_failure(None, error);
                            }
                            first_error.get_or_insert(error);
                        }
                    }
                    break;
                }
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(applied),
        }
    }

    /// 显式结束应用会话：关闭全部窗口并拒绝之后的窗口打开。
    ///
    /// 这是不可撤销的会话动作；应用需要确认时应在调用前完成。待决关闭 epoch
    /// 与关闭确认窗口随所属窗口一起释放，不调用新的关闭处理器。窗口请求与
    /// 尚未结算的会话动作被丢弃，模型与外观保留在 Runtime 中。
    ///
    /// 窗口释放后应用 owner（slot 0）也随会话释放：`Runtime::setup`、根
    /// factory 与 `app_owner()` 上登记的 cleanup 在这里恰好运行一次，随后
    /// 释放应用级 Signal/Memo。窗口关闭不会释放应用 owner；只有 quit 会。
    pub fn quit(&mut self) -> Result<(), SessionError> {
        let state = self.state.clone();
        context::install(&state, || {
            if with_state(|state| state.session.quitting) {
                return Ok(());
            }
            with_state(|state| state.session.quitting = true);
            {
                let mut state = self.state.borrow_mut();
                state.window_requests.clear();
                state.session.requests.clear();
            }
            // 目录窗口与 stage-one 的 open_window 都登记在同一个激活表里；
            // quit 不能只关闭目录条目，否则未声明的 activation 会在退出后保留。
            let contexts: Vec<WindowCtx> = {
                let state = self.state.borrow();
                state
                    .windows
                    .keys()
                    .filter_map(|key| state.window_ctx(key))
                    .collect()
            };
            let mut first_error = None;
            for window in contexts {
                match self.close_window(window) {
                    Ok(()) | Err(WindowError::Stale) => {}
                    Err(error) => {
                        first_error.get_or_insert(SessionError::Window(error));
                    }
                }
            }
            // 无窗口根挂载没有逐窗口 close 路径；会话结束时它同样随应用
            // owner 释放。先释放节点，再释放 owner，保持与窗口关闭相同的
            // 子 owner 先于父 owner 的顺序。
            let root = with_state(|state| state.trees.remove(&TreeSlot::Root));
            if let Some(MountedTree { mut nodes, .. }) = root {
                self.release_nodes(&mut nodes);
                with_state(|state| state.drop_tree_binding_table(TreeSlot::Root));
            }
            // 应用 owner 随会话结束释放：`Runtime::setup`、根 factory 与
            // `app_owner()` 上登记的 cleanup 在这里恰好运行一次（quit
            // 幂等），并在 Signal/Memo 释放之前读取它们。
            with_state(|state| state.dispose_owner(0));
            // 应用 owner cleanup 的契约违反走会话通道；窗口错误优先。
            // cleanup 回调自身的 panic 已被释放批次收敛为诊断。
            let (creation, fault, write_error) = with_state(|state| {
                (
                    state.creation_error.take(),
                    state.fault.take(),
                    state.write_error.take(),
                )
            });
            let cleanup_error = creation
                .map(WindowError::Creation)
                .or_else(|| fault.map(|fault| WindowError::Mount(State::context_error(fault))))
                .or_else(|| write_error.map(|error| WindowError::Mount(MountError::Write(error))));
            if let Some(error) = cleanup_error {
                first_error.get_or_insert(SessionError::Window(error));
            }
            match first_error {
                Some(error) => Err(error),
                None => Ok(()),
            }
        })
    }

    pub(super) fn apply_close_reply(
        &mut self,
        reply: CloseReplyRequest,
    ) -> Result<(), CloseFailure> {
        let parent = reply.request.parent.key();
        let valid = {
            let state = self.state.borrow();
            state
                .close_epochs
                .get(reply.request.parent.key)
                .is_some_and(|epoch| {
                    epoch.id == reply.request.epoch
                        && epoch.parent == reply.request.parent
                        && epoch.reply == Some(reply.reply)
                })
        };
        if !valid {
            return Err(CloseFailure::at(parent, WindowError::Stale));
        }
        match reply.reply {
            CloseReply::Allow => self.release_close_group(parent),
            CloseReply::Deny => self.deny_close(reply.request.parent),
        }
    }

    /// 结算排队窗口请求；`record_failures` 为假时，非 `Close` 失败由调用方的
    /// 关闭入口统一记录。
    ///
    /// `Close` 动作的失败一律不在这里记录：`request_close_from` 已经把它记到
    /// 实际关闭失败的窗口（可能是关闭处理器里嵌套的另一扇窗口）。判断依据
    /// 是动作而不是错误变体——确认窗口的挂载失败是 `Mount`，但仍是那次关闭
    /// 请求的失败。
    pub(super) fn settle_show_requests(&mut self, record_failures: bool) -> SettledWindowRequests {
        let requests = std::mem::take(&mut self.state.borrow_mut().window_requests);
        let mut applied = 0;
        let mut first_error = None;
        let mut first_non_close_error = None;
        for request in requests {
            let action = request.action;
            let window = match action {
                WindowAction::Show(key) => key,
                WindowAction::Hide | WindowAction::Close => request.from.key(),
            };
            match self.apply_window_request(request) {
                Ok(()) => applied += 1,
                Err(WindowError::Stale) => {}
                Err(error) => {
                    // 关闭协议的失败由 `request_close_from` 的入口统一记录；
                    // 在这里再记一次会让同一次失败出现两条诊断。
                    if !matches!(action, WindowAction::Close) {
                        first_non_close_error.get_or_insert_with(|| error.clone());
                        if record_failures {
                            self.record_request_failure(Some(window), &error);
                        }
                    }
                    first_error.get_or_insert(error);
                }
            }
        }
        SettledWindowRequests {
            applied,
            first_error,
            first_non_close_error,
        }
    }

    pub(super) fn apply_window_request(
        &mut self,
        request: WindowRequest,
    ) -> Result<(), WindowError> {
        let source_live = self.state.borrow().window_live_in_tree(request.from);
        if !source_live {
            return Err(WindowError::Stale);
        }
        match request.action {
            WindowAction::Show(key) => self.show(key).map(|_| ()),
            WindowAction::Hide => self.hide(request.from),
            WindowAction::Close => self.request_close_from(
                request.from,
                request.close_source.unwrap_or(CloseSource::Programmatic),
            ),
        }
    }

    /// 创建 pending epoch、挂起父窗口输入并调用注册的 close handler。
    ///
    /// handler 通过 `request_show` 显示目录声明的确认窗口；这里立即结算这些
    /// show 请求并验证确认窗口可见，失败时绝不回退为 Allow。
    pub(super) fn begin_confirm_close(
        &mut self,
        window: WindowCtx,
        source: CloseSource,
    ) -> Result<(), CloseFailure> {
        let state = self.state.clone();
        let at_window = |error| CloseFailure::at(window.key(), error);
        context::install(&state, || {
            // 关闭入口只报告本次调用产生的错误。其它操作（例如失败的结构
            // 刷新）留下的 fault/write/creation 旁路必须先清掉，否则一次
            // 干净的关闭会被陈旧拒绝误判为失败，确认窗口永远不出现。
            with_state(|state| {
                state.fault = None;
                state.write_error = None;
                state.creation_error = None;
            });
            let handler = self
                .state
                .borrow()
                .close_handlers
                .get(window.key)
                .cloned()
                .ok_or_else(|| at_window(WindowError::Close(CloseError::MissingHandler)))?;
            let confirmation = self
                .state
                .borrow()
                .confirmation_window(window.key)
                .ok_or_else(|| {
                    at_window(WindowError::Close(CloseError::ConfirmationNotDeclared))
                })?;
            let stale = self.state.borrow().window_ctx(confirmation);
            if let Some(stale) = stale {
                // 陈旧确认窗口的 cleanup 故障属于那扇窗口；其余关闭协议
                // 失败描述的是这次关闭请求，归到发起关闭的窗口。
                self.close_window(stale)
                    .map_err(|error| CloseFailure::at(confirmation, error))?;
            }

            let request = {
                let mut state = self.state.borrow_mut();
                let epoch = state.next_close_epoch;
                state.next_close_epoch += 1;
                let focus = state
                    .focused_in(TreeSlot::Window(window.key))
                    .map(|element| state.elements[element].id);
                state.close_epochs.insert(
                    window.key,
                    CloseEpoch {
                        id: epoch,
                        parent: window,
                        confirmation,
                        focus,
                        reply: None,
                    },
                );
                CloseRequest::new(state.id, window, epoch)
            };
            let queued_before = self.state.borrow().window_requests.len();
            let outcome = self.invoke_close_handler(
                window,
                &handler,
                CloseEvent::new(request, source),
                queued_before,
            );
            // 关闭处理器里的隐式创建被拒绝：窗口保持打开，错误由关闭调用方读取。
            // 同时取走并发的 Context/Write 错误：关闭入口只有单一 typed 错误
            // 通道，不能把其余错误留给之后无关的刷新。无论处理器正常返回还是
            // panic，都先取走三类旁路：panic 分支同样不能把它们留在 State。
            let (creation, fault, write_error) = with_state(|state| {
                (
                    state.creation_error.take(),
                    state.fault.take(),
                    state.write_error.take(),
                )
            });
            let outcome = match outcome {
                Ok(outcome) => outcome,
                Err(error) => {
                    // 关闭 turn 已把处理器的创建拒绝与 Context/Write 旁路
                    // 并入 `HandlerPanicked.report`（panic 分支连收尾残留也
                    // 会折叠），这里在现有路径上必然为空。防御性地逐条暂存
                    // 而不是丢弃：关闭入口运行在既有 turn 内（owned=false）
                    // 时记录会带外层 turn 的 epoch；关闭 turn 已结束时记录为
                    // epoch 0，由下一次普通 turn 报告。两种结果都比一次关闭
                    // 错误静默吞掉同轮 typed 失败更可诊断。
                    if let Some(creation) = creation {
                        with_state(|state| {
                            state.record_pending_mount_error(MountError::Creation(creation));
                        });
                    }
                    if let Some(fault) = fault {
                        with_state(|state| {
                            state.record_pending_mount_error(State::context_error(fault));
                        });
                    }
                    if let Some(error) = write_error {
                        with_state(|state| {
                            state.record_pending_mount_error(MountError::Write(error));
                        });
                    }
                    return Err(at_window(error));
                }
            };
            if let Some(error) = creation {
                let error = self.reject_close_handler(
                    window.key,
                    queued_before,
                    WindowError::Creation(error),
                );
                return Err(at_window(error));
            }
            if let Some(fault) = fault {
                let error = self.reject_close_handler(
                    window.key,
                    queued_before,
                    WindowError::Mount(State::context_error(fault)),
                );
                return Err(at_window(error));
            }
            if let Some(error) = write_error {
                let error = self.reject_close_handler(
                    window.key,
                    queued_before,
                    WindowError::Mount(MountError::Write(error)),
                );
                return Err(at_window(error));
            }

            // 显式 `request.allow()/deny()` 优先于返回值；关闭 turn 内排队的
            // 确认窗口 show 随决定一起失效。
            if let Some(reply) = self.take_handler_reply(window, request, confirmation) {
                return match reply {
                    CloseReply::Allow => self.release_close_group(window.key),
                    CloseReply::Deny => self.deny_close(window),
                };
            }

            match outcome {
                CloseOutcome::Allow => {
                    self.discard_confirmation_requests(confirmation);
                    self.release_close_group(window.key)
                }
                CloseOutcome::Deny => {
                    self.discard_confirmation_requests(confirmation);
                    self.deny_close(window)
                }
                CloseOutcome::Pending => {
                    // 结算关闭 turn 内排队的请求。`Close` 动作的失败已经由
                    // 自己的 `request_close_from` 入口记录；只有非关闭动作的
                    // 失败还需要父窗口承担，并由外层入口再记录一次。
                    let settled = self.settle_show_requests(false);
                    let shown = with_state(|state| state.window_is_visible(confirmation));
                    if let Some(error) = settled.first_non_close_error {
                        self.abort_close_epoch(window.key, queued_before);
                        self.close_visible_confirmation(confirmation);
                        return Err(at_window(error));
                    }
                    if !shown {
                        // Pending 但没有可见确认窗口：fail closed，按 Deny 结算。
                        // 嵌套关闭的失败不能解释父窗口为什么失败关闭；父窗口
                        // 自己的失败是声明的确认窗口没有出现。
                        self.deny_close(window)?;
                        return Err(at_window(WindowError::Close(
                            CloseError::ConfirmationNotShown,
                        )));
                    }
                    Ok(())
                }
            }
        })
    }

    /// 处理器契约错误拒绝关闭时撤销 epoch，并 flush 已提交的写入。
    ///
    /// 关闭协议错误不改变已提交模型：处理器在拒绝前完成的 Store/Signal 写入
    /// 仍要在同一个关闭 turn 内结算，不能因为返回值是 `Err` 就留到下一次
    /// 无关刷新。flush 自身的失败不覆盖关闭协议的主错误，并且**故意不再
    /// 上报**：关闭入口只有单一 typed 错误通道，调用方已经拿到 handler 的
    /// 拒绝；被丢弃的 flush 错误不写回全局通道，也不污染下一次刷新。
    pub(super) fn reject_close_handler(
        &mut self,
        key: &'static str,
        queued_before: usize,
        error: WindowError,
    ) -> WindowError {
        self.abort_close_epoch(key, queued_before);
        let _ = self.finish_command();
        error
    }

    /// 丢弃 handler 为确认窗口排队的 show；已经显式回复时不再打开它。
    pub(super) fn discard_confirmation_requests(&mut self, confirmation: &'static str) {
        with_state(|state| {
            state.window_requests.retain(
                |queued| !matches!(queued.action, WindowAction::Show(key) if key == confirmation),
            );
        });
    }

    /// 在 Event 阶段调用 close handler；panic 时撤销 epoch 并报告失败。
    ///
    /// panic 前的已提交写入仍在这个关闭 turn 内 flush。关闭处理器没有
    /// `HandlerOutcome` 通道，panic 仍以 [`CloseError::HandlerPanicked`]
    /// 作为入口错误；该错误的 `report` 携带同一个 panic 与本次收尾的
    /// typed 错误，顺序固定为：panic → 处理器创建拒绝 → 处理器 Context →
    /// 处理器 Write → 处理器预算 → 首个 flush 失败 → 收尾残留 Context →
    /// 收尾残留 Write → 收尾暂存的焦点/blur 处理器结果与创建拒绝 →
    /// 结构写入标记 → 绑定 fault → cleanup panic → 多树其余失败 → 收尾
    /// 预算。`changed` 与普通 turn 一样按已提交帧与处理器写入证据判定。
    /// 关闭入口运行在既有 turn 内时，处理器创建拒绝与处理器预算留给外层
    /// turn，Context/Write 经收尾通道进入本报告。
    pub(super) fn invoke_close_handler(
        &mut self,
        window: WindowCtx,
        handler: &CloseHandler,
        event: CloseEvent,
        queued_before: usize,
    ) -> Result<CloseOutcome, WindowError> {
        let frames = CommittedFrameBaseline::capture();
        let writes_before = with_state(State::write_witness);
        let budget_before = with_state(|state| state.turn.budget_exceeded);
        // 关闭处理器运行在 Event 阶段；guard 在 panic 展开时也恢复进入前的
        // 阶段。这里不经过 `enter_event_phase`：那个入口还会清掉已记录的
        // fault/write 旁路，而本入口要保留处理器之前可能已经写入的通道。
        let outcome = {
            let _phase = PhaseGuard::enter(Phase::Event);
            catch_panic(|| handler(event))
        };
        match outcome {
            Ok(outcome) => Ok(outcome),
            Err(panic) => {
                self.abort_close_epoch(window.key, queued_before);
                // 处理器在 turn 作用域之外运行：`begin_turn` 会清空
                // `creation_error` 与预算标记，必须先取走处理器产生的
                // typed 旁路，否则隐式创建拒绝会被静默丢弃。fault/write
                // 先取走也能让收尾 flush 不被 `finish_command_without_ui`
                // 提前短路，保证 panic 前的写入照常提交。
                let owned = with_state(|state| !state.turn.active);
                let (creation, fault, write_error, exceeded) = if owned {
                    with_state(|state| {
                        (
                            state.creation_error.take(),
                            state.fault.take(),
                            state.write_error.take(),
                            // `begin_turn` 会清零预算标记，必须在这里取走；
                            // 只认本次处理器新设置的溢出。
                            !budget_before && std::mem::take(&mut state.turn.budget_exceeded),
                        )
                    })
                } else {
                    (None, None, None, false)
                };
                if owned {
                    with_state(State::begin_turn);
                }
                let mut report = TurnReport::default();
                report.push_error(TurnError::HandlerPanicked(panic.clone()));
                if owned {
                    if let Some(error) = creation {
                        report.push_error(TurnError::Creation(error));
                    }
                    if let Some(fault) = fault {
                        report.push_error(turn_error_from_mount(State::context_error(fault)));
                    }
                    if let Some(error) = write_error {
                        report.push_error(turn_error_from_mount(MountError::Write(error)));
                    }
                    if exceeded {
                        report.push_error(TurnError::BudgetExceeded(TurnBudget::DEFAULT));
                    }
                }
                let finish = self.finish_command_changed();
                let committed = finish.committed;
                if let Some(error) = finish.error {
                    report.push_error(turn_error_from_mount(error));
                    // 收尾的入口错误只取走 fault/write 中的一条（Context 优先），
                    // 失败的树刷新还会把次要 fault/write 写回 State。与普通焦点
                    // turn 相同，在同一报告里、且在 drain 组之前结算残留通道；
                    // 留给后续入口只会把同轮 typed 失败归到无关刷新/下一 turn。
                    self.report_residual_flush_errors(&mut report);
                }
                if owned {
                    // 只收走这个关闭 turn 的记录；公开刷新为下一次普通
                    // turn 暂存的 handler 错误不能被关闭错误认领。
                    let epoch = with_state(|state| state.turn.epoch);
                    self.drain_turn_state_for_epoch(&mut report, epoch);
                }
                let handler_wrote = with_state(State::write_witness) != writes_before;
                let diff = frames.diff_since(None);
                if diff.moved || (committed && handler_wrote) {
                    report.mark_changed();
                }
                Err(WindowError::Close(CloseError::HandlerPanicked {
                    window: window.key(),
                    panic,
                    report,
                }))
            }
        }
    }

    /// 取走处理器在调用期间排队的立即回复，并丢弃它要求显示的陈旧确认窗口。
    pub(super) fn take_handler_reply(
        &mut self,
        window: WindowCtx,
        request: CloseRequest,
        confirmation: &'static str,
    ) -> Option<CloseReply> {
        let reply = with_state(|state| {
            state
                .close_epochs
                .get(window.key)
                .and_then(|epoch| epoch.reply)
        })?;
        with_state(|state| {
            state.close_replies.retain(|queued| {
                queued.request.epoch != request.epoch || queued.request.parent != window
            });
            state.window_requests.retain(|queued| {
                !matches!(
                    queued.action,
                    WindowAction::Show(key) if key == confirmation
                )
            });
        });
        Some(reply)
    }

    pub(super) fn abort_close_epoch(&mut self, parent: &'static str, queued_before: usize) {
        with_state(|state| {
            state.close_epochs.remove(parent);
            state.window_requests.truncate(queued_before);
        });
    }

    pub(super) fn close_visible_confirmation(&mut self, confirmation: &'static str) {
        let ctx = self.state.borrow().window_ctx(confirmation);
        if let Some(ctx) = ctx {
            let _ = self.close_window_now(ctx);
        }
    }

    /// Allow：确认窗口与父窗口作为一组释放。
    ///
    /// 两个窗口依次释放，cleanup panic 分别归到实际被释放的窗口；返回的
    /// 错误携带发生故障的窗口键，供入口按故障位置记录诊断。
    pub(super) fn release_close_group(&mut self, parent: &'static str) -> Result<(), CloseFailure> {
        self.with_diagnostic_window(parent, |runtime| runtime.release_close_group_inner(parent))
    }

    pub(super) fn release_close_group_inner(
        &mut self,
        parent: &'static str,
    ) -> Result<(), CloseFailure> {
        let state = self.state.clone();
        context::install(&state, || {
            let epoch = { self.state.borrow_mut().close_epochs.remove(parent) };
            let Some(epoch) = epoch else {
                return Err(CloseFailure::at(parent, WindowError::Stale));
            };
            let mut first_error = None;
            let confirmation = self.state.borrow().window_ctx(epoch.confirmation);
            if let Some(confirmation) = confirmation
                && let Err(error) = self.close_window_now(confirmation)
                && error != WindowError::Stale
            {
                first_error = Some(CloseFailure::at(epoch.confirmation, error));
            }
            let parent_ctx = self.state.borrow().window_ctx(parent);
            let parent_error = parent_ctx
                .and_then(|parent_ctx| self.close_window_now(parent_ctx).err())
                .map(|error| CloseFailure::at(parent, error));
            // 组合释放有两条错误通道但只有一个返回值：确认窗口的错误先发生，
            // 父窗口随后释放（不能因为确认错误跳过）。父窗口错误只在确认
            // 窗口干净时返回；两条都失败时不能把先发生的确认错误丢掉。
            match first_error.or(parent_error) {
                Some(failure) => Err(failure),
                None => Ok(()),
            }
        })
    }

    /// Deny：释放确认窗口、恢复父窗口输入，并尽量恢复挂起前的焦点。
    ///
    /// 释放确认窗口的诊断仍归确认窗口；其余诊断归到父窗口。返回的错误
    /// 携带发生故障的窗口键：确认窗口 cleanup 失败记到确认窗口，焦点恢复
    /// 失败记到父窗口。
    ///
    /// 两类故障可以同时发生：确认窗口的错误保持返回优先级，焦点恢复失败
    /// 不能因此消失——它在发生处直接记录为父窗口的诊断（入口只记录返回值
    /// 的故障窗口，不会重复记录）。
    pub(super) fn deny_close(&mut self, parent: WindowCtx) -> Result<(), CloseFailure> {
        self.with_diagnostic_window(parent.key(), |runtime| runtime.deny_close_inner(parent))
    }

    pub(super) fn deny_close_inner(&mut self, parent: WindowCtx) -> Result<(), CloseFailure> {
        let state = self.state.clone();
        context::install(&state, || {
            let epoch = { self.state.borrow_mut().close_epochs.remove(parent.key) };
            let Some(epoch) = epoch else {
                return Err(CloseFailure::at(parent.key(), WindowError::Stale));
            };
            let mut first_error = None;
            let confirmation = self.state.borrow().window_ctx(epoch.confirmation);
            if let Some(confirmation) = confirmation
                && let Err(error) = self.close_window_now(confirmation)
                && error != WindowError::Stale
            {
                first_error = Some(CloseFailure::at(epoch.confirmation, error));
            }
            let still_live = self.state.borrow().window_ctx(parent.key).is_some();
            if still_live {
                with_state(|state| state.focused_window = Some(parent.key));
                if let Some(focus) = epoch.focus {
                    let target = with_state(|state| {
                        let element = state.element_slot(focus)?;
                        (state.element_is_mounted(element) && state.is_focusable(element))
                            .then_some(element)
                    });
                    if let Some(target) = target {
                        let tree = TreeSlot::Window(parent.key);
                        // 与 focus/blur/遍历入口相同的基线：恢复焦点同样会
                        // 派发 handler，刷新之前的失败不能把未发布的焦点留
                        // 在本地。
                        let baseline = self.focus_baseline(tree, Some(target));
                        if let Err(error) = self.move_focus(tree, Some(target)) {
                            // 焦点恢复失败不覆盖已发生的确认窗口关闭错误；确认
                            // 窗口错误优先返回时，焦点失败在这里直接记录为父
                            // 窗口诊断，不随被覆盖的返回值丢弃。入口只记录返回
                            // 值的故障窗口，两条失败各自恰好记录一次。
                            let failure = CloseFailure::at(
                                parent.key(),
                                WindowError::Mount(error.into_mount_error()),
                            );
                            if first_error.is_some() {
                                self.record_request_failure(Some(failure.window), &failure.error);
                            } else {
                                first_error = Some(failure);
                            }
                            self.restore_unpublished_focus(baseline);
                        }
                    }
                }
            }
            match first_error {
                Some(failure) => Err(failure),
                None => Ok(()),
            }
        })
    }

    /// 无条件释放一个 activation；调用方负责先结算 close epoch。
    ///
    /// 释放树与 owner 产生的 cleanup panic 归到这个窗口。
    pub(super) fn close_window_now(&mut self, window: WindowCtx) -> Result<(), WindowError> {
        self.with_diagnostic_window(window.key(), |runtime| {
            runtime.close_window_now_inner(window)
        })
    }

    pub(super) fn close_window_now_inner(&mut self, window: WindowCtx) -> Result<(), WindowError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(WindowError::WrongRuntime);
        }
        context::install(&state, || {
            // cleanup 是本次关闭唯一合法的错误来源；先清掉无关操作留下的
            // 旁路，避免陈旧拒绝冒充 cleanup 失败（与 begin_confirm_close
            // 及 menu_state 的清场规则一致）。
            with_state(|state| {
                state.fault = None;
                state.write_error = None;
                state.creation_error = None;
            });
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(WindowError::Stale);
            }
            let tree = with_state(|state| state.trees.remove(&TreeSlot::Window(window.key)));
            let Some(MountedTree { mut nodes, .. }) = tree else {
                return Err(WindowError::Stale);
            };
            with_state(|state| {
                state.cancel_window(window.key, window.activation);
            });
            self.release_nodes(&mut nodes);
            let last_tree = with_state(|state| {
                state.dispose_owner(window.owner);
                state.drop_tree_binding_table(TreeSlot::Window(window.key));
                if state.focused_window == Some(window.key) {
                    state.focused_window = state.first_visible_window();
                }
                state.trees.is_empty()
            });
            if last_tree {
                // 最后一棵树已释放；关闭本身不是 flush，但之后没有绑定会
                // 再读删除帧。这里与无窗口入口一样结算延迟清理并丢弃已
                // 消费的提交日志，否则行历史会留到下一次挂载或 runtime 结束。
                self.settle_windowless_cleanup();
            }
            // cleanup 已随 owner 释放运行；其中被拒绝的创建回到关闭调用方。
            // 窗口此时已经关闭：并发的 Context/Write 错误也一并取走并返回，
            // 不能把它们留给之后无关的刷新。
            let (creation, fault, write_error) = with_state(|state| {
                (
                    state.creation_error.take(),
                    state.fault.take(),
                    state.write_error.take(),
                )
            });
            if let Some(error) = creation {
                return Err(WindowError::Creation(error));
            }
            if let Some(fault) = fault {
                return Err(WindowError::Mount(State::context_error(fault)));
            }
            if let Some(error) = write_error {
                return Err(WindowError::Mount(MountError::Write(error)));
            }
            Ok(())
        })
    }

    pub fn window_alive(&self, window: WindowCtx) -> bool {
        let state = self.state.borrow();
        window.runtime == state.id
            && state.window_is_live(window.key, window.activation, window.owner)
    }

    /// 窗口仍然存活且处于可见状态。
    pub fn window_visible(&self, window: WindowCtx) -> bool {
        let state = self.state.borrow();
        window.runtime == state.id
            && state.window_is_live(window.key, window.activation, window.owner)
            && state.window_is_visible(window.key)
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
