//! runtime `input_events` 子模块。
//!
//! 值变更、表单提交/重置、DOM 编辑/剪贴板/选区/滚动/尺寸事件与几何同步派发。

use super::input::*;
use super::turn::*;
use super::*;

impl Runtime {
    /// 按 label 找到复选框并派发一次 change；label 只是解析助手。
    ///
    /// 解析到 Node ID 后与原生派发共用同一条路径。handler 的 `Err`/panic
    /// 进入返回的 [`TurnReport`]，已提交写入保留。
    ///
    /// # Errors
    ///
    /// 找不到 label 或目标不是复选框时返回 [`MountError::Component`]；
    /// 隐藏/挂起窗口与预算超限同样以 `Component` 文本报告。
    pub fn change(&mut self, label: &str, value: bool) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "change target not found",
            "change target not found",
            move |runtime, node| runtime.change_node(node, value),
        )
    }

    /// 按 Node ID 派发一次布尔状态变化。
    ///
    /// `on:change` 先运行，本地值只在 handler 未 panic 后应用；受控 checkbox
    /// 在 flush 后按 `checked` 绑定对齐，非受控的本地值由呈现层继续报告。
    /// 非 checkbox 元素只要挂载了 `change` 处理器就同样派发，`proposed` 是
    /// 目标布尔状态（例如 `selected` 或 `expanded`）；它没有本地默认。自身
    /// 或祖先禁用时整次派发为空操作。
    pub fn change_node(&mut self, node: NodeId, value: bool) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        self.change_node_inner(
            node,
            value,
            ChangeSubject::Toggle,
            EventSource::Accessibility,
        )
        .map(|(report, _)| report)
    }

    /// 按 Node ID 派发一次带目标状态的布尔变化。
    ///
    /// 与 [`Self::change_node`] 相同，但 `ChangeEvent::subject` 报告这次变化
    /// 针对的类型化状态。辅助功能的选择与展开写动作使用本入口，同时声明
    /// `selected` 与 `expanded` 的元素据此区分目标。
    pub fn change_node_with_subject(
        &mut self,
        node: NodeId,
        value: bool,
        subject: ChangeSubject,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        self.change_node_inner(node, value, subject, EventSource::Accessibility)
            .map(|(report, _)| report)
    }

    /// 直接 change 的内部实现；click 默认在 Event 阶段复用，不再做重入门禁。
    ///
    /// 返回值附带本次 change 是否已经运行 turn 收尾（刷新）：禁用的目标
    /// 提前返回、没有刷新；其余路径恰好收尾一次。外层 click/keydown 默认
    /// 据此跳过自己的收尾。
    pub(super) fn change_node_inner(
        &mut self,
        node: NodeId,
        value: bool,
        subject: ChangeSubject,
        source: EventSource,
    ) -> Result<(TurnReport, bool), DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            if with_state(|state| state.element_activation_blocked(element)) {
                return Ok((TurnReport::default(), false));
            }
            let tree = with_state(|state| state.tree_for_element(element));
            // 收尾 flush 可能发布早先失败 turn 保留的帧（例如同一棵树里
            // 未绑定输入的文本编辑）；派发前的本地帧不是宿主看到的上一次
            // 提交，changed/reveal 都与 turn 开始时的已提交影子比较。
            let frames = CommittedFrameBaseline::capture();
            // checkbox 自带本地默认；其他元素必须真的挂载了 change 处理器，
            // 否则没有可派发的目标语义。
            let is_checkbox = with_state(|state| {
                matches!(state.element_local(element), LocalState::Checkbox { .. })
            });
            let event = with_state(|state| state.take_element_event(element, EventKind::Change));
            if !is_checkbox && event.is_none() {
                return Err(DispatchError::WrongKind {
                    node,
                    operation: NodeOperation::Change,
                });
            }
            let mut change = ChangeEvent::new_with_subject(source, node, value, subject);
            let mut report = TurnReport::default();
            let mut writes_before = None;
            if let Some((event_id, event)) = event {
                // 事件槽与 Event 阶段必须在 handler panic 时也恢复；guard
                // 只覆盖处理器调用，本地默认仍在回到 Idle 后按原顺序应用。
                let outcome = {
                    let _phase = self.enter_event_phase();
                    // 处理器的可见写入与本地默认都会推进 revision：受控控件的
                    // 本地切换即使被绑定重新对齐，`update_local` 也已把树标脏。
                    // 在派发前取一次写入证据，收尾 flush 之后才能把“handler 写
                    // 了可见状态”从“本地默认对齐”里分出来；memo 链的后续跳在
                    // flush 里重算，只在 handler 返回时比较会漏掉它们。
                    writes_before = Some(with_state(State::write_witness));
                    invoke_change_event(event_id, event, &mut change)
                };
                let stop = record_handler_stop(outcome, &mut report) || self.turn_budget_exceeded();
                with_state(|state| state.phase = Phase::Idle);
                if !stop && !change.is_consumed() && !change.prevents_default() {
                    with_state(|state| state.update_local(element, LocalUpdate::Change(value)));
                }
            } else if !change.is_consumed()
                && !change.prevents_default()
                && !self.turn_budget_exceeded()
            {
                with_state(|state| state.update_local(element, LocalUpdate::Change(value)));
            }
            report.set_outcome(change.is_consumed(), change.prevents_default());
            let committed = self.finish_turn_committed(&mut report);
            let handler_wrote =
                writes_before.is_some_and(|before| with_state(State::write_witness) != before);
            // 已提交影子是唯一的变化证据：本地默认切换被受控绑定重新对齐
            // 时已提交呈现没有变化；处理器的可见写入即使没有消费事件、默认
            // 切换也被对齐回去，仍然是呈现变化。收尾在同一 flush 里发布
            // 的保留帧（包括别的树里的延迟模型写入）同样是呈现变化，即使
            // 它不在被切换的复选元素上。reveal 只取已提交帧。
            let diff = frames.diff_since(tree);
            if diff.moved || (committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok((report, true))
        })
    }

    /// 按 Node ID 派发一次外部值变更（UIA RangeValue 写入）。
    ///
    /// 只运行元素自己的 `input` 处理器，`value` 是已经量化并格式化的文本；
    /// 不修改文本编辑器的本地值、caret 或撤销历史。`text-input` 使用
    /// [`Self::replace_text_node`]，本命令拒绝它。目标必须挂载 `input`
    /// 处理器，否则返回 [`DispatchError::WrongKind`]；自身或祖先禁用时整次
    /// 派发为空操作。处理器的 `Err`/panic 进入返回的 [`TurnReport`]。
    pub fn set_value_node(
        &mut self,
        node: NodeId,
        value: &str,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            if with_state(|state| state.element_effectively_disabled(element)) {
                return Ok(TurnReport::default());
            }
            let tree = with_state(|state| state.tree_for_element(element));
            let frames = CommittedFrameBaseline::capture();
            // 文本输入有自己的整体替换原语；本命令只服务非文本的值表面，
            // 避免派发 input 却不更新编辑器本地状态。
            if with_state(|state| matches!(state.element_local(element), LocalState::TextInput(_)))
            {
                return Err(DispatchError::WrongKind {
                    node,
                    operation: NodeOperation::SetValue,
                });
            }
            let event = with_state(|state| state.take_element_event(element, EventKind::Input));
            let Some((event_id, event)) = event else {
                return Err(DispatchError::WrongKind {
                    node,
                    operation: NodeOperation::SetValue,
                });
            };
            let mut input = InputEvent::new(EventSource::Accessibility, node, value.to_owned());
            let writes_before = with_state(State::write_witness);
            let mut report = TurnReport::default();
            let _phase = self.enter_event_phase();
            let outcome = invoke_input_event(event_id, event, &mut input);
            record_handler_stop(outcome, &mut report);
            report.set_outcome(input.is_consumed(), input.prevents_default());
            with_state(|state| state.phase = Phase::Idle);
            let committed = self.finish_turn_committed(&mut report);
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 按 label 找到表单并派发一次 submit；label 只是解析助手。
    ///
    /// handler 的 `Err`/panic 进入返回的 [`TurnReport`]，已提交写入保留。
    ///
    /// # Errors
    ///
    /// 找不到 label 或目标没有 submit handler 时返回
    /// [`MountError::Component`]；目标级拒绝（隐藏、挂起、预算）同样以
    /// `Component` 文本报告。
    pub fn submit(&mut self, label: &str) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "submit target not found",
            "submit target not found",
            Self::submit_node,
        )
    }

    /// 按 Node ID 派发一次 submit；handler 的 `Err`/panic 进入 turn 报告。
    pub fn submit_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        self.submit_node_inner(node, EventSource::Accessibility)
            .map(|(report, _)| report)
    }

    /// 直接 submit 的内部实现；click/keydown 默认在 Event 阶段复用。
    ///
    /// 返回值附带本次 submit 是否已经运行 turn 收尾（刷新）：禁用的目标
    /// 提前返回、没有刷新；其余路径恰好收尾一次。外层 click/keydown 默认
    /// 据此跳过自己的收尾。
    pub(super) fn submit_node_inner(
        &mut self,
        node: NodeId,
        source: EventSource,
    ) -> Result<(TurnReport, bool), DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            if with_state(|state| state.element_activation_blocked(element)) {
                return Ok((TurnReport::default(), false));
            }
            let tree = with_state(|state| state.tree_for_element(element));
            // 收尾 flush 可能发布早先失败 turn 保留的帧；turn 开始时的已提交
            // 影子才是宿主看到的上一次提交，也是 changed/reveal 的基线。
            // 处理器写入仍是等值提交的呈现变化证据。
            let frames = CommittedFrameBaseline::capture();
            let (event_id, event) =
                self.take_node_event(node, element, EventKind::Submit, NodeOperation::Submit)?;
            let mut submit_event = SubmitEvent::new(node, source);
            let writes_before = with_state(State::write_witness);
            let outcome = invoke_event(event_id, event, |event| match event {
                Event::Submit(handler) => handler(&mut submit_event),
                _ => HandlerOutcome::Ok,
            });
            let mut report = TurnReport::default();
            record_handler_outcome(outcome, &mut report);
            with_state(|state| state.phase = Phase::Idle);
            let committed = self.finish_turn_committed(&mut report);
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (committed && handler_wrote) {
                report.mark_changed();
            }
            report.extend_outcome(submit_event.is_consumed(), submit_event.is_prevented());
            report.merge_reveal(diff.reveal);
            Ok((report, true))
        })
    }

    /// 按 label 找到表单并派发一次 `reset`。
    pub fn reset(&mut self, label: &str) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "reset target not found",
            "reset target not found",
            Self::reset_node,
        )
    }

    /// 按 Node ID 派发一次表单 `reset`。
    pub fn reset_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        self.reset_node_inner(node, EventSource::Accessibility)
            .map(|(report, _)| report)
    }

    pub(super) fn reset_node_inner(
        &mut self,
        node: NodeId,
        source: EventSource,
    ) -> Result<(TurnReport, bool), DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            if with_state(|state| state.element_activation_blocked(element)) {
                return Ok((TurnReport::default(), false));
            }
            let tree = with_state(|state| state.tree_for_element(element));
            let frames = CommittedFrameBaseline::capture();
            let (event_id, event) =
                self.take_node_event(node, element, EventKind::Reset, NodeOperation::Reset)?;
            let mut reset_event = ResetEvent::new(node, source);
            let writes_before = with_state(State::write_witness);
            let outcome = invoke_event(event_id, event, |event| match event {
                Event::Reset(handler) => handler(&mut reset_event),
                _ => HandlerOutcome::Ok,
            });
            let mut report = TurnReport::default();
            record_handler_outcome(outcome, &mut report);
            with_state(|state| state.phase = Phase::Idle);
            let committed = self.finish_turn_committed(&mut report);
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (committed && handler_wrote) {
                report.mark_changed();
            }
            report.extend_outcome(reset_event.is_consumed(), reset_event.prevents_default());
            report.merge_reveal(diff.reveal);
            Ok((report, true))
        })
    }

    /// 按 Node ID 派发一次 `keyup`（capture → closest target → bubble）。
    pub fn dispatch_keyup_node(
        &mut self,
        node: NodeId,
        key: Key,
        code: Code,
        modifiers: Modifiers,
    ) -> Result<TurnReport, DispatchError> {
        self.dispatch_intent(Intent::keyup_with(node, key, code, modifiers))
    }

    pub(super) fn dispatch_keyup_intent(
        &mut self,
        target: EventTarget,
        key: Key,
        code: Code,
        modifiers: Modifiers,
    ) -> Result<TurnReport, DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            let (hit, event_target) = match target {
                EventTarget::Node(node) => {
                    let element = with_state(|state| state.element_for_node(node))?;
                    (Some(element), EventTarget::Node(node))
                }
                EventTarget::Window(window_target) => {
                    let window = with_state(|state| {
                        state
                            .window_ctx_for_target(window_target)
                            .filter(|_| state.intent_window_usable(window_target))
                    });
                    let Some(window) = window else {
                        return Err(DispatchError::TargetClosed);
                    };
                    let focused =
                        with_state(|state| state.presented_focus_in(TreeSlot::Window(window.key)));
                    let event_target = match focused {
                        Some(element) => {
                            EventTarget::Node(with_state(|state| state.elements[element].id))
                        }
                        None => target,
                    };
                    (focused, event_target)
                }
                EventTarget::App => return Ok(TurnReport::default()),
            };
            let Some(element) = hit else {
                if key == Key::Space {
                    with_state(|state| state.pointer.keyboard_press = None);
                }
                return Ok(TurnReport::default());
            };
            if with_state(|state| state.element_effectively_disabled(element)) {
                if key == Key::Space {
                    with_state(|state| state.pointer.keyboard_press = None);
                }
                return Ok(TurnReport::default());
            }
            let tree = with_state(|state| state.tree_for_element(element));
            let frames = CommittedFrameBaseline::capture();
            let path = with_state(|state| state.element_path(element));
            let composing = with_state(|state| state.element_local(element).is_composing());
            let mut key_event = KeyEvent::with_details(key, code, modifiers, false, event_target)
                .with_composing(composing);
            let writes_before = with_state(State::write_witness);
            let revision_before = with_state(|state| state.next_tree_revision);
            let _phase = self.enter_event_phase();
            let mut report = TurnReport::default();
            let mut stopped = false;

            for slot in &path {
                if let Some(stop) = self.run_keyup_event(
                    *slot,
                    EventKind::KeyUpCapture,
                    &mut key_event,
                    &mut report,
                )? && stop
                {
                    stopped = true;
                    break;
                }
            }
            if !stopped {
                for slot in path.iter().rev() {
                    if let Some(stop) =
                        self.run_keyup_event(*slot, EventKind::KeyUp, &mut key_event, &mut report)?
                    {
                        stopped = stop;
                        break;
                    }
                }
            }
            if !stopped {
                for slot in path.iter().rev().skip(1) {
                    if let Some(stop) = self.run_keyup_event(
                        *slot,
                        EventKind::KeyUpBubble,
                        &mut key_event,
                        &mut report,
                    )? && stop
                    {
                        stopped = true;
                        break;
                    }
                }
            }
            let mut nested_finalized = false;
            if key == Key::Space {
                let pending_press = with_state(|state| state.pointer.keyboard_press.take());
                if !stopped
                    && !key_event.is_consumed()
                    && !key_event.prevents_default()
                    && report.is_ok()
                    && !self.turn_budget_exceeded()
                    && let Some(press) = pending_press
                    && press.element == element
                    && with_state(|state| {
                        state.element_is_current(element, press.node)
                            && !state.element_activation_blocked(element)
                            && state.is_button_role(element)
                            && (state.has_click_handler(element)
                                || state.is_submit_button(element)
                                || state.is_reset_button(element))
                    })
                {
                    let (activated, done) =
                        self.activate_element(element, EventSource::Keyboard)?;
                    report.absorb(activated);
                    nested_finalized = done;
                }
            }
            report.extend_outcome(key_event.is_consumed(), key_event.prevents_default());
            with_state(|state| state.phase = Phase::Idle);
            if nested_finalized {
                self.drain_turn_state(&mut report);
                self.drain_queued_intents(&mut report);
            } else {
                self.finish_turn_committed(&mut report);
            }
            let committed = with_state(|state| state.next_tree_revision) != revision_before;
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    pub(super) fn run_keyup_event(
        &mut self,
        element: usize,
        kind: EventKind,
        key_event: &mut KeyEvent,
        report: &mut TurnReport,
    ) -> Result<Option<bool>, DispatchError> {
        let Some((event_id, event)) = with_state(|state| state.take_element_event(element, kind))
        else {
            return Ok(None);
        };
        let node = with_state(|state| state.elements[element].id);
        key_event.set_current_target(EventTarget::Node(node));
        let result = invoke_event(event_id, event, |event| match event {
            Event::KeyUp(handler) | Event::KeyUpCapture(handler) | Event::KeyUpBubble(handler) => {
                handler(key_event)
            }
            _ => HandlerOutcome::Ok,
        });
        let stop = record_handler_stop(result, report)
            || key_event.is_consumed()
            || self.turn_budget_exceeded();
        Ok(Some(stop))
    }

    /// 显式派发一次 `on:beforeinput` 可取消编辑事件。
    pub fn dispatch_before_input_node(
        &mut self,
        node: NodeId,
        input_type: &str,
        data: Option<&str>,
        source: EventSource,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            if with_state(|state| state.element_effectively_disabled(element)) {
                return Ok(TurnReport::default());
            }
            let tree = with_state(|state| state.tree_for_element(element));
            let frames = CommittedFrameBaseline::capture();
            let writes_before = with_state(State::write_witness);
            let mut report = TurnReport::default();
            if let Some((event_id, event)) =
                with_state(|state| state.take_element_event(element, EventKind::BeforeInput))
            {
                let mut payload =
                    BeforeInputEvent::new(source, node, input_type, data.map(ToOwned::to_owned));
                let _phase = self.enter_event_phase();
                let outcome = invoke_before_input_event(event_id, event, &mut payload);
                record_handler_outcome(outcome, &mut report);
                report.extend_outcome(payload.is_consumed(), payload.prevents_default());
                with_state(|state| state.phase = Phase::Idle);
            }
            let committed = self.finish_turn_committed(&mut report);
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 沿祖先链冒泡派发 `copy` / `cut` / `paste` 剪贴板事件。
    ///
    /// 返回 `(TurnReport, Option<String>)`：`copy`/`cut` 返回最终应写入系统剪贴板的文本
    /// （默认取 `<text-input>` 当前选区，处理器可经 [`ClipboardEvent::set_text`] 覆写）；
    /// `paste` 若未被消费/阻止默认且目标为可编辑 `<text-input>`，则将最终文本插入编辑器。
    pub fn dispatch_clipboard_node(
        &mut self,
        node: NodeId,
        action: ClipboardAction,
        text: Option<&str>,
    ) -> Result<(TurnReport, Option<String>), DispatchError> {
        self.dispatch_clipboard_node_inner(node, action, text, |_| true)
    }

    /// 沿祖先链冒泡派发 `cut` 事件，仅在未取消且 `commit_write` 确认成功写入宿主剪贴板后
    /// 才删除当前选区，保证剪贴板写入失败或无提供者时不丢失用户文本。
    pub fn dispatch_clipboard_cut_with_writer<F>(
        &mut self,
        node: NodeId,
        commit_write: F,
    ) -> Result<(TurnReport, Option<String>), DispatchError>
    where
        F: FnOnce(&str) -> bool,
    {
        self.dispatch_clipboard_node_inner(node, ClipboardAction::Cut, None, commit_write)
    }

    fn dispatch_clipboard_node_inner<F>(
        &mut self,
        node: NodeId,
        action: ClipboardAction,
        text: Option<&str>,
        commit_write: F,
    ) -> Result<(TurnReport, Option<String>), DispatchError>
    where
        F: FnOnce(&str) -> bool,
    {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            if with_state(|state| state.element_effectively_disabled(element)) {
                return Ok((TurnReport::default(), None));
            }
            let tree = with_state(|state| state.tree_for_element(element));
            let frames = CommittedFrameBaseline::capture();
            let initial_text = match (action, text) {
                (_, Some(explicit)) => Some(explicit.to_owned()),
                (ClipboardAction::Copy, None) => with_state(|state| {
                    let is_password = state
                        .element_attr_bool(element, "password")
                        .unwrap_or(false);
                    if is_password {
                        return None;
                    }
                    match state.element_local(element) {
                        LocalState::TextInput(editor) => editor.selection.and_then(|(s, e)| {
                            (s < e).then(|| editor.value.chars().skip(s).take(e - s).collect())
                        }),
                        _ => None,
                    }
                }),
                (ClipboardAction::Cut, None) => with_state(|state| {
                    let is_password = state
                        .element_attr_bool(element, "password")
                        .unwrap_or(false);
                    let editable = state
                        .require_editable_text_input(node, element, NodeOperation::Backspace)
                        .is_ok()
                        && state.has_event(element, EventKind::Input);
                    if is_password || !editable {
                        return None;
                    }
                    match state.element_local(element) {
                        LocalState::TextInput(editor) => editor.selection.and_then(|(s, e)| {
                            (s < e).then(|| editor.value.chars().skip(s).take(e - s).collect())
                        }),
                        _ => None,
                    }
                }),
                (ClipboardAction::Paste, None) => None,
            };
            let kind = match action {
                ClipboardAction::Copy => EventKind::Copy,
                ClipboardAction::Cut => EventKind::Cut,
                ClipboardAction::Paste => EventKind::Paste,
            };
            let path = with_state(|state| state.element_path(element));
            let mut payload = ClipboardEvent::new(node, initial_text);
            let writes_before = with_state(State::write_witness);
            let mut report = TurnReport::default();
            let _phase = self.enter_event_phase();
            for slot in path.into_iter().rev() {
                let Some((event_id, event)) =
                    with_state(|state| state.take_element_event(slot, kind))
                else {
                    continue;
                };
                let current_node = with_state(|state| state.elements[slot].id);
                payload.set_current_target(current_node);
                let outcome = invoke_clipboard_event(event_id, event, &mut payload);
                let stop = record_handler_stop(outcome, &mut report)
                    || payload.is_consumed()
                    || self.turn_budget_exceeded();
                if stop {
                    break;
                }
            }
            report.extend_outcome(payload.is_consumed(), payload.prevents_default());
            let mut final_text = payload.text().map(ToOwned::to_owned);
            let mut nested_finalized = false;
            if !payload.is_consumed()
                && !payload.prevents_default()
                && report.is_ok()
                && with_state(|state| {
                    matches!(state.element_local(element), LocalState::TextInput(_))
                })
            {
                match action {
                    ClipboardAction::Paste => {
                        if let Some(paste_text) = final_text.as_deref()
                            && !paste_text.is_empty()
                            && let Ok((edit_report, finalized)) = self.apply_text_edit(
                                node,
                                element,
                                NodeOperation::InsertText,
                                Edit::Insert(paste_text),
                                EventSource::Keyboard,
                                false,
                            )
                        {
                            report.absorb(edit_report);
                            nested_finalized = finalized;
                        }
                    }
                    ClipboardAction::Cut => {
                        let cut_range = with_state(|state| {
                            let editable = state
                                .require_editable_text_input(
                                    node,
                                    element,
                                    NodeOperation::Backspace,
                                )
                                .is_ok()
                                && state.has_event(element, EventKind::Input);
                            let is_password = state
                                .element_attr_bool(element, "password")
                                .unwrap_or(false);
                            if !editable || is_password {
                                return None;
                            }
                            state.element_text_selection(element).filter(|(s, e)| s < e)
                        });
                        let mut cut_committed = false;
                        if let Some((start, end)) = cut_range
                            && let Some(cut_text) = final_text.as_deref()
                            && !cut_text.is_empty()
                            && commit_write(cut_text)
                            && let Ok((edit_report, finalized)) = self.apply_text_edit(
                                node,
                                element,
                                NodeOperation::Backspace,
                                Edit::DeleteRange(start, end),
                                EventSource::Keyboard,
                                false,
                            )
                        {
                            report.absorb(edit_report);
                            nested_finalized = finalized;
                            cut_committed = true;
                        }
                        if !cut_committed {
                            final_text = None;
                        }
                    }
                    ClipboardAction::Copy => {}
                }
            }
            with_state(|state| state.phase = Phase::Idle);
            if nested_finalized {
                self.drain_turn_state(&mut report);
                self.drain_queued_intents(&mut report);
            } else {
                let committed = self.finish_turn_committed(&mut report);
                let handler_wrote = with_state(State::write_witness) != writes_before;
                let diff = frames.diff_since(tree);
                if diff.moved || (committed && handler_wrote) {
                    report.mark_changed();
                }
                report.merge_reveal(diff.reveal);
            }
            Ok((report, final_text))
        })
    }

    /// 向节点派发 `on:selectionchange` 事件。
    pub fn dispatch_selection_change_node(
        &mut self,
        node: NodeId,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            let tree = with_state(|state| state.tree_for_element(element));
            let frames = CommittedFrameBaseline::capture();
            let writes_before = with_state(State::write_witness);
            let mut report = TurnReport::default();
            let _phase = self.enter_event_phase();
            self.fire_selection_change_slot(element, &mut report);
            with_state(|state| state.phase = Phase::Idle);
            let committed = self.finish_turn_committed(&mut report);
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 内部助手：若元素挂载了 `on:selectionchange`，以当前光标/选区派发一次。
    pub(super) fn fire_selection_change_slot(&mut self, element: usize, report: &mut TurnReport) {
        let Some((event_id, event)) =
            with_state(|state| state.take_element_event(element, EventKind::SelectionChange))
        else {
            return;
        };
        let (node, caret, anchor, selection) = with_state(|state| {
            let node = state.elements[element].id;
            match state.element_local(element) {
                LocalState::TextInput(editor) => {
                    (node, editor.caret, editor.anchor, editor.selection)
                }
                _ => (node, 0, 0, None),
            }
        });
        let mut payload = SelectionChangeEvent::new(node, caret, anchor, selection);
        let outcome = invoke_selection_change_event(event_id, event, &mut payload);
        record_handler_outcome(outcome, report);
        report.extend_outcome(payload.is_consumed(), payload.prevents_default());
    }

    /// 派发 `on:scroll` 或 `on:scrollend` 滚动事件。
    #[allow(clippy::too_many_arguments)]
    pub fn dispatch_scroll_node(
        &mut self,
        node: NodeId,
        scroll_x: f32,
        scroll_y: f32,
        scroll_width: f32,
        scroll_height: f32,
        client_width: f32,
        client_height: f32,
        ended: bool,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            let tree = with_state(|state| state.tree_for_element(element));
            let frames = CommittedFrameBaseline::capture();
            let writes_before = with_state(State::write_witness);
            let mut report = TurnReport::default();
            let kind = if ended {
                EventKind::ScrollEnd
            } else {
                EventKind::Scroll
            };
            if let Some((event_id, event)) =
                with_state(|state| state.take_element_event(element, kind))
            {
                let mut payload = ScrollEvent::new(
                    node,
                    scroll_x,
                    scroll_y,
                    scroll_width,
                    scroll_height,
                    client_width,
                    client_height,
                );
                let _phase = self.enter_event_phase();
                let outcome = invoke_scroll_event(event_id, event, &mut payload);
                record_handler_outcome(outcome, &mut report);
                report.extend_outcome(payload.is_consumed(), payload.prevents_default());
                with_state(|state| state.phase = Phase::Idle);
            }
            let committed = self.finish_turn_committed(&mut report);
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 派发单元素的 `on:resize` 事件。
    pub fn dispatch_resize_node(
        &mut self,
        node: NodeId,
        width: f32,
        height: f32,
        content_width: f32,
        content_height: f32,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            let tree = with_state(|state| state.tree_for_element(element));
            let frames = CommittedFrameBaseline::capture();
            let writes_before = with_state(State::write_witness);
            let mut report = TurnReport::default();
            if let Some((event_id, event)) =
                with_state(|state| state.take_element_event(element, EventKind::Resize))
            {
                let mut payload =
                    ResizeEvent::new(node, width, height, content_width, content_height);
                let _phase = self.enter_event_phase();
                let outcome = invoke_resize_event(event_id, event, &mut payload);
                record_handler_outcome(outcome, &mut report);
                report.extend_outcome(payload.is_consumed(), payload.prevents_default());
                with_state(|state| state.phase = Phase::Idle);
            }
            let committed = self.finish_turn_committed(&mut report);
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 判断指定元素是否需要由宿主同步几何（已绑定 `ElementRef` 或监听 `on:resize`）。
    ///
    /// 宿主据此跳过海量未观测节点的几何构造与哈希表写入。
    pub fn is_geometry_observed(&self, node: NodeId) -> bool {
        let state = self.state.borrow();
        let Some(element) = state.element_slot(node) else {
            return false;
        };
        if !state.element_is_mounted(element) {
            return false;
        }
        !state.elements[element].element_refs.is_empty()
            || state.has_event(element, EventKind::Resize)
    }

    /// 将宿主或场景产出的最新布局与滚动几何同步回运行时，并为尺寸变化且注册了
    /// `on:resize` 的存活元素派发 [`ResizeEvent`]。
    ///
    /// 同步完成后，组件可经 [`crate::ElementRef::rect`]、[`crate::ElementRef::geometry`]、
    /// [`crate::ElementRef::scroll_offset`] 等方法读取最新几何。
    pub fn sync_element_geometries(
        &mut self,
        entries: impl IntoIterator<Item = (NodeId, crate::element_ref::ElementGeometry)>,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let mut resized: Vec<(usize, NodeId, crate::element_ref::ElementGeometry)> = Vec::new();
            with_state(|state| {
                for (node, geom) in entries {
                    let Some(element) = state.element_slot(node) else {
                        continue;
                    };
                    if !state.element_is_mounted(element) {
                        continue;
                    }
                    let has_resize = state.has_event(element, EventKind::Resize);
                    let has_ref = !state.elements[element].element_refs.is_empty();
                    if !has_resize && !has_ref {
                        continue;
                    }
                    let prev = state.element_geometries.insert(node, geom);
                    if !has_resize {
                        continue;
                    }
                    let size_changed = match prev {
                        None => true,
                        Some(old) => {
                            old.rect.width() != geom.rect.width()
                                || old.rect.height() != geom.rect.height()
                                || old.content_rect.width() != geom.content_rect.width()
                                || old.content_rect.height() != geom.content_rect.height()
                        }
                    };
                    if size_changed {
                        resized.push((element, node, geom));
                    }
                }
            });
            if resized.is_empty() {
                return Ok(TurnReport::default());
            }
            let frames = CommittedFrameBaseline::capture();
            let writes_before = with_state(State::write_witness);
            let mut report = TurnReport::default();
            let _phase = self.enter_event_phase();
            for (element, node, geom) in resized {
                if !with_state(|state| state.element_is_current(element, node)) {
                    continue;
                }
                let Some((event_id, event)) =
                    with_state(|state| state.take_element_event(element, EventKind::Resize))
                else {
                    continue;
                };
                let mut payload = ResizeEvent::new(
                    node,
                    geom.rect.width(),
                    geom.rect.height(),
                    geom.content_rect.width(),
                    geom.content_rect.height(),
                );
                let outcome = invoke_resize_event(event_id, event, &mut payload);
                record_handler_outcome(outcome, &mut report);
            }
            with_state(|state| state.phase = Phase::Idle);
            let committed = self.finish_turn_committed(&mut report);
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since_all();
            if diff.moved || (committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 组合中的候选 Enter 与取消 Escape 在用户 key handler 之前被消费；
    /// 候选文本由 IME 随后通过 compositionend/`compose_commit` 确认。
    /// 其他键仍按普通路由派发。未消费的 Enter 才是表单提交命令。
    pub fn keydown(&mut self, label: &str, key: Key) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "keydown target not found",
            "keydown target not found",
            move |runtime, node| runtime.keydown_node(node, key),
        )
    }

    /// 按 Node ID 派发 keydown；组合中的 Enter/Escape 仍然优先被编辑器消费。
    /// 已解析目标的直接 keydown：只运行节点自己的普通 handler，不回溯祖先。
    pub fn keydown_node(&mut self, node: NodeId, key: Key) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        self.keydown_node_inner(node, key)
    }

    /// keydown 的本地处理；路由默认与排队 Intent 在 turn 内复用。
    pub(super) fn keydown_node_inner(
        &mut self,
        node: NodeId,
        key: Key,
    ) -> Result<TurnReport, DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            if with_state(|state| state.element_effectively_disabled(element)) {
                return Ok(TurnReport::default());
            }
            let tree = with_state(|state| state.tree_for_element(element));
            // 收尾 flush 可能发布早先失败 turn 保留的帧；turn 开始时的已提交
            // 影子才是宿主看到的上一次提交，也是 changed/reveal 的基线。
            let frames = CommittedFrameBaseline::capture();
            let writes_before = with_state(State::write_witness);
            if with_state(|state| state.element_local(element).is_composing()) {
                let mut report = TurnReport::default();
                if key == Key::Escape {
                    let _phase = self.enter_event_phase();
                    if let Err(error) = self.cancel_composition(node, element) {
                        with_state(|state| state.phase = Phase::Idle);
                        return Err(error);
                    }
                }
                report.set_outcome(true, false);
                with_state(|state| state.phase = Phase::Idle);
                let any_committed = self.finish_turn_committed(&mut report);
                // 取消组合的本地 preedit 移除只有在收尾提交后才进入呈现；
                // 取消 handler 留下刷新前故障时没有新帧，不能请求显露。
                let handler_wrote = with_state(State::write_witness) != writes_before;
                let diff = frames.diff_since(tree);
                if diff.moved || (any_committed && handler_wrote) {
                    report.mark_changed();
                }
                report.merge_reveal(diff.reveal);
                return Ok(report);
            }
            let (event_id, event) =
                self.take_node_event(node, element, EventKind::KeyDown, NodeOperation::KeyDown)?;
            // 直接原语的路由节点就是 handler 的 target；它与路由 keydown
            // 的节点目标一致，不能沿用 `KeyEvent::new` 的 App 初始目标。
            let mut key_event = KeyEvent::with_details(
                key,
                Code::Other(0),
                Modifiers::new(false, false, false, false),
                false,
                EventTarget::Node(node),
            );
            let outcome = invoke_event(event_id, event, |event| match event {
                Event::KeyDown(handler) => handler(&mut key_event),
                _ => HandlerOutcome::Ok,
            });
            let mut report = TurnReport::default();
            match outcome {
                Ok(HandlerOutcome::Ok) => {}
                Ok(HandlerOutcome::Err(error)) => {
                    report.push_error(TurnError::HandlerFailed(error));
                }
                Err(panic) => report.push_error(TurnError::HandlerPanicked(panic)),
            }
            report.set_outcome(
                key_event.is_consumed()
                    || report
                        .errors()
                        .iter()
                        .any(|error| matches!(error, TurnError::HandlerPanicked(_))),
                key_event.prevents_default(),
            );
            with_state(|state| state.phase = Phase::Idle);
            let any_committed = self.finish_turn_committed(&mut report);
            // 直接 keydown 与路由 keydown 相同：变化与显露都只取已提交
            // 影子；刷新之前失败的收尾没有新帧。空 handler 与恢复的相同
            // 帧不推进已提交呈现，保持沉默；同一收尾发布的保留帧是呈现
            // 变化，即使它在被路由元素之外。
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (any_committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 取事件槽、运行 handler、无条件放回；handler 结果与 panic 一起返回。
    ///
    /// 预算耗尽时跳过 handler，由 turn 收尾报告 `BudgetExceeded`。
    pub(super) fn invoke_element_outcome(
        &mut self,
        element: usize,
        kind: EventKind,
        invoke: impl FnOnce(&mut Event) -> HandlerOutcome,
    ) -> Option<Result<HandlerOutcome, PanicInfo>> {
        let (id, mut event) = with_state(|state| state.take_element_event(element, kind))?;
        let outcome = if self.charge_handler() {
            Ok(HandlerOutcome::Ok)
        } else {
            catch_panic(|| invoke(&mut event))
        };
        with_state(|state| state.put_event(id, event));
        Some(outcome)
    }

    /// 进入 Event 阶段；返回的 guard 在退出（含提前返回与 unwind）时恢复
    /// 进入前的阶段。
    ///
    /// 事件入口在进入阶段后仍可能因内建默认被拒绝而提前返回（例如没有
    /// `on:input` 的文本输入上的 Backspace/Delete）。阶段必须与事件槽一起
    /// 恢复，否则后续直接原语会一直看到 [`DispatchError::Reentrant`]，排队
    /// Intent 也永远等不到 Idle。正常路径仍在 flush 前显式回到 Idle，guard
    /// 只兜住没有走到收尾的出口。
    #[must_use = "the guard restores the previous phase on drop"]
    pub(super) fn enter_event_phase(&self) -> PhaseGuard {
        let guard = PhaseGuard::enter(Phase::Event);
        with_state(|state| {
            state.fault = None;
            state.write_error = None;
        });
        guard
    }
}
