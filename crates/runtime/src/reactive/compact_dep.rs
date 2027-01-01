//! 4 B `CompactDep`、16 B `CompactFieldKey`、32 B 惰性 `FieldDepEntry` 与投影驻留表。
//!
//! 将旧 40 B `DepKey` 压缩至 4 B（10× 降幅），字段观察槽仅在存在订阅、绑定消费者或
//! 编辑器消费者时真惰性驻留，避免未观察行膨胀 `write_epochs` 与 `field_writes`。

use std::num::NonZeroU32;

use zenui_core::model::{FilterId, RowId, StoreId};

use super::{COMPACT_DEP_ID_LIMIT, CONSUMER_NONE, FxHashMap, LINK_NONE, fx_map};
use crate::node::FieldKey;
use crate::signal::REJECTED_SOURCE;

const TAG_SHIFT: u32 = 29;
const INDEX_MASK: u32 = (1 << TAG_SHIFT) - 1;

const TAG_SIGNAL: u32 = 1;
const TAG_MEMO: u32 = 2;
const TAG_FIELD: u32 = 3;
const TAG_SUBTREE: u32 = 4;
const TAG_PROJECTION: u32 = 5;
const TAG_FILTER: u32 = 6;
const TAG_APPEARANCE: u32 = 7;

/// 4 B 紧凑依赖键（`Option<CompactDep>` 同为 4 B）。
///
/// 高 3 位保存源类别（`1..=7`，保证非零），低 29 位保存同类紧凑索引；
/// 哨兵 `REJECTED_SOURCE` 必须在构造前拦截，不得进入依赖图。
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(crate) struct CompactDep(NonZeroU32);

/// 解包后的紧凑依赖分类。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum CompactDepKind {
    Signal(u32),
    Memo(u32),
    Field(u32),
    SubtreeStructure(u32),
    Projection(u32),
    Filter(u32),
    Appearance,
}

impl CompactDep {
    #[inline]
    fn encode(tag: u32, index: u32) -> Self {
        debug_assert!((1..=7).contains(&tag));
        assert!(
            index < COMPACT_DEP_ID_LIMIT,
            "CompactDep index {index} exceeds 29-bit limit ({COMPACT_DEP_ID_LIMIT})"
        );
        let raw = (tag << TAG_SHIFT) | index;
        Self(NonZeroU32::new(raw).expect("non-zero tag guarantees NonZeroU32"))
    }

    #[inline]
    pub(crate) fn signal(id: u32) -> Self {
        assert_ne!(id, REJECTED_SOURCE, "REJECTED_SOURCE must never be encoded");
        Self::encode(TAG_SIGNAL, id)
    }

    #[inline]
    pub(crate) fn memo(id: u32) -> Self {
        assert_ne!(id, REJECTED_SOURCE, "REJECTED_SOURCE must never be encoded");
        Self::encode(TAG_MEMO, id)
    }

    #[inline]
    pub(crate) fn field(field_dep_id: u32) -> Self {
        Self::encode(TAG_FIELD, field_dep_id)
    }

    #[inline]
    pub(crate) fn subtree_structure(slot: u32) -> Self {
        Self::encode(TAG_SUBTREE, slot)
    }

    #[inline]
    pub(crate) fn projection(proj_id: u32) -> Self {
        Self::encode(TAG_PROJECTION, proj_id)
    }

    #[inline]
    pub(crate) fn filter(filter_dep_id: u32) -> Self {
        Self::encode(TAG_FILTER, filter_dep_id)
    }

    #[inline]
    pub(crate) const fn appearance() -> Self {
        Self(NonZeroU32::new(TAG_APPEARANCE << TAG_SHIFT).expect("non-zero"))
    }

    #[inline]
    pub(crate) const fn tag(self) -> u32 {
        self.0.get() >> TAG_SHIFT
    }

    #[inline]
    pub(crate) const fn index(self) -> u32 {
        self.0.get() & INDEX_MASK
    }

    #[inline]
    pub(crate) const fn kind(self) -> CompactDepKind {
        let index = self.index();
        match self.tag() {
            TAG_SIGNAL => CompactDepKind::Signal(index),
            TAG_MEMO => CompactDepKind::Memo(index),
            TAG_FIELD => CompactDepKind::Field(index),
            TAG_SUBTREE => CompactDepKind::SubtreeStructure(index),
            TAG_PROJECTION => CompactDepKind::Projection(index),
            TAG_FILTER => CompactDepKind::Filter(index),
            _ => CompactDepKind::Appearance,
        }
    }

