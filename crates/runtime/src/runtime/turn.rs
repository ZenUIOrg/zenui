//! runtime `turn` 子模块。
//!
//! turn 循环：刷新、收尾、预算与报告通道；输入、焦点与文本入口位于
//! `input`/`focus`/`text` 子模块。

use super::state::QuarantineCtx;
use super::*;

impl State {
    /// 取走 Delivery 批次收尾仍未消费的 flush 错误。
    ///
    /// 多树 flush 的第一棵经返回值传播，其余在 `turn.extra_flush_errors`；
    /// 批次报告在结束 turn 归属前把它们全部收走，不能静默清空。批次末
    /// 处理器错误、预算超限、`FieldFault`/`CleanupPanicked` 与尚未消费的
    /// 其余失败由 [`State::finish_delivery_turn`] 一并收走；批次内排队的
    /// Intent 由 [`Runtime::drive_tasks`] 在同一批次内 drain。
    pub(crate) fn take_turn_extras(&mut self) -> Vec<MountError> {
        let mut extras = std::mem::take(&mut self.turn.extra_flush_errors);
        if let Some(error) = self.take_structure_write() {
            extras.push(error);
        }
        extras
    }

    /// 结束一个没有收尾报告的直接原语 turn（提前返回、`set_row_windows`
    /// 失败批次）。
    ///
    /// 这些路径没有 [`TurnReport`] 可写；本 turn 暂存的 handler 错误与排队
    /// Intent 属于这个被放弃的 turn，不能让它们在同一次公开刷新里复活，也
    /// 不能留给下一次无关 turn 执行。更早 turn 的记录不受影响：被中断的
    /// Delivery 批次留下的 Intent，以及非 turn 刷新暂存、等待下一次普通
    /// turn 的 handler 错误都必须保留。cleanup panic 仍保留在开发诊断里。
    /// Delivery 批次不能用这个入口：它有自己的 `DeliveryReport` 通道，
    /// 由 [`State::finish_delivery_turn`] 收走可报告的错误，并由
    /// [`Runtime::drain_delivery_intents`] 在同批次内 drain 排队 Intent。
    pub(crate) fn end_turn_scope(&mut self) {
        let abandoned = self.turn.active.then_some(self.turn.epoch);
        self.turn.active = false;
        if let Some(epoch) = abandoned {
            self.turn
                .pending_errors
                .retain(|error| error.epoch != epoch);
            self.turn
                .queued_intents
                .retain(|queued| queued.epoch != epoch);
        }
        self.turn.field_faults.clear();
        self.turn.cleanup_panics.clear();
        self.turn.extra_flush_errors.clear();
        self.turn.budget_exceeded = false;
        self.turn.flush_failed = false;
        // 未被结算的能力命令属于被放弃的 turn。外层能力结算正在进行时，
        // 嵌套入口的 Drop 不清队列：命令由外层循环消费。
        if !self.capability_drain_active {
            self.pending_capabilities.clear();
        }
        // 没有被任一 staging 检查或批次报告消费的标记不能留给下一个 turn。
        self.structure_write = None;
        self.structure_write_scopes.clear();
    }

    /// 结束一个 Delivery 批次，返回可并入 `DeliveryReport` 的错误。
    ///
    /// 批次末 flush 会运行焦点/blur 处理器，并可能记录创建拒绝、并发
    /// Context/Write 错误、绑定 fault 与 cleanup panic；它们的 `Err`/panic
    /// 与预算超限没有独立 [`TurnReport`] 可写，但批次报告是这些错误的
    /// 通道，不能像直接原语的提前返回那样静默清空。只收走本批次 epoch 的
    /// pending 记录（flush 暂存项在记录时带上当前 epoch）：非 turn 刷新
    /// 暂存的错误等待下一次普通 turn，不能冒充批次错误。turn 级集合
    /// （field fault、cleanup panic、多树其余失败与结构写入标记）属于本
    /// 批次，一并转成批次通道的错误。
    pub(crate) fn finish_delivery_turn(&mut self) -> Vec<MountError> {
        let epoch = self.turn.epoch;
        let mut errors = Vec::new();
        let mut retained = Vec::new();
        for error in self.turn.pending_errors.drain(..) {
            if error.epoch == epoch {
                errors.push(error.into_mount_error());
            } else {
                retained.push(error);
            }
        }
        self.turn.pending_errors = retained;
        let budget_exceeded = std::mem::take(&mut self.turn.budget_exceeded);
        errors.extend(
            std::mem::take(&mut self.turn.field_faults)
                .into_iter()
                .map(MountError::Read),
        );
        errors.extend(
            std::mem::take(&mut self.turn.cleanup_panics)
                .into_iter()
                .map(MountError::CleanupPanicked),
        );
        // `drive_tasks` 通常在批次 flush 后已经用 `take_turn_extras` 取走
        // 多树其余失败与结构写入标记；这里收走尚未消费的项，避免静默清空。
        errors.append(&mut std::mem::take(&mut self.turn.extra_flush_errors));
        if let Some(error) = self.take_structure_write() {
            errors.push(error);
        }
        if budget_exceeded
            && !errors
                .iter()
                .any(|e| matches!(e, MountError::BudgetExceeded))
        {
            errors.push(MountError::BudgetExceeded);
        }
        self.turn.active = false;
        self.structure_write_scopes.clear();
        errors
    }

    /// 扣减一次本 turn 共享的结构/焦点收敛轮次；超出预算返回 `false`。
    pub(crate) fn charge_structure_round(&mut self) -> bool {
        if self.turn.structure_rounds >= TurnBudget::DEFAULT.structure_rounds {
            return false;
        }
        self.turn.structure_rounds += 1;
        true
    }

    /// 记录一个被捕获的 cleanup 或释放批次析构 panic；同一消息在同一窗口
    /// 下只上报一次。
    ///
    /// 清理链在 turn 结算内运行时，panic 同时归入该 turn 的
    /// [`TurnError::CleanupPanicked`]；`RefreshReport` 的开发诊断保留不变。
    pub(crate) fn record_cleanup_panic(&mut self, panic: PanicInfo) {
        let diagnostic = RuntimeDiagnostic::CleanupPanicked(panic.clone());
        self.push_diagnostic(diagnostic);
        if self.turn.active && !self.turn.cleanup_panics.contains(&panic) {
            self.turn.cleanup_panics.push(panic);
        }
    }

    /// 从 Idle 状态开始一个新 turn 的预算计数；暂存错误保留给收尾报告。
    ///
    /// 每个 turn 取新的单调 epoch；处理器错误与排队 Intent 据此只归属于
    /// 记录它们的 turn，收尾不会误领更早的记录。同时推进提交日志的 turn
    /// 序号：上一次 turn 没有走到 step 0 就结束时，它留下的写尝试不能在
    /// 本次 turn 的 flush 里推进编辑器代数。
    pub(crate) fn begin_turn(&mut self) {
        if !self.turn.active && !self.capability_drain_active {
            // 最外层 turn 开始：能力命令的结算预算按公开入口重置；嵌套
            // turn 与能力结算内的命令保留计数，保证一次结算的命令总量有界。
            self.settlement_capabilities = 0;
            self.capability_drain_active = false;
        }
        self.turn.active = true;
        self.turn.epoch = self.next_turn_epoch;
        self.next_turn_epoch = self.next_turn_epoch.saturating_add(1);
        self.turn.handlers = 0;
        self.turn.window_requests = 0;
        self.turn.structure_rounds = 0;
        self.turn.budget_exceeded = false;
        // 上一次 turn 若在收尾前失败，这些批次内的错误已随它的报告结束；
        // 不能把它们算到下一个无关 turn。
        self.turn.field_faults.clear();
        self.turn.cleanup_panics.clear();
        self.turn.extra_flush_errors.clear();
        // 未被消费的 staging 写入标记同上：它属于上一个 turn 的 flush，
        // 不能让下一次无关 turn 在开头把旧标记当成新错误。作用域栈正常
        // 情况下已经为空；防御性清空只针对 unwind 穿过带借用析构的路径。
        self.structure_write = None;
        self.structure_write_scopes.clear();
        // 上一个 turn 未被消费的创建拒绝不带入新 turn。
        self.creation_error = None;
        // 已释放 Store 的读取器不参与新 turn 的读取与计费。
        self.prune_store_readers();
        // 上一次 turn 的 drain 若因内部 panic 中断，下一 turn 仍必须能继续。
        self.turn.draining_intents = false;
        // 正在路由的 contextmenu 位置随新 turn 清空；请求本身保留到宿主结算。
        self.turn.context_menu_position = None;
        // 独立的公开 turn 从干净的刷新记录开始；同一入口内的嵌套 turn 由
        // drain 在 `begin_turn` 之后恢复这个标记。
        self.turn.flush_failed = false;
        self.pending.borrow_mut().begin_turn();
    }

    /// 记录处理器错误或排队 Intent 时使用的 turn 归属；不在 turn 内为 0。
    pub(super) fn current_turn_epoch(&self) -> u64 {
        if self.turn.active { self.turn.epoch } else { 0 }
    }
}

