//! 100% Safe Rust SoA 响应式图存储：`MemoHot16`、`SignalHot16`、`ComputingFrame`、`SccEntry`
//! 与 `ReactiveGraph`。
//!
//! 热字段与冷字段按访问频率物理分离：
//! - `MemoHot16` 固定 16 B（每 64 B 缓存行恰好 4 个节点，零跨行分裂）；
//! - `MemoValueSlot` / `SignalCold` 固定 32 B（24 B 内联值槽 + 8 B 版本/尝试代数）；
//! - `ComputingFrame` 固定 32 B、`SccEntry` 固定 8 B，全部 `Copy`，跨 turn 复用栈池零分配。

use std::rc::Rc;

use zenui_core::PanicInfo;

use super::compact_dep::{
    CompactDep, CompactDepKind, FieldDepTable, FilterDepTable, ProjectionDepTable,
};
use super::consumer_arena::{ConsumerArena, ConsumerHeadStore};
use super::link_arena::{LinkArena, SubsHeadStore};
use super::value_slot::{MemoComputeSlot, PendingDrop, ValueSlot};
use super::{
    COMPACT_DEP_ID_LIMIT, CONSUMER_NONE, FxHashMap, FxHashSet, LINK_LIMIT, LINK_NONE, fx_map,
    fx_set,
};
use crate::context::Phase;

/// Memo 6 态运行时状态（3-bit 打包）。
///
/// 静默态仅 `{Clean, Check, Dirty}`；执行态仅 `{Verifying, Evaluating, SccPending}`。
#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum MemoState {
    Clean = 0,
    Check = 1,
    Dirty = 2,
    Verifying = 3,
    Evaluating = 4,
    SccPending = 5,
}

impl MemoState {
    #[inline]
    pub(crate) const fn from_bits(bits: u32) -> Self {
        match bits & 0b111 {
            0 => Self::Clean,
            1 => Self::Check,
            2 => Self::Dirty,
            3 => Self::Verifying,
            4 => Self::Evaluating,
            _ => Self::SccPending,
        }
    }

    #[inline]
    pub(crate) const fn is_active(self) -> bool {
        matches!(self, Self::Verifying | Self::Evaluating | Self::SccPending)
    }
}

/// Memo 结果类别（2-bit 打包），与 `last_good: ValueSlot` 正交分离。
#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum MemoOutcome {
    Uninit = 0,
    Value = 1,
    Panicked = 2,
    Cycle = 3,
}

impl MemoOutcome {
    #[inline]
    pub(crate) const fn from_bits(bits: u32) -> Self {
        match bits & 0b11 {
            0 => Self::Uninit,
            1 => Self::Value,
            2 => Self::Panicked,
            _ => Self::Cycle,
        }
    }
}

const HEAD_MASK: u32 = (1 << 24) - 1;

// MemoHot16::deps_and_flags 位布局
const MEMO_STATE_SHIFT: u32 = 24;
const MEMO_STATE_MASK: u32 = 0b111 << MEMO_STATE_SHIFT;
const MEMO_OUTCOME_SHIFT: u32 = 27;
const MEMO_OUTCOME_MASK: u32 = 0b11 << MEMO_OUTCOME_SHIFT;
const MEMO_DISPOSED_BIT: u32 = 1 << 29;
const MEMO_HAS_SELECTORS_BIT: u32 = 1 << 31;

// MemoHot16::subs_and_aux 位布局
const MEMO_REV_HI_NONZERO_BIT: u32 = 1 << 24;
const MEMO_HAS_EDITOR_BIT: u32 = 1 << 25;

/// 16 B Memo 热槽头（每 64 B 缓存行恰好 4 个节点，零跨行）。
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct MemoHot16 {
    pub(crate) generation: u32,
    pub(crate) outcome_rev_lo: u32,
    pub(crate) deps_and_flags: u32,
    pub(crate) subs_and_aux: u32,
}

impl MemoHot16 {
    #[inline]
    pub(crate) const fn new(generation: u32) -> Self {
        Self {
            generation,
            outcome_rev_lo: 0,
            deps_and_flags: LINK_NONE | ((MemoState::Dirty as u32) << MEMO_STATE_SHIFT),
            subs_and_aux: LINK_NONE,
        }
    }

    #[inline]
    pub(crate) const fn deps_head(self) -> u32 {
        self.deps_and_flags & HEAD_MASK
    }

    #[inline]
    pub(crate) fn set_deps_head(&mut self, head: u32) {
        debug_assert!(head < LINK_LIMIT);
        self.deps_and_flags = (self.deps_and_flags & !HEAD_MASK) | (head & HEAD_MASK);
    }

    #[inline]
    pub(crate) const fn subs_head(self) -> u32 {
        self.subs_and_aux & HEAD_MASK
    }

    #[inline]
    pub(crate) fn set_subs_head(&mut self, head: u32) {
        debug_assert!(head < LINK_LIMIT);
        self.subs_and_aux = (self.subs_and_aux & !HEAD_MASK) | (head & HEAD_MASK);
    }

    #[inline]
    pub(crate) const fn state(self) -> MemoState {
        MemoState::from_bits(self.deps_and_flags >> MEMO_STATE_SHIFT)
    }

    #[inline]
    pub(crate) fn set_state(&mut self, state: MemoState) {
        self.deps_and_flags =
            (self.deps_and_flags & !MEMO_STATE_MASK) | ((state as u32) << MEMO_STATE_SHIFT);
    }

    #[inline]
    pub(crate) const fn outcome(self) -> MemoOutcome {
        MemoOutcome::from_bits(self.deps_and_flags >> MEMO_OUTCOME_SHIFT)
    }

    #[inline]
    pub(crate) fn set_outcome(&mut self, outcome: MemoOutcome) {
        self.deps_and_flags =
            (self.deps_and_flags & !MEMO_OUTCOME_MASK) | ((outcome as u32) << MEMO_OUTCOME_SHIFT);
    }

    #[inline]
    pub(crate) const fn disposed(self) -> bool {
        (self.deps_and_flags & MEMO_DISPOSED_BIT) != 0
    }

    #[inline]
    pub(crate) fn set_disposed(&mut self, disposed: bool) {
        if disposed {
            self.deps_and_flags |= MEMO_DISPOSED_BIT;
        } else {
            self.deps_and_flags &= !MEMO_DISPOSED_BIT;
        }
    }

    #[inline]
    pub(crate) const fn has_selectors(self) -> bool {
        (self.deps_and_flags & MEMO_HAS_SELECTORS_BIT) != 0
    }

    #[inline]
    pub(crate) fn set_has_selectors(&mut self, has: bool) {
        if has {
            self.deps_and_flags |= MEMO_HAS_SELECTORS_BIT;
        } else {
            self.deps_and_flags &= !MEMO_HAS_SELECTORS_BIT;
        }
    }

    #[inline]
    pub(crate) const fn rev_hi_nonzero(self) -> bool {
        (self.subs_and_aux & MEMO_REV_HI_NONZERO_BIT) != 0
    }

    #[inline]
    pub(crate) fn set_rev_hi_nonzero(&mut self, nonzero: bool) {
        if nonzero {
            self.subs_and_aux |= MEMO_REV_HI_NONZERO_BIT;
        } else {
            self.subs_and_aux &= !MEMO_REV_HI_NONZERO_BIT;
        }
    }

