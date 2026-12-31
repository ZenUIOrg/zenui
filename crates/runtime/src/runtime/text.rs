//! runtime `text` 子模块。
//!
//! 文本层：文本编辑状态、选择/组合/IME 状态、文本输入应用与编辑模型变更。

use super::input::*;
use super::turn::*;
use super::*;

impl State {
    /// 追加一条文本编辑谱系事件；超出测试序列所需的长度后丢弃最旧记录。
    pub(super) fn push_text_trace(&mut self, event: TextTrace) {
        self.text_trace.push_back(event);
        while self.text_trace.len() > TEXT_TRACE_EVENTS {
            self.text_trace.pop_front();
        }
    }

    /// 把编辑器文本推进到派发值并记录这次本地编辑。
    ///
    /// 派发快照在这里取：先落实本 turn 尚未应用的处理器写尝试，再读
    /// `value` 绑定的写入代数。Signal 在处理器内同步推进写入代数；通用行
    /// 的提交原本要等 flush 的 step 0，`on:keydown` 处理器先更新同一行时，
    /// 尝试会落在快照之后，Backspace/Delete 默认编辑会被误判为“处理器
    /// 写过”而结算回已提交值。
    pub(super) fn dispatch_text_edit(&mut self, element: usize, value: &str) {
        self.apply_dispatch_attempts();
        let epoch = self.element_value_epoch(element);
        let turn = self.current_turn_epoch();
        let trace = {
            let LocalState::TextInput(editor) = self.element_local_mut(element) else {
                unreachable!("dispatch requires a mounted text input");
            };
            editor.dispatch(value, epoch, turn)
        };
        self.push_text_trace(trace);
        self.mark_element_changed(element);
        self.mark_element_value_dirty(element);
    }

    /// 在文本编辑派发之前落实本 turn 的处理器写尝试。
    ///
    /// Signal 的写入代数在处理器内同步推进，派发快照因此天然包含处理器
    /// 已经完成的写入；通用行 Store 的提交先进入 [`PendingChanges`]，原本
    /// 只在 flush 的 step 0 推进尝试代数。派发前按 step 0 的相同规则落实
    /// 同一 turn、非 flush 产生的尝试，快照因此包含编辑之前完成的写入；
    /// `on:input` 等派发之后的写入仍由 step 0 推进，继续结算这次编辑。
    ///
    /// 每份 `Commit::updated` 等值尝试只落实一次：切片立即清空，同一 turn
    /// 后续的派发、同一次 flush 的 step 0 与失败 flush 的重试都不会再应用
    /// 它。一个 turn 至多派发一次文本编辑：处理器内再次派发的编辑进入 FIFO
    /// 队列，由 `drain_queued_intents` 在开始的新 turn 中派发，因此“派发
    /// 之前落实”对每个 turn 只有一次。`!in_flush` 是防御：flush 内产生的
    /// 写入不是处理器对文本编辑的响应，但现有公开入口不会在 flush 内再次
    /// 派发编辑，测试无法单独固定。
    pub(super) fn apply_dispatch_attempts(&mut self) {
        let pending = Rc::clone(&self.pending);
        let mut pending = pending.borrow_mut();
        let current_turn = pending.turn;
        let todo_store = self.todo_store_id();
        for (store, _changes, updated, entry_turn, in_flush) in pending.entries_mut() {
            if Some(store) == todo_store {
                // Todo 的别名尝试在 `finish_transaction` 中同步记录。
                updated.clear();
                continue;
            }
            if entry_turn == current_turn && !in_flush {
                self.note_row_write_attempts(store, updated);
            }
            updated.clear();
        }
    }

    pub(super) fn set_text_input_caret(&mut self, target: &FindTarget, offset: usize) -> bool {
        let Some(element) = self.find_element(target) else {
            return false;
        };
        if !self.element_accepts_input(element) {
            return false;
        }
        let LocalState::TextInput(editor) = self.element_local_mut(element) else {
            return false;
        };
        if editor.is_composing() {
            return false;
        }
        let changed = editor.caret != offset
            || editor.anchor != offset
            || editor.selection != Some((offset, offset));
        editor.caret = offset;
        editor.anchor = offset;
        editor.selection = Some((offset, offset));
        if changed {
            self.mark_element_changed(element);
            if let Some(key) = self.tree_for_element(element) {
                self.commit_tree_revision(key);
            }
        }
        true
    }
}

/// 读取仍挂载输入的组合帧；目标已卸载或没有组合时返回 `None`。
pub(super) fn composition_baseline(
    state: &State,
    node: NodeId,
    element: usize,
) -> Option<CompositionBaseline> {
    if !state.element_is_current(element, node) {
        return None;
    }
    let LocalState::TextInput(editor) = state.element_local(element) else {
        return None;
    };
    Some(CompositionBaseline {
        value: editor.value.clone(),
        caret: editor.caret,
        anchor: editor.anchor,
        selection: editor.selection,
        composition: editor.composition.clone()?,
        // 基线在 commit_composition 派发任何编辑之前取：恢复时把
        // `dispatch_text_edit` 标脏的树一起还原。
        dirty: state.tree_dirty_baseline(element),
    })
}

/// 收尾没有提交时把未发布的组合终态恢复到 turn 前。
///
/// `commit_composition` 在派发处理器之前就取走了 preedit；刷新之前失败的
/// 收尾不会运行值阶段，保留移除后的本地帧会让下一次 turn 的基线（preedit
/// 与 caret）说谎。只作用于同一个仍挂载的输入。
pub(super) fn restore_composition_baseline(
    state: &mut State,
    node: NodeId,
    element: usize,
    baseline: &CompositionBaseline,
) {
    if !state.element_is_current(element, node) {
        return;
    }
    if let LocalState::TextInput(editor) = state.element_local_mut(element) {
        editor.restore_dispatch(&TextSnapshot {
            value: baseline.value.clone(),
            caret: baseline.caret,
            anchor: baseline.anchor,
            selection: baseline.selection,
        });
        editor.composition = Some(baseline.composition.clone());
    }
    state.restore_tree_dirty(baseline.dirty);
}

/// 收尾没有提交时，把未发布的本地编辑恢复到 turn 前的帧。
///
/// 失败的刷新没有运行值阶段，受控绑定也不会重新对齐；保留未结算的本地
/// 值会让下一次 turn 的基线（值、caret）说谎。只作用于同一个仍挂载的输入。
/// 本地帧恢复后树与 turn 前相同，`dirty` 一并回滚，下一次 `finish_turn`
/// 不会提交这棵等值的树。
pub(super) fn restore_text_frame(
    state: &mut State,
    node: NodeId,
    element: usize,
    snapshot: &TextSnapshot,
    dirty: TreeDirtyBaseline,
) {
    if !state.element_is_current(element, node) {
        return;
    }
    if let LocalState::TextInput(editor) = state.element_local_mut(element) {
        editor.restore_dispatch(snapshot);
    }
    state.restore_tree_dirty(dirty);
}

/// 收尾没有提交时把 caret 默认的本地移动恢复到默认之前。
///
/// 未发布的 caret 移动只存在于本地状态；留在那里会让下一次 turn 的
/// 基线说谎，回到已提交位置的往返会被当成一次新的呈现变化与显露。
/// 与文本/组合恢复一样先按 NodeId 校验槽位仍属于原元素，再把默认动作
/// 标脏的树恢复到默认之前。
pub(super) fn restore_caret_frame(state: &mut State, baseline: &CaretBaseline) {
    if !state.element_is_current(baseline.element, baseline.node) {
        return;
    }
    if let LocalState::TextInput(editor) = state.element_local_mut(baseline.element) {
        editor.caret = baseline.caret;
        editor.anchor = baseline.anchor;
        editor.selection = baseline.selection;
        editor.clamp_offsets();
    }
    state.restore_tree_dirty(baseline.dirty);
}

/// 文本输入是否有只读的 `value` 绑定。
///
/// panic 回滚时受控输入由绑定还原（本地临时文本随收尾丢弃），未绑定输入
/// 没有模型可回滚，已提交的输入文本必须保留。`value={once(...)}` 也在
/// 文本绑定表里，算这里的有值绑定：panic 回滚恢复 turn 前帧，随后的收尾
/// 把编辑器对齐到 `once` 的字面值，已输入但未提交的文本会被替换成字面值。
pub(super) fn text_input_has_value_binding(state: &State, element: usize) -> bool {
    let Some(table) = state.element_binding_table(element) else {
        return false;
    };
    state.element_attrs(element).iter().any(|attr| {
        attr.name == "value" && attr.binding.is_some_and(|binding| table.is_text(binding))
    })
}