impl State {
    /// 记录元素所属树当前的脏标记；元素没有树时为空基线。
    pub(super) fn tree_dirty_baseline(&self, element: usize) -> TreeDirtyBaseline {
        let tree = self.tree_for_element(element);
        TreeDirtyBaseline {
            tree,
            was_dirty: tree.is_some_and(|tree| self.dirty_trees.contains(&tree)),
        }
    }

    /// 按树槽位记录脏标记；焦点移动的基线在 set_focused_in 之前取。
    pub(super) fn tree_dirty_baseline_for(&self, tree: TreeSlot) -> TreeDirtyBaseline {
        TreeDirtyBaseline {
            tree: Some(tree),
            was_dirty: self.dirty_trees.contains(&tree),
        }
    }

    /// 把树级脏标记恢复到本地改动之前；调用方必须已经恢复了本地帧。
    pub(super) fn restore_tree_dirty(&mut self, baseline: TreeDirtyBaseline) {
        let Some(tree) = baseline.tree else {
            return;
        };
        if baseline.was_dirty {
            self.dirty_trees.insert(tree);
        } else {
            self.dirty_trees.remove(&tree);
        }
    }
}

impl TurnScopeGuard {
    /// 接管一个已经 [`State::begin_turn`] 的 turn。
    pub(super) fn adopt(state: Rc<RefCell<State>>) -> Self {
        Self { state }
    }
}

impl Drop for TurnScopeGuard {
    fn drop(&mut self) {
        // 正常收尾（`drain_turn_state`）已经把 `active` 置为 false；只有
        // 没走到收尾的出口会命中这里。若此刻状态仍被借用（异常路径），
        // 放弃清理好过在析构里再次 panic。
        let Ok(mut state) = self.state.try_borrow_mut() else {
            return;
        };
        if state.turn.active {
            state.end_turn_scope();
        }
    }
}

/// 为一次事件槽调用计数；超过 `TurnBudget::DEFAULT.handlers` 时返回 true。
pub(super) fn charge_handler_slot() -> bool {
    with_state(|state| {
        if state.turn.handlers >= TurnBudget::DEFAULT.handlers {
            state.turn.budget_exceeded = true;
            return true;
        }
        state.turn.handlers += 1;
        false
    })
}

/// 拟议结构失败时的报告优先级。
///
/// 结构 staging 记下的写入拒绝优先于同一作用域里随后发现的 factory/挂载
/// 错误（拒绝优先）：拒绝本身就是拟议结构失败的原因，不能
/// 因为 `mount_plan` 或预刷新后来的错误把它静默降级。用户 panic 仍按 panic
/// 报告，标记只被消费——把 panic 换成写入拒绝会掩盖开发期错误。
pub(super) fn structure_failure(
    error: MountError,
    structure_write: Option<MountError>,
) -> MountError {
    match error {
        MountError::Panic(_) | MountError::FactoryPanicked(_) => error,
        _ => structure_write.unwrap_or(error),
    }
}

pub(super) fn turn_error_from_mount(error: MountError) -> TurnError {
    match error {
        MountError::FactoryFailed(error) => TurnError::FactoryFailed(*error),
        MountError::FactoryPanicked(panic) | MountError::Panic(panic) => {
            TurnError::FactoryPanicked(panic)
        }
        MountError::StructureWriteRejected { .. } => TurnError::StructureWriteRejected,
        MountError::Context { operation, phase } => {
            TurnError::Reactive(ReactiveError::Context { operation, phase })
        }
        MountError::Write(error) => TurnError::Reactive(ReactiveError::Write(error)),
        MountError::Read(fault) => TurnError::FieldFault(fault),
        MountError::Field(error) => TurnError::FieldFault(ReadFault::FieldMissing(error)),
        MountError::Store(error) => TurnError::Reactive(ReactiveError::Store(error)),
        MountError::WrongStore { expected, found } => {
            TurnError::Reactive(ReactiveError::WrongStore { expected, found })
        }
        MountError::DuplicateKey => TurnError::Reactive(ReactiveError::DuplicateKey),
        // 创建拒绝保留 typed 原因；它在 flush 里与 Context/Write 同时出现时
        // 由 `take_flush_faults` 的主错误优先级决定谁经入口返回。
        MountError::Creation(error) => TurnError::Creation(error),
        // 批次报告的错误变体只用于 `DeliveryReport`；若它们出现在 turn
        // 通道，保留 handler/budget 的 typed 语义。
        MountError::HandlerFailed(error) => TurnError::HandlerFailed(error),
        MountError::HandlerPanicked(panic) => TurnError::HandlerPanicked(panic),
        MountError::BudgetExceeded => TurnError::BudgetExceeded(TurnBudget::DEFAULT),
        MountError::CleanupPanicked(panic) => TurnError::CleanupPanicked(panic),
        // 其余 typed 失败都来自拟议结构（Show/For 分支或行）的挂载；turn
        // 边界按文档的 factory 契约归为 FactoryFailed，并保留内层错误。
        // `MountError` 非穷尽，后续阶段新增的变体也走这条兜底。
        error => TurnError::FactoryFailed(error),
    }
}

/// 记录 handler 结果；返回是否停止本事件后续阶段与默认动作。
pub(super) fn record_handler_stop(
    outcome: Result<HandlerOutcome, PanicInfo>,
    report: &mut TurnReport,
) -> bool {
    match outcome {
        Ok(HandlerOutcome::Ok) => false,
        Ok(HandlerOutcome::Err(error)) => {
            report.push_error(TurnError::HandlerFailed(error));
            true
        }
        Err(panic) => {
            report.push_error(TurnError::HandlerPanicked(panic));
            true
        }
    }
}

/// 把一次 handler 结果记入 turn 报告；返回是否发生了 panic。
pub(super) fn record_handler_outcome(
    outcome: Result<HandlerOutcome, PanicInfo>,
    report: &mut TurnReport,
) -> bool {
    match outcome {
        Ok(HandlerOutcome::Ok) => false,
        Ok(HandlerOutcome::Err(error)) => {
            report.push_error(TurnError::HandlerFailed(error));
            false
        }
        Err(panic) => {
            report.push_error(TurnError::HandlerPanicked(panic));
            true
        }
    }
}

/// 一次能力结算的作用域；unwind 时恢复标志并丢弃未消费的命令。
///
/// 正常结束时队列已经被取空（或预算超限清空）；Drop 的清理只兜住
/// panic 展开，避免 `capability_drain_active` 永久为真。
struct CapabilityDrainGuard;

impl CapabilityDrainGuard {
    fn enter() -> Option<Self> {
        let already = with_state(|state| {
            let was = state.capability_drain_active;
            state.capability_drain_active = true;
            was
        });
        // 不能用 `then_some`：它会先构造 guard，再在 `already` 为真时丢弃，
        // 析构立刻清空嵌套入口借用的队列。
        (!already).then(|| Self)
    }
}

impl Drop for CapabilityDrainGuard {
    fn drop(&mut self) {
        with_state(|state| {
            state.capability_drain_active = false;
            state.pending_capabilities.clear();
        });
    }
}

impl Runtime {
    /// 刷新全部已提交树，并返回自上次报告以来的有效呈现变化。
    ///
    /// 报告是累计的：命令内部的刷新不会丢弃变化，调用方可以在一个 turn
    /// 结束后读取它，看到本 turn 推进过 revision 的树。
    ///
    /// # 错误与优先级
    ///
    /// flush 的 typed 失败不变成入口错误：`Err` 只表示刷新前置条件不成立
    /// （没有已提交界面）；每一棵失败的树都进入 [`RefreshReport::errors`]，
    /// 同一棵树内同时记录的绑定 fault 仍由 [`RefreshReport::faults`] 交付。
    /// 活动 turn 内的多树失败仍进入该 turn 的 `TurnReport.errors`。
    ///
    /// 同一轮 flush 里结构写入拒绝、`Context` fault、`Write` 错误与隐式
    /// 创建拒绝可能同时出现；`State::take_flush_faults` 只把优先级最高的
    /// 一类作为本轮的入口错误（**StructureWriteRejected → Context → Write
    /// → Creation**），其余已经取走并以 typed 错误暂存到本轮记录，不会留在
    /// `fault`/`write_error` 里阻塞下一轮。缓冲的创建拒绝保持
    /// [`TurnError::Creation`]；多棵树同一轮失败时，第一棵树的错误是本轮
    /// 第二个错误，后续树的错误按树顺序追加。非 turn 的公开刷新把失败树
    /// 记入 `RefreshReport::errors`；非 turn 暂存的 flush 错误没有本次报告
    /// 通道，由下一次普通 turn 收尾取走，不能冒充另一批次的结果。
    pub fn refresh(&mut self) -> Result<RefreshReport, MountError> {
        if self.tree_keys().is_empty() {
            // 没有已提交界面时刷新不会运行 step 0/值阶段；委托清理丢弃
            // 已消费提交与删除行历史，返回的前置条件错误保持不变。
            self.settle_windowless_cleanup();
            return Err(MountError::Component("no committed interface is mounted"));
        }
        let result = self.refresh_internal();
        let mut report = self.take_refresh_report();
        if let Err(error) = result {
            // `refresh_internal` 把额外失败树记入 `refresh_errors`；第一棵
            // 仍经返回值传播。报告是刷新边界的唯一错误通道，两者在同一份
            // 报告里交付。
            report.errors.insert(0, error);
        }
        Ok(report)
    }

