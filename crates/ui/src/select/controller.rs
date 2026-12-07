//! select 适配器：listbox 组合、弹层栈与 trigger 交互的唯一组合点。
//!
//! 选择语义仍属于 listbox 的 C04 模型，导航与 typeahead 仍属于 C03；
//! 打开/关闭阶段、dismiss 原因与焦点恢复属于 C05 的 `PopupStack`。适配器
//! 只把 trigger 与列表事件翻译成弹层事件，把 `Focus` 命令落到 trigger，
//! 并在事件边界收敛受控打开值与受控选择值。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui_behavior::kernel::{
    ChangeDetails, ChangeOptions, ChangeReason, ChangeSource, Command, Controller,
    ControllerDiagnostic, ControllerSubscription, resolve_source,
};
use zenui_behavior::popup::{
    FocusRestore, PopupChange, PopupConfig, PopupEvent, PopupId, PopupOwnership, PopupStack,
    PopupUpdate,
};
use zenui_runtime::{
    ChangeEvent, ClickEvent, ElementRef, Key, KeyEvent, MountError, OpenObservation, Read, Signal,
    element_ref, mount_cx, signal,
};
use zenui_view::Modifiers;

use super::options::{SelectOpen, SelectOpenChange, SelectOptions};
use crate::listbox::{Hooks, ListboxInner};
use crate::listbox::{ListEntry, ListSelection, ListSelectionChange, ListboxOptions};

/// 弹层栈里的两个命令目标；控制器把它们映射到元素引用。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum SelectZone {
    /// trigger；关闭时的焦点恢复目标。
    Trigger,
    /// 弹层列表。
    Panel,
}

/// select 实例的组合根。
pub(crate) struct SelectInner {
    pub(crate) list: Rc<ListboxInner>,
    controller: Controller<SelectInner>,
    trigger: ElementRef,
    pub(crate) panel: ElementRef,
    stack: RefCell<PopupStack<SelectZone>>,
    id: PopupId,
    open_source: SelectOpen,
    pub(crate) open: Signal<bool>,
    open_snapshot: Cell<bool>,
    observation: RefCell<Option<OpenObservation>>,
    on_open_change: Option<SelectOpenChange>,
    open_gate: crate::overlay_shell::OpenChangeGate,
    /// 关闭态由 `ArrowUp` 触发打开：在受控同步或异步打开提交时把活动项落到末项。
    pending_open_last: Cell<bool>,
    /// 受控关闭提案后父级尚未同步写回 `false`：保留弹层栈待消费关闭原因直到延迟写回或新操作到来。
    pending_async_close: Cell<bool>,
    close_on_select: bool,
    pub(crate) clearable: bool,
    pub(crate) access_key: Option<char>,
    pub(crate) max_height: zenui_style::Length,
}

/// select 句柄：把宿主拥有的 dismiss 路由与查询接到已挂载实例。
///
/// 和菜单句柄一样，只有拥有已提交场景与焦点位置的适配器知道按下或焦点
/// 落在弹层之外；句柄由行为内核 [`Controller`] 驱动，在挂载时绑定实例、
/// 卸载时按代际令牌解绑，未挂载/已卸载时的写入无副作用并记录诊断，只读
/// 查询不告警。
#[derive(Clone)]
pub struct SelectHandle {
    controller: Controller<SelectInner>,
}

impl Default for SelectHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl SelectHandle {
    /// 创建未绑定句柄；组件挂载时绑定。
    pub fn new() -> Self {
        Self {
            controller: Controller::new("SelectHandle"),
        }
    }

    fn wire(&self, inner: &Rc<SelectInner>) -> Result<(), MountError> {
        let token = self.controller.attach(inner);
        let controller = self.controller.clone();
        let mut cx = mount_cx()?;
        cx.on_cleanup(move || {
            controller.detach(token);
        })?;
        Ok(())
    }

