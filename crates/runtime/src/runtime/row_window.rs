//! runtime `row_window` 子模块：窗口化 `For` 的行带批量挂载与原子回滚。

use super::state::QuarantineCtx;
use super::*;

impl Runtime {
    /// 批量声明窗口化 `For` 的挂载窗口，一个原子结构 turn。
    ///
    /// `bands` 的每个键来自快照的 [`SnapshotRowBand::key`]，窗口目标由宿主从
    /// 行带几何和滚动偏移换算。批量先整体校验：任一行带不属于该窗口的已
    /// 提交树、不是声明了 `row-height` 的行带（[`WindowError::Stale`]），或
    /// 同一个行带出现两次（[`WindowError::DuplicateRowBand`]）时，整批请求
    /// 都不应用。
    ///
    /// 返回报告的 [`TurnReport::changed`] 为真当且仅当本 turn 推进了窗口树
    /// 的呈现版本：有行挂载/卸载、spacer 高度变化、焦点被清除或值绑定变化。
    /// 空批次和与当前请求完全相同的批次不刷新，返回 `changed == false`。
    ///
    /// 结构 turn 里任一行工厂失败时，本批改变过的请求全部回滚到调用前的
    /// 窗口；已经提交过窗口的行带逐个再刷新一次，把行搬回旧窗口。旧行本身
    /// 也挂不回去（同一个工厂故障持续）时，该行带的请求改为描述实际提交的
    /// 窗口，下一次普通刷新不会把行搬到宿主没有请求过的地方。错误以
    /// [`WindowError::Mount`] 返回，树保持最后一次可提交的结构，宿主可以
    /// 重试同一个批次。
    pub fn set_row_windows(
        &mut self,
        window: WindowCtx,
        bands: &[(u64, RowWindow)],
    ) -> Result<TurnReport, WindowError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(WindowError::WrongRuntime);
        }
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(WindowError::Stale);
            }
            // 隐藏窗口与关闭挂起窗口不接受结构输入：隐藏/挂起期间卸载焦点
            // 行会销毁必须保留的本地编辑状态。
            if !with_state(|state| state.window_is_visible(window.key)) {
                return Err(WindowError::Hidden);
            }
            if with_state(|state| state.close_epochs.contains_key(window.key)) {
                return Err(WindowError::Suspended);
            }
            let key = TreeSlot::Window(window.key);
            // 1) 预校验全部行带：任何一条失败都不应用任何请求。活行带集合
            // 每次 turn 只遍历树一次，批量大小不影响校验成本。
            let live = with_state(|state| state.tree_band_keys(key));
            let mut seen = BTreeSet::new();
            for (band, _) in bands {
                if !seen.insert(*band) {
                    return Err(WindowError::DuplicateRowBand);
                }
                if !live.contains(band) {
                    return Err(WindowError::Stale);
                }
            }
            // 2) 只记录与当前请求不同的行带；请求本身不改 revision，只有
            // 刷新真的改变了呈现（行挂载/卸载、spacer 高度、值绑定）才由
            // 刷新路径标记 dirty。
            let mut changed_bands = BTreeSet::new();
            let mut previous = Vec::new();
            for (band, request) in bands {
                let current = with_state(|state| state.row_windows.get(band).copied());
                if current == Some(*request) {
                    continue;
                }
                changed_bands.insert(*band);
                previous.push((*band, current));
                with_state(|state| {
                    state.row_windows.insert(*band, *request);
                });
            }
            if changed_bands.is_empty() {
                return Ok(TurnReport::default());
            }
            // 3) 一个求值轮次消费整批请求。批标记只在这段调用内存活：
            // refresh_for 据此记录哪些行带已经提交，调用结束即清零。
            // 行窗口请求没有响应式来源；显式标脏对应的 For 触发。
            for band in &changed_bands {
                let payload = with_state(|state| state.for_payload_for_band(key, *band));
                if let Some(payload) = payload {
                    let node = with_state(|state| state.nodes.for_node(payload).node);
                    if let Some(tree_key) = with_state(|state| state.nodes.tree_of(node)) {
                        with_state(|state| state.mark_structure_node_dirty(tree_key, node));
                    }
                }
            }
            with_state(|state| {
                state.bump_refresh_round();
                state.row_window_batch = Some(RowWindowBatch {
                    bands: changed_bands,
                    applied: BTreeSet::new(),
                });
            });
            // 结构 turn 也需要 turn 作用域：绑定读取失败、cleanup panic 与
            // 多树 flush 的其余失败属于返回的报告，而不是留到下一次公开
            // 刷新才出现。
            //
            // 它同时是一个独立的 flush：fault 去重集合从空开始，并在本
            // turn 结算后取走。宿主滚动时每个帧都调用这里，沿用上一帧的
            // 集合会让同一 fault 在第二帧被当成重复而静默丢失。
            //
            // 本轮直接调用刷新路径而不是 `refresh_internal`，必须自己进入
            // `FlushScope`：工厂/memo 在结构阶段发起的 Store 写入不是处理器
            // 对文本编辑的响应。否则它们按 `in_flush = false` 记录，下一个
            // `begin_turn` 之前（同一 turn）的 `Runtime::refresh()` 会把它
            // 当成处理器写入推进编辑器尝试代数。
            let flush_pending = Rc::clone(&state.borrow().pending);
            let _flush_scope = FlushScope::enter(&flush_pending);
            with_state(|state| {
                state.read_faults.clear();
                state.begin_turn();
            });
            let result = self.refresh_tree_once(key);
            let batch = with_state(|state| state.row_window_batch.take());
            let batch = batch.unwrap_or_default();
            match result {
                Ok(changed) => {
                    let mut report = TurnReport {
                        changed,
                        ..TurnReport::default()
                    };
                    self.drain_turn_state(&mut report);
                    self.drain_structure_turn_faults(&mut report);
                    Ok(report)
                }
                Err(error) => {
                    // 失败批次没有 TurnReport 通道（第一棵树的错误经
                    // WindowError::Mount 返回）。树刷新已经取走并暂存的创建
                    // 拒绝是应用契约违反，不能随被放弃的 turn 丢弃；先把它
                    // 转成 detached 记录，交给下一次普通 turn。修复步骤
                    // 自己产生的次要创建拒绝由 `refresh_values_once` 直接按
                    // detached 记录，不会落进这次改写。
                    with_state(State::detach_pending_creations);
                    // 原子回滚：恢复本批改变过的全部请求。行带已随 owner
                    // 释放时请求一并丢弃（它的 For 已不在树里），不能把
                    // 请求复活成没有归属的映射。
                    with_state(|state| {
                        for (band, previous) in previous {
                            if !state.tree_has_band(key, band) {
                                state.row_windows.remove(&band);
                                continue;
                            }
                            match previous {
                                Some(request) => {
                                    state.row_windows.insert(band, request);
                                }
                                None => {
                                    state.row_windows.remove(&band);
                                }
                            }
                        }
                    });
                    if !batch.applied.is_empty() {
                        // 失败前已有行带提交了新窗口：逐个把已提交的行带
                        // 刷回恢复后的旧请求。只刷新这些 For，不重跑整棵树，
                        // 避免再次撞上失败行或无关兄弟节点的错误。修复仍是
                        // 结构阶段：新行必须挂到本窗口的树，而不是根树。
                        let (previous_phase, previous_tree) = with_state(|state| {
                            let previous = (state.phase, state.building_tree);
                            // 修复刷新必须和完整刷新一样带上焦点身份：旧请求
                            // 可能只靠一行 grace 保留焦点行，去掉 grace 会把
                            // 它在回滚时卸载。
                            let focused = state.tree(key).and_then(|tree| tree.focused);
                            let focused_id = state.tree(key).and_then(|tree| tree.focused_id);
                            state.refresh_focus = focused;
                            state.refresh_focus_id = focused.zip(focused_id).map(|(_, id)| id);
                            state.phase = Phase::Binding;
                            state.building_tree = Some(key);
                            previous
                        });
                        for band in batch.applied {
                            // 每个行带一个新求值轮次：另一个行带的修复刷新
                            // 可能已经通过嵌套结构消费过这个 For，并把它的
                            // `structure_round` 记成当前轮；不换轮次会让本轮
                            // 自己的修复被跳过，请求与已提交窗口就此分叉。
                            with_state(State::bump_refresh_round);
                            let Some(payload) =
                                with_state(|state| state.for_payload_for_band(key, band))
                            else {
                                continue;
                            };
                            // 修复会求值用户结构（Show/嵌套 For 的触发）；
                            // 与完整刷新一样包在 panic 边界里，毒化 memo 等
                            // 用户代码不能穿过公开入口。修复失败按“旧结构
                            // 不可表示”处理。
                            let repaired = catch_panic(std::panic::AssertUnwindSafe(|| {
                                self.refresh_for(payload)
                            }));
                            if matches!(repaired, Ok(Ok(()))) {
                                continue;
                            }
                            // 旧行也挂不回去时，旧结构已经不可表示。让请求
                            // 映射描述实际提交的窗口，避免下一次普通刷新把
                            // 行悄悄搬到宿主没请求过的地方；原始错误仍然
                            // 返回给调用方。窗口跨度取最近提交的有效 count，
                            // 不能取 `order.len()`：静态行集里已删除的行不
                            // 挂载，但仍在窗口跨度内。
                            let committed = with_state(|state| {
                                let payload = state.for_payload_for_band(key, band)?;
                                let for_node = state.nodes.for_node(payload);
                                Some((for_node.first_row, for_node.window_count))
                            });
                            if let Some((first, count)) = committed {
                                with_state(|state| {
                                    state.row_windows.insert(band, RowWindow::new(first, count));
                                });
                            }
                        }
                        // 修复重挂的行没有已提交的绑定值；补一次值阶段，
                        // 动态文本与属性不会在失败帧后呈现为空。修复是失败
                        // 批次的恢复步骤，读失败不重复报告；但隐式创建拒绝
                        // 是应用契约违反，不能随恢复步骤丢弃——主错误是
                        // Creation 时在这里转成 detached；作为次要错误被
                        // `refresh_values_once` 暂存的 Creation 由它自己按
                        // detached 记录（同样留给下一次普通 turn）。
                        let woke = with_state(|state| state.flush_subtree_structure_changes());
                        if woke
                            || with_state(|state| {
                                !state.dirty_selectors.is_empty()
                                    || !state.dirty_structure_nodes.is_empty()
                            })
                        {
                            let post_ctx =
                                with_state(|state| QuarantineCtx::post_structure(state, &[key]));
                            self.settle_dirty_roots(&post_ctx, false);
                        }
                        if let Err(MountError::Creation(error)) = self.refresh_values_once(key) {
                            with_state(|state| {
                                state.record_detached_mount_error(MountError::Creation(error));
                            });
                        }
                        with_state(|state| {
                            state.commit_tree_revision(key);
                            state.phase = previous_phase;
                            state.building_tree = previous_tree;
                            // 修复是失败 turn 的恢复步骤；它产生的读失败、写入拒绝与
                            // 焦点丢弃不留给下一次普通刷新重复报告。
                            state.fault = None;
                            state.write_error = None;
                            state.refresh_focus = None;
                            state.refresh_focus_id = None;
                            state.window_focus_dropped = None;
                        });
                    }
                    // 失败批次没有 TurnReport 通道（第一棵树的错误经
                    // WindowError::Mount 返回）；结束 turn 归属，不能把本批
                    // 的读失败/cleanup panic 留给下一次无关刷新。fault 集合
                    // 同样取走：这个 flush 已经结束，下一次刷新重新收集。
                    with_state(State::end_turn_scope);
                    with_state(|state| state.read_faults.clear());
                    Err(WindowError::Mount(error))
                }
            }
        })
    }

    /// [`Runtime::set_row_windows`] 的单带便捷形式；语义相同。
    ///
    /// `band` 来自快照的 [`SnapshotRowBand::key`]，`first`/`count` 是从行带
    /// 几何和滚动偏移换算出的目标区间。
    pub fn set_row_window(
        &mut self,
        window: WindowCtx,
        band: u64,
        first: usize,
        count: usize,
    ) -> Result<TurnReport, WindowError> {
        self.set_row_windows(window, &[(band, RowWindow::new(first, count))])
    }
}
