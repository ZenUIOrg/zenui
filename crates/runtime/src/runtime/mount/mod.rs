//! runtime `mount` 子模块。
//!
//! 挂载与结构刷新按职责拆为三个文件：本文件承载 `State` 的 staging/回滚
//! 辅助与初始挂载/卸载（`setup`、`mount`、`mount_plan`、`mount_node`、
//! `release_nodes`），`bindings` 承载属性/样式绑定计划与 RAII 守卫，
//! `refresh` 承载增量结构与值刷新。

mod bindings;
mod refresh;

pub(super) use refresh::ValueWalkBuf;

use super::input::*;
use super::observe::*;
use super::state::*;
use super::turn::*;
use super::*;
use zenui_style::vocabulary::Intrinsic;

/// 拟议结构的回滚标记：补丁日志位置、子树结构队列位置 + 当前树的 dirty 标记。
///
/// 被拒绝的 Show 分支或 For 行不可见，因此它们产生的补丁、子树结构通知和“树已变化”
/// 标记都必须回到拟议之前的状态，revision 不能因未提交的结构推进。
#[derive(Clone, Copy)]
pub(super) struct SpeculationMark {
    patches: BindingPatchMark,
    subtree: element_ref::SubtreeStructureMark,
    tree: Option<TreeSlot>,
    was_dirty: bool,
}

impl State {
    /// 标记当前正在挂载/刷新的树；没有树上下文时无操作。
    pub(super) fn mark_building_tree_changed(&mut self) {
        if let Some(key) = self.building_tree {
            self.mark_tree_changed(key);
        }
    }

    /// 开启一个新的刷新轮次；同一 binding 每轮最多求值一次（跳过哨兵 `u64::MAX`）。
    pub(super) fn bump_refresh_round(&mut self) {
        let next = self.refresh_round.wrapping_add(1);
        self.refresh_round = if next == u64::MAX { 0 } else { next };
    }

    /// 记录拟议结构的起点；被拒绝时用 [`State::rollback_speculation`] 还原。
    pub(super) fn mark_speculation(&self) -> SpeculationMark {
        let tree = self.building_tree;
        SpeculationMark {
            patches: self.binding_patches.mark(),
            subtree: self.subtree_structure.mark(),
            tree,
            was_dirty: tree.is_some_and(|key| self.dirty_trees.contains(&key)),
        }
    }

    /// 丢弃拟议结构记录的补丁与子树结构通知；没有其他变化时同时撤销它的 dirty 标记。
    pub(super) fn rollback_speculation(&mut self, mark: SpeculationMark) {
        self.binding_patches.rollback(mark.patches);
        self.subtree_structure.truncate(mark.subtree);
        if let Some(tree) = mark.tree
            && !mark.was_dirty
        {
            self.dirty_trees.remove(&tree);
        }
    }

    /// 标记一次被写入门拒绝的写入；返回是否归类为结构写入。
    ///
    /// 结构 staging 作用域内（Show/For 的 factory、`mount_plan` 与分支预
    /// 刷新）以及刷新期 `Phase::Binding` 中的写入属于结构写入。staging
    /// 期间只读作用域里的写入同样让拟议结构失败：`Signal::with` 只限制
    /// 写入时机，不能把拒绝降级成事后 `Reactive(Context)`/`Write(Context)`
    /// 错误并放过已经构造好的结构。staging 之外，只读作用域仍只是普通的
    /// context fault；cleanup 的拒绝在任何情况下都不是结构写入。
    ///
    /// 结构写入只记录这里，不再同时写 `fault`/`write_error`：调用方会把
    /// 它转成 [`TurnError::StructureWriteRejected`]，同一写入无需再以
    /// Context 错误重复报告。
    ///
    /// 标记写进当前最内层的拟议结构作用域；没有作用域时写进 turn 级的
    /// `structure_write`。作用域归属让嵌套拒绝只消费自己求值期间的标记。
    pub(crate) fn note_rejected_write(&mut self, operation: &'static str) -> bool {
        if self.disposing > 0 {
            return false;
        }
        if self.structure_staging > 0 {
            self.record_structure_write(operation);
            return true;
        }
        if self.read_only > 0 {
            return false;
        }
        if self.phase == Phase::Binding {
            self.record_structure_write(operation);
            return true;
        }
        false
    }

    pub(super) fn record_structure_write(&mut self, operation: &'static str) {
        match self.structure_write_scopes.last_mut() {
            Some(frame) => {
                frame.get_or_insert(operation);
            }
            None => {
                self.structure_write.get_or_insert(operation);
            }
        }
    }

    /// 取走 turn 级的结构写入标记（不在任何拟议结构作用域内）。
    ///
    /// 标记由写入门单独维护；其它操作留下的 `fault`/`write_error` 保持
    /// 原样，避免把同一 staging 作用域里的另一个 typed 错误一并吞掉。
    pub(super) fn take_structure_write(&mut self) -> Option<MountError> {
        let operation = self.structure_write.take()?;
        Some(MountError::StructureWriteRejected { operation })
    }

    /// 暂存一个已经取走 `fault`/`write_error`/`creation_error` 的 typed 失败。
    ///
    /// 记录带上当前 turn 的 epoch：活动 turn 收尾（普通 turn 的
    /// [`Runtime::drain_turn_state`] 或 Delivery 批次的
    /// [`State::finish_delivery_turn`]）消费属于自己的记录；不在 turn 内
    /// （公开刷新）的记录 epoch 为 0，留给下一次普通 turn。错误已经
    /// 从全局旁路取走，不能因为某条通道不收就留在 `fault`/`write_error`
    /// 里，让之后无关的操作误领。
    pub(crate) fn record_pending_mount_error(&mut self, error: MountError) {
        let epoch = self.current_turn_epoch();
        self.turn.pending_errors.push(PendingError {
            epoch,
            result: PendingResult::Mount(error),
        });
    }

    /// 暂存一个不属于当前 turn 的 typed 失败（epoch 0）。
    ///
    /// 用于没有报告通道、且即将结束 turn 归属的恢复步骤：记录必须留给
    /// 下一次普通 turn，不能被 [`State::end_turn_scope`] 按 epoch
    /// 一并丢弃。`record_pending_mount_error` 会带上当前 epoch，因此不适用。
    pub(crate) fn record_detached_mount_error(&mut self, error: MountError) {
        self.turn.pending_errors.push(PendingError {
            epoch: 0,
            result: PendingResult::Mount(error),
        });
    }

