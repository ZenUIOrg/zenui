//! `ResizableSplit` 的组件适配器：把指针、键盘与辅助技术输入喂给共享拖拽行为。
//!
//! 指针会话的相位、阈值、捕获与取消由 `DragBehavior` 拥有；组件只把指针
//! 位移按已提交的容器范围换算成比例，并把捕获/释放命令落到分隔条。取消
//! （失焦、`pointercancel`、禁用、隐藏与关闭）把比例恢复到按下时的值，这是
//! 与滑块不同的组件级策略：分栏的尺寸预览必须能回退。

use std::cell::RefCell;
use std::rc::Rc;

use zenui_behavior::drag::{DragBehavior, DragEvent, DragState};
use zenui_behavior::kernel::{BehaviorHost, BehaviorKey, Command, RuntimeClock};
use zenui_runtime::{
    BlurEvent, ElementRef, FocusEvent, InputEvent, Key, KeyEvent, Memo, MouseButton, PointerEvent,
    PointerEventKind, PointerType, Signal,
};
use zenui_style::Direction;
use zenui_view::{HitLevel, Point};

use super::props::{SplitHandler, SplitOrientation};
use crate::control::BoolProp;

/// 比例来源：本地 signal 或外部权威读源。
#[derive(Clone, Copy, Debug)]
pub(super) enum RatioModel {
    /// 组件自己的 signal；行为是唯一写入者。
    Local(Signal<f32>),
    /// 外部 signal 是比例权威。
    Signal(Signal<f32>),
    /// 外部 memo 是比例权威。
    Memo(Memo<f32>),
}

impl RatioModel {
    /// 原始比例；外部来源在这里注册依赖。
    pub(super) fn raw(self) -> f32 {
        match self {
            Self::Local(signal) => signal.get(),
            Self::Signal(signal) => signal.get(),
            Self::Memo(memo) => memo.get(),
        }
    }

    /// 非受控模式写入本地 signal；受控模式是只读。
    fn publish_local(self, ratio: f32) {
        if let Self::Local(signal) = self {
            signal.set(ratio);
        }
    }
}

/// 变化与手势结束回调。
#[derive(Clone)]
pub(super) struct Callbacks {
    /// 每次比例改变后调用。
    pub on_change: SplitHandler,
    /// 每个指针手势或离散操作结束时调用一次。
    pub on_change_end: SplitHandler,
}

/// 分栏行为宿主与视图事件的适配器。
pub(super) struct SplitAdapter {
    host: BehaviorHost<Command<ElementRef>, RuntimeClock>,
    key: BehaviorKey<DragBehavior<ElementRef>>,
    model: RatioModel,
    orientation: SplitOrientation,
    direction: Direction,
    min_ratio: f32,
    max_ratio: f32,
    step: f32,
    reset_ratio: f32,
    disabled: BoolProp,
    callbacks: Callbacks,
    /// 本次按下时从已提交命中路径读到的父容器层级（用于本地逆变换与主轴尺寸）。
    container_level: Option<HitLevel>,
    /// 本次按下时从已提交命中路径读到的容器主轴范围。
    extent: f32,
    /// 按下时的比例；取消与结束回调据此判断是否发生真实变化。
    gesture_start: Option<f32>,
    /// 本次手势是否真的提出过比例变化。
    gesture_changed: bool,
    /// 进行中的指针会话；禁用投影据此在会话期间保持关闭。
    gesture_active: Signal<bool>,
}