    #[inline]
    pub(crate) const fn as_memo(self) -> Option<u32> {
        if self.tag() == TAG_MEMO {
            Some(self.index())
        } else {
            None
        }
    }

    #[inline]
    pub(crate) const fn as_field(self) -> Option<u32> {
        if self.tag() == TAG_FIELD {
            Some(self.index())
        } else {
            None
        }
    }

    #[inline]
    pub(crate) const fn as_subtree(self) -> Option<u32> {
        if self.tag() == TAG_SUBTREE {
            Some(self.index())
        } else {
            None
        }
    }

    #[inline]
    pub(crate) const fn as_filter(self) -> Option<u32> {
        if self.tag() == TAG_FILTER {
            Some(self.index())
        } else {
            None
        }
    }
}

const FIELD_KIND_ROW: u8 = 0;
const FIELD_KIND_MISSING_NONE: u8 = 1;

/// 16 B 紧凑字段键：覆盖常规 `RowId` 行字段与无身份缺失行，零哈希碰撞。
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct CompactFieldKey {
    pub(crate) store: u32,
    pub(crate) id_lo: u32,
    pub(crate) id_hi: u32,
    pub(crate) field: u16,
    pub(crate) kind: u8,
    pub(crate) _pad: u8,
}

impl CompactFieldKey {
    #[inline]
    pub(crate) const fn from_field_key(key: FieldKey) -> Self {
        let store = key.store.index();
        let field = key.field.index();
        match key.row {
            Some(row) => Self {
                store,
                id_lo: row.slot(),
                id_hi: row.generation().raw(),
                field,
                kind: FIELD_KIND_ROW,
                _pad: 0,
            },
            None => Self {
                store,
                id_lo: 0,
                id_hi: 0,
                field,
                kind: FIELD_KIND_MISSING_NONE,
                _pad: 0,
            },
        }
    }

    #[inline]
    pub(crate) const fn row_parts(self) -> Option<(u32, u32)> {
        if self.kind == FIELD_KIND_ROW {
            Some((self.id_lo, self.id_hi))
        } else {
            None
        }
    }
}

const SUBS_HEAD_MASK: u32 = (1 << 24) - 1;
const FLAG_OCCUPIED: u32 = 1 << 24;
const FLAG_HAS_EDITOR: u32 = 1 << 25;
const FLAG_BUMPED: u32 = 1 << 26;

/// 32 B 惰性驻留字段依赖槽。
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct FieldDepEntry {
    /// 单调递增的值变化版本（永不归 0），同时用于 `Link32::seen_version` 与 `ReadSlot::change_epoch`。
    pub(crate) version: u64,
    pub(crate) key: CompactFieldKey,
    /// bits 0..24: `subs_head` (`Link32`)，bit 24: `occupied`，bit 25: `has_editor_consumer`。
    pub(crate) subs_and_flags: u32,
    /// 该字段的普通绑定/结构消费者链表头（`ConsumerLink`）。
    pub(crate) consumers_head: u32,
}

impl FieldDepEntry {
    const fn vacant() -> Self {
        Self {
            version: 0,
            key: CompactFieldKey {
                store: 0,
                id_lo: 0,
                id_hi: 0,
                field: 0,
                kind: FIELD_KIND_MISSING_NONE,
                _pad: 0,
            },
            subs_and_flags: 0,
            consumers_head: CONSUMER_NONE,
        }
    }

    #[inline]
    pub(crate) const fn is_occupied(&self) -> bool {
        (self.subs_and_flags & FLAG_OCCUPIED) != 0
    }

    #[inline]
    pub(crate) const fn subs_head(&self) -> u32 {
        self.subs_and_flags & SUBS_HEAD_MASK
    }

    #[inline]
    pub(crate) fn set_subs_head(&mut self, head: u32) {
        debug_assert!(head < super::LINK_LIMIT);
        self.subs_and_flags = (self.subs_and_flags & !SUBS_HEAD_MASK) | (head & SUBS_HEAD_MASK);
    }