    /// 把本 turn 暂存的创建拒绝改成 detached 记录（epoch 0）。
    ///
    /// 失败的行窗口批次没有 `TurnReport` 通道：首错经
    /// [`WindowError::Mount`] 返回，其余本 turn 记录随
    /// [`State::end_turn_scope`] 结束归属。创建拒绝是应用契约违反，不能
    /// 随恢复步骤丢弃；它留给下一次普通 turn。同一批次的其它本 turn
    /// 记录（handler 错误、Context/Write 失败、排队 Intent）仍按被放弃
    /// turn 的规则结束，不在这里改写。
    pub(crate) fn detach_pending_creations(&mut self) {
        if !self.turn.active {
            return;
        }
        let epoch = self.turn.epoch;
        for pending in &mut self.turn.pending_errors {
            if pending.epoch == epoch
                && matches!(
                    pending.result,
                    PendingResult::Mount(MountError::Creation(_))
                )
            {
                pending.epoch = 0;
            }
        }
    }
}

impl Runtime {
    /// 在任何窗口 factory 运行前运行一次应用级 setup，返回值由窗口 factory 捕获。
    ///
    /// setup 中的 Signal、Memo 与 Store 归属于应用 owner；窗口关闭不会释放它们。
    /// setup 在顶层非 staging `Phase::Setup` 中运行：`Signal::set` 以及只读作用域
    /// （`Signal::with`/`Memo::with`）、`memo` 计算或 `on_cleanup` 内的 `RowStore` 写入
    /// 会以 `Context`/`Write(Context)` 拒绝（即使忽略返回值也会让 setup 失败）；顶层
    /// 非只读 `Phase::Setup` 允许对通用 `RowStore` 执行初始数据填充与初始排序。
    /// setup 只成功运行一次；失败时只回滚**本次 setup 新登记**
    /// 到应用 owner 的资源与 cleanup，可以重试。调用方在 setup 之前经
    /// `signal_in(app_owner(), …)`/`memo_in` 创建的应用级资源不属于这次尝试，
    /// 失败后仍然存活且可读（见 [`Runtime::app_owner`]）。
    /// 失败的回滚 cleanup 若违反契约，不替换本次失败的错误：契约违反随失败
    /// 一起被消费，不留给之后的 turn/quit；cleanup 自身的 panic 仍记为开发
    /// 诊断。应用级 setup 之后不能再调用 [`Runtime::mount`]。
    pub fn setup<R>(&mut self, setup: impl FnOnce() -> R) -> Result<R, MountError> {
        {
            let state = self.state.borrow();
            if state.app_setup {
                return Err(MountError::Setup("application setup already ran"));
            }
            if state.runtime_started() {
                return Err(MountError::Setup(
                    "application setup must run before any window factory",
                ));
            }
        }
        // 失败的 setup 只撤销本次操作追加的暂存记录；更早的记录不能因为
        // 一次失败被静默丢弃（与 mount/abort_open 的收尾一致）。
        let pending_mark = self.state.borrow().turn.pending_errors.len();
        let state = self.state.clone();
        let result = context::install(&state, || {
            with_state(|state| {
                state.fault = None;
                state.write_error = None;
                state.creation_error = None;
            });
            // 只回滚本次 setup 新登记到应用 owner 的资源；调用方在 setup 之前
            // 经 `signal_in(app_owner(), …)` 创建的应用级资源不属于这次尝试。
            let resource_mark = with_state(|state| state.owner_resource_mark(0));
            let cleanup_mark = with_state(|state| state.owner_cleanup_mark(0));
            let outcome = with_owner(0, || {
                let _phase = PhaseGuard::enter(Phase::Setup);
                catch_panic(setup)
            });
            let value = match outcome {
                Ok(value) => value,
                Err(panic) => {
                    with_state(|state| {
                        state.release_root_resources_since(resource_mark, cleanup_mark);
                        // setup 的 panic 没有报告可以交付并发错误；取走并清掉，
                        // 不能把它们留给之后无关的 turn/flush。
                        state.fault = None;
                        state.write_error = None;
                        state.creation_error = None;
                    });
                    return Err(MountError::Panic(panic));
                }
            };
            if let Some(fault) = with_state(|state| state.fault.take()) {
                with_state(|state| state.release_root_resources_since(resource_mark, cleanup_mark));
                return Err(State::context_error(fault));
            }
            // setup 中首次读取的 memo 仍在 Memo 阶段计算；隐式创建被拒绝时
            // 不能静默返回死哨兵：按挂载失败撤销本次 setup 的应用资源。
            if let Some(error) = with_state(|state| state.creation_error.take()) {
                with_state(|state| state.release_root_resources_since(resource_mark, cleanup_mark));
                return Err(MountError::Creation(error));
            }
            if let Some(error) = with_state(|state| state.write_error.take()) {
                with_state(|state| state.release_root_resources_since(resource_mark, cleanup_mark));
                return Err(MountError::Write(error));
            }
            with_state(|state| state.app_setup = true);
            Ok(value)
        });
        if result.is_err() {
            // 失败的 setup 没有 turn 报告可以交付旁路错误。回滚 cleanup 在
            // `with_state` 结尾的释放批次里运行，可能新记下契约违反；这些
            // 记录必须在这里、drain 之后取走，不能冒充之后某个干净
            // turn/quit 的 cleanup 失败。失败操作自己的错误优先——回滚是它的
            // 内部副作用，契约违反不在 setup 调用点额外上浮（与 mount 和
            // abort_open 的收尾规则一致），panic 仍以开发诊断保留。
            let mut state = self.state.borrow_mut();
            state.fault = None;
            state.write_error = None;
            state.creation_error = None;
            state.structure_write = None;
            state.structure_write_scopes.clear();
            state.refresh_errors.clear();
            state.turn.pending_errors.truncate(pending_mark);
        }
        result
    }

