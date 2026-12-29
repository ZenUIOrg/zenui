//! `NativeSelect` 内部状态机：选项名册同步、弹层栈开合协议、roving 导航与首字键入。

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::rc::{Rc, Weak};
use std::time::Duration;

use zenui_behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource, Command, resolve_source};
use zenui_behavior::popup::{
    FocusRestore, PopupChange, PopupConfig, PopupEvent, PopupId, PopupOwnership, PopupStack,
    PopupUpdate,
};
use zenui_behavior::roving::collection::{CollectionStep, move_index};
use zenui_runtime::{
    ChangeEvent, ClickEvent, DeadlineSource, DeadlineSourceError, ElementRef, Key, KeyEvent,
    MountError, OpenObservation, Owner, PreparedDeadlines, Read, RuntimeClock, Signal, Typeahead,
    TypeaheadItem, element_ref, memo, signal,
};

use super::{
    NativeSelectContextBuilder, NativeSelectOpen, NativeSelectOpenChange, NativeSelectValue,
};
use crate::control::{BoolProp, DirectionProp, RosterSyncSlot, StringChange};
use crate::overlay_shell::{AnchoredFacts, OpenChangeGate};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum NativeSelectZone {
    Trigger,
    Panel,
}

struct RegisteredOption {
    id: u64,
    value: String,
    label: String,
    element: ElementRef,
    disabled: BoolProp,
    owner: Owner,
}

pub(super) struct NativeSelectCore {
    pub(super) root: ElementRef,
    pub(super) trigger: ElementRef,
    pub(super) panel: ElementRef,
    source: NativeSelectValue,
    local_value: Signal<Option<String>>,
    pub(super) value_read: Read<Option<String>>,
    pub(super) open_source: NativeSelectOpen,
    pub(super) open: Signal<bool>,
    open_snapshot: Cell<bool>,
    stack: RefCell<PopupStack<NativeSelectZone>>,
    popup_id: PopupId,
    open_gate: OpenChangeGate,
    observation: RefCell<Option<OpenObservation>>,
    pending_open_last: Cell<bool>,
    pending_async_close: Cell<bool>,
    on_open_change: Option<NativeSelectOpenChange>,
    placeholder: Read<String>,
    pub(super) aria_label: Option<Read<String>>,
    pub(super) labelled_by: Option<ElementRef>,
    pub(super) described_by: Option<ElementRef>,
    pub(super) direction: DirectionProp,
    wrap: bool,
    pub(super) disabled: BoolProp,
    pub(super) disabled_read: Read<bool>,
    pub(super) read_only: BoolProp,
    pub(super) read_only_read: Read<bool>,
    pub(super) required: BoolProp,
    pub(super) invalid: BoolProp,
    on_value_change: Option<StringChange>,
    roster_version: Signal<u64>,
    roster_epoch: Cell<u64>,
    synced_epoch: Cell<u64>,
    next_id: Cell<u64>,
    items: RefCell<Vec<RegisteredOption>>,
    pub(super) roster_sync: RosterSyncSlot,
    typeahead: RefCell<Typeahead>,
    clock: RefCell<Option<RuntimeClock>>,
}

pub(super) struct NativeSelectRosterSyncSource {
    pub(super) core: Weak<NativeSelectCore>,
    pub(super) due: bool,
}

impl DeadlineSource for NativeSelectRosterSyncSource {
    fn next_timeout(&mut self) -> Result<Option<Duration>, DeadlineSourceError> {
        let Some(core) = self.core.upgrade() else {
            return Ok(None);
        };
        if core.needs_roster_sync() {
            Ok(Some(Duration::ZERO))
        } else {
            Ok(None)
        }
    }

    fn prepare(&mut self) -> Result<Option<PreparedDeadlines>, DeadlineSourceError> {
        let Some(core) = self.core.upgrade() else {
            self.due = false;
            return Ok(None);
        };
        if core.needs_roster_sync() {
            self.due = true;
            Ok(Some(PreparedDeadlines::new(1)))
        } else {
            self.due = false;
            Ok(None)
        }
    }

    fn execute_next(&mut self) -> Result<bool, DeadlineSourceError> {
        if self.due {
            self.due = false;
            if let Some(core) = self.core.upgrade() {
                core.flush_roster_sync();
            }
        }
        Ok(false)
    }
}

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