    #[inline]
    pub(crate) const fn has_editor_consumer(&self) -> bool {
        (self.subs_and_flags & FLAG_HAS_EDITOR) != 0
    }

    #[inline]
    pub(crate) fn set_has_editor_consumer(&mut self, has: bool) {
        if has {
            self.subs_and_flags |= FLAG_HAS_EDITOR;
        } else {
            self.subs_and_flags &= !FLAG_HAS_EDITOR;
        }
    }

    #[inline]
    pub(crate) const fn is_bumped(&self) -> bool {
        (self.subs_and_flags & FLAG_BUMPED) != 0
    }

    #[inline]
    pub(crate) fn set_bumped(&mut self, bumped: bool) {
        if bumped {
            self.subs_and_flags |= FLAG_BUMPED;
        } else {
            self.subs_and_flags &= !FLAG_BUMPED;
        }
    }
}

/// 真惰性字段依赖驻留表：仅对已存在观察者的字段分配槽位，并按 `RowId` 建反查索引以支持
/// $O(\text{观察字段数})$ 精准行清理。
pub(crate) struct FieldDepTable {
    entries: Vec<FieldDepEntry>,
    free: Vec<u32>,
    by_key: FxHashMap<CompactFieldKey, u32>,
    /// `(row.slot(), row.generation().raw()) -> 驻留中的 FieldDepId 列表`。
    by_row: FxHashMap<(u32, u32), Vec<u32>>,
    /// 稀疏字段写尝试代数（仅记录存在编辑器消费者或事务写尝试的字段）。
    write_attempts: FxHashMap<u32, u64>,
    /// 单调递增全局字段版本号（从 1 开始永不归零，避免回收复用 ABA）。
    next_dep_version: u64,
    live: usize,
}

impl FieldDepTable {
    pub(crate) fn new() -> Self {
        Self {
            entries: Vec::new(),
            free: Vec::new(),
            by_key: fx_map(),
            by_row: fx_map(),
            write_attempts: fx_map(),
            next_dep_version: 1,
            live: 0,
        }
    }

    #[inline]
    fn alloc_version(&mut self) -> u64 {
        let ver = self.next_dep_version;
        self.next_dep_version = self.next_dep_version.wrapping_add(1).max(1);
        ver
    }

    #[inline]
    pub(crate) fn lookup(&self, key: CompactFieldKey) -> Option<u32> {
        self.by_key.get(&key).copied()
    }

    #[inline]
    pub(crate) fn get(&self, id: u32) -> Option<&FieldDepEntry> {
        self.entries
            .get(id as usize)
            .filter(|entry| entry.is_occupied())
    }

    #[inline]
    pub(crate) fn get_mut(&mut self, id: u32) -> Option<&mut FieldDepEntry> {
        self.entries
            .get_mut(id as usize)
            .filter(|entry| entry.is_occupied())
    }

    /// 获取或驻留一个字段依赖槽；新驻留槽位分配单调非零版本以免疫槽位复用 ABA。
    pub(crate) fn intern(&mut self, key: CompactFieldKey) -> u32 {
        if let Some(&id) = self.by_key.get(&key) {
            return id;
        }
        let version = self.alloc_version();
        let id = if let Some(slot) = self.free.pop() {
            slot
        } else {
            let slot = u32::try_from(self.entries.len()).expect("field dep arena exhausted");
            assert!(
                slot < COMPACT_DEP_ID_LIMIT,
                "FieldDepId exceeds 29-bit CompactDep limit"
            );
            self.entries.push(FieldDepEntry::vacant());
            slot
        };
        self.entries[id as usize] = FieldDepEntry {
            version,
            key,
            subs_and_flags: FLAG_OCCUPIED | LINK_NONE,
            consumers_head: CONSUMER_NONE,
        };
        self.by_key.insert(key, id);
        if let Some(row_parts) = key.row_parts() {
            self.by_row.entry(row_parts).or_default().push(id);
        }
        self.live += 1;
        id
    }

    /// 直接按槽位推进版本。
    #[inline]
    pub(crate) fn bump_id(&mut self, id: u32) -> u64 {
        let ver = self.alloc_version();
        let entry = &mut self.entries[id as usize];
        entry.version = ver;
        entry.set_bumped(true);
        ver
    }

