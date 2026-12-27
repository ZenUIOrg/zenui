//! Memo 依赖图可达性、毒化重试探测与环路断裂唤醒。

use std::cell::RefCell;
use std::rc::Rc;

use super::DepKey;

/// `settle_memos` 波次生命周期守卫：即使 `PartialEq::eq` 等用户回调异常展开，
/// 仍保证退出时清空 `wave_active` 与波次集合。
pub(crate) struct MemoWaveGuard {
    state: Rc<RefCell<crate::runtime::State>>,
}

impl Drop for MemoWaveGuard {
    fn drop(&mut self) {
        if let Ok(mut state) = self.state.try_borrow_mut() {
            state.end_memo_wave();
        }
    }
}

pub(super) enum PoisonDepsState {
    Settled,
    Retry,
    HitsComputing {
        min_tracked: Option<usize>,
        min_untracked_boundary: Option<usize>,
    },
}

pub(super) enum DepsStatus {
    Settled,
    NeedsRecompute,
    HitsComputing {
        min_tracked: Option<usize>,
        min_untracked_boundary: Option<usize>,
    },
}

impl crate::runtime::State {
    /// 统一更新 memo 槽位的 `cycle` 位并维护 `cycle_memo_count` 计数，确保断环唤醒与快路径一致。
    pub(crate) fn set_memo_cycle(&mut self, index: usize, value: bool) {
        let Some(cell) = self.memos.get_mut(index) else {
            return;
        };
        if cell.word.cycle() != value {
            cell.word.set_cycle(value);
            if value {
                self.cycle_memo_count = self.cycle_memo_count.saturating_add(1);
            } else {
                debug_assert!(self.cycle_memo_count > 0);
                self.cycle_memo_count = self.cycle_memo_count.saturating_sub(1);
            }
        }
    }

    pub(crate) fn enter_memo_wave(state: &Rc<RefCell<Self>>) -> MemoWaveGuard {
        {
            let mut s = state.borrow_mut();
            s.wave_active = true;
            s.reset_memo_wave();
        }
        MemoWaveGuard {
            state: Rc::clone(state),
        }
    }

    pub(crate) fn reset_memo_wave(&mut self) {
        self.wave_settled_memos.clear();
        self.wave_cycle_roots.clear();
    }

    pub(crate) fn end_memo_wave(&mut self) {
        self.wave_active = false;
        self.wave_settled_memos.clear();
        self.wave_cycle_roots.clear();
    }

    /// 在 `settle_memos` 当前选择器波次内登记即将作为顶层根求值的 memo。
    ///
    /// 首次进入始终允许；非环入口节点（不在 `wave_cycle_roots` 中）允许在同波次内有限次
    /// 重新结算（覆盖捕获环收敛、上游毒化屏障传播与无环图同波次 panic-before-read 恢复
    /// 等合法二次唤醒场景），同时通过上界与 `wave_cycle_roots` 拦截真正的动态环振荡。
    pub(crate) fn enter_wave_memo(&mut self, id: u32) -> bool {
        let is_cycle_root = self.wave_cycle_roots.contains(&id);
        let count = self.wave_settled_memos.entry(id).or_insert(0);
        if *count == 0 {
            *count = 1;
            return true;
        }
        const MAX_ACYCLIC_REVISITS: u32 = 16;
        if !is_cycle_root && *count <= MAX_ACYCLIC_REVISITS {
            *count += 1;
            true
        } else {
            false
        }
    }

    /// 返回当前计算栈中满足“从该帧到栈顶全为追踪边”的最小栈下标。
    ///
    /// 命中 `pos >= tracked_root` 且叶子读取为追踪读时，才构成真正的持久依赖环；
    /// 命中 `pos < tracked_root` 说明环路跨越了父帧的非追踪 `try_get_once()` 边界。
    pub(super) fn tracked_computing_root(&self) -> usize {
        self.computing
            .iter()
            .enumerate()
            .skip(1)
            .rev()
            .find(|(_, frame)| !frame.tracked_from_parent)
            .map_or(0, |(idx, _)| idx)
    }