impl Runtime {
    /// label 助手的整体值替换；视为外部替换并清空该输入的撤销/重做历史。
    ///
    /// 它仍然派发一次 `on:input`，应用模型保持值的权威；handler 错误与 panic
    /// 进入返回的 turn 报告。`changed`/`reveal` 只与 turn 开始时的已提交
    /// 影子比较：绑定丢弃的替换、被对齐回已提交帧的保留本地状态与整体
    /// 替换（包括等值替换）移动的已提交 caret 都由这次提交的帧差判定。
    /// 收尾在刷新之前失败时替换从未发布，本地帧回到 turn 前值。
    pub fn input(&mut self, label: &str, value: &str) -> Result<TurnReport, MountError> {
        let _turn = self
            .begin_direct_turn()
            .map_err(|_| MountError::Component(REENTRANT_TURN))?;
        let target = FindTarget::Label(label.to_owned());
        let state = self.state.clone();
        context::install(&state, || {
            let Some(element) = with_state(|state| state.find_element(&target)) else {
                return Err(MountError::Component("input target not found"));
            };
            if !with_state(|state| state.element_is_visible(element)) {
                return Err(MountError::Component(HIDDEN_TARGET));
            }
            if !with_state(|state| state.element_accepts_input(element)) {
                return Err(MountError::Component(SUSPENDED_TARGET));
            }
            if with_state(|state| state.element_local(element).is_composing()) {
                return Err(MountError::Component("text input is composing"));
            }
            let tree = with_state(|state| state.tree_for_element(element));
            // 收尾 flush 可能发布别的输入早先失败的 turn 保留的帧；turn 开始
            // 时的已提交影子才是宿主看到的上一次提交。
            let frames = CommittedFrameBaseline::capture();
            // 外部整体替换先写本地值；受控绑定可能在收尾里把它对齐回原值。
            // turn 前的本地帧只用于未提交收尾的恢复（值、caret、anchor 与
            // selection），不是 changed/reveal 的比较基线。
            let before = with_state(|state| match state.element_local(element) {
                LocalState::TextInput(editor) => Some(TextSnapshot {
                    value: editor.value.clone(),
                    caret: editor.caret,
                    anchor: editor.anchor,
                    selection: editor.selection,
                }),
                LocalState::Checkbox { .. } | LocalState::None => None,
            });
            // `update_local` 会标脏树；失败的收尾恢复本地帧时一并回滚。
            let dirty = with_state(|state| state.tree_dirty_baseline(element));
            let Some((event_id, event)) =
                with_state(|state| state.take_element_event(element, EventKind::Input))
            else {
                return Err(MountError::Component("input target not found"));
            };
            // 事件槽与 Event 阶段必须在 handler panic 时也恢复；guard 只
            // 兜住没有走到 Idle 收尾的出口。
            let _phase = self.enter_event_phase();
            with_state(|state| {
                if let LocalState::TextInput(editor) = state.element_local_mut(element) {
                    editor.history.clear();
                }
                state.update_local(element, LocalUpdate::Input(value.to_owned()));
            });
            let node = with_state(|state| state.elements[element].id);
            let mut input = InputEvent::new(EventSource::Accessibility, node, value.to_owned());
            let writes_before = with_state(State::write_witness);
            let outcome = invoke_input_event(event_id, event, &mut input);
            let mut report = TurnReport::default();
            let panicked = record_handler_outcome(outcome, &mut report);
            report.set_outcome(input.is_consumed(), input.prevents_default());
            with_state(|state| state.phase = Phase::Idle);
            // 处理器写入证据在收尾 flush 之后比较：memo 链的后续跳在 flush
            // 里重算，提前比较会漏掉它们。
            let restore_failed = |before: &Option<TextSnapshot>| {
                if let Some(before) = before {
                    with_state(|state| restore_text_frame(state, node, element, before, dirty));
                }
            };
            if panicked {
                // handler panic 不取消 flush：第一棵失败树与其余树一样进入
                // 本 turn 的报告，不能把首错丢在 `finish_command` 的返回值里。
                // 整体替换不会被 handler panic 撤销；changed/reveal 跟随
                // 实际提交，而不是收尾是否报错。
                let finish = self.finish_command_changed();
                if let Some(error) = finish.error {
                    report.push_error(turn_error_from_mount(error));
                }
                if !finish.committed {
                    // 刷新之前失败：替换从未发布。恢复 turn 前的帧，下一次
                    // turn 的基线不会被未发布的本地值污染。
                    restore_failed(&before);
                }
                self.drain_turn_state(&mut report);
                let committed = finish.committed;
                let handler_wrote = with_state(State::write_witness) != writes_before;
                let diff = frames.diff_since(tree);
                // 已提交影子是唯一的变化证据；处理器写入只是等值提交的
                // 补充证据。reveal 只取已提交帧。
                if diff.moved || (committed && handler_wrote) {
                    report.mark_changed();
                }
                report.merge_reveal(diff.reveal);
                // 处理器内排队的 Intent 在 changed/reveal 证据取样之后按
                // FIFO 执行：嵌套 turn 自己的写入与提交不冒充本次替换的
                // 变化证据。
                self.drain_queued_intents(&mut report);
                return Ok(report);
            }
            // 只有收尾提交了新 revision，且已提交影子不同于 turn 开始，
            // 或处理器写入了已挂载的可见状态，才是呈现变化。绑定丢弃的
            // 替换与对齐回已提交帧的保留本地状态都保持静默。
            let committed = self.finish_turn_committed(&mut report);
            if !committed {
                restore_failed(&before);
            }
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 在 caret/selection 处插入文本；一次编辑恰好派发一次 `on:input`。
    ///
    /// 连续的单字符插入合并为一个有界撤销步（ADR-0014）；多字符插入结束当前步。
    pub fn insert_text_node(
        &mut self,
        node: NodeId,
        text: &str,
    ) -> Result<TurnReport, DispatchError> {
        self.type_text_node(node, text)
    }

    /// 宿主可打印字符默认：执行一次插入编辑与一次 `on:input`，返回 turn 报告。
    ///
    /// 不形成 `Input` intent；headless 与 Win32 宿主共用这条路径。handler 的
    /// `Err` 或 panic 进入报告：`Err` 保留已提交的编辑，panic 撤销尚未结算的
    /// 本地编辑，并保持事件槽可复用。
    pub fn type_text_node(
        &mut self,
        node: NodeId,
        text: &str,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            self.apply_text_edit(
                node,
                element,
                NodeOperation::InsertText,
                Edit::Insert(text),
                EventSource::Keyboard,
                true,
            )
            .map(|(report, _)| report)
        })
    }

    /// 整体替换文本输入的已提交值；一次编辑、一次 `on:input`，caret 到末尾。
    ///
    /// 与 `input` 的外部替换语义不同，这次替换保留既有撤销/重做历史，并作为
    /// 一条新的撤销记录；新值与当前值相同时是静默无操作。组合中、禁用或
    /// 非文本输入的目标被拒绝。
    pub fn replace_text_node(
        &mut self,
        node: NodeId,
        value: &str,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            self.apply_text_edit(
                node,
                element,
                NodeOperation::SetValue,
                Edit::Replace(value),
                EventSource::Accessibility,
                true,
            )
            .map(|(report, _)| report)
        })
    }

    /// 删除 selection，或 caret 前一个字符；没有可删除内容时是不派发事件的无操作。
    pub fn backspace_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        self.backspace_node_inner(node, true, None)
            .map(|(report, _)| report)
    }

    /// Backspace 默认在 Event 阶段复用；重入门禁由外层原语负责。只有公开
    /// 原语在收尾后 drain 排队 Intent，routed keydown 的默认把 drain 留给
    /// 外层 keydown turn。返回值附带本次编辑是否已经运行 turn 收尾。
    ///
    /// `word` 是宿主算好的词级删除区间；有非空 selection 时仍先删除选区，
    /// 没有区间时按一个 grapheme 删除。
    pub(super) fn backspace_node_inner(
        &mut self,
        node: NodeId,
        drain_intents: bool,
        word: Option<(usize, usize)>,
    ) -> Result<(TurnReport, bool), DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            let edit = with_state(|state| word_delete_edit(state.element_local(element), word))
                .unwrap_or(Edit::Backspace);
            self.apply_text_edit(
                node,
                element,
                NodeOperation::Backspace,
                edit,
                EventSource::Keyboard,
                drain_intents,
            )
        })
    }

    /// 删除 selection，或 caret 后一个字符；没有可删除内容时是不派发事件的无操作。
    pub fn delete_forward_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        self.delete_forward_node_inner(node, true, None)
            .map(|(report, _)| report)
    }

    /// Delete 默认在 Event 阶段复用；重入门禁由外层原语负责。只有公开
    /// 原语在收尾后 drain 排队 Intent，routed keydown 的默认把 drain 留给
    /// 外层 keydown turn。返回值附带本次编辑是否已经运行 turn 收尾。
    ///
    /// `word` 是宿主算好的词级删除区间；有非空 selection 时仍先删除选区。
    pub(super) fn delete_forward_node_inner(
        &mut self,
        node: NodeId,
        drain_intents: bool,
        word: Option<(usize, usize)>,
    ) -> Result<(TurnReport, bool), DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            let edit = with_state(|state| word_delete_edit(state.element_local(element), word))
                .unwrap_or(Edit::DeleteForward);
            self.apply_text_edit(
                node,
                element,
                NodeOperation::DeleteForward,
                edit,
                EventSource::Keyboard,
                drain_intents,
            )
        })
    }

    /// 设置折叠 caret；偏移按字符夹取到当前值，不派发事件。
    pub fn set_caret_node(
        &mut self,
        node: NodeId,
        offset: usize,
    ) -> Result<TurnReport, DispatchError> {
        self.place_selection(node, NodeOperation::SetCaret, Movement::Caret(offset))
    }

    /// 设置 selection；起点终点按字符夹取并归一化，不派发事件。
    pub fn set_selection_node(
        &mut self,
        node: NodeId,
        start: usize,
        end: usize,
    ) -> Result<TurnReport, DispatchError> {
        self.place_selection(
            node,
            NodeOperation::SetSelection,
            Movement::Selection(start, end),
        )
    }

    /// 选中全部文本；caret 停在末尾，不派发事件。
    pub fn select_all_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        self.place_selection(node, NodeOperation::SelectAll, Movement::SelectAll)
    }

    pub(super) fn place_selection(
        &mut self,
        node: NodeId,
        operation: NodeOperation,
        movement: Movement,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let mut state = self.state.borrow_mut();
        let element = state.element_for_node(node)?;
        state.require_selectable_text_input(node, element, operation)?;
        let key = state.tree_for_element(element);
        let reveal_before = key.map(|key| state.reveal_probe(key));
        let length = text_length(state.element_local(element));
        let (anchor, focus) = match movement {
            Movement::Caret(offset) => {
                let offset = offset.min(length);
                (offset, offset)
            }
            Movement::Selection(anchor, focus) => (anchor.min(length), focus.min(length)),
            Movement::SelectAll => (0, length),
        };
        let selection = Some((anchor.min(focus), anchor.max(focus)));
        let changed = {
            let LocalState::TextInput(editor) = state.element_local(element) else {
                unreachable!("require_editable_text_input validated the input");
            };
            // 折叠选择的 `None` 与 `Some((c, c))` 是同一位置：已提交文本帧
            // （`TextFrame`）也这样归一化，按位置比较才不会把编码差异当成变化。
            let stored = editor.selection.filter(|(start, end)| start != end);
            let placed = selection.filter(|(start, end)| start != end);
            editor.caret != focus || editor.anchor != anchor || stored != placed
        };
        // 等位重复写入不改本地帧：否则未提交的 selection 编码会在之后任何
        // 一次同树提交重建快照时随它发布，成为本 turn 没有报告过的变化。
        if changed {
            set_local_selection(state.element_local_mut(element), anchor, focus);
        }
        if let LocalState::TextInput(editor) = state.element_local_mut(element) {
            editor.history.break_run();
        }
        // 直接 selection 原语不经过 refresh；只有编辑位置真的变化、且这次
        // 提交推进了 revision，宿主可见的文本帧才变了。等位重复写入不提交，
        // 也不报告变化。
        let mut report = TurnReport::default();
        if changed {
            state.mark_element_changed(element);
            if key.is_some_and(|key| state.commit_tree_revision(key)) {
                report.mark_changed();
            }
        }
        if let (Some(key), Some(before)) = (key, reveal_before) {
            let after = state.reveal_probe(key);
            report.set_reveal(RevealProbe::diff(&before, &after));
        }
        let has_sel_handler = changed && state.has_event(element, EventKind::SelectionChange);
        drop(state);
        if has_sel_handler {
            let state = self.state.clone();
            context::install(&state, || {
                let _phase = self.enter_event_phase();
                self.fire_selection_change_slot(element, &mut report);
                with_state(|state| state.phase = Phase::Idle);
                if self.finish_turn_committed(&mut report) {
                    report.mark_changed();
                }
            });
        }
        Ok(report)
    }

    /// `drain_intents` 由公开编辑入口设置：routed keydown 的 Backspace/
    /// Delete 默认复用本函数，但外层 keydown turn 会在自己的收尾里 drain，
    /// 这里不能提前执行排队 Intent。
    ///
    /// 返回值附带本次调用是否已经运行了 turn 收尾（刷新）：无操作归约只
    /// 结算 turn 状态、不刷新；其余路径都在这里恰好收尾一次。routed keydown
    /// 的默认据此跳过自己的收尾，避免对失败的 factory 再跑一遍。
    pub(super) fn apply_text_edit(
        &mut self,
        node: NodeId,
        element: usize,
        operation: NodeOperation,
        edit: Edit<'_>,
        source: EventSource,
        drain_intents: bool,
    ) -> Result<(TurnReport, bool), DispatchError> {
        with_state(|state| state.require_editable_text_input(node, element, operation))?;
        let tree = with_state(|state| state.tree_for_element(element));
        // 收尾 flush 可能发布早先失败 turn 保留的帧：受控输入把编辑写回
        // 原值、等值替换丢弃时，本元素的完整帧可能不变，但同一棵树（或
        // 另一棵树）的保留帧会在这份 flush 里进入呈现。turn 开始时的已
        // 提交影子才是宿主看到的上一次提交，也是 changed/reveal 的唯一
        // 比较基线；本地 turn 前帧只用于未提交收尾的恢复。
        let frames = CommittedFrameBaseline::capture();
        let (before, caret, selection, config) = with_state(|state| {
            let LocalState::TextInput(editor) = state.element_local(element) else {
                unreachable!("require_editable_text_input validated the input");
            };
            let before = TextSnapshot {
                value: editor.value.clone(),
                caret: editor.caret,
                anchor: editor.anchor,
                selection: editor.selection,
            };
            (before, editor.caret, editor.selection, editor.config)
        });
        // `dispatch_text_edit` 会标脏树与值节点；恢复本地帧的路径把树级
        // 标记一并回滚，值节点留给值阶段对账。
        let dirty = with_state(|state| state.tree_dirty_baseline(element));
        let kind = match edit {
            Edit::Insert(text) => {
                let mut scalars = text.chars();
                match (scalars.next(), scalars.next()) {
                    (Some(scalar), None) => EditKind::Typing(scalar),
                    _ => EditKind::Boundary,
                }
            }
            Edit::Replace(_) | Edit::Backspace | Edit::DeleteForward | Edit::DeleteRange(_, _) => {
                EditKind::Boundary
            }
        };
        let Some(outcome) = text_edit::apply(&before.value, caret, selection, edit, config) else {
            // 归约器判定为无操作：本地帧与已提交帧都不动，不请求显露。
            let mut report = TurnReport::default();
            self.drain_turn_state(&mut report);
            if drain_intents {
                self.drain_queued_intents(&mut report);
            }
            // 归约器没有可编辑内容：没有运行刷新，外层 turn 仍要收尾。
            return Ok((report, false));
        };
        if let Some((before_id, before_event)) =
            with_state(|state| state.take_element_event(element, EventKind::BeforeInput))
        {
            let (input_type, data) = match edit {
                Edit::Insert(text) => ("insertText", Some(text.to_owned())),
                Edit::Replace(text) => ("insertReplacementText", Some(text.to_owned())),
                Edit::Backspace => ("deleteContentBackward", None),
                Edit::DeleteForward => ("deleteContentForward", None),
                Edit::DeleteRange(_, _) => ("deleteByCut", None),
            };
            let mut before_payload = BeforeInputEvent::new(source, node, input_type, data);
            let mut report = TurnReport::default();
            let writes_before = with_state(State::write_witness);
            let _phase = self.enter_event_phase();
            let before_outcome =
                invoke_before_input_event(before_id, before_event, &mut before_payload);
            let stopped = record_handler_stop(before_outcome, &mut report)
                || before_payload.is_consumed()
                || before_payload.prevents_default()
                || self.turn_budget_exceeded();
            if stopped {
                report.set_outcome(
                    before_payload.is_consumed(),
                    before_payload.prevents_default(),
                );
                with_state(|state| state.phase = Phase::Idle);
                let committed = self.finish_turn_committed(&mut report);
                let handler_wrote = with_state(State::write_witness) != writes_before;
                let diff = frames.diff_since(tree);
                if diff.moved || (committed && handler_wrote) {
                    report.mark_changed();
                }
                report.merge_reveal(diff.reveal);
                if drain_intents {
                    self.drain_queued_intents(&mut report);
                }
                return Ok((report, true));
            }
            with_state(|state| state.phase = Phase::Idle);
        }
        let text_edit::EditOutcome {
            value: new_value,
            caret: next_caret,
        } = outcome;
        let (event_id, event) = self.take_node_event(node, element, EventKind::Input, operation)?;
        with_state(|state| {
            if let LocalState::TextInput(editor) = state.element_local_mut(element) {
                editor.caret = next_caret;
                editor.anchor = next_caret;
                editor.selection = None;
            }
            state.dispatch_text_edit(element, &new_value);
        });
        // 事件槽与 Event 阶段必须在 handler panic 时也恢复；panic 撤销这次
        // 尚未结算的本地编辑，handler `Err` 则保留已提交的编辑。
        let mut input = InputEvent::new(source, node, new_value.clone());
        let writes_before = with_state(State::write_witness);
        let outcome = invoke_input_event(event_id, event, &mut input);
        let mut report = TurnReport::default();
        let panicked = record_handler_outcome(outcome, &mut report);
        if !panicked {
            self.fire_selection_change_slot(element, &mut report);
        }
        report.set_outcome(input.is_consumed(), input.prevents_default());
        with_state(|state| state.phase = Phase::Idle);
        if panicked {
            with_state(|state| abort_text_dispatch_if_current(state, node, element));
            // 与 input() 相同：panic 之后仍完整 flush，首棵失败树也要进入
            // 本 turn 的报告，而不是被收尾返回值丢弃。受控输入由 `value`
            // 绑定在收尾里还原；先把本地编辑恢复到 turn 前帧，回滚的 caret
            // 才停在原处而不是被夹到半个回滚位置。未绑定输入没有模型可回
            // 滚：已提交的输入文本保留，按提交帧的完整差异置位。
            if with_state(|state| text_input_has_value_binding(state, element)) {
                with_state(|state| restore_text_frame(state, node, element, &before, dirty));
            }
            let finish = self.finish_command_changed();
            if let Some(error) = finish.error {
                report.push_error(turn_error_from_mount(error));
            }
            if !finish.committed {
                // 刷新之前失败：这次编辑从未发布，恢复 turn 前帧，下一次
                // turn 的基线不会被未发布的本地值污染。
                with_state(|state| restore_text_frame(state, node, element, &before, dirty));
            }
            self.drain_turn_state(&mut report);
            // 处理器证据在收尾 flush 之后比较：memo 链的后续跳只在 flush
            // 里重算，提前比较会漏掉它们。已提交影子是唯一的变化证据。
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (finish.committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            if drain_intents {
                // 排队 Intent 在 changed/reveal 证据取样之后执行。
                self.drain_queued_intents(&mut report);
            }
            return Ok((report, true));
        }
        let finish = self.finish_command_changed();
        if let Some(error) = finish.error {
            // 命令失败不放弃派发：本地编辑仍待结算，之后 turn 的删除是
            // 投递滞后，本地文本保留到卸载。只有处理器 panic 与组合提交
            // 发布前的回滚放弃派发。
            report.push_error(turn_error_from_mount(error));
            self.drain_turn_state(&mut report);
            // 刷新可能在提交这次编辑之后才失败：已提交的帧仍然呈现并按
            // 提交请求显露；未提交的本地编辑没有新帧，也不请求显露。
            // 未提交的本地文本按既有语义保留在编辑器里（之后的值变化
            // 仍按外部替换处理），不在这里回滚。
            let diff = frames.diff_since(tree);
            if finish.committed {
                // 提交帧与 turn 开始时的已提交帧相同（受控绑定把编辑写回
                // 原值、caret 也没有移动）时，提交本身不是呈现变化。
                let handler_wrote = with_state(State::write_witness) != writes_before;
                if diff.moved || handler_wrote {
                    report.mark_changed();
                }
                report.merge_reveal(diff.reveal);
            }
            if drain_intents {
                // 排队 Intent 在 changed/reveal 证据取样之后执行。
                self.drain_queued_intents(&mut report);
            }
            return Ok((report, true));
        }
        let committed = finish.committed;
        // 结算可能卸载这个输入；只有同一个 NodeId 仍是占用者时才夹取偏移。
        with_state(|state| {
            if state.element_is_current(element, node) {
                clamp_local_edit(state, element);
            }
        });
        // 编辑的本地状态已经标脏；变化证据只看 turn 开始时的已提交影子。
        // 受控绑定把编辑写回原值且 caret 未移动时，已提交帧不变，保持静默。
        let handler_wrote = with_state(State::write_witness) != writes_before;
        self.record_text_edit(node, element, before, kind);
        let diff = frames.diff_since(tree);
        if diff.moved || (committed && handler_wrote) {
            report.mark_changed();
        }
        report.merge_reveal(diff.reveal);
        self.drain_turn_state(&mut report);
        if drain_intents {
            self.drain_queued_intents(&mut report);
        }
        Ok((report, true))
    }

    /// 把一次编辑前后的编辑器状态记入该输入自己的历史。
    ///
    /// 只记录仍然挂载的元素；同一命令内结算的归一化值已经写回编辑器，
    /// 因此条目以提交后的文本为准；提交前后值相同的编辑不产生条目。
    pub(super) fn record_text_edit(
        &mut self,
        node: NodeId,
        element: usize,
        before: TextSnapshot,
        kind: EditKind,
    ) {
        with_state(|state| {
            if !state.element_is_current(element, node) {
                return;
            }
            let Some(after) = text_snapshot(state.element_local(element)) else {
                return;
            };
            let LocalState::TextInput(editor) = state.element_local_mut(element) else {
                return;
            };
            editor.history.record(before, after, kind);
            if editor.history.has_open_run() && !state.active_edit_runs.contains(&element) {
                state.active_edit_runs.push(element);
            }
        });
    }

    /// 撤销该输入最近一个撤销步；空栈是静默无操作。
    ///
    /// 连续单字符插入可能已合并为一个撤销步。撤销通过一次 `on:input` 写回该步
    /// 开始前的值，应用模型仍是值的权威。精确恢复 caret/anchor/selection 只对
    /// 原样提交值的处理器成立。
    pub fn undo_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        self.apply_history(node, NodeOperation::Undo, HistoryDirection::Undo)
    }

    /// 重做该输入最近一个被撤销的撤销步；空栈是静默无操作。
    ///
    /// 重做同样通过一次 `on:input` 写回，恢复的是该步提交后的状态；合并 run
    /// 的重做仍是一步。
    pub fn redo_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        self.apply_history(node, NodeOperation::Redo, HistoryDirection::Redo)
    }

    pub(super) fn apply_history(
        &mut self,
        node: NodeId,
        operation: NodeOperation,
        direction: HistoryDirection,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            with_state(|state| state.require_editable_text_input(node, element, operation))?;
            let tree = with_state(|state| state.tree_for_element(element));
            // 收尾 flush 可能发布早先失败 turn 保留的帧；turn 开始时的已提交
            // 影子才是宿主看到的上一次提交，也是 changed/reveal 的比较基线。
            let frames = CommittedFrameBaseline::capture();
            // 派发的 turn 前本地帧：失败的撤销/重做恢复到这里，下一次派发
            // 才从与本地状态一致的基线开始；它不是已提交帧的比较基线。
            let current = with_state(|state| {
                text_snapshot(state.element_local(element))
                    .expect("require_editable_text_input validated the input")
            });
            // 撤销/重做后继续输入必须开启新的 run，不能并入更早的条目。
            with_state(|state| {
                let LocalState::TextInput(editor) = state.element_local_mut(element) else {
                    unreachable!("require_editable_text_input validated the input");
                };
                editor.history.break_run();
            });
            let entry = with_state(|state| {
                let LocalState::TextInput(editor) = state.element_local(element) else {
                    unreachable!("require_editable_text_input validated the input");
                };
                match direction {
                    HistoryDirection::Undo => editor.history.undo.back(),
                    HistoryDirection::Redo => editor.history.redo.back(),
                }
                .cloned()
            });
            let Some(entry) = entry else {
                // 空历史栈是静默无操作：没有本地变化可提交，不请求显露。
                let mut report = TurnReport::default();
                self.drain_turn_state(&mut report);
                self.drain_queued_intents(&mut report);
                return Ok(report);
            };
            let target = match direction {
                HistoryDirection::Undo => entry.before.clone(),
                HistoryDirection::Redo => entry.after.clone(),
            };
            let (event_id, event) =
                self.take_node_event(node, element, EventKind::Input, operation)?;
            // 派发会标脏树；被拒绝的撤销/重做把本地帧恢复后，树级标记也要
            // 回到 turn 前，否则下一次普通收尾会提交一棵等值的树。
            let dirty = with_state(|state| state.tree_dirty_baseline(element));
            let length = target.value.chars().count();
            let (caret, anchor, selection) = (
                target.caret.min(length),
                target.anchor.min(length),
                target
                    .selection
                    .map(|(start, end)| text_edit::normalized_range(start, end, length)),
            );
            with_state(|state| {
                if let LocalState::TextInput(editor) = state.element_local_mut(element) {
                    editor.caret = caret;
                    editor.anchor = anchor;
                    editor.selection = selection;
                }
                state.dispatch_text_edit(element, &target.value);
            });
            let mut input = InputEvent::new(EventSource::Keyboard, node, target.value.clone());
            let mut report = TurnReport::default();
            // 处理器写入证据在派发前取、在收尾 flush 之后比较：memo 链的
            // 后续跳只在 flush 里重算。失败的撤销/重做同样按这份证据判断
            // handler 在失败前写下的绑定值是否随收尾进入呈现。
            let writes_before = with_state(State::write_witness);
            let failed =
                record_handler_stop(invoke_input_event(event_id, event, &mut input), &mut report)
                    || self.turn_budget_exceeded();
            report.set_outcome(input.is_consumed(), input.prevents_default());
            with_state(|state| state.phase = Phase::Idle);
            if failed {
                with_state(|state| {
                    if state.element_is_current(element, node) {
                        abort_text_dispatch(state, element);
                        if let LocalState::TextInput(editor) = state.element_local_mut(element) {
                            editor.restore_dispatch(&current);
                        }
                        state.restore_tree_dirty(dirty);
                    }
                });
            }
            let finish = self.finish_command_changed();
            let committed = finish.committed;
            if let Some(error) = finish.error {
                report.push_error(turn_error_from_mount(error));
                // 命令失败不放弃派发：处理器已经接受的目标值在之后的
                // turn 里仍可结算。未发布的本地目标值回到 turn 前帧，
                // 下一次 turn 的基线不会被未发布的本地值污染。
                if !failed && !committed {
                    with_state(|state| restore_text_frame(state, node, element, &current, dirty));
                }
            }
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if failed {
                // 派发已被拒绝并恢复：本地状态回到派发前的值，收尾的提交
                // 可能只是这次恢复的临时脏标记，不是呈现变化。handler 在
                // 失败前写下的可见状态若随收尾提交，仍按写入证据置位；
                // 只有已提交影子相同且没有写入证据时才保持沉默。收尾在
                // 同一 flush 里发布的保留帧同样是呈现变化。
                self.drain_turn_state(&mut report);
                if diff.moved || (committed && handler_wrote) {
                    report.mark_changed();
                    report.merge_reveal(diff.reveal);
                }
                // 证据取样之后再执行处理器内排队的 Intent。
                self.drain_queued_intents(&mut report);
                return Ok(report);
            }
            // 撤销/重做只有在收尾真的提交了目标帧之后才算应用：未提交的
            // 本地目标已经恢复，历史栈也必须留在原处。否则条目会被静默
            // 消费，下一次撤销/重做跳过仍是已提交状态的中间条目。
            if committed {
                with_state(|state| {
                    if !state.element_is_current(element, node) {
                        return;
                    }
                    clamp_local_edit(state, element);
                    let LocalState::TextInput(editor) = state.element_local_mut(element) else {
                        return;
                    };
                    match direction {
                        HistoryDirection::Undo => {
                            if editor.history.pop_undo().is_some() {
                                editor.history.push_redo(entry);
                            }
                        }
                        HistoryDirection::Redo => {
                            if editor.history.pop_redo().is_some() {
                                editor.history.push_undo(entry);
                            }
                        }
                    }
                });
                // 撤销/重做通过一次派发写回目标状态；收尾提交了不同的已
                // 提交帧（本元素或同一 flush 里的保留帧）才是呈现变化。
                // reveal 只取已提交帧。
                if diff.moved || handler_wrote {
                    report.mark_changed();
                }
                report.merge_reveal(diff.reveal);
            }
            self.drain_turn_state(&mut report);
            // 证据取样之后再执行处理器内排队的 Intent。
            self.drain_queued_intents(&mut report);
            Ok(report)
        })
    }

    /// 开始一次本地 composition；preedit 只进入编辑器，不写入模型。
    pub fn compose_start(&mut self, label: &str) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "composition target not found",
            "composition target is not a text input",
            Self::compose_start_node,
        )
    }

    /// 按 Node ID 开始组合；目标必须是文本输入且未在组合中。
    ///
    /// handler 的 `Err` 与 panic 进入返回的报告；本地组合状态已经建立。
    pub fn compose_start_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            with_state(|state| {
                state.require_composable_text_input(node, element, NodeOperation::CompositionStart)
            })?;
            let tree = with_state(|state| state.tree_for_element(element));
            // 收尾 flush 可能发布早先失败 turn 保留的帧；turn 开始时的已提交
            // 影子才是宿主看到的上一次提交，也是 changed/reveal 的基线。
            let frames = CommittedFrameBaseline::capture();
            let (caret, selection) = with_state(|state| {
                let LocalState::TextInput(editor) = state.element_local_mut(element) else {
                    unreachable!("require_enabled_text_input validated the input");
                };
                if editor.is_composing() {
                    return Err(DispatchError::Rejected {
                        node,
                        operation: NodeOperation::CompositionStart,
                        reason: "text input is already composing",
                    });
                }
                editor.composition = Some(Composition {
                    base_caret: editor.caret,
                    base_anchor: editor.anchor,
                    base_selection: editor.selection,
                    preedit: String::new(),
                });
                editor.history.break_run();
                Ok((editor.caret, editor.selection))
            })?;
            with_state(|state| state.mark_element_changed(element));
            let writes_before = with_state(State::write_witness);
            let _phase = self.enter_event_phase();
            let mut payload = CompositionEvent::new(
                node,
                CompositionPhase::Start,
                String::new(),
                caret,
                selection,
            );
            let mut report = TurnReport::default();
            if let Some(outcome) =
                self.invoke_element_outcome(element, EventKind::CompositionStart, |event| {
                    match event {
                        Event::CompositionStart(handler) => handler(&mut payload),
                        _ => HandlerOutcome::Ok,
                    }
                })
            {
                record_handler_outcome(outcome, &mut report);
            }
            report.set_outcome(payload.is_consumed(), payload.prevents_default());
            with_state(|state| state.phase = Phase::Idle);
            let any_committed = self.finish_turn_committed(&mut report);
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (any_committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 更新编辑器本地的 preedit；caret 跟随 preedit 末尾，模型保持不变。
    pub fn compose_update(&mut self, label: &str, preedit: &str) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "composition target not found",
            "composition target is not a text input",
            move |runtime, node| runtime.compose_update_node(node, preedit),
        )
    }

    /// 按 Node ID 更新 preedit；目标必须已在组合中。
    pub fn compose_update_node(
        &mut self,
        node: NodeId,
        preedit: &str,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            with_state(|state| {
                state.require_composable_text_input(node, element, NodeOperation::CompositionUpdate)
            })?;
            let tree = with_state(|state| state.tree_for_element(element));
            // 相同的 preedit 不标脏本元素；但收尾 flush 仍可能发布早先失败
            // turn 保留的帧，changed 必须与 turn 开始时的已提交影子比较。
            let frames = CommittedFrameBaseline::capture();
            let (caret, selection, preedit_changed) = with_state(|state| {
                let LocalState::TextInput(editor) = state.element_local_mut(element) else {
                    unreachable!("require_enabled_text_input validated the input");
                };
                let Some(composition) = editor.composition.as_mut() else {
                    return Err(DispatchError::Rejected {
                        node,
                        operation: NodeOperation::CompositionUpdate,
                        reason: "text input is not composing",
                    });
                };
                let previous_preedit = composition.preedit.clone();
                let (previous_caret, previous_anchor, previous_selection) =
                    (editor.caret, editor.anchor, editor.selection);
                composition.preedit = preedit.to_owned();
                let caret = composition.base_range().0 + preedit.chars().count();
                editor.caret = caret;
                editor.anchor = caret;
                editor.selection = None;
                let changed = previous_preedit != preedit
                    || previous_caret != caret
                    || previous_anchor != caret
                    // 折叠选择的 `Some((c, c))` 与 `None` 是同一呈现位置。
                    || previous_selection.is_some_and(|(start, end)| start != end);
                Ok((caret, editor.selection, changed))
            })?;
            // 重复提交同一个 preedit 不改变本地帧；不标脏就没有可提交的
            // 呈现变化，changed/reveal 保持沉默。
            if preedit_changed {
                with_state(|state| state.mark_element_changed(element));
            }
            let writes_before = with_state(State::write_witness);
            let _phase = self.enter_event_phase();
            let mut payload = CompositionEvent::new(
                node,
                CompositionPhase::Update,
                preedit.to_owned(),
                caret,
                selection,
            );
            let mut report = TurnReport::default();
            if let Some(outcome) =
                self.invoke_element_outcome(element, EventKind::CompositionUpdate, |event| {
                    match event {
                        Event::CompositionUpdate(handler) => handler(&mut payload),
                        _ => HandlerOutcome::Ok,
                    }
                })
            {
                record_handler_outcome(outcome, &mut report);
            }
            report.set_outcome(payload.is_consumed(), payload.prevents_default());
            with_state(|state| state.phase = Phase::Idle);
            let any_committed = self.finish_turn_committed(&mut report);
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (any_committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 候选确认：用 `text` 替换组合区间，清除 preedit 并派发一次 `on:input`。
    pub fn compose_commit(&mut self, label: &str, text: &str) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "composition target not found",
            "composition target is not a text input",
            move |runtime, node| runtime.compose_commit_node(node, text),
        )
    }

    /// 按 Node ID 确认候选；只有组合中的文本输入接受该操作。
    pub fn compose_commit_node(
        &mut self,
        node: NodeId,
        text: &str,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            with_state(|state| {
                state.require_composable_text_input(
                    node,
                    element,
                    NodeOperation::CompositionCommit,
                )?;
                state.require_composing_text_input(node, element, NodeOperation::CompositionCommit)
            })?;
            let tree = with_state(|state| state.tree_for_element(element));
            // `require_composing_text_input` 保证这里一定有组合；`commit_composition`
            // 在派发任何处理器之前就取走了 preedit。因此只要收尾提交了新帧，
            // 这个帧必然包含 preedit 移除——放弃派发（处理器 panic）与提交
            // 后报错都按同一条件报告。收尾 flush 也可能发布别处保留的帧，
            // changed 与 turn 开始时的已提交影子比较。
            let frames = CommittedFrameBaseline::capture();
            let baseline = with_state(|state| composition_baseline(state, node, element));
            let writes_before = with_state(State::write_witness);
            let _phase = self.enter_event_phase();
            let (before, mut report, abandoned) = match self.commit_composition(node, element, text)
            {
                Ok(done) => done,
                Err(error) => {
                    with_state(|state| state.phase = Phase::Idle);
                    return Err(error);
                }
            };
            let finish = self.leave_event_phase_changed();
            let committed = finish.committed;
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if let Some(error) = finish.error {
                // 组合结束/`on:input` 的处理器报告已经写进 `report`；
                // 收尾 flush 的错误与 `input()`/`apply_text_edit` 一样
                // 并入同一份报告，不能把已记录的 HandlerFailed/
                // HandlerPanicked 丢掉。已发布的提交保留派发：命令失败
                // 不放弃尚未结算的本地编辑。未发布的提交已经把本地帧
                // 回滚到提交前，派发文本不在编辑器里，随回滚一起放弃，
                // 避免之后的值阶段结算一个用户看不到的编辑。处理器
                // panic 已在 `commit_composition` 里放弃过，不能重复：
                // 再次放弃会弹掉更早的待结算编辑；放弃只作用于当前
                // 派发，更早的编辑保留自己的投递滞后。
                if !abandoned && !committed {
                    with_state(|state| abort_text_dispatch_if_current(state, node, element));
                }
                report.push_error(turn_error_from_mount(error));
                self.drain_turn_state(&mut report);
                // 收尾在提交组合编辑之后才报错时，新帧已经进入呈现并包含
                // preedit 移除；刷新之前失败没有新帧，不请求显露，本地
                // 组合帧回到 turn 前。
                if committed {
                    if diff.moved || handler_wrote {
                        report.mark_changed();
                    }
                    report.merge_reveal(diff.reveal);
                } else {
                    self.restore_unpublished_composition(node, element, baseline.as_ref());
                }
                self.drain_queued_intents(&mut report);
                return Ok(report);
            }
            if abandoned {
                // 与 `apply_text_edit` 的 panic 路径一致：派发已被放弃，收尾
                // 刷新把编辑器带回最后已提交值；这次编辑不再夹取偏移或记入
                // 历史。已提交帧仍包含 preedit 移除，changed 按提交报告；
                // 未提交时恢复 turn 前的组合帧。
                self.drain_turn_state(&mut report);
                if committed {
                    if diff.moved || handler_wrote {
                        report.mark_changed();
                    }
                    report.merge_reveal(diff.reveal);
                } else {
                    self.restore_unpublished_composition(node, element, baseline.as_ref());
                }
                self.drain_queued_intents(&mut report);
                return Ok(report);
            }
            with_state(|state| {
                if state.element_is_current(element, node) {
                    clamp_local_edit(state, element);
                }
            });
            if let Some(before) = before {
                self.record_text_edit(node, element, before, EditKind::Boundary);
            }
            // 与文本编辑相同：收尾提交了不同的已提交帧（本输入的 preedit
            // 移除或同一 flush 里别处保留的帧）才是呈现变化与显露。
            if committed {
                if diff.moved || handler_wrote {
                    report.mark_changed();
                }
                report.merge_reveal(diff.reveal);
            } else {
                self.restore_unpublished_composition(node, element, baseline.as_ref());
            }
            self.drain_turn_state(&mut report);
            // 组合结束与 `on:input` 处理器内排队的 Intent 在证据取样之后执行。
            self.drain_queued_intents(&mut report);
            Ok(report)
        })
    }

    /// 取消组合：丢弃 preedit，恢复组合开始时的 caret/selection，不派发 `on:input`。
    pub fn compose_cancel(&mut self, label: &str) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "composition target not found",
            "composition target is not a text input",
            Self::compose_cancel_node,
        )
    }

    /// 按 Node ID 取消组合；取消不写模型，因此组合期间被禁用的输入仍可取消。
    pub fn compose_cancel_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            // 取消组合是模态提示下的清理动作，不写入模型；挂起的父窗口也必须允许。
            let element = with_state(|state| state.element_for_node_with(node, true))?;
            with_state(|state| {
                state.require_text_input(node, element, NodeOperation::CompositionCancel)?;
                state.require_composing_text_input(node, element, NodeOperation::CompositionCancel)
            })?;
            let tree = with_state(|state| state.tree_for_element(element));
            // 收尾 flush 可能发布早先失败 turn 保留的帧；turn 开始时的已提交
            // 影子才是宿主看到的上一次提交，也是 changed/reveal 的基线。
            let frames = CommittedFrameBaseline::capture();
            let writes_before = with_state(State::write_witness);
            let _phase = self.enter_event_phase();
            if let Err(error) = self.cancel_composition(node, element) {
                with_state(|state| state.phase = Phase::Idle);
                return Err(error);
            }
            let mut report = TurnReport::default();
            with_state(|state| state.phase = Phase::Idle);
            let any_committed = self.finish_turn_committed(&mut report);
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (any_committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// `abandoned` 表示处理器 panic 已经放弃这次派发。
    pub(super) fn commit_composition(
        &mut self,
        node: NodeId,
        element: usize,
        text: &str,
    ) -> Result<(Option<TextSnapshot>, TurnReport, bool), DispatchError> {
        // 组合期间外部 value 可能已更新；候选插入编辑器当前文本并按长度夹取组合区间。
        let current_text = with_state(|state| {
            let LocalState::TextInput(editor) = state.element_local(element) else {
                return Err(DispatchError::WrongKind {
                    node,
                    operation: NodeOperation::CompositionCommit,
                });
            };
            Ok::<_, DispatchError>(editor.value.clone())
        })?;
        let (before, new_text, caret) = with_state(|state| {
            let LocalState::TextInput(editor) = state.element_local_mut(element) else {
                return Err(DispatchError::WrongKind {
                    node,
                    operation: NodeOperation::CompositionCommit,
                });
            };
            let Some(composition) = editor.composition.take() else {
                return Err(DispatchError::Rejected {
                    node,
                    operation: NodeOperation::CompositionCommit,
                    reason: "text input is not composing",
                });
            };
            // 撤销回到组合开始前的已提交状态，而不是临时的 preedit caret。
            let before = TextSnapshot {
                value: current_text.clone(),
                caret: composition.base_caret,
                anchor: composition.base_anchor,
                selection: composition.base_selection,
            };
            let (start, end) = composition.base_range();
            let (new_text, next_caret) =
                text_edit::apply_composition(&current_text, start, end, text, editor.config);
            editor.caret = next_caret;
            editor.anchor = next_caret;
            editor.selection = None;
            Ok::<_, DispatchError>((before, new_text, next_caret))
        })?;
        with_state(|state| state.dispatch_text_edit(element, &new_text));
        let mut report = TurnReport::default();
        // 派发在组合结束与 `on:input` 处理器运行期间仍待结算。handler panic
        // 与 `apply_text_edit` 一样放弃这次派发，编辑器由收尾刷新带回最后
        // 已提交值；handler 返回普通 `Err` 只停止后续阶段，不放弃派发。
        // 放弃只作用于当前派发：投递滞后不再适用于它，更早的待结算编辑
        // 保留自己的投递滞后。
        let mut abandoned = false;
        let mut end_payload =
            CompositionEvent::new(node, CompositionPhase::End, text.to_owned(), caret, None);
        let end_outcome =
            self.invoke_element_outcome(element, EventKind::CompositionEnd, |event| match event {
                Event::CompositionEnd(handler) => handler(&mut end_payload),
                _ => HandlerOutcome::Ok,
            });
        let end_panicked = end_outcome.as_ref().is_some_and(|outcome| outcome.is_err());
        let end_stopped = match end_outcome {
            Some(outcome) => record_handler_stop(outcome, &mut report),
            None => false,
        };
        report.extend_outcome(end_payload.is_consumed(), end_payload.prevents_default());
        if end_panicked {
            with_state(|state| abort_text_dispatch_if_current(state, node, element));
            abandoned = true;
        }
        if end_stopped {
            return Ok((Some(before), report, abandoned));
        }
        if let Some((event_id, event)) =
            with_state(|state| state.take_element_event(element, EventKind::Input))
        {
            let mut input = InputEvent::new(EventSource::Keyboard, node, new_text.clone());
            let outcome = invoke_input_event(event_id, event, &mut input);
            let panicked = outcome.is_err();
            // 这是组合提交的最后一个处理器；停止标志不再影响后续阶段。
            record_handler_stop(outcome, &mut report);
            report.extend_outcome(input.is_consumed(), input.prevents_default());
            if panicked {
                with_state(|state| abort_text_dispatch_if_current(state, node, element));
                abandoned = true;
            }
        }
        Ok((Some(before), report, abandoned))
    }

    pub(super) fn cancel_composition(
        &mut self,
        node: NodeId,
        element: usize,
    ) -> Result<(), DispatchError> {
        let (discarded, caret, selection) = with_state(|state| {
            let LocalState::TextInput(editor) = state.element_local_mut(element) else {
                return Err(DispatchError::WrongKind {
                    node,
                    operation: NodeOperation::CompositionCancel,
                });
            };
            let Some(composition) = editor.composition.take() else {
                return Err(DispatchError::Rejected {
                    node,
                    operation: NodeOperation::CompositionCancel,
                    reason: "text input is not composing",
                });
            };
            editor.caret = composition.base_caret;
            editor.anchor = composition.base_anchor;
            editor.selection = composition.base_selection;
            Ok((composition.preedit, editor.caret, editor.selection))
        })?;
        with_state(|state| state.mark_element_changed(element));
        let mut payload = CompositionEvent::new(
            node,
            CompositionPhase::Cancel,
            discarded.clone(),
            caret,
            selection,
        );
        if let Some(outcome) = self.invoke_element_outcome(
            element,
            EventKind::CompositionCancel,
            |event| match event {
                Event::CompositionCancel(handler) => handler(&mut payload),
                _ => HandlerOutcome::Ok,
            },
        ) {
            self.record_pending_handler(outcome);
        }
        Ok(())
    }

    /// 组合终态收尾没有提交时恢复派发前的值/caret/preedit。
    ///
    /// 与 [`Self::restore_unpublished_focus`] 相同：未发布的本地帧不能成为
    /// 下一次 turn 的基线，否则 preedit 移除会在之后某个提交里悄悄发布而
    /// 不报告 `composition_changed`。
    pub(super) fn restore_unpublished_composition(
        &mut self,
        node: NodeId,
        element: usize,
        baseline: Option<&CompositionBaseline>,
    ) {
        if let Some(baseline) = baseline {
            with_state(|state| restore_composition_baseline(state, node, element, baseline));
        }
    }
}

