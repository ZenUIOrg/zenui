//! `DragReorder` 的组件适配器：拖拽、键盘移动、选择与自动滚动。
//!
//! 指针会话的相位、阈值、捕获与取消由 `DragBehavior` 拥有；组件把指针位移
//! 按显式行高换算成目标下标，把预览叠加在权威顺序上，并在抬起提交时只发出
//! 一次 `on_reorder`。取消只丢弃预览，不写顺序。自动滚动使用行为给出的
//! 建议增量与组件声明的行高/视口高度；真实偏移仍由宿主夹取。

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use zenui_behavior::drag::{DragAxis, DragBehavior, DragEvent, DragState, ScrollViewport};
use zenui_behavior::kernel::{
    BehaviorHost, BehaviorKey, ChangeDetails, ChangeReason, ChangeSource, Command, RuntimeClock,
    resolve_source,
};
use zenui_runtime::{
    BlurEvent, ClickEvent, ElementRef, EventSource, FocusEvent, Key, KeyEvent, Modifiers,
    MouseButton, PointerEvent, PointerType, Signal, Typeahead, TypeaheadItem,
};
use zenui_view::{HitLevel, Point};

use super::model::{Preview, ReorderModel, move_key, with_preview};
use super::props::{ReorderHandler, ReorderItem, ReorderSelectionHandler};
use crate::control::BoolProp;

/// 一次拖拽会话的上下文；按下之后到抬起/取消之前存在。
struct DragSession {
    /// 按下时的显示下标。
    origin: usize,
    /// 被拖动的稳定键。
    key: String,
    /// 本次手势已经请求过的滚动偏移累计量。
    applied_scroll: f32,
    /// 按下时从命中路径读到的列表根层级（携带本地尺寸与逆仿射矩阵）。
    root_level: Option<HitLevel>,
}

/// 行为宿主与视图事件的适配器。
pub(super) struct ReorderAdapter {
    host: BehaviorHost<Command<ElementRef>, RuntimeClock>,
    key: BehaviorKey<DragBehavior<ElementRef>>,
    model: ReorderModel,
    root: ElementRef,
    rows: Vec<ElementRef>,
    disabled: BoolProp,
    handle: bool,
    row_height: f32,
    viewport_height: Option<f32>,
    auto_scroll: bool,
    preview: Signal<Option<Preview>>,
    drop: Signal<Option<usize>>,
    active: Signal<Option<String>>,
    session: Option<DragSession>,
    on_reorder: ReorderHandler,
    on_select: ReorderSelectionHandler,
    typeahead: Typeahead,
}

