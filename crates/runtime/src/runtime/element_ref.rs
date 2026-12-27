//! 元素引用槽位、能力命令与滚动请求。
//!
//! 引用句柄是 `Copy` 的槽位描述；槽位由创建它的 owner 持有，owner 释放后
//! 代际失效。绑定保存当前存活元素身份，按挂载顺序形成栈：最后一个存活绑定
//! 是引用目标，元素卸载只移除自己的绑定，因此替换分支不会把句柄留在已卸载
//! 节点上。能力命令由处理器排队、在 turn 收尾结算，避免在用户处理器内
//! 重入焦点移动。

use super::*;
use zenui_view::ElementRefId;

/// 按 `ElementRef` 槽位索引的子树结构订阅状态与待派发队列。
#[derive(Default)]
pub(crate) struct SubtreeStructureState {
    pub(crate) watchers: BTreeSet<u32>,
    pub(crate) pending_nodes: Vec<NodeRef>,
    /// 带代际校验的待派发 `ElementRef` 变更队列 `(slot, generation)`，防止同轮槽位复用 ABA。
    pub(crate) pending_refs: Vec<(u32, u32)>,
    /// 响应式结构消费者失效代数：仅由 `invalidate_structure_node` 递增，
    /// 用于在结构阶段判断是否因 `SubtreeStructure` 或跨子树释放产生了新的结构脏节点。
    pub(crate) structure_invalidation_epoch: u64,
    /// 既有存活 memo 被响应式失效的代数：结构阶段释放信号或子树变更命中现有 memo 时递增，
    /// 即使本轮卸载了最后一个 `ElementRef` 也必须结算其下游（如 `KeySelector`）。
    pub(crate) dirty_memo_epoch: u64,
    /// 新建 memo 代数：仅在存在存活 `ElementRef` 或 `KeySelector` 时于 Phase 1 提前结算，
    /// 保留无引用树的新挂载 `<For>` 行普通值绑定在各自树 Phase 2 按树序求值。
    pub(crate) created_memo_epoch: u64,
    /// 值阶段刷新守卫标志：防止 Phase 2 借出树期间的惰性 memo 评估向 `pending_refs` 误塞通知。
    pub(crate) in_value_refresh: bool,
    /// 当前正在执行 `source.evaluate()` 的 `<Show>`/`<For>` 节点：仅该节点自身的惰性重算
    /// 回调不推进 `structure_invalidation_epoch`，避免无意义重入。
    pub(crate) evaluating_structure_source: Option<NodeRef>,
    /// 载荷借出期间收到真实响应式失效的祖先 `<Show>`/`<For>` 节点集合，在守卫归还载荷时
    /// 清除其 `structure_round` 以便同一 turn 的下一结构轮次立即收敛。
    pub(crate) pending_structure_round_resets: BTreeSet<NodeRef>,
    /// 载荷借出期间有后代值节点标脏的祖先 `<Show>` 节点集合，在 `ShowPayloadGuard` 归还时
    /// 清除其 `values_round`，避免 Phase 2 误按同轮预刷新跳过新标脏后代。
    pub(crate) pending_values_round_resets: BTreeSet<NodeRef>,
}

/// 子树结构待派发队列的回滚标记，用于撤销失败的拟议结构挂载。
#[derive(Clone, Copy)]
pub(crate) struct SubtreeStructureMark {
    nodes_len: usize,
    refs_len: usize,
}

impl SubtreeStructureState {
    pub(crate) fn mark(&self) -> SubtreeStructureMark {
        SubtreeStructureMark {
            nodes_len: self.pending_nodes.len(),
            refs_len: self.pending_refs.len(),
        }
    }

    pub(crate) fn truncate(&mut self, mark: SubtreeStructureMark) {
        self.pending_nodes.truncate(mark.nodes_len);
        self.pending_refs.truncate(mark.refs_len);
    }

    pub(crate) fn has_pending(&self) -> bool {
        !self.pending_nodes.is_empty() || !self.pending_refs.is_empty()
    }
}

/// Phase 2 值刷新守卫：退出（含 panic）时恢复 `in_value_refresh`。
pub(crate) struct ValueRefreshGuard {
    state: Rc<RefCell<State>>,
    previous: bool,
}

impl ValueRefreshGuard {
    pub(crate) fn enter(state: &Rc<RefCell<State>>) -> Self {
        let previous = {
            let mut s = state.borrow_mut();
            let prev = s.subtree_structure.in_value_refresh;
            s.subtree_structure.in_value_refresh = true;
            prev
        };
        Self {
            state: Rc::clone(state),
            previous,
        }
    }
}

