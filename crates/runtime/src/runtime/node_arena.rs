//! runtime `node_arena` 子模块。
//!
//! 承载 [`NodeArena`] 的节点槽位、标签驻留、辅助池与绑定表生命周期管理，与 [`super::state`]
//! 中的引擎状态机主体解耦。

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

    pub(super) fn text_opt(&self, payload: u32) -> Option<&TextData> {
        self.texts.get(payload)
    }

    pub(super) fn reserve_show(&mut self, data: ShowData) -> u32 {
        self.shows.reserve(data)
    }

    pub(super) fn show(&self, payload: u32) -> &ShowData {
        self.shows
            .get(payload)
            .expect("a live Show node has a Show payload")
    }

    pub(super) fn show_opt(&self, payload: u32) -> Option<&ShowData> {
        self.shows.get(payload)
    }

    pub(super) fn show_mut_opt(&mut self, payload: u32) -> Option<&mut ShowData> {
        self.shows.get_mut(payload)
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

    pub(super) fn for_node_opt(&self, payload: u32) -> Option<&ForData> {
        self.forces.get(payload)
    }

    pub(super) fn for_node_mut_opt(&mut self, payload: u32) -> Option<&mut ForData> {
        self.forces.get_mut(payload)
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