    pub(crate) fn refresh_internal(&mut self) -> Result<(), MountError> {
        // 同一个 settlement 内的刷新已经运行并失败：失败的 Show/For 仍带
        // dirty 标记，下一次独立 turn 会重试一次。这里不再重跑，避免剩余
        // 排队 Intent 的嵌套 turn 或同 turn 的后续收尾重复执行用户 factory、
        // 重复报告同一个错误。非 turn 刷新（`turn.active` 为假）不受影响。
        // 公开 `Runtime::refresh` 不安装线程上下文，这里直接借用 state。
        let settlement_failed = {
            let state = self.state.borrow();
            state.turn.active && state.turn.flush_failed
        };
        if settlement_failed {
            return Ok(());
        }
        let result = self.refresh_internal_once();
        // 已释放 Store 的读取器不参与后续 turn。成功与失败都回收：失败帧
        // 里的工厂/绑定可能登记了新的读取器，重试循环不能让
        // `store_reader_entries` 随每次失败增长。
        self.state.borrow_mut().prune_store_readers();
        if result.is_err() {
            let mut state = self.state.borrow_mut();
            if state.turn.active {
                state.turn.flush_failed = true;
            }
        }
        result
    }

    pub(super) fn refresh_internal_once(&mut self) -> Result<(), MountError> {
        if self.tree_keys().is_empty() {
            // 没有已提交界面时没有绑定需要读到删除帧；延迟清理不能只等
            // 值阶段之后的清扫——窗口关闭后的应用命令、任务批次与公开
            // 刷新入口永远走不到那里，行历史与等值提交会留到 runtime 结束。
            self.settle_windowless_cleanup();
            return Err(MountError::Component("no committed interface is mounted"));
        }
        // flush 内（memo、工厂、焦点结算）发起的 Store 写入记录 `in_flush`：
        // 它们不是某个文本编辑的处理器写入，等值尝试不能结算后来的编辑。
        let flush_pending = Rc::clone(&self.state.borrow().pending);
        let _flush_scope = FlushScope::enter(&flush_pending);
        {
            let mut state = self.state.borrow_mut();
            state.read_faults.clear();
            if !state.turn.active {
                // 非 turn 刷新每次重新收集；未被报告取走的旁路错误与上一轮
                // 残留的结构/焦点共享预算不能留给下一次无关刷新。
                state.refresh_errors.clear();
                state.turn.structure_rounds = 0;
                state.turn.budget_exceeded = false;
            }
            // 上一个 turn 的补丁已经交付；新 turn 从空日志开始。
            state.binding_patches.clear();
        }
        let consumed = self.prepare_pending_commits();
        let mut creation = None;
        self.flush_prepared_round(consumed, &mut creation)?;
        self.settle_focus(&mut creation)?;
        // 结构提交与 owner 释放期间记录的创建拒绝在 flush 末尾交付；它不影响
        // 已提交的写入与结构，但必须进入本 turn 的错误通道。
        let creation = creation.or_else(|| self.state.borrow_mut().creation_error.take());
        if let Some(error) = creation {
            self.clear_invalid_focus();
            return Err(MountError::Creation(error));
        }
        Ok(())
    }

    /// flush step 0：把累计在 `pending` 队列中的 Store 提交转换为投影/字段失效与 quarantine 集合，
    /// 返回本次已扫描日志的 `consumed` 游标；由 `refresh_internal_once` 与 `settle_focus` 共用。
    pub(super) fn prepare_pending_commits(&mut self) -> usize {
        let (consumed, stores) = {
            let state = self.state.borrow();
            let pending = state.pending.borrow();
            let mut stores: Vec<StoreId> = pending.stores().collect();
            stores.sort();
            stores.dedup();
            (pending.mark(), stores)
        };
        // 通用 Store 的投影 `For` 没有 Todo filter 的 `Rows` 槽；按 StoreId
        // 保守标脏：任一提交都可能改变成员、顺序或行数据。
        for store in stores {
            let mut state = self.state.borrow_mut();
            if let Some(proj_id) = state.reactive.projections.lookup(store) {
                state.bump_compact(crate::reactive::compact_dep::CompactDep::projection(
                    proj_id,
                ));
            }
        }
        // 通用行字段：精确字段变化按已观察 `(RowId, FieldId)` 惰性失效；删除行精准失效
        // 该行在 `FieldDepTable` 中已驻留的全部观察字段。Todo Store 的提交在
        // `finish_transaction` 里同步应用，这里跳过以免重复。
        let state_rc = self.state.clone();
        let todo_store = state_rc.borrow().todo_store_id();
        let pending = Rc::clone(&state_rc.borrow().pending);
        {
            let mut pending = pending.borrow_mut();
            let current_turn = pending.turn;
            let mut state = state_rc.borrow_mut();
            let runtime = state.id;
            for (store, changes, updated, entry_turn, in_flush) in pending.entries_mut() {
                if !changes.removed.is_empty() {
                    state
                        .pending_quarantine_rows
                        .extend(changes.removed.iter().copied());
                }
                if !changes.membership.is_empty() {
                    state.pending_quarantine_stores.insert(store);
                }
                if Some(store) == todo_store {
                    updated.clear();
                    continue;
                }
                let handler_attempts = entry_turn == current_turn && !in_flush;
                for (row, field) in &changes.fields {
                    let key = crate::node::FieldKey::new(runtime, store, Some(*row), *field, None);
                    state.bump_field_if_observed(key);
                    if !handler_attempts {
                        state.note_field_write_attempt(key);
                    }
                }
                if handler_attempts {
                    state.note_row_write_attempts(store, updated);
                }
                let store_idx = store.index();
                for row in &changes.removed {
                    let observed: Vec<u32> =
                        state.reactive.fields.observed_ids_for_row(*row).to_vec();
                    for fid in observed {
                        let matches_store = state
                            .reactive
                            .fields
                            .get(fid)
                            .is_some_and(|e| e.key.store == store_idx);
                        if !matches_store {
                            continue;
                        }
                        state.bump_compact(crate::reactive::compact_dep::CompactDep::field(fid));
                        if state
                            .reactive
                            .fields
                            .get(fid)
                            .is_some_and(|e| e.has_editor_consumer())
                        {
                            state.reactive.fields.bump_write_attempt_by_id(fid);
                            state.mark_editor_consumers_dirty_compact(
                                crate::reactive::compact_dep::CompactDep::field(fid),
                            );
                        }
                    }
                }
                updated.clear();
                state.queue_row_purge(&changes.removed);
            }
        }
        consumed
    }

    /// 执行一轮已由 [`Self::prepare_pending_commits`] 准备就绪的 Root-Driven memo/选择器结算、
    /// 结构/值刷新与提交排空；`refresh_internal_once` 与 `settle_focus` 共享此协议。
    pub(super) fn flush_prepared_round(
        &mut self,
        consumed: usize,
        saved_creation: &mut Option<CreationError>,
    ) -> Result<(), MountError> {
        self.state.borrow_mut().flush_subtree_structure_changes();
        let pre_ctx = QuarantineCtx::pre_structure(&self.state.borrow());
        self.settle_dirty_roots(&pre_ctx, true);
        if let Err(error) = self.take_flush_faults() {
            if let Some(first) = saved_creation.take() {
                self.defer_flush_errors([MountError::Creation(first)]);
            }
            self.clear_invalid_focus();
            return Err(error);
        }
        self.state.borrow_mut().value_stage_incomplete = false;
        let refresh = self.refresh_all_once();
        if !self.state.borrow().value_stage_incomplete {
            self.state.borrow_mut().purge_queued_rows();
            self.state
                .borrow()
                .pending
                .borrow_mut()
                .drain_consumed(consumed);
        }
        if let Err(error) = refresh {
            if let Some(first) = saved_creation.take() {
                self.defer_flush_errors([MountError::Creation(first)]);
            }
            self.clear_invalid_focus();
            return Err(error);
        }
        let round_creation = self.state.borrow_mut().creation_error.take();
        if saved_creation.is_none() {
            *saved_creation = round_creation;
        } else if let Some(extra) = round_creation {
            self.defer_flush_errors([MountError::Creation(extra)]);
        }
        // 结构已结算：隔离集合只服务未完成的结构重试，成功一帧即可释放。
        self.state.borrow_mut().clear_quarantine();
        Ok(())
    }

    /// 没有已提交界面时的延迟清理：丢弃已消费的提交日志、结算删除行的
    /// 写入历史并释放隔离集合。
    ///
    /// 没有树就不会再运行 step 0 与值阶段，也没有绑定需要读到删除帧；
    /// 挂载时绑定从模型当前值初始化，不依赖这份日志。窗口关闭后的应用
    /// 命令、任务批次、窗口关闭本身与不开启新 turn 的公开刷新入口都经
    /// 这里，等值提交与删除行历史不会留到 runtime 结束。
    pub(crate) fn settle_windowless_cleanup(&mut self) {
        let pending = Rc::clone(&self.state.borrow().pending);
        {
            let mut pending = pending.borrow_mut();
            let mark = pending.mark();
            pending.drain_consumed(mark);
        }
        {
            let mut state = self.state.borrow_mut();
            state.purge_queued_rows();
            state.clear_quarantine();
        }
    }