    #[inline]
    pub(crate) const fn has_editor_consumer(self) -> bool {
        (self.subs_and_aux & MEMO_HAS_EDITOR_BIT) != 0
    }

    #[inline]
    pub(crate) fn set_has_editor_consumer(&mut self, has: bool) {
        if has {
            self.subs_and_aux |= MEMO_HAS_EDITOR_BIT;
        } else {
            self.subs_and_aux &= !MEMO_HAS_EDITOR_BIT;
        }
    }
}

/// 32 B Memo 值与真实值版本槽。
pub(crate) struct MemoValueSlot {
    pub(crate) last_good: ValueSlot,
    /// 仅在 `Value` 真实值改变时递增，驱动编辑器观测、选择器同步游标与 `visible_writes`。
    pub(crate) value_rev: u64,
}

impl MemoValueSlot {
    #[inline]
    pub(crate) const fn empty() -> Self {
        Self {
            last_good: ValueSlot::Empty,
            value_rev: 0,
        }
    }
}

// SignalHot16::subs_and_flags 位布局
const SIG_DISPOSED_BIT: u32 = 1 << 24;
const SIG_HAS_EDITOR_BIT: u32 = 1 << 25;
const SIG_BUMPED_BIT: u32 = 1 << 27;

/// 16 B Signal 热槽头。
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct SignalHot16 {
    /// 值变化单调版本（从 1 开始，等值写入不递增）。
    pub(crate) version: u64,
    pub(crate) generation: u32,
    pub(crate) subs_and_flags: u32,
}

impl SignalHot16 {
    #[inline]
    pub(crate) const fn new(generation: u32, version: u64) -> Self {
        Self {
            version,
            generation,
            subs_and_flags: LINK_NONE,
        }
    }

    #[inline]
    pub(crate) const fn subs_head(self) -> u32 {
        self.subs_and_flags & HEAD_MASK
    }

    #[inline]
    pub(crate) fn set_subs_head(&mut self, head: u32) {
        debug_assert!(head < LINK_LIMIT);
        self.subs_and_flags = (self.subs_and_flags & !HEAD_MASK) | (head & HEAD_MASK);
    }

    #[inline]
    pub(crate) const fn disposed(self) -> bool {
        (self.subs_and_flags & SIG_DISPOSED_BIT) != 0
    }

    #[inline]
    pub(crate) fn set_disposed(&mut self, disposed: bool) {
        if disposed {
            self.subs_and_flags |= SIG_DISPOSED_BIT;
        } else {
            self.subs_and_flags &= !SIG_DISPOSED_BIT;
        }
    }

    #[inline]
    pub(crate) const fn has_editor_consumer(self) -> bool {
        (self.subs_and_flags & SIG_HAS_EDITOR_BIT) != 0
    }

    #[inline]
    pub(crate) fn set_has_editor_consumer(&mut self, has: bool) {
        if has {
            self.subs_and_flags |= SIG_HAS_EDITOR_BIT;
        } else {
            self.subs_and_flags &= !SIG_HAS_EDITOR_BIT;
        }
    }

    #[inline]
    pub(crate) const fn is_bumped(self) -> bool {
        (self.subs_and_flags & SIG_BUMPED_BIT) != 0
    }

    #[inline]
    pub(crate) fn set_bumped(&mut self, bumped: bool) {
        if bumped {
            self.subs_and_flags |= SIG_BUMPED_BIT;
        } else {
            self.subs_and_flags &= !SIG_BUMPED_BIT;
        }
    }
}

/// 32 B Signal 值与写入尝试计数槽。
pub(crate) struct SignalCold {
    pub(crate) value: ValueSlot,
    /// 等值写入也推进，供文本编辑器判断处理器已处理本次编辑。
    pub(crate) write_attempts: u64,
}

// ComputingFrame::flags 位布局
const FRAME_PRE_STATE_MASK: u32 = 0b111;
const FRAME_MODE_EVAL_BIT: u32 = 1 << 3;
const FRAME_TRACKED_BIT: u32 = 1 << 4;
const FRAME_TRANSIENT_BIT: u32 = 1 << 5;
const FRAME_ESCALATE_BIT: u32 = 1 << 6;
const FRAME_SELF_CYCLE_BIT: u32 = 1 << 7;
const FRAME_IN_EQ_BIT: u32 = 1 << 8;
const FRAME_PREV_PHASE_SHIFT: u32 = 9;
const FRAME_PREV_PHASE_MASK: u32 = 0b111 << FRAME_PREV_PHASE_SHIFT;

pub(crate) const NO_ABORT_TARGET: u32 = u32::MAX;

#[inline]
const fn encode_phase(phase: Phase) -> u32 {
    match phase {
        Phase::Idle => 0,
        Phase::Setup => 1,
        Phase::Event => 2,
        Phase::Delivery => 3,
        Phase::Binding => 4,
        Phase::Memo => 5,
    }
}

#[inline]
const fn decode_phase(bits: u32) -> Phase {
    match bits & 0b111 {
        0 => Phase::Idle,
        1 => Phase::Setup,
        2 => Phase::Event,
        3 => Phase::Delivery,
        4 => Phase::Binding,
        _ => Phase::Memo,
    }
}

/// 32 B 全 `Copy` 活跃求值/校验栈帧，零堆分配。
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct ComputingFrame {
    pub(crate) memo: u32,
    pub(crate) deps_start: u32,
    pub(crate) scc_pos: u32,
    pub(crate) dfs_index: u32,
    pub(crate) lowlink: u32,
    pub(crate) verify_cursor: u32,
    pub(crate) abort_to: u32,
    pub(crate) flags: u32,
}

impl ComputingFrame {
    #[inline]
    pub(crate) const fn new_verify(
        memo: u32,
        pre_state: MemoState,
        verify_cursor: u32,
        tracked_from_parent: bool,
        escalate_to_eval: bool,
        previous_phase: Phase,
    ) -> Self {
        let mut flags = (pre_state as u32) & FRAME_PRE_STATE_MASK;
        if tracked_from_parent {
            flags |= FRAME_TRACKED_BIT;
        }
        if escalate_to_eval {
            flags |= FRAME_ESCALATE_BIT;
        }
        flags |= (encode_phase(previous_phase) << FRAME_PREV_PHASE_SHIFT) & FRAME_PREV_PHASE_MASK;
        Self {
            memo,
            deps_start: 0,
            scc_pos: 0,
            dfs_index: 0,
            lowlink: 0,
            verify_cursor,
            abort_to: NO_ABORT_TARGET,
            flags,
        }
    }

    #[inline]
    pub(crate) const fn pre_state(self) -> MemoState {
        MemoState::from_bits(self.flags & FRAME_PRE_STATE_MASK)
    }

    #[inline]
    pub(crate) fn set_pre_state(&mut self, state: MemoState) {
        self.flags = (self.flags & !FRAME_PRE_STATE_MASK) | ((state as u32) & FRAME_PRE_STATE_MASK);
    }

