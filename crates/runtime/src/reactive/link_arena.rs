//! 32 B 双向侵入式依赖边 arena 与零分配事务游标 diff。
//!
//! 每条 `Link32` 同时属于两条双向链表：
//! - 订阅者 Memo 的依赖链（`prev_dep`/`next_dep`，严格保持首次读取序，供 `Verify` 校验）；
//! - 依赖源的反向订阅者链（`prev_sub`/`next_sub`，支持 $O(1)$ 摘除与无克隆 `PushInvalidate`）。
//!
//! 不变量 `I-LINK`：`replace_deps` 仅修改目标 `sub` 自身拥有的链接（不触碰外层 `Verifying`
//! 帧持有的游标），释放节点则在 `Stack.is_empty()` 时排空，确保立即复用 `free_links` 无 ABA。

use super::compact_dep::CompactDep;
use super::{LINK_LIMIT, LINK_NONE};

/// 32 B 双向依赖边（每 64 B 缓存行恰好 2 条）。
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct Link32 {
    /// 最近一次读取或验证时观测到的依赖版本号。
    pub(crate) seen_version: u64,
    /// 依赖源；哨兵槽与空闲槽为 `None`。
    pub(crate) dep: Option<CompactDep>,
    /// 订阅者 Memo 槽位 ID；空闲槽在 debug 下写 `u32::MAX`。
    pub(crate) sub: u32,
    pub(crate) prev_dep: u32,
    pub(crate) next_dep: u32,
    pub(crate) prev_sub: u32,
    pub(crate) next_sub: u32,
}

impl Link32 {
    const fn sentinel() -> Self {
        Self {
            seen_version: 0,
            dep: None,
            sub: u32::MAX,
            prev_dep: LINK_NONE,
            next_dep: LINK_NONE,
            prev_sub: LINK_NONE,
            next_sub: LINK_NONE,
        }
    }
}

/// 依赖源侧反向订阅链表头的访问钩子。
pub(crate) trait SubsHeadStore {
    fn subs_head(&self, dep: CompactDep) -> u32;
    fn set_subs_head(&mut self, dep: CompactDep, head: u32);
}

/// 侵入式依赖边存储与事务 diff 引擎。
pub(crate) struct LinkArena {
    links: Vec<Link32>,
    free: Vec<u32>,
    live: usize,
}

impl LinkArena {
    pub(crate) fn new() -> Self {
        Self {
            // 槽位 0 固定为哨兵，所有合法句柄均 >= 1。
            links: vec![Link32::sentinel()],
            free: Vec::new(),
            live: 0,
        }
    }

    #[inline]
    pub(crate) fn get(&self, link: u32) -> &Link32 {
        debug_assert_ne!(link, LINK_NONE);
        &self.links[link as usize]
    }

    #[inline]
    pub(crate) fn get_mut(&mut self, link: u32) -> &mut Link32 {
        debug_assert_ne!(link, LINK_NONE);
        &mut self.links[link as usize]
    }

    #[inline]
    pub(crate) const fn live_entries(&self) -> usize {
        self.live
    }

    /// 已分配的实际边槽位容量长度（不含 0 号哨兵）。
    #[inline]
    pub(crate) fn storage_len(&self) -> usize {
        self.links.len().saturating_sub(1)
    }

    /// 边数组当前堆字节容量（不含 0 号哨兵）。
    #[inline]
    pub(crate) fn storage_bytes(&self) -> usize {
        self.links.capacity().saturating_sub(1) * std::mem::size_of::<Link32>()
    }

    fn alloc_slot(&mut self, dep: CompactDep, sub: u32, seen_version: u64) -> u32 {
        let id = if let Some(slot) = self.free.pop() {
            slot
        } else {
            let slot = u32::try_from(self.links.len()).expect("link arena exhausted");
            assert!(
                slot < LINK_LIMIT,
                "LinkArena exceeded 24-bit limit ({LINK_LIMIT})"
            );
            self.links.push(Link32::sentinel());
            slot
        };
        self.links[id as usize] = Link32 {
            seen_version,
            dep: Some(dep),
            sub,
            prev_dep: LINK_NONE,
            next_dep: LINK_NONE,
            prev_sub: LINK_NONE,
            next_sub: LINK_NONE,
        };
        self.live += 1;
        id
    }

    fn free_slot(&mut self, link: u32) {
        debug_assert_ne!(link, LINK_NONE);
        debug_assert!(self.links[link as usize].dep.is_some());
        self.links[link as usize] = Link32::sentinel();
        self.free.push(link);
        self.live -= 1;
    }