    /// 当前是否绑定到存活的组件实例。
    pub fn is_attached(&self) -> bool {
        self.controller.is_attached()
    }

    /// 取走未挂载、已卸载或目标失效时记录的控制器诊断。
    pub fn take_diagnostics(&self) -> Vec<ControllerDiagnostic> {
        self.controller.take_diagnostics()
    }

    /// 订阅句柄的绑定与状态通知；监听器随句柄跨重挂载存活。
    pub fn subscribe(&self, listener: impl Fn() + 'static) -> ControllerSubscription {
        self.controller.subscribe(listener)
    }

    /// 程序化打开；受控打开值仍以父级 signal 为准。
    pub fn open(&self) {
        self.open_with_options(ChangeOptions::new());
    }

    /// 按显式原因与来源打开；未指定原因时默认 [`ChangeReason::Imperative`]。
    pub fn open_with_options(&self, options: ChangeOptions) {
        let (reason, source) = options.resolve(ChangeReason::Imperative);
        self.controller.write("open", |inner| {
            inner.request_open(true, reason, Some(source));
        });
    }

    /// 程序化关闭；受控打开值仍以父级 signal 为准。
    pub fn close(&self) {
        self.close_with_options(ChangeOptions::new());
    }

    /// 按显式原因与来源关闭；未指定原因时默认 [`ChangeReason::Imperative`]。
    pub fn close_with_options(&self, options: ChangeOptions) {
        let (reason, source) = options.resolve(ChangeReason::Imperative);
        self.controller.write("close", |inner| {
            inner.request_open(false, reason, Some(source));
        });
    }

    /// 弹层是否已提交为打开。
    pub fn is_open(&self) -> bool {
        self.controller.read(SelectInner::is_open).unwrap_or(false)
    }

    /// 指针按下落在 trigger 与弹层之外。
    pub fn outside_press(&self) {
        self.controller.write("outside_press", |inner| {
            inner.dismiss_with_sync(PopupEvent::OutsidePress { hit: None }, None);
        });
    }

    /// 指针按下落在 trigger 与弹层之外并携带输入来源。
    pub fn outside_press_with_source(&self, source: ChangeSource) {
        self.controller.write("outside_press", |inner| {
            inner.dismiss_with_sync(PopupEvent::OutsidePress { hit: None }, Some(source));
        });
    }

    /// 焦点移动到 trigger 与弹层之外。
    pub fn focus_left(&self) {
        self.controller.write("focus_left", |inner| {
            inner.dismiss_with_sync(PopupEvent::FocusChanged { to: None }, None);
        });
    }

    /// 焦点移动到 trigger 与弹层之外并携带焦点移动来源。
    pub fn focus_left_with_source(&self, source: ChangeSource) {
        self.controller.write("focus_left", |inner| {
            inner.dismiss_with_sync(PopupEvent::FocusChanged { to: None }, Some(source));
        });
    }

    /// 锚点在已提交场景里的可见性；`false` 按锚点隐藏关闭。
    pub fn anchor_visibility(&self, visible: bool) {
        self.controller.write("anchor_visibility", |inner| {
            inner.handle_anchor_visibility(visible);
        });
    }

    /// 窗口隐藏：生命周期原因强制关闭，受控值不会把它重新打开。
    pub fn window_hidden(&self) {
        self.controller.write("window_hidden", |inner| {
            inner.dispatch_lifecycle(PopupEvent::WindowHidden);
        });
    }

    /// 窗口关闭：生命周期原因强制关闭。
    pub fn window_closed(&self) {
        self.controller.write("window_closed", |inner| {
            inner.dispatch_lifecycle(PopupEvent::WindowClosed);
        });
    }

    /// 已绑定锚点关系失效；由 runtime 事实交付。
    pub fn anchor_lost(&self) {
        self.controller.write("anchor_lost", |inner| {
            let id = inner.id;
            inner.dispatch_lifecycle(PopupEvent::AnchorLost { id });
        });
    }

