//! runtime `input` 子模块。
//!
//! 输入层：指针/键盘/加速器路由、事件阶段、Intent 派发与 hover/press 状态转移。

use super::observe::*;
use super::text::*;
use super::turn::*;
use super::*;

impl State {
    pub(super) fn take_element_event(
        &mut self,
        element: usize,
        kind: EventKind,
    ) -> Option<(usize, Event)> {
        let event = self.element_events(element).iter().copied().find(|id| {
            self.events
                .get(*id)
                .and_then(Option::as_ref)
                .is_some_and(|event| event_kind(event) == kind)
        })?;
        Some((event, self.events.get_mut(event)?.take()?))
    }
}

/// 一次性事实派发的载荷；槽位取出后的 `Event` 与它配对调用。
pub(super) enum FactPayload {
    AnchorVisibility(AnchorVisibilityEvent),
    AnchorLost(AnchorLostEvent),
    WindowHidden(WindowHiddenEvent),
    WindowClosed(WindowClosedEvent),
    EnterFinished(EnterFinishedEvent),
    ExitFinished(ExitFinishedEvent),
}

/// 运行一个已经取出的生命周期事实槽，并把槽放回。
///
/// 事实不读取 `EventFlow`：载荷没有可修改的传播位，返回值统一归一为
/// [`HandlerOutcome`]。panic 被 contain，槽位与阶段恢复由调用方的 turn
/// 作用域保证。
/// 一次事实槽调用的结果。
pub(super) enum FactInvocation {
    /// 处理器已经运行，携带它的归一化结果。
    Ran(HandlerOutcome),
    /// 本 turn 的处理器预算已用尽；事件已放回元素，下一次宿主结算可重试。
    Deferred,
}

pub(super) fn invoke_fact_event(
    event_id: usize,
    mut event: Event,
    payload: &mut FactPayload,
) -> Result<FactInvocation, zenui_core::PanicInfo> {
    if charge_handler_slot() {
        with_state(|state| state.put_event(event_id, event));
        return Ok(FactInvocation::Deferred);
    }
    let outcome = catch_panic(|| match (&mut event, payload) {
        (Event::AnchorVisibility(handler), FactPayload::AnchorVisibility(payload)) => {
            handler(payload)
        }
        (Event::AnchorLost(handler), FactPayload::AnchorLost(payload)) => handler(payload),
        (Event::WindowHidden(handler), FactPayload::WindowHidden(payload)) => handler(payload),
        (Event::WindowClosed(handler), FactPayload::WindowClosed(payload)) => handler(payload),
        (Event::EnterFinished(handler), FactPayload::EnterFinished(payload)) => handler(payload),
        (Event::ExitFinished(handler), FactPayload::ExitFinished(payload)) => handler(payload),
        _ => HandlerOutcome::Ok,
    });
    with_state(|state| state.put_event(event_id, event));
    outcome.map(FactInvocation::Ran)
}

pub(super) fn event_kind(event: &Event) -> EventKind {
    match event {
        Event::Click(_) => EventKind::Click,
        Event::ClickCapture(_) => EventKind::ClickCapture,
        Event::ClickBubble(_) => EventKind::ClickBubble,
        Event::DblClick(_) => EventKind::DblClick,
        Event::ContextMenu(_) => EventKind::ContextMenu,
        Event::ContextMenuCapture(_) => EventKind::ContextMenuCapture,
        Event::ContextMenuBubble(_) => EventKind::ContextMenuBubble,
        Event::Input(_) => EventKind::Input,
        Event::Change(_) => EventKind::Change,
        Event::Submit(_) => EventKind::Submit,
        Event::Reset(_) => EventKind::Reset,
        Event::KeyDown(_) => EventKind::KeyDown,
        Event::KeyDownCapture(_) => EventKind::KeyDownCapture,
        Event::KeyDownBubble(_) => EventKind::KeyDownBubble,
        Event::KeyUp(_) => EventKind::KeyUp,
        Event::KeyUpCapture(_) => EventKind::KeyUpCapture,
        Event::KeyUpBubble(_) => EventKind::KeyUpBubble,
        Event::Focus(_) => EventKind::Focus,
        Event::Blur(_) => EventKind::Blur,
        Event::FocusIn(_) => EventKind::FocusIn,
        Event::FocusOut(_) => EventKind::FocusOut,
        Event::CompositionStart(_) => EventKind::CompositionStart,
        Event::CompositionUpdate(_) => EventKind::CompositionUpdate,
        Event::CompositionEnd(_) => EventKind::CompositionEnd,
        Event::CompositionCancel(_) => EventKind::CompositionCancel,
        Event::BeforeInput(_) => EventKind::BeforeInput,
        Event::Copy(_) => EventKind::Copy,
        Event::Paste(_) => EventKind::Paste,
        Event::Cut(_) => EventKind::Cut,
        Event::SelectionChange(_) => EventKind::SelectionChange,
        Event::Scroll(_) => EventKind::Scroll,
        Event::ScrollEnd(_) => EventKind::ScrollEnd,
        Event::Resize(_) => EventKind::Resize,
        Event::PointerDown(_) => EventKind::PointerDown,
        Event::PointerDownCapture(_) => EventKind::PointerDownCapture,
        Event::PointerDownBubble(_) => EventKind::PointerDownBubble,
        Event::PointerMove(_) => EventKind::PointerMove,
        Event::PointerMoveCapture(_) => EventKind::PointerMoveCapture,
        Event::PointerMoveBubble(_) => EventKind::PointerMoveBubble,
        Event::PointerUp(_) => EventKind::PointerUp,
        Event::PointerUpCapture(_) => EventKind::PointerUpCapture,
        Event::PointerUpBubble(_) => EventKind::PointerUpBubble,
        Event::PointerCancel(_) => EventKind::PointerCancel,
        Event::PointerCancelCapture(_) => EventKind::PointerCancelCapture,
        Event::PointerCancelBubble(_) => EventKind::PointerCancelBubble,
        Event::PointerEnter(_) => EventKind::PointerEnter,
        Event::PointerLeave(_) => EventKind::PointerLeave,
        Event::LostPointerCapture(_) => EventKind::LostPointerCapture,
        Event::GestureTap(_) => EventKind::GestureTap,
        Event::GestureLongPress(_) => EventKind::GestureLongPress,
        Event::GesturePanStart(_) => EventKind::GesturePanStart,
        Event::GesturePanMove(_) => EventKind::GesturePanMove,
        Event::GesturePanEnd(_) => EventKind::GesturePanEnd,
        Event::GesturePanCancel(_) => EventKind::GesturePanCancel,
        Event::GesturePinchStart(_) => EventKind::GesturePinchStart,
        Event::GesturePinchMove(_) => EventKind::GesturePinchMove,
        Event::GesturePinchEnd(_) => EventKind::GesturePinchEnd,
        Event::GesturePinchCancel(_) => EventKind::GesturePinchCancel,
        Event::Wheel(_) => EventKind::Wheel,
        Event::WheelCapture(_) => EventKind::WheelCapture,
        Event::WheelBubble(_) => EventKind::WheelBubble,
        Event::AnchorVisibility(_) => EventKind::AnchorVisibility,
        Event::AnchorLost(_) => EventKind::AnchorLost,
        Event::WindowHidden(_) => EventKind::WindowHidden,
        Event::WindowClosed(_) => EventKind::WindowClosed,
        Event::EnterFinished(_) => EventKind::EnterFinished,
        Event::ExitFinished(_) => EventKind::ExitFinished,
    }
}

