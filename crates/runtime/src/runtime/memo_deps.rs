//! memo 依赖列表的扁平 arena。
//!
//! 依赖条目不再内联在 `MemoCell`：每个 memo 槽持有 24-bit 列表句柄，
//! 条目连续存放在本 arena。重算整体替换列表：旧区间先归还，再按新长度
//! 复用同尺寸区间或追加；依赖集合稳定时存储不随重算历史增长。空列表
//! 不占条目。
//!
//! 区间按容量分桶复用，`retain`（来源释放时删边）只缩短存活长度、不改变
//! 区间容量，之后整体替换再归还整个区间。每个存活列表持有互不重叠的
//! 区间；归还的区间先进入桶、再次分配时从桶中取走，所以两个列表不会
//! 别名同一段条目。句柄 0 保留给“无列表”的哨兵：memo 释放后槽位改回
//! 哨兵，即使列表 id 已被新 memo 复用，旧槽位也不会读到新列表。

use std::collections::BTreeMap;

use crate::context::DepKey;

/// 列表 id 的可用位宽；与 `MemoCell` 里打包的 24-bit 句柄一致。
pub(crate) const LIST_BITS: u32 = 24;

/// 指向空闲列表的哨兵；不占用条目，也不在 free list 中。
pub(crate) const EMPTY_LIST: u32 = 0;

/// 依赖列表的数量上限；句柄为 24-bit，超出即拒绝分配。
const LIST_LIMIT: usize = 1 << LIST_BITS;

/// memo 槽的 24-bit 依赖列表句柄与 8-bit 热标志。
///
/// 依赖条目在 [`crate::runtime::memo_deps::MemoDepsArena`] 中连续存放；
/// 内联容器（`Vec` 头至少 24 B）会让槽位超过 48 B 预算。标志与句柄打包
/// 在同一个 word，避免为 `generation` 之外的字段再付对齐填充。
///
/// 列表 id 0 保留给已释放槽位：释放时槽位改回哨兵，即使该 id 已被新
/// memo 复用，旧槽位也不会读到新列表。
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct MemoSlotWord(u32);

impl MemoSlotWord {
    const LIST_MASK: u32 = (1 << LIST_BITS) - 1;
    const DIRTY: u32 = 1 << LIST_BITS;
    const COMPUTING: u32 = 1 << (LIST_BITS + 1);
    const DISPOSED: u32 = 1 << (LIST_BITS + 2);
    const CYCLE: u32 = 1 << (LIST_BITS + 3);
    const POISONED: u32 = 1 << (LIST_BITS + 4);
    const IN_DIRTY_QUEUE: u32 = 1 << (LIST_BITS + 5);
    const RECOVERING_POISON: u32 = 1 << (LIST_BITS + 6);

    /// 新槽位：绑定列表句柄并标脏；首次读取触发重算。
    pub(crate) fn new(list: u32) -> Self {
        debug_assert!(list < (1 << LIST_BITS));
        Self(list | Self::DIRTY)
    }

    /// 依赖列表句柄；0 表示槽位已释放。
    pub(crate) const fn list(self) -> u32 {
        self.0 & Self::LIST_MASK
    }

    /// 释放时把句柄改回哨兵；旧列表随后归还 arena。
    pub(crate) fn set_list(&mut self, list: u32) {
        debug_assert!(list <= Self::LIST_MASK);
        self.0 = (self.0 & !Self::LIST_MASK) | list;
    }

    pub(crate) const fn dirty(self) -> bool {
        self.0 & Self::DIRTY != 0
    }

    pub(crate) fn set_dirty(&mut self, value: bool) {
        self.set_flag(Self::DIRTY, value);
    }

    pub(crate) const fn computing(self) -> bool {
        self.0 & Self::COMPUTING != 0
    }

    pub(crate) fn set_computing(&mut self, value: bool) {
        self.set_flag(Self::COMPUTING, value);
    }

    pub(crate) const fn disposed(self) -> bool {
        self.0 & Self::DISPOSED != 0
    }

    pub(crate) fn set_disposed(&mut self, value: bool) {
        self.set_flag(Self::DISPOSED, value);
    }

    /// 上一次中止由 memo 环触发；绑定读取据此报告 `GraphCycle` 而不是
    /// 泛化的 `ComputedPanicked`。
    pub(crate) const fn cycle(self) -> bool {
        self.0 & Self::CYCLE != 0
    }

    pub(crate) fn set_cycle(&mut self, value: bool) {
        self.set_flag(Self::CYCLE, value);
    }

    /// compute panic 后置位；诊断文本在 runtime 的毒化表里。
    pub(crate) const fn poisoned(self) -> bool {
        self.0 & Self::POISONED != 0
    }

    pub(crate) fn set_poisoned(&mut self, value: bool) {
        self.set_flag(Self::POISONED, value);
    }

    /// 该 memo ID 当前是否已入队 `State::dirty_memos`，用于杜绝重复入队。
    pub(crate) const fn in_dirty_queue(self) -> bool {
        self.0 & Self::IN_DIRTY_QUEUE != 0
    }