    /// 已提交的选择键，按选择顺序。
    pub fn selected_keys(&self) -> Vec<String> {
        self.controller
            .read(|inner| inner.list.selected_keys())
            .unwrap_or_default()
    }
}

/// 构建 select：先建列表组合，再注册根弹层并绑定 trigger。
pub(crate) fn mount(
    entries: Vec<ListEntry>,
    selected: ListSelection,
    label: Read<String>,
    on_change: ListSelectionChange,
    options: SelectOptions,
    handle: &SelectHandle,
) -> Result<Rc<SelectInner>, MountError> {
    let list_label = options.list_label.clone().unwrap_or_else(|| {
        let trigger = label
            .clone()
            .read_once()
            .unwrap_or_else(|_| String::from("Options"));
        Read::Static(format!("{trigger} options"))
    });
    let list_options = ListboxOptions::new()
        .multiple(options.multiple)
        .wrap(options.wrap)
        .typeahead_timeout(options.typeahead_timeout)
        .page_size(options.page_size)
        .empty_text(options.empty_text.clone())
        .disabled(options.disabled.clone())
        .read_only(options.read_only.clone());
    let list =
        crate::listbox::controller::mount(entries, selected, list_label, list_options, on_change)?;
    let trigger = element_ref();
    let panel = element_ref();
    let mut stack = PopupStack::new();
    let ownership = if options.open.controlled().is_some() {
        PopupOwnership::Controlled
    } else {
        PopupOwnership::Uncontrolled
    };
    let id = stack
        .register(
            PopupConfig::new(SelectZone::Panel)
                .with_trigger(SelectZone::Trigger)
                .with_ownership(ownership)
                .with_focus_restore(FocusRestore::Trigger),
        )
        .map_err(|_| MountError::Setup("the select popup registration is exhausted"))?;
    let initial_open = options.open.initial();
    let open = signal(initial_open);
    // 初始打开在挂载期同步弹层栈；快照与视图信号先取初值，Setup 阶段不写
    // 信号。栈的 `SetOpen` 只发布命令与 `Opened` 变化，不重复写 signal。
    let open_snapshot = Cell::new(initial_open);
    let close_on_select = options.close_on_select.unwrap_or(!options.multiple);
    let inner = Rc::new(SelectInner {
        list,
        controller: handle.controller.clone(),
        trigger,
        panel,
        stack: RefCell::new(stack),
        id,
        open_source: options.open,
        open,
        open_snapshot,
        observation: RefCell::new(None),
        on_open_change: options.on_open_change,
        open_gate: crate::overlay_shell::OpenChangeGate::new(),
        pending_open_last: Cell::new(false),
        pending_async_close: Cell::new(false),
        close_on_select,
        clearable: options.clearable,
        access_key: options.access_key,
        max_height: options.max_height,
    });
    handle.wire(&inner)?;
    SelectInner::install_hooks(&inner);
    if initial_open {
        inner.dispatch_set_open(true);
    }
    if let Some(source) = options_controlled_read(&inner) {
        let cx = mount_cx()?;
        let weak = Rc::downgrade(&inner);
        let observation = cx.observe_open(source, move |open| {
            if let Some(inner) = weak.upgrade() {
                inner.observed_source(open);
            }
        })?;
        // 登记句柄只在请求重新观察时使用；弱引用回调不延长实例寿命。
        inner.set_observation(observation);
    }
    Ok(inner)
}

/// 受控打开来源的只读副本；非受控模式返回 `None`。
fn options_controlled_read(inner: &SelectInner) -> Option<Read<bool>> {
    inner.open_source.controlled().map(Read::from)
}

/// 支撑身份或几何已经失效的关闭原因；它们强制关闭且不等待父级同步。
fn lifecycle_close(reason: ChangeReason) -> bool {
    matches!(
        reason,
        ChangeReason::TriggerUnmounted
            | ChangeReason::WindowClosed
            | ChangeReason::WindowHidden
            | ChangeReason::AnchorLost
            | ChangeReason::AnchorHidden
    )
}

