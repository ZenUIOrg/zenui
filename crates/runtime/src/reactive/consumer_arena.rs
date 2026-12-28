//! 32 B 消费者双向链表 arena：节点侧 $O(1)$ 去重、$O(1)$ 卸载与独立稀疏编辑器链。
//!
//! 每条 `ConsumerLink` 同时挂在两条双向链表中：
//! 1. **节点侧链表**（`node_consumers_head[node.slot()]`）：用于挂载期 $O(\text{deg}(\text{node}))$
//!    去重与卸载期 $O(\text{deg}(\text{node}))$ 零分配整批摘链，彻底消除 10k 行共享信号的 $O(N^2)$；
//! 2. **来源侧链表**：普通绑定/结构消费者挂入来源自身的 `consumers_head`，而 `ConsumerKind::Editor`
//!    独立挂入稀疏 `editor_heads[dep]` 并维护来源上的 1-bit `has_editor_consumer`，使无编辑器的
//!    10k 绑定等值写入降至 $O(1)$（1 次位检查）。

use zenui_presentation::NodeRef;

use super::compact_dep::CompactDep;
use super::{CONSUMER_NONE, FxHashMap, fx_map};
use crate::node::ConsumerKind;

const FLAG_OCCUPIED: u8 = 1 << 0;

/// 32 B 消费者边槽位。
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct ConsumerLink {
    pub(crate) node: NodeRef,
    pub(crate) dep: Option<CompactDep>,
    pub(crate) prev_for_dep: u32,
    pub(crate) next_for_dep: u32,
    pub(crate) prev_for_node: u32,
    pub(crate) next_for_node: u32,
    pub(crate) part: u16,
    pub(crate) kind: u8,
    pub(crate) flags: u8,
}

impl ConsumerLink {
    fn sentinel() -> Self {
        Self {
            node: NodeRef::new(0, 1).expect("sentinel node ref"),
            dep: None,
            prev_for_dep: CONSUMER_NONE,
            next_for_dep: CONSUMER_NONE,
            prev_for_node: CONSUMER_NONE,
            next_for_node: CONSUMER_NONE,
            part: 0,
            kind: 0,
            flags: 0,
        }
    }

    #[inline]
    pub(crate) const fn consumer_kind(self) -> ConsumerKind {
        match self.kind {
            1 => ConsumerKind::Editor,
            2 => ConsumerKind::Structural,
            _ => ConsumerKind::Binding,
        }
    }

    #[inline]
    const fn encode_kind(kind: ConsumerKind) -> u8 {
        match kind {
            ConsumerKind::Binding => 0,
            ConsumerKind::Editor => 1,
            ConsumerKind::Structural => 2,
        }
    }
}

/// 来源侧普通消费者链表头与编辑器存在标志位访问钩子。
pub(crate) trait ConsumerHeadStore {
    fn consumers_head(&self, dep: CompactDep) -> u32;
    fn set_consumers_head(&mut self, dep: CompactDep, head: u32);
    fn has_editor_consumer(&self, dep: CompactDep) -> bool;
    fn set_has_editor_consumer(&mut self, dep: CompactDep, has: bool);
}

/// 绑定与编辑器消费者侵入式双向链表管理器。
pub(crate) struct ConsumerArena {
    links: Vec<ConsumerLink>,
    free: Vec<u32>,
    /// 按 `node.slot()` 密集索引的节点消费者链表头（`CONSUMER_NONE` 表示无消费边）。
    node_heads: Vec<u32>,
    /// 稀疏编辑器消费者链表头（仅包含至少 1 条存活 `ConsumerKind::Editor` 的源）。
    editor_heads: FxHashMap<CompactDep, u32>,
    live_edges: usize,
    live_nodes: usize,
}

impl ConsumerArena {
    pub(crate) fn new() -> Self {
        Self {
            links: vec![ConsumerLink::sentinel()],
            free: Vec::new(),
            node_heads: Vec::new(),
            editor_heads: fx_map(),
            live_edges: 0,
            live_nodes: 0,
        }
    }

    #[inline]
    pub(crate) const fn live_edges(&self) -> usize {
        self.live_edges
    }

    #[inline]
    pub(crate) const fn live_nodes(&self) -> usize {
        self.live_nodes
    }

    fn ensure_node_slot(&mut self, slot: usize) {
        if slot >= self.node_heads.len() {
            self.node_heads.resize(slot + 1, CONSUMER_NONE);
        }
    }

