//! 6 态 Push-Pull + Tarjan-Verify 分离内核与原子 SCC 结算引擎（ADR-0099）。
//!
//! 五大核心转移均在此收敛：
//! 1. `push_invalidate`：`Clean -> Dirty/Check` 均摊 $O(1)$ 截断 + UI 消费者与持久化选择器入队；
//! 2. `resolve_memo`：显式 `base_depth` 迭代 `Verify` + 同步 `Eval` + 借用外 `PartialEq`；
//! 3. `handle_active_hit`：统一 4 级活跃栈命中规则（`transient > abort_to > escalate_to_eval`）；
//! 4. `settle_scc`：严格单调 `dfs_index` 原子 SCC 结算（Pass 1a/1b/2，ID 顺序无关）；
//! 5. `clean_frontier_lift`：空捕获 panic-before-read 的前沿提升，维持 `I-STATE` 零例外。

use std::cell::RefCell;
use std::rc::Rc;

use zenui_core::{PanicInfo, catch_panic};
use zenui_presentation::NodeRef;

use super::compact_dep::{CompactDep, CompactDepKind};
use super::consumer_arena::ConsumerHeadStore;
use super::graph::{ComputingFrame, MemoOutcome, MemoState, NO_ABORT_TARGET, SccEntry};
use super::value_slot::{MemoComputeSlot, ValueSlot};
use super::{LINK_NONE, SELECTOR_NONE};
use crate::context::Phase;
use crate::node::ConsumerKind;
use crate::runtime::State;
use crate::signal::REJECTED_SOURCE;

/// `resolve_memo` 的单次解析结果。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ResolveOutcome {
    /// 目标已进入 `Clean` 稳态（`outcome` 可为 `Value`、`Panicked` 或 `Cycle`）。
    SettledClean,
    /// 命中活跃环路（直接回边、叶子 `!track` 窥视或加入开放 SCC）。
    HitCycle,
    /// 跨越非追踪 `try_get_once()` 或已污染祖先边界，已原子回滚。
    TransientAbort,
    /// 命中 `Verifying` 祖先并已安排回退升级。
    AbortToVerify(usize),
    /// 目标已释放、越界或代际不匹配。
    Disposed,
}

/// 迭代循环内需要释放 `RefCell<State>` 借用去执行用户闭包的动作。
enum EvalStep {
    Done(ResolveOutcome),
    RunCompute {
        memo: u32,
        compute: Rc<dyn MemoComputeSlot>,
    },
}

/// `Eval` 完成时是否需要释放 `RefCell<State>` 借用执行用户 `PartialEq::eq`。
enum FinishStep {
    Continue,
    Done(ResolveOutcome),
    RunBoxedEq {
        memo: u32,
        compute: Rc<dyn MemoComputeSlot>,
        old_rc: Rc<dyn std::any::Any>,
        new_rc: Rc<dyn std::any::Any>,
        new_slot: ValueSlot,
    },
}

impl State {
    /// 记录来源值变化版本并执行 `PushInvalidate(dep, None)`；返回是否直接命中已挂载 UI 消费者。
    pub(crate) fn bump_compact(&mut self, dep: CompactDep) -> bool {
        match dep.kind() {
            CompactDepKind::Signal(id) => {
                let ver = self.reactive.alloc_source_version();
                let hot = &mut self.reactive.signals_hot[id as usize];
                hot.version = ver;
                hot.set_bumped(true);
            }
            CompactDepKind::Field(id) => {
                self.reactive.fields.bump_id(id);
            }
            CompactDepKind::SubtreeStructure(slot) => {
                self.reactive.ensure_subtree_slot(slot);
                let ver = self.reactive.alloc_source_version();
                self.reactive.subtree_versions[slot as usize] = ver;
            }
            CompactDepKind::Projection(id) => {
                self.reactive.projections.bump(id);
            }
            CompactDepKind::Rows(slot) => {
                let ver = self.reactive.alloc_source_version();
                self.reactive.rows_versions[slot as usize] = ver;
                self.reactive.rows_bumped[slot as usize] = true;
            }
            CompactDepKind::Appearance => {
                let ver = self.reactive.alloc_source_version();
                self.reactive.appearance_version = ver;
                self.reactive.appearance_bumped = true;
            }
            CompactDepKind::Memo(_) => {}
        }
        let direct = self.push_invalidate(dep, &[]);
        if direct
            && !matches!(
                dep.kind(),
                CompactDepKind::Projection(_) | CompactDepKind::SubtreeStructure(_)
            )
        {
            self.visible_writes = self.visible_writes.wrapping_add(1);
        }
        direct
    }

    /// 标脏某个紧凑依赖源的全部直接 UI 消费者（普通/结构与编辑器）；返回是否命中存活挂载节点。
    pub(crate) fn mark_consumers_dirty_compact(&mut self, dep: CompactDep) -> bool {
        let mut nodes_hit: Vec<(NodeRef, ConsumerKind)> = Vec::new();
        {
            let (arena, view) = self.reactive.consumers_view();
            arena.for_each_consumer(dep, &view, |node, kind| {
                nodes_hit.push((node, kind));
            });
        }
        let mut hit = false;
        for (node, kind) in nodes_hit {
            if let Some(tree) = self.node_tree_of(node) {
                hit = true;
                match kind {
                    ConsumerKind::Binding | ConsumerKind::Editor => {
                        self.mark_value_node_dirty(tree, node);
                    }
                    ConsumerKind::Structural => {
                        self.invalidate_structure_node(tree, node);
                    }
                }
            }
        }
        hit
    }

    /// 等值写入专用 $O(1)$ / $O(E_{\text{editors}})$ 编辑器消费者标脏。
    pub(crate) fn mark_editor_consumers_dirty_compact(&mut self, dep: CompactDep) {
        let mut editors: Vec<NodeRef> = Vec::new();
        {
            let (arena, view) = self.reactive.consumers_view();
            if !view.has_editor_consumer(dep) {
                return;
            }
            arena.for_each_editor_consumer(dep, &view, |node| {
                editors.push(node);
            });
        }
        for node in editors {
            if let Some(tree) = self.node_tree_of(node) {
                self.mark_value_node_dirty(tree, node);
            }
        }
    }

    /// 将挂在 `memo` 上的全部存活选择器入队 `State::dirty_selectors`（按 `in_dirty_queue` 去重）。
    pub(crate) fn enqueue_memo_selectors(&mut self, memo: u32) {
        if !self.reactive.memos_hot[memo as usize].has_selectors() {
            return;
        }
        let Some(&head) = self.reactive.memo_selectors_head.get(&memo) else {
            return;
        };
        let mut curr = head;
        while curr != SELECTOR_NONE {
            let sel = &mut self.selectors[curr as usize];
            let next = sel.next_for_memo;
            if !sel.disposed && !sel.in_dirty_queue {
                sel.in_dirty_queue = true;
                self.dirty_selectors.push((curr, sel.generation));
            }
            curr = next;
        }
    }