impl SelectInner {
    fn install_hooks(inner: &Rc<SelectInner>) {
        let weak = Rc::downgrade(inner);
        let escape = {
            let weak = weak.clone();
            Rc::new(move |source: Option<ChangeSource>| {
                if let Some(inner) = weak.upgrade() {
                    inner.dismiss_with_sync(PopupEvent::Escape, source);
                }
            }) as Rc<dyn Fn(Option<ChangeSource>)>
        };
        let focus_move = {
            let weak = weak.clone();
            Rc::new(move |source: Option<ChangeSource>| {
                if let Some(inner) = weak.upgrade() {
                    inner.dismiss_with_sync(PopupEvent::FocusChanged { to: None }, source);
                }
            }) as Rc<dyn Fn(Option<ChangeSource>)>
        };
        let activate = Rc::new(move |source: Option<ChangeSource>| {
            if let Some(inner) = weak.upgrade() {
                if inner.close_on_select {
                    inner.request_open(false, ChangeReason::ItemPress, source);
                } else {
                    inner.controller.notify();
                }
            }
        }) as Rc<dyn Fn(Option<ChangeSource>)>;
        inner.list.set_hooks(Hooks {
            activate: Some(activate),
            escape: Some(escape),
            focus_move: Some(focus_move),
        });
    }

    pub(crate) fn trigger(&self) -> ElementRef {
        self.trigger
    }

    pub(crate) fn window_hidden(&self) {
        self.dispatch_lifecycle(PopupEvent::WindowHidden);
    }

    pub(crate) fn window_closed(&self) {
        self.dispatch_lifecycle(PopupEvent::WindowClosed);
    }

    pub(crate) fn handle_anchor_visibility(&self, visible: bool) {
        let id = self.id;
        if visible {
            // `visible == true` 不触发关闭，直接送入弹层栈以保留在途的异步受控开合提案。
            self.dispatch_raw(PopupEvent::AnchorVisibility { id, visible: true }, false);
        } else {
            self.dispatch_lifecycle(PopupEvent::AnchorVisibility { id, visible: false });
        }
    }

    pub(crate) fn handle_anchor_lost(&self) {
        let id = self.id;
        self.dispatch_lifecycle(PopupEvent::AnchorLost { id });
    }

    pub(crate) fn is_open(&self) -> bool {
        self.open_snapshot.get()
    }

    fn notify_change(&self, open: bool, details: ChangeDetails) {
        if let Some(handler) = &self.on_open_change {
            handler.call(open, details);
        }
    }

    fn set_observation(&self, observation: OpenObservation) {
        // 控制器共享一份状态；观察句柄只在这里登记一次。
        if let Ok(mut slot) = self.observation.try_borrow_mut() {
            *slot = Some(observation);
        }
    }

    fn request_observation(&self) {
        if let Ok(slot) = self.observation.try_borrow()
            && let Some(observation) = slot.as_ref()
        {
            observation.request();
        }
    }

    fn observed_source(&self, open: bool) {
        if open && self.pending_async_close.get() && self.stack.borrow().is_open(self.id) {
            return;
        }
        self.pending_async_close.set(false);
        if !open {
            self.pending_open_last.set(false);
        }
        let id = self.id;
        self.dispatch_raw(
            PopupEvent::SyncOpen {
                id,
                open,
                reason: ChangeReason::Imperative,
            },
            false,
        );
    }

    /// 在克隆栈上试跑事件，判断它是否会产生一次可取消的打开/关闭变化。
    fn preview_change(&self, event: PopupEvent) -> Option<(bool, ChangeReason)> {
        let mut preview = self.stack.borrow().clone();
        let update = preview.apply(event);
        for change in update.changes() {
            match change {
                PopupChange::Opened { .. } | PopupChange::OpenRequested { .. } => {
                    let reason = match event {
                        PopupEvent::RequestOpen { reason, .. } => reason,
                        _ => ChangeReason::Imperative,
                    };
                    return Some((true, reason));
                }
                PopupChange::Closed { reason, .. }
                | PopupChange::DismissRequested { reason, .. } => {
                    return Some((false, *reason));
                }
                _ => {}
            }
        }
        None
    }