    fn alloc_slot(&mut self, node: NodeRef, dep: CompactDep, part: u16, kind: ConsumerKind) -> u32 {
        let id = if let Some(slot) = self.free.pop() {
            slot
        } else {
            let slot = u32::try_from(self.links.len()).expect("consumer arena exhausted");
            self.links.push(ConsumerLink::sentinel());
            slot
        };
        self.links[id as usize] = ConsumerLink {
            node,
            dep: Some(dep),
            prev_for_dep: CONSUMER_NONE,
            next_for_dep: CONSUMER_NONE,
            prev_for_node: CONSUMER_NONE,
            next_for_node: CONSUMER_NONE,
            part,
            kind: ConsumerLink::encode_kind(kind),
            flags: FLAG_OCCUPIED,
        };
        self.live_edges += 1;
        id
    }

    fn free_slot(&mut self, link: u32) {
        debug_assert_ne!(link, CONSUMER_NONE);
        debug_assert!((self.links[link as usize].flags & FLAG_OCCUPIED) != 0);
        self.links[link as usize] = ConsumerLink::sentinel();
        self.free.push(link);
        self.live_edges -= 1;
    }

    /// 登记一条 `(node, part, dep, kind)` 消费边；按节点侧短链表去重（$O(\text{deg}(\text{node}))$）。
    ///
    /// 返回 `true` 表示新增了边，`false` 表示相同边已存在。
    pub(crate) fn register(
        &mut self,
        node: NodeRef,
        part: u16,
        dep: CompactDep,
        kind: ConsumerKind,
        store: &mut impl ConsumerHeadStore,
    ) -> bool {
        let slot = node.slot() as usize;
        self.ensure_node_slot(slot);
        let encoded_kind = ConsumerLink::encode_kind(kind);

        // 节点侧通常只有 1–4 条绑定，沿节点链去重是严格 O(1)，彻底消除共享信号的 O(N^2)。
        let mut walk = self.node_heads[slot];
        while walk != CONSUMER_NONE {
            let entry = &self.links[walk as usize];
            if entry.node == node
                && entry.dep == Some(dep)
                && entry.part == part
                && entry.kind == encoded_kind
            {
                return false;
            }
            walk = entry.next_for_node;
        }

        let link = self.alloc_slot(node, dep, part, kind);

        // 1. 挂入节点侧链头。
        let old_node_head = self.node_heads[slot];
        if old_node_head == CONSUMER_NONE {
            self.live_nodes += 1;
        } else {
            self.links[old_node_head as usize].prev_for_node = link;
        }
        self.links[link as usize].next_for_node = old_node_head;
        self.node_heads[slot] = link;

        // 2. 挂入来源侧链头（Editor 走独立稀疏链表，Binding/Structural 走普通链表）。
        if kind == ConsumerKind::Editor {
            let old_head = self
                .editor_heads
                .get(&dep)
                .copied()
                .unwrap_or(CONSUMER_NONE);
            if old_head != CONSUMER_NONE {
                self.links[old_head as usize].prev_for_dep = link;
            }
            self.links[link as usize].next_for_dep = old_head;
            self.editor_heads.insert(dep, link);
            store.set_has_editor_consumer(dep, true);
        } else {
            let old_head = store.consumers_head(dep);
            if old_head != CONSUMER_NONE {
                self.links[old_head as usize].prev_for_dep = link;
            }
            self.links[link as usize].next_for_dep = old_head;
            store.set_consumers_head(dep, link);
        }

        true
    }

    fn unlink_from_dep_list(
        &mut self,
        link: u32,
        dep: CompactDep,
        kind: ConsumerKind,
        store: &mut impl ConsumerHeadStore,
    ) {
        let prev = self.links[link as usize].prev_for_dep;
        let next = self.links[link as usize].next_for_dep;
        if prev != CONSUMER_NONE {
            self.links[prev as usize].next_for_dep = next;
        } else if kind == ConsumerKind::Editor {
            if next == CONSUMER_NONE {
                self.editor_heads.remove(&dep);
                store.set_has_editor_consumer(dep, false);
            } else {
                self.editor_heads.insert(dep, next);
            }
        } else if store.consumers_head(dep) == link {
            store.set_consumers_head(dep, next);
        }
        if next != CONSUMER_NONE {
            self.links[next as usize].prev_for_dep = prev;
        }
        self.links[link as usize].prev_for_dep = CONSUMER_NONE;
        self.links[link as usize].next_for_dep = CONSUMER_NONE;
    }

    fn unlink_from_node_list(&mut self, link: u32, node: NodeRef) {
        let slot = node.slot() as usize;
        let prev = self.links[link as usize].prev_for_node;
        let next = self.links[link as usize].next_for_node;
        if prev != CONSUMER_NONE {
            self.links[prev as usize].next_for_node = next;
        } else if self.node_heads.get(slot).copied() == Some(link) {
            self.node_heads[slot] = next;
            if next == CONSUMER_NONE {
                self.live_nodes -= 1;
            }
        }
        if next != CONSUMER_NONE {
            self.links[next as usize].prev_for_node = prev;
        }
        self.links[link as usize].prev_for_node = CONSUMER_NONE;
        self.links[link as usize].next_for_node = CONSUMER_NONE;
    }