impl NativeSelectCore {
    pub(super) fn from_builder(builder: NativeSelectContextBuilder) -> Self {
        let initial = builder.value.read_once();
        let local_value = signal(initial);
        let value_read = if builder.value.is_controlled() {
            let source = builder.value.clone();
            Read::from(memo(move || source.read_tracked()))
        } else {
            Read::from(local_value)
        };
        let ownership = if builder.open.controlled().is_some() {
            PopupOwnership::Controlled
        } else {
            PopupOwnership::Uncontrolled
        };
        let mut stack = PopupStack::new();
        let popup_id = stack
            .register(
                PopupConfig::new(NativeSelectZone::Panel)
                    .with_trigger(NativeSelectZone::Trigger)
                    .with_ownership(ownership)
                    .with_focus_restore(FocusRestore::Trigger),
            )
            .expect("single native select popup registration cannot exhaust stack");
        let initial_open = builder.open.initial();
        if initial_open {
            // 挂载期只初始化弹层栈状态，不提前调用尚未绑定的 ElementRef::focus。
            let _ = stack.apply(PopupEvent::SetOpen {
                id: popup_id,
                open: true,
                reason: ChangeReason::Imperative,
            });
        }
        let open = signal(initial_open);
        let disabled_read = builder.disabled.as_fail_closed_read();
        let read_only_read = builder.read_only.as_fail_closed_read();
        Self {
            root: element_ref(),
            trigger: element_ref(),
            panel: element_ref(),
            source: builder.value,
            local_value,
            value_read,
            open_source: builder.open,
            open,
            open_snapshot: Cell::new(initial_open),
            stack: RefCell::new(stack),
            popup_id,
            open_gate: OpenChangeGate::new(),
            observation: RefCell::new(None),
            pending_open_last: Cell::new(false),
            pending_async_close: Cell::new(false),
            on_open_change: builder.on_open_change,
            placeholder: builder.placeholder,
            aria_label: builder.aria_label,
            labelled_by: builder.labelled_by,
            described_by: builder.described_by,
            direction: builder.direction,
            wrap: builder.wrap,
            disabled: builder.disabled,
            disabled_read,
            read_only: builder.read_only,
            read_only_read,
            required: builder.required,
            invalid: builder.invalid,
            on_value_change: builder.on_value_change,
            roster_version: signal(0),
            roster_epoch: Cell::new(0),
            synced_epoch: Cell::new(0),
            next_id: Cell::new(1),
            items: RefCell::new(Vec::new()),
            roster_sync: RosterSyncSlot::default(),
            typeahead: RefCell::new(Typeahead::with_default_timeout()),
            clock: RefCell::new(None),
        }
    }

    pub(super) fn set_clock(&self, clock: RuntimeClock) {
        *self.clock.borrow_mut() = Some(clock);
    }

    pub(super) fn current_value(&self) -> Option<String> {
        if self.source.is_controlled() {
            self.source.read_once()
        } else {
            self.local_value.try_get_once().ok().flatten()
        }
    }