/// 词级删除把宿主给的区间变成一次编辑；有非空 selection 时返回 `None`，
/// 让调用方继续使用普通的 Backspace/DeleteForward（先删除选区）。
fn word_delete_edit(local: &LocalState, word: Option<(usize, usize)>) -> Option<Edit<'static>> {
    let LocalState::TextInput(editor) = local else {
        return None;
    };
    if editor.selection.is_some_and(|(start, end)| start != end) {
        return None;
    }
    let (start, end) = word?;
    (start < end).then_some(Edit::DeleteRange(start, end))
}

pub(super) fn text_length(local: &LocalState) -> usize {
    match local {
        LocalState::TextInput(editor) => editor.value.chars().count(),
        _ => 0,
    }
}

pub(super) fn abort_text_dispatch(state: &mut State, element: usize) {
    if let LocalState::TextInput(editor) = state.element_local_mut(element) {
        editor.lineage.abort_dispatch();
    }
}

/// 撤销派发只作用于同一个仍挂载的输入；失败的刷新可能已卸载它并复用槽位。
pub(super) fn abort_text_dispatch_if_current(state: &mut State, node: NodeId, element: usize) {
    if state.element_is_current(element, node) {
        abort_text_dispatch(state, element);
    }
}

/// handler 可能改写了值；刷新后把本地 caret/selection 夹回新值范围。
pub(super) fn clamp_local_edit(state: &mut State, element: usize) {
    if let LocalState::TextInput(editor) = state.element_local_mut(element) {
        editor.clamp_offsets();
    }
}