impl ReorderAdapter {
    /// 由已启动的行为宿主构造；`host` 必须已挂到组件 owner 上。
    #[allow(
        clippy::too_many_arguments,
        reason = "the adapter is constructed once at mount; the fields are the complete dependency set"
    )]
    pub(super) fn new(
        host: BehaviorHost<Command<ElementRef>, RuntimeClock>,
        key: BehaviorKey<DragBehavior<ElementRef>>,
        model: ReorderModel,
        root: ElementRef,
        rows: Vec<ElementRef>,
        disabled: BoolProp,
        handle: bool,
        row_height: f32,
        viewport_height: Option<f32>,
        auto_scroll: bool,
        preview: Signal<Option<Preview>>,
        drop: Signal<Option<usize>>,
        active: Signal<Option<String>>,
        on_reorder: ReorderHandler,
        on_select: ReorderSelectionHandler,
        typeahead_timeout: Duration,
    ) -> Self {
        Self {
            host,
            key,
            model,
            root,
            rows,
            disabled,
            handle,
            row_height,
            viewport_height,
            auto_scroll,
            preview,
            drop,
            active,
            session: None,
            on_reorder,
            on_select,
            typeahead: Typeahead::new(typeahead_timeout),
        }
    }

    /// 按下拖拽手柄（或整行）；返回是否消费按下。
    pub(super) fn pointer_down(&mut self, slot: usize, event: &PointerEvent) -> bool {
        self.sync_gates();
        if self.disabled.current_or(true) {
            return false;
        }
        if self.session.is_some() || self.state().is_some_and(|state| state.is_active()) {
            // 第二个指针不建立第二个会话，也不合成选择 click。
            return true;
        }
        let order = self.model.order();
        let Some(key) = order.get(slot).cloned() else {
            return false;
        };
        if self.model.item(&key).is_some_and(|item| item.is_disabled()) {
            return false;
        }
        let root_level = self.root_level(event);
        self.session = Some(DragSession {
            origin: slot,
            key: key.clone(),
            applied_scroll: 0.0,
            root_level,
        });
        self.active.set(Some(key));
        self.sync_viewport();
        let position = self.session_position(event);
        self.dispatch(DragEvent::PointerDown {
            pointer_id: event.pointer_id(),
            primary: primary_pointer(event),
            position,
        });
        if !self.state().is_some_and(|state| state.is_active()) {
            self.session = None;
        }
        // 手柄按下是潜在的拖拽，不是选择；整行拖拽保留未达阈值时的点击候选。
        self.handle
    }

    /// 列表根上的指针移动；返回是否消费。
    pub(super) fn pointer_move(&mut self, event: &PointerEvent) -> bool {
        self.sync_gates();
        self.sync_viewport();
        let position = self.session_position(event);
        self.dispatch(DragEvent::PointerMove {
            pointer_id: event.pointer_id(),
            position,
        });
        let Some(state) = self.state() else {
            return false;
        };
        let matching = state.pointer_id() == Some(event.pointer_id());
        if matching && state.is_dragging() {
            self.update_preview(state);
            self.apply_auto_scroll(state);
        }
        matching && state.is_dragging()
    }

    /// 列表根上的抬起；返回是否消费。
    pub(super) fn pointer_up(&mut self, event: &PointerEvent) -> bool {
        let Some(before) = self.state() else {
            return false;
        };
        if before.pointer_id() != Some(event.pointer_id()) {
            return false;
        }
        let was_active = before.is_active();
        self.sync_gates();
        self.dispatch(DragEvent::PointerUp {
            pointer_id: event.pointer_id(),
        });
        let committed = self.state().is_some_and(|state| state.is_committed());
        let key = self.session.as_ref().map(|session| session.key.clone());
        if was_active && committed {
            let source = Some(ChangeSource::of_input(
                EventSource::Pointer,
                Some(event.pointer_type()),
            ));
            self.commit_preview(source);
        }
        self.clear_drag();
        if let Some(key) = key
            && was_active
        {
            self.focus_key(&key);
        }
        was_active && self.state().is_some_and(|state| state.suppresses_click())
    }

    /// 列表根上的取消；返回是否消费。
    pub(super) fn pointer_cancel(&mut self, event: &PointerEvent) -> bool {
        let Some(before) = self.state() else {
            return false;
        };
        if before.pointer_id() != Some(event.pointer_id()) {
            return false;
        }
        let was_active = before.is_active();
        self.dispatch(DragEvent::PointerCancel {
            pointer_id: event.pointer_id(),
        });
        self.clear_drag();
        was_active
    }

    /// 行获得焦点：更新 roving tab stop。
    pub(super) fn focus(&mut self, slot: usize) {
        if let Some(key) = self.model.order().get(slot) {
            self.active.set(Some(key.clone()));
        }
    }

    /// 行失焦：取消进行中的指针会话；键盘焦点在行间移动时没有会话。
    pub(super) fn blur(&mut self) {
        if self.session.is_some() {
            self.dispatch(DragEvent::Blur);
            self.clear_drag();
        }
    }

    /// 行点击：选择这一项。
    pub(super) fn click(&mut self, slot: usize, event: &ClickEvent) {
        if self.disabled.current_or(true) {
            return;
        }
        let order = self.model.order();
        let Some(key) = order.get(slot).cloned() else {
            return;
        };
        let source = Some(ChangeSource::of_input(event.source(), event.pointer_type()));
        self.select(&key, source);
    }

    /// 行键盘；返回是否消费。
    pub(super) fn key(&mut self, slot: usize, key: Key, modifiers: Modifiers) -> bool {
        if self.disabled.current_or(true)
            || self.session.is_some()
            || self.state().is_some_and(|state| state.is_active())
        {
            // 指针手势进行中不接受键盘重排或选择。
            return false;
        }
        let source = Some(ChangeSource::Keyboard);
        match key {
            Key::ArrowUp if modifiers.control() => {
                self.reorder_step(slot, -1, source);
            }
            Key::ArrowDown if modifiers.control() => {
                self.reorder_step(slot, 1, source);
            }
            Key::ArrowUp => self.focus_step(slot, FocusDirection::Backward),
            Key::ArrowDown => self.focus_step(slot, FocusDirection::Forward),
            Key::Home => self.focus_edge(FocusDirection::Backward),
            Key::End => self.focus_edge(FocusDirection::Forward),
            Key::Space | Key::Enter => {
                if let Some(key) = self.model.order().get(slot).cloned() {
                    self.select(&key, source);
                }
            }
            Key::Character(character)
                if !modifiers.control() && !modifiers.meta() && !modifiers.alt() =>
            {
                if character.is_control() {
                    return false;
                }
                self.typeahead_to(slot, character);
            }
            _ => return false,
        }
        true
    }

    /// 可打印字符：把 roving 焦点移到名称以累积查询开头的行，不改变选择。
    fn typeahead_to(&mut self, slot: usize, character: char) {
        let order = self.model.order();
        if order.is_empty() {
            return;
        }
        let current = self
            .active
            .get()
            .and_then(|key| order.iter().position(|candidate| *candidate == key))
            .unwrap_or(slot.min(order.len() - 1));
        let enabled: Vec<bool> = (0..order.len())
            .map(|index| self.enabled_at(&order, index))
            .collect();
        let candidates: Vec<TypeaheadItem<'_>> = order
            .iter()
            .zip(&enabled)
            .map(|(key, enabled)| {
                let label = self.model.item(key).map_or("", ReorderItem::label);
                TypeaheadItem::new(label, *enabled)
            })
            .collect();
        let now = self.host.now();
        let target = self
            .typeahead
            .select(&character.to_string(), now, &candidates, Some(current));
        drop(candidates);
        if let Some(target) = target {
            self.focus_slot(&order, target);
        }
    }

    fn state(&self) -> Option<DragState> {
        self.host.state(&self.key).copied()
    }

    /// 把指针位移换算成预览目标下标并更新落点指示。
    fn update_preview(&mut self, state: DragState) {
        let Some(session) = &self.session else {
            return;
        };
        let len = self.model.len();
        if len == 0 {
            return;
        }
        let translation = state.translation().y() + session.applied_scroll;
        let steps = translation / self.row_height;
        if !steps.is_finite() {
            return;
        }
        let steps = steps.round().clamp(-(len as f32), len as f32);
        let origin = session.origin as i32;
        let target = (origin + steps as i32).clamp(0, len as i32 - 1) as usize;
        let boundary = if target > session.origin {
            target + 1
        } else {
            target
        };
        let preview = Preview {
            key: session.key.clone(),
            target,
        };
        if self.preview.get().as_ref() != Some(&preview) {
            self.preview.set(Some(preview));
        }
        if self.drop.get() != Some(boundary) {
            self.drop.set(Some(boundary));
        }
    }

    /// 把行为给出的自动滚动建议落到列表根；偏移由宿主夹取，这里只跟踪
    /// 本次手势请求过的累计量用于下标换算。
    fn apply_auto_scroll(&mut self, state: DragState) {
        if !self.auto_scroll {
            return;
        }
        let Some(auto) = state.auto_scroll() else {
            return;
        };
        let max_offset = self
            .viewport()
            .map_or(0.0, |viewport| viewport.max_offset());
        let Some(session) = &self.session else {
            return;
        };
        let current = session.applied_scroll.clamp(0.0, max_offset);
        let proposed = auto.delta().round();
        let next = (current + proposed).clamp(0.0, max_offset);
        let applied = (next - current).round();
        if applied == 0.0 {
            return;
        }
        let _ = self.root.scroll_by(0, applied as i32);
        if let Some(session) = &mut self.session {
            session.applied_scroll = next;
        }
        self.sync_viewport();
    }

    /// 用当前会话的根矩形与累计滚动量重建滚动几何。
    fn sync_viewport(&mut self) {
        let viewport = self.viewport();
        self.dispatch(DragEvent::SetScrollViewport(viewport));
    }

    fn viewport(&self) -> Option<ScrollViewport> {
        if !self.auto_scroll {
            return None;
        }
        let viewport_height = self.viewport_height?;
        if viewport_height <= 0.0 {
            return None;
        }
        let session = self.session.as_ref()?;
        let level = session.root_level?;
        let (start, end, height) = if level.inv_world_transform().is_some() {
            let (_, height) = level.local_size();
            (0.0, height, height)
        } else {
            let rect = level.rect();
            if !rect.y().is_finite() {
                return None;
            }
            (rect.y(), rect.bottom(), rect.height())
        };
        if !(height.is_finite() && height > 0.0) {
            return None;
        }
        let viewport_height = viewport_height.min(height);
        let max_offset = (self.model.len() as f32 * self.row_height - viewport_height).max(0.0);
        let offset = session.applied_scroll.clamp(0.0, max_offset);
        Some(
            ScrollViewport::new(DragAxis::Vertical, start, end)
                .with_offset(offset)
                .with_max_offset(max_offset),
        )
    }

    /// 提交预览顺序；先运行回调并检查取消，只在顺序实际改变且未取消时发布。
    fn commit_preview(&mut self, source: Option<ChangeSource>) {
        if self.session.is_none() {
            return;
        }
        let current = self.model.order();
        let preview = self.preview.get();
        let pending = with_preview(current.clone(), preview.as_ref());
        if pending == current {
            return;
        }
        let reason = ChangeReason::Drag;
        let details = ChangeDetails::new(reason, resolve_source(reason, source, None));
        self.on_reorder.call(pending.clone(), details.clone());
        if details.is_canceled() {
            return;
        }
        self.model.publish_order(pending);
    }

    /// 移动键盘活动项；越过禁用项时继续扫描直到可用位置或边界。
    fn reorder_step(&mut self, slot: usize, direction: i32, source: Option<ChangeSource>) -> bool {
        let order = self.model.order();
        let key = self
            .active
            .get()
            .filter(|key| order.iter().any(|candidate| candidate == key))
            .or_else(|| order.get(slot).cloned());
        let Some(key) = key else {
            return false;
        };
        if self.model.item(&key).is_some_and(|item| item.is_disabled()) {
            return false;
        }
        let Some(position) = order.iter().position(|candidate| *candidate == key) else {
            return false;
        };
        let mut target = position as i32 + direction;
        while (0..order.len() as i32).contains(&target)
            && self
                .model
                .item(&order[target as usize])
                .is_some_and(|item| item.is_disabled())
        {
            target += direction;
        }
        if !(0..order.len() as i32).contains(&target) {
            return false;
        }
        let pending = move_key(order.clone(), &key, target as usize);
        if pending == order {
            return false;
        }
        let reason = ChangeReason::MoveKey;
        let details = ChangeDetails::new(reason, resolve_source(reason, source, None));
        self.on_reorder.call(pending.clone(), details.clone());
        if details.is_canceled() {
            return false;
        }
        self.model.publish_order(pending);
        self.focus_key(&key);
        true
    }

    /// 方向键把 roving 焦点移到相邻可用项。
    fn focus_step(&mut self, slot: usize, direction: FocusDirection) {
        let order = self.model.order();
        if order.is_empty() {
            return;
        }
        let active = self
            .active
            .get()
            .and_then(|key| order.iter().position(|candidate| *candidate == key))
            .unwrap_or(slot.min(order.len() - 1));
        let target = match direction {
            FocusDirection::Backward => (0..active)
                .rev()
                .find(|index| self.enabled_at(&order, *index)),
            FocusDirection::Forward => {
                (active + 1..order.len()).find(|index| self.enabled_at(&order, *index))
            }
        };
        if let Some(target) = target {
            self.focus_slot(&order, target);
        }
    }

    fn focus_edge(&mut self, direction: FocusDirection) {
        let order = self.model.order();
        let target = match direction {
            FocusDirection::Backward => {
                (0..order.len()).find(|index| self.enabled_at(&order, *index))
            }
            FocusDirection::Forward => (0..order.len())
                .rev()
                .find(|index| self.enabled_at(&order, *index)),
        };
        if let Some(target) = target {
            self.focus_slot(&order, target);
        }
    }

    fn focus_slot(&mut self, order: &[String], slot: usize) {
        let Some(key) = order.get(slot) else {
            return;
        };
        self.active.set(Some(key.clone()));
        if let Some(row) = self.rows.get(slot) {
            let _ = row.focus();
        }
    }

    fn focus_key(&mut self, key: &str) {
        let order = self.model.order();
        if let Some(slot) = order.iter().position(|candidate| candidate == key) {
            self.focus_slot(&order, slot);
        }
    }

    fn enabled_at(&self, order: &[String], index: usize) -> bool {
        order
            .get(index)
            .and_then(|key| self.model.item(key))
            .is_some_and(|item| !item.is_disabled())
    }

    fn select(&mut self, key: &str, source: Option<ChangeSource>) {
        let Some(item) = self.model.item(key) else {
            return;
        };
        if item.is_disabled() {
            return;
        }
        self.active.set(Some(key.to_owned()));
        if self.model.selected().as_deref() == Some(key) {
            return;
        }
        let reason = ChangeReason::ItemPress;
        let details = ChangeDetails::new(reason, resolve_source(reason, source, None));
        self.on_select.call(Some(key.to_owned()), details.clone());
        if details.is_canceled() {
            return;
        }
        self.model.publish_selection(Some(key.to_owned()));
    }

    fn clear_drag(&mut self) {
        self.preview.set(None);
        self.drop.set(None);
        self.session = None;
    }

    fn sync_gates(&mut self) {
        let enabled = !self.disabled.current_or(true);
        let already = self
            .state()
            .is_some_and(|state| state.is_enabled() == enabled);
        if !already {
            self.dispatch(DragEvent::SetEnabled(enabled));
            if self.state().is_some_and(|state| state.is_cancelled()) {
                self.clear_drag();
            }
        }
    }

    fn dispatch(&mut self, event: DragEvent) {
        let report = self.host.dispatch(&self.key, event);
        for command in report.into_commands() {
            let _ = command.apply();
        }
    }

    /// 指针在列表根本地坐标系下的位置；无逆变换时回落到场景坐标。
    fn session_position(&self, event: &PointerEvent) -> Point {
        self.session
            .as_ref()
            .and_then(|session| session.root_level)
            .and_then(|level| level.scene_to_local(event.position()))
            .unwrap_or_else(|| event.position())
    }

    /// 列表根层级：按下目标是手柄时跳过手柄与行两级；整行拖拽只跳过行。
    fn root_level(&self, event: &PointerEvent) -> Option<HitLevel> {
        let levels = event.hit_path().levels();
        let index = levels
            .iter()
            .position(|level| level.node() == event.current_target())?;
        let extra = if self.handle { 2 } else { 1 };
        levels.get(index + extra).copied()
    }
}