    #[inline]
    pub(crate) const fn is_eval(self) -> bool {
        (self.flags & FRAME_MODE_EVAL_BIT) != 0
    }

    #[inline]
    pub(crate) fn enter_eval(&mut self, deps_start: u32, scc_pos: u32, dfs_index: u32) {
        self.deps_start = deps_start;
        self.scc_pos = scc_pos;
        self.dfs_index = dfs_index;
        self.lowlink = dfs_index;
        self.flags |= FRAME_MODE_EVAL_BIT;
        self.flags &= !(FRAME_ESCALATE_BIT | FRAME_SELF_CYCLE_BIT | FRAME_IN_EQ_BIT);
    }

    #[inline]
    pub(crate) const fn tracked_from_parent(self) -> bool {
        (self.flags & FRAME_TRACKED_BIT) != 0
    }

    #[inline]
    pub(crate) const fn is_transient(self) -> bool {
        (self.flags & FRAME_TRANSIENT_BIT) != 0
    }

    #[inline]
    pub(crate) fn set_transient(&mut self) {
        self.flags |= FRAME_TRANSIENT_BIT;
    }

    #[inline]
    pub(crate) const fn escalate_to_eval(self) -> bool {
        (self.flags & FRAME_ESCALATE_BIT) != 0
    }

    #[inline]
    pub(crate) fn set_escalate_to_eval(&mut self, escalate: bool) {
        if escalate {
            self.flags |= FRAME_ESCALATE_BIT;
        } else {
            self.flags &= !FRAME_ESCALATE_BIT;
        }
    }

    #[inline]
    pub(crate) const fn self_cycle(self) -> bool {
        (self.flags & FRAME_SELF_CYCLE_BIT) != 0
    }

    #[inline]
    pub(crate) fn set_self_cycle(&mut self) {
        self.flags |= FRAME_SELF_CYCLE_BIT;
    }

    #[inline]
    pub(crate) const fn in_eq(self) -> bool {
        (self.flags & FRAME_IN_EQ_BIT) != 0
    }

    #[inline]
    pub(crate) fn set_in_eq(&mut self, in_eq: bool) {
        if in_eq {
            self.flags |= FRAME_IN_EQ_BIT;
        } else {
            self.flags &= !FRAME_IN_EQ_BIT;
        }
    }

    #[inline]
    pub(crate) const fn previous_phase(self) -> Phase {
        decode_phase(self.flags >> FRAME_PREV_PHASE_SHIFT)
    }

    #[inline]
    pub(crate) fn note_abort_to(&mut self, target: u32) {
        if self.abort_to == NO_ABORT_TARGET || target < self.abort_to {
            self.abort_to = target;
        }
    }
}

const SCC_LOWLINK_MASK: u32 = (1 << 24) - 1;
const SCC_PRE_STATE_SHIFT: u32 = 24;
const SCC_PRE_STATE_MASK: u32 = 0b111 << SCC_PRE_STATE_SHIFT;
const SCC_SELF_CYCLE_BIT: u32 = 1 << 27;

/// 8 B Tarjan SCC 活跃栈项（仅 `Evaluating` 帧入栈，`Verifying` 永不入栈）。
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct SccEntry {
    pub(crate) memo: u32,
    /// bits 0..24: lowlink，bits 24..27: pre_state，bit 27: self_cycle。
    pub(crate) packed: u32,
}

impl SccEntry {
    #[inline]
    pub(crate) const fn new(memo: u32, lowlink: u32, pre_state: MemoState) -> Self {
        Self {
            memo,
            packed: (lowlink & SCC_LOWLINK_MASK) | ((pre_state as u32) << SCC_PRE_STATE_SHIFT),
        }
    }

    #[inline]
    pub(crate) const fn lowlink(self) -> u32 {
        self.packed & SCC_LOWLINK_MASK
    }

    #[inline]
    pub(crate) fn set_lowlink(&mut self, lowlink: u32) {
        debug_assert!(lowlink <= SCC_LOWLINK_MASK);
        self.packed = (self.packed & !SCC_LOWLINK_MASK) | (lowlink & SCC_LOWLINK_MASK);
    }

    #[inline]
    pub(crate) const fn pre_state(self) -> MemoState {
        MemoState::from_bits(self.packed >> SCC_PRE_STATE_SHIFT)
    }

    #[inline]
    pub(crate) fn set_pre_state(&mut self, state: MemoState) {
        self.packed = (self.packed & !SCC_PRE_STATE_MASK) | ((state as u32) << SCC_PRE_STATE_SHIFT);
    }

    #[inline]
    pub(crate) fn set_self_cycle(&mut self) {
        self.packed |= SCC_SELF_CYCLE_BIT;
    }
}

/// 统一的 SoA 响应式图容器：归属 `State::reactive`，支持细粒度不相交字段借用。
/// 空捕获 panic-before-read 时存在未结算上游的延迟复提记录。
///
/// 当无环 `Memo` 在未捕获任何追踪依赖前 panic，且其旧依赖闭包触及尚未 `Clean`（或待复提）的上游
/// `Memo` 时，先按当前已知干净前沿提交临时 `Link32` 保持 `I-STATE`，待整个求值栈排空后再按
/// 两阶段结算上游并基于当轮最终前沿重写 `Link32`。
#[cfg(panic = "unwind")]
#[derive(Clone, Debug)]
pub(crate) struct PendingPanicLift {
    pub(crate) memo: u32,
    pub(crate) generation: u32,
    pub(crate) saved_direct_deps: Vec<CompactDep>,
    pub(crate) saved_memo_gens: Vec<(u32, u32)>,
}

pub(crate) struct ReactiveGraph {
    // Signal SoA 表
    pub(crate) signals_hot: Vec<SignalHot16>,
    pub(crate) signals_cold: Vec<SignalCold>,
    pub(crate) signal_consumers_head: Vec<u32>,
    pub(crate) free_signals: Vec<u32>,
    /// 单调全局信号/非字段源版本号，避免槽位复用 ABA。
    pub(crate) next_source_version: u64,

    // Memo SoA 表
    pub(crate) memos_hot: Vec<MemoHot16>,
    pub(crate) memos_value: Vec<MemoValueSlot>,
    pub(crate) memos_compute: Vec<Option<Rc<dyn MemoComputeSlot>>>,
    pub(crate) memo_consumers_head: Vec<u32>,
    pub(crate) free_memos: Vec<u32>,
    /// 稀疏冷表：仅在 `outcome_rev_lo` 溢出 2^32、存在 panic 诊断或挂接选择器时分配。
    pub(crate) memo_outcome_rev_hi: FxHashMap<u32, u32>,
    pub(crate) memo_panics: FxHashMap<u32, PanicInfo>,
    pub(crate) memo_selectors_head: FxHashMap<u32, u32>,

    // 其他依赖源表
    pub(crate) fields: FieldDepTable,
    pub(crate) projections: ProjectionDepTable,
    pub(crate) filters: FilterDepTable,
    pub(crate) appearance_version: u64,
    pub(crate) appearance_bumped: bool,
    pub(crate) appearance_subs_head: u32,
    pub(crate) appearance_consumers_head: u32,
    pub(crate) appearance_has_editor: bool,
    pub(crate) subtree_versions: Vec<u64>,
    pub(crate) subtree_subs_heads: Vec<u32>,
    pub(crate) subtree_consumers_heads: Vec<u32>,
    pub(crate) subtree_watcher_count: u32,