impl Drop for ValueRefreshGuard {
    fn drop(&mut self) {
        self.state.borrow_mut().subtree_structure.in_value_refresh = self.previous;
    }
}

/// 一个引用槽位。
pub(crate) struct ElementRefCell {
    /// 创建句柄的 owner；owner 释放后槽位不可再解析。
    pub(crate) owner: u32,
    /// 槽位代际；复用后旧句柄不再命中。
    pub(crate) generation: u32,
    /// 已随 owner 释放；读取返回 stale。
    pub(crate) disposed: bool,
    /// 绑定到这个引用的元素，按挂载顺序；最后一个是当前目标。
    pub(crate) bindings: Vec<NodeRef>,
}

/// 一个引用槽位的解析失败。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ElementRefLookup {
    /// 槽位已释放或代际不再匹配。
    Stale,
    /// 槽位存活但当前没有绑定元素。
    Unbound,
}

/// 处理器排队、在 turn 收尾执行的引用能力。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum CapabilityCommand {
    Focus(NodeId),
    Blur(NodeId),
    CapturePointer(NodeId),
    ReleasePointer(NodeId),
    /// 设置或清除控件的动态 active descendant；`target` 与 owner 同树。
    SetActiveDescendant {
        owner: NodeId,
        target: Option<NodeId>,
    },
}

/// 一个引用同时绑定的存活元素上限；超过让挂载显式失败，避免无界增长。
const MAX_REF_BINDINGS: usize = 64;

/// 一次最外层 turn 结算的能力命令上限；剩下的命令被丢弃并报告预算超限。
pub(crate) const MAX_SETTLEMENT_CAPABILITIES: u32 = 64;

/// 每棵树保留的待消费滚动请求数；超出时丢弃最早的目标。
pub(crate) const MAX_SCROLL_REQUESTS: usize = 16;

impl State {
    /// 隐式创建：只在挂载期（Setup/Binding）与存在当前 owner 时允许。
    pub(crate) fn create_element_ref(&mut self) -> Result<(u32, u32), CreationError> {
        let owner = match self.implicit_creation_owner() {
            Ok(owner) => owner,
            Err(error) => {
                self.record_creation_error(error);
                return Err(error);
            }
        };
        let (id, generation) = self.alloc_element_ref(owner);
        self.attach_to_owner_id(owner, Resource::ElementRef(id, generation));
        Ok((id, generation))
    }

    /// 显式 owner 创建；事件处理器、任务交付与 memo 计算里的合法路径。
    pub(crate) fn create_element_ref_in(
        &mut self,
        owner: Owner,
    ) -> Result<(u32, u32), CreationError> {
        self.validate_owner(owner)?;
        let (id, generation) = self.alloc_element_ref(owner.slot());
        self.attach_to_owner_id(owner.slot(), Resource::ElementRef(id, generation));
        Ok((id, generation))
    }

    fn alloc_element_ref(&mut self, owner: u32) -> (u32, u32) {
        if let Some(id) = self.free_element_refs.pop() {
            let cell = &mut self.element_refs[id as usize];
            debug_assert!(cell.generation != u32::MAX, "retired slots never return");
            let generation = cell.generation.wrapping_add(1);
            *cell = ElementRefCell {
                owner,
                generation,
                disposed: false,
                bindings: Vec::new(),
            };
            (id, generation)
        } else {
            let id = u32::try_from(self.element_refs.len()).expect("element ref arena exhausted");
            self.element_refs.push(ElementRefCell {
                owner,
                generation: 0,
                disposed: false,
                bindings: Vec::new(),
            });
            (id, 0)
        }
    }

    pub(crate) fn element_ref_cell(
        &self,
        id: ElementRefId,
    ) -> Result<&ElementRefCell, ElementRefLookup> {
        if id.runtime != self.id {
            return Err(ElementRefLookup::Stale);
        }
        let Some(cell) = self.element_refs.get(id.slot as usize) else {
            return Err(ElementRefLookup::Stale);
        };
        if cell.disposed || cell.generation != id.generation {
            return Err(ElementRefLookup::Stale);
        }
        if !self
            .owners
            .get(&cell.owner)
            .is_some_and(|record| !record.disposed)
        {
            return Err(ElementRefLookup::Stale);
        }
        Ok(cell)
    }