#[derive(Clone, Copy)]
enum FocusDirection {
    Backward,
    Forward,
}

/// 主指针 + 主键（触控/笔为主触点）。
fn primary_pointer(event: &PointerEvent) -> bool {
    event.is_primary()
        && match event.button() {
            Some(MouseButton::Primary) => true,
            None => matches!(event.pointer_type(), PointerType::Touch | PointerType::Pen),
            Some(_) => false,
        }
}

/// 拖拽手柄的按下处理器；返回是否消费。
pub(super) fn pointer_down_handler(
    slot: usize,
    adapter: Rc<RefCell<ReorderAdapter>>,
) -> impl FnMut(&mut PointerEvent) + 'static {
    move |event: &mut PointerEvent| {
        let consume = match adapter.try_borrow_mut() {
            Ok(mut adapter) => adapter.pointer_down(slot, event),
            Err(_) => false,
        };
        if consume {
            event.consume();
        }
    }
}

/// 列表根上的移动处理器。
pub(super) fn pointer_move_handler(
    adapter: Rc<RefCell<ReorderAdapter>>,
) -> impl FnMut(&mut PointerEvent) + 'static {
    move |event: &mut PointerEvent| {
        let consume = match adapter.try_borrow_mut() {
            Ok(mut adapter) => adapter.pointer_move(event),
            Err(_) => false,
        };
        if consume {
            event.consume();
        }
    }
}