    /// 挂载无窗口的根界面；factory 与组件 setup 在 `Phase::Setup` 中运行。
    ///
    /// 根 factory 中隐式创建的 Signal/Memo 归属于应用 owner（slot 0）。失败
    /// 的挂载只回滚**本次尝试**新登记的资源：调用方此前经
    /// `signal_in(app_owner(), …)` 创建的应用级资源保留并仍可读，owner 保持
    /// 存活，可以修正 factory 后重试。失败的根挂载还会丢弃未提交的绑定表和
    /// 已释放 Store 的读取器条目。
    pub fn mount(
        &mut self,
        root: impl FnOnce() -> MountResult<MountPlan> + 'static,
    ) -> Result<(), MountError> {
        if self.state.borrow().app_setup {
            return Err(MountError::Setup(
                "cannot mount a headless root after application setup",
            ));
        }
        if !self.state.borrow().trees.is_empty() {
            return Err(MountError::Component("root is already mounted"));
        }
        // 失败只丢弃本操作新建的暂存记录；更早的非 turn 刷新暂存项必须保留。
        let pending_mark = self.state.borrow().turn.pending_errors.len();
        let subtree_mark = self.state.borrow().subtree_structure.mark();
        let mut refreshed = false;
        let state = self.state.clone();
        let result = context::install(&state, || {
            // 失败的挂载把本 turn 已经记录的结构/值补丁一并回滚，不能把
            // 已释放节点的补丁留给后续消费者。
            let patch_mark = with_state(|state| state.binding_patches.mark());
            with_state(|state| {
                state.fault = None;
                state.write_error = None;
                state.creation_error = None;
            });
            // 只回滚这次挂载新登记到 owner 0 的资源；调用方此前经
            // `signal_in(app_owner(), …)` 创建的应用级资源必须保留。
            let resource_mark = with_state(|state| state.owner_resource_mark(0));
            let cleanup_mark = with_state(|state| state.owner_cleanup_mark(0));
            let plan = match with_owner(0, || {
                // 根挂载与组件 setup 一样是挂载期；隐式创建只在这里与结构刷新中合法。
                let _phase = PhaseGuard::enter(Phase::Setup);
                catch_panic(root)
            }) {
                Ok(Ok(plan)) => plan,
                Ok(Err(error)) => {
                    with_state(|state| {
                        state.binding_patches.rollback(patch_mark);
                        state.release_root_resources_since(resource_mark, cleanup_mark);
                    });
                    return Err(error);
                }
                Err(panic) => {
                    with_state(|state| {
                        state.binding_patches.rollback(patch_mark);
                        state.release_root_resources_since(resource_mark, cleanup_mark);
                        state.fault = None;
                        state.write_error = None;
                        state.creation_error = None;
                    });
                    return Err(MountError::Panic(panic));
                }
            };
            let mut tree =
                match with_tree_context(TreeSlot::Root, || self.mount_plan(plan, 0, None)) {
                    Ok(tree) => tree,
                    Err(error) => {
                        with_state(|state| {
                            state.binding_patches.rollback(patch_mark);
                            state.release_root_resources_since(resource_mark, cleanup_mark);
                        });
                        return Err(error);
                    }
                };
            if let Some(fault) = with_state(|state| state.fault.take()) {
                self.release_nodes(&mut tree);
                with_state(|state| {
                    state.binding_patches.rollback(patch_mark);
                    // 根 factory 的 signal/memo 挂在 owner 0 上；失败的挂载
                    // 只释放本次尝试创建的部分，同时丢弃未提交的根绑定表。
                    state.release_root_resources_since(resource_mark, cleanup_mark);
                });
                return Err(State::context_error(fault));
            }
            with_state(|state| {
                // 每次成功挂载产生新根代际；旧根的事实不能命中新实例。
                state.root_generation = state.root_generation.saturating_add(1);
                state.put_tree(
                    TreeSlot::Root,
                    MountedTree {
                        nodes: tree,
                        owner: 0,
                        focused: None,
                        focused_id: None,
                        focused_tag: None,
                        focus_visible: false,
                        focus_scopes: Vec::new(),
                        settle_before: None,
                        revision: 0,
                        snapshot: RefCell::new(None),
                        published: RefCell::new(None),
                        committed: None,
                    },
                );
                state.reset_snapshot_track(TreeSlot::Root);
                state.mark_tree_changed(TreeSlot::Root);
                state.phase = Phase::Idle;
            });
            refreshed = true;
            if let Err(error) = self.refresh_internal() {
                // 首次刷新失败：根界面并未成功挂载，撤销这次提交，释放
                // 它的节点、绑定表和 owner 0 资源，允许调用方重新 mount。
                let nodes = with_state(|state| {
                    state.modal_cache.borrow_mut().remove(&TreeSlot::Root);
                    state.trees.remove(&TreeSlot::Root).map(|tree| tree.nodes)
                });
                if let Some(mut nodes) = nodes {
                    self.release_nodes(&mut nodes);
                }
                with_state(|state| {
                    state.binding_patches.rollback(patch_mark);
                    state.release_root_resources_since(resource_mark, cleanup_mark);
                    state.reset_committed_cache(TreeSlot::Root);
                    state.dirty_trees.remove(&TreeSlot::Root);
                    state.changed_trees.remove(&TreeSlot::Root);
                    state.phase = Phase::Idle;
                });
                return Err(error);
            }
            Ok(())
        });
        if result.is_err() {
            // 失败的挂载不能把工厂/结算记录的旁路错误留给下一个 turn。
            let mut state = self.state.borrow_mut();
            state.fault = None;
            state.write_error = None;
            state.creation_error = None;
            state.structure_write = None;
            state.structure_write_scopes.clear();
            state.refresh_errors.clear();
            // 只撤销本次失败挂载记录的暂存错误；若尚未进入 `refresh_internal`，一并截断
            // 本次暂存的子树通知；若 `refresh_internal` 已执行并可能让存活应用级 memo 观测到
            // 临时绑定，则保留卸载产生的解绑通知并立即派发，使其恢复 `Unbound`。
            state.turn.pending_errors.truncate(pending_mark);
            if !refreshed {
                state.subtree_structure.truncate(subtree_mark);
            } else {
                state.prune_retired_pending_nodes();
                state.flush_subtree_structure_changes();
            }
        }
        result
    }

    /// 把修复值刷新里的次要创建拒绝记成 detached（epoch 0）。
    ///
    /// [`Runtime::refresh_values_once`] 只被失败行窗口批次的恢复步骤调用：
    /// 该批次没有 `TurnReport` 通道，本 turn 记录会随
    /// [`State::end_turn_scope`] 结束归属。创建拒绝是应用契约违反，不能
    /// 随恢复步骤丢弃；主错误仍是同一轮更高优先级的 Context/Write/panic，
    /// 创建拒绝作为额外记录留给下一次普通 turn。
    pub(super) fn detach_repair_creation(&self, creation: Option<CreationError>) {
        let Some(error) = creation else {
            return;
        };
        self.state
            .borrow_mut()
            .record_detached_mount_error(MountError::Creation(error));
    }