impl SplitAdapter {
    /// 由已启动的行为宿主构造；`host` 必须已挂到组件 owner 上。
    #[allow(
        clippy::too_many_arguments,
        reason = "the adapter is constructed once at mount; the fields are the complete dependency set"
    )]
    pub(super) fn new(
        host: BehaviorHost<Command<ElementRef>, RuntimeClock>,
        key: BehaviorKey<DragBehavior<ElementRef>>,
        model: RatioModel,
        orientation: SplitOrientation,
        direction: Direction,
        min_ratio: f32,
        max_ratio: f32,
        step: f32,
        reset_ratio: f32,
        disabled: BoolProp,
        callbacks: Callbacks,
        gesture_active: Signal<bool>,
    ) -> Self {
        Self {
            host,
            key,
            model,
            orientation,
            direction,
            min_ratio,
            max_ratio,
            step,
            reset_ratio,
            disabled,
            callbacks,
            container_level: None,
            extent: 0.0,
            gesture_start: None,
            gesture_changed: false,
            gesture_active,
        }
    }

    /// 当前已提交比例（夹取后）。
    pub(super) fn current(&self) -> f32 {
        self.clamp(self.model.raw())
    }

    /// 指针输入；返回是否应消费该事件。
    ///
    /// 按下的待定会话仍是点击候选，不消费；拖拽、提交与取消之后消费移动
    /// 与抬起，阻止同一次交互再合成 click/dblclick。
    pub(super) fn pointer(&mut self, event: &PointerEvent) -> bool {
        let kind = event.kind();
        let pointer_id = event.pointer_id();
        match kind {
            PointerEventKind::Down => {
                self.sync_gates();
                if self.disabled.current_or(true) {
                    return false;
                }
                if self.state().is_some_and(|state| state.is_active()) {
                    // 第二个指针不建立第二个会话；行为同时只服务一个指针。
                    return true;
                }
                self.container_level = self
                    .parent_level(event)
                    .filter(|level| level.inv_world_transform().is_some());
                self.extent = self.container_extent(event).unwrap_or(0.0);
                let start = self.current();
                self.gesture_start = Some(start);
                self.gesture_changed = false;
                let position = self.drag_position(event);
                self.dispatch(DragEvent::PointerDown {
                    pointer_id,
                    primary: primary_pointer(event),
                    position,
                });
                if !self.state().is_some_and(|state| state.is_active()) {
                    self.container_level = None;
                    self.gesture_start = None;
                    self.gesture_changed = false;
                }
                false
            }
            PointerEventKind::Move => {
                self.sync_gates();
                let position = self.drag_position(event);
                self.dispatch(DragEvent::PointerMove {
                    pointer_id,
                    position,
                });
                let Some(state) = self.state() else {
                    return false;
                };
                let matching = state.pointer_id() == Some(pointer_id);
                if matching
                    && state.is_dragging()
                    && let Some(start) = self.gesture_start
                    && self.extent.is_finite()
                    && self.extent > 0.0
                {
                    let translation = state.translation();
                    let delta = match self.orientation {
                        SplitOrientation::Horizontal => {
                            if self.direction.is_rtl() {
                                -translation.x()
                            } else {
                                translation.x()
                            }
                        }
                        SplitOrientation::Vertical => translation.y(),
                    };
                    let ratio = start + delta / self.extent;
                    if self.propose(ratio) {
                        self.gesture_changed = true;
                    }
                }
                matching && state.is_dragging()
            }
            PointerEventKind::Up => {
                let Some(before) = self.state() else {
                    return false;
                };
                if before.pointer_id() != Some(pointer_id) {
                    // 不匹配身份的抬起由行为忽略，也不结束当前手势。
                    return false;
                }
                let was_active = before.is_active();
                self.sync_gates();
                self.dispatch(DragEvent::PointerUp { pointer_id });
                if was_active && self.gesture_changed {
                    self.finish_gesture_end();
                }
                self.container_level = None;
                self.gesture_start = None;
                self.gesture_changed = false;
                was_active && self.state().is_some_and(|state| state.suppresses_click())
            }
            PointerEventKind::Cancel => {
                if !self
                    .state()
                    .is_some_and(|state| state.pointer_id() == Some(pointer_id))
                {
                    return false;
                }
                self.dispatch(DragEvent::PointerCancel { pointer_id });
                self.container_level = None;
                self.gesture_start = None;
                self.gesture_changed = false;
                true
            }
            PointerEventKind::Enter | PointerEventKind::Leave | PointerEventKind::LostCapture => {
                false
            }
        }
    }

    /// 键盘调整；返回是否消费该按键。
    ///
    /// 指针手势进行中不接受键盘调整：同一次交互仍然只有一个结束回调。
    pub(super) fn key(&mut self, key: Key) -> bool {
        if self.disabled.current_or(true) || self.pointer_active() {
            return false;
        }
        let rtl = self.direction.is_rtl();
        let target = match self.orientation {
            SplitOrientation::Horizontal => match key {
                Key::ArrowLeft => self.current() + if rtl { self.step } else { -self.step },
                Key::ArrowRight => self.current() + if rtl { -self.step } else { self.step },
                Key::Enter => self.reset_ratio,
                Key::Home => self.min_ratio,
                Key::End => self.max_ratio,
                _ => return false,
            },
            SplitOrientation::Vertical => match key {
                Key::ArrowUp => self.current() - self.step,
                Key::ArrowDown => self.current() + self.step,
                Key::Enter => self.reset_ratio,
                Key::Home => self.min_ratio,
                Key::End => self.max_ratio,
                _ => return false,
            },
        };
        if self.propose(target) {
            self.callbacks.on_change_end.call(self.current());
        }
        true
    }

    /// 焦点落到分隔条；焦点本身不改变比例。
    pub(super) fn focus(&mut self) {}

    /// 失焦取消进行中的指针会话并恢复按下时的比例。
    pub(super) fn blur(&mut self) {
        self.dispatch(DragEvent::Blur);
        self.container_level = None;
        self.gesture_start = None;
        self.gesture_changed = false;
    }

    /// 双击分隔条复位；返回是否消费这次双击。
    pub(super) fn double_click(&mut self) -> bool {
        if self.disabled.current_or(true) {
            return false;
        }
        if self.propose(self.reset_ratio) {
            self.callbacks.on_change_end.call(self.current());
        }
        true
    }

    /// 辅助技术 `input` 写入；值按百分比解释。
    pub(super) fn input(&mut self, value: f64) -> bool {
        if self.disabled.current_or(true) || !value.is_finite() {
            return false;
        }
        let ratio = (value / 100.0) as f32;
        if self.propose(ratio) {
            self.callbacks.on_change_end.call(self.current());
        }
        true
    }

    fn state(&self) -> Option<DragState> {
        self.host.state(&self.key).copied()
    }

    fn clamp(&self, ratio: f32) -> f32 {
        if ratio.is_nan() {
            return self.min_ratio;
        }
        ratio.clamp(self.min_ratio, self.max_ratio)
    }

    /// 提出一个新比例；受控模式只调用回调，非受控模式先写本地值。
    fn propose(&mut self, ratio: f32) -> bool {
        let ratio = self.clamp(ratio);
        let before = self.current();
        if ratio == before {
            return false;
        }
        self.model.publish_local(ratio);
        self.callbacks.on_change.call(ratio);
        true
    }

    /// 手势结束回调：只在实际比例仍不同于按下值时调用。
    fn finish_gesture_end(&self) {
        let Some(start) = self.gesture_start else {
            return;
        };
        let current = self.current();
        if current != self.clamp(start) {
            self.callbacks.on_change_end.call(current);
        }
    }

    fn pointer_active(&self) -> bool {
        self.state().is_some_and(|state| state.is_active())
    }

    fn sync_gates(&mut self) {
        let enabled = !self.disabled.current_or(true);
        let already = self
            .state()
            .is_some_and(|state| state.is_enabled() == enabled);
        if !already {
            self.dispatch(DragEvent::SetEnabled(enabled));
        }
    }

    fn dispatch(&mut self, event: DragEvent) {
        let was_cancelled = self.state().is_some_and(|state| state.is_cancelled());
        let report = self.host.dispatch(&self.key, event);
        for command in report.into_commands() {
            let _ = command.apply();
        }
        if let Some(state) = self.state()
            && state.is_cancelled()
            && !was_cancelled
        {
            self.restore_after_cancel();
        }
        self.refresh_gesture_active();
    }

    /// 取消把比例恢复到按下时的值；受控模式经 `on_change` 提议恢复。
    fn restore_after_cancel(&mut self) {
        if !self.gesture_changed {
            return;
        }
        let Some(start) = self.gesture_start.map(|ratio| self.clamp(ratio)) else {
            return;
        };
        if self.current() != start {
            self.model.publish_local(start);
            self.callbacks.on_change.call(start);
        }
        self.gesture_changed = false;
    }

    fn refresh_gesture_active(&mut self) {
        let active = self.pointer_active();
        if self.gesture_active.get() != active {
            self.gesture_active.set(active);
        }
    }

    /// 按下目标父元素的层级；命中路径缺失时返回 `None`。
    fn parent_level(&self, event: &PointerEvent) -> Option<HitLevel> {
        let levels = event.hit_path().levels();
        let index = levels
            .iter()
            .position(|level| level.node() == event.current_target())?;
        levels.get(index + 1).copied()
    }

    /// 指针在父容器本地坐标系下的位置；无逆变换时回落到场景坐标。
    fn drag_position(&self, event: &PointerEvent) -> Point {
        self.container_level
            .and_then(|level| level.scene_to_local(event.position()))
            .unwrap_or_else(|| event.position())
    }

    /// 按下目标父元素的已提交主轴范围；优先使用本地尺寸（配合本地逆变换实现任意 2D 变换不变）。
    fn container_extent(&self, event: &PointerEvent) -> Option<f32> {
        let extent = if let Some(level) = self.container_level {
            let (width, height) = level.local_size();
            match self.orientation {
                SplitOrientation::Horizontal => width,
                SplitOrientation::Vertical => height,
            }
        } else {
            let parent = self.parent_level(event)?;
            let rect = parent.rect();
            match self.orientation {
                SplitOrientation::Horizontal => rect.width(),
                SplitOrientation::Vertical => rect.height(),
            }
        };
        (extent.is_finite() && extent > 0.0).then_some(extent)
    }
}