    /// 规则 1：`PushInvalidate(key, exclude)`（均摊 $O(1)$ 截断，严格维持 `I-STATE` 与 `I-CONSUMER`）。
    ///
    /// 返回是否直接命中 `key` 自身的存活 UI 消费者。
    pub(crate) fn push_invalidate(&mut self, key: CompactDep, exclude: &[u32]) -> bool {
        let direct_hit = self.mark_consumers_dirty_compact(key);
        if let Some(memo) = key.as_memo() {
            self.enqueue_memo_selectors(memo);
        }

        self.reactive.push_stack.clear();

        // 1) 直接 memo 订阅者：Clean -> Dirty（并入栈继续向下推 Check）；Check -> Dirty 直接截断。
        let mut link = self.reactive.subs_head_of(key);
        while link != LINK_NONE {
            let entry = self.reactive.links.get(link);
            let sub = entry.sub;
            link = entry.next_sub;
            if exclude.contains(&sub) {
                continue;
            }
            let hot = self.reactive.memos_hot[sub as usize];
            if hot.disposed() {
                continue;
            }
            match hot.state() {
                MemoState::Verifying | MemoState::Evaluating => {
                    if let Some(frame) =
                        self.reactive.stack.iter_mut().rev().find(|f| f.memo == sub)
                    {
                        frame.set_pre_state(MemoState::Dirty);
                        if frame.is_eval() {
                            let scc_pos = frame.scc_pos as usize;
                            if let Some(scc) = self.reactive.scc_stack.get_mut(scc_pos) {
                                debug_assert_eq!(scc.memo, sub);
                                scc.set_pre_state(MemoState::Dirty);
                            }
                        }
                    }
                }
                MemoState::SccPending => {
                    if let Some(scc) = self
                        .reactive
                        .scc_stack
                        .iter_mut()
                        .rev()
                        .find(|e| e.memo == sub)
                    {
                        scc.set_pre_state(MemoState::Dirty);
                    }
                }
                MemoState::Dirty => {}
                MemoState::Check => {
                    self.reactive.memos_hot[sub as usize].set_state(MemoState::Dirty);
                }
                MemoState::Clean => {
                    self.reactive.memos_hot[sub as usize].set_state(MemoState::Dirty);
                    self.mark_consumers_dirty_compact(CompactDep::memo(sub));
                    self.enqueue_memo_selectors(sub);
                    self.reactive.push_stack.push(sub);
                }
            }
        }

        // 2) 多跳下游：Clean -> Check（若 outcome == Cycle 则 Dirty）；遇任意非 Clean 立即截断。
        while let Some(curr) = self.reactive.push_stack.pop() {
            let mut sub_link = self.reactive.memos_hot[curr as usize].subs_head();
            while sub_link != LINK_NONE {
                let entry = self.reactive.links.get(sub_link);
                let next = entry.sub;
                sub_link = entry.next_sub;
                if exclude.contains(&next) {
                    continue;
                }
                let hot = self.reactive.memos_hot[next as usize];
                if hot.disposed() || hot.state() != MemoState::Clean {
                    continue;
                }
                let target_state = if hot.outcome() == MemoOutcome::Cycle {
                    MemoState::Dirty
                } else {
                    MemoState::Check
                };
                self.reactive.memos_hot[next as usize].set_state(target_state);
                self.mark_consumers_dirty_compact(CompactDep::memo(next));
                self.enqueue_memo_selectors(next);
                self.reactive.push_stack.push(next);
            }
        }

        direct_hit
    }

    /// 规则 2：统一 4 级活跃栈命中规则（命中 `Verifying | Evaluating | SccPending`）。
    fn handle_active_hit(&mut self, target: u32, track: bool) -> ResolveOutcome {
        let target_state = self.reactive.memos_hot[target as usize].state();
        debug_assert!(target_state.is_active());

        // 定位 anchor_pos 与 target_low（用于 Priority 4）。
        let (anchor_pos, target_low) = match target_state {
            MemoState::Verifying | MemoState::Evaluating => {
                let pos = self
                    .reactive
                    .stack
                    .iter()
                    .rposition(|f| f.memo == target)
                    .expect("Verifying/Evaluating memo must be on stack");
                let low = self.reactive.stack[pos].dfs_index;
                (pos, low)
            }
            MemoState::SccPending => {
                let scc_low = self
                    .reactive
                    .scc_stack
                    .iter()
                    .rev()
                    .find(|e| e.memo == target)
                    .expect("SccPending memo must be on scc_stack")
                    .lowlink();
                let pos = self
                    .reactive
                    .stack
                    .iter()
                    .rposition(|f| f.is_eval() && f.dfs_index <= scc_low)
                    .expect("I-TARJAN(4): SccPending must have an active Eval ancestor");
                (pos, scc_low)
            }
            _ => unreachable!("handled by caller"),
        };

        // Priority 1：计算 TransientBoundary(anchor_pos) = min(u*, p*)。
        let top_idx = self.reactive.stack.len().saturating_sub(1);
        let u_star = ((anchor_pos + 1)..=top_idx)
            .find(|&idx| !self.reactive.stack[idx].tracked_from_parent());
        let p_star = (anchor_pos..=top_idx).find(|&idx| self.reactive.stack[idx].is_transient());
        let boundary = match (u_star, p_star) {
            (Some(u), Some(p)) => Some(u.min(p)),
            (Some(u), None) => Some(u),
            (None, Some(p)) => Some(p),
            (None, None) => None,
        };
        if let Some(b0) = boundary {
            for frame in &mut self.reactive.stack[b0..=top_idx] {
                frame.set_transient();
            }
            return ResolveOutcome::TransientAbort;
        }

        // Priority 2：叶子 `!track` 窥视（不记依赖、不改 lowlink、不污染外层）。
        if !track {
            return ResolveOutcome::HitCycle;
        }

        // Priority 3：活跃区间含 `Verifying` 帧 — 升级最外层 Verifying 并中止内层。
        if let Some(v_first) =
            (anchor_pos..=top_idx).find(|&idx| !self.reactive.stack[idx].is_eval())
        {
            self.reactive.stack[v_first].set_escalate_to_eval(true);
            for frame in &mut self.reactive.stack[(v_first + 1)..=top_idx] {
                frame.note_abort_to(v_first as u32);
            }
            return ResolveOutcome::AbortToVerify(v_first);
        }

        // Priority 4：纯连续追踪 `Evaluating` 区间 — 更新 Tarjan lowlink 并记录依赖/自环。
        let top = self.reactive.stack.last_mut().expect("non-empty stack");
        if target_low < top.lowlink {
            top.lowlink = target_low;
        }
        if target == top.memo {
            top.set_self_cycle();
        } else {
            self.reactive.note_dep_if_eval(CompactDep::memo(target));
        }
        ResolveOutcome::HitCycle
    }