    pub(super) fn mount_plan(
        &mut self,
        plan: MountPlan,
        parent: u32,
        parent_node: Option<NodeRef>,
    ) -> Result<Vec<MountedNode>, MountError> {
        // 初始挂载在 Idle 阶段构建；Children/For/Show factory 与组件 setup 一样
        // 以挂载期阶段运行，隐式 Signal/Memo 创建才按同一规则接受。
        // 结构刷新已经处于 Binding，保持原阶段。
        let ambient = with_state(|state| state.phase);
        let _phase = (ambient == Phase::Idle).then(|| PhaseGuard::enter(Phase::Setup));
        let plan_nodes = plan.into_nodes();
        let mut nodes = Vec::with_capacity(plan_nodes.len());
        for node in plan_nodes {
            let result = match node {
                PlanNode::Children(children) => {
                    match with_owner(parent, || catch_panic(|| children.mount())) {
                        Ok(Ok(plan)) => self.mount_plan(plan, parent, parent_node),
                        Ok(Err(error)) => Err(error),
                        Err(panic) => Err(MountError::Panic(panic)),
                    }
                }
                PlanNode::Factory(factory) => {
                    match with_owner(parent, || catch_panic(|| factory.mount())) {
                        Ok(Ok(plan)) => self.mount_plan(plan, parent, parent_node),
                        Ok(Err(error)) => Err(error),
                        Err(panic) => Err(MountError::Panic(panic)),
                    }
                }
                node => self
                    .mount_node(node, parent, parent_node)
                    .map(|node| vec![node]),
            };
            match result {
                Ok(mut mounted) => nodes.append(&mut mounted),
                Err(error) => {
                    self.release_nodes(&mut nodes);
                    return Err(error);
                }
            }
        }
        Ok(nodes)
    }

    /// 挂载期求值 Show/For 触发：memo 的 panic 属于挂载失败，不能穿过
    /// `Runtime::mount`/窗口挂载等公开入口；调用方负责释放 owner。
    pub(super) fn mount_refresh(
        &mut self,
        refresh: impl FnOnce(&mut Self) -> Result<(), MountError>,
    ) -> Result<(), MountError> {
        match catch_panic(std::panic::AssertUnwindSafe(|| refresh(self))) {
            Ok(result) => result,
            Err(panic) => Err(MountError::Panic(panic)),
        }
    }