    /// 返回命中计算栈祖先 `hit_pos` 时对应的最外层瞬态边界下标；返回 `None` 表示从 `hit_pos`
    /// 到栈顶全为追踪边且不存在已受污染的瞬态帧（构成真正的持久依赖环）。
    ///
    /// 同时检查 `hit_pos + 1..` 中的最外层非追踪 `try_get_once()` 边界，以及 `hit_pos..`
    /// 中已标为 `hit_untracked_cycle` 的最外层瞬态父帧，取较小者作为回退域起点，确保嵌套
    /// `try_get_once()` 下介于已污染父帧与内层未追踪边界之间的跟踪子帧也被标为瞬态。
    pub(super) fn transient_boundary_for(&self, hit_pos: usize) -> Option<usize> {
        let first_untracked = self
            .computing
            .get(hit_pos + 1..)?
            .iter()
            .position(|frame| !frame.tracked_from_parent)
            .map(|rel| hit_pos + 1 + rel);
        let first_tainted = self
            .computing
            .get(hit_pos..)?
            .iter()
            .position(|frame| frame.hit_untracked_cycle)
            .map(|rel| hit_pos + rel);
        match (first_untracked, first_tainted) {
            (Some(u), Some(t)) => Some(u.min(t)),
            (Some(u), None) => Some(u),
            (None, Some(t)) => Some(t),
            (None, None) => None,
        }
    }

    /// 标记从指定未追踪边界 `boundary` 到栈顶的所有活动帧命中了跨未追踪边界的瞬态环路。
    pub(super) fn mark_untracked_computing_frames(&mut self, boundary: usize) {
        for frame in &mut self.computing[boundary..] {
            frame.hit_untracked_cycle = true;
        }
    }

    /// 瞬态帧退出时回滚该帧期间给其他节点打上的 `cycle=true`：若外层父帧同样处于瞬态，
    /// 则上抛到最外层瞬态帧退出后再统一对照已提交图唤醒，避免把非环路同伴（无论毒化还是
    /// 捕获 `GraphCycle` 后提交兜底值的干净节点）永久留在过期状态。
    pub(super) fn release_transient_tainted_peers(&mut self, tainted_peers: Vec<u32>) {
        if tainted_peers.is_empty() {
            return;
        }
        if let Some(parent) = self.computing.last_mut()
            && parent.hit_untracked_cycle
        {
            parent.tainted_cycle_peers.extend(tainted_peers);
            return;
        }
        let mut to_wake: Vec<u32> = tainted_peers
            .into_iter()
            .filter(|&peer| {
                let idx = self.memo_index(peer);
                self.memos.get(idx).is_some_and(|cell| {
                    let word = cell.word;
                    !word.disposed()
                        && !word.computing()
                        && word.cycle()
                        && !self.memo_in_live_cycle(peer)
                })
            })
            .collect();
        if to_wake.is_empty() {
            return;
        }
        to_wake.sort_unstable();
        to_wake.dedup();
        let stamp = self.alloc_inv_walk_stamp();
        for peer in to_wake {
            self.wake_memo_slot(peer, stamp);
        }
        self.flush_inv_walk_consumers(stamp);
    }

    /// 分配连续 `count` 个 memo 遍历 stamp，仅在溢出回绕时清零 `memo_walk_seen`。
    fn alloc_memo_walk_stamps(&self, count: u32) -> u32 {
        debug_assert!(count >= 1);
        let mut seen = self.memo_walk_seen.borrow_mut();
        let base = match self.memo_walk_stamp.get().checked_add(1) {
            Some(start) if start.checked_add(count - 1).is_some() => start,
            _ => {
                seen.fill(0);
                1
            }
        };
        self.memo_walk_stamp.set(base + count - 1);
        if seen.len() < self.memos.len() {
            seen.resize(self.memos.len(), 0);
        }
        base
    }

