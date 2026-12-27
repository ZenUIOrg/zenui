//! $O(\Delta)$ 按键扇出选择器：`KeySelector`、`SetSelector` 与 `BitsetSelector`。
//!
//! 当集合型组件（如 `Tree`、`DataGrid`、`Table`、`Listbox`）需要把单一集合源或
//! 活动键分发给大量行/单元格时，若为每一行直接订阅同一个 `Memo`/`Signal`，
//! 单次键切换会唤醒全部 $N$ 个派生槽位。选择器把上游收敛为**单个** `Memo`，
//! 在 `settle_memos` 阶段仅对新旧状态的对称差执行 $O(\Delta)$ 更新，只标脏真正
//! 发生翻转的键对应的 `Signal<bool>`。

use std::any::Any;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::Hash;
use std::rc::Rc;
use std::sync::Arc;

use crate::context::{with_state, with_state_of};
use crate::signal::{Memo, REJECTED_SOURCE, ReactiveValue, Signal, on_cleanup, signal};
use zenui_core::catch_panic;
use zenui_view::ReadFault;

/// 选择器内部差异结算回调类型：在 `State` 借用之外运行，仅计算待翻转的 `(signal_id, generation, value)` 列表。
pub(crate) type SelectorReconcile = Rc<dyn Fn(&dyn Any, &mut Vec<(u32, u32, bool)>)>;

/// 运行时内部持有的选择器结算槽位；随所属 owner 释放并回收槽位。
pub(crate) struct SelectorCell {
    pub(crate) disposed: bool,
    pub(crate) owner: u32,
    pub(crate) generation: u32,
    pub(crate) source_memo: u32,
    pub(crate) source_generation: u32,
    /// 最近一次同步到本选择器的 `MemoValueSlot::value_rev`；`None` 表示创建时上游未产出有效值。
    pub(crate) last_synced_value_rev: Option<u64>,
    /// 挂在同一 `source_memo` 下的侵入式双向链表前驱/后继（`SELECTOR_NONE` 表示无）。
    pub(crate) prev_for_memo: u32,
    pub(crate) next_for_memo: u32,
    /// 是否已在 `State::dirty_selectors` 去重队列中。
    pub(crate) in_dirty_queue: bool,
    pub(crate) reconcile: Option<SelectorReconcile>,
}

/// 单个键的订阅信号句柄列表（同一键允许被多处独立绑定监听）。
#[derive(Clone, Copy, PartialEq, Eq)]
struct WatchEntry {
    id: u32,
    generation: u32,
}

fn push_watcher<K: Eq + Hash>(map: &mut HashMap<K, Vec<WatchEntry>>, key: K, entry: WatchEntry) {
    map.entry(key).or_default().push(entry);
}

fn remove_watcher<K: Eq + Hash>(map: &mut HashMap<K, Vec<WatchEntry>>, key: &K, entry: WatchEntry) {
    if let Some(list) = map.get_mut(key) {
        list.retain(|candidate| *candidate != entry);
        if list.is_empty() {
            map.remove(key);
        }
    }
}

fn emit_key_watchers<K: Eq + Hash>(
    map: &HashMap<K, Vec<WatchEntry>>,
    key: &K,
    value: bool,
    flips: &mut Vec<(u32, u32, bool)>,
) {
    let Some(list) = map.get(key) else {
        return;
    };
    for entry in list {
        flips.push((entry.id, entry.generation, value));
    }
}

/// 单值相等选择器（例如活动行、活动单元格或唯一 tab stop）。
///
/// 上游 `Memo<Option<K>>` 变更时至多翻转旧键与新键两个目标，复杂度 $O(1)$。
pub struct KeySelector<K> {
    state: Rc<RefCell<KeySelectorState<K>>>,
}

struct KeySelectorState<K> {
    runtime: u32,
    current: Option<K>,
    watchers: HashMap<K, Vec<WatchEntry>>,
}

impl<K> Clone for KeySelector<K> {
    fn clone(&self) -> Self {
        Self {
            state: Rc::clone(&self.state),
        }
    }
}