    pub(super) fn mount_node(
        &mut self,
        node: PlanNode,
        parent: u32,
        parent_node: Option<NodeRef>,
    ) -> Result<MountedNode, MountError> {
        match node {
            PlanNode::Text(slot) => {
                let payload = with_state(|state| {
                    let tree = state.building_tree_key();
                    let node = state.register_node(NodeKindTag::Text, parent, parent_node);
                    let (binding, source) = {
                        let table = state.nodes.binding_table_mut(tree);
                        let binding = crate::node::read_into_binding(slot, table);
                        (binding, table.read_slot(binding))
                    };
                    let payload = state.nodes.reserve_text(TextData {
                        binding,
                        tree,
                        node,
                    });
                    state
                        .nodes
                        .set_payload(node, payload)
                        .expect("the text node is live");
                    if let Some(source) = source {
                        state.register_consumer(
                            tree,
                            node,
                            0,
                            source,
                            crate::node::ConsumerKind::Binding,
                        );
                    }
                    payload
                });
                Ok(MountedNode::Text(payload))
            }
            PlanNode::Children(_) | PlanNode::Factory(_) => {
                unreachable!("slots are spliced by mount_plan")
            }
            PlanNode::Element(mut plan) => {
                // 在分配 owner、节点槽位与递归挂载子树前先校验静态 `style="..."`、降级静态 inline
                // 并驻留样式集，避免错误或容量上限触发时遗留未释放的子树状态。
                if let Some(err) = plan.inline_style_error.take() {
                    return Err(MountError::Style(
                        style_mount::sheet_parse_error_to_style_error(err),
                    ));
                }
                let mut compose = plan.take_compose();
                let dynamic_css_mount = style_mount::split_and_fold_inline_styles(
                    plan.take_part_inlines(),
                    &mut compose,
                    plan.take_css_styles(),
                    plan.take_override_inlines(),
                )
                .map_err(MountError::Style)?;
                let raw_dynamic_classes = plan.take_dynamic_classes();
                let (style_set, dynamic_class_mount) = if raw_dynamic_classes.is_empty() {
                    let set = zenui_style::cascade::Compose::run(compose).map_err(|err| {
                        MountError::Style(style_mount::intern_error_to_style_error(err))
                    })?;
                    (set, None)
                } else {
                    let mut static_inserted = 0usize;
                    let mut dynamic_entries = Vec::new();
                    for (source, insert_idx) in raw_dynamic_classes {
                        let adjusted_idx = insert_idx + static_inserted;
                        match source {
                            zenui_view::DynamicClassSource::Text(read) => {
                                if !read.is_static() {
                                    let initial_sheet = match read.read_once() {
                                        Ok(initial_text) => {
                                            style_mount::compile_dynamic_class_sheet(
                                                &initial_text,
                                                &compose,
                                            )
                                            .map_err(MountError::Style)?
                                        }
                                        Err(_) => None,
                                    };
                                    dynamic_entries.push((
                                        zenui_view::DynamicClassSource::Text(read),
                                        adjusted_idx,
                                        initial_sheet,
                                    ));
                                } else {
                                    let static_text = read.read_once().unwrap_or_default();
                                    if let Some(sheet) = style_mount::compile_dynamic_class_sheet(
                                        &static_text,
                                        &compose,
                                    )
                                    .map_err(MountError::Style)?
                                    {
                                        compose.insert_caller(adjusted_idx, sheet);
                                        static_inserted += 1;
                                    }
                                }
                            }
                            zenui_view::DynamicClassSource::Sheet(read) => {
                                if !read.is_static() {
                                    let initial_sheet = match read.read_once() {
                                        Ok(sheet) if !sheet.is_empty() => Some(sheet),
                                        _ => None,
                                    };
                                    dynamic_entries.push((
                                        zenui_view::DynamicClassSource::Sheet(read),
                                        adjusted_idx,
                                        initial_sheet,
                                    ));
                                } else if let Ok(sheet) = read.read_once()
                                    && !sheet.is_empty()
                                {
                                    compose.insert_caller(adjusted_idx, sheet);
                                    static_inserted += 1;
                                }
                            }
                        }
                    }
                    let initial_set = style_mount::compose_with_dynamic_sheets(
                        &compose,
                        dynamic_entries.iter().map(|(_, idx, sheet)| (*idx, *sheet)),
                    )
                    .map_err(MountError::Style)?;
                    let mount_state = if dynamic_entries.is_empty() {
                        None
                    } else {
                        Some((compose, dynamic_entries))
                    };
                    (initial_set, mount_state)
                };
                let owner = with_state(|state| state.create_owner(Some(parent)));
                let element_node = with_state(|state| {
                    state.register_node(NodeKindTag::Element, owner, parent_node)
                });
                // 同一种事件只允许一个槽；第二个槽永远不会被路由到。
                // 语义属性只能经类型化构造进入计划：数据属性构造器收到
                // 语义键、或值形状与键不匹配，都在挂载子节点之前显式拒绝。
                let mut event_kinds = Vec::new();
                for attr in &plan.attrs {
                    match attr {
                        Attr::Event(event) => {
                            let kind = event_kind(event);
                            if event_kinds.contains(&kind) {
                                with_state(|state| state.dispose_owner(owner));
                                return Err(MountError::DuplicateHandler(event_kind_name(kind)));
                            }
                            event_kinds.push(kind);
                        }
                        Attr::Value { name, key, .. } => {
                            // 手工构造的 `key: None` 也按名称再查一次登记，
                            // 避免直接写结构体绕过语义键检查。
                            let semantic = match key {
                                Some(key) => key.is_semantic(),
                                None => AttrKey::from_name(name).is_ok_and(AttrKey::is_semantic),
                            };
                            if semantic {
                                with_state(|state| state.dispose_owner(owner));
                                return Err(MountError::SemanticAttribute(name));
                            }
                        }
                        Attr::Semantics { key, value } if !value.matches_key(*key) => {
                            with_state(|state| state.dispose_owner(owner));
                            return Err(MountError::SemanticValue(key.name()));
                        }
                        // 关系目标只有引用：与 `ref` 一样，失效、跨 runtime
                        // 或绑定数超限的引用在挂载前显式拒绝；未绑定的活引用
                        // 允许挂载，目标稍后出现时按当前绑定解析。
                        Attr::Semantics {
                            value: SemanticsValue::Relations(references),
                            ..
                        } => {
                            for reference in references {
                                if let Err(message) =
                                    with_state(|state| state.element_ref_binding_check(*reference))
                                {
                                    with_state(|state| state.dispose_owner(owner));
                                    return Err(MountError::ElementRef(message));
                                }
                            }
                        }
                        _ => {}
                    }
                }
                // 锚点事实槽只服务声明了元素 anchor 关系的锚定 overlay 根；
                // 窗口框架、虚拟锚点与普通元素不静默忽略而是显式拒绝。
                let anchor_slot = super::facts::anchor_fact_slot(&event_kinds);
                let window_slot = event_kinds
                    .iter()
                    .any(|kind| matches!(kind, EventKind::WindowHidden | EventKind::WindowClosed));
                let anchor_ref = super::facts::anchor_relation_ref(&plan);
                // 位置、必需槽与 overlay 进出场完成槽的统一校验。
                if let Err(error) = super::facts::validate_fact_slots(&plan, &event_kinds) {
                    with_state(|state| state.dispose_owner(owner));
                    return Err(error);
                }
                // 引用在展开子节点前校验：失效、跨 runtime 或绑定数超限的
                // 引用让整次挂载失败，而不是绑定到一个永远不会生效的槽。
                // 部件与调用方的引用都指向这个元素，逐个校验。
                if let Err(message) =
                    with_state(|state| state.element_refs_binding_check(&plan.element_refs))
                {
                    with_state(|state| state.dispose_owner(owner));
                    return Err(MountError::ElementRef(message));
                }
                let children =
                    match self.mount_plan(MountPlan::new(plan.children), owner, Some(element_node))
                    {
                        Ok(children) => children,
                        Err(error) => {
                            with_state(|state| state.dispose_owner(owner));
                            return Err(error);
                        }
                    };
                let tag = plan.tag;
                let intrinsic = plan.intrinsic;
                let element_refs = plan.element_refs;
                // 引用关系目标可以在元素之外变化（目标分支替换）；快照构建
                // 对这些元素不做干净子树复用，关系始终按当前绑定解析。
                let ref_relations = plan.attrs.iter().any(|attr| {
                    matches!(
                        attr,
                        Attr::Semantics {
                            value: SemanticsValue::Relations(_),
                            ..
                        }
                    )
                });
                let id = with_state(|state| {
                    let tree = state.building_tree_key();
                    let mut attrs: Vec<MountedAttr> = Vec::new();
                    let mut events = Vec::new();
                    let mut bindings: Vec<(PartId, BindingRef)> = Vec::new();
                    for attr in plan.attrs {
                        match attr {
                            Attr::Value { name, key, value } => {
                                let (part, binding) = {
                                    let table = state.nodes.binding_table_mut(tree);
                                    let part = table.part_id(BindingPart::Attr(name));
                                    let binding = match value {
                                        AttrValue::Text(read) => {
                                            crate::node::read_into_binding(read, table)
                                        }
                                        AttrValue::OptionalText(read) => {
                                            crate::node::read_into_binding(read, table)
                                        }
                                        AttrValue::Bool(read) => {
                                            crate::node::read_into_binding(read, table)
                                        }
                                        AttrValue::Icon(read) => {
                                            crate::node::read_into_binding(read, table)
                                        }
                                        AttrValue::Image(read) => {
                                            crate::node::read_into_binding(read, table)
                                        }
                                    };
                                    (part, binding)
                                };
                                push_mounted_attr(
                                    state,
                                    tree,
                                    &mut attrs,
                                    &mut bindings,
                                    name,
                                    key,
                                    (part, binding),
                                );
                            }
                            Attr::Semantics { key, value } => {
                                // 语义属性的 canonical 名称是绑定部件名：
                                // `aria:label` 与 `label` 因此落到同一个槽。
                                let name = key.name();
                                // 引用关系没有绑定槽：目标在每次快照构建时
                                // 从引用当前绑定解析。
                                let value = match value {
                                    SemanticsValue::Relations(references) => {
                                        push_relation_attr(
                                            state,
                                            tree,
                                            &mut attrs,
                                            &mut bindings,
                                            name,
                                            key,
                                            references,
                                        );
                                        continue;
                                    }
                                    other => other,
                                };
                                let (part, binding) = {
                                    let table = state.nodes.binding_table_mut(tree);
                                    let part = table.part_id(BindingPart::Attr(name));
                                    let binding = match value {
                                        SemanticsValue::Role(read) => {
                                            crate::node::read_into_binding(read, table)
                                        }
                                        SemanticsValue::Text(read) => {
                                            crate::node::read_into_binding(read, table)
                                        }
                                        SemanticsValue::Bool(read) => {
                                            crate::node::read_into_binding(read, table)
                                        }
                                        SemanticsValue::Relations(_) => {
                                            unreachable!("relation targets have no binding")
                                        }
                                    };
                                    (part, binding)
                                };
                                push_mounted_attr(
                                    state,
                                    tree,
                                    &mut attrs,
                                    &mut bindings,
                                    name,
                                    Some(key),
                                    (part, binding),
                                );
                            }
                            Attr::Event(event) => {
                                let id = state.reserve_event(event);
                                events.push(id);
                                if let Some(record) = state.owners.get_mut(&owner) {
                                    record.resources.push(Resource::Event(id));
                                }
                            }
                        }
                    }
                    let slot = state.reserve_element(owner);
                    let id = NodeId::mint(state.id, element_node);
                    state
                        .nodes
                        .set_payload(
                            element_node,
                            u32::try_from(slot).expect("node identity exhausted"),
                        )
                        .expect("the element node is live");
                    // 每次挂载（包括同 key 重挂载）都建立新的编辑 origin；
                    // 旧挂载的 Node ID 是 StaleNode，旧派发无法命中新编辑器。
                    let local = match intrinsic {
                        Some(Intrinsic::TextInput) => {
                            let origin = id.generation();
                            state.push_text_trace(TextTrace::Remount { origin });
                            LocalState::TextInput(Box::new(TextEditing::new(origin)))
                        }
                        Some(Intrinsic::Checkbox) => LocalState::Checkbox { checked: false },
                        _ => LocalState::None,
                    };
                    let mut mounted_css_styles: Vec<style_mount::MountedCssStyle> =
                        Vec::with_capacity(dynamic_css_mount.len());
                    let mut css_prop_counts: std::collections::HashMap<&'static str, u16> =
                        std::collections::HashMap::new();
                    for seed in dynamic_css_mount {
                        match seed {
                            style_mount::MountedCssStyleSeed::Dynamic { item, kind } => {
                                let occ = {
                                    let entry = css_prop_counts.entry(item.property).or_insert(0);
                                    let cur = *entry;
                                    *entry = cur.saturating_add(1);
                                    cur
                                };
                                let (part, binding) = {
                                    let table = state.nodes.binding_table_mut(tree);
                                    let part =
                                        table.part_id(BindingPart::CssStyle(item.property, occ));
                                    let binding = match item.value {
                                        zenui_view::CssStyleValue::Text(r) => {
                                            crate::node::read_into_binding(r, table)
                                        }
                                        zenui_view::CssStyleValue::Length(r) => {
                                            crate::node::read_into_binding(r, table)
                                        }
                                        zenui_view::CssStyleValue::Color(r) => {
                                            crate::node::read_into_binding(r, table)
                                        }
                                        zenui_view::CssStyleValue::Opacity(r) => {
                                            crate::node::read_into_binding(r, table)
                                        }
                                    };
                                    (part, binding)
                                };
                                bindings.push((part, binding));
                                mounted_css_styles.push(style_mount::MountedCssStyle {
                                    property: item.property,
                                    binding: Some(binding),
                                    kind,
                                    decls: Vec::new(),
                                });
                            }
                            style_mount::MountedCssStyleSeed::Static(decls) => {
                                mounted_css_styles.push(style_mount::MountedCssStyle {
                                    property: "",
                                    binding: None,
                                    kind: style_mount::CssStyleKind::Text,
                                    decls,
                                });
                            }
                        }
                    }
                    let dynamic_class_state =
                        dynamic_class_mount.map(|(base_compose, dynamic_entries)| {
                            let mut entries = Vec::with_capacity(dynamic_entries.len());
                            for (idx, (source, caller_insert_idx, sheet)) in
                                dynamic_entries.into_iter().enumerate()
                            {
                                let (part, binding, kind) = {
                                    let table = state.nodes.binding_table_mut(tree);
                                    let part = table.part_id(BindingPart::Class(idx as u16));
                                    let (binding, kind) = match source {
                                        zenui_view::DynamicClassSource::Text(read) => (
                                            crate::node::read_into_binding(read, table),
                                            style_mount::DynamicClassKind::Text,
                                        ),
                                        zenui_view::DynamicClassSource::Sheet(read) => (
                                            crate::node::read_into_binding(read, table),
                                            style_mount::DynamicClassKind::Sheet,
                                        ),
                                    };
                                    (part, binding, kind)
                                };
                                bindings.push((part, binding));
                                entries.push(style_mount::DynamicClassEntry {
                                    binding,
                                    kind,
                                    caller_insert_idx,
                                    sheet,
                                });
                            }
                            style_mount::DynamicClassState {
                                base_compose,
                                entries,
                            }
                        });
                    // 文本输入的 value 绑定需要观察相等写入；其他绑定按值变化跳过。
                    let editor_bindings: Vec<BindingRef> =
                        if intrinsic == Some(Intrinsic::TextInput) {
                            attrs
                                .iter()
                                .filter(|attr| attr.name == "value")
                                .filter_map(|attr| attr.binding)
                                .collect()
                        } else {
                            Vec::new()
                        };
                    // 显式 memo 与闭包降级的隐式 memo 都是 `ReadSlot::Memo`；
                    // 它们在 `on:input` 下无法用相等写入结算本地编辑，挂载时
                    // 按节点报告一次开发诊断。Signal/Field 有写入尝试代数，
                    // 不参与这条诊断。
                    let value_source = if intrinsic == Some(Intrinsic::TextInput) {
                        attrs
                            .iter()
                            .find(|attr| attr.name == "value")
                            .and_then(|attr| {
                                let binding = attr.binding?;
                                let table = state.nodes.binding_table(tree)?;
                                if table.is_text(binding) {
                                    table.read_slot(binding)
                                } else {
                                    None
                                }
                            })
                    } else {
                        None
                    };
                    let button_type = state.mounted_attr_text(tree, &attrs, "type");
                    let submit_or_reset = intrinsic == Some(Intrinsic::Button)
                        && (declares_submit("button", button_type)
                            || declares_reset("button", button_type));
                    let semantics = SnapshotSemantics::new(
                        inherent_focusable(state, intrinsic, &events),
                        actions_for_events(state, &events, submit_or_reset),
                    );
                    let has_modal = attrs.iter().any(|attr| attr.key == Some(AttrKey::Modal));
                    let aux = state.nodes.reserve_element_aux(AuxSeed {
                        attrs,
                        style_set,
                        events,
                        edit: local,
                        semantics,
                    });
                    // 绑定槽就位后登记消费者；列表里的 part 与绑定槽一一对应。
                    let consumer_sources: Vec<(u16, ReadSlot, crate::node::ConsumerKind)> =
                        match state.nodes.binding_table(tree) {
                            Some(table) => bindings
                                .iter()
                                .filter_map(|(part, binding)| {
                                    table.read_slot(*binding).map(|source| {
                                        let kind = if editor_bindings.contains(binding) {
                                            crate::node::ConsumerKind::Editor
                                        } else {
                                            crate::node::ConsumerKind::Binding
                                        };
                                        (part.raw(), source, kind)
                                    })
                                })
                                .collect(),
                            // 没有任何绑定（也没有 attribute/style）的元素不建表。
                            None => Vec::new(),
                        };
                    {
                        let mut replaced = Vec::new();
                        {
                            let list = state.nodes.binding_list_mut(aux.bindings);
                            for (part, binding) in bindings {
                                if let Some(old) = list.insert(part, binding) {
                                    replaced.push(old);
                                }
                            }
                        }
                        // 防御：任何替换都必须归还旧槽，不能留在表里。
                        for old in replaced {
                            state.nodes.release_binding(tree, old);
                        }
                    }
                    for (part, source, kind) in consumer_sources {
                        state.register_consumer(tree, element_node, part, source, kind);
                    }
                    // 编辑器/复选框的本地状态必须与绑定值对账一次；静态值
                    // 没有消费者边，也要在首次值阶段初始化。
                    if matches!(intrinsic, Some(Intrinsic::TextInput | Intrinsic::Checkbox)) {
                        state.mark_value_node_dirty(tree, element_node);
                    }
                    let tag_id = state.nodes.intern_tag(tag);
                    state.nodes.place_element_data(
                        slot,
                        ElementData {
                            tag: tag_id,
                            flags: ElementFlags::NONE,
                            owner,
                            aux,
                        },
                    );
                    state.place_element(
                        slot,
                        MountedElement {
                            id,
                            children,
                            element_refs: element_refs
                                .iter()
                                .map(|reference| (reference.slot, reference.generation))
                                .collect(),
                            ref_relations,
                            active_descendant: None,
                            active_descendant_dynamic: false,
                        },
                    );
                    if has_modal {
                        state.modal_elements.insert(slot);
                    }
                    if let Some(dyn_class) = dynamic_class_state {
                        state.set_element_dynamic_class(slot, dyn_class);
                    }
                    if !mounted_css_styles.is_empty() {
                        state.set_element_dynamic_css_styles(slot, mounted_css_styles);
                    }
                    let fact_tree = state.building_tree.unwrap_or(TreeSlot::Root);
                    if anchor_slot.is_some()
                        && let Some(reference) = anchor_ref
                    {
                        state.register_anchor_receiver(fact_tree, element_node, reference);
                    }
                    if window_slot {
                        state.register_window_receiver(fact_tree, element_node);
                    }
                    // 只在挂载时记录一次；每次挂载都新建节点，刷新不会重新
                    // 发射，按值去重只是防御性措施。
                    if event_kinds.contains(&EventKind::Input)
                        && matches!(value_source, Some(ReadSlot::Memo(_)))
                    {
                        state.push_diagnostic(RuntimeDiagnostic::MemoValueBinding { node: id });
                    }
                    slot
                });
                // 元素槽与 payload 就位后才登记绑定；失败时释放整个元素
                // owner（含刚挂载的子树），不会留下半绑定的元素。
                let node = with_state(|state| state.elements[id].id.node());
                if let Err(message) =
                    with_state(|state| state.bind_element_refs(&element_refs, node))
                {
                    with_state(|state| state.dispose_owner(owner));
                    return Err(MountError::ElementRef(message));
                }
                Ok(MountedNode::Element(id))
            }
            PlanNode::Component(plan) => {
                let label = plan.label;
                let owner = with_state(|state| state.create_owner(Some(parent)));
                let component_node = with_state(|state| {
                    state.register_node(NodeKindTag::Component, owner, parent_node)
                });
                // 组件 setup 与它返回计划的展开是一个独立的拟议结构作用域：
                // setup 里的写入拒绝由组件自己的检查点消费，不会偷走外层
                // Show/For proposal 先前的标记。成功挂载后未消费的标记在
                // 作用域退出时并入父作用域，由外层发布前检查报告。
                let write_scope = StructureWriteScope::enter();
                let mounted = with_owner(owner, || {
                    let _phase = PhaseGuard::enter(Phase::Setup);
                    catch_panic(plan.mount)
                });
                // 组件 setup 在结构 staging 中运行用户代码。setup 内的写入
                // 拒绝必须先于 setup 返回值处理：`?` 传播会把同一个拒绝误报
                // 为 Reactive(Write(Context))，忽略返回值则完全丢失。用户
                // panic 仍然按 panic 报告，标记只被消费。
                let structure_write = write_scope.take();
                let fault = with_state(|state| state.fault.take());
                let plan = match mounted {
                    Ok(Ok(plan)) => match structure_write {
                        Some(error) => {
                            with_state(|state| state.dispose_owner(owner));
                            return Err(error);
                        }
                        None => plan,
                    },
                    Ok(Err(error)) => {
                        with_state(|state| state.dispose_owner(owner));
                        return Err(structure_write.unwrap_or(error));
                    }
                    Err(panic) => {
                        with_state(|state| state.dispose_owner(owner));
                        return Err(MountError::Panic(panic));
                    }
                };
                if let Some(fault) = fault {
                    with_state(|state| state.dispose_owner(owner));
                    return Err(State::context_error(fault));
                }
                let children = match self.mount_plan(plan, owner, Some(component_node)) {
                    Ok(children) => children,
                    Err(error) => {
                        // setup 返回计划后才展开的 Children/Factory 节点与嵌套
                        // setup 同样在本组件作用域里；它们失败的同一作用域里
                        // 已记录的写入拒绝优先于这个错误（panic 除外）。
                        with_state(|state| state.dispose_owner(owner));
                        return Err(structure_failure(error, write_scope.take()));
                    }
                };
                let id = with_state(|state| {
                    *state.setup_counts.entry(label).or_default() += 1;
                    let slot = state.reserve_component(owner);
                    state
                        .nodes
                        .set_payload(
                            component_node,
                            u32::try_from(slot).expect("component identity exhausted"),
                        )
                        .expect("the component node is live");
                    state.place_component(
                        slot,
                        MountedComponent {
                            owner,
                            node: component_node,
                            children,
                        },
                    );
                    slot
                });
                Ok(MountedNode::Component(id))
            }
            PlanNode::Show(plan) => {
                let owner = with_state(|state| state.create_owner(Some(parent)));
                let show_node =
                    with_state(|state| state.register_node(NodeKindTag::Show, owner, parent_node));
                let payload = with_state(|state| {
                    let tree = state.building_tree_key();
                    let (when, source) = {
                        let table = state.nodes.binding_table_mut(tree);
                        let when = crate::node::read_into_binding(plan.when, table);
                        (when, table.read_slot(when))
                    };
                    if let Some(source) = source {
                        state.register_consumer(
                            tree,
                            show_node,
                            0,
                            source,
                            crate::node::ConsumerKind::Structural,
                        );
                    }
                    let payload = state.nodes.reserve_show(ShowData {
                        owner,
                        node: show_node,
                        when,
                        then: plan.then,
                        fallback: plan.fallback,
                        active: None,
                        structure_round: u64::MAX,
                        values_round: u64::MAX,
                    });
                    state
                        .nodes
                        .set_payload(show_node, payload)
                        .expect("the Show node is live");
                    payload
                });
                let speculation = with_state(|state| state.mark_speculation());
                if let Err(error) = self.mount_refresh(|state| state.refresh_show(payload)) {
                    // refresh_show 自己的拟议作用域已经按拒绝优先结算；
                    // 不能再消费外层作用域（或 turn 级）的标记，否则会把
                    // 外层先前的拒绝算到这次挂载错误上。
                    with_state(|state| {
                        state.dispose_owner(owner);
                        state.rollback_speculation(speculation);
                    });
                    return Err(error);
                }
                Ok(MountedNode::Show(payload))
            }
            PlanNode::For(plan) => {
                let owner = with_state(|state| state.create_owner(Some(parent)));
                let for_node =
                    with_state(|state| state.register_node(NodeKindTag::For, owner, parent_node));
                let band = with_state(|state| {
                    let band = state.next_row_band;
                    state.next_row_band += 1;
                    state.owner_bands.entry(owner).or_default().push(band);
                    band
                });
                let zenui_view::ForPlan {
                    store,
                    rows,
                    driver,
                    row_height,
                } = plan;
                // 挂载期安装提交观察者：构造 `ForSource` 可以早于 runtime，
                // 只有真正挂载的行才需要进入 `PendingChanges`。
                if let Some((key, observer)) = current_commit_observer() {
                    driver
                        .commit_hook()
                        .set_commit_observer(key, Some(observer));
                }
                // 字段句柄按 StoreId 读取；行 factory 运行前完成注册。
                let reader = driver.store_reader();
                with_state(|state| state.register_store_reader(store, reader));
                let payload = with_state(|state| {
                    let tree = state.building_tree_key();
                    let rows = match rows {
                        ForRows::Read(read) => {
                            let (binding, source) = {
                                let table = state.nodes.binding_table_mut(tree);
                                let binding = crate::node::read_into_binding(read, table);
                                (binding, table.read_slot(binding))
                            };
                            if let Some(source) = source {
                                state.register_consumer(
                                    tree,
                                    for_node,
                                    0,
                                    source,
                                    crate::node::ConsumerKind::Structural,
                                );
                            }
                            MountedForRows::Read(binding)
                        }
                        ForRows::Projection(filter) => MountedForRows::Projection(filter),
                    };
                    // 任一 Store 提交都让 For 重跑一次：`refresh_for` 用
                    // `row_live` 剔除已删除行，静态快照与 `Read` 来源同样需要。
                    state.register_rows_consumer(tree, for_node, store);
                    let payload = state.nodes.reserve_for(ForData {
                        owner,
                        node: for_node,
                        store,
                        rows,
                        driver,
                        row_height,
                        non_windowed_warned: false,
                        sibling_relation_warned: false,
                        band,
                        total_rows: 0,
                        first_row: 0,
                        window_count: 0,
                        spacers: None,
                        committed_rows: None,
                        items: BTreeMap::new(),
                        order: Vec::new(),
                        structure_round: u64::MAX,
                    });
                    state
                        .nodes
                        .set_payload(for_node, payload)
                        .expect("the For node is live");
                    payload
                });
                let speculation = with_state(|state| state.mark_speculation());
                if let Err(error) = self.mount_refresh(|state| state.refresh_for(payload)) {
                    // 与 Show 相同：refresh_for 自己的拟议作用域已经按拒绝
                    // 优先结算；外层作用域先前的标记必须留给外层检查。
                    with_state(|state| {
                        state.dispose_owner(owner);
                        state.rollback_speculation(speculation);
                    });
                    return Err(error);
                }
                Ok(MountedNode::For(payload))
            }
        }
    }