    /// 引用的当前目标：最后一个仍然挂载的元素。
    pub(crate) fn element_ref_target(&self, id: ElementRefId) -> Result<NodeRef, ElementRefLookup> {
        let cell = self.element_ref_cell(id)?;
        cell.bindings
            .iter()
            .rev()
            .copied()
            .find(|node| self.node_is_live_element(*node))
            .ok_or(ElementRefLookup::Unbound)
    }

    fn node_is_live_element(&self, node: NodeRef) -> bool {
        self.nodes.get(node).is_ok_and(|slot| {
            slot.kind == Some(NodeKindTag::Element)
                && slot.payload != NO_PAYLOAD
                && self
                    .elements
                    .get(slot.payload as usize)
                    .is_some_and(|el| el.id.node() == node)
        })
    }

    /// 元素当前绑定的引用目标；关系解析只在目标仍挂载时发布。
    pub(crate) fn resolve_element_ref_node(&self, id: ElementRefId) -> Option<NodeId> {
        let node = self.element_ref_target(id).ok()?;
        let id = NodeId::mint(self.id, node);
        self.element_slot(id).map(|_| id)
    }

    fn position_in_mounted_slice(&self, nodes: &[MountedNode], target: NodeRef) -> Option<usize> {
        nodes
            .iter()
            .position(|node| self.mounted_node_ref_opt(node) == Some(target))
    }

    /// 解析已提交挂载树中从根到 `target` 的逐层前序序号路径。
    ///
    /// 任一祖先正在挂载（`NO_PAYLOAD`）、载荷被刷新守卫临时借出，或任一节点尚未
    /// 提交进已挂载切片（如 `<Show>`/`<For>` 暂存分支）时返回 `None`，绝不越界
    /// panic，也不为半提交子树编造顺序。
    fn committed_path_ordinals(&self, target: NodeRef) -> Option<Vec<usize>> {
        let tree_key = self.nodes.get(target).ok()?.tree;
        let tree_slot = *self.arena_tree_slots.get(&tree_key)?;
        let tree = self.tree(tree_slot)?;

        let mut chain = Vec::new();
        let mut cursor = Some(target);
        while let Some(node) = cursor {
            chain.push(node);
            cursor = self.nodes.get(node).ok()?.parent;
        }
        chain.reverse();

        let first = *chain.first()?;
        let mut ordinals = Vec::with_capacity(chain.len());
        ordinals.push(self.position_in_mounted_slice(&tree.nodes, first)?);

        for pair in chain.windows(2) {
            let parent = pair[0];
            let child = pair[1];
            let slot = self.nodes.get(parent).ok()?;
            if slot.payload == NO_PAYLOAD {
                return None;
            }
            let pos = match slot.kind? {
                NodeKindTag::Element => {
                    let element = self.elements.get(slot.payload as usize)?;
                    if element.id.node() != parent {
                        return None;
                    }
                    self.position_in_mounted_slice(&element.children, child)?
                }
                NodeKindTag::Component => {
                    let component = self.components.get(slot.payload as usize)?;
                    if component.node != parent {
                        return None;
                    }
                    self.position_in_mounted_slice(&component.children, child)?
                }
                NodeKindTag::Show => {
                    let show = self.nodes.show_opt(slot.payload)?;
                    if show.node != parent {
                        return None;
                    }
                    let branch = show.active.as_ref()?;
                    self.position_in_mounted_slice(&branch.children, child)?
                }
                NodeKindTag::For => {
                    let for_node = self.nodes.for_node_opt(slot.payload)?;
                    if for_node.node != parent {
                        return None;
                    }
                    let mut ordinal = 0usize;
                    let mut found = None;
                    if let Some((top, _)) = for_node.spacers {
                        if self
                            .elements
                            .get(top)
                            .is_some_and(|el| el.id.node() == child)
                        {
                            found = Some(ordinal);
                        }
                        ordinal += 1;
                    }
                    if found.is_none() {
                        for key in &for_node.order {
                            let Some(item) = for_node.items.get(key) else {
                                continue;
                            };
                            if let Some(offset) =
                                self.position_in_mounted_slice(&item.children, child)
                            {
                                found = Some(ordinal + offset);
                                break;
                            }
                            ordinal += item.children.len();
                        }
                    }
                    if found.is_none()
                        && let Some((_, bottom)) = for_node.spacers
                        && self
                            .elements
                            .get(bottom)
                            .is_some_and(|el| el.id.node() == child)
                    {
                        found = Some(ordinal);
                    }
                    found?
                }
                NodeKindTag::Text => return None,
            };
            ordinals.push(pos);
        }
        Some(ordinals)
    }