    /// 将 `scc_stack[scc_pos..]` 原子回滚到各自 `pre_state` 并清理暂存依赖与 panic。
    fn rollback_scc_from(&mut self, scc_pos: usize) {
        // `scc_pending_deps` 按 DFS 后序写入 `scc_deps_buf`，弹出时取最小起始偏移一次截断。
        let mut min_deps_start = self.reactive.scc_deps_buf.len();
        while self.reactive.scc_stack.len() > scc_pos {
            let entry = self.reactive.scc_stack.pop().expect("non-empty scc_stack");
            let (deps_start, _deps_end) = self
                .reactive
                .scc_pending_deps
                .pop()
                .expect("parallel scc_pending_deps");
            if deps_start != u32::MAX {
                min_deps_start = min_deps_start.min(deps_start as usize);
            }
            self.reactive.scc_panics.remove(&entry.memo);
            let hot = &mut self.reactive.memos_hot[entry.memo as usize];
            if !hot.disposed() {
                hot.set_state(entry.pre_state());
            }
        }
        if min_deps_start < self.reactive.scc_deps_buf.len() {
            self.reactive
                .defer_field_reclaims_from_scc_buf(min_deps_start);
            self.reactive.scc_deps_buf.truncate(min_deps_start);
        }
    }

    /// 规则 3：迭代步进一次（在持有 `State` 借用内运行，仅在需要调用用户闭包时返回 `RunCompute`）。
    #[inline(never)]
    fn step_resolve_stack(&mut self, base_depth: usize, track: bool) -> EvalStep {
        while self.reactive.stack.len() > base_depth {
            let top = *self.reactive.stack.last().expect("stack > base_depth");

            // 退出优先级 1：transient（最高优先级）
            if top.is_transient() {
                let frame = self.reactive.stack.pop().expect("pop transient");
                if frame.is_eval() {
                    let start = frame.deps_start as usize;
                    self.reactive.defer_field_reclaims_from_eval_buf(start);
                    self.reactive.eval_deps_buf.truncate(start);
                    self.rollback_scc_from(frame.scc_pos as usize);
                    self.phase = frame.previous_phase();
                } else {
                    self.reactive.memos_hot[frame.memo as usize].set_state(frame.pre_state());
                }
                self.reactive.finish_if_stack_empty();
                if self.reactive.stack.len() == base_depth {
                    return EvalStep::Done(ResolveOutcome::TransientAbort);
                }
                continue;
            }

            // 退出优先级 2：abort_to（次高优先级，高于 escalate_to_eval）
            if top.abort_to != NO_ABORT_TARGET {
                let target_idx = top.abort_to as usize;
                let frame = self.reactive.stack.pop().expect("pop abort_to");
                if frame.is_eval() {
                    let start = frame.deps_start as usize;
                    self.reactive.defer_field_reclaims_from_eval_buf(start);
                    self.reactive.eval_deps_buf.truncate(start);
                    self.rollback_scc_from(frame.scc_pos as usize);
                    self.phase = frame.previous_phase();
                } else {
                    self.reactive.memos_hot[frame.memo as usize].set_state(frame.pre_state());
                }
                self.reactive.finish_if_stack_empty();
                if self.reactive.stack.len() == base_depth {
                    return EvalStep::Done(ResolveOutcome::AbortToVerify(target_idx));
                }
                continue;
            }

            // 退出优先级 3：Verifying 帧原位升级为 Evaluating，并释放借用调用用户闭包。
            if !top.is_eval() && top.escalate_to_eval() {
                let memo = top.memo;
                let Some(compute) = self.reactive.memos_compute[memo as usize].clone() else {
                    let frame = self.reactive.stack.pop().expect("pop missing compute");
                    self.reactive.memos_hot[memo as usize].set_state(frame.pre_state());
                    self.reactive.finish_if_stack_empty();
                    return EvalStep::Done(ResolveOutcome::Disposed);
                };
                self.reactive.next_dfs_index = self.reactive.next_dfs_index.saturating_add(1);
                let dfs_index = self.reactive.next_dfs_index;
                debug_assert!(dfs_index < (1 << 24), "Tarjan dfs_index overflow");
                let deps_start = u32::try_from(self.reactive.eval_deps_buf.len())
                    .expect("eval_deps_buf overflow");
                let scc_pos =
                    u32::try_from(self.reactive.scc_stack.len()).expect("scc_stack overflow");
                self.reactive
                    .scc_stack
                    .push(SccEntry::new(memo, dfs_index, top.pre_state()));
                self.reactive.scc_pending_deps.push((u32::MAX, u32::MAX));
                self.reactive
                    .stack
                    .last_mut()
                    .expect("top frame")
                    .enter_eval(deps_start, scc_pos, dfs_index);
                self.reactive.memos_hot[memo as usize].set_state(MemoState::Evaluating);
                self.phase = Phase::Memo;
                return EvalStep::RunCompute { memo, compute };
            }

            // 若当前栈顶为 Verify 且已被上游 PushInvalidate 升至 Dirty，直接升级重算。
            if !top.is_eval() && top.pre_state() == MemoState::Dirty {
                self.reactive
                    .stack
                    .last_mut()
                    .expect("top frame")
                    .set_escalate_to_eval(true);
                continue;
            }

            // Verify 依赖逐边校验循环（严格按 Link32 首次读取序，O(1) Rust 栈深）。
            debug_assert!(!top.is_eval());
            let cursor = top.verify_cursor;
            if cursor == LINK_NONE {
                // 全部依赖均 Clean 且 seen_version 完全匹配 → 零重算翻回 Clean！
                let frame = self.reactive.stack.pop().expect("pop verified clean");
                self.reactive.memos_hot[frame.memo as usize].set_state(MemoState::Clean);
                self.reactive.finish_if_stack_empty();
                if self.reactive.stack.len() == base_depth {
                    if track {
                        self.reactive.note_dep_if_eval(CompactDep::memo(frame.memo));
                    }
                    return EvalStep::Done(ResolveOutcome::SettledClean);
                }
                continue;
            }

            let link = *self.reactive.links.get(cursor);
            let dep = link.dep.expect("live link carries dep");
            let seen_ver = link.seen_version;
            let next_link = link.next_dep;

            match dep.kind() {
                CompactDepKind::Memo(dep_memo) => {
                    let dep_hot = self.reactive.memos_hot.get(dep_memo as usize).copied();
                    let Some(dep_hot) = dep_hot else {
                        let top_mut = self.reactive.stack.last_mut().expect("top");
                        top_mut.set_pre_state(MemoState::Dirty);
                        top_mut.set_escalate_to_eval(true);
                        continue;
                    };
                    if dep_hot.disposed() {
                        let top_mut = self.reactive.stack.last_mut().expect("top");
                        top_mut.set_pre_state(MemoState::Dirty);
                        top_mut.set_escalate_to_eval(true);
                        continue;
                    }
                    match dep_hot.state() {
                        MemoState::Clean => {
                            if self.reactive.full_outcome_rev(dep_memo) != seen_ver {
                                let top_mut = self.reactive.stack.last_mut().expect("top");
                                top_mut.set_pre_state(MemoState::Dirty);
                                top_mut.set_escalate_to_eval(true);
                            } else {
                                self.reactive.stack.last_mut().expect("top").verify_cursor =
                                    next_link;
                            }
                        }
                        MemoState::Verifying | MemoState::Evaluating | MemoState::SccPending => {
                            // Verify 顺着 Link32 追踪边访问，track 恒为 true。
                            let _ = self.handle_active_hit(dep_memo, true);
                        }
                        MemoState::Check => {
                            // 保持父 verify_cursor 不动，待 dep_memo 结算为 Clean 后下一轮再核对版本。
                            let dep_cursor = dep_hot.deps_head();
                            self.reactive.memos_hot[dep_memo as usize]
                                .set_state(MemoState::Verifying);
                            self.reactive.stack.push(ComputingFrame::new_verify(
                                dep_memo,
                                MemoState::Check,
                                dep_cursor,
                                true,
                                false,
                                self.phase,
                            ));
                        }
                        MemoState::Dirty => {
                            let dep_cursor = dep_hot.deps_head();
                            self.reactive.memos_hot[dep_memo as usize]
                                .set_state(MemoState::Verifying);
                            self.reactive.stack.push(ComputingFrame::new_verify(
                                dep_memo,
                                MemoState::Dirty,
                                dep_cursor,
                                true,
                                true,
                                self.phase,
                            ));
                        }
                    }
                }
                _ => {
                    if self.reactive.dep_is_disposed(dep)
                        || self.reactive.dep_version(dep) != seen_ver
                    {
                        let top_mut = self.reactive.stack.last_mut().expect("top");
                        top_mut.set_pre_state(MemoState::Dirty);
                        top_mut.set_escalate_to_eval(true);
                    } else {
                        self.reactive.stack.last_mut().expect("top").verify_cursor = next_link;
                    }
                }
            }
        }
        EvalStep::Done(ResolveOutcome::SettledClean)
    }