/// 事件槽的 `take → catch → put`：handler panic 时槽位也必须回到运行时。
///
/// 事件槽是所有元素事件处理器的统一入口，handler 预算在这里计数；超限后
/// 不再运行用户代码，turn 收尾报告 `BudgetExceeded`。
pub(super) fn invoke_event(
    event_id: usize,
    mut event: Event,
    invoke: impl FnOnce(&mut Event) -> HandlerOutcome,
) -> Result<HandlerOutcome, PanicInfo> {
    if charge_handler_slot() {
        with_state(|state| state.put_event(event_id, event));
        return Ok(HandlerOutcome::Ok);
    }
    let outcome = catch_panic(|| invoke(&mut event));
    with_state(|state| state.put_event(event_id, event));
    outcome
}

/// click 家族槽返回 `HandlerOutcome`；event 槽在 panic 后也必须放回。
pub(super) fn invoke_click_event(
    event_id: usize,
    event: Event,
    click: &mut ClickEvent,
) -> Result<HandlerOutcome, PanicInfo> {
    invoke_event(event_id, event, |event| match event {
        Event::Click(handler)
        | Event::ClickCapture(handler)
        | Event::ClickBubble(handler)
        | Event::DblClick(handler) => handler(click),
        _ => HandlerOutcome::Ok,
    })
}

pub(super) fn invoke_input_event(
    event_id: usize,
    event: Event,
    input: &mut InputEvent,
) -> Result<HandlerOutcome, PanicInfo> {
    invoke_event(event_id, event, |event| match event {
        Event::Input(handler) => handler(input),
        _ => HandlerOutcome::Ok,
    })
}

pub(super) fn invoke_change_event(
    event_id: usize,
    event: Event,
    change: &mut ChangeEvent,
) -> Result<HandlerOutcome, PanicInfo> {
    invoke_event(event_id, event, |event| match event {
        Event::Change(handler) => handler(change),
        _ => HandlerOutcome::Ok,
    })
}

/// 指针槽统一入口；13 个变体共享同一份 payload。
pub(super) fn invoke_pointer_event(
    event_id: usize,
    event: Event,
    pointer: &mut zenui_view::PointerEvent,
) -> Result<HandlerOutcome, PanicInfo> {
    invoke_event(event_id, event, |event| match event {
        Event::PointerDown(handler)
        | Event::PointerDownCapture(handler)
        | Event::PointerDownBubble(handler)
        | Event::PointerMove(handler)
        | Event::PointerMoveCapture(handler)
        | Event::PointerMoveBubble(handler)
        | Event::PointerUp(handler)
        | Event::PointerUpCapture(handler)
        | Event::PointerUpBubble(handler)
        | Event::PointerCancel(handler)
        | Event::PointerCancelCapture(handler)
        | Event::PointerCancelBubble(handler)
        | Event::PointerEnter(handler)
        | Event::PointerLeave(handler)
        | Event::LostPointerCapture(handler) => handler(pointer),
        _ => HandlerOutcome::Ok,
    })
}

pub(super) fn invoke_before_input_event(
    event_id: usize,
    event: Event,
    before: &mut BeforeInputEvent,
) -> Result<HandlerOutcome, PanicInfo> {
    invoke_event(event_id, event, |event| match event {
        Event::BeforeInput(handler) => handler(before),
        _ => HandlerOutcome::Ok,
    })
}

pub(super) fn invoke_clipboard_event(
    event_id: usize,
    event: Event,
    clipboard: &mut ClipboardEvent,
) -> Result<HandlerOutcome, PanicInfo> {
    invoke_event(event_id, event, |event| match event {
        Event::Copy(handler) | Event::Paste(handler) | Event::Cut(handler) => handler(clipboard),
        _ => HandlerOutcome::Ok,
    })
}

pub(super) fn invoke_selection_change_event(
    event_id: usize,
    event: Event,
    selection: &mut SelectionChangeEvent,
) -> Result<HandlerOutcome, PanicInfo> {
    invoke_event(event_id, event, |event| match event {
        Event::SelectionChange(handler) => handler(selection),
        _ => HandlerOutcome::Ok,
    })
}

pub(super) fn invoke_scroll_event(
    event_id: usize,
    event: Event,
    scroll: &mut ScrollEvent,
) -> Result<HandlerOutcome, PanicInfo> {
    invoke_event(event_id, event, |event| match event {
        Event::Scroll(handler) | Event::ScrollEnd(handler) => handler(scroll),
        _ => HandlerOutcome::Ok,
    })
}

pub(super) fn invoke_resize_event(
    event_id: usize,
    event: Event,
    resize: &mut ResizeEvent,
) -> Result<HandlerOutcome, PanicInfo> {
    invoke_event(event_id, event, |event| match event {
        Event::Resize(handler) => handler(resize),
        _ => HandlerOutcome::Ok,
    })
}

/// 手势槽统一入口；tap、long-press、pan 与 pinch 共享同一份 payload。
pub(super) fn invoke_gesture_event(
    event_id: usize,
    event: Event,
    gesture: &mut zenui_view::GestureEvent,
) -> Result<HandlerOutcome, PanicInfo> {
    invoke_event(event_id, event, |event| match event {
        Event::GestureTap(handler)
        | Event::GestureLongPress(handler)
        | Event::GesturePanStart(handler)
        | Event::GesturePanMove(handler)
        | Event::GesturePanEnd(handler)
        | Event::GesturePanCancel(handler)
        | Event::GesturePinchStart(handler)
        | Event::GesturePinchMove(handler)
        | Event::GesturePinchEnd(handler)
        | Event::GesturePinchCancel(handler) => handler(gesture),
        _ => HandlerOutcome::Ok,
    })
}

/// 滚轮槽统一入口。
pub(super) fn invoke_wheel_event(
    event_id: usize,
    event: Event,
    wheel: &mut zenui_view::WheelEvent,
) -> Result<HandlerOutcome, PanicInfo> {
    invoke_event(event_id, event, |event| match event {
        Event::Wheel(handler) | Event::WheelCapture(handler) | Event::WheelBubble(handler) => {
            handler(wheel)
        }
        _ => HandlerOutcome::Ok,
    })
}