    /// 枚举 `memo` 在活跃依赖图中的出边：正在计算的节点使用求值栈上的实时依赖与追踪子帧，
    /// 其余节点使用已提交的 `memo_deps`。
    fn for_each_live_memo_dep(&self, memo: u32, mut f: impl FnMut(u32)) {
        let cell = &self.memos[self.memo_index(memo)];
        if cell.word.computing() {
            if let Some(pos) = self.computing.iter().rposition(|frame| frame.memo == memo) {
                for key in &self.computing[pos].deps {
                    if let DepKey::Memo(dep) = *key {
                        f(dep);
                    }
                }
                if let Some(next) = self.computing.get(pos + 1)
                    && next.tracked_from_parent
                {
                    f(next.memo);
                }
            }
            return;
        }
        for key in self.memo_deps.slice(cell.word.list()) {
            if let DepKey::Memo(dep) = *key {
                f(dep);
            }
        }
    }

    /// 沿活跃依赖图从 `source` 出发做单次双 stamp 前向可达标记（不预标 `source` 本身），
    /// 返回 `(clean_stamp, any_stamp)`：
    /// - `seen[idx] == clean_stamp` 表示存在全未毒化前向路径（干净捕获环同伴仅在此条件下跳过，
    ///   因为被毒化节点阻断的路径不会把失效反传回 `source`）；
    /// - `seen[idx] == clean_stamp || seen[idx] == any_stamp` 表示存在任意活跃前向路径（供已毒化环同伴判定）。
    pub(super) fn mark_forward_reachability_stamps(&self, source: u32) -> (u32, u32) {
        let base = self.alloc_memo_walk_stamps(2);
        let (clean_stamp, any_stamp) = (base, base + 1);
        let mut seen = self.memo_walk_seen.borrow_mut();
        let mut stack = self.memo_walk_stack.borrow_mut();
        let mut poisoned_frontier = self.memo_poison_scratch.borrow_mut();
        stack.clear();
        poisoned_frontier.clear();
        self.for_each_live_memo_dep(source, |dep| stack.push(dep));
        while let Some(curr) = stack.pop() {
            let idx = self.memo_index(curr);
            let Some(cell) = self.memos.get(idx) else {
                continue;
            };
            if cell.word.disposed() || seen[idx] == clean_stamp {
                continue;
            }
            if cell.word.poisoned() {
                if seen[idx] != any_stamp {
                    seen[idx] = any_stamp;
                    poisoned_frontier.push(curr);
                }
                continue;
            }
            seen[idx] = clean_stamp;
            self.for_each_live_memo_dep(curr, |dep| stack.push(dep));
        }
        while let Some(curr) = poisoned_frontier.pop() {
            self.for_each_live_memo_dep(curr, |dep| {
                let idx = self.memo_index(dep);
                let Some(cell) = self.memos.get(idx) else {
                    return;
                };
                if cell.word.disposed() || seen[idx] == clean_stamp || seen[idx] == any_stamp {
                    return;
                }
                seen[idx] = any_stamp;
                poisoned_frontier.push(dep);
            });
        }
        (clean_stamp, any_stamp)
    }

    /// 沿活跃依赖图从 `source` 出发做前向可达标记（不预标 `source` 本身），返回本次 stamp。
    pub(super) fn mark_forward_reachable_memos(&self, source: u32) -> u32 {
        let stamp = self.alloc_memo_walk_stamps(1);
        let mut seen = self.memo_walk_seen.borrow_mut();
        let mut stack = self.memo_walk_stack.borrow_mut();
        stack.clear();
        self.for_each_live_memo_dep(source, |dep| stack.push(dep));
        while let Some(curr) = stack.pop() {
            let idx = self.memo_index(curr);
            let Some(cell) = self.memos.get(idx) else {
                continue;
            };
            if cell.word.disposed() || seen[idx] == stamp {
                continue;
            }
            seen[idx] = stamp;
            self.for_each_live_memo_dep(curr, |dep| stack.push(dep));
        }
        stamp
    }