    // 边与消费者侵入式 arena
    pub(crate) links: LinkArena,
    pub(crate) consumers: ConsumerArena,

    // 复用执行栈与零分配工作区
    pub(crate) stack: Vec<ComputingFrame>,
    pub(crate) scc_stack: Vec<SccEntry>,
    pub(crate) scc_pending_deps: Vec<(u32, u32)>,
    pub(crate) scc_deps_buf: Vec<CompactDep>,
    pub(crate) scc_panics: FxHashMap<u32, PanicInfo>,
    pub(crate) next_dfs_index: u32,
    pub(crate) eval_deps_buf: Vec<CompactDep>,
    pub(crate) eval_dedup_set: FxHashSet<CompactDep>,
    pub(crate) eval_dedup_owner_dfs: u32,
    pub(crate) pending_field_reclaims: Vec<u32>,
    pub(crate) pending_filter_reclaims: Vec<u32>,
    pub(crate) push_stack: Vec<u32>,
    pub(crate) resolved_deps_scratch: Vec<(CompactDep, u64)>,
    #[cfg(panic = "unwind")]
    pub(crate) lift_seen: Vec<u32>,
    #[cfg(panic = "unwind")]
    pub(crate) lift_stamp: u32,
    #[cfg(panic = "unwind")]
    pub(crate) lift_stack: Vec<u32>,
    #[cfg(panic = "unwind")]
    pub(crate) pending_panic_lifts: Vec<PendingPanicLift>,
    #[cfg(panic = "unwind")]
    pub(crate) draining_panic_lifts: bool,
}

impl ReactiveGraph {
    pub(crate) fn new() -> Self {
        Self {
            signals_hot: Vec::new(),
            signals_cold: Vec::new(),
            signal_consumers_head: Vec::new(),
            free_signals: Vec::new(),
            next_source_version: 1,
            memos_hot: Vec::new(),
            memos_value: Vec::new(),
            memos_compute: Vec::new(),
            memo_consumers_head: Vec::new(),
            free_memos: Vec::new(),
            memo_outcome_rev_hi: fx_map(),
            memo_panics: fx_map(),
            memo_selectors_head: fx_map(),
            fields: FieldDepTable::new(),
            projections: ProjectionDepTable::new(),
            filters: FilterDepTable::new(),
            appearance_version: 1,
            appearance_bumped: false,
            appearance_subs_head: LINK_NONE,
            appearance_consumers_head: CONSUMER_NONE,
            appearance_has_editor: false,
            subtree_versions: Vec::new(),
            subtree_subs_heads: Vec::new(),
            subtree_consumers_heads: Vec::new(),
            subtree_watcher_count: 0,
            links: LinkArena::new(),
            consumers: ConsumerArena::new(),
            stack: Vec::new(),
            scc_stack: Vec::new(),
            scc_pending_deps: Vec::new(),
            scc_deps_buf: Vec::new(),
            scc_panics: fx_map(),
            next_dfs_index: 0,
            eval_deps_buf: Vec::new(),
            eval_dedup_set: fx_set(),
            eval_dedup_owner_dfs: 0,
            pending_field_reclaims: Vec::new(),
            pending_filter_reclaims: Vec::new(),
            push_stack: Vec::new(),
            resolved_deps_scratch: Vec::new(),
            #[cfg(panic = "unwind")]
            lift_seen: Vec::new(),
            #[cfg(panic = "unwind")]
            lift_stamp: 0,
            #[cfg(panic = "unwind")]
            lift_stack: Vec::new(),
            #[cfg(panic = "unwind")]
            pending_panic_lifts: Vec::new(),
            #[cfg(panic = "unwind")]
            draining_panic_lifts: false,
        }
    }

    #[inline]
    pub(crate) fn alloc_source_version(&mut self) -> u64 {
        let ver = self.next_source_version;
        self.next_source_version = self.next_source_version.wrapping_add(1).max(1);
        ver
    }

    #[inline]
    pub(crate) fn full_outcome_rev(&self, id: u32) -> u64 {
        let hot = self.memos_hot[id as usize];
        let lo = u64::from(hot.outcome_rev_lo);
        if !hot.rev_hi_nonzero() {
            return lo;
        }
        let hi = u64::from(self.memo_outcome_rev_hi.get(&id).copied().unwrap_or(0));
        (hi << 32) | lo
    }

    #[inline]
    pub(crate) fn bump_outcome_rev(&mut self, id: u32) -> u64 {
        let hot = &mut self.memos_hot[id as usize];
        let (next_lo, wrapped) = hot.outcome_rev_lo.overflowing_add(1);
        hot.outcome_rev_lo = next_lo;
        if wrapped {
            let entry = self.memo_outcome_rev_hi.entry(id).or_insert(0);
            *entry = entry.wrapping_add(1);
            hot.set_rev_hi_nonzero(*entry != 0);
            (u64::from(*entry) << 32) | u64::from(next_lo)
        } else if hot.rev_hi_nonzero() {
            let hi = self.memo_outcome_rev_hi.get(&id).copied().unwrap_or(0);
            (u64::from(hi) << 32) | u64::from(next_lo)
        } else {
            u64::from(next_lo)
        }
    }

    pub(crate) fn ensure_subtree_slot(&mut self, slot: u32) {
        let idx = slot as usize;
        if idx >= self.subtree_versions.len() {
            let new_len = idx + 1;
            self.subtree_versions.resize(new_len, 1);
            self.subtree_subs_heads.resize(new_len, LINK_NONE);
            self.subtree_consumers_heads.resize(new_len, CONSUMER_NONE);
        } else if self.subtree_versions[idx] == 0 {
            self.subtree_versions[idx] = self.alloc_source_version();
        }
    }

    pub(crate) fn reset_subtree_slot(&mut self, slot: u32) {
        self.ensure_subtree_slot(slot);
        let ver = self.alloc_source_version();
        self.subtree_versions[slot as usize] = ver;
    }

    pub(crate) fn mark_subtree_disposed(&mut self, slot: u32) {
        if let Some(ver) = self.subtree_versions.get_mut(slot as usize) {
            *ver = 0;
        }
    }

    #[inline]
    pub(crate) fn has_subtree_watcher(&self, slot: u32) -> bool {
        self.subtree_subs_heads
            .get(slot as usize)
            .is_some_and(|&head| head != LINK_NONE)
    }

    #[inline]
    pub(crate) fn dep_version(&self, dep: CompactDep) -> u64 {
        match dep.kind() {
            CompactDepKind::Signal(id) => self
                .signals_hot
                .get(id as usize)
                .filter(|s| !s.disposed())
                .map_or(0, |s| s.version),
            CompactDepKind::Memo(id) => {
                if self
                    .memos_hot
                    .get(id as usize)
                    .is_some_and(|m| !m.disposed())
                {
                    self.full_outcome_rev(id)
                } else {
                    0
                }
            }
            CompactDepKind::Field(id) => self.fields.version_of_id(id),
            CompactDepKind::SubtreeStructure(slot) => self
                .subtree_versions
                .get(slot as usize)
                .copied()
                .unwrap_or(0),
            CompactDepKind::Projection(id) => self.projections.version(id),
            CompactDepKind::Filter(id) => self.filters.version(id),
            CompactDepKind::Appearance => self.appearance_version,
        }
    }