    pub(super) fn release_nodes(&mut self, nodes: &mut Vec<MountedNode>) {
        with_state(|state| clear_history_in_nodes(state, nodes));
        let nodes = std::mem::take(nodes);
        for node in nodes {
            let owner = match node {
                // 文本节点没有自己的 owner，登记在父 owner 下；根挂载失败时
                // 父 owner 不会被释放，所以这里直接归还节点身份与绑定槽。
                MountedNode::Text(payload) => {
                    with_state(|state| {
                        let node = state.nodes.text(payload).node;
                        state.retire_node(node);
                    });
                    None
                }
                MountedNode::Element(id) => with_state(|state| Some(state.element_owner(id))),
                MountedNode::Component(id) => with_state(|state| Some(state.components[id].owner)),
                MountedNode::Show(payload) => {
                    with_state(|state| Some(state.nodes.show(payload).owner))
                }
                MountedNode::For(payload) => {
                    with_state(|state| Some(state.nodes.for_node(payload).owner))
                }
            };
            if let Some(owner) = owner {
                with_state(|state| {
                    state.dispose_owner(owner);
                    state.unmounts += 1;
                });
            }
        }
    }
}

/// 释放一批已卸载节点及其子树中的编辑器文本、历史与谱系观察值。
fn clear_history_in_nodes(state: &mut State, nodes: &[MountedNode]) {
    let mut elements = Vec::new();
    collect_elements(state, nodes, &mut elements);
    for element in elements {
        if let LocalState::TextInput(editor) = state.element_local_mut(element) {
            editor.reset();
        }
    }
}