    /// `target` 在当前活跃依赖图中是否仍处于非空有向环路中。
    fn memo_in_live_cycle(&self, target: u32) -> bool {
        let stamp = self.mark_forward_reachable_memos(target);
        self.memo_walk_seen.borrow()[self.memo_index(target)] == stamp
    }

    /// 收集位于 `id ->* computing[tracked_root..]` 路径交集上的全部已毒化环成员，
    /// 排除无关毒化旁支、干净节点与跨越未追踪边界的祖先帧。
    pub(super) fn collect_poisoned_cycle_members(&self, id: u32, tracked_root: usize) -> Vec<u32> {
        let base = self.alloc_memo_walk_stamps(2);
        let (fwd_stamp, bwd_stamp) = (base, base + 1);
        let mut seen = self.memo_walk_seen.borrow_mut();
        let mut stack = self.memo_walk_stack.borrow_mut();
        stack.clear();
        let mut hits = Vec::new();
        let id_idx = self.memo_index(id);
        seen[id_idx] = fwd_stamp;
        stack.push(id);
        while let Some(curr) = stack.pop() {
            let list = self.memos[self.memo_index(curr)].word.list();
            for key in self.memo_deps.slice(list) {
                let DepKey::Memo(dep) = *key else {
                    continue;
                };
                let idx = self.memo_index(dep);
                let Some(cell) = self.memos.get(idx) else {
                    continue;
                };
                if cell.word.disposed() {
                    continue;
                }
                if cell.word.computing() {
                    if self
                        .computing
                        .iter()
                        .rposition(|frame| frame.memo == dep)
                        .is_some_and(|pos| pos >= tracked_root)
                        && !hits.contains(&dep)
                    {
                        hits.push(dep);
                    }
                    continue;
                }
                if seen[idx] != fwd_stamp {
                    seen[idx] = fwd_stamp;
                    stack.push(dep);
                }
            }
        }
        if hits.is_empty() {
            return Vec::new();
        }
        let mut poisoned = Vec::new();
        stack.extend(hits);
        while let Some(curr) = stack.pop() {
            let Some(parents) = self.reverse.get(&DepKey::Memo(curr)) else {
                continue;
            };
            for &parent in parents {
                let idx = self.memo_index(parent);
                if seen[idx] != fwd_stamp {
                    continue;
                }
                seen[idx] = bwd_stamp;
                stack.push(parent);
                if self.memos[idx].word.poisoned() {
                    poisoned.push(parent);
                }
            }
        }
        poisoned
    }