    /// 按已提交树的前序文档顺序比较两个同树存活节点（兼容 `<Show>` 与 `<For>` 重排）。
    pub(crate) fn compare_nodes_document_order(
        &self,
        a: NodeRef,
        b: NodeRef,
    ) -> Option<std::cmp::Ordering> {
        let tree_a = self.nodes.get(a).ok()?.tree;
        let tree_b = self.nodes.get(b).ok()?.tree;
        if tree_a != tree_b {
            return None;
        }
        let path_a = self.committed_path_ordinals(a)?;
        if a == b {
            return Some(std::cmp::Ordering::Equal);
        }
        let path_b = self.committed_path_ordinals(b)?;
        Some(path_a.cmp(&path_b))
    }

    /// 非 panic 版本的挂载节点身份解析；载荷被刷新守卫临时借出时返回 `None`。
    pub(crate) fn mounted_node_ref_opt(&self, node: &MountedNode) -> Option<NodeRef> {
        match node {
            MountedNode::Text(payload) => self.nodes.text_opt(*payload).map(|t| t.node),
            MountedNode::Element(id) => self.elements.get(*id).map(|e| e.id.node()),
            MountedNode::Component(id) => self.components.get(*id).map(|c| c.node),
            MountedNode::Show(payload) => self.nodes.show_opt(*payload).map(|s| s.node),
            MountedNode::For(payload) => self.nodes.for_node_opt(*payload).map(|f| f.node),
        }
    }

    /// 记录结构阶段发生已提交子树变更的节点；无子树观察者时 O(1) 跳过。
    pub(crate) fn note_subtree_structure_changed(&mut self, node: NodeRef) {
        if !self.subtree_structure.watchers.is_empty() {
            self.subtree_structure.pending_nodes.push(node);
        }
    }

    /// 观察者在暂存分支或未提交树上首次订阅已绑定 `ElementRef` 时，
    /// 把该槽位排入待派发队列，待分支/树提交且守卫归还后自动重算已提交文档序。
    pub(crate) fn note_staged_subtree_watcher(&mut self, slot: u32) {
        if self.subtree_structure.in_value_refresh {
            return;
        }
        let Some(cell) = self.element_refs.get(slot as usize) else {
            return;
        };
        if cell.disposed
            || !self
                .owners
                .get(&cell.owner)
                .is_some_and(|record| !record.disposed)
        {
            return;
        }
        let generation = cell.generation;
        let target = cell
            .bindings
            .iter()
            .rev()
            .copied()
            .find(|node| self.node_is_live_element(*node));
        if let Some(target) = target
            && self.committed_path_ordinals(target).is_none()
        {
            self.subtree_structure.pending_refs.push((slot, generation));
        }
    }

    /// 清理待派发队列中已随中止树退役的节点，保留仍需通知存活观察者的 `pending_refs`。
    pub(crate) fn prune_retired_pending_nodes(&mut self) {
        self.subtree_structure
            .pending_nodes
            .retain(|node| self.nodes.get(*node).is_ok());
    }

    /// 结构刷新守卫全部归还后，向祖先链上的 `SubtreeStructure` 观察者（以及刚发生
    /// 绑定/解绑的受观察 `ElementRef` 槽位）派发失效；返回是否至少命中一个存活观察者。
    pub(crate) fn flush_subtree_structure_changes(&mut self) -> bool {
        if !self.subtree_structure.has_pending() {
            return false;
        }
        let nodes = std::mem::take(&mut self.subtree_structure.pending_nodes);
        let refs = std::mem::take(&mut self.subtree_structure.pending_refs);
        if self.subtree_structure.watchers.is_empty() {
            return false;
        }
        let mut notified = BTreeSet::new();
        let mut to_invalidate = Vec::new();
        for node in nodes {
            if self.nodes.get(node).is_err() {
                continue;
            }
            let mut cursor = Some(node);
            while let Some(ancestor) = cursor {
                let Ok(slot) = self.nodes.get(ancestor) else {
                    break;
                };
                let kind = slot.kind;
                let payload = slot.payload;
                cursor = slot.parent;
                if kind == Some(NodeKindTag::Element)
                    && payload != NO_PAYLOAD
                    && let Some(element) = self.elements.get(payload as usize)
                {
                    for &(ref_slot, ref_gen) in &element.element_refs {
                        if self.subtree_structure.watchers.contains(&ref_slot)
                            && self
                                .element_refs
                                .get(ref_slot as usize)
                                .is_some_and(|cell| !cell.disposed && cell.generation == ref_gen)
                            && notified.insert(ref_slot)
                        {
                            to_invalidate.push(ref_slot);
                        }
                    }
                }
            }
        }
        for (ref_slot, ref_gen) in refs {
            if self.subtree_structure.watchers.contains(&ref_slot)
                && self
                    .element_refs
                    .get(ref_slot as usize)
                    .is_some_and(|cell| !cell.disposed && cell.generation == ref_gen)
                && notified.insert(ref_slot)
            {
                to_invalidate.push(ref_slot);
            }
        }
        for ref_slot in to_invalidate {
            self.invalidate_dependents(DepKey::SubtreeStructure(ref_slot));
        }
        !notified.is_empty()
    }