/// 列表根上的抬起处理器。
pub(super) fn pointer_up_handler(
    adapter: Rc<RefCell<ReorderAdapter>>,
) -> impl FnMut(&mut PointerEvent) + 'static {
    move |event: &mut PointerEvent| {
        let consume = match adapter.try_borrow_mut() {
            Ok(mut adapter) => adapter.pointer_up(event),
            Err(_) => false,
        };
        if consume {
            event.consume();
        }
    }
}

/// 列表根上的取消处理器。
pub(super) fn pointer_cancel_handler(
    adapter: Rc<RefCell<ReorderAdapter>>,
) -> impl FnMut(&mut PointerEvent) + 'static {
    move |event: &mut PointerEvent| {
        let consume = match adapter.try_borrow_mut() {
            Ok(mut adapter) => adapter.pointer_cancel(event),
            Err(_) => false,
        };
        if consume {
            event.consume();
        }
    }
}

/// 行焦点处理器。
pub(super) fn focus_handler(
    slot: usize,
    adapter: Rc<RefCell<ReorderAdapter>>,
) -> impl FnMut(&mut FocusEvent) + 'static {
    move |_event: &mut FocusEvent| {
        if let Ok(mut adapter) = adapter.try_borrow_mut() {
            adapter.focus(slot);
        }
    }
}

/// 行失焦处理器。
pub(super) fn blur_handler(
    adapter: Rc<RefCell<ReorderAdapter>>,
) -> impl FnMut(&mut BlurEvent) + 'static {
    move |_event: &mut BlurEvent| {
        if let Ok(mut adapter) = adapter.try_borrow_mut() {
            adapter.blur();
        }
    }
}

/// 行点击处理器。
pub(super) fn click_handler(
    slot: usize,
    adapter: Rc<RefCell<ReorderAdapter>>,
) -> impl FnMut(&mut ClickEvent) + 'static {
    move |event: &mut ClickEvent| {
        if let Ok(mut adapter) = adapter.try_borrow_mut() {
            adapter.click(slot, event);
        }
    }
}

/// 行键盘处理器；只消费实际处理的键。
pub(super) fn key_handler(
    slot: usize,
    adapter: Rc<RefCell<ReorderAdapter>>,
) -> impl FnMut(&mut KeyEvent) + 'static {
    move |event: &mut KeyEvent| {
        let handled = match adapter.try_borrow_mut() {
            Ok(mut adapter) => adapter.key(slot, event.key(), event.modifiers()),
            Err(_) => false,
        };
        if handled {
            event.consume();
        }
    }
}