    /// 直接按已驻留槽位推进写尝试代数（用于删除行已观察字段的精准更新）。
    #[inline]
    pub(crate) fn bump_write_attempt_by_id(&mut self, id: u32) -> u64 {
        let entry = self.write_attempts.entry(id).or_insert(0);
        *entry = entry.wrapping_add(1);
        *entry
    }

    #[inline]
    pub(crate) fn version_of_key(&self, key: CompactFieldKey) -> u64 {
        self.by_key
            .get(&key)
            .map_or(0, |&id| self.entries[id as usize].version)
    }

    #[inline]
    pub(crate) fn version_of_id(&self, id: u32) -> u64 {
        self.entries
            .get(id as usize)
            .filter(|e| e.is_occupied())
            .map_or(0, |e| e.version)
    }

    #[inline]
    pub(crate) fn write_attempt_epoch(&self, key: CompactFieldKey) -> u64 {
        self.by_key
            .get(&key)
            .and_then(|id| self.write_attempts.get(id).copied())
            .unwrap_or(0)
    }

    /// 为指定键记录写尝试代数；若该键尚未驻留则按需驻留。
    #[cfg(test)]
    pub(crate) fn bump_write_attempt(&mut self, key: CompactFieldKey) -> (u32, u64) {
        let id = self.intern(key);
        let entry = self.write_attempts.entry(id).or_insert(0);
        *entry = entry.wrapping_add(1);
        (id, *entry)
    }

    /// 仅当该字段当前挂有编辑器消费者时推进写尝试代数（通用行 Store 等值写零分配路径）。
    pub(crate) fn bump_write_attempt_if_editor(&mut self, key: CompactFieldKey) -> Option<u32> {
        let id = *self.by_key.get(&key)?;
        if !self.entries[id as usize].has_editor_consumer() {
            return None;
        }
        let entry = self.write_attempts.entry(id).or_insert(0);
        *entry = entry.wrapping_add(1);
        Some(id)
    }

    /// 清理字段的写尝试代数（最后一个编辑器消费者卸载时调用）。
    #[inline]
    pub(crate) fn clear_write_attempt(&mut self, id: u32) {
        self.write_attempts.remove(&id);
    }

    /// 清理字段的写尝试代数，并在无剩余观察者时立即回收槽位。
    #[cfg(test)]
    pub(crate) fn clear_write_attempt_and_maybe_reclaim(&mut self, id: u32) {
        self.write_attempts.remove(&id);
        self.maybe_reclaim(id);
    }

    /// 仅当字段不再有任何订阅边、普通消费者、编辑器消费者且无残留写尝试代数时回收槽位。
    pub(crate) fn maybe_reclaim(&mut self, id: u32) -> bool {
        let Some(entry) = self.entries.get(id as usize) else {
            return false;
        };
        if !entry.is_occupied()
            || entry.subs_head() != LINK_NONE
            || entry.consumers_head != CONSUMER_NONE
            || entry.has_editor_consumer()
            || self.write_attempts.contains_key(&id)
        {
            return false;
        }
        let key = entry.key;
        self.entries[id as usize] = FieldDepEntry::vacant();
        self.by_key.remove(&key);
        if let Some(row_parts) = key.row_parts()
            && let Some(list) = self.by_row.get_mut(&row_parts)
        {
            list.retain(|&candidate| candidate != id);
            if list.is_empty() {
                self.by_row.remove(&row_parts);
            }
        }
        self.free.push(id);
        self.live -= 1;
        true
    }

    /// 返回指定 `RowId` 当前已驻留的全部 `FieldDepId`（用于删除行精准失效与清理）。
    pub(crate) fn observed_ids_for_row(&self, row: RowId) -> &[u32] {
        self.by_row
            .get(&(row.slot(), row.generation().raw()))
            .map_or(&[], Vec::as_slice)
    }

    /// 值阶段结束后清理删除行的写尝试记录与瞬态推进标记，并把候选回收槽位排入延迟队列。
    pub(crate) fn purge_rows_into(&mut self, rows: &[RowId], pending_reclaims: &mut Vec<u32>) {
        for &row in rows {
            let parts = (row.slot(), row.generation().raw());
            let Some(ids) = self.by_row.get(&parts).cloned() else {
                continue;
            };
            for id in ids {
                self.write_attempts.remove(&id);
                if let Some(entry) = self.entries.get_mut(id as usize)
                    && entry.is_occupied()
                {
                    entry.set_bumped(false);
                }
                pending_reclaims.push(id);
            }
        }
    }

