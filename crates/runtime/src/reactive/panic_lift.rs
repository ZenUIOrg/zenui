//! 空捕获 panic-before-read 的 Clean-Frontier Lifting 与静默点两阶段复提。
//!
//! 当无环 `Memo` 在捕获任何追踪依赖前即发生 panic 时，必须保留足以在未来唤醒它的依赖前沿，
//! 同时严守 `I-STATE`（`Clean` 节点不得持有指向非 `Clean` 节点的 `Link32` 边）与无静默环不变量。
//! 若其旧依赖闭包触及尚未 `Clean`（或尚待复提）的上游 `Memo`：
//! 1. 先以当前已就绪节点提交临时前沿边，保证求值中途始终满足 `I-STATE`；
//! 2. 待最外层求值栈彻底排空后，按两阶段完成最终收敛：
//!    - Phase A：逐个结算所有待复提项保存的旧上游 `Memo`（含传递级联新增的复提项）；
//!    - Phase B：按 `memo` 槽位号确定性排序并清空临时前沿边，借助待复提项保存的原始直接依赖
//!      覆盖表一次性重建最终前沿边，确保正反求值序与跨子树卸载唤醒完全合流。

use std::cell::RefCell;
use std::rc::Rc;

use crate::runtime::State;

use super::compact_dep::{CompactDep, CompactDepKind};
use super::engine::ensure_memo_clean;
use super::graph::{MemoOutcome, MemoState, PendingPanicLift, ReactiveGraph};
use super::{FxHashMap, FxHashSet, LINK_NONE, fx_map, fx_set};

impl State {
    /// 采样 `memo` 当前旧 `Link32` 直接依赖及其上游 `Memo` 代次，供空捕获 panic 临时与终态复提共享。
    pub(crate) fn snapshot_old_direct_deps(&self, memo: u32) -> (Vec<CompactDep>, Vec<(u32, u32)>) {
        let mut saved_direct_deps = Vec::new();
        let mut saved_memo_gens = Vec::new();
        let mut cursor = self.reactive.memos_hot[memo as usize].deps_head();
        while cursor != LINK_NONE {
            let link = *self.reactive.links.get(cursor);
            cursor = link.next_dep;
            let Some(dep) = link.dep else {
                continue;
            };
            if dep == CompactDep::memo(memo) || self.reactive.dep_is_disposed(dep) {
                continue;
            }
            saved_direct_deps.push(dep);
            if let CompactDepKind::Memo(dep_memo) = dep.kind() {
                let dep_hot = self.reactive.memos_hot[dep_memo as usize];
                saved_memo_gens.push((dep_memo, dep_hot.generation));
            }
        }
        (saved_direct_deps, saved_memo_gens)
    }

