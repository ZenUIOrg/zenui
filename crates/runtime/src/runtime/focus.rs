//! runtime `focus` 子模块。
//!
//! 焦点层：焦点树遍历、可聚焦性、焦点可见、焦点移动与结算、blur/focus 事件。

use super::turn::*;
use super::*;

impl State {
    /// 旧焦点不在新的可聚焦集合时，下一次结算才产生接任目标。
    ///
    /// 只在旧一代的挂载顺序里选：同 tag 的下一控件、同 tag 的上一控件，
    /// 再退到任意下一控件、任意上一控件；本帧新挂载的控件不会因返场抢焦点，
    /// 当时禁用、本帧重新启用的旧控件仍然可以接任。
    pub(super) fn focus_settlement(&mut self, key: TreeSlot) -> Option<FocusSettlement> {
        let (old, old_id) = self.focused_record(key)?;
        // O(depth) 快路径：旧焦点仍存活于本树、可聚焦且位于 topmost 焦点模态根子树内时，
        // 必然仍在 `focus_candidates(key)` 集合里，跳过 O(N) 全树遍历。
        if self.element_is_current(old, old_id)
            && self.tree_for_element(old) == Some(key)
            && self.is_focusable(old)
            && match self.topmost_focus_modal_root(key) {
                Some((root, _)) => self.element_is_in_subtree(old, root),
                None => true,
            }
        {
            if let Some(tree) = self.tree_mut(key) {
                tree.settle_before = None;
            }
            return None;
        }
        let after = self.focus_candidates(key);
        // 同一个身份仍在新的可聚焦集合里才是有效焦点；槽位复用不算。
        if after.contains(&old) && self.element_is_current(old, old_id) {
            return None;
        }
        let (before, tag) = {
            let tree = self.tree_mut(key)?;
            (tree.settle_before.take(), tree.focused_tag)
        };
        let before = before.unwrap_or_else(|| {
            self.element_order(key)
                .into_iter()
                .filter_map(|slot| self.elements.get(slot).map(|element| (slot, element.id)))
                .collect()
        });
        let target = focus_replacement(self, &before, &after, old, old_id, tag);
        Some(FocusSettlement {
            old: Some(old),
            // 只有仍在同一槽位上的原身份才接收 blur；复用槽位不是旧控件。
            blur_old: self.element_is_current(old, old_id),
            target,
        })
    }
}

impl FocusFlushError {
    /// 不区分阶段，仅取原始错误；供没有 `TurnReport` 通道的生命周期路径使用。
    pub(super) fn into_mount_error(self) -> MountError {
        match self {
            Self::Stalled(error) | Self::Refreshed(error) => error,
        }
    }
}

impl Runtime {
    pub(super) fn clear_invalid_focus(&mut self) {
        let mut state = self.state.borrow_mut();
        for key in state.trees.keys().copied().collect::<Vec<_>>() {
            let Some((slot, id)) = state.focused_record(key) else {
                continue;
            };
            // 槽位被复用后 `focused_in` 已经不再指向原身份，也必须清除。
            if !state.element_is_current(slot, id) || !state.is_focusable(slot) {
                state.set_focused_in(key, None);
            }
        }
    }

    /// 结构变化后的焦点结算只做一次批量决定；handler 造成的进一步变化在下一轮结算。
    ///
    /// blur/focus 处理器可能提交 Store；每一轮在结构刷新之前重新执行
    /// step 0/1，让焦点结算产生的删除行先进入 quarantine 再求值 memo。
    pub(super) fn settle_focus(&mut self) -> Result<(), MountError> {
        const MAX_SETTLEMENTS: usize = 8;

        let state = self.state.clone();
        context::install(&state, || {
            for round in 1..=MAX_SETTLEMENTS {
                with_state(|state| state.turn.structure_rounds = round as u32);
                if !self.settle_round(true)? {
                    return Ok(());
                }
                let had_quarantine = self.settle_quarantined_memos();
                self.take_flush_faults()?;
                self.refresh_all_once()?;
                if had_quarantine {
                    let mut saved = with_state(|state| state.creation_error.take());
                    self.settle_post_quarantine_selectors(&mut saved)?;
                    if let Some(err) = saved {
                        with_state(|state| {
                            if state.creation_error.is_none() {
                                state.creation_error = Some(err);
                            }
                        });
                    }
                }
            }
            // 第 8 轮恰好收敛时焦点仍然有效；只有确实还有待结算的目标才做兜底清理。
            if self.settle_round(false)? {
                with_state(|state| {
                    state.turn.structure_rounds = MAX_SETTLEMENTS as u32 + 1;
                    state.turn.budget_exceeded = true;
                });
                let had_quarantine = self.settle_quarantined_memos();
                self.take_flush_faults()?;
                self.refresh_all_once()?;
                if had_quarantine {
                    let mut saved = with_state(|state| state.creation_error.take());
                    self.settle_post_quarantine_selectors(&mut saved)?;
                    if let Some(err) = saved {
                        with_state(|state| {
                            if state.creation_error.is_none() {
                                state.creation_error = Some(err);
                            }
                        });
                    }
                }
            }
            Ok(())
        })
    }