impl<K: ReactiveValue + Eq + Hash> KeySelector<K> {
    /// 为指定键创建一个随当前 owner 释放的布尔信号。
    ///
    /// 仅当上游值移入或移出 `key` 时才推进该信号；其余键零求值、零重算。
    ///
    /// # Panics
    ///
    /// 当前线程未安装创建该选择器的同一个 ZenUI `Runtime` 时 panic。
    pub fn watch(&self, key: K) -> Signal<bool> {
        let (runtime, initial) = {
            let inner = self.state.borrow();
            (inner.runtime, inner.current.as_ref() == Some(&key))
        };
        with_state_of(runtime, |_| ());
        let sig = signal(initial);
        let src = sig.source();
        if src.id == REJECTED_SOURCE {
            return sig;
        }
        let entry = WatchEntry {
            id: src.id,
            generation: src.generation,
        };
        push_watcher(&mut self.state.borrow_mut().watchers, key.clone(), entry);
        let weak = Rc::downgrade(&self.state);
        on_cleanup(move || {
            if let Some(shared) = weak.upgrade() {
                remove_watcher(&mut shared.borrow_mut().watchers, &key, entry);
            }
        });
        sig
    }
}

/// 创建一个跟踪 `Memo<Option<K>>` 的单值相等选择器，归属当前 owner。
pub fn key_selector<K: ReactiveValue + Eq + Hash>(source: Memo<Option<K>>) -> KeySelector<K> {
    let initial = source.try_get_once().ok().flatten();
    let src = source.source();
    let shared = Rc::new(RefCell::new(KeySelectorState {
        runtime: src.runtime,
        current: initial,
        watchers: HashMap::new(),
    }));
    let reconcile_shared = Rc::clone(&shared);
    let reconcile: SelectorReconcile = Rc::new(move |value, flips| {
        let Some(next) = value.downcast_ref::<Option<K>>() else {
            return;
        };
        let old = {
            let mut inner = reconcile_shared.borrow_mut();
            if inner.current.as_ref() == next.as_ref() {
                return;
            }
            // 先克隆目标键并在原位借用 `inner.current` 完成全部 watcher 查表，确保
            // `K::clone` / `K::hash` / `K::eq` 任一环节 panic 时 `inner.current` 保持原值；
            // 旧键在释放 `RefMut` 后以异常隔离方式析构，避免 `K::drop` panic 导致 `flips`
            // 回滚而 `inner.current` 已前进的状态撕裂。
            let new_val = next.clone();
            {
                let state = &*inner;
                if let Some(old_key) = &state.current {
                    emit_key_watchers(&state.watchers, old_key, false, flips);
                }
                if let Some(new_key) = &new_val {
                    emit_key_watchers(&state.watchers, new_key, true, flips);
                }
            }
            std::mem::replace(&mut inner.current, new_val)
        };
        if old.is_some() && catch_panic(move || drop(old)).is_err() {
            with_state(|state| state.record_read_fault(ReadFault::ComputedPanicked));
        }
    });
    with_state(|state| {
        let _ = state.create_selector(src.id, src.generation, reconcile);
    });
    KeySelector { state: shared }
}

/// 集合成员选择器：支持从 `Memo<Arc<BTreeSet<K>>>` 或 `Memo<Arc<HashSet<K>>>` 做
/// $O(\Delta)$ 对称差扇出。
pub struct SetSelector<K> {
    state: Rc<RefCell<SetSelectorState<K>>>,
}

struct SetSelectorState<K> {
    runtime: u32,
    contains: Rc<dyn Fn(&K) -> bool>,
    watchers: HashMap<K, Vec<WatchEntry>>,
}

impl<K> Clone for SetSelector<K> {
    fn clone(&self) -> Self {
        Self {
            state: Rc::clone(&self.state),
        }
    }
}