    /// 移除边 `source -> dropped_memos` 后，唤醒曾经过该边成环、现已不在任何活跃环中的
    /// 毒化环成员，避免捕获 `GraphCycle` 且值不变或来源卸载时把同伴永久锁死在 `GraphCycle`。
    pub(crate) fn wake_broken_cycle_peers(
        &mut self,
        source: u32,
        dropped_memos: &[u32],
        allow_disposed_bridges: bool,
    ) {
        if dropped_memos.is_empty() || self.cycle_memo_count == 0 {
            return;
        }
        let candidates = {
            let base = self.alloc_memo_walk_stamps(2);
            let (fwd_stamp, bwd_stamp) = (base, base + 1);
            let mut seen = self.memo_walk_seen.borrow_mut();
            let mut stack = self.memo_walk_stack.borrow_mut();
            stack.clear();
            for &dep in dropped_memos {
                let idx = self.memo_index(dep);
                let Some(cell) = self.memos.get(idx) else {
                    continue;
                };
                if (!allow_disposed_bridges && cell.word.disposed()) || seen[idx] == fwd_stamp {
                    continue;
                }
                seen[idx] = fwd_stamp;
                stack.push(dep);
            }
            while let Some(curr) = stack.pop() {
                let list = self.memos[self.memo_index(curr)].word.list();
                for key in self.memo_deps.slice(list) {
                    let DepKey::Memo(next) = *key else {
                        continue;
                    };
                    let idx = self.memo_index(next);
                    let Some(cell) = self.memos.get(idx) else {
                        continue;
                    };
                    if (!allow_disposed_bridges && cell.word.disposed()) || seen[idx] == fwd_stamp {
                        continue;
                    }
                    seen[idx] = fwd_stamp;
                    stack.push(next);
                }
            }
            let src_idx = self.memo_index(source);
            if seen[src_idx] != fwd_stamp {
                return;
            }
            let mut candidates = Vec::new();
            seen[src_idx] = bwd_stamp;
            stack.push(source);
            while let Some(curr) = stack.pop() {
                let Some(parents) = self.reverse.get(&DepKey::Memo(curr)) else {
                    continue;
                };
                for &parent in parents {
                    let idx = self.memo_index(parent);
                    if seen[idx] != fwd_stamp {
                        continue;
                    }
                    seen[idx] = bwd_stamp;
                    stack.push(parent);
                    let word = self.memos[idx].word;
                    if parent != source && !word.disposed() && !word.computing() && word.cycle() {
                        candidates.push(parent);
                    }
                }
            }
            candidates
        };
        if candidates.is_empty() {
            return;
        }
        let to_wake: Vec<u32> = candidates
            .into_iter()
            .filter(|&memo| !self.memo_in_live_cycle(memo))
            .collect();
        if to_wake.is_empty() {
            return;
        }
        let stamp = self.alloc_inv_walk_stamp();
        for memo in to_wake {
            self.wake_memo_slot(memo, stamp);
        }
        self.flush_inv_walk_consumers(stamp);
    }

    /// `abort_memo` 未捕获到任何存活依赖时，保留非环路旧依赖（保障非环路 panic-before-read
    /// 恢复），同时裁剪掉仍能沿 `reverse` 回到 `id` 的旧 `DepKey::Memo` 环路边并唤醒断环同伴，
    /// 防止残留幽灵边在后续读取中触发伪 `HitsComputing`。
    pub(super) fn prune_cyclic_memo_deps(&mut self, id: u32) {
        let list = self.memos[self.memo_index(id)].word.list();
        let old_len = self.memo_deps.len(list);
        if old_len == 0 {
            return;
        }
        let has_memo_dep = (0..old_len)
            .any(|offset| matches!(self.memo_deps.entry(list, offset), DepKey::Memo(_)));
        if !has_memo_dep {
            return;
        }
        let kept = {
            let stamp = self.alloc_memo_walk_stamps(1);
            let mut seen = self.memo_walk_seen.borrow_mut();
            let mut stack = self.memo_walk_stack.borrow_mut();
            stack.clear();
            let id_idx = self.memo_index(id);
            seen[id_idx] = stamp;
            stack.push(id);
            while let Some(curr) = stack.pop() {
                let Some(parents) = self.reverse.get(&DepKey::Memo(curr)) else {
                    continue;
                };
                for &parent in parents {
                    let idx = self.memo_index(parent);
                    let Some(cell) = self.memos.get(idx) else {
                        continue;
                    };
                    if cell.word.disposed() || seen[idx] == stamp {
                        continue;
                    }
                    seen[idx] = stamp;
                    stack.push(parent);
                }
            }
            let mut kept = Vec::with_capacity(old_len);
            for offset in 0..old_len {
                let key = self.memo_deps.entry(list, offset);
                if let DepKey::Memo(dep) = key
                    && seen[self.memo_index(dep)] == stamp
                {
                    continue;
                }
                kept.push(key);
            }
            kept
        };
        if kept.len() < old_len {
            self.replace_memo_deps(id, &kept);
        }
    }