/// 主指针 + 主键（触控/笔为主触点）；第二根触点不开始新的会话。
fn primary_pointer(event: &PointerEvent) -> bool {
    event.is_primary()
        && match event.button() {
            Some(MouseButton::Primary) => true,
            None => matches!(event.pointer_type(), PointerType::Touch | PointerType::Pen),
            Some(_) => false,
        }
}

/// 指针处理器；只在实际拖拽后消费事件。
pub(super) fn pointer_handler(
    slot: Rc<RefCell<SplitAdapter>>,
) -> impl FnMut(&mut PointerEvent) + 'static {
    move |event: &mut PointerEvent| {
        if matches!(
            event.kind(),
            PointerEventKind::Enter | PointerEventKind::Leave
        ) {
            return;
        }
        let consume = match slot.try_borrow_mut() {
            Ok(mut adapter) => adapter.pointer(event),
            Err(_) => false,
        };
        if consume {
            event.consume();
        }
    }
}

/// 焦点处理器；注册焦点能力并让失焦进入取消路径。
pub(super) fn focus_handler(slot: Rc<RefCell<SplitAdapter>>) -> impl FnMut(&mut FocusEvent) {
    move |_event: &mut FocusEvent| {
        if let Ok(mut adapter) = slot.try_borrow_mut() {
            adapter.focus();
        }
    }
}