    /// 退出优先级 1 & 2 公共回滚路径：`finish_eval_compute` 与 `finish_boxed_eq` 共享同一实现。
    fn abort_eval_frame(
        &mut self,
        discarded_slot: Option<ValueSlot>,
        base_depth: usize,
    ) -> FinishStep {
        let frame = self.reactive.stack.pop().expect("pop aborted eval");
        let outcome = if frame.is_transient() {
            ResolveOutcome::TransientAbort
        } else {
            ResolveOutcome::AbortToVerify(frame.abort_to as usize)
        };
        if let Some(slot) = discarded_slot
            && let Some(drop_item) = slot.into_pending_drop()
        {
            self.pending_value_drops.push(drop_item);
        }
        let start = frame.deps_start as usize;
        self.reactive.defer_field_reclaims_from_eval_buf(start);
        self.reactive.eval_deps_buf.truncate(start);
        self.rollback_scc_from(frame.scc_pos as usize);
        self.phase = frame.previous_phase();
        self.reactive.finish_if_stack_empty();
        if self.reactive.stack.len() == base_depth {
            FinishStep::Done(outcome)
        } else {
            FinishStep::Continue
        }
    }

    /// 规则 4：`Eval` 闭包返回后的状态提交入口（含退出优先级、开放 SCC、原子 `SettleSCC`、
    /// 内联快速等价与借用外 `PartialEq::eq` 调度）。
    #[inline(never)]
    fn finish_eval_compute(
        &mut self,
        memo: u32,
        compute: Rc<dyn MemoComputeSlot>,
        result: Result<ValueSlot, PanicInfo>,
        base_depth: usize,
        track: bool,
    ) -> FinishStep {
        let top = *self.reactive.stack.last().expect("eval top frame");
        debug_assert_eq!(top.memo, memo);
        debug_assert!(top.is_eval());

        // 退出优先级 1 & 2：transient > abort_to
        if top.is_transient() || top.abort_to != NO_ABORT_TARGET {
            return self.abort_eval_frame(result.ok(), base_depth);
        }

        // 分支 A：lowlink < dfs_index — 开放 SCC 非根成员，暂存 SccPending 等根统一结算。
        if top.lowlink < top.dfs_index {
            let frame = self.reactive.stack.pop().expect("pop scc member");
            self.phase = frame.previous_phase();
            let scc_pos = frame.scc_pos as usize;
            let buf_start =
                u32::try_from(self.reactive.scc_deps_buf.len()).expect("scc_deps_buf overflow");
            let deps_start = frame.deps_start as usize;
            self.reactive
                .scc_deps_buf
                .extend_from_slice(&self.reactive.eval_deps_buf[deps_start..]);
            let buf_end =
                u32::try_from(self.reactive.scc_deps_buf.len()).expect("scc_deps_buf overflow");
            self.reactive.eval_deps_buf.truncate(deps_start);

            let scc_entry = &mut self.reactive.scc_stack[scc_pos];
            scc_entry.set_lowlink(frame.lowlink);
            if frame.self_cycle() {
                scc_entry.set_self_cycle();
            }
            self.reactive.scc_pending_deps[scc_pos] = (buf_start, buf_end);

            match result {
                Ok(slot) => {
                    if let Some(drop_item) = slot.into_pending_drop() {
                        self.pending_value_drops.push(drop_item);
                    }
                }
                Err(panic) => {
                    self.reactive.scc_panics.insert(memo, panic);
                }
            }
            self.reactive.memos_hot[memo as usize].set_state(MemoState::SccPending);

            // 若直接调用方是外层 Eval，必须立即传播 lowlink 并无条件登记对该成员的依赖边。
            if let Some(parent) = self.reactive.stack.last_mut()
                && parent.is_eval()
            {
                if frame.lowlink < parent.lowlink {
                    parent.lowlink = frame.lowlink;
                }
                if self.reactive.stack.len() == base_depth && track {
                    self.reactive.note_dep_if_eval(CompactDep::memo(memo));
                }
            }
            if self.reactive.stack.len() == base_depth {
                return FinishStep::Done(ResolveOutcome::HitCycle);
            }
            return FinishStep::Continue;
        }

        // 分支 B：lowlink == dfs_index 且存在非平凡强连通分量（成员数 > 1 或自环）→ 原子 SettleSCC(S)。
        let scc_pos = top.scc_pos as usize;
        let is_nontrivial_scc = self.reactive.scc_stack.len() > scc_pos + 1 || top.self_cycle();
        if is_nontrivial_scc {
            self.settle_scc(memo, result, base_depth, track);
            if self.reactive.stack.len() == base_depth {
                return FinishStep::Done(ResolveOutcome::SettledClean);
            }
            return FinishStep::Continue;
        }

        // 无环 Eval：先看成功或失败。
        match result {
            Ok(new_slot) => {
                let last_good = &self.reactive.memos_value[memo as usize].last_good;
                if last_good.is_empty() {
                    self.commit_acyclic_value(memo, new_slot, true, base_depth, track);
                } else if let Some(eq) = last_good.eq_inline(&new_slot) {
                    self.commit_acyclic_value(memo, new_slot, !eq, base_depth, track);
                } else {
                    // 双方均为 Boxed：在释放借用之外执行用户 PartialEq::eq（带 in_eq + read_only 守卫）。
                    let old_rc = last_good.clone_boxed().expect("boxed last_good");
                    let new_rc = new_slot.clone_boxed().expect("boxed new_slot");
                    self.reactive
                        .stack
                        .last_mut()
                        .expect("eval frame")
                        .set_in_eq(true);
                    self.read_only += 1;
                    return FinishStep::RunBoxedEq {
                        memo,
                        compute,
                        old_rc,
                        new_rc,
                        new_slot,
                    };
                }
            }
            Err(panic) => {
                self.commit_acyclic_panic(memo, panic, base_depth, track);
            }
        }
        if self.reactive.stack.len() == base_depth {
            FinishStep::Done(ResolveOutcome::SettledClean)
        } else {
            FinishStep::Continue
        }
    }