pub(super) fn set_local_selection(local: &mut LocalState, anchor: usize, focus: usize) {
    if let LocalState::TextInput(editor) = local {
        editor.caret = focus;
        editor.anchor = anchor;
        editor.selection = Some((anchor.min(focus), anchor.max(focus)));
    }
}

impl LocalState {
    pub(super) fn is_composing(&self) -> bool {
        matches!(self, Self::TextInput(editor) if editor.is_composing())
    }
}

impl TextEditing {
    pub(super) fn new(origin: u64) -> Self {
        Self {
            value: String::new(),
            caret: 0,
            anchor: 0,
            selection: None,
            composition: None,
            history: TextHistory::default(),
            lineage: EditLineage::new(origin),
            config: text_edit::EditorConfig::default(),
        }
    }

    /// 用最新已提交属性更新编辑配置；返回配置是否变化。
    pub(super) fn set_config(&mut self, config: text_edit::EditorConfig) -> bool {
        if self.config == config {
            return false;
        }
        self.config = config;
        true
    }

    pub(super) fn is_composing(&self) -> bool {
        self.composition.is_some()
    }

    /// 记一次本地派发并把编辑器文本推进到派发值；处理器随后运行。
    ///
    /// `attempt` 是派发快照里的值绑定写入代数，`turn` 是派发所在 turn 的
    /// epoch。两者一起界定结算窗口：只有同一 turn 的值阶段可以把代数差异
    /// 当作处理器写入。
    pub(super) fn dispatch(&mut self, value: &str, attempt: Option<u64>, turn: u64) -> TextTrace {
        self.adopt(value);
        let lineage = &mut self.lineage;
        lineage.revision = lineage.revision.wrapping_add(1);
        lineage.in_flight.push_back(DispatchedEdit {
            revision: lineage.revision,
            digest: text_digest(value),
        });
        while lineage.in_flight.len() > TEXT_IN_FLIGHT {
            lineage.in_flight.pop_front();
        }
        lineage.pending_turn = Some(PendingTurn { turn, attempt });
        TextTrace::LocalEdit {
            origin: lineage.origin,
            revision: lineage.revision,
        }
    }