/// 失焦处理器；取消进行中的指针会话并恢复按下时的比例。
pub(super) fn blur_handler(slot: Rc<RefCell<SplitAdapter>>) -> impl FnMut(&mut BlurEvent) {
    move |_event: &mut BlurEvent| {
        if let Ok(mut adapter) = slot.try_borrow_mut() {
            adapter.blur();
        }
    }
}

/// 键盘处理器；只消费分栏实际处理的键。
pub(super) fn key_handler(slot: Rc<RefCell<SplitAdapter>>) -> impl FnMut(&mut KeyEvent) {
    move |event: &mut KeyEvent| {
        let handled = match slot.try_borrow_mut() {
            Ok(mut adapter) => adapter.key(event.key()),
            Err(_) => false,
        };
        if handled {
            event.consume();
        }
    }
}

/// 辅助技术 `input` 处理器；值文本由 provider 量化并格式化。
pub(super) fn input_handler(slot: Rc<RefCell<SplitAdapter>>) -> impl FnMut(&mut InputEvent) {
    move |event: &mut InputEvent| {
        let Ok(value) = event.value().trim().parse::<f64>() else {
            return;
        };
        let handled = match slot.try_borrow_mut() {
            Ok(mut adapter) => adapter.input(value),
            Err(_) => false,
        };
        if handled {
            event.consume();
        }
    }
}

/// 双击复位处理器。
pub(super) fn double_click_handler(
    slot: Rc<RefCell<SplitAdapter>>,
) -> impl FnMut(&mut zenui_view::ClickEvent) {
    move |event: &mut zenui_view::ClickEvent| {
        let handled = match slot.try_borrow_mut() {
            Ok(mut adapter) => adapter.double_click(),
            Err(_) => false,
        };
        if handled {
            event.consume();
        }
    }
}