    pub(crate) fn set_in_dirty_queue(&mut self, value: bool) {
        self.set_flag(Self::IN_DIRTY_QUEUE, value);
    }

    /// 上游失效清除了毒化位后置位，待下次成功 `finish_memo` 时传播恢复通知（即使恢复值与旧缓存相等）。
    pub(crate) const fn recovering_poison(self) -> bool {
        self.0 & Self::RECOVERING_POISON != 0
    }

    pub(crate) fn set_recovering_poison(&mut self, value: bool) {
        self.set_flag(Self::RECOVERING_POISON, value);
    }

    fn set_flag(&mut self, mask: u32, value: bool) {
        if value {
            self.0 |= mask;
        } else {
            self.0 &= !mask;
        }
    }
}

/// 一个列表占用的条目区间。
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct DepRange {
    /// `entries` 中的起始下标。
    start: u32,
    /// 存活的条目数。
    len: u32,
    /// 区间总长；`retain` 缩短 `len` 后仍保留原容量。
    cap: u32,
}

/// memo 依赖条目的连续存储与列表句柄分配器。
pub(crate) struct MemoDepsArena {
    entries: Vec<DepKey>,
    /// 按列表 id 索引的区间；下标 0 是永不分配的哨兵。
    ranges: Vec<DepRange>,
    free_lists: Vec<u32>,
    /// 归还的区间按容量分桶；同容量的下一次分配复用它。
    free_ranges: BTreeMap<u32, Vec<u32>>,
}

impl MemoDepsArena {
    pub(crate) fn new() -> Self {
        Self {
            entries: Vec::new(),
            ranges: vec![DepRange::default()],
            free_lists: Vec::new(),
            free_ranges: BTreeMap::new(),
        }
    }

    /// 分配一个空列表句柄；已归还的列表 id 优先复用。
    pub(crate) fn alloc(&mut self) -> u32 {
        if let Some(id) = self.free_lists.pop() {
            debug_assert_eq!(self.ranges[id as usize], DepRange::default());
            return id;
        }
        let id = u32::try_from(self.ranges.len()).expect("memo dependency arena exhausted");
        assert!(
            (id as usize) < LIST_LIMIT,
            "memo dependency arena exhausted"
        );
        self.ranges.push(DepRange::default());
        id
    }

    /// 归还一个列表：条目区间进入 free list，句柄可再次分配。
    ///
    /// 已释放槽位持有哨兵；重复归还按无操作处理，避免把 0 放进 free list。
    pub(crate) fn release(&mut self, id: u32) {
        if id == EMPTY_LIST {
            return;
        }
        let range = std::mem::take(&mut self.ranges[id as usize]);
        self.push_free(range);
        self.free_lists.push(id);
    }

    /// 用 `deps` 整体替换列表内容。
    ///
    /// 先归还旧区间再取新区间：依赖集合不变时容量相同，新区间命中刚归还
    /// 的同一段，存储不增长。
    pub(crate) fn replace(&mut self, id: u32, deps: &[DepKey]) {
        debug_assert_ne!(id, EMPTY_LIST, "the sentinel list is never replaced");
        let len = u32::try_from(deps.len()).expect("memo dependency list fits u32");
        let old = std::mem::take(&mut self.ranges[id as usize]);
        self.push_free(old);
        let start = match self.take_free(len) {
            Some(start) => {
                let start_index = start as usize;
                self.entries[start_index..start_index + deps.len()].copy_from_slice(deps);
                start
            }
            None => {
                let start =
                    u32::try_from(self.entries.len()).expect("memo dependency storage exhausted");
                self.entries.extend_from_slice(deps);
                start
            }
        };
        self.ranges[id as usize] = DepRange {
            start,
            len,
            cap: len,
        };
    }

    /// 原地保留满足条件的条目；容量不变，句柄仍然有效。
    pub(crate) fn retain(&mut self, id: u32, keep: impl Fn(&DepKey) -> bool) {
        let range = self.ranges[id as usize];
        if range.len == 0 {
            return;
        }
        let start = range.start as usize;
        let end = start + range.len as usize;
        let slice = &mut self.entries[start..end];
        let mut write = 0;
        for read in 0..slice.len() {
            let entry = slice[read];
            if keep(&entry) {
                slice[write] = entry;
                write += 1;
            }
        }
        self.ranges[id as usize].len = write as u32;
    }

    /// 列表中的存活条目。
    pub(crate) fn slice(&self, id: u32) -> &[DepKey] {
        let range = self.ranges[id as usize];
        let start = range.start as usize;
        &self.entries[start..start + range.len as usize]
    }

    /// 按下标读取一个存活条目；用于在修改反向表时避免持有切片借词。
    pub(crate) fn entry(&self, id: u32, index: usize) -> DepKey {
        let range = self.ranges[id as usize];
        debug_assert!(index < range.len as usize, "memo dependency index");
        self.entries[range.start as usize + index]
    }

    /// 列表的存活条目数。
    pub(crate) fn len(&self, id: u32) -> usize {
        self.ranges[id as usize].len as usize
    }