    /// 全局 $O(\text{dirty-roots})$ Root-Driven 结算引擎：
    /// 仅从非隔离 `dirty_selectors` 与非隔离脏结构根（及按需含脏值根）按需拉取
    /// `ensure_memo_clean`，彻底消除全局 `dirty_memos` 队列与全树扫描。
    pub(super) fn settle_dirty_roots(&mut self, ctx: &QuarantineCtx, include_value_roots: bool) {
        let has_candidates = {
            let state = self.state.borrow();
            !state.dirty_selectors.is_empty()
                || !state.dirty_structure_nodes.is_empty()
                || (include_value_roots && !state.dirty_value_nodes.is_empty())
        };
        if !has_candidates {
            return;
        }
        let state_rc = self.state.clone();
        context::install(&state_rc, || {
            let mut selector_waves = 0usize;
            struct RootScratchGuard {
                memo_roots: Vec<(u32, u32)>,
                flips: Vec<(u32, u32, bool)>,
            }
            impl Drop for RootScratchGuard {
                fn drop(&mut self) {
                    self.memo_roots.clear();
                    self.flips.clear();
                    let memo_roots = std::mem::take(&mut self.memo_roots);
                    let flips = std::mem::take(&mut self.flips);
                    with_state(|state| {
                        if memo_roots.capacity() > state.memo_roots_scratch.capacity() {
                            state.memo_roots_scratch = memo_roots;
                        }
                        if flips.capacity() > state.selector_flips_scratch.capacity() {
                            state.selector_flips_scratch = flips;
                        }
                    });
                }
            }
            let mut scratch = with_state(|state| RootScratchGuard {
                memo_roots: std::mem::take(&mut state.memo_roots_scratch),
                flips: std::mem::take(&mut state.selector_flips_scratch),
            });
            loop {
                let runnable_selectors: Vec<(u32, u32, u32, u32)> = with_state(|state| {
                    if state.dirty_selectors.is_empty() {
                        return Vec::new();
                    }
                    let mut runnable = Vec::new();
                    let mut write = 0usize;
                    let len = state.dirty_selectors.len();
                    for read in 0..len {
                        let (slot, sel_gen) = state.dirty_selectors[read];
                        let Some(sel) = state.selectors.get(slot as usize) else {
                            continue;
                        };
                        if sel.disposed || sel.generation != sel_gen {
                            continue;
                        }
                        if ctx.is_owner_quarantined(state, sel.owner) {
                            state.dirty_selectors[write] = (slot, sel_gen);
                            write += 1;
                            continue;
                        }
                        let src_memo = sel.source_memo;
                        let src_gen = sel.source_generation;
                        if src_memo != crate::signal::REJECTED_SOURCE {
                            // 保持 `in_dirty_queue = true` 跨过 `ensure_memo_clean`，防止源 memo
                            // 结算时的自推失效把同一选择器重复压回队列引发多余波次。
                            runnable.push((slot, sel_gen, src_memo, src_gen));
                        } else {
                            state.selectors[slot as usize].in_dirty_queue = false;
                        }
                    }
                    state.dirty_selectors.truncate(write);
                    runnable
                });

                for &(_, _, src_memo, src_gen) in &runnable_selectors {
                    crate::reactive::engine::ensure_memo_clean(&state_rc, src_memo, src_gen);
                }

                struct PendingReconcile {
                    slot: u32,
                    generation: u32,
                    prev_rev: Option<u64>,
                    value: Rc<dyn Any>,
                    reconcile: crate::selector::SelectorReconcile,
                }
                let pending_reconciles: Vec<PendingReconcile> = with_state(|state| {
                    let mut out = Vec::new();
                    for &(slot, sel_gen, src_memo, src_gen) in &runnable_selectors {
                        let Some(sel) = state.selectors.get_mut(slot as usize) else {
                            continue;
                        };
                        if sel.disposed || sel.generation != sel_gen {
                            continue;
                        }
                        sel.in_dirty_queue = false;
                        let Some(&hot) = state.reactive.memos_hot.get(src_memo as usize) else {
                            continue;
                        };
                        if hot.disposed()
                            || hot.generation != src_gen
                            || hot.state() != crate::reactive::graph::MemoState::Clean
                            || hot.outcome() != crate::reactive::graph::MemoOutcome::Value
                        {
                            continue;
                        }
                        let value_rev = state.reactive.memos_value[src_memo as usize].value_rev;
                        if sel.last_synced_value_rev == Some(value_rev) {
                            continue;
                        }
                        let Some(value) = state.reactive.memos_value[src_memo as usize]
                            .last_good
                            .to_rc_any()
                        else {
                            continue;
                        };
                        let Some(reconcile) = sel.reconcile.clone() else {
                            continue;
                        };
                        let prev_rev = sel.last_synced_value_rev;
                        sel.last_synced_value_rev = Some(value_rev);
                        out.push(PendingReconcile {
                            slot,
                            generation: sel_gen,
                            prev_rev,
                            value,
                            reconcile,
                        });
                    }
                    out
                });

                if !pending_reconciles.is_empty() {
                    scratch.flips.clear();
                    for item in pending_reconciles {
                        let mark = scratch.flips.len();
                        if let Err(_panic) =
                            catch_panic(|| (item.reconcile)(&*item.value, &mut scratch.flips))
                        {
                            scratch.flips.truncate(mark);
                            with_state(|state| {
                                if let Some(sel) = state.selectors.get_mut(item.slot as usize)
                                    && !sel.disposed
                                    && sel.generation == item.generation
                                {
                                    // `reconcile` 中途 panic 时回退游标，避免同值恢复后永久失步。
                                    sel.last_synced_value_rev = item.prev_rev;
                                }
                                state.record_read_fault(ReadFault::ComputedPanicked);
                            });
                        }
                    }
                    let any_flipped =
                        with_state(|state| state.apply_selector_flips(&scratch.flips));
                    if any_flipped {
                        selector_waves += 1;
                        let max_waves =
                            with_state(|state| state.live_selector_count()).saturating_add(1);
                        if selector_waves > max_waves {
                            with_state(|state| state.record_read_fault(ReadFault::GraphCycle));
                            break;
                        }
                        continue;
                    }
                }

                scratch.memo_roots.clear();
                with_state(|state| {
                    for &(tree, node) in &state.dirty_structure_nodes {
                        if !ctx.is_node_quarantined(state, node) {
                            state.collect_single_node_memo_roots(
                                tree,
                                node,
                                &mut scratch.memo_roots,
                            );
                        }
                    }
                    if include_value_roots {
                        for &(tree, node) in &state.dirty_value_nodes {
                            if !ctx.is_node_quarantined(state, node) {
                                state.collect_single_node_memo_roots(
                                    tree,
                                    node,
                                    &mut scratch.memo_roots,
                                );
                            }
                        }
                    }
                });
                for &(memo_id, memo_gen) in &scratch.memo_roots {
                    crate::reactive::engine::ensure_memo_clean(&state_rc, memo_id, memo_gen);
                }

                let has_more_selectors = with_state(|state| {
                    state.dirty_selectors.iter().any(|&(slot, sel_gen)| {
                        state.selectors.get(slot as usize).is_some_and(|sel| {
                            !sel.disposed
                                && sel.generation == sel_gen
                                && !ctx.is_owner_quarantined(state, sel.owner)
                        })
                    })
                });
                if !has_more_selectors {
                    break;
                }
            }
        });
    }

    /// settle 在 Phase::Memo 中运行；非法写入要像刷新期写入一样冒泡为
    /// Context 错误，而不是被随后每棵树的 fault 重置吞掉。
    ///
    /// 同一个 memo 可能同时记录结构写入拒绝、上下文 fault、写入错误与隐式
    /// 创建拒绝。入口只能返回一个 [`MountError`]，主错误按
    /// **StructureWriteRejected → Context → Write → Creation** 的优先级
    /// 选择；其余错误已经取走，按同一优先级以 typed [`MountError`] 暂存到
    /// 本轮 turn/批次记录，不再留在 `fault`/`write_error` 里被后续 tree
    /// 刷新重置吞掉。公开 `refresh` 不经过 turn 收尾时，暂存项由下一次 turn
    /// 报告取走。
    ///
    /// 公开 API 的受门写入发生在结构 staging 作用域内，由 factory 检查点
    /// 消费或经 turn 收尾报告；turn 级 `structure_write` 没有稳定的公开
    /// 入口场景（值阶段的用户代码只有 memo compute，处于 `Phase::Memo`）。
    /// 第一优先级由 `flush_fault_tests` 直接种入 State 固定，其余三级由
    /// `tests/creation_guard.rs` 的 memo 场景覆盖。
    pub(super) fn take_flush_faults(&mut self) -> Result<(), MountError> {
        let (structure_write, fault, write_error, creation) = {
            let mut state = self.state.borrow_mut();
            (
                state.take_structure_write(),
                state.fault.take(),
                state.write_error.take(),
                state.creation_error.take(),
            )
        };
        let mut deferred = Vec::new();
        let main = if let Some(error) = structure_write {
            if let Some(fault) = fault {
                deferred.push(State::context_error(fault));
            }
            if let Some(error) = write_error {
                deferred.push(MountError::Write(error));
            }
            if let Some(error) = creation {
                deferred.push(MountError::Creation(error));
            }
            Some(error)
        } else if let Some(fault) = fault {
            if let Some(error) = write_error {
                deferred.push(MountError::Write(error));
            }
            if let Some(error) = creation {
                deferred.push(MountError::Creation(error));
            }
            Some(State::context_error(fault))
        } else if let Some(error) = write_error {
            if let Some(error) = creation {
                deferred.push(MountError::Creation(error));
            }
            Some(MountError::Write(error))
        } else {
            creation.map(MountError::Creation)
        };
        self.defer_flush_errors(deferred);
        match main {
            Some(error) => {
                self.clear_invalid_focus();
                Err(error)
            }
            None => Ok(()),
        }
    }