impl Runtime {
    /// 指针点击：解析到元素后走 closest-wins 路由，并返回 turn 报告。
    pub fn click_text(&mut self, text: &str) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Text(text.to_owned()),
            "click target not found",
            "click target not found",
            Self::activate_node,
        )
    }

    /// 指针点击：解析到元素后走 closest-wins 路由，并返回 turn 报告。
    pub fn click_label(&mut self, label: &str) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "click target not found",
            "click target not found",
            Self::activate_node,
        )
    }

    /// 已解析目标的直接 click：只运行该元素自己的 click handler 与节点默认。
    ///
    /// 不回溯祖先、不执行 capture/bubble、不触发表单提交；需要完整路由时用
    /// [`Self::activate_node`] 或 `dispatch_intent`。
    pub fn click_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            if with_state(|state| state.element_effectively_disabled(element)) {
                return Ok(TurnReport::default());
            }
            let tree = with_state(|state| state.tree_for_element(element));
            // 收尾 flush 可能发布早先失败 turn 保留的帧；turn 开始时的已提交
            // 影子才是宿主看到的上一次提交。
            let frames = CommittedFrameBaseline::capture();
            // 直接原语只接受自身有 click 处理器或节点内建默认的元素；
            // 普通容器需要完整路由，回到 activate_node。
            let handled = with_state(|state| {
                state.has_click_handler(element)
                    || state.element_tag(element) == "checkbox"
                    || state.is_submit_button(element)
                    || state.is_reset_button(element)
            });
            if !handled {
                return Err(DispatchError::WrongKind {
                    node,
                    operation: NodeOperation::Click,
                });
            }
            let mut click = ClickEvent::new(
                EventSource::Accessibility,
                node,
                None,
                None,
                1,
                None,
                Modifiers::default(),
            );
            let _phase = self.enter_event_phase();
            // 与 route_click 相同：节点默认可能在自己的收尾里先提交处理器
            // 写入，外层 finish_turn 只剩零 revision 差。证据在收尾 flush
            // 之后才比较，memo 链的后续传播才会计入。
            let writes_before = with_state(State::write_witness);
            let revision_before = with_state(|state| state.next_tree_revision);
            let mut report = TurnReport::default();
            let stop = self
                .run_click_event(element, EventKind::Click, &mut click, &mut report)?
                .unwrap_or(false);
            // 直接原语只跳过路由，不改变默认动作的门：与路由激活一样，
            // consume/prevent_default 都阻止节点默认。提交按钮的内建默认
            // 同样放行，辅助技术的 Invoke 因此能提交表单。
            let mut nested_finalized = false;
            if !stop && !click.is_consumed() && !click.prevents_default() && report.is_ok() {
                nested_finalized = self.apply_click_default(
                    element,
                    true,
                    EventSource::Accessibility,
                    1,
                    &mut report,
                )?;
            }
            report.extend_outcome(click.is_consumed(), click.prevents_default());
            with_state(|state| state.phase = Phase::Idle);
            if nested_finalized {
                // 复选默认的 change turn 已经刷新并结算了本 turn；直接
                // click 只补一次幂等的 record drain，不再重跑刷新。
                self.drain_turn_state(&mut report);
                self.drain_queued_intents(&mut report);
            } else {
                self.finish_turn_committed(&mut report);
            }
            let turn_committed = with_state(|state| state.next_tree_revision) != revision_before;
            let handler_wrote = with_state(State::write_witness) != writes_before;
            // 嵌套默认可能已经提交了整个 turn，使收尾只剩零 revision 差；
            // 处理器自己的可见写入仍随那次提交进入呈现。等值对齐与恢复的
            // 相同帧没有影子差异，保持沉默。reveal 同样只取已提交帧。
            let diff = frames.diff_since(tree);
            if diff.moved || (turn_committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 路由后的激活：capture → 最近普通 handler → bubble → 节点/表单默认。
    pub(super) fn activate_element(
        &mut self,
        element: usize,
        source: EventSource,
    ) -> Result<(TurnReport, bool), DispatchError> {
        if with_state(|state| state.element_effectively_disabled(element)) {
            return Ok((TurnReport::default(), false));
        }
        let node = with_state(|state| state.elements[element].id);
        self.route_click(node, source, None, None, 1, None, Modifiers::default())
    }

    /// 完整 click 路由；`hit` 是原始命中节点，普通处理器按 closest-wins 选择。
    ///
    /// 返回的报告附带本 turn 是否已经收尾：嵌套的 change/submit 默认在
    /// 自己的 turn 里运行刷新，route_click 因而跳过第二次收尾（失败 factory
    /// 不会被重跑）；没有嵌套默认时由 route_click 自己收尾。
    // 目标、来源、位置、按键、点击计数、指针种类与修饰键都是同一次路由的
    // 独立事实；分组只会增加调用噪音。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn route_click(
        &mut self,
        hit: NodeId,
        source: EventSource,
        position: Option<zenui_view::Point>,
        button: Option<zenui_view::MouseButton>,
        click_count: u8,
        pointer_type: Option<zenui_view::PointerType>,
        modifiers: Modifiers,
    ) -> Result<(TurnReport, bool), DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            // 本 turn 的 click 处理器可能写状态，但节点默认（受控复选框的
            // change）会在自己的收尾里先提交这次写入；外层 finish_turn 再看
            // 不到 revision 差。这里记录派发前的写入证据与整次路由的
            // revision 水位，收尾后把“真实处理器写入 + 本 turn 确实提交过”
            // 补进 changed。证据窗口覆盖到默认动作的收尾 flush 之后：
            // memo 链的后续跳只在 flush 里重算，提前取样会漏掉它们。
            let writes_before = with_state(State::write_witness);
            let revision_before = with_state(|state| state.next_tree_revision);
            let hit_element = with_state(|state| state.element_for_node(hit))?;
            if with_state(|state| state.element_effectively_disabled(hit_element)) {
                return Ok((TurnReport::default(), false));
            }
            let tree = with_state(|state| state.tree_for_element(hit_element));
            // 收尾 flush 可能发布早先失败 turn 保留的帧；turn 开始时的已提交
            // 影子才是宿主看到的上一次提交。
            let frames = CommittedFrameBaseline::capture();
            let path = with_state(|state| state.element_path(hit_element));
            let normal = with_state(|state| state.closest_click_target(hit))?;
            let mut click = ClickEvent::new(
                source,
                hit,
                position,
                button,
                click_count,
                pointer_type,
                modifiers,
            );
            let _phase = self.enter_event_phase();
            let mut report = TurnReport::default();
            let mut stopped = false;

            for element in &path {
                if self
                    .run_click_event(*element, EventKind::ClickCapture, &mut click, &mut report)?
                    .unwrap_or(false)
                {
                    stopped = true;
                    break;
                }
            }
            if !stopped
                && let Some(element) = normal
                && self
                    .run_click_event(element, EventKind::Click, &mut click, &mut report)?
                    .unwrap_or(false)
            {
                stopped = true;
            }
            if !stopped {
                for element in path.iter().rev().skip(1) {
                    if self
                        .run_click_event(*element, EventKind::ClickBubble, &mut click, &mut report)?
                        .unwrap_or(false)
                    {
                        stopped = true;
                        break;
                    }
                }
            }
            if !stopped && click_count >= 2 {
                let target = with_state(|state| state.closest_dblclick_target(hit_element));
                if let Some(element) = target
                    && self
                        .run_click_event(element, EventKind::DblClick, &mut click, &mut report)?
                        .unwrap_or(false)
                {
                    stopped = true;
                }
            }
            let mut nested_finalized = false;
            // 文本输入没有 click handler 时 normal 为空；多击选择仍然走
            // 同一个节点默认，双击处理器可以消费事件阻止它。
            let default_target = normal.or_else(|| {
                (click_count >= 2
                    && with_state(|state| state.element_tag(hit_element) == "text-input"))
                .then_some(hit_element)
            });
            if !stopped
                && !click.is_consumed()
                && !click.prevents_default()
                && report.is_ok()
                && !self.turn_budget_exceeded()
                && let Some(element) = default_target
            {
                nested_finalized =
                    self.apply_click_default(element, true, source, click_count, &mut report)?;
            }
            report.extend_outcome(click.is_consumed(), click.prevents_default());
            with_state(|state| state.phase = Phase::Idle);
            if nested_finalized {
                // 嵌套 change/submit 已经运行了本 turn 的刷新并结算了 turn
                // 状态与排队 Intent；外层只补一次 record drain（幂等），不再
                // 重跑刷新。
                self.drain_turn_state(&mut report);
                self.drain_queued_intents(&mut report);
            } else {
                self.finish_turn_committed(&mut report);
            }
            let handler_wrote = with_state(State::write_witness) != writes_before;
            // 嵌套默认（change/activate）可能已经提交了整个 turn，使这里
            // 的收尾看不到 revision 差；处理器自己的可见写入仍随那次提交
            // 进入呈现，按本 turn 的 revision 水位补报。同一收尾发布的保留
            // 帧按已提交影子差异置位；等值对齐与恢复的相同帧保持沉默。
            // reveal 同样只取已提交帧。
            let turn_committed = with_state(|state| state.next_tree_revision) != revision_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (turn_committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok((report, true))
        })
    }

    /// 运行一个 click 家族槽；返回该阶段是否有处理器以及是否停止传播。
    pub(super) fn run_click_event(
        &mut self,
        element: usize,
        kind: EventKind,
        click: &mut ClickEvent,
        report: &mut TurnReport,
    ) -> Result<Option<bool>, DispatchError> {
        let Some((event_id, event)) = with_state(|state| state.take_element_event(element, kind))
        else {
            return Ok(None);
        };
        let node = with_state(|state| state.elements[element].id);
        click.set_current_target(node);
        let outcome = invoke_click_event(event_id, event, click);
        let stop = record_handler_stop(outcome, report)
            || click.is_consumed()
            || self.turn_budget_exceeded();
        Ok(Some(stop))
    }

    /// 内建 click 默认：文本多击选择、复选框切换；`allow_submit` 为 false
    /// 时不触发表单提交。
    ///
    /// 返回值表示嵌套的 change/submit 是否已经结束本 turn 的收尾（刷新是否
    /// 已经运行）；外层 route_click/keydown 据此跳过自己的收尾，避免失败
    /// 的 factory 被同一个 turn 重跑。
    pub(super) fn apply_click_default(
        &mut self,
        element: usize,
        allow_submit: bool,
        source: EventSource,
        click_count: u8,
        report: &mut TurnReport,
    ) -> Result<bool, DispatchError> {
        if with_state(|state| state.element_tag(element)) == "text-input" {
            let _ = self.apply_text_click_default(element, click_count);
            return Ok(false);
        }
        if with_state(|state| state.element_tag(element)) == "checkbox" {
            let next = with_state(|state| match state.element_local(element) {
                LocalState::Checkbox { checked } => Some(!checked),
                _ => None,
            });
            let Some(next) = next else {
                return Ok(false);
            };
            let id = with_state(|state| state.elements[element].id);
            let (changed, finalized) =
                self.change_node_inner(id, next, ChangeSubject::Toggle, source)?;
            report.absorb(changed);
            return Ok(finalized);
        }
        if !allow_submit {
            return Ok(false);
        }
        if with_state(|state| state.is_submit_button(element)) {
            let Some(form) = with_state(|state| state.ancestor_form(element)) else {
                return Ok(false);
            };
            if !with_state(|state| state.has_event(form, EventKind::Submit)) {
                return Ok(false);
            }
            let form = with_state(|state| state.elements[form].id);
            let (submitted, finalized) = self.submit_node_inner(form, source)?;
            report.absorb(submitted);
            return Ok(finalized);
        }
        if with_state(|state| state.is_reset_button(element)) {
            let Some(form) = with_state(|state| state.ancestor_form(element)) else {
                return Ok(false);
            };
            if !with_state(|state| state.has_event(form, EventKind::Reset)) {
                return Ok(false);
            }
            let form = with_state(|state| state.elements[form].id);
            let (reset_report, finalized) = self.reset_node_inner(form, source)?;
            report.absorb(reset_report);
            return Ok(finalized);
        }
        Ok(false)
    }

    /// 路由一个 typed Intent；窗口/activation 目标先校验再询问处理器。
    ///
    /// 在处理器内再次派发时进入本 turn 的 FIFO 队列，等外层 turn flush 后
    /// 按入队顺序执行；不重入同一棵树的 flush。
    pub fn dispatch_intent(&mut self, intent: Intent) -> Result<TurnReport, DispatchError> {
        {
            let mut state = self.state.borrow_mut();
            if state.phase != Phase::Idle {
                if state.turn.queued_intents.len() >= TurnBudget::DEFAULT.handlers as usize {
                    state.turn.budget_exceeded = true;
                } else {
                    let epoch = state.current_turn_epoch();
                    state
                        .turn
                        .queued_intents
                        .push_back(QueuedIntent { epoch, intent });
                }
                return Ok(TurnReport::default());
            }
        }
        let _turn = self.begin_direct_turn()?;
        self.dispatch_intent_now(intent)
    }

    pub(super) fn dispatch_intent_now(
        &mut self,
        intent: Intent,
    ) -> Result<TurnReport, DispatchError> {
        match intent.payload() {
            IntentPayload::KeyDown {
                key,
                code,
                modifiers,
                repeat,
                hint,
            } => {
                return self.dispatch_keydown_intent(
                    intent.target(),
                    key,
                    code,
                    modifiers,
                    repeat,
                    hint,
                );
            }
            IntentPayload::KeyUp {
                key,
                code,
                modifiers,
            } => {
                return self.dispatch_keyup_intent(intent.target(), key, code, modifiers);
            }
            IntentPayload::Press { hint, pointer_type } => {
                return self.dispatch_press_intent(
                    intent.target(),
                    hint,
                    pointer_type,
                    intent.modifiers(),
                );
            }
            IntentPayload::Click {
                position,
                button,
                click_count,
                pointer_type,
            } => {
                return match intent.target() {
                    EventTarget::Node(node) => {
                        let state = self.state.clone();
                        context::install(&state, || {
                            with_state(|state| state.element_for_node(node))?;
                            self.route_click(
                                node,
                                intent.source(),
                                position,
                                button,
                                click_count,
                                pointer_type,
                                intent.modifiers(),
                            )
                            .map(|(report, _)| report)
                        })
                    }
                    EventTarget::Window(window) => {
                        if !self.state.borrow().intent_window_usable(window) {
                            return Err(DispatchError::TargetClosed);
                        }
                        Ok(TurnReport::default())
                    }
                    EventTarget::App => Ok(TurnReport::default()),
                };
            }
            IntentPayload::ContextMenu { position } => {
                return match intent.target() {
                    EventTarget::Node(node) => {
                        let state = self.state.clone();
                        context::install(&state, || {
                            with_state(|state| state.element_for_node(node))?;
                            self.route_context_menu(node, position, intent.modifiers())
                                .map(|(report, _)| report)
                        })
                    }
                    EventTarget::Window(window) => {
                        if !self.state.borrow().intent_window_usable(window) {
                            return Err(DispatchError::TargetClosed);
                        }
                        Ok(TurnReport::default())
                    }
                    EventTarget::App => Ok(TurnReport::default()),
                };
            }
            IntentPayload::Activate => {}
        }
        match intent.target() {
            EventTarget::Node(_) => Ok(TurnReport::default()),
            EventTarget::Window(window) => {
                if !self.state.borrow().intent_window_usable(window) {
                    return Err(DispatchError::TargetClosed);
                }
                Ok(TurnReport::default())
            }
            EventTarget::App => Ok(TurnReport::default()),
        }
    }

    /// 路由原语：等价于派发一个指针 Click Intent。
    pub fn activate_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        self.dispatch_intent(Intent::click(node))
    }

    /// 一个 keydown turn：capture → closest 普通 handler → bubble → L4 默认。
    pub(super) fn dispatch_keydown_intent(
        &mut self,
        target: EventTarget,
        key: Key,
        code: Code,
        modifiers: Modifiers,
        repeat: bool,
        hint: TextKeyHint,
    ) -> Result<TurnReport, DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            // `Some` 表示这次 keydown 走了普通路由：reveal 由已提交影子
            // 判定；`None` 是组合中的直接处理，已经在内层按同一影子合并。
            let (mut report, frame) = match target {
                EventTarget::Node(node) => {
                    let element = with_state(|state| state.element_for_node(node))?;
                    if with_state(|state| state.element_local(element).is_composing()) {
                        let report = self.keydown_node_inner(node, key)?;
                        (report, None)
                    } else {
                        let window = with_state(|state| {
                            state.tree_for_element(element).and_then(|tree| match tree {
                                TreeSlot::Window(key) => state.window_ctx(key),
                                TreeSlot::Root => None,
                            })
                        });
                        let (report, frame) = self.route_keydown(
                            Some(element),
                            window,
                            key,
                            code,
                            modifiers,
                            repeat,
                            target,
                            hint,
                        )?;
                        (report, Some(frame))
                    }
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
                    // 组合中的按键不进入普通路由与 L4 默认；窗口目标与节点
                    // 目标必须遵守同一条 L0 规则。
                    if let Some(element) = focused
                        && with_state(|state| state.element_local(element).is_composing())
                    {
                        let node = with_state(|state| state.elements[element].id);
                        let report = self.keydown_node_inner(node, key)?;
                        (report, None)
                    } else {
                        // 事件 target 是路由节点：窗口目标有焦点时是焦点
                        // Node，Window 只在没有焦点时作为窗口根 fallback。
                        let event_target = match focused {
                            Some(element) => {
                                EventTarget::Node(with_state(|state| state.elements[element].id))
                            }
                            None => target,
                        };
                        let (report, frame) = self.route_keydown(
                            focused,
                            Some(window),
                            key,
                            code,
                            modifiers,
                            repeat,
                            event_target,
                            hint,
                        )?;
                        (report, Some(frame))
                    }
                }
                EventTarget::App => (TurnReport::default(), None),
            };
            // 路由 keydown 的显露只看两次提交之间的差异：派发前的本地帧
            // 可能带着失败的 turn 留下的未发布位置（失败的组合取消、保留
            // 的文本编辑），不能作为比较基线。节点目标的 caret 默认还可以
            // 移动未持有焦点的输入，已提交的 caret/组合变化一并并入报告。
            // 组合中的直接处理已在 `keydown_node_inner` 里按已提交影子合并，
            // App 目标没有树；两者都不再补充本地探针。
            if let Some(frame) = frame {
                let mut reveal = report.reveal();
                reveal.merge(frame.reveal());
                report.set_reveal(reveal);
            }
            Ok(report)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn route_keydown(
        &mut self,
        hit: Option<usize>,
        window: Option<WindowCtx>,
        key: Key,
        code: Code,
        modifiers: Modifiers,
        repeat: bool,
        target: EventTarget,
        hint: TextKeyHint,
    ) -> Result<(TurnReport, RoutedKeyFrame), DispatchError> {
        // 禁用子树整次不派发：capture、target、bubble 与 L4 默认都属于派发。
        // 节点目标与窗口目标共用 `hit`（窗口目标是呈现焦点），同一规则优先于
        // 任何 handler；没有焦点时 `hit` 为 `None`，窗口根 fallback 照常运行。
        if let Some(element) = hit
            && with_state(|state| state.element_effectively_disabled(element))
        {
            return Ok((TurnReport::default(), RoutedKeyFrame::default()));
        }
        let path = hit
            .map(|element| with_state(|state| state.element_path(element)))
            .unwrap_or_default();
        // 路由开始时的已提交指纹：收尾提交之后用它和写入证据一起判定
        // changed，而不是把“推进了 revision”本身当成呈现变化。
        let frame_before = hit.and_then(|element| {
            with_state(|state| {
                state
                    .tree_for_element(element)
                    .map(|tree| (tree, state.reveal_probe(tree)))
            })
        });
        // 路由节点自己的完整文本帧。RevealProbe 只有焦点元素的 caret 与
        // preedit，没有文本值：节点目标的 caret 默认作用在不持有焦点的
        // 输入上，值阶段又可能在收尾里发布上一 turn 的模型写入。两者都
        // 是已提交帧的变化，必须按路由节点比较。窗口目标有焦点时 `hit`
        // 就是焦点节点；没有焦点时不存在可比较的元素帧。
        let hit_frame_before = hit.and_then(|element| {
            with_state(|state| {
                let node = state.elements.get(element)?.id;
                text_frame(state, node, element).map(|frame| (element, node, frame))
            })
        });
        // 路由开始时的已提交呈现。失败的 turn 可能把未发布的本地帧留在
        // 树里（组合取消移除、保留的文本编辑），值阶段也可能在这个收尾里
        // 发布上一 turn 的模型写入；派发前后的本地帧不是宿主看到的上一次
        // 提交，changed/reveal 必须与提交时重建的影子比较。
        let routed_tree = hit
            .and_then(|element| with_state(|state| state.tree_for_element(element)))
            .or_else(|| window.map(|window| TreeSlot::Window(window.key)));
        let routed_revision = routed_tree.map(|tree| self.tree_revision(tree));
        let committed_before = routed_tree.and_then(|tree| {
            with_state(|state| state.tree(tree).and_then(|tree| tree.committed.clone()))
        });
        // 被路由元素与提交前焦点元素的身份：caret/selection 变化只在这两个
        // 仍挂载的输入上并入 reveal。
        let routed_identity = hit.and_then(|element| {
            with_state(|state| state.elements.get(element).map(|held| (element, held.id)))
        });
        let focused_before = routed_tree.and_then(|tree| {
            with_state(|state| {
                state
                    .presented_focus_in(tree)
                    .map(|element| (element, state.elements[element].id))
            })
        });
        // 收尾 flush 刷新所有树：别的窗口里上一 turn 未结算的模型写入也会
        // 在这次 turn 里发布。`changed` 描述整次 turn 已提交的呈现，因此
        // 同时记录每棵树的提交水位与影子；reveal 仍只取被路由树的帧。
        let trees_before: Vec<(TreeSlot, u64, Option<Rc<CommittedPresentation>>)> =
            with_state(|state| {
                state
                    .trees
                    .iter()
                    .map(|(key, tree)| (*key, tree.revision, tree.committed.clone()))
                    .collect()
            });
        // caret/selection 默认只改本地位置；收尾没有提交时恢复（见下）。
        let caret_baseline = matches!(
            key,
            Key::ArrowLeft | Key::ArrowRight | Key::Home | Key::End | Key::PageUp | Key::PageDown
        )
        .then_some(hit)
        .flatten()
        .and_then(|element| {
            with_state(|state| match state.element_local(element) {
                LocalState::TextInput(editor) => Some(CaretBaseline {
                    node: state.elements[element].id,
                    element,
                    caret: editor.caret,
                    anchor: editor.anchor,
                    selection: editor.selection,
                    dirty: state.tree_dirty_baseline(element),
                }),
                LocalState::Checkbox { .. } | LocalState::None => None,
            })
        });
        let _phase = self.enter_event_phase();
        // 节点/窗口 keydown 处理器可能写状态，而 L4 默认（Tab 遍历、Enter
        // 激活、Backspace/Delete 编辑）会在自己的收尾里先提交这次写入；外层
        // finish_turn 随后看不到 revision 差。记录派发前的写入证据与整次
        // 路由的 revision 水位，收尾后补报“真实处理器写入 + 本 turn 确实
        // 提交过”。证据窗口覆盖到默认动作的收尾 flush 之后：memo 链的后续
        // 跳只在 flush 里重算，提前取样会漏掉它们；默认内部 handler 由各自
        // 的 turn 报告负责。
        if let Some(tree) = routed_tree {
            with_state(|state| state.set_focus_visible_in(tree, true));
        }
        let writes_before = with_state(State::write_witness);
        let revision_before = with_state(|state| state.next_tree_revision);
        let composing = hit
            .is_some_and(|element| with_state(|state| state.element_local(element).is_composing()));
        let mut key_event =
            KeyEvent::with_details(key, code, modifiers, repeat, target).with_composing(composing);
        let mut report = TurnReport::default();
        let mut stopped = false;

        for element in &path {
            if let Some(stop) = self.run_key_event(
                *element,
                EventKind::KeyDownCapture,
                &mut key_event,
                &mut report,
            )? && stop
            {
                stopped = true;
                break;
            }
        }
        let mut ran_normal = false;
        if !stopped {
            for element in path.iter().rev() {
                if let Some(stop) =
                    self.run_key_event(*element, EventKind::KeyDown, &mut key_event, &mut report)?
                {
                    ran_normal = true;
                    stopped = stop;
                    break;
                }
            }
        }
        if !stopped
            && !ran_normal
            && let Some(window) = window
            && let Some(stop) = self.run_window_key_event(window, &mut key_event, &mut report)?
        {
            stopped = stop;
        }
        if !stopped {
            for element in path.iter().rev().skip(1) {
                if let Some(stop) = self.run_key_event(
                    *element,
                    EventKind::KeyDownBubble,
                    &mut key_event,
                    &mut report,
                )? && stop
                {
                    stopped = true;
                    break;
                }
            }
        }
        let mut turn_finalized = false;
        if !stopped
            && !key_event.is_consumed()
            && !key_event.prevents_default()
            && !self.turn_budget_exceeded()
        {
            // Alt 助记符：没有 Ctrl 的 Alt+字符先走作用域解析；repeat 只在
            // 首次按下激活，Ctrl+Alt 是 AltGr 的宿主编码。没有命中时继续
            // 普通按键默认。
            if let Key::Character(character) = key
                && modifiers.alt()
                && !modifiers.control()
                && !repeat
                && let Some(finalized) =
                    self.access_key_default(hit, window, character, &mut report)?
            {
                turn_finalized = finalized;
            } else {
                turn_finalized =
                    self.apply_key_default(hit, window, key, modifiers, hint, &mut report)?;
            }
        }
        report.extend_outcome(key_event.is_consumed(), key_event.prevents_default());
        with_state(|state| state.phase = Phase::Idle);
        // 嵌套默认（Tab 的焦点移动、Enter/Space 的 change/submit/激活、
        // Backspace/Delete 的编辑）已经在自己的收尾里刷新并结算了 turn。
        // 再跑收尾会重试失败的 Show/For，把同一个 factory 错误重复写进
        // 报告并重跑用户 factory；这里只补结算本 turn 的其余记录与排队
        // Intent。普通收尾不用 `finish_turn`：它把“推进了 revision”直接
        // 当成 changed，早先失败 turn 遗留的脏帧会让一次等值提交谎报变化。
        if turn_finalized {
            self.drain_turn_state(&mut report);
            self.drain_queued_intents(&mut report);
        } else {
            self.finish_turn_plain(&mut report);
        }
        let committed = with_state(|state| state.next_tree_revision) != revision_before;
        // 路由节点的树是否提交了这次 turn。caret 默认的本地恢复与帧差
        // 判定都按这棵树：另一棵树（例如 handler 写入的另一个窗口）提交
        // 不能让未发布的本地位置留下，也不能把它算成本节点的变化。
        let routed_committed = match (routed_tree, routed_revision) {
            (Some(tree), Some(revision)) => self.tree_revision(tree) != revision,
            _ => false,
        };
        // 未提交的 caret 默认从未发布：把本地位置恢复到默认之前，下一次
        // turn 的基线（caret/anchor/selection）才与已提交帧一致。
        if let Some(baseline) = caret_baseline.as_ref()
            && !routed_committed
        {
            with_state(|state| restore_caret_frame(state, baseline));
        }
        let handler_wrote = with_state(State::write_witness) != writes_before;
        // 提交后的差异按两次已提交影子计算：树里任一文本帧/复选值/焦点/
        // 结构或快照渲染内容（纯文本、属性、样式）的移动都计入
        // changed，caret/组合显露只来自已提交帧。影子总在首次提交时建立；
        // 缺失时回退到派发前后的本地探针（内部不变量的防御路径，正常入口
        // 走不到）。
        let (frame, frame_moved) = match (routed_committed, committed_before.as_deref()) {
            (true, Some(before)) => {
                let after = routed_tree.and_then(|tree| {
                    with_state(|state| state.tree(tree).and_then(|tree| tree.committed.clone()))
                });
                match after {
                    Some(after) => {
                        let frame =
                            committed_routed_frame(before, &after, routed_identity, focused_before);
                        (frame, frame.moved)
                    }
                    // 树在 turn 里被卸载：界面消失本身就是呈现变化。
                    None => (
                        RoutedKeyFrame {
                            moved: true,
                            ..RoutedKeyFrame::default()
                        },
                        true,
                    ),
                }
            }
            (true, None) => live_routed_frame(frame_before.as_ref(), hit_frame_before.as_ref()),
            (false, _) => (RoutedKeyFrame::default(), false),
        };
        // 收尾 flush 也可能在别的树里发布已提交帧（多窗口共享的模型写入）；
        // 本 turn 推进了哪棵树的 revision，就比较哪棵树的影子。
        let mut presentation_moved = frame_moved;
        if committed {
            for (key, revision, before) in &trees_before {
                if Some(*key) == routed_tree {
                    continue;
                }
                let after = with_state(|state| {
                    state
                        .tree(*key)
                        .map(|tree| (tree.revision, tree.committed.clone()))
                });
                let Some((after_revision, after)) = after else {
                    continue;
                };
                if after_revision == *revision {
                    continue;
                }
                presentation_moved |= match (before.as_deref(), after.as_deref()) {
                    (Some(before), Some(after)) => before.differs(after),
                    _ => true,
                };
            }
        }
        // 默认动作（遍历、激活嵌套的 change/click）可能已经提交了整个
        // turn；keydown 处理器自己的可见写入仍随那次提交进入呈现。空
        // handler 与受控对齐不产生写入证据或已提交帧差，保持 silent；
        // 失败的 turn 留下的等值本地帧随之后的提交也不报告。
        if committed && (handler_wrote || presentation_moved) {
            report.mark_changed();
        }
        Ok((report, frame))
    }

    /// 运行一个 keydown 槽；None 表示该阶段没有处理器。
    pub(super) fn run_key_event(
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
            Event::KeyDown(handler)
            | Event::KeyDownCapture(handler)
            | Event::KeyDownBubble(handler) => handler(key_event),
            _ => HandlerOutcome::Ok,
        });
        let mut stop = false;
        match result {
            Ok(HandlerOutcome::Ok) => {}
            Ok(HandlerOutcome::Err(error)) => {
                report.push_error(TurnError::HandlerFailed(error));
                stop = true;
            }
            Err(panic) => {
                report.push_error(TurnError::HandlerPanicked(panic));
                stop = true;
            }
        }
        Ok(Some(
            stop || key_event.is_consumed() || self.turn_budget_exceeded(),
        ))
    }

    pub(super) fn run_window_key_event(
        &mut self,
        window: WindowCtx,
        key_event: &mut KeyEvent,
        report: &mut TurnReport,
    ) -> Result<Option<bool>, DispatchError> {
        let handler = self
            .state
            .borrow()
            .keydown_handlers
            .get(window.key)
            .cloned();
        let Some(handler) = handler else {
            return Ok(None);
        };
        if self.charge_handler() {
            return Ok(Some(true));
        }
        key_event.set_current_target(window.into());
        let outcome = catch_panic(|| {
            let mut handler = handler.borrow_mut();
            handler(key_event)
        });
        let mut stop = false;
        match outcome {
            Ok(HandlerOutcome::Ok) => {}
            Ok(HandlerOutcome::Err(error)) => {
                report.push_error(TurnError::HandlerFailed(error));
                stop = true;
            }
            Err(panic) => {
                report.push_error(TurnError::HandlerPanicked(panic));
                stop = true;
            }
        }
        Ok(Some(stop || key_event.is_consumed()))
    }

    /// L4 控件默认：只在没有 consume/prevent_default 且没有 handler 错误时运行。
    ///
    /// 返回值表示默认动作是否已经结束本 turn 的收尾（刷新已经运行）：
    /// Tab 的焦点移动、Enter/Space 的 change/submit/激活与 Backspace/Delete
    /// 的编辑都在自己的收尾里提交。调用方这时只结算本 turn 的其余记录与
    /// 排队 Intent，不得再调用 `finish_turn`：失败的 Show/For 仍带 dirty
    /// 标记，重试会重跑用户 factory 并把同一个错误重复记入报告。
    pub(super) fn apply_key_default(
        &mut self,
        hit: Option<usize>,
        window: Option<WindowCtx>,
        key: Key,
        modifiers: Modifiers,
        hint: TextKeyHint,
        report: &mut TurnReport,
    ) -> Result<bool, DispatchError> {
        // 模态作用域阻止窗口级滚动：PageUp/PageDown/Home/End 在非文本
        // 目标上不再落到宿主默认滚动。文本输入内的同键仍走 caret 默认。
        if matches!(key, Key::PageUp | Key::PageDown | Key::Home | Key::End)
            && self.modal_scope_blocks_scroll(hit, window)
        {
            report.extend_outcome(false, true);
        }
        match key {
            Key::Tab => {
                let Some(window) = window else {
                    return Ok(false);
                };
                let (traversed, finalized) = self
                    .traverse_focus_in_inner_with_flush(window, !modifiers.shift())
                    .map_err(|_| DispatchError::TargetClosed)?;
                report.absorb(traversed);
                return Ok(finalized);
            }
            Key::Enter | Key::Space => {
                let Some(element) = hit else {
                    return Ok(false);
                };
                let tag = with_state(|state| state.element_tag(element));
                let mut finalized = false;
                match (key, tag) {
                    (Key::Enter | Key::Space, "button") => {
                        if with_state(|state| {
                            state.has_click_handler(element)
                                || state.is_submit_button(element)
                                || state.is_reset_button(element)
                        }) {
                            let (activated, done) =
                                self.activate_element(element, EventSource::Keyboard)?;
                            report.absorb(activated);
                            finalized = done;
                        }
                    }
                    (Key::Enter | Key::Space, "checkbox") => {
                        let (activated, done) =
                            self.activate_element(element, EventSource::Keyboard)?;
                        report.absorb(activated);
                        finalized = done;
                    }
                    (Key::Enter, "text-input") => {
                        // 多行编辑器的 Enter 是一次本地编辑：插入换行并且
                        // 不提交最近的表单；显式提交走按钮或组件组合键。
                        if let Some(done) = self.multiline_enter_default(element, report)? {
                            return Ok(done);
                        }
                        let form = with_state(|state| state.ancestor_form(element));
                        if let Some(form) = form {
                            let form_id = with_state(|state| state.elements[form].id);
                            let has_submit =
                                with_state(|state| state.has_event(form, EventKind::Submit));
                            if has_submit {
                                let (submitted, done) =
                                    self.submit_node_inner(form_id, EventSource::Keyboard)?;
                                report.absorb(submitted);
                                finalized = done;
                            }
                        }
                    }
                    _ => {}
                }
                return Ok(finalized);
            }
            Key::Backspace | Key::Delete => {
                let Some(element) = hit else {
                    return Ok(false);
                };
                if with_state(|state| state.element_tag(element)) != "text-input"
                    || with_state(|state| state.element_effectively_disabled(element))
                {
                    return Ok(false);
                }
                let id = with_state(|state| state.elements[element].id);
                let (edited, finalized) = if key == Key::Backspace {
                    self.backspace_node_inner(id, false, hint.word())?
                } else {
                    self.delete_forward_node_inner(id, false, hint.word())?
                };
                // 归约器没有可删除内容时不派发、也不提交；`changed` 只来自
                // 这次编辑实际提交的 revision（`absorb` 会合并它）。
                report.absorb(edited);
                return Ok(finalized);
            }
            Key::ArrowLeft
            | Key::ArrowRight
            | Key::ArrowUp
            | Key::ArrowDown
            | Key::Home
            | Key::End
            | Key::PageUp
            | Key::PageDown => {
                let Some(element) = hit else {
                    return Ok(false);
                };
                self.text_caret_default(element, key, modifiers, hint)?;
            }
            _ => {}
        }
        Ok(false)
    }

    /// 先取事件再进入 Event 阶段：被拒绝的派发不会把运行时留在 Event 阶段。
    pub(super) fn take_node_event(
        &mut self,
        node: NodeId,
        element: usize,
        kind: EventKind,
        operation: NodeOperation,
    ) -> Result<(usize, Event), DispatchError> {
        let Some(taken) = with_state(|state| state.take_element_event(element, kind)) else {
            return Err(DispatchError::WrongKind { node, operation });
        };
        with_state(|state| {
            state.phase = Phase::Event;
            state.fault = None;
            state.write_error = None;
        });
        Ok(taken)
    }

    /// label 只是查找助手：解析到 Node ID 后与原生派发共用同一条路径。
    pub(super) fn dispatch_label<T>(
        &mut self,
        target: FindTarget,
        not_found: &'static str,
        wrong_kind: &'static str,
        dispatch: impl FnOnce(&mut Self, NodeId) -> Result<T, DispatchError>,
    ) -> Result<T, MountError> {
        let Some(node) = self.label_node(&target) else {
            return Err(MountError::Component(not_found));
        };
        dispatch(self, node).map_err(|error| match error {
            DispatchError::UnknownNode(_) | DispatchError::StaleNode(_) => {
                MountError::Component(not_found)
            }
            DispatchError::Hidden(_) => MountError::Component(HIDDEN_TARGET),
            DispatchError::Suspended(_) => MountError::Component(SUSPENDED_TARGET),
            DispatchError::Inert(_) => MountError::Component(INERT_TARGET),
            DispatchError::WrongKind { .. } => MountError::Component(wrong_kind),
            DispatchError::Rejected { reason, .. } => MountError::Component(reason),
            DispatchError::Command(error) => error,
            DispatchError::Panic(panic) => MountError::Panic(panic),
            DispatchError::TargetClosed => MountError::Component("target is closed"),
            DispatchError::Reentrant => {
                MountError::Component("a direct primitive cannot run inside an active turn")
            }
            DispatchError::BudgetExceeded(_) => {
                MountError::Component("the turn budget was exceeded")
            }
        })
    }

    pub(super) fn label_node(&self, target: &FindTarget) -> Option<NodeId> {
        let state = self.state.borrow();
        let element = state.find_element(target)?;
        Some(state.elements[element].id)
    }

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
            if with_state(|state| state.element_effectively_disabled(element)) {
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
            if with_state(|state| state.element_effectively_disabled(element)) {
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
            if with_state(|state| state.element_effectively_disabled(element)) {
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
                return Ok(TurnReport::default());
            };
            if with_state(|state| state.element_effectively_disabled(element)) {
                return Ok(TurnReport::default());
            }
            let tree = with_state(|state| state.tree_for_element(element));
            let frames = CommittedFrameBaseline::capture();
            let path = with_state(|state| state.element_path(element));
            let composing = with_state(|state| state.element_local(element).is_composing());
            let mut key_event = KeyEvent::with_details(key, code, modifiers, false, event_target)
                .with_composing(composing);
            let writes_before = with_state(State::write_witness);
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
                        break;
                    }
                }
            }
            report.extend_outcome(key_event.is_consumed(), key_event.prevents_default());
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
                (ClipboardAction::Copy | ClipboardAction::Cut, None) => {
                    with_state(|state| match state.element_local(element) {
                        LocalState::TextInput(editor) => editor.selection.and_then(|(s, e)| {
                            (s < e).then(|| {
                                editor.value.chars().skip(s).take(e - s).collect::<String>()
                            })
                        }),
                        _ => None,
                    })
                }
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
            let final_text = payload.text().map(ToOwned::to_owned);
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
                        let has_sel = with_state(|state| {
                            state
                                .element_text_selection(element)
                                .is_some_and(|(s, e)| s < e)
                        });
                        if has_sel
                            && let Ok((edit_report, finalized)) = self.apply_text_edit(
                                node,
                                element,
                                NodeOperation::Backspace,
                                Edit::Backspace,
                                EventSource::Keyboard,
                                false,
                            )
                        {
                            report.absorb(edit_report);
                            nested_finalized = finalized;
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
                    let prev = state.element_geometries.insert(node, geom);
                    let size_changed = match prev {
                        None => true,
                        Some(old) => {
                            old.rect.width() != geom.rect.width()
                                || old.rect.height() != geom.rect.height()
                                || old.content_rect.width() != geom.content_rect.width()
                                || old.content_rect.height() != geom.content_rect.height()
                        }
                    };
                    if size_changed && state.has_event(element, EventKind::Resize) {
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