    pub(super) fn invalidate_ancestor_show_values_round(&mut self, node: NodeRef) {
        let mut cursor = self.nodes.get(node).ok().and_then(|slot| slot.parent);
        while let Some(ancestor) = cursor {
            let Ok(slot) = self.nodes.get(ancestor) else {
                break;
            };
            let kind = slot.kind;
            let payload = slot.payload;
            cursor = slot.parent;
            if kind == Some(NodeKindTag::Show) && payload != NO_PAYLOAD {
                if let Some(show) = self.nodes.show_mut_opt(payload) {
                    show.values_round = u64::MAX;
                } else {
                    self.subtree_structure
                        .pending_values_round_resets
                        .insert(ancestor);
                }
            }
        }
    }

    /// 挂载前校验：引用属于本 runtime、仍存活且绑定数未超限。
    pub(crate) fn element_ref_binding_check(&self, id: ElementRefId) -> Result<(), &'static str> {
        if id.runtime != self.id {
            return Err("the element ref belongs to another runtime");
        }
        let Some(cell) = self.element_refs.get(id.slot as usize) else {
            return Err("the element ref has already been released");
        };
        if cell.disposed || cell.generation != id.generation {
            return Err("the element ref has already been released");
        }
        if !self
            .owners
            .get(&cell.owner)
            .is_some_and(|record| !record.disposed)
        {
            return Err("the element ref has already been released");
        }
        if cell.bindings.len() >= MAX_REF_BINDINGS {
            return Err("an element ref cannot be bound to more than 64 live elements");
        }
        Ok(())
    }

    /// 校验一组引用；任一失效、跨 runtime 或超限都返回固定消息。
    pub(crate) fn element_refs_binding_check(
        &self,
        references: &[ElementRefId],
    ) -> Result<(), &'static str> {
        references
            .iter()
            .try_for_each(|reference| self.element_ref_binding_check(*reference))
    }

    /// 把一组引用绑定到同一个节点；部件与调用方的引用因此指向同一元素。
    pub(crate) fn bind_element_refs(
        &mut self,
        references: &[ElementRefId],
        node: NodeRef,
    ) -> Result<(), &'static str> {
        references
            .iter()
            .try_for_each(|reference| self.bind_element_ref(*reference, node))
    }

    /// 把一个已挂载元素登记为引用的最新绑定。
    pub(crate) fn bind_element_ref(
        &mut self,
        id: ElementRefId,
        node: NodeRef,
    ) -> Result<(), &'static str> {
        self.element_ref_binding_check(id)?;
        let cell = &mut self.element_refs[id.slot as usize];
        if !cell.bindings.contains(&node) {
            cell.bindings.push(node);
            self.element_ref_binding_version = self.element_ref_binding_version.wrapping_add(1);
            if self.subtree_structure.watchers.contains(&id.slot) {
                self.subtree_structure
                    .pending_refs
                    .push((id.slot, id.generation));
            }
        }
        Ok(())
    }

    /// 元素卸载时移除自己的绑定；只影响指向它的槽位。
    pub(crate) fn release_element_ref_binding(
        &mut self,
        slot: u32,
        generation: u32,
        node: NodeRef,
    ) {
        let Some(cell) = self.element_refs.get_mut(slot as usize) else {
            return;
        };
        if cell.generation != generation || cell.disposed {
            return;
        }
        let before = cell.bindings.len();
        cell.bindings.retain(|binding| *binding != node);
        if cell.bindings.len() != before {
            self.element_ref_binding_version = self.element_ref_binding_version.wrapping_add(1);
            if self.subtree_structure.watchers.contains(&slot) {
                self.subtree_structure.pending_refs.push((slot, generation));
            }
        }
    }

    /// 排队一条能力命令；只在事件或交付处理器中允许。
    pub(crate) fn queue_capability(
        &mut self,
        command: CapabilityCommand,
    ) -> Result<(), DispatchError> {
        if !matches!(self.phase, Phase::Event | Phase::Delivery) {
            return Err(DispatchError::Reentrant);
        }
        if self.pending_capabilities.len() >= TurnBudget::DEFAULT.handlers as usize {
            self.turn.budget_exceeded = true;
            return Err(DispatchError::BudgetExceeded(TurnBudget::DEFAULT));
        }
        self.pending_capabilities.push_back(command);
        Ok(())
    }

    pub(crate) fn take_capability(&mut self) -> Option<CapabilityCommand> {
        self.pending_capabilities.pop_front()
    }

    pub(crate) fn clear_pending_capabilities(&mut self) {
        self.pending_capabilities.clear();
    }

    /// 记账一次结算；超过上限返回 false，调用方停止继续执行。
    pub(crate) fn charge_settlement_capability(&mut self) -> bool {
        if self.settlement_capabilities >= MAX_SETTLEMENT_CAPABILITIES {
            return false;
        }
        self.settlement_capabilities += 1;
        true
    }

    /// 记录一个待宿主应用的滚动请求；同一目标只保留最后一个意图。
    pub(crate) fn queue_scroll_request(
        &mut self,
        tree: TreeSlot,
        node: NodeId,
        kind: crate::element_ref::ScrollRequestKind,
    ) {
        let requests = self.pending_scroll_requests.entry(tree).or_default();
        if let Some(entry) = requests.iter_mut().find(|(target, _)| *target == node) {
            *entry = (node, kind);
            return;
        }
        if requests.len() >= MAX_SCROLL_REQUESTS {
            requests.remove(0);
        }
        requests.push((node, kind));
    }

    /// 取走一棵树的滚动请求；宿主在 turn 结算后调用。
    pub(crate) fn take_scroll_requests(
        &mut self,
        tree: TreeSlot,
    ) -> Vec<(NodeId, crate::element_ref::ScrollRequestKind)> {
        self.pending_scroll_requests
            .remove(&tree)
            .unwrap_or_default()
    }
}