    /// 可取消的打开/关闭事件：在提交或记录提案之前调用 `on_open_change`。
    pub(crate) fn dispatch_change(&self, event: PopupEvent, source: Option<ChangeSource>) {
        self.dispatch_change_with_intent(event, source, false);
    }

    fn dispatch_change_with_intent(
        &self,
        event: PopupEvent,
        source: Option<ChangeSource>,
        open_at_last: bool,
    ) {
        let controlled = self.open_source.controlled().is_some();
        let Some((target_open, reason)) = self.preview_change(event) else {
            self.pending_open_last.set(false);
            self.open_gate.note_noop_event(event);
            if controlled {
                self.request_observation();
            }
            return;
        };
        let Some(scope) = self.open_gate.enter(target_open) else {
            return;
        };
        self.pending_open_last
            .set(target_open && open_at_last && !self.is_open());
        let cause = (source == Some(ChangeSource::Agent)).then_some(ChangeSource::Agent);
        let details = ChangeDetails::new(reason, resolve_source(reason, source, cause));
        self.notify_change(target_open, details.clone());
        let superseded = scope.is_superseded();
        drop(scope);
        if superseded {
            return;
        }
        if details.is_canceled() {
            self.pending_open_last.set(false);
            self.pending_async_close.set(false);
            if controlled {
                self.sync_open();
                self.request_observation();
            }
            return;
        }
        self.dispatch_raw(event, false);
        if controlled {
            let awaiting_async_close = !target_open
                && self.stack.borrow().is_open(self.id)
                && self.open_source.controlled().is_some_and(Signal::get);
            if awaiting_async_close {
                self.pending_async_close.set(true);
            } else {
                self.pending_async_close.set(false);
                self.sync_open();
            }
            self.request_observation();
        } else if !self.is_open() {
            self.pending_open_last.set(false);
        }
    }

    /// 生命周期事件（窗口隐藏/关闭、锚点可见性/失效）：强制关闭并通知 `on_open_change`。
    fn dispatch_lifecycle(&self, event: PopupEvent) {
        self.pending_open_last.set(false);
        self.pending_async_close.set(false);
        self.dispatch_raw(event, true);
    }

    fn dispatch_raw(&self, event: PopupEvent, notify_lifecycle: bool) {
        let update = self.stack.borrow_mut().apply(event);
        self.apply(update, notify_lifecycle);
    }

    fn dispatch_set_open(&self, open: bool) {
        let id = self.id;
        self.dispatch_raw(
            PopupEvent::SetOpen {
                id,
                open,
                reason: ChangeReason::Imperative,
            },
            false,
        );
    }

    fn apply(&self, update: PopupUpdate<SelectZone>, notify_lifecycle: bool) {
        if update.is_empty() {
            return;
        }
        let (commands, changes) = update.into_parts();
        let open = self.stack.borrow().is_open(self.id);
        let mut state_changed = false;
        if self.open_snapshot.replace(open) != open {
            self.open.set(open);
            state_changed = true;
        }
        for command in commands {
            if let Command::Focus(SelectZone::Trigger) = command {
                let _ = self.trigger.focus();
            }
        }
        for change in changes {
            match change {
                PopupChange::Opened { .. } => {
                    state_changed = true;
                    if self.pending_open_last.replace(false) {
                        self.list.move_active(
                            zenui_behavior::selection::SelectionMove::Last,
                            Modifiers::new(false, false, false, false),
                            1,
                            Some(ChangeSource::Keyboard),
                        );
                    }
                    self.list.focus_active();
                }
                PopupChange::Closed { reason, .. } => {
                    state_changed = true;
                    self.pending_open_last.set(false);
                    if notify_lifecycle && lifecycle_close(reason) {
                        let details =
                            ChangeDetails::new(reason, resolve_source(reason, None, None));
                        self.notify_change(false, details);
                    }
                }
                _ => {}
            }
        }
        if state_changed {
            self.controller.notify();
        }
    }