    #[inline]
    pub(crate) fn dep_is_disposed(&self, dep: CompactDep) -> bool {
        match dep.kind() {
            CompactDepKind::Signal(id) => self
                .signals_hot
                .get(id as usize)
                .is_none_or(|s| s.disposed()),
            CompactDepKind::Memo(id) => {
                self.memos_hot.get(id as usize).is_none_or(|m| m.disposed())
            }
            CompactDepKind::Field(id) => self.fields.get(id).is_none(),
            CompactDepKind::Filter(id) => !self.filters.is_occupied(id),
            CompactDepKind::SubtreeStructure(slot) => {
                self.subtree_versions
                    .get(slot as usize)
                    .copied()
                    .unwrap_or(0)
                    == 0
            }
            CompactDepKind::Projection(_) | CompactDepKind::Appearance => false,
        }
    }

    pub(crate) fn alloc_signal(&mut self, value: ValueSlot) -> (u32, u32) {
        let ver = self.alloc_source_version();
        if let Some(id) = self.free_signals.pop() {
            let idx = id as usize;
            debug_assert!(self.signals_hot[idx].generation != u32::MAX);
            let generation = self.signals_hot[idx].generation.wrapping_add(1);
            self.signals_hot[idx] = SignalHot16::new(generation, ver);
            self.signals_cold[idx] = SignalCold {
                value,
                write_attempts: 0,
            };
            self.signal_consumers_head[idx] = CONSUMER_NONE;
            (id, generation)
        } else {
            let id = u32::try_from(self.signals_hot.len()).expect("signal arena exhausted");
            assert!(
                id < COMPACT_DEP_ID_LIMIT,
                "Signal id {id} exceeds 29-bit CompactDep limit"
            );
            self.signals_hot.push(SignalHot16::new(0, ver));
            self.signals_cold.push(SignalCold {
                value,
                write_attempts: 0,
            });
            self.signal_consumers_head.push(CONSUMER_NONE);
            (id, 0)
        }
    }

    pub(crate) fn alloc_memo(&mut self, compute: Rc<dyn MemoComputeSlot>) -> (u32, u32) {
        if let Some(id) = self.free_memos.pop() {
            let idx = id as usize;
            debug_assert!(self.memos_hot[idx].generation != u32::MAX);
            let generation = self.memos_hot[idx].generation.wrapping_add(1);
            self.memos_hot[idx] = MemoHot16::new(generation);
            self.memos_value[idx] = MemoValueSlot::empty();
            self.memos_compute[idx] = Some(compute);
            self.memo_consumers_head[idx] = CONSUMER_NONE;
            self.memo_outcome_rev_hi.remove(&id);
            self.memo_panics.remove(&id);
            self.memo_selectors_head.remove(&id);
            (id, generation)
        } else {
            let id = u32::try_from(self.memos_hot.len()).expect("memo arena exhausted");
            assert!(
                id < COMPACT_DEP_ID_LIMIT,
                "Memo id {id} exceeds 29-bit CompactDep limit"
            );
            self.memos_hot.push(MemoHot16::new(0));
            self.memos_value.push(MemoValueSlot::empty());
            self.memos_compute.push(Some(compute));
            self.memo_consumers_head.push(CONSUMER_NONE);
            (id, 0)
        }
    }

    /// 供 `StorageReport` 统计当前活跃的反向依赖源桶数量。
    pub(crate) fn active_dep_entries(&self) -> usize {
        let sigs = self
            .signals_hot
            .iter()
            .filter(|s| !s.disposed() && s.subs_head() != LINK_NONE)
            .count();
        let memos = self
            .memos_hot
            .iter()
            .filter(|m| !m.disposed() && m.subs_head() != LINK_NONE)
            .count();
        let fields = self.fields.active_dep_entries();
        let projs = self.projections.active_dep_entries();
        let filters = self.filters.active_dep_entries();
        let app = usize::from(self.appearance_subs_head != LINK_NONE);
        let subtrees = self.subtree_watcher_count as usize;
        sigs + memos + fields + projs + filters + app + subtrees
    }

    /// 供 `MemoryReport::signal_memo_bytes` 统计存活 Signal/Memo 槽与依赖边字节数。
    pub(crate) fn signal_memo_bytes(&self) -> usize {
        use std::mem::size_of;
        const SIG_SLOT_BYTES: usize =
            size_of::<SignalHot16>() + size_of::<SignalCold>() + size_of::<u32>();
        const MEMO_SLOT_BYTES: usize = size_of::<MemoHot16>()
            + size_of::<MemoValueSlot>()
            + size_of::<Option<Rc<dyn MemoComputeSlot>>>()
            + size_of::<u32>();

        let sig_bytes: usize = self
            .signals_hot
            .iter()
            .zip(self.signals_cold.iter())
            .filter(|(hot, _)| !hot.disposed())
            .map(|(_, cold)| SIG_SLOT_BYTES + cold.value.extra_heap_bytes())
            .sum();

        let memo_bytes: usize = self
            .memos_hot
            .iter()
            .zip(self.memos_value.iter())
            .filter(|(hot, _)| !hot.disposed())
            .map(|(hot, val)| {
                let deps =
                    self.links.dep_len(hot.deps_head()) * size_of::<super::link_arena::Link32>();
                MEMO_SLOT_BYTES + val.last_good.extra_heap_bytes() + deps
            })
            .sum();

        sig_bytes + memo_bytes
    }

    /// 供 `StorageReport::memo_storage_bytes` 统计 Memo SoA 槽容量总字节数。
    pub(crate) fn memo_storage_bytes(&self) -> usize {
        use std::mem::size_of;
        self.memos_hot.capacity() * size_of::<MemoHot16>()
            + self.memos_value.capacity() * size_of::<MemoValueSlot>()
            + self.memos_compute.capacity() * size_of::<Option<Rc<dyn MemoComputeSlot>>>()
            + self.memo_consumers_head.capacity() * size_of::<u32>()
    }

    #[inline]
    pub(crate) fn live_signal_count(&self) -> usize {
        self.signals_hot.iter().filter(|s| !s.disposed()).count()
    }

    #[inline]
    pub(crate) fn live_memo_count(&self) -> usize {
        self.memos_hot.iter().filter(|m| !m.disposed()).count()
    }

    /// 供 `StorageReport::write_epoch_entries` 统计已发生过真实值推进的活跃来源数。
    pub(crate) fn write_epoch_entries(&self) -> usize {
        let sigs = self
            .signals_hot
            .iter()
            .filter(|s| !s.disposed() && s.is_bumped())
            .count();
        let fields = self.fields.bumped_version_entries();
        let filters = self.filters.bumped_version_entries();
        let app = usize::from(self.appearance_bumped);
        sigs + fields + filters + app
    }

    /// 当前是否处于可记录依赖的活跃 `Eval` 帧（非 `in_eq`）。
    #[inline]
    pub(crate) fn is_eval_tracking(&self) -> bool {
        self.stack.last().is_some_and(|f| f.is_eval() && !f.in_eq())
    }