    /// 归约刷新看到的已提交值；返回需要写入 trace 的分类事件。
    ///
    /// 模型是值的权威，但模型可能滞后于本地编辑。分类依据是编辑谱系而不是
    /// 单纯的“值变了”：同一 turn 内处理器写过的绑定按结算处理（包括归一化、
    /// 截断或写回原值）；晚到的旧 revision 结算被忽略；其余变化是外部替换。
    /// 命令失败后保留的 turn 身份不能跨 turn 结算：之后 turn 的删除是投递
    /// 滞后，本地文本保留到卸载。
    pub(super) fn observe(
        &mut self,
        committed: &str,
        epoch: Option<u64>,
        turn: u64,
    ) -> Option<TextTrace> {
        let origin = self.lineage.origin;
        if self.lineage.observed.is_none() {
            // 挂载后的第一次刷新：以绑定值初始化编辑器，没有可分类的编辑。
            self.adopt(committed);
            self.lineage.observed = Some(committed.to_owned());
            return None;
        }
        let observed_changed = self.lineage.observed.as_deref() != Some(committed);
        // 只有派发所在 turn 的值阶段消费 turn 身份；其它 turn 的刷新保留它，
        // 因而代数差异不会把之后 turn 的删除误判成同一命令内的处理器写入。
        let same_turn = self
            .lineage
            .pending_turn
            .filter(|pending| pending.turn == turn);
        if same_turn.is_some() {
            self.lineage.pending_turn = None;
        }
        // 只有高于结算水位的派发才是当前编辑；更早的记录只用于辨认晚到值。
        let pending = self
            .lineage
            .in_flight
            .back()
            .filter(|edit| edit.revision > self.lineage.settled)
            .map(|edit| edit.revision);
        let digest = text_digest(committed);
        let stale = self
            .lineage
            .in_flight
            .iter()
            .rev()
            .find(|edit| Some(edit.revision) != pending && edit.digest == digest)
            .map(|edit| edit.revision);
        let event = match pending {
            None => {
                if self.value == committed {
                    None
                } else if let Some(stale) = stale {
                    // 已结算 revision 的晚到或重复值：本地文本与历史保持不变。
                    Some(TextTrace::StaleSettlement {
                        origin,
                        current: self.lineage.revision,
                        stale,
                    })
                } else {
                    Some(self.external_reset(committed))
                }
            }
            Some(revision) => {
                let matched = self
                    .lineage
                    .in_flight
                    .back()
                    .is_some_and(|edit| edit.revision == revision && edit.digest == digest);
                if matched {
                    let normalized = self.settle_committed(committed, revision);
                    Some(TextTrace::Settlement {
                        origin,
                        revision,
                        normalized,
                    })
                } else if let Some(stale) = stale {
                    // 旧 revision 的结算晚到：保留最新本地文本与历史。
                    Some(TextTrace::StaleSettlement {
                        origin,
                        current: revision,
                        stale,
                    })
                } else if let Some(pending) = same_turn {
                    let written = match (pending.attempt, epoch) {
                        (None, _) | (Some(_), None) => true,
                        (Some(base), Some(current)) => base != current,
                    };
                    // 同一 turn 的刷新：处理器已经处理过这次编辑，写入值
                    // 即使等于旧值或被归一化，也仍是这次编辑的结算。
                    if written || observed_changed {
                        let normalized = self.settle_committed(committed, revision);
                        Some(TextTrace::Settlement {
                            origin,
                            revision,
                            normalized,
                        })
                    } else {
                        None
                    }
                } else if !observed_changed {
                    // 模型仍停在编辑前的值：处理器把写入推迟到了之后的命令。
                    None
                } else {
                    Some(self.external_reset(committed))
                }
            }
        };
        self.note_observed(committed);
        event
    }