    /// 空捕获 panic-before-read 的 Clean-Frontier Lifting：
    /// - 剔除自身、已释放源及指向 `memo` 的反向订阅闭包（防形成静默环）；
    /// - 保留非环 `Clean` Memo（维持跨子树卸载唤醒）并沿所有上游 Memo 链提升非 Memo 源，
    ///   保证 `I-STATE` 零例外；
    /// - 返回 `(lifted_deps, needs_deferred_lift)`：当遍历触及任意非 `Clean` 或仍在
    ///   `pending_panic_lifts` 中等待终态复提的上游 `Memo` 时，后者为 `true`。
    pub(crate) fn clean_frontier_lift_from(
        &mut self,
        memo: u32,
        seed_deps: &[CompactDep],
        saved_overrides: Option<&FxHashMap<u32, Vec<CompactDep>>>,
    ) -> (Vec<CompactDep>, bool) {
        if seed_deps.is_empty() {
            return (Vec::new(), false);
        }

        // 1) 一次性分配一对不冲突的 stamp，先标记从 `memo` 沿反向订阅者可达的全部节点。
        let (cycle_stamp, visit_stamp) = self.reactive.alloc_lift_stamp_pair();
        self.reactive.lift_stack.clear();
        self.reactive.lift_seen[memo as usize] = cycle_stamp;
        self.reactive.lift_stack.push(memo);
        while let Some(curr) = self.reactive.lift_stack.pop() {
            let mut sub_link = self.reactive.memos_hot[curr as usize].subs_head();
            while sub_link != LINK_NONE {
                let entry = self.reactive.links.get(sub_link);
                let sub = entry.sub;
                sub_link = entry.next_sub;
                if self.reactive.lift_seen[sub as usize] != cycle_stamp {
                    self.reactive.lift_seen[sub as usize] = cycle_stamp;
                    self.reactive.lift_stack.push(sub);
                }
            }
        }

        // 2) 从 `seed_deps` 向前提升：非 Memo 源与非环 Clean Memo 保留，同时展开所有上游 Memo 链。
        let mut lifted: Vec<CompactDep> = Vec::new();
        let mut non_memo_seen: Option<FxHashSet<CompactDep>> = None;
        let mut needs_deferred_lift = false;
        self.reactive.lift_stack.clear();

        let enqueue_dep = |dep: CompactDep,
                           graph: &mut ReactiveGraph,
                           lifted: &mut Vec<CompactDep>,
                           non_memo_seen: &mut Option<FxHashSet<CompactDep>>,
                           needs_deferred_lift: &mut bool| {
            if dep == CompactDep::memo(memo) || graph.dep_is_disposed(dep) {
                return;
            }
            match dep.kind() {
                CompactDepKind::Memo(dep_memo) => {
                    let idx = dep_memo as usize;
                    if graph.lift_seen[idx] == visit_stamp {
                        return;
                    }
                    let in_cycle = graph.lift_seen[idx] == cycle_stamp;
                    graph.lift_seen[idx] = visit_stamp;
                    let state = graph.memos_hot[idx].state();
                    if state != MemoState::Clean || graph.is_pending_panic_lift(dep_memo) {
                        *needs_deferred_lift = true;
                    }
                    if !in_cycle && state == MemoState::Clean {
                        lifted.push(dep);
                    }
                    graph.lift_stack.push(dep_memo);
                }
                _ => {
                    if let Some(set) = non_memo_seen.as_mut() {
                        if set.insert(dep) {
                            lifted.push(dep);
                        }
                    } else if !lifted.contains(&dep) {
                        lifted.push(dep);
                        if lifted.len() > 16 {
                            let mut set = fx_set();
                            for &existing in lifted.iter() {
                                if !matches!(existing.kind(), CompactDepKind::Memo(_)) {
                                    set.insert(existing);
                                }
                            }
                            *non_memo_seen = Some(set);
                        }
                    }
                }
            }
        };

        for &dep in seed_deps {
            enqueue_dep(
                dep,
                &mut self.reactive,
                &mut lifted,
                &mut non_memo_seen,
                &mut needs_deferred_lift,
            );
        }

        while let Some(curr) = self.reactive.lift_stack.pop() {
            if let Some(saved) = saved_overrides.and_then(|map| map.get(&curr)) {
                for &dep in saved {
                    enqueue_dep(
                        dep,
                        &mut self.reactive,
                        &mut lifted,
                        &mut non_memo_seen,
                        &mut needs_deferred_lift,
                    );
                }
                continue;
            }
            let mut dep_link = self.reactive.memos_hot[curr as usize].deps_head();
            while dep_link != LINK_NONE {
                let link = *self.reactive.links.get(dep_link);
                dep_link = link.next_dep;
                if let Some(dep) = link.dep {
                    enqueue_dep(
                        dep,
                        &mut self.reactive,
                        &mut lifted,
                        &mut non_memo_seen,
                        &mut needs_deferred_lift,
                    );
                }
            }
        }

        (lifted, needs_deferred_lift)
    }

    /// 记录空捕获 panic 后的延迟复提项（同槽位在一波内只可能进入 `Clean(Panicked)` 一次）。
    pub(crate) fn push_pending_panic_lift(
        &mut self,
        memo: u32,
        saved_direct_deps: Vec<CompactDep>,
        saved_memo_gens: Vec<(u32, u32)>,
    ) {
        debug_assert!(!self.reactive.is_pending_panic_lift(memo));
        let generation = self.reactive.memos_hot[memo as usize].generation;
        self.reactive.pending_panic_lifts.push(PendingPanicLift {
            memo,
            generation,
            saved_direct_deps,
            saved_memo_gens,
        });
    }
}

struct PanicLiftDrainGuard {
    state: Rc<RefCell<State>>,
}