    /// 把同一轮 flush 中未作为入口错误返回的 typed 错误暂存到本轮记录。
    ///
    /// 错误已经取走，不能再留给后续刷新；活动 turn 的收尾把这些记录并入
    /// `TurnReport.errors`，Delivery 批次则并入 `DeliveryReport`（见
    /// [`State::finish_delivery_turn`]）。公开 `Runtime::refresh` 没有 turn
    /// 报告可写，epoch 0 的记录由下一次 turn 收尾取走；再次
    /// [`Runtime::refresh`] 不会重复报告同一项。
    pub(super) fn defer_flush_errors(&self, errors: impl IntoIterator<Item = MountError>) {
        // 公开 `Runtime::refresh` 不安装线程上下文；这里直接借用 state，
        // 与 take_flush_faults 的取走方式一致。
        let mut state = self.state.borrow_mut();
        for error in errors {
            state.record_pending_mount_error(error);
        }
    }

    /// 取走累计的树 revision 变化，组装公开报告。
    pub(super) fn take_refresh_report(&mut self) -> RefreshReport {
        let mut state = self.state.borrow_mut();
        let keys = std::mem::take(&mut state.changed_trees);
        let faults = std::mem::take(&mut state.read_faults);
        let errors = std::mem::take(&mut state.refresh_errors);
        // 刷新报告不区分窗口；同一队列可能包含窗口 turn 产生、尚未被显式
        // 排空的诊断，因此这里取走整条队列，而不只是本次刷新新增的条目。
        let diagnostics = std::mem::take(&mut state.diagnostics)
            .into_iter()
            .map(|entry| entry.diagnostic)
            .collect();
        let mut report = RefreshReport {
            faults,
            errors,
            diagnostics,
            ..RefreshReport::default()
        };
        for key in keys {
            if !state.trees.contains_key(&key) {
                continue;
            }
            match key {
                TreeSlot::Root => report.root_changed = true,
                TreeSlot::Window(key) => report.changed_windows.push(key),
            }
        }
        report.changed = report.root_changed || !report.changed_windows.is_empty();
        report
    }

    pub(super) fn tree_keys(&self) -> Vec<TreeSlot> {
        self.state.borrow().trees.keys().copied().collect()
    }

    pub(super) fn refresh_all_once(&mut self) -> Result<(), MountError> {
        // 每轮开始新的求值轮次；同一 binding 每轮最多求值一次。
        // 这里不在已安装的上下文里，直接借 state。
        self.state.borrow_mut().bump_refresh_round();
        let keys = self.tree_keys();
        self.refresh_trees(&keys).map(|_| ())
    }

    /// 刷新一棵树；返回本次是否推进了这棵树的 revision。
    pub(super) fn refresh_tree_once(&mut self, key: TreeSlot) -> Result<bool, MountError> {
        self.refresh_trees(&[key])
    }