    /// 指定的 Memo 句柄是否仍存活且处于 `Check | Dirty` 需结算态。
    #[inline]
    pub(crate) fn memo_needs_resolve(&self, id: u32, generation: u32) -> bool {
        self.memos_hot.get(id as usize).is_some_and(|hot| {
            !hot.disposed()
                && hot.generation == generation
                && matches!(hot.state(), MemoState::Check | MemoState::Dirty)
        })
    }

    /// 辅助：在拆分借用中直接读写各源的 `subs_head`（不含 `links`，满足 `SubsHeadStore`）。
    #[inline]
    pub(crate) fn subs_head_of(&self, dep: CompactDep) -> u32 {
        match dep.kind() {
            CompactDepKind::Signal(id) => self.signals_hot[id as usize].subs_head(),
            CompactDepKind::Memo(id) => self.memos_hot[id as usize].subs_head(),
            CompactDepKind::Field(id) => self.fields.get(id).map_or(LINK_NONE, |e| e.subs_head()),
            CompactDepKind::SubtreeStructure(slot) => self
                .subtree_subs_heads
                .get(slot as usize)
                .copied()
                .unwrap_or(LINK_NONE),
            CompactDepKind::Projection(id) => self.projections.subs_head(id),
            CompactDepKind::Filter(id) => self.filters.subs_head(id),
            CompactDepKind::Appearance => self.appearance_subs_head,
        }
    }

    /// 记入当前活跃 `Eval` 帧的依赖（严格要求栈顶为非 `in_eq` 的 `Eval` 帧）。
    #[inline]
    pub(crate) fn note_dep_if_eval(&mut self, dep: CompactDep) {
        let Some(top) = self.stack.last() else {
            return;
        };
        if !top.is_eval() || top.in_eq() {
            return;
        }
        let start = top.deps_start as usize;
        let dfs = top.dfs_index;
        let slice = &self.eval_deps_buf[start..];
        if slice.len() <= 16 {
            if !slice.contains(&dep) {
                self.eval_deps_buf.push(dep);
            }
        } else {
            // `eval_dedup_set` 由单个图共享；按唯一单调的 `dfs_index` 绑定归属帧，
            // 嵌套高扇入帧改写集合后回到外层帧时必须按外层切片重建。
            if self.eval_dedup_owner_dfs != dfs {
                self.eval_dedup_set.clear();
                self.eval_dedup_set.extend(slice.iter().copied());
                self.eval_dedup_owner_dfs = dfs;
            }
            if self.eval_dedup_set.insert(dep) {
                self.eval_deps_buf.push(dep);
            }
        }
    }

    #[inline]
    pub(crate) fn defer_field_reclaim(&mut self, id: u32) {
        self.pending_field_reclaims.push(id);
    }

    #[inline]
    pub(crate) fn defer_filter_reclaim(&mut self, id: u32) {
        self.pending_filter_reclaims.push(id);
    }

    /// 截断 `eval_deps_buf[from..]` 前，把其中尚未建边的字段与过滤依赖排入延迟回收队列。
    pub(crate) fn defer_field_reclaims_from_eval_buf(&mut self, from: usize) {
        for &dep in &self.eval_deps_buf[from..] {
            if let Some(fid) = dep.as_field() {
                self.pending_field_reclaims.push(fid);
            } else if let Some(fid) = dep.as_filter() {
                self.pending_filter_reclaims.push(fid);
            }
        }
    }

    /// 截断 `scc_deps_buf[from..]` 前，把其中尚未建边的字段与过滤依赖排入延迟回收队列。
    pub(crate) fn defer_field_reclaims_from_scc_buf(&mut self, from: usize) {
        for &dep in &self.scc_deps_buf[from..] {
            if let Some(fid) = dep.as_field() {
                self.pending_field_reclaims.push(fid);
            } else if let Some(fid) = dep.as_filter() {
                self.pending_filter_reclaims.push(fid);
            }
        }
    }

    /// 当前是否正处于延迟 panic 前沿复提阶段（`panic = "abort"` 下恒为 `false`）。
    #[inline]
    pub(crate) const fn is_draining_panic_lifts(&self) -> bool {
        #[cfg(panic = "unwind")]
        {
            self.draining_panic_lifts
        }
        #[cfg(not(panic = "unwind"))]
        {
            false
        }
    }

    /// 仅当全部执行栈、未提交依赖缓冲与延迟 panic 前沿复提均已排空（图处于静默点）时
    /// 才回收待释放字段槽，避免嵌套求值、SCC 成员提交或两阶段复提尚未完成时触发提前回收或 ID 复用别名。
    #[inline]
    pub(crate) fn is_quiescent(&self) -> bool {
        let lifts_clear = {
            #[cfg(panic = "unwind")]
            {
                self.pending_panic_lifts.is_empty() && !self.draining_panic_lifts
            }
            #[cfg(not(panic = "unwind"))]
            {
                true
            }
        };
        self.stack.is_empty()
            && self.scc_stack.is_empty()
            && self.eval_deps_buf.is_empty()
            && self.scc_deps_buf.is_empty()
            && lifts_clear
    }

    #[cfg(panic = "unwind")]
    #[inline]
    pub(crate) fn is_pending_panic_lift(&self, memo: u32) -> bool {
        self.pending_panic_lifts
            .iter()
            .any(|entry| entry.memo == memo)
    }

    pub(crate) fn drain_pending_field_reclaims(&mut self) {
        if !self.is_quiescent() {
            return;
        }
        if !self.pending_field_reclaims.is_empty() {
            let mut idx = 0;
            while idx < self.pending_field_reclaims.len() {
                let fid = self.pending_field_reclaims[idx];
                idx += 1;
                self.fields.maybe_reclaim(fid);
            }
            self.pending_field_reclaims.clear();
        }
        if !self.pending_filter_reclaims.is_empty() {
            let mut idx = 0;
            while idx < self.pending_filter_reclaims.len() {
                let fid = self.pending_filter_reclaims[idx];
                idx += 1;
                self.filters.maybe_reclaim(fid);
            }
            self.pending_filter_reclaims.clear();
        }
    }

    /// 栈彻底排空时复位单调 DFS 序号、去重集合归属，并排空延迟字段回收队列。
    #[inline]
    pub(crate) fn finish_if_stack_empty(&mut self) {
        if self.stack.is_empty() {
            self.next_dfs_index = 0;
            self.eval_dedup_owner_dfs = 0;
            self.drain_pending_field_reclaims();
        }
    }

    /// 一次性分配一对连续且不回绕冲突的 stamp（供 Clean-Frontier Lifting 两段遍历共享）。
    #[cfg(panic = "unwind")]
    #[inline]
    pub(crate) fn alloc_lift_stamp_pair(&mut self) -> (u32, u32) {
        if self.lift_stamp >= u32::MAX - 1 {
            self.lift_stamp = 0;
            self.lift_seen.fill(0);
        }
        let first = self.lift_stamp + 1;
        let second = first + 1;
        self.lift_stamp = second;
        if self.lift_seen.len() < self.memos_hot.len() {
            self.lift_seen.resize(self.memos_hot.len(), 0);
        }
        (first, second)
    }