impl Drop for PanicLiftDrainGuard {
    fn drop(&mut self) {
        let mut borrowed = self.state.borrow_mut();
        borrowed.reactive.draining_panic_lifts = false;
        borrowed.reactive.pending_panic_lifts.clear();
        borrowed.reactive.drain_pending_field_reclaims();
    }
}

/// 栈彻底排空后按两阶段完成未结算上游的 Clean-Frontier 复提。
#[inline(never)]
pub(crate) fn drain_pending_panic_lifts(state: &Rc<RefCell<State>>) {
    let should_run = {
        let mut borrowed = state.borrow_mut();
        if !borrowed.reactive.stack.is_empty()
            || borrowed.reactive.draining_panic_lifts
            || borrowed.reactive.pending_panic_lifts.is_empty()
        {
            false
        } else {
            borrowed.reactive.draining_panic_lifts = true;
            true
        }
    };
    if !should_run {
        return;
    }
    let _guard = PanicLiftDrainGuard {
        state: Rc::clone(state),
    };

    // Phase A：逐个结算全部待复提项引用的非 Clean 上游 Memo（含传递级联新增项）。
    let mut cursor = 0usize;
    loop {
        let upstreams: Option<Vec<(u32, u32)>> = {
            let borrowed = state.borrow();
            borrowed.reactive.pending_panic_lifts.get(cursor).map(|e| {
                let still_panicked = borrowed
                    .reactive
                    .memos_hot
                    .get(e.memo as usize)
                    .is_some_and(|hot| {
                        !hot.disposed()
                            && hot.generation == e.generation
                            && hot.state() == MemoState::Clean
                            && hot.outcome() == MemoOutcome::Panicked
                    });
                if still_panicked {
                    e.saved_memo_gens.clone()
                } else {
                    Vec::new()
                }
            })
        };
        let Some(upstreams) = upstreams else {
            break;
        };
        cursor += 1;
        for (dep_id, dep_gen) in upstreams {
            ensure_memo_clean(state, dep_id, dep_gen);
        }
    }

    // Phase B：按槽位号确定性排序、清空各待复提节点的临时前沿边，再借助原始直接依赖
    // 覆盖表统一重建当轮最终前沿，使任意传递深度与双向求值序均完全合流。
    let mut entries = std::mem::take(&mut state.borrow_mut().reactive.pending_panic_lifts);
    entries.sort_unstable_by_key(|entry| entry.memo);

    let mut borrowed = state.borrow_mut();
    let mut active_memos: Vec<u32> = Vec::with_capacity(entries.len());
    let mut saved_overrides: FxHashMap<u32, Vec<CompactDep>> = fx_map();

    for entry in entries {
        let still_panicked = borrowed
            .reactive
            .memos_hot
            .get(entry.memo as usize)
            .is_some_and(|hot| {
                !hot.disposed()
                    && hot.generation == entry.generation
                    && hot.state() == MemoState::Clean
                    && hot.outcome() == MemoOutcome::Panicked
            });
        if still_panicked {
            active_memos.push(entry.memo);
            saved_overrides.insert(entry.memo, entry.saved_direct_deps);
        } else {
            for dep in entry.saved_direct_deps {
                if let Some(fid) = dep.as_field() {
                    borrowed.reactive.defer_field_reclaim(fid);
                } else if let Some(fid) = dep.as_filter() {
                    borrowed.reactive.defer_filter_reclaim(fid);
                }
            }
        }
    }

    // 清空待复提节点自身的临时出边（不改动外部节点指向它们的入边 `subs_head`），
    // 使双向循环同时空捕获 panic 时在不同求值序下也能得到完全对称的最终边定向。
    for &memo in &active_memos {
        borrowed.commit_memo_links(memo, &[]);
    }

    for &memo in &active_memos {
        let seed_deps = saved_overrides[&memo].clone();
        let (lifted, _) =
            borrowed.clean_frontier_lift_from(memo, &seed_deps, Some(&saved_overrides));
        borrowed.commit_memo_links(memo, &lifted);
    }

    for deps in saved_overrides.values() {
        for &dep in deps {
            if let Some(fid) = dep.as_field() {
                borrowed.reactive.defer_field_reclaim(fid);
            } else if let Some(fid) = dep.as_filter() {
                borrowed.reactive.defer_filter_reclaim(fid);
            }
        }
    }
}