impl<K: ReactiveValue + Eq + Hash> SetSelector<K> {
    /// 为指定键创建一个随当前 owner 释放的成员布尔信号。
    ///
    /// # Panics
    ///
    /// 当前线程未安装创建该选择器的同一个 ZenUI `Runtime` 时 panic。
    pub fn watch(&self, key: K) -> Signal<bool> {
        let (runtime, initial) = {
            let inner = self.state.borrow();
            (inner.runtime, (inner.contains)(&key))
        };
        with_state_of(runtime, |_| ());
        let sig = signal(initial);
        let src = sig.source();
        if src.id == REJECTED_SOURCE {
            return sig;
        }
        let entry = WatchEntry {
            id: src.id,
            generation: src.generation,
        };
        push_watcher(&mut self.state.borrow_mut().watchers, key.clone(), entry);
        let weak = Rc::downgrade(&self.state);
        on_cleanup(move || {
            if let Some(shared) = weak.upgrade() {
                remove_watcher(&mut shared.borrow_mut().watchers, &key, entry);
            }
        });
        sig
    }
}

/// 从 `Memo<Arc<BTreeSet<K>>>` 创建集合成员选择器，归属当前 owner。
pub fn set_selector<K: ReactiveValue + Eq + Hash + Ord>(
    source: Memo<Arc<BTreeSet<K>>>,
) -> SetSelector<K> {
    let initial = source
        .try_get_once()
        .unwrap_or_else(|_| Arc::new(BTreeSet::new()));
    let src = source.source();
    let current = Rc::new(RefCell::new(initial));
    let contains_current = Rc::clone(&current);
    let contains: Rc<dyn Fn(&K) -> bool> =
        Rc::new(move |key| contains_current.borrow().contains(key));
    let shared = Rc::new(RefCell::new(SetSelectorState {
        runtime: src.runtime,
        contains,
        watchers: HashMap::new(),
    }));
    let reconcile_shared = Rc::clone(&shared);
    let reconcile: SelectorReconcile = Rc::new(move |value, flips| {
        let Some(next_arc) = value.downcast_ref::<Arc<BTreeSet<K>>>() else {
            return;
        };
        let old = {
            let mut cur = current.borrow_mut();
            if Arc::ptr_eq(&cur, next_arc) {
                return;
            }
            let inner = reconcile_shared.borrow();
            if !inner.watchers.is_empty() {
                for removed in cur.difference(next_arc) {
                    emit_key_watchers(&inner.watchers, removed, false, flips);
                }
                for added in next_arc.difference(&cur) {
                    emit_key_watchers(&inner.watchers, added, true, flips);
                }
            }
            std::mem::replace(&mut *cur, Arc::clone(next_arc))
        };
        if catch_panic(move || drop(old)).is_err() {
            with_state(|state| state.record_read_fault(ReadFault::ComputedPanicked));
        }
    });
    with_state(|state| {
        let _ = state.create_selector(src.id, src.generation, reconcile);
    });
    SetSelector { state: shared }
}

/// 从 `Memo<Arc<HashSet<K>>>` 创建集合成员选择器，归属当前 owner。
pub fn hash_set_selector<K: ReactiveValue + Eq + Hash>(
    source: Memo<Arc<HashSet<K>>>,
) -> SetSelector<K> {
    let initial = source
        .try_get_once()
        .unwrap_or_else(|_| Arc::new(HashSet::new()));
    let src = source.source();
    let current = Rc::new(RefCell::new(initial));
    let contains_current = Rc::clone(&current);
    let contains: Rc<dyn Fn(&K) -> bool> =
        Rc::new(move |key| contains_current.borrow().contains(key));
    let shared = Rc::new(RefCell::new(SetSelectorState {
        runtime: src.runtime,
        contains,
        watchers: HashMap::new(),
    }));
    let reconcile_shared = Rc::clone(&shared);
    let reconcile: SelectorReconcile = Rc::new(move |value, flips| {
        let Some(next_arc) = value.downcast_ref::<Arc<HashSet<K>>>() else {
            return;
        };
        let old = {
            let mut cur = current.borrow_mut();
            if Arc::ptr_eq(&cur, next_arc) {
                return;
            }
            let inner = reconcile_shared.borrow();
            if !inner.watchers.is_empty() {
                for removed in cur.difference(next_arc) {
                    emit_key_watchers(&inner.watchers, removed, false, flips);
                }
                for added in next_arc.difference(&cur) {
                    emit_key_watchers(&inner.watchers, added, true, flips);
                }
            }
            std::mem::replace(&mut *cur, Arc::clone(next_arc))
        };
        if catch_panic(move || drop(old)).is_err() {
            with_state(|state| state.record_read_fault(ReadFault::ComputedPanicked));
        }
    });
    with_state(|state| {
        let _ = state.create_selector(src.id, src.generation, reconcile);
    });
    SetSelector { state: shared }
}