    #[cfg(test)]
    #[inline]
    pub(crate) const fn live_entries(&self) -> usize {
        self.live
    }

    #[inline]
    pub(crate) fn write_attempt_entries(&self) -> usize {
        self.write_attempts.len()
    }

    /// 已推进过真实值版本的活跃字段条目数（供 `StorageReport::write_epoch_entries` 统计）。
    pub(crate) fn bumped_version_entries(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.is_occupied() && e.is_bumped())
            .count()
    }

    /// 拥有至少一条存活 memo 订阅边的字段条目数（供 `StorageReport` 统计）。
    pub(crate) fn active_dep_entries(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.is_occupied() && e.subs_head() != LINK_NONE)
            .count()
    }
}

/// 每 runtime 的 `StoreId -> ProjectionId` 驻留表，避免进程全局 `StoreId` 跨界 29-bit 索引。
pub(crate) struct ProjectionDepTable {
    by_store: FxHashMap<StoreId, u32>,
    versions: Vec<u64>,
    subs_heads: Vec<u32>,
    consumers_heads: Vec<u32>,
}

impl ProjectionDepTable {
    pub(crate) fn new() -> Self {
        Self {
            by_store: fx_map(),
            versions: Vec::new(),
            subs_heads: Vec::new(),
            consumers_heads: Vec::new(),
        }
    }

    pub(crate) fn intern(&mut self, store: StoreId) -> u32 {
        if let Some(&id) = self.by_store.get(&store) {
            return id;
        }
        let id = u32::try_from(self.versions.len()).expect("projection dep arena exhausted");
        assert!(
            id < COMPACT_DEP_ID_LIMIT,
            "Projection id exceeds 29-bit CompactDep limit"
        );
        self.versions.push(1);
        self.subs_heads.push(LINK_NONE);
        self.consumers_heads.push(CONSUMER_NONE);
        self.by_store.insert(store, id);
        id
    }

    #[inline]
    pub(crate) fn lookup(&self, store: StoreId) -> Option<u32> {
        self.by_store.get(&store).copied()
    }

    #[inline]
    pub(crate) fn bump(&mut self, id: u32) -> u64 {
        let slot = &mut self.versions[id as usize];
        *slot = slot.wrapping_add(1).max(1);
        *slot
    }

    #[inline]
    pub(crate) fn version(&self, id: u32) -> u64 {
        self.versions.get(id as usize).copied().unwrap_or(0)
    }

    #[inline]
    pub(crate) fn subs_head(&self, id: u32) -> u32 {
        self.subs_heads
            .get(id as usize)
            .copied()
            .unwrap_or(LINK_NONE)
    }

    #[inline]
    pub(crate) fn set_subs_head(&mut self, id: u32, head: u32) {
        self.subs_heads[id as usize] = head;
    }

    #[inline]
    pub(crate) fn consumers_head(&self, id: u32) -> u32 {
        self.consumers_heads
            .get(id as usize)
            .copied()
            .unwrap_or(CONSUMER_NONE)
    }

    #[inline]
    pub(crate) fn set_consumers_head(&mut self, id: u32, head: u32) {
        self.consumers_heads[id as usize] = head;
    }

    pub(crate) fn active_dep_entries(&self) -> usize {
        self.subs_heads
            .iter()
            .filter(|&&head| head != LINK_NONE)
            .count()
    }
}

const FILTER_FLAG_OCCUPIED: u8 = 1 << 0;
const FILTER_FLAG_HAS_EDITOR: u8 = 1 << 1;
const FILTER_FLAG_BUMPED: u8 = 1 << 2;

#[derive(Clone, Copy, Debug)]
struct FilterDepEntry {
    version: u64,
    store: StoreId,
    subs_head: u32,
    consumers_head: u32,
    filter: FilterId,
    flags: u8,
}