    fn link_into_subs(&mut self, link: u32, dep: CompactDep, store: &mut impl SubsHeadStore) {
        let old_head = store.subs_head(dep);
        self.links[link as usize].prev_sub = LINK_NONE;
        self.links[link as usize].next_sub = old_head;
        if old_head != LINK_NONE {
            self.links[old_head as usize].prev_sub = link;
        }
        store.set_subs_head(dep, link);
    }

    fn unlink_from_subs(&mut self, link: u32, dep: CompactDep, store: &mut impl SubsHeadStore) {
        let prev = self.links[link as usize].prev_sub;
        let next = self.links[link as usize].next_sub;
        if prev != LINK_NONE {
            self.links[prev as usize].next_sub = next;
        } else if store.subs_head(dep) == link {
            store.set_subs_head(dep, next);
        }
        if next != LINK_NONE {
            self.links[next as usize].prev_sub = prev;
        }
        self.links[link as usize].prev_sub = LINK_NONE;
        self.links[link as usize].next_sub = LINK_NONE;
    }

    /// 在 `sub` 的依赖链中将已脱链的 `link` 插入到 `before` 之前（`before == LINK_NONE` 则插到 `tail` 之后）。
    fn insert_dep_before(&mut self, head: &mut u32, tail: &mut u32, link: u32, before: u32) {
        if before == LINK_NONE {
            // 追加到尾部。
            let old_tail = *tail;
            self.links[link as usize].prev_dep = old_tail;
            self.links[link as usize].next_dep = LINK_NONE;
            if old_tail != LINK_NONE {
                self.links[old_tail as usize].next_dep = link;
            } else {
                *head = link;
            }
            *tail = link;
        } else {
            let prev = self.links[before as usize].prev_dep;
            self.links[link as usize].prev_dep = prev;
            self.links[link as usize].next_dep = before;
            self.links[before as usize].prev_dep = link;
            if prev != LINK_NONE {
                self.links[prev as usize].next_dep = link;
            } else {
                *head = link;
            }
        }
    }

    /// 将 `link` 从 `sub` 的依赖链中摘除（不碰 `subs` 链）。
    fn unlink_from_deps(&mut self, head: &mut u32, tail: &mut u32, link: u32) {
        let prev = self.links[link as usize].prev_dep;
        let next = self.links[link as usize].next_dep;
        if prev != LINK_NONE {
            self.links[prev as usize].next_dep = next;
        } else {
            *head = next;
        }
        if next != LINK_NONE {
            self.links[next as usize].prev_dep = prev;
        } else {
            *tail = prev;
        }
        self.links[link as usize].prev_dep = LINK_NONE;
        self.links[link as usize].next_dep = LINK_NONE;
    }

    /// 事务性游标原地 diff 替换 `sub` 的依赖列表（按 `new_deps` 的精确顺序）。
    ///
    /// - 依赖集合与顺序不变：原地更新 `seen_version`，0 分配、0 摘链重挂；
    /// - 依赖顺序交换（如 `[a, b] -> [b, a]`）：$O(1)$ 链内拼接，0 分配、不动反向 `subs` 链；
    /// - 新增依赖：从 `free` 复用槽位并挂入 `subs`；
    /// - 丢弃依赖：从双向链摘除、立即归还 `free`，并触发 `on_removed(dep)` 回调。
    /// - 每次出现 `SubtreeStructure` 边（包括快路径复用）均触发 `on_kept_or_added(dep)`。
    pub(crate) fn replace_deps<S, FAdd, FRem>(
        &mut self,
        sub: u32,
        mut deps_head: u32,
        new_deps: &[(CompactDep, u64)],
        store: &mut S,
        mut on_kept_or_added: FAdd,
        mut on_removed: FRem,
    ) -> u32
    where
        S: SubsHeadStore,
        FAdd: FnMut(CompactDep, bool),
        FRem: FnMut(CompactDep),
    {
        // 找到旧链尾，供尾插使用（对空链为 LINK_NONE）。
        let mut deps_tail = LINK_NONE;
        {
            let mut walk = deps_head;
            while walk != LINK_NONE {
                deps_tail = walk;
                walk = self.links[walk as usize].next_dep;
            }
        }

        let mut cursor = deps_head;
        for &(dep, seen_version) in new_deps {
            if cursor != LINK_NONE && self.links[cursor as usize].dep == Some(dep) {
                // 最热快路径：顺序与依赖完全一致，仅原地刷新 seen_version。
                self.links[cursor as usize].seen_version = seen_version;
                cursor = self.links[cursor as usize].next_dep;
                on_kept_or_added(dep, false);
                continue;
            }

            // 在未消费后缀 [cursor..] 中查找是否只是发生换序或前插。
            let mut found = LINK_NONE;
            if cursor != LINK_NONE {
                let mut probe = self.links[cursor as usize].next_dep;
                while probe != LINK_NONE {
                    if self.links[probe as usize].dep == Some(dep) {
                        found = probe;
                        break;
                    }
                    probe = self.links[probe as usize].next_dep;
                }
            }

            if found != LINK_NONE {
                // 换序复用：从原位摘除并插到 cursor 前，反向 subs 链保持不动。
                self.links[found as usize].seen_version = seen_version;
                self.unlink_from_deps(&mut deps_head, &mut deps_tail, found);
                self.insert_dep_before(&mut deps_head, &mut deps_tail, found, cursor);
                on_kept_or_added(dep, false);
            } else {
                // 新增依赖：分配槽位并同时挂入 dep 链（cursor 前）与反向 subs 链。
                let link = self.alloc_slot(dep, sub, seen_version);
                self.link_into_subs(link, dep, store);
                self.insert_dep_before(&mut deps_head, &mut deps_tail, link, cursor);
                on_kept_or_added(dep, true);
            }
        }

        // [cursor..] 全部为本轮不再读取的旧依赖：双向摘除并归还空闲表。
        let mut stale = cursor;
        while stale != LINK_NONE {
            let next = self.links[stale as usize].next_dep;
            let dep = self.links[stale as usize]
                .dep
                .expect("live link always carries a dep");
            self.unlink_from_deps(&mut deps_head, &mut deps_tail, stale);
            self.unlink_from_subs(stale, dep, store);
            self.free_slot(stale);
            on_removed(dep);
            stale = next;
        }

        deps_head
    }