    /// 节点卸载时以 $O(\text{deg}(\text{node}))$ 零分配摘除该节点的全部消费边。
    ///
    /// 每摘除一条边回调 `on_dep_touched(dep, was_editor)`，供调用方执行未观察字段清理。
    pub(crate) fn unregister_node<S, F>(
        &mut self,
        node: NodeRef,
        store: &mut S,
        mut on_dep_touched: F,
    ) where
        S: ConsumerHeadStore,
        F: FnMut(&mut S, CompactDep, bool),
    {
        let slot = node.slot() as usize;
        let Some(&head) = self.node_heads.get(slot) else {
            return;
        };
        if head == CONSUMER_NONE {
            return;
        }
        let mut curr = head;
        while curr != CONSUMER_NONE {
            let next = self.links[curr as usize].next_for_node;
            if self.links[curr as usize].node == node {
                let dep = self.links[curr as usize]
                    .dep
                    .expect("live consumer link has dep");
                let kind = self.links[curr as usize].consumer_kind();
                self.unlink_from_node_list(curr, node);
                self.unlink_from_dep_list(curr, dep, kind, store);
                self.free_slot(curr);
                on_dep_touched(store, dep, kind == ConsumerKind::Editor);
            }
            curr = next;
        }
    }

    /// 来源释放时摘除指向 `dep` 的全部普通与编辑器消费者，并回调 `(node, kind)` 供标脏。
    pub(crate) fn detach_source<S, F>(&mut self, dep: CompactDep, store: &mut S, mut on_detached: F)
    where
        S: ConsumerHeadStore,
        F: FnMut(NodeRef, ConsumerKind),
    {
        let normal_head = store.consumers_head(dep);
        if normal_head != CONSUMER_NONE {
            store.set_consumers_head(dep, CONSUMER_NONE);
            let mut curr = normal_head;
            while curr != CONSUMER_NONE {
                let next = self.links[curr as usize].next_for_dep;
                let node = self.links[curr as usize].node;
                let kind = self.links[curr as usize].consumer_kind();
                self.unlink_from_node_list(curr, node);
                self.free_slot(curr);
                on_detached(node, kind);
                curr = next;
            }
        }
        if let Some(editor_head) = self.editor_heads.remove(&dep) {
            store.set_has_editor_consumer(dep, false);
            let mut curr = editor_head;
            while curr != CONSUMER_NONE {
                let next = self.links[curr as usize].next_for_dep;
                let node = self.links[curr as usize].node;
                self.unlink_from_node_list(curr, node);
                self.free_slot(curr);
                on_detached(node, ConsumerKind::Editor);
                curr = next;
            }
        }
    }

    /// 遍历 `dep` 的全部消费者（先普通/结构消费者，再按 1-bit 标志遍历编辑器消费者）。
    pub(crate) fn for_each_consumer(
        &self,
        dep: CompactDep,
        store: &impl ConsumerHeadStore,
        mut visit: impl FnMut(NodeRef, ConsumerKind),
    ) {
        let mut curr = store.consumers_head(dep);
        while curr != CONSUMER_NONE {
            let link = &self.links[curr as usize];
            visit(link.node, link.consumer_kind());
            curr = link.next_for_dep;
        }
        if store.has_editor_consumer(dep)
            && let Some(&editor_head) = self.editor_heads.get(&dep)
        {
            let mut curr = editor_head;
            while curr != CONSUMER_NONE {
                let link = &self.links[curr as usize];
                visit(link.node, ConsumerKind::Editor);
                curr = link.next_for_dep;
            }
        }
    }

    /// 等值写入专用 $O(1)$ / $O(E_{\text{editors}})$ 快速遍历：无编辑器消费者时 1-bit 直接返回。
    #[inline]
    pub(crate) fn for_each_editor_consumer(
        &self,
        dep: CompactDep,
        store: &impl ConsumerHeadStore,
        mut visit: impl FnMut(NodeRef),
    ) {
        if !store.has_editor_consumer(dep) {
            return;
        }
        let Some(&head) = self.editor_heads.get(&dep) else {
            return;
        };
        let mut curr = head;
        while curr != CONSUMER_NONE {
            let link = &self.links[curr as usize];
            visit(link.node);
            curr = link.next_for_dep;
        }
    }