    /// 该 memo 的 memo 依赖（传递闭包）里是否还有未结算的节点。
    ///
    /// 失效只标直接消费者；flush 的 worklist 会把变化逐级传播。事件阶段读取
    /// 一个仍 clean 的下游 memo 时，必须沿订阅边确认上游已经结算，否则会拿到
    /// 旧缓存。这里只遍历 memo 边，源（Signal/Field/Rows）的变化已经直接标脏。
    pub(crate) fn memo_deps_unsettled(&self, id: u32) -> bool {
        !matches!(self.memo_deps_status(id), DepsStatus::Settled)
    }

    /// 精确区分 clean memo 依赖的三种状态：已稳态、存在脏/已释放上游须重算、
    /// 或仅命中当前计算栈祖先（供非追踪 `try_get_once()` 直接返回 `GraphCycle` 而不污染目标）。
    pub(super) fn memo_deps_status(&self, id: u32) -> DepsStatus {
        let (needs_recompute, mut min_tracked, mut min_untracked_boundary, poisoned_len) = {
            let stamp = self.alloc_memo_walk_stamps(1);
            let mut seen = self.memo_walk_seen.borrow_mut();
            let mut stack = self.memo_walk_stack.borrow_mut();
            stack.clear();
            let mut poisoned_memos = self.memo_poison_scratch.borrow_mut();
            poisoned_memos.clear();
            let list = self.memos[self.memo_index(id)].word.list();
            stack.extend(
                self.memo_deps
                    .slice(list)
                    .iter()
                    .filter_map(|key| match key {
                        DepKey::Memo(dep) => Some(*dep),
                        _ => None,
                    }),
            );
            let mut needs_recompute = false;
            let mut min_tracked: Option<usize> = None;
            let mut min_untracked_boundary: Option<usize> = None;
            while let Some(memo) = stack.pop() {
                let index = self.memo_index(memo);
                if seen[index] == stamp {
                    continue;
                }
                seen[index] = stamp;
                let cell = &self.memos[index];
                if cell.word.disposed() {
                    needs_recompute = true;
                    break;
                }
                if cell.word.computing() {
                    let pos = self.computing.iter().rposition(|frame| frame.memo == memo);
                    debug_assert!(pos.is_some(), "computing memo must exist on active stack");
                    if let Some(pos) = pos {
                        if let Some(boundary) = self.transient_boundary_for(pos) {
                            min_untracked_boundary = Some(
                                min_untracked_boundary.map_or(boundary, |cur| cur.min(boundary)),
                            );
                        } else {
                            min_tracked = Some(min_tracked.map_or(pos, |cur| cur.min(pos)));
                        }
                    }
                    continue;
                }
                if cell.word.poisoned() {
                    // 无论毒化上游是否带旧缓存，都统一由 `poison_deps_state` 探测是否
                    // 需要重试或命中计算栈，既覆盖多跳严格读恢复，也避免稳态毒化反复重算。
                    poisoned_memos.push(memo);
                    continue;
                }
                if cell.word.dirty() {
                    needs_recompute = true;
                    break;
                }
                let list = cell.word.list();
                stack.extend(
                    self.memo_deps
                        .slice(list)
                        .iter()
                        .filter_map(|key| match key {
                            DepKey::Memo(dep) => Some(*dep),
                            _ => None,
                        }),
                );
            }
            (
                needs_recompute,
                min_tracked,
                min_untracked_boundary,
                poisoned_memos.len(),
            )
        };
        if needs_recompute {
            return DepsStatus::NeedsRecompute;
        }
        for i in 0..poisoned_len {
            let p = self.memo_poison_scratch.borrow()[i];
            match self.poison_deps_state(p) {
                PoisonDepsState::Retry => return DepsStatus::NeedsRecompute,
                PoisonDepsState::HitsComputing {
                    min_tracked: p_min,
                    min_untracked_boundary: p_untracked,
                } => {
                    if let Some(pos) = p_min {
                        min_tracked = Some(min_tracked.map_or(pos, |cur| cur.min(pos)));
                    }
                    if let Some(boundary) = p_untracked {
                        min_untracked_boundary =
                            Some(min_untracked_boundary.map_or(boundary, |cur| cur.min(boundary)));
                    }
                }
                PoisonDepsState::Settled => {}
            }
        }
        if min_tracked.is_some() || min_untracked_boundary.is_some() {
            DepsStatus::HitsComputing {
                min_tracked,
                min_untracked_boundary,
            }
        } else {
            DepsStatus::Settled
        }
    }