    /// 结算当前派发：采用提交值、夹取偏移并推进结算水位。
    pub(super) fn settle_committed(&mut self, committed: &str, revision: u64) -> bool {
        let normalized = self.value != committed;
        self.settle_value(committed);
        self.lineage.settled = self.lineage.settled.max(revision);
        self.lineage.in_flight.pop_back();
        self.lineage.pending_turn = None;
        normalized
    }

    /// 外部替换：丢弃在途派发、清空历史、采用模型值并确定 selection 结果。
    ///
    /// 组合中到达的替换取消组合：preedit 被丢弃且不派发 `on:input`，caret
    /// 落到新值末尾。非组合替换按下述规则夹取：空值归零并清空选择；非空值
    /// 夹取 caret/anchor，完整落在新值内的 selection 保留，越界的收拢到末尾。
    pub(super) fn external_reset(&mut self, committed: &str) -> TextTrace {
        let origin = self.lineage.origin;
        let revision = self.lineage.revision;
        self.history.clear();
        self.lineage.in_flight.clear();
        self.lineage.pending_turn = None;
        self.lineage.settled = self.lineage.revision;
        self.adopt(committed);
        let length = self.value.chars().count();
        if self.composition.take().is_some() {
            self.caret = length;
            self.anchor = length;
            self.selection = None;
            return TextTrace::CompositionCancelledByReset { origin, revision };
        }
        if length == 0 {
            self.caret = 0;
            self.anchor = 0;
            self.selection = None;
        } else if self.selection.is_some_and(|(_, end)| end > length) {
            self.caret = length;
            self.anchor = length;
            self.selection = None;
        } else {
            self.caret = self.caret.min(length);
            self.anchor = self.anchor.min(length);
        }
        TextTrace::ExternalReset { origin, revision }
    }