    #[cfg(test)]
    #[inline]
    pub(crate) fn has_any_consumer(&self, dep: CompactDep, store: &impl ConsumerHeadStore) -> bool {
        store.consumers_head(dep) != CONSUMER_NONE || store.has_editor_consumer(dep)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reactive::{FxHashMap, fx_map};

    struct TestHeadStore {
        heads: FxHashMap<CompactDep, u32>,
        editors: FxHashMap<CompactDep, bool>,
    }

    impl TestHeadStore {
        fn new() -> Self {
            Self {
                heads: fx_map(),
                editors: fx_map(),
            }
        }
    }

    impl ConsumerHeadStore for TestHeadStore {
        fn consumers_head(&self, dep: CompactDep) -> u32 {
            self.heads.get(&dep).copied().unwrap_or(CONSUMER_NONE)
        }

        fn set_consumers_head(&mut self, dep: CompactDep, head: u32) {
            if head == CONSUMER_NONE {
                self.heads.remove(&dep);
            } else {
                self.heads.insert(dep, head);
            }
        }

        fn has_editor_consumer(&self, dep: CompactDep) -> bool {
            self.editors.get(&dep).copied().unwrap_or(false)
        }

        fn set_has_editor_consumer(&mut self, dep: CompactDep, has: bool) {
            if has {
                self.editors.insert(dep, true);
            } else {
                self.editors.remove(&dep);
            }
        }
    }

    #[test]
    fn shared_signal_10k_bindings_and_one_editor_visits_only_editor_on_equal_write() {
        let mut arena = ConsumerArena::new();
        let mut store = TestHeadStore::new();
        let sig = CompactDep::signal(0);

        for slot in 0..10_000_u32 {
            let node = NodeRef::new(slot, 1).unwrap();
            assert!(arena.register(node, 0, sig, ConsumerKind::Binding, &mut store));
            // 重复登记去重返回 false。
            assert!(!arena.register(node, 0, sig, ConsumerKind::Binding, &mut store));
        }
        assert_eq!(arena.live_edges(), 10_000);
        assert_eq!(arena.live_nodes(), 10_000);
        assert!(!store.has_editor_consumer(sig));

        // 0 编辑器时直接返回。
        let mut visited = 0usize;
        arena.for_each_editor_consumer(sig, &store, |_| visited += 1);
        assert_eq!(visited, 0);

        // 挂载 2 个编辑器消费者，等值写仅访问这 2 条边。
        let ed1 = NodeRef::new(10_000, 1).unwrap();
        let ed2 = NodeRef::new(10_001, 1).unwrap();
        assert!(arena.register(ed1, 1, sig, ConsumerKind::Editor, &mut store));
        assert!(arena.register(ed2, 1, sig, ConsumerKind::Editor, &mut store));
        assert!(store.has_editor_consumer(sig));

        let mut editors = Vec::new();
        arena.for_each_editor_consumer(sig, &store, |n| editors.push(n));
        assert_eq!(editors.len(), 2);
        assert!(editors.contains(&ed1) && editors.contains(&ed2));

        // 2 -> 1 -> 0 精确清零 has_editor_consumer。
        arena.unregister_node(ed1, &mut store, |_, _, _| {});
        assert!(store.has_editor_consumer(sig));
        arena.unregister_node(ed2, &mut store, |_, _, _| {});
        assert!(!store.has_editor_consumer(sig));

        // 全量卸载 10k 绑定。
        for slot in 0..10_000_u32 {
            arena.unregister_node(NodeRef::new(slot, 1).unwrap(), &mut store, |_, _, _| {});
        }
        assert_eq!(arena.live_edges(), 0);
        assert_eq!(arena.live_nodes(), 0);
        assert!(!arena.has_any_consumer(sig, &store));
    }

    #[test]
    fn detach_source_cleans_both_normal_and_editor_chains() {
        let mut arena = ConsumerArena::new();
        let mut store = TestHeadStore::new();
        let dep = CompactDep::memo(7);
        let n1 = NodeRef::new(1, 1).unwrap();
        let n2 = NodeRef::new(2, 1).unwrap();
        arena.register(n1, 0, dep, ConsumerKind::Structural, &mut store);
        arena.register(n2, 0, dep, ConsumerKind::Editor, &mut store);

        let mut detached = Vec::new();
        arena.detach_source(dep, &mut store, |n, k| detached.push((n, k)));
        assert_eq!(detached.len(), 2);
        assert!(detached.contains(&(n1, ConsumerKind::Structural)));
        assert!(detached.contains(&(n2, ConsumerKind::Editor)));
        assert_eq!(arena.live_edges(), 0);
        assert_eq!(arena.live_nodes(), 0);
        assert!(!store.has_editor_consumer(dep));
    }
}