/// 稠密下标位集选择器：用 64 位字异或扫描在纳秒级定位变更行，避免千行级树/列表全量重算。
#[derive(Clone)]
pub struct BitsetSelector {
    signals: Rc<Vec<Signal<bool>>>,
}

impl BitsetSelector {
    /// 返回下标 `index` 对应的布尔信号。
    ///
    /// # Panics
    ///
    /// 当 `index >= self.len()` 时越界 panic。
    #[inline]
    pub fn signal(&self, index: usize) -> Signal<bool> {
        self.signals[index]
    }

    /// 槽位总数。
    #[inline]
    pub fn len(&self) -> usize {
        self.signals.len()
    }

    /// 是否为空。
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.signals.is_empty()
    }
}

/// 从任意投影出 `&[u64]` 位图切片的 `Memo<T>` 创建稠密下标位集选择器。
///
/// 每次上游变化仅对新旧 64 位字执行异或，只翻转真正发生变化的比特对应的 `Signal<bool>`。
pub fn bitset_selector<T, F>(source: Memo<T>, len: usize, words_of: F) -> BitsetSelector
where
    T: ReactiveValue,
    F: Fn(&T) -> &[u64] + 'static,
{
    let word_count = len.div_ceil(64);
    let initial_words: Vec<u64> = source
        .try_get_once()
        .map(|val| {
            let mut w = vec![0u64; word_count];
            let src_words = words_of(&val);
            let copy_len = w.len().min(src_words.len());
            w[..copy_len].copy_from_slice(&src_words[..copy_len]);
            w
        })
        .unwrap_or_else(|_| vec![0u64; word_count]);
    let mut signals = Vec::with_capacity(len);
    let mut entries = Vec::with_capacity(len);
    for index in 0..len {
        let bit = (initial_words[index / 64] >> (index % 64)) & 1 != 0;
        let sig = signal(bit);
        let src = sig.source();
        entries.push(WatchEntry {
            id: src.id,
            generation: src.generation,
        });
        signals.push(sig);
    }
    let prev = Rc::new(RefCell::new(initial_words));
    let src = source.source();
    let reconcile: SelectorReconcile = Rc::new(move |value, flips| {
        let Some(next_val) = value.downcast_ref::<T>() else {
            return;
        };
        // 先调用用户闭包，确保 panic 不污染 `prev`。
        let next_words = words_of(next_val);
        let mut prev_words = prev.borrow_mut();
        for (word_idx, prev_word) in prev_words.iter_mut().enumerate() {
            let next_word = next_words.get(word_idx).copied().unwrap_or(0);
            let mut diff = *prev_word ^ next_word;
            if diff == 0 {
                continue;
            }
            *prev_word = next_word;
            let base = word_idx * 64;
            while diff != 0 {
                let bit = diff.trailing_zeros() as usize;
                diff &= diff - 1;
                let index = base + bit;
                if index < entries.len() {
                    let entry = entries[index];
                    if entry.id != REJECTED_SOURCE {
                        let is_set = ((next_word >> bit) & 1) != 0;
                        flips.push((entry.id, entry.generation, is_set));
                    }
                }
            }
        }
    });
    with_state(|state| {
        let _ = state.create_selector(src.id, src.generation, reconcile);
    });
    BitsetSelector {
        signals: Rc::new(signals),
    }
}