    /// 统一的多树/单树刷新协议：
    /// Phase 1 在全树范围运行有界结构收敛（兼容跨窗口 `SubtreeStructure` 订阅、跨子树释放
    /// 失效与新增 memo 结算）；Phase 2 在全树结构稳定后顺序执行值阶段与 revision 提交。
    fn refresh_trees(&mut self, keys: &[TreeSlot]) -> Result<bool, MountError> {
        #[derive(Default)]
        struct TreePass {
            captured_settle_before: bool,
            structure_error: Option<MountError>,
            panicked: Option<PanicInfo>,
            dropped_focus: Option<NodeId>,
            fault: Option<ContextFault>,
            write_error: Option<WriteError>,
            creation: Option<CreationError>,
            deferred: Vec<MountError>,
        }
        impl TreePass {
            fn merge_side(
                &mut self,
                fault: Option<ContextFault>,
                write: Option<WriteError>,
                creation: Option<CreationError>,
            ) {
                if let Some(f) = fault {
                    if self.fault.is_none() {
                        self.fault = Some(f);
                    } else {
                        self.deferred.push(State::context_error(f));
                    }
                }
                if let Some(w) = write {
                    if self.write_error.is_none() {
                        self.write_error = Some(w);
                    } else {
                        self.deferred.push(MountError::Write(w));
                    }
                }
                if let Some(c) = creation {
                    if self.creation.is_none() {
                        self.creation = Some(c);
                    } else {
                        self.deferred.push(MountError::Creation(c));
                    }
                }
            }
        }

        if keys.is_empty() {
            return Ok(false);
        }
        let state = self.state.clone();
        context::install(&state, || {
            let (previous_phase, previous_tree, initial_structure_work) = with_state(|state| {
                let any_dirty = !state.dirty_structure_nodes.is_empty()
                    && keys.iter().any(|&key| {
                        state.tree(key).is_some_and(|tree| {
                            state.any_node_dirty(
                                &tree.nodes,
                                crate::node::DirtyFlags::SUBTREE_STRUCTURE,
                            )
                        })
                    });
                (
                    state.phase,
                    state.building_tree,
                    any_dirty
                        || state.subtree_structure.has_pending()
                        || !state.dirty_selectors.is_empty(),
                )
            });

            let mut slots: Vec<(TreeSlot, TreePass)> = keys
                .iter()
                .copied()
                .map(|k| (k, TreePass::default()))
                .collect();
            let mut convergence_errors: Vec<MountError> = Vec::new();

            // Phase 1：全树有界结构收敛。
            if initial_structure_work {
                loop {
                    let before_struct_epoch =
                        with_state(|state| state.subtree_structure.structure_invalidation_epoch);
                    for (key, slot) in &mut slots {
                        if slot.panicked.is_some() {
                            continue;
                        }
                        let key = *key;
                        let taken = with_state(|state| {
                            let has_dirty = !state.dirty_structure_nodes.is_empty()
                                && state.tree(key).is_some_and(|tree| {
                                    state.any_node_dirty(
                                        &tree.nodes,
                                        crate::node::DirtyFlags::SUBTREE_STRUCTURE,
                                    )
                                });
                            if !has_dirty {
                                return None;
                            }
                            state.fault = None;
                            state.write_error = None;
                            state.creation_error = None;
                            state.window_focus_dropped = None;
                            state.phase = Phase::Binding;
                            let focused = state.tree(key).and_then(|t| t.focused);
                            let focused_id = state.tree(key).and_then(|t| t.focused_id);
                            state.refresh_focus = focused;
                            state.refresh_focus_id = focused.zip(focused_id).map(|(_, id)| id);
                            if !slot.captured_settle_before {
                                let settle_before = focused.is_some().then(|| {
                                    state
                                        .element_order(key)
                                        .into_iter()
                                        .filter_map(|i| state.elements.get(i).map(|e| (i, e.id)))
                                        .collect()
                                });
                                if let Some(entry) = state.tree_mut(key) {
                                    entry.settle_before = settle_before;
                                }
                                slot.captured_settle_before = true;
                            }
                            state.building_tree = Some(key);
                            state.take_tree(key)
                        });
                        let Some(tree) = taken else {
                            continue;
                        };
                        let mut guard =
                            TreeRefreshGuard::new(key, tree, previous_phase, previous_tree);
                        let step1 = catch_panic(std::panic::AssertUnwindSafe(|| {
                            self.refresh_structure_nodes(guard.nodes())
                        }));
                        guard.restore();
                        let (dropped, f, w, c) = with_state(|state| {
                            if !state.dirty_structure_nodes.is_empty()
                                || !state.dirty_value_nodes.is_empty()
                            {
                                state.repropagate_dirty_flags();
                            }
                            state.refresh_focus = None;
                            state.refresh_focus_id = None;
                            (
                                state.window_focus_dropped.take(),
                                state.fault.take(),
                                state.write_error.take(),
                                state.creation_error.take(),
                            )
                        });
                        slot.dropped_focus = slot.dropped_focus.or(dropped);
                        slot.merge_side(f, w, c);
                        match step1 {
                            Ok(Ok(())) => {}
                            Ok(Err(error)) if slot.structure_error.is_none() => {
                                slot.structure_error = Some(error);
                            }
                            Ok(Err(error)) => slot.deferred.push(error),
                            Err(panic) => {
                                with_state(|state| state.value_stage_incomplete = true);
                                slot.panicked = Some(panic);
                            }
                        }
                    }

                    // 守卫全部归还后派发子树结构失效并在值阶段前结算非隔离选择器与结构根；
                    // 已完成结构刷新的 `<For>` 幸存行立刻解除 quarantine。
                    let woke = with_state(|state| state.flush_subtree_structure_changes());
                    let reconciled: Vec<TreeSlot> = slots
                        .iter()
                        .filter_map(|(k, s)| s.panicked.is_none().then_some(*k))
                        .collect();
                    if reconciled.is_empty() {
                        break;
                    }
                    let has_post_work = woke
                        || with_state(|state| {
                            !state.dirty_selectors.is_empty()
                                || !state.dirty_structure_nodes.is_empty()
                        });
                    if has_post_work {
                        let post_ctx =
                            with_state(|state| QuarantineCtx::post_structure(state, &reconciled));
                        self.settle_dirty_roots(&post_ctx, false);
                        let (sw, f, w, c) = with_state(|state| {
                            (
                                state.take_structure_write(),
                                state.fault.take(),
                                state.write_error.take(),
                                state.creation_error.take(),
                            )
                        });
                        convergence_errors.extend(
                            sw.into_iter()
                                .chain(f.map(State::context_error))
                                .chain(w.map(MountError::Write))
                                .chain(c.map(MountError::Creation)),
                        );
                    }
                    let triggered_more = with_state(|state| {
                        state.subtree_structure.structure_invalidation_epoch != before_struct_epoch
                            && !state.dirty_structure_nodes.is_empty()
                            && slots.iter().any(|(key, s)| {
                                s.panicked.is_none()
                                    && state.tree(*key).is_some_and(|tree| {
                                        state.any_node_dirty(
                                            &tree.nodes,
                                            crate::node::DirtyFlags::SUBTREE_STRUCTURE,
                                        )
                                    })
                            })
                    });
                    if !triggered_more {
                        break;
                    }
                    if !with_state(State::charge_structure_round) {
                        convergence_errors.push(MountError::BudgetExceeded);
                        break;
                    }
                }
            }

            // Phase 2（Zero-Take）：不从 `State::trees` 借出任何树或节点载荷，
            // 直接按 `MountedNode: Copy` 句柄刷新脏值绑定，保持已提交树全程完整可读。
            let _val_guard = element_ref::ValueRefreshGuard::enter(&state);
            let mut errors: Vec<MountError> = Vec::new();
            let mut any_changed = false;
            for (key, mut slot) in slots {
                if !slot.captured_settle_before {
                    with_state(|state| {
                        if let Some(entry) = state.tree_mut(key) {
                            entry.settle_before = None;
                        }
                    });
                }
                let result: Result<(), MountError> = if let Some(panic) = slot.panicked.take() {
                    Err(MountError::Panic(panic))
                } else {
                    let mut walk = super::mount::ValueWalkBuf::take();
                    let has_dirty_roots = with_state(|state| {
                        if state.dirty_value_nodes.is_empty() {
                            return false;
                        }
                        let Some(tree) = state.tree(key) else {
                            return false;
                        };
                        for &node in &tree.nodes {
                            if let Some(node_ref) = state.mounted_node_ref(&node)
                                && state
                                    .nodes
                                    .has_dirty(node_ref, crate::node::DirtyFlags::SUBTREE_VALUE)
                            {
                                walk.buf.push(node);
                            }
                        }
                        if walk.buf.is_empty() {
                            return false;
                        }
                        for &node in &walk.buf {
                            if !matches!(node, MountedNode::Show(_))
                                && let Some(node_ref) = state.mounted_node_ref(&node)
                            {
                                state
                                    .nodes
                                    .clear_dirty(node_ref, crate::node::DirtyFlags::SUBTREE_VALUE);
                            }
                        }
                        state.fault = None;
                        state.write_error = None;
                        state.creation_error = None;
                        state.phase = Phase::Binding;
                        state.building_tree = Some(key);
                        true
                    });
                    let values_result = if has_dirty_roots {
                        struct PhaseRestoreGuard {
                            phase: Phase,
                            tree: Option<TreeSlot>,
                        }
                        impl Drop for PhaseRestoreGuard {
                            fn drop(&mut self) {
                                with_state(|state| {
                                    state.phase = self.phase;
                                    state.building_tree = self.tree;
                                });
                            }
                        }
                        let _restore = PhaseRestoreGuard {
                            phase: previous_phase,
                            tree: previous_tree,
                        };
                        let step3 = catch_panic(std::panic::AssertUnwindSafe(|| {
                            self.refresh_value_range(&mut walk.buf, 0)
                        }));
                        drop(_restore);
                        drop(walk);
                        let (f, w, c) = with_state(|state| {
                            if !state.dirty_structure_nodes.is_empty()
                                || !state.dirty_value_nodes.is_empty()
                            {
                                state.repropagate_dirty_flags();
                            }
                            (
                                state.fault.take(),
                                state.write_error.take(),
                                state.creation_error.take(),
                            )
                        });
                        slot.merge_side(f, w, c);
                        match step3 {
                            Ok(Ok(())) => Ok(()),
                            Ok(Err(error)) => {
                                with_state(|state| state.value_stage_incomplete = true);
                                Err(error)
                            }
                            Err(panic) => {
                                with_state(|state| state.value_stage_incomplete = true);
                                Err(MountError::Panic(panic))
                            }
                        }
                    } else {
                        Ok(())
                    };
                    match (slot.structure_error.take(), values_result) {
                        (Some(first), Err(second)) => {
                            slot.deferred.push(second);
                            Err(first)
                        }
                        (Some(first), Ok(())) => Err(first),
                        (None, res) => res,
                    }
                };
                any_changed |= with_state(|state| {
                    state.refresh_focus = None;
                    state.refresh_focus_id = None;
                    if let Some(dropped) = slot.dropped_focus
                        && let Some((fs, id)) = state
                            .tree(key)
                            .and_then(|t| Some((t.focused?, t.focused_id?)))
                        && id == dropped
                        && !state.element_is_current(fs, id)
                    {
                        state.set_focused_in(key, None);
                    }
                    state.phase = previous_phase;
                    state.commit_tree_revision(key)
                });
                let mut tree_errors = result
                    .err()
                    .into_iter()
                    .chain(slot.fault.map(State::context_error))
                    .chain(slot.write_error.map(MountError::Write))
                    .chain(slot.creation.map(MountError::Creation))
                    .chain(slot.deferred);
                if let Some(primary) = tree_errors.next() {
                    self.defer_flush_errors(tree_errors);
                    errors.push(primary);
                }
            }
            drop(_val_guard);
            errors.extend(convergence_errors);
            let mut errors = errors.into_iter();
            let Some(first) = errors.next() else {
                return Ok(any_changed);
            };
            let rest: Vec<MountError> = errors.collect();
            if !rest.is_empty() {
                with_state(|state| {
                    if state.turn.active {
                        state.turn.extra_flush_errors.extend(rest);
                    } else {
                        state.refresh_errors.extend(rest);
                    }
                });
            }
            Err(first)
        })
    }

    /// 只求值一棵树的值绑定，不重跑结构触发。
    ///
    /// 失败批量 turn 的修复刷新重挂了旧行；新行的绑定槽没有已提交值，
    /// 必须补一次值阶段，否则动态文本/属性会呈现为空，直到下一次完整
    /// 刷新。结构已经稳定，这里只走值阶段，并沿用与完整刷新相同的
    /// panic 边界与树保护。
    ///
    /// panic 分支是防御性的：值绑定求值把来源 panic 收敛为 `ReadFault`
    /// 并保留最后已提交值，公开 API 无法让修复刷新本身 panic；`expect`
    /// 只覆盖运行时内部不变量（例如已挂载节点缺少绑定表）。因此没有
    /// 可构造的测试，保留分支是为了不变量被破坏时仍消费并发记录的
    /// 创建/上下文/写入错误。
    pub(super) fn refresh_values_once(&mut self, key: TreeSlot) -> Result<(), MountError> {
        let state = self.state.clone();
        context::install(&state, || {
            let _val_guard = element_ref::ValueRefreshGuard::enter(&state);
            let (roots, previous_phase, previous_tree) = with_state(|state| {
                let previous_phase = state.phase;
                let previous_tree = state.building_tree;
                let Some(tree) = state.tree(key) else {
                    return (None, previous_phase, previous_tree);
                };
                let roots = tree.nodes.clone();
                state.phase = Phase::Binding;
                state.building_tree = Some(key);
                state.refresh_focus = None;
                state.refresh_focus_id = None;
                (Some(roots), previous_phase, previous_tree)
            });
            let Some(roots) = roots else {
                return Ok(());
            };
            struct PhaseRestoreGuard {
                phase: Phase,
                tree: Option<TreeSlot>,
            }
            impl Drop for PhaseRestoreGuard {
                fn drop(&mut self) {
                    with_state(|state| {
                        state.phase = self.phase;
                        state.building_tree = self.tree;
                    });
                }
            }
            let _restore = PhaseRestoreGuard {
                phase: previous_phase,
                tree: previous_tree,
            };
            let result = catch_panic(std::panic::AssertUnwindSafe(|| {
                self.refresh_value_nodes(&roots)
            }));
            drop(_restore);
            with_state(|state| {
                if !state.dirty_structure_nodes.is_empty() || !state.dirty_value_nodes.is_empty() {
                    state.repropagate_dirty_flags();
                }
            });
            let (creation, fault, write_error) = with_state(|state| {
                state.phase = previous_phase;
                state.refresh_focus = None;
                state.refresh_focus_id = None;
                (
                    state.creation_error.take(),
                    state.fault.take(),
                    state.write_error.take(),
                )
            });
            if let Err(panic) = result {
                // panic 是这次值刷新的主错误，但树已经放回；并发记录的上下文/
                // 写入错误以本轮 epoch 暂存，随失败批次收尾的
                // `end_turn_scope` 一并丢弃——批次没有 `TurnReport` 通道，
                // 首错已经经 `WindowError::Mount` 返回。创建拒绝是应用契约
                // 违反，按 detached 记录（epoch 0）留给下一次普通 turn。
                // 调用方（失败批次的修复刷新）会忽略返回值。
                self.defer_flush_errors(
                    fault
                        .map(State::context_error)
                        .into_iter()
                        .chain(write_error.map(MountError::Write)),
                );
                self.detach_repair_creation(creation);
                return Err(MountError::Panic(panic));
            }
            if let Some(fault) = fault {
                self.defer_flush_errors(write_error.map(MountError::Write));
                self.detach_repair_creation(creation);
                return Err(State::context_error(fault));
            }
            if let Some(error) = write_error {
                self.detach_repair_creation(creation);
                return Err(MountError::Write(error));
            }
            if let Some(error) = creation {
                return Err(MountError::Creation(error));
            }
            Ok(())
        })
    }