    /// 借用外 `PartialEq::eq` 完成后的收尾提交。
    #[inline(never)]
    fn finish_boxed_eq(
        &mut self,
        memo: u32,
        new_slot: ValueSlot,
        eq_result: Result<bool, PanicInfo>,
        base_depth: usize,
        track: bool,
    ) -> FinishStep {
        self.read_only = self.read_only.saturating_sub(1);
        let top = {
            let frame = self.reactive.stack.last_mut().expect("boxed eq frame");
            frame.set_in_eq(false);
            *frame
        };
        debug_assert_eq!(top.memo, memo);
        // 若借用外 `PartialEq::eq` 期间跨未追踪边界命中活跃帧并标记了 `transient`/`abort_to`，
        // 必须与 `finish_eval_compute` 同源走原子回滚，严禁提交未定态或毒化结果。
        if top.is_transient() || top.abort_to != NO_ABORT_TARGET {
            return self.abort_eval_frame(Some(new_slot), base_depth);
        }
        match eq_result {
            Ok(eq) => self.commit_acyclic_value(memo, new_slot, !eq, base_depth, track),
            Err(panic) => {
                if let Some(drop_item) = new_slot.into_pending_drop() {
                    self.pending_value_drops.push(drop_item);
                }
                self.commit_acyclic_panic(memo, panic, base_depth, track);
            }
        }
        if self.reactive.stack.len() == base_depth {
            FinishStep::Done(ResolveOutcome::SettledClean)
        } else {
            FinishStep::Continue
        }
    }

    /// 原子 `SettleSCC(S)`（Pass 1a 状态与版本 → Pass 1b 强连通 `Link32` → Pass 2 仅向外部推失效）。
    #[inline(never)]
    fn settle_scc(
        &mut self,
        root_memo: u32,
        root_result: Result<ValueSlot, PanicInfo>,
        base_depth: usize,
        track: bool,
    ) {
        let frame = self.reactive.stack.pop().expect("pop scc root");
        self.phase = frame.previous_phase();
        let scc_pos = frame.scc_pos as usize;
        let deps_start = frame.deps_start as usize;

        // 取出根的捕获依赖与弹出整个分量 S。
        let root_deps: Vec<CompactDep> = self.reactive.eval_deps_buf[deps_start..].to_vec();
        self.reactive.eval_deps_buf.truncate(deps_start);

        let members: Vec<SccEntry> = self.reactive.scc_stack.drain(scc_pos..).collect();
        let member_dep_ranges: Vec<(u32, u32)> =
            self.reactive.scc_pending_deps.drain(scc_pos..).collect();
        let member_ids: Vec<u32> = members.iter().map(|e| e.memo).collect();

        // 根自身的返回结果处理（捕获环的值一律丢弃，保留 last_good）。
        match root_result {
            Ok(slot) => {
                if let Some(drop_item) = slot.into_pending_drop() {
                    self.pending_value_drops.push(drop_item);
                }
                self.reactive.scc_panics.remove(&root_memo);
            }
            Err(panic) => {
                self.reactive.scc_panics.insert(root_memo, panic);
            }
        }

        // 先复制各非根成员暂存在 scc_deps_buf 的依赖切片，随后统一截断 scc_deps_buf。
        let mut scc_buf_truncate = self.reactive.scc_deps_buf.len();
        let mut per_member_deps: Vec<Vec<CompactDep>> = Vec::with_capacity(members.len());
        for (idx, &u) in member_ids.iter().enumerate() {
            if u == root_memo {
                per_member_deps.push(root_deps.clone());
            } else {
                let (s, e) = member_dep_ranges[idx];
                if s != u32::MAX {
                    scc_buf_truncate = scc_buf_truncate.min(s as usize);
                    per_member_deps
                        .push(self.reactive.scc_deps_buf[s as usize..e as usize].to_vec());
                } else {
                    per_member_deps.push(Vec::new());
                }
            }
        }
        self.reactive.scc_deps_buf.truncate(scc_buf_truncate);

        // Pass 1a：分量内全部成员统一置 Clean(Cycle)，保留 last_good，仅新入环成员递增 outcome_rev。
        let mut changed_members: Vec<u32> = Vec::new();
        for &u in &member_ids {
            let was_cycle = self.reactive.memos_hot[u as usize].outcome() == MemoOutcome::Cycle;
            self.reactive.memos_hot[u as usize].set_state(MemoState::Clean);
            self.reactive.memos_hot[u as usize].set_outcome(MemoOutcome::Cycle);
            if let Some(panic) = self.reactive.scc_panics.remove(&u) {
                self.reactive.memo_panics.insert(u, panic);
            } else {
                self.reactive.memo_panics.remove(&u);
            }
            if !was_cycle {
                self.reactive.bump_outcome_rev(u);
                changed_members.push(u);
            }
        }

        // Pass 1b：从 Pass 1a 之后的最新 outcome_rev / dep_version 写入全部成员的 Link32，
        // 保持分量强连通且每条边满足 seen_version == dep_ver。
        for (u, raw_deps) in member_ids.iter().copied().zip(per_member_deps) {
            self.commit_memo_links(u, &raw_deps);
        }

        // Pass 2：仅对状态变化的成员向分量外推送失效。
        for u in changed_members {
            self.push_invalidate(CompactDep::memo(u), &member_ids);
        }

        self.reactive.finish_if_stack_empty();
        if self.reactive.stack.len() == base_depth && track {
            self.reactive.note_dep_if_eval(CompactDep::memo(root_memo));
        }
    }