    /// 探测已毒化 memo `id` 的传递上游：区分稳态、应清毒重试，或命中当前计算栈祖先。
    pub(super) fn poison_deps_state(&self, id: u32) -> PoisonDepsState {
        let stamp = self.alloc_memo_walk_stamps(1);
        let mut seen = self.memo_walk_seen.borrow_mut();
        seen[self.memo_index(id)] = stamp;
        let mut stack = self.memo_walk_stack.borrow_mut();
        stack.clear();
        let list = self.memos[self.memo_index(id)].word.list();
        stack.extend(
            self.memo_deps
                .slice(list)
                .iter()
                .filter_map(|key| match key {
                    DepKey::Memo(dep) => Some(*dep),
                    _ => None,
                }),
        );
        let mut min_tracked: Option<usize> = None;
        let mut min_untracked_boundary: Option<usize> = None;
        while let Some(memo) = stack.pop() {
            let index = self.memo_index(memo);
            if seen[index] == stamp {
                continue;
            }
            seen[index] = stamp;
            let cell = &self.memos[index];
            if cell.word.disposed() {
                return PoisonDepsState::Retry;
            }
            if cell.word.computing() {
                let pos = self.computing.iter().rposition(|frame| frame.memo == memo);
                debug_assert!(pos.is_some(), "computing memo must exist on active stack");
                if let Some(pos) = pos {
                    if let Some(boundary) = self.transient_boundary_for(pos) {
                        min_untracked_boundary =
                            Some(min_untracked_boundary.map_or(boundary, |cur| cur.min(boundary)));
                    } else {
                        min_tracked = Some(min_tracked.map_or(pos, |cur| cur.min(pos)));
                    }
                }
                continue;
            }
            if !cell.word.poisoned() && cell.word.dirty() {
                return PoisonDepsState::Retry;
            }
            let list = cell.word.list();
            stack.extend(
                self.memo_deps
                    .slice(list)
                    .iter()
                    .filter_map(|key| match key {
                        DepKey::Memo(dep) => Some(*dep),
                        _ => None,
                    }),
            );
        }
        if min_tracked.is_some() || min_untracked_boundary.is_some() {
            PoisonDepsState::HitsComputing {
                min_tracked,
                min_untracked_boundary,
            }
        } else {
            PoisonDepsState::Settled
        }
    }

    /// 沿 `reverse` 前向探测 memo 是否可达任何已挂载绑定消费者或存活选择器。
    pub(super) fn memo_reaches_live_consumer(&self, root: u32) -> bool {
        let stamp = self.alloc_memo_walk_stamps(1);
        let mut seen = self.memo_walk_seen.borrow_mut();
        let mut stack = self.memo_walk_stack.borrow_mut();
        stack.clear();
        stack.push(root);
        while let Some(id) = stack.pop() {
            let idx = self.memo_index(id);
            let Some(cell) = self.memos.get(idx) else {
                continue;
            };
            if cell.word.disposed() || seen[idx] == stamp {
                continue;
            }
            seen[idx] = stamp;
            if self
                .consumer_edges
                .get(&DepKey::Memo(id))
                .is_some_and(|edges| !edges.is_empty())
            {
                return true;
            }
            if self.selectors.iter().any(|sel| {
                !sel.disposed && sel.source_memo == id && sel.source_generation == cell.generation
            }) {
                return true;
            }
            if let Some(next_memos) = self.reverse.get(&DepKey::Memo(id)) {
                for &next in next_memos {
                    stack.push(next);
                }
            }
        }
        false
    }
}