    /// 直接原语入口：turn 内重入返回 [`DispatchError::Reentrant`]，Idle 入口
    /// 清零本 turn 的预算计数。条目错误在 turn 内由 `finish_turn*` 汇总。
    ///
    /// 返回的 [`TurnScopeGuard`] 必须活到入口函数结束：没有 `finish_turn*`
    /// 的提前返回由它结束 turn 归属，下一次公开刷新不会再看到残留的
    /// `turn.active`。
    pub(super) fn begin_direct_turn(&self) -> Result<TurnScopeGuard, DispatchError> {
        {
            let mut state = self.state.borrow_mut();
            if matches!(
                state.phase,
                Phase::Event | Phase::Delivery | Phase::Binding | Phase::Memo
            ) {
                return Err(DispatchError::Reentrant);
            }
            state.begin_turn();
        }
        Ok(TurnScopeGuard::adopt(Rc::clone(&self.state)))
    }

    /// 为一次处理器调用计数；超过 `TurnBudget::DEFAULT.handlers` 时返回 true，
    /// 调用方停止本事件的后续处理器与默认动作。
    pub(super) fn charge_handler(&self) -> bool {
        charge_handler_slot()
    }

    /// 暂存没有报告可写的处理器结果；返回是否发生 panic。
    pub(super) fn record_pending_handler(
        &self,
        outcome: Result<HandlerOutcome, PanicInfo>,
    ) -> bool {
        with_state(|state| {
            let epoch = state.current_turn_epoch();
            match outcome {
                Ok(HandlerOutcome::Ok) => false,
                Ok(HandlerOutcome::Err(error)) => {
                    state.turn.pending_errors.push(PendingError {
                        epoch,
                        result: PendingResult::HandlerFailed(error),
                    });
                    false
                }
                Err(panic) => {
                    state.turn.pending_errors.push(PendingError {
                        epoch,
                        result: PendingResult::HandlerPanicked(panic),
                    });
                    true
                }
            }
        })
    }

    /// 本 turn 的处理器或请求预算是否已耗尽。
    pub(super) fn turn_budget_exceeded(&self) -> bool {
        with_state(|state| state.turn.budget_exceeded)
    }

    /// 把本 turn 暂存的处理器错误、读失败、cleanup panic、其余树的 flush
    /// 错误与预算超限并入报告，并结束这个 turn 的错误归属。
    pub(super) fn drain_turn_state(&self, report: &mut TurnReport) {
        self.drain_turn_state_inner(report, None);
    }

    /// 只收走属于 `epoch` 的 pending 处理器错误。
    ///
    /// 关闭 panic turn 在公开入口之外运行：没有归属的记录（例如公开
    /// `refresh` 为下一次普通 turn 暂存的 handler 错误）不能被关闭错误
    /// 认领。其余 turn 级记录（field fault、cleanup panic、多树失败、
    /// 预算）仍按本 turn 取走。
    pub(super) fn drain_turn_state_for_epoch(&self, report: &mut TurnReport, epoch: u64) {
        self.drain_turn_state_inner(report, Some(epoch));
    }

    pub(super) fn drain_turn_state_inner(&self, report: &mut TurnReport, only_epoch: Option<u64>) {
        let (mut errors, exceeded, field, cleanup, extra, structure_write) = with_state(|state| {
            let pending = std::mem::take(&mut state.turn.pending_errors);
            let errors: Vec<TurnError> = match only_epoch {
                Some(epoch) => {
                    let (mine, others): (Vec<_>, Vec<_>) = pending
                        .into_iter()
                        .partition(|pending| pending.epoch == epoch);
                    state.turn.pending_errors = others;
                    mine.into_iter()
                        .map(PendingError::into_turn_error)
                        .collect()
                }
                None => pending
                    .into_iter()
                    .map(PendingError::into_turn_error)
                    .collect(),
            };
            let exceeded = std::mem::take(&mut state.turn.budget_exceeded);
            let field = std::mem::take(&mut state.turn.field_faults);
            let cleanup = std::mem::take(&mut state.turn.cleanup_panics);
            let extra = std::mem::take(&mut state.turn.extra_flush_errors);
            // 没有被任何 staging 检查消费的写入标记仍属于本 turn；
            // 在结束归属前报告，不能留给下一次无关 turn。
            let structure_write = state.take_structure_write();
            state.turn.active = false;
            (errors, exceeded, field, cleanup, extra, structure_write)
        });
        errors.extend(structure_write.into_iter().map(turn_error_from_mount));
        errors.extend(field.into_iter().map(TurnError::FieldFault));
        errors.extend(cleanup.into_iter().map(TurnError::CleanupPanicked));
        errors.extend(extra.into_iter().map(turn_error_from_mount));
        report.errors.extend(errors);
        if exceeded
            && !report
                .errors
                .iter()
                .any(|e| matches!(e, TurnError::BudgetExceeded(_)))
        {
            report.push_error(TurnError::BudgetExceeded(TurnBudget::DEFAULT));
        }
    }

    /// 取走结构 turn 的 flush 级 fault 集合，并把缺的项并入该 turn 报告。
    ///
    /// [`State::record_read_fault`] 同时写入 `read_faults` 与
    /// `turn.field_faults`；正常路径上 [`Runtime::drain_turn_state`] 已经
    /// 覆盖全部 fault。这里按错误值去重后补入，让两条通道即使在未来分叉
    /// 也不会漏掉本 turn 的 fault；集合本身必须取走，否则连续两个结构
    /// turn 读到同一个 fault 时第二个会因去重而静默丢失。
    pub(super) fn drain_structure_turn_faults(&self, report: &mut TurnReport) {
        let faults = std::mem::take(&mut self.state.borrow_mut().read_faults);
        for fault in faults {
            let error = TurnError::FieldFault(fault);
            if !report.errors.contains(&error) {
                report.errors.push(error);
            }
        }
    }

    /// 按 FIFO 执行处理器内排队的 Intent；嵌套 turn 不再递归 drain，
    /// 保证先排队的先运行。目标在排队后失效是正常竞态，不产生错误。
    ///
    /// 队列可能包含更早被放弃的批次留下的 Intent；它们在这里与本次 turn
    /// 排队的项一起按 FIFO 执行，只有真正执行才出队。
    pub(super) fn drain_queued_intents(&mut self, report: &mut TurnReport) {
        self.drain_queued_intents_with(|nested| report.absorb(nested));
    }

    /// Delivery 批次末 drain：每个嵌套 turn 的报告转换成批次通道的错误。
    ///
    /// 批次外暂存的 pending 记录（例如公开刷新留给下一次普通 turn 的
    /// handler 错误）先移出：嵌套 turn 的 `drain_turn_state` 会收走全部
    /// pending 记录，不能让它把非批次错误带进 `DeliveryReport`。drain 结束
    /// 后原样放回，保持“批次只认领本批次 epoch”的契约。
    pub(crate) fn drain_delivery_intents(&mut self, report: &mut crate::task::DeliveryReport) {
        let foreign = with_state(|state| std::mem::take(&mut state.turn.pending_errors));
        self.drain_queued_intents_with(|nested| report.absorb_turn(nested));
        with_state(|state| {
            state.turn.pending_errors.splice(0..0, foreign);
        });
    }