    /// 无环 `Eval` 成功提交（分支 C）。
    fn commit_acyclic_value(
        &mut self,
        memo: u32,
        new_slot: ValueSlot,
        changed: bool,
        base_depth: usize,
        track: bool,
    ) {
        let frame = self.reactive.stack.pop().expect("pop acyclic eval");
        let _scc = self.reactive.scc_stack.pop().expect("pop acyclic scc");
        let _scc_deps = self
            .reactive
            .scc_pending_deps
            .pop()
            .expect("pop acyclic scc_pending_deps");
        self.phase = frame.previous_phase();
        self.memo_recomputes = self.memo_recomputes.saturating_add(1);

        let deps_start = frame.deps_start as usize;

        let prev_outcome = self.reactive.memos_hot[memo as usize].outcome();
        self.reactive.memos_hot[memo as usize].set_state(MemoState::Clean);
        self.reactive.memos_hot[memo as usize].set_outcome(MemoOutcome::Value);
        self.reactive.memo_panics.remove(&memo);

        self.commit_memo_links_from_eval_buf(memo, deps_start);

        if changed {
            let old = std::mem::replace(
                &mut self.reactive.memos_value[memo as usize].last_good,
                new_slot,
            );
            if let Some(drop_item) = old.into_pending_drop() {
                self.pending_value_drops.push(drop_item);
            }
            self.reactive.memos_value[memo as usize].value_rev = self.reactive.memos_value
                [memo as usize]
                .value_rev
                .wrapping_add(1);
            self.reactive.bump_outcome_rev(memo);
            let direct = self.push_invalidate(CompactDep::memo(memo), &[]);
            if direct {
                self.visible_writes = self.visible_writes.wrapping_add(1);
            }
        } else {
            if let Some(drop_item) = new_slot.into_pending_drop() {
                self.pending_value_drops.push(drop_item);
            }
            // 同值但从 Uninit/Panicked/Cycle 恢复至 Value：仅推进 outcome_rev，绝不推进 value_rev / visible_writes。
            if prev_outcome != MemoOutcome::Value {
                self.reactive.bump_outcome_rev(memo);
                let _ = self.push_invalidate(CompactDep::memo(memo), &[]);
            }
        }

        self.reactive.finish_if_stack_empty();
        if self.reactive.stack.len() == base_depth && track {
            self.reactive.note_dep_if_eval(CompactDep::memo(memo));
        }
    }

    /// 无环 `Eval` panic 提交（分支 D，含空捕获 Clean-Frontier Lifting）。
    #[inline(never)]
    fn commit_acyclic_panic(
        &mut self,
        memo: u32,
        panic: PanicInfo,
        base_depth: usize,
        track: bool,
    ) {
        let frame = self.reactive.stack.pop().expect("pop panicked eval");
        let _scc = self.reactive.scc_stack.pop().expect("pop panicked scc");
        let _scc_deps = self
            .reactive
            .scc_pending_deps
            .pop()
            .expect("pop panicked scc_pending_deps");
        self.phase = frame.previous_phase();

        let deps_start = frame.deps_start as usize;
        let captured: Vec<CompactDep> = self.reactive.eval_deps_buf[deps_start..]
            .iter()
            .copied()
            .filter(|&dep| dep != CompactDep::memo(memo) && !self.reactive.dep_is_disposed(dep))
            .collect();
        self.reactive.eval_deps_buf.truncate(deps_start);

        let prev_outcome = self.reactive.memos_hot[memo as usize].outcome();
        self.reactive.memos_hot[memo as usize].set_state(MemoState::Clean);
        self.reactive.memos_hot[memo as usize].set_outcome(MemoOutcome::Panicked);
        self.reactive.memo_panics.insert(memo, panic);

        if !captured.is_empty() {
            self.commit_memo_links(memo, &captured);
        } else {
            let lifted = self.clean_frontier_lift(memo);
            self.commit_memo_links(memo, &lifted);
        }

        if prev_outcome != MemoOutcome::Panicked {
            self.reactive.bump_outcome_rev(memo);
            let _ = self.push_invalidate(CompactDep::memo(memo), &[]);
        } else {
            self.mark_consumers_dirty_compact(CompactDep::memo(memo));
        }

        self.reactive.finish_if_stack_empty();
        if self.reactive.stack.len() == base_depth && track {
            self.reactive.note_dep_if_eval(CompactDep::memo(memo));
        }
    }

    /// 空捕获 panic-before-read 的 Clean-Frontier Lifting：
    /// 剔除自身、已释放源、活跃栈节点及指向 `memo` 的反向订阅闭包（防形成静默环），
    /// 将 `Check | Dirty` 旧依赖提升至非 Memo 源与 `Clean` Memo 前沿，保证 `I-STATE` 零例外。
    fn clean_frontier_lift(&mut self, memo: u32) -> Vec<CompactDep> {
        let old_head = self.reactive.memos_hot[memo as usize].deps_head();
        if old_head == LINK_NONE {
            return Vec::new();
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

        // 2) 沿旧 Link32 向前提升：非 Memo 源与非环 Clean Memo 直接保留，Check/Dirty Memo 继续向上展开。
        let mut lifted: Vec<CompactDep> = Vec::new();
        self.reactive.lift_stack.clear();

        let enqueue_dep = |dep: CompactDep,
                           graph: &mut super::graph::ReactiveGraph,
                           lifted: &mut Vec<CompactDep>| {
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
                    if !in_cycle && state == MemoState::Clean && !lifted.contains(&dep) {
                        lifted.push(dep);
                    }
                    // 无论上游 Memo 当前是 `Clean`、`Dirty`、`Active` 还是 `in_cycle`，
                    // 均继续沿其完整旧 `Link32` 链向上提升非 Memo 源与非环干净前沿，
                    // 避免不同求值顺序在早停/持续毒化桥后留下不同的唤醒边集合。
                    graph.lift_stack.push(dep_memo);
                }
                _ => {
                    if !lifted.contains(&dep) {
                        lifted.push(dep);
                    }
                }
            }
        };

        let mut cursor = old_head;
        while cursor != LINK_NONE {
            let link = *self.reactive.links.get(cursor);
            cursor = link.next_dep;
            if let Some(dep) = link.dep {
                enqueue_dep(dep, &mut self.reactive, &mut lifted);
            }
        }

