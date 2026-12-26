//! 元素引用槽位、能力命令与滚动请求。
//!
//! 引用句柄是 `Copy` 的槽位描述；槽位由创建它的 owner 持有，owner 释放后
//! 代际失效。绑定保存当前存活元素身份，按挂载顺序形成栈：最后一个存活绑定
//! 是引用目标，元素卸载只移除自己的绑定，因此替换分支不会把句柄留在已卸载
//! 节点上。能力命令由处理器排队、在 turn 收尾结算，避免在用户处理器内
//! 重入焦点移动。

use super::*;
use zenui_view::ElementRefId;

/// 一个引用槽位。
pub(crate) struct ElementRefCell {
    /// 创建句柄的 owner；owner 释放后槽位不可再解析。
    pub(crate) owner: u32,
    /// 槽位代际；复用后旧句柄不再命中。
    pub(crate) generation: u32,
    /// 已随 owner 释放；读取返回 stale。
    pub(crate) disposed: bool,
    /// 绑定到这个引用的元素，按挂载顺序；最后一个是当前目标。
    bindings: Vec<NodeRef>,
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

    /// 随 owner 释放一个引用槽位；代际用尽的槽位退役，不复用。
    pub(crate) fn release_element_ref(&mut self, slot: u32, generation: u32) {
        let Some(cell) = self.element_refs.get_mut(slot as usize) else {
            return;
        };
        if cell.generation != generation || cell.disposed {
            return;
        }
        cell.disposed = true;
        if !cell.bindings.is_empty() {
            self.element_ref_binding_version = self.element_ref_binding_version.wrapping_add(1);
        }
        cell.bindings.clear();
        let retired = cell.generation == u32::MAX;
        if !retired {
            self.free_element_refs.push(slot);
        }
    }

    fn element_ref_cell(&self, id: ElementRefId) -> Result<&ElementRefCell, ElementRefLookup> {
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
                && self.elements.get(slot.payload as usize).is_some()
        })
    }

    /// 元素当前绑定的引用目标；关系解析只在目标仍挂载时发布。
    pub(crate) fn resolve_element_ref_node(&self, id: ElementRefId) -> Option<NodeId> {
        let node = self.element_ref_target(id).ok()?;
        let id = NodeId::mint(self.id, node);
        self.element_slot(id).map(|_| id)
    }

    fn order_in_mounted_slice(
        &self,
        nodes: &[MountedNode],
        a: NodeRef,
        b: NodeRef,
    ) -> Option<std::cmp::Ordering> {
        for node in nodes {
            let Some(nr) = self.mounted_node_ref(node) else {
                continue;
            };
            if nr == a {
                return Some(std::cmp::Ordering::Less);
            }
            if nr == b {
                return Some(std::cmp::Ordering::Greater);
            }
        }
        None
    }

    /// 按已提交树的前序文档顺序比较两个同树存活节点（兼容 `<Show>` 与 `<For>` 重排）。
    pub(crate) fn compare_nodes_document_order(
        &self,
        a: NodeRef,
        b: NodeRef,
    ) -> Option<std::cmp::Ordering> {
        use std::cmp::Ordering;

        if a == b {
            return Some(Ordering::Equal);
        }
        let tree_a = self.nodes.get(a).ok()?.tree;
        let tree_b = self.nodes.get(b).ok()?.tree;
        if tree_a != tree_b {
            return None;
        }

        let mut chain_a = Vec::new();
        let mut cursor = Some(a);
        while let Some(node) = cursor {
            chain_a.push(node);
            cursor = self.nodes.get(node).ok()?.parent;
        }
        chain_a.reverse();

        let mut chain_b = Vec::new();
        let mut cursor = Some(b);
        while let Some(node) = cursor {
            chain_b.push(node);
            cursor = self.nodes.get(node).ok()?.parent;
        }
        chain_b.reverse();

        let common = chain_a
            .iter()
            .zip(chain_b.iter())
            .take_while(|(lhs, rhs)| lhs == rhs)
            .count();
        if common == chain_a.len() {
            return Some(Ordering::Less);
        }
        if common == chain_b.len() {
            return Some(Ordering::Greater);
        }

        let child_a = chain_a[common];
        let child_b = chain_b[common];
        if common == 0 {
            let el_a = self.element_slot(NodeId::mint(self.id, a))?;
            let tree_slot = self.tree_for_element(el_a)?;
            let tree = self.tree(tree_slot)?;
            return self.order_in_mounted_slice(&tree.nodes, child_a, child_b);
        }

        let lca = chain_a[common - 1];
        let lca_slot = self.nodes.get(lca).ok()?;
        match lca_slot.kind? {
            NodeKindTag::Element => self.order_in_mounted_slice(
                &self.elements[lca_slot.payload as usize].children,
                child_a,
                child_b,
            ),
            NodeKindTag::Component => self.order_in_mounted_slice(
                &self.components[lca_slot.payload as usize].children,
                child_a,
                child_b,
            ),
            NodeKindTag::Show => self
                .nodes
                .show(lca_slot.payload)
                .active
                .as_ref()
                .and_then(|branch| self.order_in_mounted_slice(&branch.children, child_a, child_b)),
            NodeKindTag::For => {
                let for_node = self.nodes.for_node(lca_slot.payload);
                if let Some((top, _)) = for_node.spacers {
                    let top_ref = self.elements[top].id.node();
                    if top_ref == child_a {
                        return Some(Ordering::Less);
                    }
                    if top_ref == child_b {
                        return Some(Ordering::Greater);
                    }
                }
                for key in &for_node.order {
                    if let Some(item) = for_node.items.get(key)
                        && let Some(ord) =
                            self.order_in_mounted_slice(&item.children, child_a, child_b)
                    {
                        return Some(ord);
                    }
                }
                if let Some((_, bottom)) = for_node.spacers {
                    let bottom_ref = self.elements[bottom].id.node();
                    if bottom_ref == child_a {
                        return Some(Ordering::Less);
                    }
                    if bottom_ref == child_b {
                        return Some(Ordering::Greater);
                    }
                }
                None
            }
            NodeKindTag::Text => None,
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