    /// handler 拒绝一次 undo/redo 后恢复派发前的本地快照。
    ///
    /// 不能只丢弃谱系记录：本地文本若停在拒绝的目标值，flush 会把它当成
    /// 外部替换并清空历史；恢复后模型值与本地值一致，历史与 caret 保留。
    pub(super) fn restore_dispatch(&mut self, snapshot: &TextSnapshot) {
        self.adopt(&snapshot.value);
        self.caret = snapshot.caret;
        self.anchor = snapshot.anchor;
        self.selection = snapshot.selection;
        self.clamp_offsets();
    }

    /// 采用模型值并把 caret/anchor/selection 夹回文本范围。
    pub(super) fn settle_value(&mut self, value: &str) {
        self.adopt(value);
        self.clamp_offsets();
    }

    pub(super) fn adopt(&mut self, value: &str) {
        if self.value != value {
            self.value.clear();
            self.value.push_str(value);
        }
    }

    pub(super) fn note_observed(&mut self, committed: &str) {
        if self.lineage.observed.as_deref() != Some(committed) {
            self.lineage.observed = Some(committed.to_owned());
        }
    }

    pub(super) fn clamp_offsets(&mut self) {
        let length = self.value.chars().count();
        self.caret = self.caret.min(length);
        self.anchor = self.anchor.min(length);
        if let Some((start, end)) = self.selection {
            self.selection = Some(text_edit::normalized_range(start, end, length));
        }
    }