        while let Some(curr) = self.reactive.lift_stack.pop() {
            let mut dep_link = self.reactive.memos_hot[curr as usize].deps_head();
            while dep_link != LINK_NONE {
                let link = *self.reactive.links.get(dep_link);
                dep_link = link.next_dep;
                if let Some(dep) = link.dep {
                    enqueue_dep(dep, &mut self.reactive, &mut lifted);
                }
            }
        }

        lifted
    }

    /// 零分配热路径：直接从 `eval_deps_buf[deps_start..]` 填充复用暂存区并截断缓冲，
    /// 随后事务游标写入 `Link32`，稳态重算零堆分配。
    fn commit_memo_links_from_eval_buf(&mut self, memo: u32, deps_start: usize) {
        self.reactive.resolved_deps_scratch.clear();
        let len = self.reactive.eval_deps_buf.len();
        for idx in deps_start..len {
            let dep = self.reactive.eval_deps_buf[idx];
            if dep == CompactDep::memo(memo) || self.reactive.dep_is_disposed(dep) {
                continue;
            }
            let ver = self.reactive.dep_version(dep);
            self.reactive.resolved_deps_scratch.push((dep, ver));
        }
        self.reactive.eval_deps_buf.truncate(deps_start);
        self.finish_commit_memo_links_scratch(memo);
    }

    /// 事务游标写入 `memo` 的最新 `Link32` 依赖，并触发 `SubtreeStructure` 暂存钩子与字段回收。
    fn commit_memo_links(&mut self, memo: u32, raw_deps: &[CompactDep]) {
        self.reactive.resolved_deps_scratch.clear();
        for &dep in raw_deps {
            if dep == CompactDep::memo(memo) || self.reactive.dep_is_disposed(dep) {
                continue;
            }
            let ver = self.reactive.dep_version(dep);
            self.reactive.resolved_deps_scratch.push((dep, ver));
        }
        self.finish_commit_memo_links_scratch(memo);
    }

    fn finish_commit_memo_links_scratch(&mut self, memo: u32) {
        let resolved = std::mem::take(&mut self.reactive.resolved_deps_scratch);
        let mut subtree_hooks: Vec<u32> = Vec::new();
        let mut removed_fields: Vec<u32> = Vec::new();

        self.reactive.replace_memo_deps_with_hooks(
            memo,
            &resolved,
            |dep, _added| {
                if let Some(slot) = dep.as_subtree() {
                    subtree_hooks.push(slot);
                }
            },
            |dep| {
                if let Some(field_id) = dep.as_field() {
                    removed_fields.push(field_id);
                }
            },
        );
        self.reactive.resolved_deps_scratch = resolved;

        for field_id in removed_fields {
            self.reactive.defer_field_reclaim(field_id);
        }
        for slot in subtree_hooks {
            self.note_staged_subtree_watcher(slot);
        }
    }
}

#[inline]
fn call_compute_isolated(compute: &dyn MemoComputeSlot) -> Result<ValueSlot, Box<PanicInfo>> {
    match catch_panic(|| compute.call_slot()) {
        Ok(slot) => Ok(slot),
        Err(info) => Err(Box::new(info)),
    }
}

#[inline(never)]
fn commit_eval_step(
    state: &Rc<RefCell<State>>,
    memo: u32,
    compute: Rc<dyn MemoComputeSlot>,
    result: Result<ValueSlot, Box<PanicInfo>>,
    base_depth: usize,
    effective_track: bool,
) -> Option<ResolveOutcome> {
    let result = result.map_err(|boxed| *boxed);
    let finish = {
        let mut borrowed = state.borrow_mut();
        borrowed.finish_eval_compute(
            memo,
            Rc::clone(&compute),
            result,
            base_depth,
            effective_track,
        )
    };
    match finish {
        FinishStep::Continue => None,
        FinishStep::Done(outcome) => Some(outcome),
        FinishStep::RunBoxedEq {
            memo,
            compute,
            old_rc,
            new_rc,
            new_slot,
        } => {
            let eq_result = catch_panic(|| compute.eq_boxed(&*old_rc, &*new_rc));
            // 在重新借用 State 前释放临时克隆句柄（last_good 与 new_slot 各自保留有效强引用）。
            drop(old_rc);
            drop(new_rc);
            let post_eq = {
                let mut borrowed = state.borrow_mut();
                borrowed.finish_boxed_eq(memo, new_slot, eq_result, base_depth, effective_track)
            };
            match post_eq {
                FinishStep::Continue => None,
                FinishStep::Done(outcome) => Some(outcome),
                FinishStep::RunBoxedEq { .. } => unreachable!("nested RunBoxedEq"),
            }
        }
    }
}

#[inline(never)]
fn drain_if_outermost(state: &Rc<RefCell<State>>) {
    let needs_drain = {
        let borrowed = state.borrow();
        borrowed.reactive.stack.is_empty()
            && (!borrowed.pending_disposals.is_empty() || !borrowed.pending_value_drops.is_empty())
    };
    if needs_drain {
        crate::runtime::drain_disposals(state);
    }
}

/// 单借用零 `Rc::clone` 的 Memo 读取快路径 + 慢路径统一入口：
/// - 干净且已就绪的 Memo 仅做一次 TLS 借用即返回 `ValueSlot`，无 `Rc::clone` 与额外栈帧；
/// - `Check` / `Dirty` / 活跃命中回落 `#[inline(never)]` 慢路径，保持深递归链极小栈帧。
#[inline]
pub(crate) fn read_memo_slot(
    runtime: u32,
    id: u32,
    generation: u32,
    track: bool,
    fault_on_poison: bool,
    enter_read_only: bool,
) -> Result<ValueSlot, zenui_view::ReadFault> {
    let fast_or_state = crate::context::with_current_state_rc(|state_rc| {
        let mut borrowed = state_rc.borrow_mut();
        assert_eq!(
            borrowed.id, runtime,
            "a handle from another ZenUI Runtime must not access this one"
        );
        let Some(&hot) = borrowed.reactive.memos_hot.get(id as usize) else {
            return Ok(Err(zenui_view::ReadFault::Disposed));
        };
        if hot.disposed() {
            return Ok(Err(zenui_view::ReadFault::Disposed));
        }
        if hot.generation != generation {
            if id != REJECTED_SOURCE {
                borrowed.note_stale_source(id);
            }
            return Ok(Err(zenui_view::ReadFault::Disposed));
        }
        if hot.state() == MemoState::Clean {
            if track
                && borrowed.phase == Phase::Memo
                && !borrowed.reactive.stack.last().is_some_and(|f| f.in_eq())
            {
                borrowed.reactive.note_dep_if_eval(CompactDep::memo(id));
            }
            let res = extract_clean_memo_slot(
                &mut borrowed,
                id,
                hot.outcome(),
                fault_on_poison,
                enter_read_only,
            );
            return Ok(res);
        }
        Err(Rc::clone(state_rc))
    });

    match fast_or_state {
        Ok(res) => res,
        Err(state_rc) => read_memo_slot_slow(
            &state_rc,
            id,
            generation,
            track,
            fault_on_poison,
            enter_read_only,
        ),
    }
}