    /// 释放整个 Memo 时以 $O(\text{deg})$ 摘除其全部依赖边。
    pub(crate) fn clear_memo_deps<S, FRem>(
        &mut self,
        deps_head: u32,
        store: &mut S,
        mut on_removed: FRem,
    ) where
        S: SubsHeadStore,
        FRem: FnMut(CompactDep),
    {
        let mut curr = deps_head;
        while curr != LINK_NONE {
            let next = self.links[curr as usize].next_dep;
            let dep = self.links[curr as usize]
                .dep
                .expect("live link always carries a dep");
            self.unlink_from_subs(curr, dep, store);
            self.free_slot(curr);
            on_removed(dep);
            curr = next;
        }
    }

    /// 释放某个依赖源时，摘除指向它的全部反向订阅边并同步维护每个订阅者 Memo 的 `deps_head`。
    ///
    /// 当被摘除的边恰好是订阅者 `sub` 的首条依赖（`prev_dep == LINK_NONE`）时，调用
    /// `replace_head_if_eq(sub, old_head, next_dep)` 原子更新其链头。
    pub(crate) fn unlink_all_subscribers<S, F>(
        &mut self,
        dep: CompactDep,
        store: &mut S,
        mut replace_head_if_eq: F,
    ) where
        S: SubsHeadStore,
        F: FnMut(u32, u32, u32),
    {
        let mut curr = store.subs_head(dep);
        store.set_subs_head(dep, LINK_NONE);
        while curr != LINK_NONE {
            let next = self.links[curr as usize].next_sub;
            let sub = self.links[curr as usize].sub;
            let prev_dep = self.links[curr as usize].prev_dep;
            let next_dep = self.links[curr as usize].next_dep;
            if prev_dep != LINK_NONE {
                self.links[prev_dep as usize].next_dep = next_dep;
            } else {
                replace_head_if_eq(sub, curr, next_dep);
            }
            if next_dep != LINK_NONE {
                self.links[next_dep as usize].prev_dep = prev_dep;
            }
            self.free_slot(curr);
            curr = next;
        }
    }

    /// 仅统计 `sub` 的依赖条数（诊断与测试使用）。
    pub(crate) fn dep_len(&self, mut head: u32) -> usize {
        let mut count = 0;
        while head != LINK_NONE {
            count += 1;
            head = self.links[head as usize].next_dep;
        }
        count
    }

    /// 按依赖顺序迭代 `sub` 的 `(dep, seen_version)`。
    pub(crate) fn iter_deps(&self, head: u32) -> DepIter<'_> {
        DepIter {
            arena: self,
            curr: head,
        }
    }

    /// 迭代 `dep` 的全部订阅者 Memo ID。
    pub(crate) fn iter_subs(&self, head: u32) -> SubIter<'_> {
        SubIter {
            arena: self,
            curr: head,
        }
    }
}

pub(crate) struct DepIter<'a> {
    arena: &'a LinkArena,
    curr: u32,
}

impl Iterator for DepIter<'_> {
    type Item = (CompactDep, u64);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.curr == LINK_NONE {
            return None;
        }
        let link = &self.arena.links[self.curr as usize];
        self.curr = link.next_dep;
        Some((link.dep.expect("live link dep"), link.seen_version))
    }
}