    pub(super) fn drain_queued_intents_with(&mut self, mut absorb: impl FnMut(TurnReport)) {
        let already = with_state(|state| {
            let was = state.turn.draining_intents;
            state.turn.draining_intents = true;
            was
        });
        if already {
            return;
        }
        // 外层 settlement 的刷新已经失败时，嵌套 turn 不再重跑刷新：dirty
        // 的失败结构留给下一次独立 turn 重试一次。`begin_turn` 为独立 turn
        // 清零该标记，这里在每次 begin 之后恢复；某个嵌套 turn 自己失败后
        // 同一 drain 里的后续兄弟也不重试，保证一次 settlement 至多一次
        // 失败刷新。
        let mut flush_failed = with_state(|state| state.turn.flush_failed);
        while let Some(queued) = with_state(|state| state.turn.queued_intents.pop_front()) {
            // 每个排队 Intent 是外层 turn 之后独立结算的 turn：它自己的
            // 绑定 fault、cleanup panic 与多树 flush 错误必须归入它自己的
            // 报告，再由外层报告合并。`draining_intents` 保持为真，后续
            // 再排队的 Intent 仍按 FIFO 留给本轮。
            with_state(|state| {
                state.begin_turn();
                state.turn.draining_intents = true;
                state.turn.flush_failed = flush_failed;
            });
            let mut nested = match self.dispatch_intent_now(queued.intent) {
                Ok(nested) => nested,
                Err(
                    DispatchError::UnknownNode(_)
                    | DispatchError::StaleNode(_)
                    | DispatchError::Hidden(_)
                    | DispatchError::Suspended(_)
                    | DispatchError::TargetClosed,
                ) => TurnReport::default(),
                Err(error) => {
                    let mut nested = TurnReport::default();
                    nested.push_error(TurnError::HandlerFailed(HandlerError::new(format!(
                        "queued intent rejected: {error}"
                    ))));
                    nested
                }
            };
            // 提前返回的路径（目标在排队后失效等）没有经过 finish_turn；
            // 立即结算本次 Intent 的 turn 状态，避免归属到下一条 Intent。
            self.drain_turn_state(&mut nested);
            flush_failed |= with_state(|state| state.turn.flush_failed);
            absorb(nested);
        }
        // 处理器排队的引用能力命令在外层 turn 之后按 FIFO 独立结算。嵌套
        // turn 自己的 drain 不再递归处理队列：命令仍属于本次结算，由这里
        // 继续消费；这也阻止焦点处理器之间的无限互相排队。
        self.drain_capability_commands(&mut absorb);
        with_state(|state| state.turn.draining_intents = false);
    }

    /// 结算处理器排队的引用能力命令。
    ///
    /// 每条命令是一个独立的直接 turn：焦点移动自己的 flush、重入检查与
    /// changed/reveal 都由既有焦点原语负责。命令总数在本次最外层 turn 内有
    /// 上限；超限后丢弃剩余命令并在报告里记录预算超限，而不是无限结算。
    fn drain_capability_commands(&mut self, absorb: &mut impl FnMut(TurnReport)) {
        let Some(_drain) = CapabilityDrainGuard::enter() else {
            return;
        };
        // 命令本身是独立直接 turn；事件入口已回到 Idle，交付批次仍处于
        // Delivery，先回到 Idle 才能运行焦点原语。
        with_state(|state| state.phase = Phase::Idle);
        while let Some(command) = with_state(State::take_capability) {
            if !with_state(State::charge_settlement_capability) {
                with_state(|state| {
                    state.clear_pending_capabilities();
                    state.turn.budget_exceeded = true;
                });
                let mut report = TurnReport::default();
                report.push_error(TurnError::BudgetExceeded(TurnBudget::DEFAULT));
                absorb(report);
                break;
            }
            let result = match command {
                CapabilityCommand::Focus(node) => self.focus_node(node),
                CapabilityCommand::Blur(node) => self.blur_node(node),
                // 捕获是纯路由状态：在当前 turn 的指针序列内直接改状态，
                // 不另开 turn，也不产生呈现变化。
                CapabilityCommand::CapturePointer(node) => {
                    with_state(|state| state.settle_capture_pointer(node));
                    Ok(TurnReport::default())
                }
                CapabilityCommand::ReleasePointer(node) => {
                    let released = with_state(|state| state.settle_release_pointer(node));
                    match released {
                        Some(capture) => self.dispatch_lost_pointer_capture_turn(capture),
                        None => Ok(TurnReport::default()),
                    }
                }
                CapabilityCommand::SetActiveDescendant { owner, target } => {
                    self.set_active_descendant_node(owner, target)
                }
            };
            match result {
                Ok(report) => absorb(report),
                // 目标在排队后失效（卸载、隐藏、挂起、inert 或因同 turn 回调变为不可聚焦）：静默丢弃。
                Err(
                    DispatchError::UnknownNode(_)
                    | DispatchError::StaleNode(_)
                    | DispatchError::Hidden(_)
                    | DispatchError::Suspended(_)
                    | DispatchError::Inert(_)
                    | DispatchError::WrongKind {
                        operation: NodeOperation::Focus,
                        ..
                    }
                    | DispatchError::TargetClosed,
                ) => {}
                Err(error) => {
                    let mut report = TurnReport::default();
                    report.push_error(TurnError::HandlerFailed(HandlerError::new(format!(
                        "queued element ref command rejected: {error}"
                    ))));
                    absorb(report);
                }
            }
        }
    }

    /// 回到 Idle 并收尾，报告本次收尾的错误与提交结果。
    pub(super) fn leave_event_phase_changed(&mut self) -> FinishOutcome {
        with_state(|state| state.phase = Phase::Idle);
        self.finish_command_changed()
    }

    pub(super) fn finish_command(&mut self) -> Result<(), MountError> {
        self.finish_command_without_ui()?;
        self.refresh_internal()
    }

    /// 普通收尾并报告本次收尾是否提交了新的树 revision；不直接改 `changed`。
    ///
    /// 刷新在提交 revision 之后报错时仍然算提交：已经提交的帧进入呈现，
    /// 错误只是附在同一个 turn 报告里。刷新之前的失败没有新帧。
    ///
    /// 供需要把自己的可见性判断与提交合并的入口使用：change 的本地默认
    /// 可能被受控绑定重新对齐，这类提交不改变已提交的呈现。
    pub(super) fn finish_turn_committed(&mut self, report: &mut TurnReport) -> bool {
        let committed = self.finish_command_changed().into_committed(report);
        self.drain_turn_state(report);
        self.drain_queued_intents(report);
        committed
    }

    pub(super) fn finish_turn_plain(&mut self, report: &mut TurnReport) {
        if let Err(error) = self.finish_command() {
            report.push_error(turn_error_from_mount(error));
        }
        self.drain_turn_state(report);
        self.drain_queued_intents(report);
    }

    /// 把失败刷新写回 `State` 的次要 typed 失败并入本 turn 报告。
    ///
    /// 普通收尾在刷新之前运行 `finish_command_without_ui`，会取走这些通道；
    /// 刷新已经失败的路径跳过了那一步，若不在这里取走，`fault` 与
    /// `write_error` 会留给下一次无关 turn。关闭 panic 的收尾同样复用本
    /// 路径：入口错误的优先级只允许一条旁路随 `finish.error` 交付，其余
    /// 必须折叠进同一个关闭报告。与收尾相同的优先级：Context 先于 Write；
    /// 创建拒绝由 `finish_command_without_ui` 转成 pending 记录，随后由
    /// `drain_turn_state` 并入报告。
    pub(super) fn report_residual_flush_errors(&mut self, report: &mut TurnReport) {
        while let Err(error) = self.finish_command_without_ui() {
            report.push_error(turn_error_from_mount(error));
        }
    }

    /// 收尾并报告本次 flush 的错误与是否推进了任一树的 revision。
    ///
    /// `changed` 必须来自实际提交，而不是命令类型：空 click、无移动的 Tab
    /// 与无写入的 submit 都不能让宿主做第二次场景构建。刷新可能在提交
    /// revision 之后才返回错误（失败的工厂不撤销该帧），所以提交结果不能
    /// 从 `Result` 推导；刷新之前的失败没有提交，`committed` 为假。
    pub(super) fn finish_command_changed(&mut self) -> FinishOutcome {
        if let Err(error) = self.finish_command_without_ui() {
            return FinishOutcome {
                error: Some(error),
                committed: false,
            };
        }
        let before = with_state(|state| state.next_tree_revision);
        let result = self.refresh_internal();
        let committed = with_state(|state| state.next_tree_revision) != before;
        FinishOutcome {
            error: result.err(),
            committed,
        }
    }

    /// 没有挂载界面时的命令收尾：报告 handler 的 fault、写错误与创建拒绝。
    ///
    /// 创建拒绝不是 flush 失败：它进入 `TurnReport.errors`，本 turn 已提交的
    /// 写入仍会呈现。
    pub(super) fn finish_command_without_ui(&mut self) -> Result<(), MountError> {
        if let Some(error) = with_state(|state| state.creation_error.take()) {
            with_state(|state| state.record_pending_mount_error(MountError::Creation(error)));
        }
        // 窗口全部关闭后没有绑定需要读取删除帧：延迟清理在 turn 收尾
        // 立即结算，而不是留给永远不会运行的刷新值阶段。没有树也永远走
        // 不到 step 0；已消费的提交（尤其是没有净变化的等值写入）必须
        // 在这里丢弃，否则会留到 runtime 结束。
        if self.tree_keys().is_empty() {
            self.settle_windowless_cleanup();
        }
        let fault = with_state(|state| state.fault.take());
        if let Some(fault) = fault {
            return Err(State::context_error(fault));
        }
        let write_error = with_state(|state| state.write_error.take());
        if let Some(error) = write_error {
            return Err(MountError::Write(error));
        }
        Ok(())
    }
}