    fn push_free(&mut self, range: DepRange) {
        if range.cap == 0 {
            return;
        }
        self.free_ranges
            .entry(range.cap)
            .or_default()
            .push(range.start);
    }

    fn take_free(&mut self, cap: u32) -> Option<u32> {
        self.free_ranges.get_mut(&cap)?.pop()
    }

    /// 所有列表的存活条目总数。
    pub(crate) fn live_entries(&self) -> usize {
        self.ranges
            .iter()
            .map(|range| range.len as usize)
            .sum::<usize>()
    }

    /// 条目存储长度；包含已归还但尚未复用的区间。
    pub(crate) fn storage_len(&self) -> usize {
        self.entries.len()
    }

    /// 条目容量对应的字节数。
    pub(crate) fn storage_bytes(&self) -> usize {
        self.entries.capacity() * std::mem::size_of::<DepKey>()
    }

    /// 一个列表占用的区间容量字节；内存报告按 live memo 归集。
    pub(crate) fn list_bytes(&self, id: u32) -> usize {
        self.ranges[id as usize].cap as usize * std::mem::size_of::<DepKey>()
    }

    /// 区间表长度（含哨兵）；用于存储报告与测试。
    #[cfg(test)]
    pub(crate) fn list_slots(&self) -> usize {
        self.ranges.len()
    }
}

#[cfg(test)]
mod tests {
    use super::{EMPTY_LIST, MemoDepsArena};
    use crate::context::DepKey;

    #[test]
    fn a_new_list_is_empty_and_takes_no_entries() {
        let mut arena = MemoDepsArena::new();
        let list = arena.alloc();
        assert_ne!(list, EMPTY_LIST);
        assert_eq!(arena.len(list), 0);
        assert_eq!(arena.live_entries(), 0);
        assert_eq!(arena.storage_len(), 0);
        assert_eq!(arena.slice(list), &[]);
        assert_eq!(arena.slice(EMPTY_LIST), &[]);
        assert_eq!(arena.list_slots(), 2, "the sentinel plus one list");
    }

    #[test]
    fn replace_keeps_order_and_reuses_the_same_range_for_equal_sizes() {
        let mut arena = MemoDepsArena::new();
        let list = arena.alloc();
        let a = DepKey::Signal(1);
        let b = DepKey::Signal(2);
        arena.replace(list, &[a, b]);
        assert_eq!(arena.slice(list), &[a, b]);
        assert_eq!(arena.storage_len(), 2);

        // 顺序变化是整体替换：内容与顺序都生效，但存储不增长。
        arena.replace(list, &[b, a]);
        assert_eq!(arena.slice(list), &[b, a]);
        assert_eq!(arena.storage_len(), 2);
        assert_eq!(arena.live_entries(), 2);
    }

    #[test]
    fn shrink_retain_and_clear_do_not_leak_entries() {
        let mut arena = MemoDepsArena::new();
        let list = arena.alloc();
        let a = DepKey::Signal(1);
        let b = DepKey::Signal(2);
        arena.replace(list, &[a, b]);
        arena.retain(list, |dep| *dep != a);
        assert_eq!(arena.slice(list), &[b]);
        assert_eq!(arena.live_entries(), 1);
        assert_eq!(arena.storage_len(), 2, "retain keeps the range capacity");

        // 清空后重新装回同容量：复用归还的区间，不追加。
        arena.replace(list, &[]);
        assert_eq!(arena.slice(list), &[]);
        assert_eq!(arena.storage_len(), 2);
        arena.replace(list, &[a, b]);
        assert_eq!(arena.slice(list), &[a, b]);
        assert_eq!(arena.storage_len(), 2);
    }

    #[test]
    fn released_lists_are_reused_without_aliasing() {
        let mut arena = MemoDepsArena::new();
        let first = arena.alloc();
        let second = arena.alloc();
        arena.replace(first, &[DepKey::Signal(1)]);
        arena.replace(second, &[DepKey::Signal(2)]);

        arena.release(first);
        assert_eq!(arena.slice(first), &[], "a released handle reads empty");
        let third = arena.alloc();
        assert_eq!(third, first, "the released list id is reused");
        arena.replace(third, &[DepKey::Signal(3)]);

        assert_eq!(arena.slice(second), &[DepKey::Signal(2)]);
        assert_eq!(arena.slice(third), &[DepKey::Signal(3)]);
        assert_eq!(arena.live_entries(), 2);
        assert_eq!(
            arena.storage_len(),
            2,
            "the freed range serves the new list"
        );
    }

    #[test]
    fn entry_reads_round_trip_every_dependency_kind() {
        let mut arena = MemoDepsArena::new();
        let list = arena.alloc();
        let deps = [
            DepKey::Appearance,
            DepKey::Signal(7),
            DepKey::Memo(9),
            DepKey::Rows(1),
        ];
        arena.replace(list, &deps);
        for (index, expected) in deps.iter().enumerate() {
            assert_eq!(arena.entry(list, index), *expected);
        }
    }
}