    /// 把受控打开来源的观察值收敛到弹层栈。
    ///
    /// 生命周期关闭后的旧 `true` 由弹层栈的失效记忆拒绝，不由适配器维护
    /// 第二份 suppress 状态。
    fn sync_open(&self) {
        let Some(signal) = self.open_source.controlled() else {
            return;
        };
        let desired = signal.get();
        let id = self.id;
        self.dispatch_raw(
            PopupEvent::SyncOpen {
                id,
                open: desired,
                reason: ChangeReason::Imperative,
            },
            false,
        );
    }

    fn sync_open_unless_preempted(&self) -> bool {
        if self.open_source.controlled().is_none() {
            return true;
        }
        self.pending_async_close.set(false);
        let gate_before = self.open_gate.generation();
        self.sync_open();
        if !self.is_open() {
            self.pending_open_last.set(false);
        }
        self.open_gate.generation() == gate_before
    }

    fn dismiss_with_sync(&self, event: PopupEvent, source: Option<ChangeSource>) {
        if !self.sync_open_unless_preempted() {
            return;
        }
        self.dispatch_change(event, source);
    }

    pub(crate) fn request_open(
        &self,
        open: bool,
        reason: ChangeReason,
        source: Option<ChangeSource>,
    ) {
        self.request_open_with_position(open, reason, source, false);
    }

    fn request_open_with_position(
        &self,
        open: bool,
        reason: ChangeReason,
        source: Option<ChangeSource>,
        open_at_last: bool,
    ) {
        let controlled = self.open_source.controlled().is_some();
        let id = self.id;
        if controlled {
            if !self.sync_open_unless_preempted() {
                return;
            }
            // 显式意图先经 `on_open_change` 校验是否取消，再进入状态机记录
            // 失效后的重开资格并同步最终受控值。
            if open {
                self.dispatch_change_with_intent(
                    PopupEvent::RequestOpen { id, reason },
                    source,
                    open_at_last,
                );
            } else if self.is_open() {
                self.dispatch_change_with_intent(
                    PopupEvent::RequestClose { id, reason },
                    source,
                    false,
                );
            } else {
                self.pending_open_last.set(false);
                self.open_gate.note_noop_target(false);
                self.request_observation();
            }
            return;
        }
        if open == self.is_open() {
            self.pending_open_last.set(false);
            self.open_gate.note_noop_target(open);
            return;
        }
        if open {
            self.dispatch_change_with_intent(
                PopupEvent::RequestOpen { id, reason },
                source,
                open_at_last,
            );
        } else {
            self.dispatch_change_with_intent(
                PopupEvent::RequestClose { id, reason },
                source,
                false,
            );
        }
    }

    fn toggle(&self, source: Option<ChangeSource>) {
        if !self.sync_open_unless_preempted() {
            return;
        }
        self.request_open(!self.is_open(), ChangeReason::TriggerPress, source);
    }

    pub(crate) fn clear_selection(&self, source: Option<ChangeSource>) {
        self.list.clear(source);
        self.controller.notify();
    }

    pub(crate) fn trigger_click(&self, event: &mut ClickEvent) {
        event.consume();
        if self.list.is_disabled() {
            return;
        }
        if !self.sync_open_unless_preempted() {
            return;
        }
        let source = Some(ChangeSource::of_input(event.source(), event.pointer_type()));
        self.toggle(source);
    }