    /// 结算每个有焦点的窗口一轮；返回是否还有待结算的目标。
    ///
    /// 先同步焦点作用域：打开/关闭引起的焦点移动必须先于普通失效结算，
    /// 否则关闭 dialog 时旧焦点会先被全局顺序接管，再被恢复目标覆盖，
    /// 背景控件会收到不该出现的 focus/blur。
    pub(super) fn settle_round(&mut self, keep_target: bool) -> Result<bool, MountError> {
        let mut settled = false;
        for key in self.tree_keys() {
            if let Some(settlement) = with_state(|state| state.scope_settlement(key)) {
                settled = true;
                self.apply_focus_settlement(key, settlement, keep_target)?;
            }
        }
        for key in self.tree_keys() {
            if let Some(settlement) = with_state(|state| state.focus_settlement(key)) {
                settled = true;
                self.apply_focus_settlement(key, settlement, keep_target)?;
            }
        }
        Ok(settled)
    }

    /// 应用一次焦点结算；`keep_target` 为 false 时只清理旧目标（第 8 轮兜底）。
    pub(super) fn apply_focus_settlement(
        &mut self,
        key: TreeSlot,
        settlement: FocusSettlement,
        keep_target: bool,
    ) -> Result<(), MountError> {
        with_state(|state| {
            state.phase = Phase::Event;
            state.fault = None;
            state.write_error = None;
        });
        let mut panicked = false;
        let old_node = settlement.old.and_then(|old| {
            with_state(|state| {
                state
                    .element_is_mounted(old)
                    .then(|| state.elements[old].id)
            })
        });
        let new_node = keep_target
            .then_some(settlement.target)
            .flatten()
            .map(|target| with_state(|state| state.elements[target].id));
        if settlement.blur_old
            && let Some(old) = settlement.old
        {
            with_state(|state| {
                state.clear_keyboard_press_in_tree(key);
                state.set_focused_in(key, None);
            });
            panicked = self.fire_blur(
                old,
                FocusCause::Settlement,
                FocusOrigin::Programmatic,
                new_node,
            );
            if !panicked {
                panicked = self.fire_focusout(
                    old,
                    FocusCause::Settlement,
                    FocusOrigin::Programmatic,
                    new_node,
                );
            }
        }
        match (keep_target, settlement.target) {
            (true, Some(target)) => {
                with_state(|state| state.set_focused_in(key, Some(target)));
                if !panicked {
                    panicked = self.fire_focus(
                        target,
                        FocusCause::Settlement,
                        FocusOrigin::Programmatic,
                        old_node,
                    );
                }
                if !panicked {
                    self.fire_focusin(
                        target,
                        FocusCause::Settlement,
                        FocusOrigin::Programmatic,
                        old_node,
                    );
                }
            }
            _ => with_state(|state| {
                state.set_focused_in(key, None);
                state.set_focus_visible_in(key, false);
            }),
        }
        // 焦点/blur 处理器同样可能记录创建拒绝、Context fault 与写入错误。
        // 三类都必须在这里取走：留下 Creation 会让之后无关的刷新/关闭请求
        // 误领这次结算的拒绝。入口只返回一个错误，其余以 typed 记录暂存到
        // 产生本次结算的 turn/批次报告。
        let (creation, fault, write_error) = with_state(|state| {
            state.phase = Phase::Idle;
            (
                state.creation_error.take(),
                state.fault.take(),
                state.write_error.take(),
            )
        });
        if let Some(fault) = fault {
            self.defer_flush_errors(
                write_error
                    .map(MountError::Write)
                    .into_iter()
                    .chain(creation.map(MountError::Creation)),
            );
            return Err(State::context_error(fault));
        }
        if let Some(error) = write_error {
            self.defer_flush_errors(creation.map(MountError::Creation));
            return Err(MountError::Write(error));
        }
        if let Some(error) = creation {
            return Err(MountError::Creation(error));
        }
        Ok(())
    }

    /// 当前活动树的 `:focus-visible` 模态标志。
    ///
    /// 键盘遍历或辅助技术获焦后为 `true`，指针按压落焦或失焦后为 `false`。
    pub fn focus_visible(&self) -> bool {
        let state = self.state.borrow();
        state
            .active_tree_key()
            .is_some_and(|key| state.focus_visible_in(key))
    }