    /// 元素卸载时释放编辑器文本、历史与谱系观察值。
    pub(super) fn reset(&mut self) {
        self.value = String::new();
        self.history.clear();
        self.lineage.discard_pending();
        self.lineage.observed = None;
    }
}

impl EditLineage {
    pub(super) fn new(origin: u64) -> Self {
        Self {
            origin,
            revision: 0,
            settled: 0,
            in_flight: VecDeque::new(),
            observed: None,
            pending_turn: None,
        }
    }

    /// 丢弃在途派发与结算窗口；外部整体替换或卸载使用。
    pub(super) fn discard_pending(&mut self) {
        self.in_flight.clear();
        self.pending_turn = None;
    }

    /// 处理器 panic：这次编辑不再等待结算。
    ///
    /// 命令错误不放弃派发；只有本地帧已经回滚的入口（组合提交在发布之前
    /// 失败）在回滚时一并放弃。
    pub(super) fn abort_dispatch(&mut self) {
        self.pending_turn = None;
        self.in_flight.pop_back();
    }
}

/// 编辑值的稳定摘要；同一进程内的相等比较足够，不用于持久化或跨进程。
pub(super) fn text_digest(value: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

impl Composition {
    /// 组合替换的字符区间；没有范围选择时折叠在组合开始的 caret。
    pub(super) fn base_range(&self) -> (usize, usize) {
        match self.base_selection {
            Some((start, end)) => (start.min(end), start.max(end)),
            None => (self.base_caret, self.base_caret),
        }
    }
}

impl TextFrame {
    pub(super) fn of(editor: &TextEditing) -> Self {
        Self {
            value: editor.value.clone(),
            caret: editor.caret,
            anchor: editor.anchor,
            // 折叠选择的 `None` 与 `Some((c, c))` 是同一位置；比较前统一。
            selection: editor.selection.filter(|(start, end)| start != end),
            preedit: editor
                .composition
                .as_ref()
                .map(|composition| composition.preedit.clone()),
        }
    }
}

/// 当前仍挂载的输入帧；槽位已卸载或复用时不读取旧本地状态。
pub(super) fn text_frame(state: &State, node: NodeId, element: usize) -> Option<TextFrame> {
    if !state.element_is_current(element, node) {
        return None;
    }
    match state.element_local(element) {
        LocalState::TextInput(editor) => Some(TextFrame::of(editor)),
        LocalState::Checkbox { .. } | LocalState::None => None,
    }
}

impl TextEntry {
    pub(super) fn bytes(&self) -> usize {
        self.before.value.len() + self.after.value.len()
    }
}

impl TextHistory {
    /// 是否有可撤销的已提交编辑。
    pub(super) fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// 是否有可重做的已撤销编辑。
    pub(super) fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub(super) fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.undo_bytes = 0;
        self.redo_bytes = 0;
        self.run = None;
    }

    /// 结束当前连续输入；下一次单字符插入开启新的撤销步。
    pub(super) fn break_run(&mut self) {
        self.run = None;
    }

    pub(super) fn has_open_run(&self) -> bool {
        self.run.is_some()
    }

    /// 记录一次已提交编辑；提交前后值相同则不记录，也不清空 redo。
    ///
    /// 相邻单字符插入在同一个 run 内合并：保留最早的 `before`，只推进
    /// `after`。空白并入前一个 run，下一个非空白字符、其它编辑种类、
    /// 移动、焦点变化或撤销/重做都会结束 run。
    pub(super) fn record(&mut self, before: TextSnapshot, after: TextSnapshot, kind: EditKind) {
        if before.value == after.value {
            return;
        }
        self.redo.clear();
        self.redo_bytes = 0;
        let EditKind::Typing(scalar) = kind else {
            self.run = None;
            self.push_undo(TextEntry { before, after });
            return;
        };
        if self.can_extend_run(scalar, &before) {
            let entry = self.undo.back_mut().expect("an open run has an entry");
            self.undo_bytes = self.undo_bytes.saturating_sub(entry.bytes());
            entry.after = after;
            self.undo_bytes += entry.bytes();
            let run = self.run.as_mut().expect("an open run has state");
            run.scalars += 1;
            run.last = scalar;
            trim_history(&mut self.undo, &mut self.undo_bytes);
            if self.undo.is_empty() {
                self.run = None;
            }
            return;
        }
        self.run = Some(InsertRun {
            scalars: 1,
            last: scalar,
        });
        self.push_undo(TextEntry { before, after });
    }

    pub(super) fn can_extend_run(&self, scalar: char, before: &TextSnapshot) -> bool {
        let Some(run) = self.run else {
            return false;
        };
        if run.scalars >= INSERT_RUN_SCALARS {
            return false;
        }
        // 空白附在前一个词上；下一个词的首字符开启新步。
        if run.last.is_whitespace() && !scalar.is_whitespace() {
            return false;
        }
        // run 必须仍指向栈顶，且这次插入紧接在它记录的状态之后。
        self.undo.back().is_some_and(|entry| entry.after == *before)
    }

    pub(super) fn push_undo(&mut self, entry: TextEntry) {
        self.undo_bytes += entry.bytes();
        self.undo.push_back(entry);
        trim_history(&mut self.undo, &mut self.undo_bytes);
    }

    pub(super) fn push_redo(&mut self, entry: TextEntry) {
        self.redo_bytes += entry.bytes();
        self.redo.push_back(entry);
        trim_history(&mut self.redo, &mut self.redo_bytes);
    }

    /// 取走 undo 栈顶，并同步扣减它占用的字节预算。
    pub(super) fn pop_undo(&mut self) -> Option<TextEntry> {
        let entry = self.undo.pop_back()?;
        self.undo_bytes = self.undo_bytes.saturating_sub(entry.bytes());
        if self.undo.is_empty() {
            self.undo_bytes = 0;
        }
        Some(entry)
    }

    /// 取走 redo 栈顶，并同步扣减它占用的字节预算。
    pub(super) fn pop_redo(&mut self) -> Option<TextEntry> {
        let entry = self.redo.pop_back()?;
        self.redo_bytes = self.redo_bytes.saturating_sub(entry.bytes());
        if self.redo.is_empty() {
            self.redo_bytes = 0;
        }
        Some(entry)
    }
}

/// 淘汰最旧条目，直到条目数与快照文本字节数都回到上限内。
pub(super) fn trim_history(stack: &mut VecDeque<TextEntry>, bytes: &mut usize) {
    while stack.len() > HISTORY_ENTRIES || (*bytes > HISTORY_BYTES && !stack.is_empty()) {
        if let Some(entry) = stack.pop_front() {
            *bytes -= entry.bytes();
        }
    }
}

pub(super) fn text_snapshot(local: &LocalState) -> Option<TextSnapshot> {
    let LocalState::TextInput(editor) = local else {
        return None;
    };
    Some(TextSnapshot {
        value: editor.value.clone(),
        caret: editor.caret,
        anchor: editor.anchor,
        selection: editor.selection,
    })
}