#[inline]
fn extract_clean_memo_slot(
    borrowed: &mut State,
    id: u32,
    outcome: MemoOutcome,
    fault_on_poison: bool,
    enter_read_only: bool,
) -> Result<ValueSlot, zenui_view::ReadFault> {
    let slot = match outcome {
        MemoOutcome::Value => borrowed.reactive.memos_value[id as usize]
            .last_good
            .clone_shallow(),
        MemoOutcome::Cycle => return Err(zenui_view::ReadFault::GraphCycle),
        MemoOutcome::Panicked => {
            if fault_on_poison {
                return Err(zenui_view::ReadFault::ComputedPanicked);
            }
            let last = &borrowed.reactive.memos_value[id as usize].last_good;
            if last.is_empty() {
                return Err(zenui_view::ReadFault::ComputedPanicked);
            }
            last.clone_shallow()
        }
        MemoOutcome::Uninit => return Err(zenui_view::ReadFault::ComputedPanicked),
    };
    if enter_read_only {
        borrowed.read_only += 1;
    }
    Ok(slot)
}

#[inline(never)]
fn read_memo_slot_slow(
    state_rc: &Rc<RefCell<State>>,
    id: u32,
    generation: u32,
    track: bool,
    fault_on_poison: bool,
    enter_read_only: bool,
) -> Result<ValueSlot, zenui_view::ReadFault> {
    let outcome = resolve_memo_inline(state_rc, id, generation, track);
    match outcome {
        ResolveOutcome::Disposed => return Err(zenui_view::ReadFault::Disposed),
        ResolveOutcome::HitCycle
        | ResolveOutcome::TransientAbort
        | ResolveOutcome::AbortToVerify(_) => return Err(zenui_view::ReadFault::GraphCycle),
        ResolveOutcome::SettledClean => {}
    }
    let mut borrowed = state_rc.borrow_mut();
    let Some(&hot) = borrowed.reactive.memos_hot.get(id as usize) else {
        return Err(zenui_view::ReadFault::Disposed);
    };
    if hot.disposed() || hot.generation != generation {
        return Err(zenui_view::ReadFault::Disposed);
    }
    extract_clean_memo_slot(
        &mut borrowed,
        id,
        hot.outcome(),
        fault_on_poison,
        enter_read_only,
    )
}

/// 响应式内核 2.0 的唯一 Memo 解析入口：
/// - 干净 Memo 走 $O(1)$ 单借用快路径（零分配）；
/// - `Check` / `Dirty` 走显式 `base_depth` 迭代 `Verify` + 借用外 `Eval` / `PartialEq`；
/// - 退出外层 `Stack.is_empty()` 后再排空延迟释放队列（`I-LINK(L2)`）。
#[inline(never)]
pub(crate) fn resolve_memo(
    state: &Rc<RefCell<State>>,
    id: u32,
    generation: u32,
    track: bool,
) -> ResolveOutcome {
    resolve_memo_inline(state, id, generation, track)
}

#[inline(never)]
fn enter_resolve_memo(
    state: &Rc<RefCell<State>>,
    id: u32,
    generation: u32,
    track: bool,
) -> Result<(usize, bool), ResolveOutcome> {
    let mut borrowed = state.borrow_mut();
    let effective_track = track && !borrowed.reactive.stack.last().is_some_and(|f| f.in_eq());
    let Some(&hot) = borrowed.reactive.memos_hot.get(id as usize) else {
        return Err(ResolveOutcome::Disposed);
    };
    if hot.disposed() {
        return Err(ResolveOutcome::Disposed);
    }
    if hot.generation != generation {
        if id != REJECTED_SOURCE {
            borrowed.note_stale_source(id);
        }
        return Err(ResolveOutcome::Disposed);
    }
    match hot.state() {
        MemoState::Clean => {
            if effective_track {
                borrowed.reactive.note_dep_if_eval(CompactDep::memo(id));
            }
            Err(ResolveOutcome::SettledClean)
        }
        MemoState::Verifying | MemoState::Evaluating | MemoState::SccPending => {
            Err(borrowed.handle_active_hit(id, effective_track))
        }
        MemoState::Check | MemoState::Dirty => {
            let base_depth = borrowed.reactive.stack.len();
            let parent_is_eval = borrowed.reactive.stack.last().is_some_and(|f| f.is_eval());
            let tracked_from_parent = effective_track && parent_is_eval;
            let pre_state = hot.state();
            let escalate = pre_state == MemoState::Dirty;
            let deps_head = hot.deps_head();
            let prev_phase = borrowed.phase;
            borrowed.reactive.memos_hot[id as usize].set_state(MemoState::Verifying);
            borrowed.reactive.stack.push(ComputingFrame::new_verify(
                id,
                pre_state,
                deps_head,
                tracked_from_parent,
                escalate,
                prev_phase,
            ));
            Ok((base_depth, effective_track))
        }
    }
}

#[inline]
fn resolve_memo_inline(
    state: &Rc<RefCell<State>>,
    id: u32,
    generation: u32,
    track: bool,
) -> ResolveOutcome {
    let (base_depth, effective_track) = match enter_resolve_memo(state, id, generation, track) {
        Ok(pair) => pair,
        Err(early) => return early,
    };

    // 迭代 Verify + 借用外 Eval / PartialEq 主循环（冷路径外置以压缩深递归栈帧）。
    let outcome = loop {
        let step = {
            let mut borrowed = state.borrow_mut();
            borrowed.step_resolve_stack(base_depth, effective_track)
        };
        match step {
            EvalStep::Done(outcome) => break outcome,
            EvalStep::RunCompute { memo, compute } => {
                let result = call_compute_isolated(&*compute);
                if let Some(outcome) =
                    commit_eval_step(state, memo, compute, result, base_depth, effective_track)
                {
                    break outcome;
                }
            }
        }
    };

    drain_if_outermost(state);
    outcome
}

/// 确保目标 Memo 已处于 `Clean` 稳态（供 Root-Driven Flush 与 `ReadSlot` 跳过门禁调用）。
///
/// 无环干净节点在 $O(1)$ 内直接返回；不向当前求值栈注册依赖（`track = false`）。
pub(crate) fn ensure_memo_clean(state: &Rc<RefCell<State>>, id: u32, generation: u32) {
    let needs_resolve = {
        let borrowed = state.borrow();
        borrowed
            .reactive
            .memos_hot
            .get(id as usize)
            .is_some_and(|hot| {
                !hot.disposed()
                    && hot.generation == generation
                    && matches!(hot.state(), MemoState::Check | MemoState::Dirty)
            })
    };
    if needs_resolve {
        let _ = resolve_memo(state, id, generation, false);
    }
}