    /// 释放一个已退订 Signal 槽位并回收其值（无堆分配）。
    pub(crate) fn finish_dispose_signal(&mut self, id: u32, pending_drops: &mut Vec<PendingDrop>) {
        let idx = id as usize;
        let old_val = std::mem::replace(&mut self.signals_cold[idx].value, ValueSlot::Empty);
        if let Some(drop_item) = old_val.into_pending_drop() {
            pending_drops.push(drop_item);
        }
        self.signals_cold[idx].write_attempts = 0;
        let retired = self.signals_hot[idx].generation == u32::MAX;
        if !retired {
            self.free_signals.push(id);
        }
    }

    /// 释放一个已退订 Memo 槽位并回收其计算闭包与值。
    pub(crate) fn finish_dispose_memo(&mut self, id: u32, pending_drops: &mut Vec<PendingDrop>) {
        let idx = id as usize;
        if let Some(compute) = self.memos_compute[idx].take()
            && let Some(drop_item) = PendingDrop::from_compute(compute)
        {
            pending_drops.push(drop_item);
        }
        let old_val = std::mem::replace(&mut self.memos_value[idx].last_good, ValueSlot::Empty);
        if let Some(drop_item) = old_val.into_pending_drop() {
            pending_drops.push(drop_item);
        }
        self.memos_value[idx].value_rev = 0;
        self.memo_outcome_rev_hi.remove(&id);
        self.memo_panics.remove(&id);
        self.memo_selectors_head.remove(&id);
        self.memos_hot[idx].set_has_selectors(false);
        self.memos_hot[idx].set_has_editor_consumer(false);
        let retired = self.memos_hot[idx].generation == u32::MAX;
        if !retired {
            self.free_memos.push(id);
        }
    }
}

/// 拆分视图：`SubsHeadStore` 实现，允许 `&mut LinkArena` 与源头表并存借用。
pub(crate) struct GraphSubsView<'a> {
    pub(crate) signals_hot: &'a mut [SignalHot16],
    pub(crate) memos_hot: &'a mut [MemoHot16],
    pub(crate) fields: &'a mut FieldDepTable,
    pub(crate) projections: &'a mut ProjectionDepTable,
    pub(crate) filters: &'a mut FilterDepTable,
    pub(crate) appearance_subs_head: &'a mut u32,
    pub(crate) subtree_subs_heads: &'a mut Vec<u32>,
    pub(crate) subtree_versions: &'a mut Vec<u64>,
    pub(crate) subtree_consumers_heads: &'a mut Vec<u32>,
    pub(crate) subtree_watcher_count: &'a mut u32,
}

impl SubsHeadStore for GraphSubsView<'_> {
    #[inline]
    fn subs_head(&self, dep: CompactDep) -> u32 {
        match dep.kind() {
            CompactDepKind::Signal(id) => self.signals_hot[id as usize].subs_head(),
            CompactDepKind::Memo(id) => self.memos_hot[id as usize].subs_head(),
            CompactDepKind::Field(id) => self.fields.get(id).map_or(LINK_NONE, |e| e.subs_head()),
            CompactDepKind::SubtreeStructure(slot) => self
                .subtree_subs_heads
                .get(slot as usize)
                .copied()
                .unwrap_or(LINK_NONE),
            CompactDepKind::Projection(id) => self.projections.subs_head(id),
            CompactDepKind::Filter(id) => self.filters.subs_head(id),
            CompactDepKind::Appearance => *self.appearance_subs_head,
        }
    }

    #[inline]
    fn set_subs_head(&mut self, dep: CompactDep, head: u32) {
        match dep.kind() {
            CompactDepKind::Signal(id) => self.signals_hot[id as usize].set_subs_head(head),
            CompactDepKind::Memo(id) => self.memos_hot[id as usize].set_subs_head(head),
            CompactDepKind::Field(id) => {
                if let Some(entry) = self.fields.get_mut(id) {
                    entry.set_subs_head(head);
                }
            }
            CompactDepKind::SubtreeStructure(slot) => {
                let idx = slot as usize;
                if idx >= self.subtree_subs_heads.len() {
                    let new_len = idx + 1;
                    self.subtree_versions.resize(new_len, 1);
                    self.subtree_subs_heads.resize(new_len, LINK_NONE);
                    self.subtree_consumers_heads.resize(new_len, CONSUMER_NONE);
                }
                let was = self.subtree_subs_heads[idx] != LINK_NONE;
                let now = head != LINK_NONE;
                self.subtree_subs_heads[idx] = head;
                if !was && now {
                    *self.subtree_watcher_count += 1;
                } else if was && !now {
                    *self.subtree_watcher_count = self.subtree_watcher_count.saturating_sub(1);
                }
            }
            CompactDepKind::Projection(id) => self.projections.set_subs_head(id, head),
            CompactDepKind::Filter(id) => self.filters.set_subs_head(id, head),
            CompactDepKind::Appearance => *self.appearance_subs_head = head,
        }
    }
}

/// 拆分视图：`ConsumerHeadStore` 实现，允许 `&mut ConsumerArena` 与源头表并存借用。
pub(crate) struct GraphConsumersView<'a> {
    pub(crate) signals_hot: &'a mut [SignalHot16],
    pub(crate) signal_consumers_head: &'a mut [u32],
    pub(crate) memos_hot: &'a mut [MemoHot16],
    pub(crate) memo_consumers_head: &'a mut [u32],
    pub(crate) fields: &'a mut FieldDepTable,
    pub(crate) projections: &'a mut ProjectionDepTable,
    pub(crate) filters: &'a mut FilterDepTable,
    pub(crate) appearance_consumers_head: &'a mut u32,
    pub(crate) appearance_has_editor: &'a mut bool,
    pub(crate) subtree_consumers_heads: &'a mut Vec<u32>,
    pub(crate) subtree_subs_heads: &'a mut Vec<u32>,
    pub(crate) subtree_versions: &'a mut Vec<u64>,
}