    /// 指定窗口的 `:focus-visible` 模态标志。
    pub fn focus_visible_in(&self, window: WindowCtx) -> Result<bool, WindowError> {
        let state = self.state.borrow();
        if window.runtime != state.id {
            return Err(WindowError::WrongRuntime);
        }
        if !state.window_is_live(window.key, window.activation, window.owner) {
            return Err(WindowError::Stale);
        }
        Ok(state.focus_visible_in(TreeSlot::Window(window.key)))
    }

    /// 测试助手的 headless 焦点命令：按 label 解析到 Node ID，再走
    /// [`Self::focus_node`]；先对旧目标派发一次 blur，再对新目标派发一次 focus。
    ///
    /// label 只是查找助手，不是元素身份，也不是组件能力：组件用
    /// [`crate::ElementRef::focus`]，宿主与 UIA 用 [`Self::focus_node`]。label
    /// 查找不会在引用失效或重排后作为回退；需要稳定身份时用引用或 Node ID。
    ///
    /// blur/focus 处理器与焦点移动收尾 flush 的失败进入返回的报告；只有调用
    /// 约定错误（查找失败、目标不可聚焦、重入）返回 [`MountError`]。
    pub fn focus(&mut self, label: &str) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "focus target not found",
            "focus target is not focusable",
            Self::focus_node,
        )
    }

    /// 按 Node ID 移动焦点；不可聚焦的目标返回 `WrongKind`，焦点保持不变。
    ///
    /// 焦点移动收尾 flush 的失败（factory、绑定、焦点结算）进入返回的报告，
    /// 不再变成 [`DispatchError::Command`]。
    pub fn focus_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        self.focus_node_with_origin(node, FocusOrigin::Programmatic)
    }

    /// 按 Node ID 与显式输入来源移动焦点（如辅助技术 `SetFocus` 或测试验证）。
    pub fn focus_node_with_origin(
        &mut self,
        node: NodeId,
        origin: FocusOrigin,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            let tree = with_state(|state| state.tree_for_element(element))
                .ok_or(DispatchError::StaleNode(node))?;
            if !with_state(|state| state.is_focusable(element)) {
                return Err(DispatchError::WrongKind {
                    node,
                    operation: NodeOperation::Focus,
                });
            }
            // 焦点移动前的已提交影子：变化的唯一比较基线。刷新已经运行并
            // 失败时 `refresh_tree_once` 仍提交了焦点所在的树，提交之后才
            // 报错也算这次提交；刷新之前的失败（settle/fault）没有新快照。
            let frames = CommittedFrameBaseline::capture();
            let baseline = self.focus_baseline(tree, Some(element));
            let mut report = TurnReport::default();
            // 焦点移动的收尾 flush 失败属于本 turn：handler 已经运行；失败的
            // 刷新仍可能先提交焦点所在的树、再报错。错误留在报告里，不升级
            // 成 `DispatchError::Command` 结束宿主会话。
            let result = self.move_focus(tree, Some(element), origin);
            self.finish_focus_turn(&mut report, result, baseline);
            // 目标已经是焦点时 move_focus 不派发 handler、不移动焦点，但收尾
            // flush 仍可能发布早先失败 turn 保留的帧。changed 取已提交影子
            // 的差异：焦点真的换了，或这次 flush 提交了任何与 turn 开始不同
            // 的已发布呈现。等值对齐（已提交呈现没有变化）保持静默；
            // Stalled 的补发刷新与提交后报错的刷新都由同一份影子覆盖。
            let diff = frames.diff_since(Some(tree));
            if diff.moved {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 按 Node ID 清除焦点：只有该元素仍是当前焦点时才清空，绝不改焦到其他元素。
    ///
    /// 已提交但未持有焦点的元素返回 `Rejected`；迟到的原生 blur 不会命中新的焦点。
    /// blur 处理器与收尾 flush 的失败进入返回的报告，而不是入口错误。
    pub fn blur_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            let tree = with_state(|state| state.tree_for_element(element))
                .ok_or(DispatchError::StaleNode(node))?;
            let focused = with_state(|state| state.focused_in(tree));
            if focused != Some(element) {
                return Err(DispatchError::Rejected {
                    node,
                    operation: NodeOperation::Blur,
                    reason: "node is not focused",
                });
            }
            // 与 `focus_node` 相同：变化与显露都只取焦点移动前后的已提交
            // 影子；提交之后才报错的收尾同样已经发布了焦点。没有移动焦点
            // 的 blur 也可能由收尾 flush 提交早先失败 turn 保留的帧。
            let frames = CommittedFrameBaseline::capture();
            let baseline = self.focus_baseline(tree, None);
            let mut report = TurnReport::default();
            // blur 的 handler 与收尾 flush 失败都进入报告；入口不再把它们
            // 变成命令派发错误。
            let result = self.move_focus(tree, None, FocusOrigin::Programmatic);
            self.finish_focus_turn(&mut report, result, baseline);
            let diff = frames.diff_since(Some(tree));
            if diff.moved {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 清空焦点窗口的焦点；没有当前目标时不派发事件。
    ///
    /// blur 处理器与收尾 flush 的失败进入返回的报告；只有调用约定错误返回
    /// [`MountError`]。
    pub fn blur(&mut self) -> Result<TurnReport, MountError> {
        let _turn = self
            .begin_direct_turn()
            .map_err(|_| MountError::Component(REENTRANT_TURN))?;
        let state = self.state.clone();
        context::install(&state, || {
            let mut report = TurnReport::default();
            let Some(tree) = with_state(|state| state.active_tree_key()) else {
                return Ok(report);
            };
            // 与 `focus_node` 相同：提交之后才报错的刷新同样发布了焦点，
            // 变化与显露都只取已提交影子；没有焦点时收尾 flush 提交的保留
            // 帧同样是呈现变化。
            let frames = CommittedFrameBaseline::capture();
            let baseline = self.focus_baseline(tree, None);
            let result = self.move_focus(tree, None, FocusOrigin::Programmatic);
            self.finish_focus_turn(&mut report, result, baseline);
            let diff = frames.diff_since(Some(tree));
            if diff.moved {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// Tab / 方向键的向前遍历；到末尾后回到第一个可聚焦控件。
    pub fn focus_next(&mut self) -> Result<TurnReport, MountError> {
        self.traverse_focus(true)
    }

    /// Tab / 方向键的向后遍历；到开头后回到最后一个可聚焦控件。
    pub fn focus_previous(&mut self) -> Result<TurnReport, MountError> {
        self.traverse_focus(false)
    }

    /// 在指定窗口内向前遍历焦点；焦点不会越过窗口边界。
    ///
    /// 窗口没有可聚焦控件时什么也不做；原生输入不应因为一个空窗口而报错。
    pub fn focus_next_in(&mut self, window: WindowCtx) -> Result<TurnReport, WindowError> {
        self.traverse_focus_in(window, true)
    }

    /// 在指定窗口内向后遍历焦点；焦点不会越过窗口边界。
    ///
    /// 窗口没有可聚焦控件时什么也不做。
    pub fn focus_previous_in(&mut self, window: WindowCtx) -> Result<TurnReport, WindowError> {
        self.traverse_focus_in(window, false)
    }

    /// 只清除指定窗口的焦点；其他窗口的焦点保持不变。
    ///
    /// blur 处理器与 flush/刷新产生的错误都进入返回的 [`TurnReport::errors`]，
    /// 宿主按可恢复诊断处理；只有调用约定失败（重入、其他 Runtime、已关闭的
    /// 窗口）返回 [`WindowError`]。
    pub fn blur_in(&mut self, window: WindowCtx) -> Result<TurnReport, WindowError> {
        self.blur_in_with_origin(window, FocusOrigin::Programmatic)
    }

    /// 清除指定窗口的焦点并附带本次失焦的来源（例如指针按在空白/禁用区域时为 `Pointer`）。
    pub fn blur_in_with_origin(
        &mut self,
        window: WindowCtx,
        origin: FocusOrigin,
    ) -> Result<TurnReport, WindowError> {
        let _turn = self
            .begin_direct_turn()
            .map_err(|_| WindowError::State(REENTRANT_TURN))?;
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(WindowError::WrongRuntime);
        }
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(WindowError::Stale);
            }
            let tree = TreeSlot::Window(window.key);
            // 与 `blur` 相同：revision 已经提交的失败刷新仍然发布了焦点，
            // 变化与显露都只取已提交影子；没有焦点时收尾 flush 提交的保留
            // 帧同样是呈现变化。
            let frames = CommittedFrameBaseline::capture();
            let baseline = self.focus_baseline(tree, None);
            let mut report = TurnReport::default();
            // fire_blur 暂存的 HandlerFailed/HandlerPanicked 与收尾失败都进入
            // 同一报告；失败的阶段决定 `finish_focus_turn` 是否补一次刷新。
            let result = self.move_focus(tree, None, origin);
            self.finish_focus_turn(&mut report, result, baseline);
            let diff = frames.diff_since(Some(tree));
            if diff.moved {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    pub(super) fn traverse_focus(&mut self, forward: bool) -> Result<TurnReport, MountError> {
        let _turn = self
            .begin_direct_turn()
            .map_err(|_| MountError::Component(REENTRANT_TURN))?;
        let state = self.state.clone();
        context::install(&state, || {
            let tree = with_state(|state| state.active_tree_key())
                .ok_or(MountError::Component("no focusable target"))?;
            self.traverse_focus_for(tree, forward)
        })
    }

    pub(super) fn traverse_focus_in(
        &mut self,
        window: WindowCtx,
        forward: bool,
    ) -> Result<TurnReport, WindowError> {
        let _turn = self
            .begin_direct_turn()
            .map_err(|_| WindowError::State(REENTRANT_TURN))?;
        self.traverse_focus_in_inner(window, forward)
    }

    /// Tab 默认在 Event 阶段复用；重入门禁由外层原语负责。
    pub(super) fn traverse_focus_in_inner(
        &mut self,
        window: WindowCtx,
        forward: bool,
    ) -> Result<TurnReport, WindowError> {
        self.traverse_focus_in_inner_with_flush(window, forward)
            .map(|(report, _)| report)
    }

    /// 与 [`Self::traverse_focus_in_inner`] 相同，并报告焦点移动是否已经
    /// 结束本 turn 的收尾（`finish_focus_turn` 运行了刷新）。
    ///
    /// Tab 默认据此跳过 `route_keydown` 的最终 `finish_turn`：无论收尾成功
    /// 还是失败，刷新已经恰好运行一次；失败的 Show/For 仍带 dirty 标记，
    /// 再收尾只会重跑用户 factory 并把同一个 factory 错误重复记入报告。
    pub(super) fn traverse_focus_in_inner_with_flush(
        &mut self,
        window: WindowCtx,
        forward: bool,
    ) -> Result<(TurnReport, bool), WindowError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(WindowError::WrongRuntime);
        }
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(WindowError::Stale);
            }
            let tree = TreeSlot::Window(window.key);
            if with_state(|state| state.focus_order(tree)).is_empty() {
                // 没有可聚焦控件：默认没有派发焦点事件，也没有运行收尾。
                return Ok((TurnReport::default(), false));
            }
            self.traverse_focus_for_with_flush(tree, forward)
                .map_err(WindowError::Mount)
        })
    }

    pub(super) fn traverse_focus_for(
        &mut self,
        tree: TreeSlot,
        forward: bool,
    ) -> Result<TurnReport, MountError> {
        self.traverse_focus_for_with_flush(tree, forward)
            .map(|(report, _)| report)
    }

    /// 依次聚焦下一个目标并结束 turn；返回值同时报告这次收尾是否运行
    /// （移动焦点总是运行 `finish_focus_turn`）。
    pub(super) fn traverse_focus_for_with_flush(
        &mut self,
        tree: TreeSlot,
        forward: bool,
    ) -> Result<(TurnReport, bool), MountError> {
        let order = with_state(|state| state.focus_order(tree));
        if order.is_empty() {
            return Err(MountError::Component("no focusable target"));
        }
        let current = with_state(|state| state.focused_in(tree))
            .and_then(|focused| order.iter().position(|id| *id == focused));
        let index = match (forward, current) {
            (true, Some(index)) => (index + 1) % order.len(),
            (true, None) => 0,
            (false, Some(0)) => order.len() - 1,
            (false, Some(index)) => index - 1,
            (false, None) => order.len() - 1,
        };
        // 与 `focus_node` 相同：失败刷新在 `refresh_tree_once` 里提交的
        // 焦点仍进入已提交快照；刷新之前的失败没有新帧，不请求显露。
        // 变化与显露都只取焦点移动前后的已提交影子。
        let frames = CommittedFrameBaseline::capture();
        let baseline = self.focus_baseline(tree, Some(order[index]));
        let mut report = TurnReport::default();
        // Tab/方向键的焦点移动同样把收尾失败留在报告里；宿主键盘入口
        // 只把报告错误转成诊断，不再当成 target 失效吞掉。
        let result = self.move_focus(tree, Some(order[index]), FocusOrigin::Keyboard);
        self.finish_focus_turn(&mut report, result, baseline);
        let diff = frames.diff_since(Some(tree));
        // changed 取已提交影子的差异：焦点真的换了，或收尾 flush 发布了
        // 早先失败 turn 保留的帧。只有一个可聚焦控件时目标就是当前焦点，
        // 本身不移动焦点，但等值提交必须保持静默；Stalled 的补发刷新成功
        // 时同样由这次提交置位。
        if diff.moved {
            report.mark_changed();
        }
        report.merge_reveal(diff.reveal);
        Ok((report, true))
    }

    pub(super) fn move_focus(
        &mut self,
        tree: TreeSlot,
        target: Option<usize>,
        origin: FocusOrigin,
    ) -> Result<(), FocusFlushError> {
        if let TreeSlot::Window(key) = tree {
            with_state(|state| state.focused_window = Some(key));
        }
        let current = with_state(|state| state.focused_in(tree));
        let next_visible = match (target, origin) {
            (None, _) => false,
            (Some(_), FocusOrigin::Keyboard | FocusOrigin::Accessibility) => true,
            (Some(_), FocusOrigin::Pointer(_)) => false,
            (Some(_), FocusOrigin::Programmatic) => {
                with_state(|state| state.focus_visible_in(tree))
            }
        };
        with_state(|state| state.set_focus_visible_in(tree, next_visible));
        if current == target {
            return Ok(());
        }
        with_state(|state| {
            state.clear_keyboard_press_in_tree(tree);
            state.phase = Phase::Event;
            state.fault = None;
            state.write_error = None;
        });
        let old_node = current.and_then(|old| {
            with_state(|state| {
                state
                    .element_is_mounted(old)
                    .then(|| state.elements[old].id)
            })
        });
        let new_node = target.map(|slot| with_state(|state| state.elements[slot].id));
        let mut panicked = false;
        if let Some(old) = current {
            with_state(|state| state.set_focused_in(tree, None));
            if with_state(|state| state.element_is_mounted(old)) {
                panicked = self.fire_blur(old, FocusCause::Command, origin, new_node);
                if !panicked {
                    panicked = self.fire_focusout(old, FocusCause::Command, origin, new_node);
                }
            }
        }
        if let Some(target) = target {
            with_state(|state| state.set_focused_in(tree, Some(target)));
            if !panicked {
                panicked = self.fire_focus(target, FocusCause::Command, origin, old_node);
            }
            if !panicked {
                self.fire_focusin(target, FocusCause::Command, origin, old_node);
            }
        }
        with_state(|state| state.phase = Phase::Idle);
        // 与 `finish_command` 相同的两段，但保留失败发生在刷新之前还是之后：
        // 调用方据此决定是否需要补一次收尾 flush。
        if let Err(error) = self.finish_command_without_ui() {
            return Err(FocusFlushError::Stalled(error));
        }
        self.refresh_internal().map_err(FocusFlushError::Refreshed)
    }

    /// 运行 blur 处理器；`Err`/panic 暂存进当前 turn，返回是否 panic。
    ///
    /// 焦点结算发生在 flush 内，没有独立报告可写，因此结果由外层 turn 的
    /// `finish_turn*` 统一并入 `TurnReport.errors`。
    pub(super) fn fire_blur(
        &mut self,
        element: usize,
        cause: FocusCause,
        origin: FocusOrigin,
        related_target: Option<NodeId>,
    ) -> bool {
        let Some((id, mut event)) =
            with_state(|state| state.take_element_event(element, EventKind::Blur))
        else {
            return false;
        };
        let node = with_state(|state| state.elements[element].id);
        let mut payload = BlurEvent::with_origin_and_related(node, cause, origin, related_target);
        let outcome = if self.charge_handler() {
            Ok(HandlerOutcome::Ok)
        } else {
            catch_panic(|| match &mut event {
                Event::Blur(handler) => handler(&mut payload),
                _ => HandlerOutcome::Ok,
            })
        };
        with_state(|state| state.put_event(id, event));
        self.record_pending_handler(outcome)
    }

    /// 沿祖先链冒泡派发 `on:focusout`。
    pub(super) fn fire_focusout(
        &mut self,
        element: usize,
        cause: FocusCause,
        origin: FocusOrigin,
        related_target: Option<NodeId>,
    ) -> bool {
        let (target_node, path) = with_state(|state| {
            if !state.element_is_mounted(element) {
                return (None, Vec::new());
            }
            let node = state.elements[element].id;
            let mut path = state.element_path(element);
            path.reverse();
            (Some(node), path)
        });
        let Some(target_node) = target_node else {
            return false;
        };
        let mut payload =
            BlurEvent::with_origin_and_related(target_node, cause, origin, related_target);
        for slot in path {
            let Some((id, mut event)) = with_state(|state| {
                state
                    .element_is_mounted(slot)
                    .then(|| state.take_element_event(slot, EventKind::FocusOut))
                    .flatten()
            }) else {
                continue;
            };
            let current_node = with_state(|state| state.elements[slot].id);
            payload.set_current_target(current_node);
            let outcome = if self.charge_handler() {
                Ok(HandlerOutcome::Ok)
            } else {
                catch_panic(|| match &mut event {
                    Event::FocusOut(handler) => handler(&mut payload),
                    _ => HandlerOutcome::Ok,
                })
            };
            with_state(|state| state.put_event(id, event));
            if self.record_pending_handler(outcome) {
                return true;
            }
            if payload.is_consumed() {
                break;
            }
        }
        false
    }

    pub(super) fn fire_focus(
        &mut self,
        element: usize,
        cause: FocusCause,
        origin: FocusOrigin,
        related_target: Option<NodeId>,
    ) -> bool {
        let Some((id, mut event)) =
            with_state(|state| state.take_element_event(element, EventKind::Focus))
        else {
            return false;
        };
        let node = with_state(|state| state.elements[element].id);
        let mut payload = FocusEvent::with_origin_and_related(node, cause, origin, related_target);
        let outcome = if self.charge_handler() {
            Ok(HandlerOutcome::Ok)
        } else {
            catch_panic(|| match &mut event {
                Event::Focus(handler) => handler(&mut payload),
                _ => HandlerOutcome::Ok,
            })
        };
        with_state(|state| state.put_event(id, event));
        self.record_pending_handler(outcome)
    }

    /// 沿祖先链冒泡派发 `on:focusin`。
    pub(super) fn fire_focusin(
        &mut self,
        element: usize,
        cause: FocusCause,
        origin: FocusOrigin,
        related_target: Option<NodeId>,
    ) -> bool {
        let (target_node, path) = with_state(|state| {
            if !state.element_is_mounted(element) {
                return (None, Vec::new());
            }
            let node = state.elements[element].id;
            let mut path = state.element_path(element);
            path.reverse();
            (Some(node), path)
        });
        let Some(target_node) = target_node else {
            return false;
        };
        let mut payload =
            FocusEvent::with_origin_and_related(target_node, cause, origin, related_target);
        for slot in path {
            let Some((id, mut event)) = with_state(|state| {
                state
                    .element_is_mounted(slot)
                    .then(|| state.take_element_event(slot, EventKind::FocusIn))
                    .flatten()
            }) else {
                continue;
            };
            let current_node = with_state(|state| state.elements[slot].id);
            payload.set_current_target(current_node);
            let outcome = if self.charge_handler() {
                Ok(HandlerOutcome::Ok)
            } else {
                catch_panic(|| match &mut event {
                    Event::FocusIn(handler) => handler(&mut payload),
                    _ => HandlerOutcome::Ok,
                })
            };
            with_state(|state| state.put_event(id, event));
            if self.record_pending_handler(outcome) {
                return true;
            }
            if payload.is_consumed() {
                break;
            }
        }
        false
    }

    /// 用一次焦点移动的收尾结果结束本 turn。
    ///
    /// - `Ok`：焦点移动自己的 flush 已经发布了树；这里只做普通收尾。
    /// - [`FocusFlushError::Stalled`]：先把刷新前取走的 fault/write 记入报告，
    ///   再补上尚未运行的那次刷新；补发的刷新成功提交 revision 才算发布。
    /// - [`FocusFlushError::Refreshed`] 的 flush 已经失败并结束了本轮刷新；
    ///   失败的 Show/For 仍带 dirty 标记，再 flush 只会重跑用户 factory 并把
    ///   同一个错误重复记入报告。这里只结算本 turn 暂存的处理器错误、其余树
    ///   的失败与排队 Intent，保证公开入口返回 `Ok(TurnReport)` 时错误已经
    ///   就位，宿主按可恢复诊断处理。
    ///
    /// 调用方不能从这个结果推断“有没有新帧”：失败的刷新同样可能先在
    /// [`Self::refresh_tree_once`] 里提交 revision、后报错。`changed` 与
    /// `reveal` 按调用方在移动前后取到的已提交影子
    /// （[`CommittedFrameBaseline`]）判定，不只看焦点身份：收尾 flush 发布
    /// 早先失败 turn 保留的帧同样是呈现变化。
    ///
    /// 失败刷新写回 `State` 的次要 typed 失败不再留给下一次无关 turn：本
    /// turn 是它们的归属，在这里并入报告（见
    /// [`Self::report_residual_flush_errors`]）。
    ///
    /// 收尾完成后用 `baseline` 检查这次移动是否真的提交：没有提交的焦点
    /// 移动只存在于本地状态，必须回到移动前（见
    /// [`Self::restore_unpublished_focus`]）。
    pub(super) fn finish_focus_turn(
        &mut self,
        report: &mut TurnReport,
        result: Result<(), FocusFlushError>,
        baseline: FocusBaseline,
    ) {
        match result {
            Ok(()) => {
                self.finish_focus_turn_plain(report);
            }
            Err(FocusFlushError::Stalled(error)) => {
                report.push_error(turn_error_from_mount(error));
                self.finish_focus_turn_plain(report);
            }
            Err(FocusFlushError::Refreshed(error)) => {
                report.push_error(turn_error_from_mount(error));
                self.report_residual_flush_errors(report);
                self.drain_turn_state(report);
                self.drain_queued_intents(report);
            }
        }
        self.restore_unpublished_focus(baseline);
    }

    /// 在焦点移动之前取基线；与 [`Self::restore_unpublished_focus`] 配对。
    pub(super) fn focus_baseline(&self, tree: TreeSlot, target: Option<usize>) -> FocusBaseline {
        let focused = with_state(|state| state.focused_in(tree));
        FocusBaseline {
            tree,
            focused,
            window: with_state(|state| state.focused_window),
            revision: self.tree_revision(tree),
            moved: focused != target,
            dirty: with_state(|state| state.tree_dirty_baseline_for(tree)),
        }
    }

    /// 收尾没有提交这棵树的新 revision 时，把本地焦点恢复到移动前。
    ///
    /// 失败的刷新不会发布焦点：本地焦点若留在目标上，下一次焦点命令会
    /// early-return，之后才提交的那一帧既没有 `changed` 也没有 `reveal`。
    /// `Stalled` 之后补发的刷新、以及“先提交后报错”的刷新都推进 revision，
    /// 属于已发布，不在这里回滚。未改变树内焦点的命令（目标已经是当前
    /// 焦点）只切换活动窗口，不提交 revision，也不回滚窗口激活。恢复只改
    /// 本地状态并标脏，不派发焦点事件。
    pub(super) fn restore_unpublished_focus(&mut self, baseline: FocusBaseline) {
        if !baseline.moved || self.tree_revision(baseline.tree) != baseline.revision {
            return;
        }
        with_state(|state| {
            state.set_focused_in(baseline.tree, baseline.focused);
            state.focused_window = baseline.window;
            // set_focused_in 会重新标脏；本地焦点已经回到已提交帧，树级
            // 标记也回到移动之前，下一次普通收尾不会再提交这棵等值的树。
            state.restore_tree_dirty(baseline.dirty);
        });
    }

    /// 失败刷新之后的普通收尾：`finish_command`、错误并入报告、结束 turn
    /// 归属与排队 Intent。
    ///
    /// 与 [`Self::finish_turn_plain`] 的差别只在错误路径：刷新失败时先把
    /// 写回 `State` 的次要 typed 失败并进同一报告，再结束 turn。这里不返回
    /// 提交结果：调用方（焦点/blur/遍历入口）用移动前后的已提交影子判定
    /// changed，提交后才报错的刷新也算提交，收尾 flush 发布的保留帧同样
    /// 计入。
    pub(super) fn finish_focus_turn_plain(&mut self, report: &mut TurnReport) {
        let finish = self.finish_command_changed();
        if let Some(error) = finish.error {
            report.push_error(turn_error_from_mount(error));
            self.report_residual_flush_errors(report);
        }
        self.drain_turn_state(report);
        self.drain_queued_intents(report);
    }
}

pub(super) fn focus_replacement(
    state: &State,
    before: &[(usize, NodeId)],
    after: &[usize],
    old: usize,
    old_id: NodeId,
    tag: Option<&'static str>,
) -> Option<usize> {
    let index = before
        .iter()
        .position(|(slot, id)| *slot == old && *id == old_id)?;
    let tag = tag?;
    let live: BTreeSet<usize> = after.iter().copied().collect();
    // 候选必须仍是刷新前的同一身份；复用槽位上的新控件不能返场接任。
    let current =
        |(slot, id): &(usize, NodeId)| live.contains(slot) && state.element_is_current(*slot, *id);
    let same_tag =
        |candidate: &(usize, NodeId)| current(candidate) && state.element_tag(candidate.0) == tag;
    before[index + 1..]
        .iter()
        .find(|candidate| same_tag(candidate))
        .map(|(slot, _)| *slot)
        .or_else(|| {
            before[..index]
                .iter()
                .rev()
                .find(|candidate| same_tag(candidate))
                .map(|(slot, _)| *slot)
        })
        .or_else(|| {
            before[index + 1..]
                .iter()
                .find(|candidate| current(candidate))
                .map(|(slot, _)| *slot)
        })
        .or_else(|| {
            before[..index]
                .iter()
                .rev()
                .find(|candidate| current(candidate))
                .map(|(slot, _)| *slot)
        })
}