/// 每 runtime 的 `(StoreId, FilterId) -> FilterDepId` 通用过滤依赖驻留表。
///
/// 替代旧 Todo 专用的 3 槽硬编码 `rows_*` 数组，支持任意通用 `RowStore<R>` 的
/// 精确 per-filter 失效、独立单调版本域（杜绝槽位复用版本碰撞）以及静默点/死 Store 回收。
pub(crate) struct FilterDepTable {
    by_key: FxHashMap<(StoreId, FilterId), u32>,
    by_store: FxHashMap<StoreId, Vec<u32>>,
    entries: Vec<FilterDepEntry>,
    free: Vec<u32>,
    next_version: u64,
}

impl FilterDepTable {
    pub(crate) fn new() -> Self {
        Self {
            by_key: fx_map(),
            by_store: fx_map(),
            entries: Vec::new(),
            free: Vec::new(),
            next_version: 0,
        }
    }

    #[inline]
    fn alloc_version(&mut self) -> u64 {
        self.next_version = self.next_version.wrapping_add(1).max(1);
        self.next_version
    }

    pub(crate) fn intern(&mut self, store: StoreId, filter: FilterId) -> u32 {
        if let Some(&id) = self.by_key.get(&(store, filter)) {
            return id;
        }
        let ver = self.alloc_version();
        let id = if let Some(slot) = self.free.pop() {
            let entry = &mut self.entries[slot as usize];
            entry.version = ver;
            entry.store = store;
            entry.subs_head = LINK_NONE;
            entry.consumers_head = CONSUMER_NONE;
            entry.filter = filter;
            entry.flags = FILTER_FLAG_OCCUPIED;
            slot
        } else {
            let id = u32::try_from(self.entries.len()).expect("filter dep arena exhausted");
            assert!(
                id < COMPACT_DEP_ID_LIMIT,
                "Filter dep id exceeds 29-bit CompactDep limit"
            );
            self.entries.push(FilterDepEntry {
                version: ver,
                store,
                subs_head: LINK_NONE,
                consumers_head: CONSUMER_NONE,
                filter,
                flags: FILTER_FLAG_OCCUPIED,
            });
            id
        };
        self.by_key.insert((store, filter), id);
        self.by_store.entry(store).or_default().push(id);
        id
    }

    #[inline]
    pub(crate) fn lookup(&self, store: StoreId, filter: FilterId) -> Option<u32> {
        self.by_key.get(&(store, filter)).copied()
    }

    #[inline]
    pub(crate) fn is_occupied(&self, id: u32) -> bool {
        self.entries
            .get(id as usize)
            .is_some_and(|e| (e.flags & FILTER_FLAG_OCCUPIED) != 0)
    }

    #[inline]
    pub(crate) fn ids_for_store(&self, store: StoreId) -> &[u32] {
        self.by_store.get(&store).map_or(&[], Vec::as_slice)
    }

    #[inline]
    pub(crate) fn bump(&mut self, id: u32) -> u64 {
        let Some(entry) = self.entries.get(id as usize) else {
            return 0;
        };
        if (entry.flags & FILTER_FLAG_OCCUPIED) == 0 {
            return 0;
        }
        let ver = self.alloc_version();
        let entry = &mut self.entries[id as usize];
        entry.version = ver;
        entry.flags |= FILTER_FLAG_BUMPED;
        ver
    }

    #[inline]
    pub(crate) fn version(&self, id: u32) -> u64 {
        self.entries
            .get(id as usize)
            .filter(|e| (e.flags & FILTER_FLAG_OCCUPIED) != 0)
            .map_or(0, |e| e.version)
    }

    #[cfg(test)]
    pub(crate) fn version_of(&self, store: StoreId, filter: FilterId) -> u64 {
        self.lookup(store, filter).map_or(0, |id| self.version(id))
    }

    #[inline]
    pub(crate) fn subs_head(&self, id: u32) -> u32 {
        self.entries
            .get(id as usize)
            .filter(|e| (e.flags & FILTER_FLAG_OCCUPIED) != 0)
            .map_or(LINK_NONE, |e| e.subs_head)
    }

    #[inline]
    pub(crate) fn set_subs_head(&mut self, id: u32, head: u32) {
        if let Some(entry) = self.entries.get_mut(id as usize) {
            entry.subs_head = head;
        }
    }