    pub(super) fn value_tracked(&self) -> Option<String> {
        if self.source.is_controlled() {
            self.source.read_tracked()
        } else {
            self.local_value.try_get().ok().flatten()
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.open_snapshot.get()
    }

    fn is_disabled_once(&self) -> bool {
        self.disabled.read_once_or(true)
    }

    fn is_read_only_once(&self) -> bool {
        self.read_only.read_once_or(true)
    }

    pub(super) fn notify_roster_changed(&self) {
        self.roster_sync.notify();
    }

    fn sync_document_order(&self) {
        let Ok(mut items) = self.items.try_borrow_mut() else {
            return;
        };
        if items.len() < 2 {
            return;
        }
        let first = items[0].element;
        let comparable = items
            .iter()
            .skip(1)
            .all(|it| matches!(first.compare_document_order(it.element), Ok(Some(_))));
        if !comparable {
            return;
        }
        items.sort_by(|a, b| {
            if a.id == b.id {
                return Ordering::Equal;
            }
            a.element
                .compare_document_order(b.element)
                .ok()
                .flatten()
                .unwrap_or_else(|| a.id.cmp(&b.id))
        });
    }

    pub(super) fn register_option(
        &self,
        value: String,
        label: String,
        element: ElementRef,
        disabled: BoolProp,
        owner: Owner,
    ) -> Result<u64, MountError> {
        {
            let items = self.items.borrow();
            if items
                .iter()
                .any(|item| item.value == value && !item.owner.is_being_replaced())
            {
                return Err(MountError::Component("NativeSelectOption"));
            }
        }
        let id = self.next_id.get();
        self.next_id.set(id.wrapping_add(1).max(1));
        self.items.borrow_mut().push(RegisteredOption {
            id,
            value,
            label,
            element,
            disabled,
            owner,
        });
        self.roster_epoch
            .set(self.roster_epoch.get().wrapping_add(1));
        self.notify_roster_changed();
        Ok(id)
    }

    pub(super) fn unregister_option(&self, id: u64) {
        let removed = {
            let mut items = self.items.borrow_mut();
            let before = items.len();
            items.retain(|item| item.id != id);
            items.len() != before
        };
        if removed {
            self.roster_epoch
                .set(self.roster_epoch.get().wrapping_add(1));
            self.notify_roster_changed();
        }
    }

    pub(super) fn needs_roster_sync(&self) -> bool {
        self.roster_epoch.get() != self.synced_epoch.get()
    }

    pub(super) fn flush_roster_sync(&self) {
        self.sync_document_order();
        let epoch = self.roster_epoch.get();
        if epoch != self.synced_epoch.get() {
            self.synced_epoch.set(epoch);
            self.roster_version.set(epoch);
        }
    }

    fn active_snapshots(&self) -> Vec<(String, String, ElementRef, BoolProp)> {
        self.items
            .borrow()
            .iter()
            .filter(|item| !item.owner.is_being_replaced())
            .map(|item| {
                (
                    item.value.clone(),
                    item.label.clone(),
                    item.element,
                    item.disabled.clone(),
                )
            })
            .collect()
    }

    pub(super) fn display_label_tracked(&self) -> (String, bool) {
        self.root.track_subtree_structure();
        let _ = self.roster_version.try_get();
        let current = self.value_tracked();
        if let Some(ref val) = current {
            let matched = {
                let items = self.items.borrow();
                items
                    .iter()
                    .find(|item| !item.owner.is_being_replaced() && item.value == *val)
                    .map(|item| item.label.clone())
            };
            if let Some(label) = matched {
                return (label, val.is_empty());
            }
            if !val.is_empty() {
                return (val.clone(), false);
            }
        }
        let ph = self.placeholder.clone().read_tracked().unwrap_or_default();
        (ph, true)
    }

    fn option_disabled_once(&self, value: &str) -> bool {
        if self.is_disabled_once() {
            return true;
        }
        let disabled = {
            let items = self.items.borrow();
            items
                .iter()
                .find(|item| !item.owner.is_being_replaced() && item.value == value)
                .map(|item| item.disabled.clone())
        };
        disabled.is_none_or(|prop| prop.read_once_or(true))
    }

    pub(super) fn select_value(
        &self,
        value: &str,
        reason: ChangeReason,
        source: Option<ChangeSource>,
        close_after: bool,
    ) -> bool {
        if self.option_disabled_once(value) {
            return false;
        }
        if self.is_read_only_once() {
            if close_after && self.is_open() {
                self.request_open(false, reason, source, false);
            }
            return false;
        }
        let unchanged = self.current_value().as_deref() == Some(value);
        if !unchanged {
            let details = ChangeDetails::new(reason, resolve_source(reason, source, None));
            if let Some(handler) = &self.on_value_change
                && !handler.emit(value.to_owned(), details.clone())
            {
                return false;
            }
            if details.is_canceled() {
                return false;
            }
            if !self.source.is_controlled() {
                self.local_value.set(Some(value.to_owned()));
            }
        }
        if close_after && self.is_open() {
            self.request_open(false, reason, source, false);
        }
        !unchanged
    }

    fn focus_initial_option(&self, open_at_last: bool) {
        self.sync_document_order();
        let snapshot = self.active_snapshots();
        let selected = self.current_value();
        let enabled: Vec<(String, ElementRef)> = snapshot
            .into_iter()
            .filter(|(_, _, _, dis)| !dis.read_once_or(true))
            .map(|(val, _, el, _)| (val, el))
            .collect();
        let target = if open_at_last {
            enabled.last().map(|(_, el)| *el)
        } else if let Some(ref sel) = selected
            && let Some((_, el)) = enabled.iter().find(|(v, _)| v == sel)
        {
            Some(*el)
        } else {
            enabled.first().map(|(_, el)| *el)
        };
        if let Some(el) = target {
            if el.focus().is_err() {
                let _ = self.panel.focus();
            }
        } else {
            let _ = self.panel.focus();
        }
    }

    fn move_option_focus(&self, current_value: &str, step: CollectionStep) {
        self.sync_document_order();
        let snapshot = self.active_snapshots();
        let count = snapshot.len();
        if count == 0 {
            return;
        }
        let enabled_flags: Vec<bool> = snapshot
            .iter()
            .map(|(_, _, _, dis)| !dis.read_once_or(true))
            .collect();
        let from = snapshot
            .iter()
            .position(|(val, _, _, _)| val == current_value)
            .unwrap_or(0);
        let next_idx = match step {
            CollectionStep::First => enabled_flags.iter().position(|&en| en),
            CollectionStep::Last => enabled_flags.iter().rposition(|&en| en),
            CollectionStep::Delta(delta) => {
                let dir = if delta >= 0 { 1 } else { -1 };
                let mut cursor = from;
                let mut found = None;
                for _ in 0..count {
                    let Some(next) =
                        move_index(cursor, CollectionStep::Delta(dir), count, self.wrap)
                    else {
                        break;
                    };
                    if next == cursor {
                        break;
                    }
                    if enabled_flags[next] {
                        found = Some(next);
                        break;
                    }
                    cursor = next;
                }
                found
            }
        };
        if let Some(idx) = next_idx {
            let _ = snapshot[idx].2.focus();
        }
    }

    fn typeahead_match(
        &self,
        current_value: Option<&str>,
        ch: char,
    ) -> Option<(String, ElementRef)> {
        self.sync_document_order();
        let snapshot = self.active_snapshots();
        if snapshot.is_empty() {
            return None;
        }
        let enabled: Vec<bool> = snapshot
            .iter()
            .map(|(_, _, _, dis)| !dis.read_once_or(true))
            .collect();
        let items: Vec<TypeaheadItem<'_>> = snapshot
            .iter()
            .enumerate()
            .map(|(i, (_, label, _, _))| TypeaheadItem::new(label.as_str(), enabled[i]))
            .collect();
        let current_idx =
            current_value.and_then(|val| snapshot.iter().position(|(v, _, _, _)| v == val));
        let now = self
            .clock
            .borrow()
            .as_ref()
            .map_or(Duration::ZERO, RuntimeClock::now);
        let text = ch.to_string();
        let matched_idx = self
            .typeahead
            .borrow_mut()
            .select(&text, now, &items, current_idx);
        matched_idx.map(|idx| (snapshot[idx].0.clone(), snapshot[idx].2))
    }

    pub(super) fn set_observation(&self, observation: OpenObservation) {
        if let Ok(mut slot) = self.observation.try_borrow_mut() {
            *slot = Some(observation);
        }
    }

    fn request_observation(&self) {
        if let Ok(slot) = self.observation.try_borrow()
            && let Some(obs) = slot.as_ref()
        {
            obs.request();
        }
    }

    pub(super) fn observed_source(&self, open: bool) {
        if open && self.pending_async_close.get() && self.stack.borrow().is_open(self.popup_id) {
            return;
        }
        self.pending_async_close.set(false);
        if !open {
            self.pending_open_last.set(false);
        }
        let id = self.popup_id;
        self.dispatch_raw(
            PopupEvent::SyncOpen {
                id,
                open,
                reason: ChangeReason::Imperative,
            },
            false,
        );
    }

    fn notify_open_change(&self, open: bool, details: ChangeDetails) {
        if let Some(handler) = &self.on_open_change {
            handler.call(open, details);
        }
    }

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
        self.notify_open_change(target_open, details.clone());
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
                && self.stack.borrow().is_open(self.popup_id)
                && self
                    .open_source
                    .controlled()
                    .is_some_and(|sig| sig.try_get_once().unwrap_or(false));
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

    pub(super) fn dispatch_lifecycle(&self, event: PopupEvent) {
        self.pending_open_last.set(false);
        self.pending_async_close.set(false);
        self.dispatch_raw(event, true);
    }

    fn dispatch_raw(&self, event: PopupEvent, notify_lifecycle: bool) {
        let update = self.stack.borrow_mut().apply(event);
        self.apply_update(update, notify_lifecycle);
    }

    fn apply_update(&self, update: PopupUpdate<NativeSelectZone>, notify_lifecycle: bool) {
        if update.is_empty() {
            return;
        }
        let (commands, changes) = update.into_parts();
        let open = self.stack.borrow().is_open(self.popup_id);
        if self.open_snapshot.replace(open) != open {
            self.open.set(open);
        }
        for command in commands {
            if let Command::Focus(NativeSelectZone::Trigger) = command {
                let _ = self.trigger.focus();
            }
        }
        for change in changes {
            match change {
                PopupChange::Opened { .. } => {
                    self.typeahead.borrow_mut().reset();
                    let open_last = self.pending_open_last.replace(false);
                    self.focus_initial_option(open_last);
                }
                PopupChange::Closed { reason, .. } => {
                    self.pending_open_last.set(false);
                    self.typeahead.borrow_mut().reset();
                    if notify_lifecycle && lifecycle_close(reason) {
                        let details =
                            ChangeDetails::new(reason, resolve_source(reason, None, None));
                        self.notify_open_change(false, details);
                    }
                }
                _ => {}
            }
        }
    }

    fn sync_open(&self) {
        let Some(sig) = self.open_source.controlled() else {
            return;
        };
        let desired = sig.try_get_once().unwrap_or(false);
        let id = self.popup_id;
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
        let before = self.open_gate.generation();
        self.sync_open();
        if !self.is_open() {
            self.pending_open_last.set(false);
        }
        self.open_gate.generation() == before
    }

    fn effective_open_on_sync(&self) -> bool {
        let Some(sig) = self.open_source.controlled() else {
            return self.is_open();
        };
        let desired = sig.try_get_once().unwrap_or(false);
        if desired == self.is_open() {
            return desired;
        }
        let mut preview = self.stack.borrow().clone();
        let _ = preview.apply(PopupEvent::SyncOpen {
            id: self.popup_id,
            open: desired,
            reason: ChangeReason::Imperative,
        });
        preview.is_open(self.popup_id)
    }

    pub(super) fn dismiss_with_sync(&self, event: PopupEvent, source: Option<ChangeSource>) {
        if !self.sync_open_unless_preempted() {
            return;
        }
        self.dispatch_change_with_intent(event, source, false);
    }

    pub(super) fn request_open(
        &self,
        open: bool,
        reason: ChangeReason,
        source: Option<ChangeSource>,
        open_at_last: bool,
    ) {
        if open && self.is_disabled_once() {
            return;
        }
        let controlled = self.open_source.controlled().is_some();
        let id = self.popup_id;
        if controlled {
            if !self.sync_open_unless_preempted() {
                return;
            }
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

    pub(super) fn trigger_click(&self, event: &mut ClickEvent) {
        event.consume();
        if self.is_disabled_once() {
            return;
        }
        if !self.sync_open_unless_preempted() {
            return;
        }
        let source = Some(ChangeSource::of_input(event.source(), event.pointer_type()));
        self.request_open(!self.is_open(), ChangeReason::TriggerPress, source, false);
    }

    pub(super) fn trigger_change(&self, event: &mut ChangeEvent) {
        event.consume();
        let proposed = event.proposed();
        if proposed && self.is_disabled_once() {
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
            self.request_open(proposed, ChangeReason::TriggerPress, source, false);
        }
    }

    pub(super) fn trigger_key(&self, event: &mut KeyEvent) {
        let mods = event.modifiers();
        if mods.control() || mods.alt() || mods.meta() {
            return;
        }
        let effective_open = self.effective_open_on_sync();
        if effective_open {
            let handled = matches!(
                event.key(),
                Key::Escape | Key::Tab | Key::ArrowDown | Key::ArrowUp
            );
            if !handled {
                return;
            }
        } else {
            match event.key() {
                Key::Enter | Key::Space | Key::ArrowDown | Key::ArrowUp => {
                    if event.repeat() || self.is_disabled_once() {
                        event.consume();
                        return;
                    }
                }
                Key::Character(_) => {
                    if self.is_disabled_once() || self.is_read_only_once() {
                        return;
                    }
                }
                _ => return,
            }
        }
        if !self.sync_open_unless_preempted() {
            return;
        }
        if self.is_open() {
            match event.key() {
                Key::Escape => {
                    event.consume();
                    self.dispatch_change_with_intent(
                        PopupEvent::Escape,
                        Some(ChangeSource::Keyboard),
                        false,
                    );
                }
                Key::Tab => {
                    self.dispatch_change_with_intent(
                        PopupEvent::FocusChanged { to: None },
                        Some(ChangeSource::Keyboard),
                        false,
                    );
                }
                Key::ArrowDown => {
                    event.consume();
                    self.focus_initial_option(false);
                }
                Key::ArrowUp => {
                    event.consume();
                    self.focus_initial_option(true);
                }
                _ => {}
            }
            return;
        }
        if self.is_disabled_once() {
            return;
        }
        match event.key() {
            Key::Enter | Key::Space | Key::ArrowDown => {
                event.consume();
                if !event.repeat() {
                    self.request_open(
                        true,
                        ChangeReason::TriggerPress,
                        Some(ChangeSource::Keyboard),
                        false,
                    );
                }
            }
            Key::ArrowUp => {
                event.consume();
                if !event.repeat() {
                    self.request_open(
                        true,
                        ChangeReason::TriggerPress,
                        Some(ChangeSource::Keyboard),
                        true,
                    );
                }
            }
            Key::Character(ch) => {
                if !self.is_read_only_once()
                    && let Some((matched_val, _)) =
                        self.typeahead_match(self.current_value().as_deref(), ch)
                {
                    event.consume();
                    self.select_value(
                        &matched_val,
                        ChangeReason::ListNavigation,
                        Some(ChangeSource::Keyboard),
                        false,
                    );
                }
            }
            _ => {}
        }
    }

    pub(super) fn option_key(&self, option_value: &str, event: &mut KeyEvent) {
        let mods = event.modifiers();
        if mods.control() || mods.alt() || mods.meta() {
            return;
        }
        match event.key() {
            Key::ArrowDown => {
                event.consume();
                self.move_option_focus(option_value, CollectionStep::Delta(1));
            }
            Key::ArrowUp => {
                event.consume();
                self.move_option_focus(option_value, CollectionStep::Delta(-1));
            }
            Key::Home => {
                event.consume();
                self.move_option_focus(option_value, CollectionStep::First);
            }
            Key::End => {
                event.consume();
                self.move_option_focus(option_value, CollectionStep::Last);
            }
            Key::Enter | Key::Space => {
                event.consume();
                if !event.repeat() {
                    self.select_value(
                        option_value,
                        ChangeReason::ItemPress,
                        Some(ChangeSource::Keyboard),
                        true,
                    );
                }
            }
            Key::Escape => {
                event.consume();
                self.dismiss_with_sync(PopupEvent::Escape, Some(ChangeSource::Keyboard));
            }
            Key::Tab => {
                self.dismiss_with_sync(
                    PopupEvent::FocusChanged { to: None },
                    Some(ChangeSource::Keyboard),
                );
            }
            Key::Character(ch) => {
                if let Some((_, el)) = self.typeahead_match(Some(option_value), ch) {
                    event.consume();
                    let _ = el.focus();
                }
            }
            _ => {}
        }
    }

    pub(super) fn panel_key(&self, event: &mut KeyEvent) {
        let mods = event.modifiers();
        if mods.control() || mods.alt() || mods.meta() {
            return;
        }
        match event.key() {
            Key::Escape => {
                event.consume();
                self.dismiss_with_sync(PopupEvent::Escape, Some(ChangeSource::Keyboard));
            }
            Key::Tab => {
                self.dismiss_with_sync(
                    PopupEvent::FocusChanged { to: None },
                    Some(ChangeSource::Keyboard),
                );
            }
            Key::ArrowDown => {
                event.consume();
                self.focus_initial_option(false);
            }
            Key::ArrowUp => {
                event.consume();
                self.focus_initial_option(true);
            }
            _ => {}
        }
    }

    fn handle_anchor_visibility(&self, visible: bool) {
        let id = self.popup_id;
        if visible {
            self.dispatch_raw(PopupEvent::AnchorVisibility { id, visible: true }, false);
        } else {
            self.dispatch_lifecycle(PopupEvent::AnchorVisibility { id, visible: false });
        }
    }

    fn handle_anchor_lost(&self) {
        let id = self.popup_id;
        self.dispatch_lifecycle(PopupEvent::AnchorLost { id });
    }
}

impl AnchoredFacts for Rc<NativeSelectCore> {
    fn anchor_visible(&self, visible: bool) {
        self.handle_anchor_visibility(visible);
    }

    fn anchor_lost(&self) {
        self.handle_anchor_lost();
    }
}