impl Runtime {
    /// 以显式 owner 创建元素引用。
    ///
    /// 规则同 [`Runtime::signal_in`]：owner 必须属于本 runtime 且尚未释放。
    /// 从挂载期取得的 owner 可以把引用能力带进之后的事件处理器。
    pub fn element_ref_in(
        &self,
        owner: Owner,
    ) -> Result<crate::element_ref::ElementRef, CreationError> {
        let state = self.state.clone();
        context::install(&state, || crate::element_ref::element_ref_in(owner))
    }

    /// 取走 headless 根树的滚动请求。
    ///
    /// 宿主在 turn 结算后调用；请求携带目标元素身份与意图，落点或增量由
    /// 宿主按自己的滚动模型夹取。没有请求时返回空列表。
    pub fn take_scroll_requests(&mut self) -> Vec<crate::element_ref::ScrollRequest> {
        self.state
            .borrow_mut()
            .take_scroll_requests(TreeSlot::Root)
            .into_iter()
            .map(|(target, kind)| crate::element_ref::ScrollRequest::new(target, kind))
            .collect()
    }

    /// 取走指定窗口的滚动请求。
    ///
    /// # Errors
    ///
    /// `window` 属于另一个 runtime 时返回 [`crate::WindowError::WrongRuntime`]；
    /// activation 已关闭或被新一代替换时返回 [`crate::WindowError::Stale`]。
    pub fn take_scroll_requests_of(
        &mut self,
        window: crate::window::WindowCtx,
    ) -> Result<Vec<crate::element_ref::ScrollRequest>, crate::window::WindowError> {
        let mut state = self.state.borrow_mut();
        if window.runtime != state.id {
            return Err(crate::window::WindowError::WrongRuntime);
        }
        if !state.window_live_in_tree(window) {
            return Err(crate::window::WindowError::Stale);
        }
        Ok(state
            .take_scroll_requests(TreeSlot::Window(window.key))
            .into_iter()
            .map(|(target, kind)| crate::element_ref::ScrollRequest::new(target, kind))
            .collect())
    }
}