    #[inline]
    pub(crate) fn consumers_head(&self, id: u32) -> u32 {
        self.entries
            .get(id as usize)
            .filter(|e| (e.flags & FILTER_FLAG_OCCUPIED) != 0)
            .map_or(CONSUMER_NONE, |e| e.consumers_head)
    }

    #[inline]
    pub(crate) fn set_consumers_head(&mut self, id: u32, head: u32) {
        if let Some(entry) = self.entries.get_mut(id as usize) {
            entry.consumers_head = head;
        }
    }

    #[inline]
    pub(crate) fn has_editor(&self, id: u32) -> bool {
        self.entries
            .get(id as usize)
            .is_some_and(|e| (e.flags & FILTER_FLAG_HAS_EDITOR) != 0)
    }

    #[inline]
    pub(crate) fn set_has_editor(&mut self, id: u32, has: bool) {
        if let Some(entry) = self.entries.get_mut(id as usize) {
            if has {
                entry.flags |= FILTER_FLAG_HAS_EDITOR;
            } else {
                entry.flags &= !FILTER_FLAG_HAS_EDITOR;
            }
        }
    }

    pub(crate) fn active_dep_entries(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| (e.flags & FILTER_FLAG_OCCUPIED) != 0 && e.subs_head != LINK_NONE)
            .count()
    }

    pub(crate) fn bumped_version_entries(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| {
                (e.flags & (FILTER_FLAG_OCCUPIED | FILTER_FLAG_BUMPED))
                    == (FILTER_FLAG_OCCUPIED | FILTER_FLAG_BUMPED)
            })
            .count()
    }

    /// 仅当过滤依赖不再有任何订阅边、消费者或编辑器标记时回收槽位（静默点调用，与 `FieldDepTable` 同构）。
    pub(crate) fn maybe_reclaim(&mut self, id: u32) -> bool {
        let Some(entry) = self.entries.get(id as usize) else {
            return false;
        };
        if (entry.flags & FILTER_FLAG_OCCUPIED) == 0
            || entry.subs_head != LINK_NONE
            || entry.consumers_head != CONSUMER_NONE
            || (entry.flags & FILTER_FLAG_HAS_EDITOR) != 0
        {
            return false;
        }
        let store = entry.store;
        let filter = entry.filter;
        self.entries[id as usize].flags = 0;
        self.by_key.remove(&(store, filter));
        if let Some(list) = self.by_store.get_mut(&store) {
            list.retain(|&candidate| candidate != id);
            if list.is_empty() {
                self.by_store.remove(&store);
            }
        }
        self.free.push(id);
        true
    }

    /// 回收已释放 Store 下已无订阅者且无消费者的过滤槽位，保证 Store churn 下槽位有界。
    pub(crate) fn prune_store(&mut self, store: StoreId) {
        let Some(mut ids) = self.by_store.remove(&store) else {
            return;
        };
        ids.retain(|&id| {
            let entry = &mut self.entries[id as usize];
            if entry.subs_head == LINK_NONE
                && entry.consumers_head == CONSUMER_NONE
                && (entry.flags & FILTER_FLAG_HAS_EDITOR) == 0
            {
                self.by_key.remove(&(store, entry.filter));
                entry.flags = 0;
                self.free.push(id);
                false
            } else {
                true
            }
        });
        if !ids.is_empty() {
            self.by_store.insert(store, ids);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zenui_core::model::{
        FieldDef, FieldId, FilterId, Row, RowId, SchemaBuilder, Store as ModelStore,
    };

    #[derive(Clone, Debug)]
    struct DummyRow {
        key: u64,
        title: String,
    }

    impl Row for DummyRow {
        type Key = u64;
        fn key(&self) -> u64 {
            self.key
        }
    }

    fn dummy_store() -> ModelStore<DummyRow> {
        let schema = SchemaBuilder::new()
            .field(FieldDef::comparing(FieldId::new(0), |r: &DummyRow| {
                &r.title
            }))
            .build()
            .expect("dummy schema");
        ModelStore::new(schema)
    }

    #[test]
    fn compact_dep_roundtrips_all_seven_tags() {
        let deps = [
            (CompactDep::signal(0), CompactDepKind::Signal(0)),
            (
                CompactDep::signal(COMPACT_DEP_ID_LIMIT - 1),
                CompactDepKind::Signal(COMPACT_DEP_ID_LIMIT - 1),
            ),
            (CompactDep::memo(42), CompactDepKind::Memo(42)),
            (CompactDep::field(99), CompactDepKind::Field(99)),
            (
                CompactDep::subtree_structure(7),
                CompactDepKind::SubtreeStructure(7),
            ),
            (CompactDep::projection(3), CompactDepKind::Projection(3)),
            (CompactDep::filter(12), CompactDepKind::Filter(12)),
            (CompactDep::appearance(), CompactDepKind::Appearance),
        ];
        for (dep, expected) in deps {
            assert_eq!(dep.kind(), expected);
        }
    }

    #[test]
    #[should_panic(expected = "REJECTED_SOURCE")]
    fn compact_dep_rejects_sentinel_source() {
        let _ = CompactDep::signal(REJECTED_SOURCE);
    }

    #[test]
    #[should_panic(expected = "29-bit limit")]
    fn compact_dep_rejects_29bit_overflow() {
        let _ = CompactDep::field(COMPACT_DEP_ID_LIMIT);
    }

    #[test]
    fn filter_dep_table_reclaims_unreferenced_entries_monotonically() {
        let store = dummy_store();
        let sid = store.id();
        let f0 = FilterId::new(0);
        let f1 = FilterId::new(1);

        let mut table = FilterDepTable::new();
        let id0 = table.intern(sid, f0);
        let id1 = table.intern(sid, f1);
        assert_eq!(table.lookup(sid, f0), Some(id0));
        assert_eq!(table.ids_for_store(sid), &[id0, id1]);
        let v_bumped = table.bump(id0);
        assert_eq!(table.version(id0), v_bumped);
        assert!(v_bumped > 1);
        assert_eq!(table.bumped_version_entries(), 1);

        // 有订阅者时禁止回收，无订阅者槽位正常回收。
        table.set_subs_head(id0, 1);
        assert!(!table.maybe_reclaim(id0));
        table.prune_store(sid);
        assert_eq!(table.lookup(sid, f0), Some(id0));
        assert_eq!(table.lookup(sid, f1), None);

        // 退订后 `maybe_reclaim` 立即回收（即使 Store 尚未或已经从 `store_readers` 摘除）。
        table.set_subs_head(id0, LINK_NONE);
        assert!(table.maybe_reclaim(id0));
        assert!(table.ids_for_store(sid).is_empty());
        assert_eq!(table.bumped_version_entries(), 0);

        // 复用槽位后，intern 与紧随其后的 bump 在独立单调版本域内严格递增、绝不碰撞。
        let reused = table.intern(sid, f0);
        let v_reused = table.version(reused);
        assert!(v_reused > v_bumped);
        let v_after_bump = table.bump(reused);
        assert!(v_after_bump > v_reused);
    }

    #[test]
    fn field_dep_table_reclaims_only_when_unreferenced_and_keeps_version_monotonic() {
        let store = dummy_store();
        let sid = store.id();
        let row: RowId = store
            .insert(DummyRow {
                key: 1,
                title: String::from("a"),
            })
            .expect("insert")
            .0;
        let key =
            CompactFieldKey::from_field_key(FieldKey::new(1, sid, Some(row), FieldId::new(0)));

        let mut table = FieldDepTable::new();
        assert!(table.lookup(key).is_none());
        let id1 = table.intern(key);
        let v1 = table.version_of_id(id1);
        assert!(v1 >= 1);
        assert!(table.bump_id(id1) > v1);

        // 存在订阅边时禁止回收。
        table.get_mut(id1).unwrap().set_subs_head(1);
        assert!(!table.maybe_reclaim(id1));

        // 仅有写尝试记录时同样禁止回收。
        table.get_mut(id1).unwrap().set_subs_head(LINK_NONE);
        let (_, attempt) = table.bump_write_attempt(key);
        assert_eq!(attempt, 1);
        assert!(!table.maybe_reclaim(id1));

        // 清除写尝试后立即回收，复用同一槽位但版本严格递增不归零。
        table.clear_write_attempt_and_maybe_reclaim(id1);
        assert_eq!(table.live_entries(), 0);
        assert!(table.observed_ids_for_row(row).is_empty());

        let id2 = table.intern(key);
        assert_eq!(id1, id2);
        assert!(table.version_of_id(id2) > v1);
    }
}