pub(crate) struct SubIter<'a> {
    arena: &'a LinkArena,
    curr: u32,
}

impl Iterator for SubIter<'_> {
    type Item = u32;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.curr == LINK_NONE {
            return None;
        }
        let link = &self.arena.links[self.curr as usize];
        self.curr = link.next_sub;
        Some(link.sub)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reactive::{FxHashMap, fx_map};

    struct MapStore(FxHashMap<CompactDep, u32>);

    impl MapStore {
        fn new() -> Self {
            Self(fx_map())
        }
    }

    impl SubsHeadStore for MapStore {
        fn subs_head(&self, dep: CompactDep) -> u32 {
            self.0.get(&dep).copied().unwrap_or(LINK_NONE)
        }

        fn set_subs_head(&mut self, dep: CompactDep, head: u32) {
            if head == LINK_NONE {
                self.0.remove(&dep);
            } else {
                self.0.insert(dep, head);
            }
        }
    }

    #[test]
    fn steady_state_reorder_and_oscillation_keep_peak_storage_at_three() {
        let mut arena = LinkArena::new();
        let mut store = MapStore::new();
        let a = CompactDep::signal(0);
        let b = CompactDep::signal(1);
        let c = CompactDep::signal(2);
        let mut head = LINK_NONE;

        let mut subtree_hits = 0usize;
        let mut removed = Vec::new();
        head = arena.replace_deps(
            10,
            head,
            &[(a, 1), (b, 2)],
            &mut store,
            |_, _| {},
            |d| removed.push(d),
        );
        assert_eq!(arena.live_entries(), 2);
        assert_eq!(arena.storage_len(), 2);
        assert!(removed.is_empty());

        // 稳态原序更新 seen_version：零新槽位。
        head = arena.replace_deps(10, head, &[(a, 5), (b, 9)], &mut store, |_, _| {}, |_| {});
        assert_eq!(arena.storage_len(), 2);
        let deps: Vec<_> = arena.iter_deps(head).collect();
        assert_eq!(deps, vec![(a, 5), (b, 9)]);

        // 扩到 3 项，然后换序，再缩回 2 项振荡：峰值严格等于 3。
        head = arena.replace_deps(
            10,
            head,
            &[(a, 5), (b, 9), (c, 1)],
            &mut store,
            |_, _| {},
            |_| {},
        );
        assert_eq!(arena.live_entries(), 3);
        assert_eq!(arena.storage_len(), 3);

        head = arena.replace_deps(
            10,
            head,
            &[(c, 2), (a, 6), (b, 10)],
            &mut store,
            |_, _| {},
            |_| {},
        );
        assert_eq!(arena.storage_len(), 3);
        assert_eq!(
            arena.iter_deps(head).collect::<Vec<_>>(),
            vec![(c, 2), (a, 6), (b, 10)]
        );
        assert_eq!(
            arena.iter_subs(store.subs_head(a)).collect::<Vec<_>>(),
            vec![10]
        );

        for _ in 0..5 {
            head = arena.replace_deps(
                10,
                head,
                &[(a, 7), (b, 11)],
                &mut store,
                |_, _| {},
                |d| removed.push(d),
            );
            assert_eq!(arena.live_entries(), 2);
            assert_eq!(arena.storage_len(), 3);
            assert_eq!(store.subs_head(c), LINK_NONE);

            head = arena.replace_deps(
                10,
                head,
                &[(a, 8), (b, 12), (c, 3)],
                &mut store,
                |_, _| {},
                |_| {},
            );
            assert_eq!(arena.live_entries(), 3);
            assert_eq!(arena.storage_len(), 3);
        }

        // SubtreeStructure 快路径复用时也必须触发回调钩子。
        let sub = CompactDep::subtree_structure(4);
        head = arena.replace_deps(
            10,
            head,
            &[(sub, 1)],
            &mut store,
            |d, added| {
                if d == sub && added {
                    subtree_hits += 1;
                }
            },
            |_| {},
        );
        head = arena.replace_deps(
            10,
            head,
            &[(sub, 2)],
            &mut store,
            |d, added| {
                if d == sub && !added {
                    subtree_hits += 1;
                }
            },
            |_| {},
        );
        assert_eq!(subtree_hits, 2);

        // 释放来源时精确摘除订阅者链头。
        let mut heads = [LINK_NONE; 16];
        heads[10] = head;
        arena.unlink_all_subscribers(sub, &mut store, |m, old, next| {
            if heads[m as usize] == old {
                heads[m as usize] = next;
            }
        });
        assert_eq!(heads[10], LINK_NONE);
        assert_eq!(arena.live_entries(), 0);
    }
}