impl ConsumerHeadStore for GraphConsumersView<'_> {
    #[inline]
    fn consumers_head(&self, dep: CompactDep) -> u32 {
        match dep.kind() {
            CompactDepKind::Signal(id) => self
                .signal_consumers_head
                .get(id as usize)
                .copied()
                .unwrap_or(CONSUMER_NONE),
            CompactDepKind::Memo(id) => self
                .memo_consumers_head
                .get(id as usize)
                .copied()
                .unwrap_or(CONSUMER_NONE),
            CompactDepKind::Field(id) => self
                .fields
                .get(id)
                .map_or(CONSUMER_NONE, |e| e.consumers_head),
            CompactDepKind::SubtreeStructure(slot) => self
                .subtree_consumers_heads
                .get(slot as usize)
                .copied()
                .unwrap_or(CONSUMER_NONE),
            CompactDepKind::Projection(id) => self.projections.consumers_head(id),
            CompactDepKind::Filter(id) => self.filters.consumers_head(id),
            CompactDepKind::Appearance => *self.appearance_consumers_head,
        }
    }

    #[inline]
    fn set_consumers_head(&mut self, dep: CompactDep, head: u32) {
        match dep.kind() {
            CompactDepKind::Signal(id) => {
                self.signal_consumers_head[id as usize] = head;
            }
            CompactDepKind::Memo(id) => {
                self.memo_consumers_head[id as usize] = head;
            }
            CompactDepKind::Field(id) => {
                if let Some(entry) = self.fields.get_mut(id) {
                    entry.consumers_head = head;
                }
            }
            CompactDepKind::SubtreeStructure(slot) => {
                let idx = slot as usize;
                if idx >= self.subtree_consumers_heads.len() {
                    let new_len = idx + 1;
                    self.subtree_versions.resize(new_len, 1);
                    self.subtree_subs_heads.resize(new_len, LINK_NONE);
                    self.subtree_consumers_heads.resize(new_len, CONSUMER_NONE);
                }
                self.subtree_consumers_heads[idx] = head;
            }
            CompactDepKind::Projection(id) => self.projections.set_consumers_head(id, head),
            CompactDepKind::Filter(id) => self.filters.set_consumers_head(id, head),
            CompactDepKind::Appearance => *self.appearance_consumers_head = head,
        }
    }

    #[inline]
    fn has_editor_consumer(&self, dep: CompactDep) -> bool {
        match dep.kind() {
            CompactDepKind::Signal(id) => self
                .signals_hot
                .get(id as usize)
                .is_some_and(|s| s.has_editor_consumer()),
            CompactDepKind::Memo(id) => self
                .memos_hot
                .get(id as usize)
                .is_some_and(|m| m.has_editor_consumer()),
            CompactDepKind::Field(id) => {
                self.fields.get(id).is_some_and(|e| e.has_editor_consumer())
            }
            CompactDepKind::Filter(id) => self.filters.has_editor(id),
            CompactDepKind::Appearance => *self.appearance_has_editor,
            CompactDepKind::SubtreeStructure(_) | CompactDepKind::Projection(_) => false,
        }
    }

    #[inline]
    fn set_has_editor_consumer(&mut self, dep: CompactDep, has: bool) {
        match dep.kind() {
            CompactDepKind::Signal(id) => {
                self.signals_hot[id as usize].set_has_editor_consumer(has);
            }
            CompactDepKind::Memo(id) => {
                self.memos_hot[id as usize].set_has_editor_consumer(has);
            }
            CompactDepKind::Field(id) => {
                if let Some(entry) = self.fields.get_mut(id) {
                    entry.set_has_editor_consumer(has);
                }
            }
            CompactDepKind::Filter(id) => self.filters.set_has_editor(id, has),
            CompactDepKind::Appearance => *self.appearance_has_editor = has,
            CompactDepKind::SubtreeStructure(_) | CompactDepKind::Projection(_) => {}
        }
    }
}

/// 拆分借用宏辅助：从 `ReactiveGraph` 构造 `GraphSubsView` 或 `GraphConsumersView`。
impl ReactiveGraph {
    #[inline]
    pub(crate) fn replace_memo_deps_with_hooks<FAdd, FRem>(
        &mut self,
        memo: u32,
        new_deps: &[(CompactDep, u64)],
        on_kept_or_added: FAdd,
        on_removed: FRem,
    ) where
        FAdd: FnMut(CompactDep, bool),
        FRem: FnMut(CompactDep),
    {
        let deps_head = self.memos_hot[memo as usize].deps_head();
        let mut view = GraphSubsView {
            signals_hot: &mut self.signals_hot,
            memos_hot: &mut self.memos_hot,
            fields: &mut self.fields,
            projections: &mut self.projections,
            filters: &mut self.filters,
            appearance_subs_head: &mut self.appearance_subs_head,
            subtree_subs_heads: &mut self.subtree_subs_heads,
            subtree_versions: &mut self.subtree_versions,
            subtree_consumers_heads: &mut self.subtree_consumers_heads,
            subtree_watcher_count: &mut self.subtree_watcher_count,
        };
        let next_head = self.links.replace_deps(
            memo,
            deps_head,
            new_deps,
            &mut view,
            on_kept_or_added,
            on_removed,
        );
        self.memos_hot[memo as usize].set_deps_head(next_head);
    }

    pub(crate) fn clear_memo_deps_with_hook<FRem>(&mut self, memo: u32, on_removed: FRem)
    where
        FRem: FnMut(CompactDep),
    {
        let deps_head = self.memos_hot[memo as usize].deps_head();
        self.memos_hot[memo as usize].set_deps_head(LINK_NONE);
        if deps_head == LINK_NONE {
            return;
        }
        let mut view = GraphSubsView {
            signals_hot: &mut self.signals_hot,
            memos_hot: &mut self.memos_hot,
            fields: &mut self.fields,
            projections: &mut self.projections,
            filters: &mut self.filters,
            appearance_subs_head: &mut self.appearance_subs_head,
            subtree_subs_heads: &mut self.subtree_subs_heads,
            subtree_versions: &mut self.subtree_versions,
            subtree_consumers_heads: &mut self.subtree_consumers_heads,
            subtree_watcher_count: &mut self.subtree_watcher_count,
        };
        self.links.clear_memo_deps(deps_head, &mut view, on_removed);
    }

    pub(crate) fn unlink_all_subscribers(&mut self, dep: CompactDep) {
        let mut view = GraphSubsView {
            signals_hot: &mut self.signals_hot,
            memos_hot: &mut self.memos_hot,
            fields: &mut self.fields,
            projections: &mut self.projections,
            filters: &mut self.filters,
            appearance_subs_head: &mut self.appearance_subs_head,
            subtree_subs_heads: &mut self.subtree_subs_heads,
            subtree_versions: &mut self.subtree_versions,
            subtree_consumers_heads: &mut self.subtree_consumers_heads,
            subtree_watcher_count: &mut self.subtree_watcher_count,
        };
        // 借用 split：先收集被改动的 (sub, old_head, next_dep) 再批量更新 memos_hot，
        // 避免同时借用 memos_hot 与 GraphSubsView。
        let mut head_updates: Vec<(u32, u32, u32)> = Vec::new();
        self.links
            .unlink_all_subscribers(dep, &mut view, |sub, old, next| {
                head_updates.push((sub, old, next));
            });
        for (sub, old, next) in head_updates {
            if self.memos_hot[sub as usize].deps_head() == old {
                self.memos_hot[sub as usize].set_deps_head(next);
            }
        }
    }

    pub(crate) fn consumers_view(&mut self) -> (&mut ConsumerArena, GraphConsumersView<'_>) {
        (
            &mut self.consumers,
            GraphConsumersView {
                signals_hot: &mut self.signals_hot,
                signal_consumers_head: &mut self.signal_consumers_head,
                memos_hot: &mut self.memos_hot,
                memo_consumers_head: &mut self.memo_consumers_head,
                fields: &mut self.fields,
                projections: &mut self.projections,
                filters: &mut self.filters,
                appearance_consumers_head: &mut self.appearance_consumers_head,
                appearance_has_editor: &mut self.appearance_has_editor,
                subtree_consumers_heads: &mut self.subtree_consumers_heads,
                subtree_subs_heads: &mut self.subtree_subs_heads,
                subtree_versions: &mut self.subtree_versions,
            },
        )
    }
}