    /// 预测被动 `SyncOpen` 后的打开状态，完整遵守失效记忆与锚点可见性规则且不修改任何状态。
    fn effective_open_on_sync(&self) -> bool {
        let Some(signal) = self.open_source.controlled() else {
            return self.is_open();
        };
        let desired = signal.get();
        if desired == self.is_open() {
            return desired;
        }
        let mut preview = self.stack.borrow().clone();
        let _ = preview.apply(PopupEvent::SyncOpen {
            id: self.id,
            open: desired,
            reason: ChangeReason::Imperative,
        });
        preview.is_open(self.id)
    }

    pub(crate) fn trigger_change(&self, event: &mut ChangeEvent) {
        event.consume();
        let proposed = event.proposed();
        if proposed && self.list.is_disabled() {
            return;
        }
        if proposed == self.effective_open_on_sync() {
            return;
        }
        if !self.sync_open_unless_preempted() {
            return;
        }
        if proposed != self.is_open() {
            let source = Some(ChangeSource::of_input(event.source(), None));
            self.request_open(proposed, ChangeReason::TriggerPress, source);
        }
    }

    pub(crate) fn trigger_focus(&self, _event: &mut zenui_runtime::FocusEvent) {}

    pub(crate) fn trigger_key(&self, event: &mut KeyEvent) {
        let modifiers = event.modifiers();
        if modifiers.alt() {
            return;
        }
        let effective_open = self.effective_open_on_sync();
        if effective_open {
            let handled = matches!(
                event.key(),
                Key::Escape
                    | Key::Tab
                    | Key::ArrowUp
                    | Key::ArrowDown
                    | Key::Home
                    | Key::End
                    | Key::PageUp
                    | Key::PageDown
                    | Key::Space
                    | Key::Enter
                    | Key::Character(_)
            );
            if !handled {
                return;
            }
        } else {
            if modifiers.control() || modifiers.meta() {
                return;
            }
            match event.key() {
                Key::Enter | Key::Space | Key::ArrowDown | Key::ArrowUp => {
                    if event.repeat() || self.list.is_disabled() {
                        event.consume();
                        return;
                    }
                }
                Key::Delete | Key::Backspace if self.clearable => {
                    if self.is_open() && !self.sync_open_unless_preempted() {
                        return;
                    }
                    if !self.is_open() {
                        event.consume();
                        self.clear_selection(Some(ChangeSource::Keyboard));
                    }
                    return;
                }
                _ => return,
            }
        }
        if !self.sync_open_unless_preempted() {
            return;
        }
        let source = Some(ChangeSource::Keyboard);
        if self.is_open() {
            match event.key() {
                Key::Escape => {
                    event.consume();
                    self.dispatch_change(PopupEvent::Escape, source);
                }
                Key::Tab => {
                    self.dispatch_change(PopupEvent::FocusChanged { to: None }, source);
                }
                Key::ArrowUp
                | Key::ArrowDown
                | Key::Home
                | Key::End
                | Key::PageUp
                | Key::PageDown
                | Key::Space
                | Key::Enter
                | Key::Character(_) => self.list.row_key(event),
                _ => {}
            }
            return;
        }
        if modifiers.control() || modifiers.meta() {
            return;
        }
        match event.key() {
            Key::Enter | Key::Space | Key::ArrowDown => {
                event.consume();
                if event.repeat() || self.list.is_disabled() {
                    return;
                }
                self.request_open(true, ChangeReason::TriggerPress, source);
            }
            Key::ArrowUp => {
                event.consume();
                if event.repeat() || self.list.is_disabled() {
                    return;
                }
                self.request_open_with_position(true, ChangeReason::TriggerPress, source, true);
            }
            Key::Delete | Key::Backspace if self.clearable => {
                event.consume();
                self.clear_selection(source);
            }
            _ => {}
        }
    }
}

impl crate::overlay_shell::AnchoredFacts for Rc<SelectInner> {
    fn anchor_visible(&self, visible: bool) {
        self.handle_anchor_visibility(visible);
    }

    fn anchor_lost(&self) {
        self.handle_anchor_lost();
    }
}
