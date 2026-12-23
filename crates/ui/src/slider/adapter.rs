//! 组件适配器：把视图输入喂给 `SliderBehavior`，把命令落到元素引用。
//!
//! 适配器是组件层唯一持有行为状态的地方。指针按下/移动、键盘、辅助技术写入
//! 与受控 prop 同步都经同一份状态机；值回调只在行为状态实际改变后触发，
//! 手势结束回调每个指针手势最多一次。受控模式在回调后读取外部权威值，与
//! 行为状态不一致时经 `SetValues` 收敛，因此应用忽略提案时值不会漂移。

use std::cell::RefCell;
use std::rc::Rc;

use zenui_behavior::drag::{
    DragAxis, DragEvent, SliderBehavior, SliderEvent, SliderMode, SliderThumb, SliderValues,
    TrackGeometry, ValueRange,
};
use zenui_behavior::kernel::{
    BehaviorHost, BehaviorKey, ChangeDetails, ChangeReason, ChangeSource, Command, CommitDetails,
    RuntimeClock, resolve_source,
};
use zenui_runtime::{
    BlurEvent, ElementRef, EventSource, FocusEvent, InputEvent, Key, KeyEvent, Memo, MouseButton,
    PointerEvent, PointerEventKind, PointerType, Signal,
};
use zenui_style::Direction;
use zenui_view::{HitLevel, Point};

use super::props::{
    RangeSliderCommitHandler, RangeSliderHandler, SliderCommitHandler, SliderFlag, SliderHandler,
};

/// 值来源：本地 signal 或外部权威读源。
#[derive(Clone)]
pub(super) enum ValueModel {
    /// 组件自己的 signal；行为是唯一写入者。
    Local(Signal<SliderValues>),
    /// 外部 signal 是单值权威。
    SignalSingle(Signal<f64>),
    /// 外部 memo 是单值权威。
    MemoSingle(Memo<f64>),
    /// 外部 signal 是范围端点权威。
    SignalRange(Signal<(f64, f64)>),
    /// 外部 memo 是范围端点权威。
    MemoRange(Memo<(f64, f64)>),
}

impl ValueModel {
    /// 原始值；受控来源在这里注册依赖。
    pub(super) fn raw(&self) -> SliderValues {
        match self {
            Self::Local(signal) => signal.get(),
            Self::SignalSingle(signal) => SliderValues::Single(signal.get()),
            Self::MemoSingle(memo) => SliderValues::Single(memo.get()),
            Self::SignalRange(signal) => {
                let (lower, upper) = signal.get();
                SliderValues::Range { lower, upper }
            }
            Self::MemoRange(memo) => {
                let (lower, upper) = memo.get();
                SliderValues::Range { lower, upper }
            }
        }
    }

    /// 是否有外部权威。
    pub(super) fn is_controlled(&self) -> bool {
        !matches!(self, Self::Local(_))
    }

    /// 按范围量化、夹取并排序后的当前值。
    pub(super) fn normalized(&self, range: ValueRange, mode: SliderMode) -> SliderValues {
        normalize_values(range, mode, self.raw())
    }

    /// 非受控模式下写入本地 signal；受控模式是只读。
    fn publish_local(&self, values: SliderValues) {
        if let Self::Local(signal) = self {
            signal.set(values);
        }
    }
}

/// 行为值与组件显示共用的量化规则；与 `SliderBehavior` 的构造和映射一致。
pub(super) fn normalize_values(
    range: ValueRange,
    mode: SliderMode,
    values: SliderValues,
) -> SliderValues {
    match mode {
        SliderMode::Single => SliderValues::Single(range.snap(values.lower())),
        SliderMode::Range => {
            let lower = range.snap(values.lower());
            let upper = range.snap(values.upper());
            if lower <= upper {
                SliderValues::Range { lower, upper }
            } else {
                SliderValues::Range {
                    lower: upper,
                    upper: lower,
                }
            }
        }
    }
}

/// 值回调的形状。
#[derive(Clone)]
pub(super) enum ChangeCallback {
    /// 单值滑块。
    Single(SliderHandler),
    /// 范围滑块。
    Range(RangeSliderHandler),
}

impl ChangeCallback {
    fn call(&self, values: SliderValues, details: ChangeDetails) {
        match self {
            Self::Single(handler) => handler.call(values.lower(), details),
            Self::Range(handler) => handler.call(values.lower(), values.upper(), details),
        }
    }
}

/// 手势结束回调的形状。
#[derive(Clone)]
pub(super) enum CommitCallback {
    /// 单值滑块。
    Single(SliderCommitHandler),
    /// 范围滑块。
    Range(RangeSliderCommitHandler),
}

impl CommitCallback {
    fn call(&self, values: SliderValues, details: CommitDetails) {
        match self {
            Self::Single(handler) => handler.call(values.lower(), details),
            Self::Range(handler) => handler.call(values.lower(), values.upper(), details),
        }
    }
}

/// 变化与手势结束回调。
#[derive(Clone)]
pub(super) struct Callbacks {
    /// 每次值改变前调用（可取消）。
    pub on_change: ChangeCallback,
    /// 每个手势结束时调用一次（不可取消）。
    pub on_change_end: CommitCallback,
}

/// 键盘与指针事件共同覆盖的焦点目标。
#[derive(Clone, Copy)]
pub(super) enum FocusTarget {
    /// 单值滑块的可聚焦 thumb。
    Single(ElementRef),
    /// 范围滑块的两个可聚焦 thumb。
    Range {
        /// 较低端点。
        lower: ElementRef,
        /// 较高端点。
        upper: ElementRef,
    },
}

/// 事件的手势类别；决定结束回调的时机。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GestureKind {
    PointerDown,
    PointerMove,
    PointerUp,
    PointerCancel,
    Key,
    Input,
    Other,
}

/// 滑块行为宿主与视图事件的适配器。
pub(super) struct SliderAdapter {
    host: BehaviorHost<Command<ElementRef>, RuntimeClock>,
    key: BehaviorKey<SliderBehavior<ElementRef>>,
    mode: SliderMode,
    range: ValueRange,
    axis: DragAxis,
    direction: Direction,
    model: ValueModel,
    callbacks: Callbacks,
    focus: FocusTarget,
    disabled: SliderFlag,
    read_only: SliderFlag,
    /// 进行中的指针会话；门控轨道容器的禁用投影。
    ///
    /// 宿主在按下后会派发 press intent，它只把焦点放在命中节点的最近可聚焦
    /// 祖先上。轨道容器因此是可聚焦代理：它把焦点转给活动 thumb，并在拖拽
    /// 期间保持启用，避免运行时在适配器看到取消事件之前丢弃捕获。
    gesture_active: Signal<bool>,
    gesture_changed: bool,
    gesture_commit: Option<(ChangeReason, ChangeSource)>,
    /// 按下与焦点代理引起的 blur 不是焦点离开滑块。
    ///
    /// 宿主在按下后把焦点放到轨道代理，代理再转给活动 thumb；范围滑块还
    /// 会跨 thumb 移动焦点。这些 blur 都由组件自己的焦点命令产生，不能取消
    /// 刚开始的指针会话。真正的焦点离开发生在后续 turn，标志已被 thumb
    /// 焦点处理器或下一次派发清除。
    suppress_blur: bool,
    /// 当前轨道层级（按下/移动期间保存，供逆变换映射到轨道本地坐标系）。
    track_level: Option<HitLevel>,
}

impl SliderAdapter {
    /// 由已启动的行为宿主构造；`host` 必须已挂到组件 owner 上。
    #[allow(
        clippy::too_many_arguments,
        reason = "the adapter is constructed once at mount; the fields are the complete dependency set"
    )]
    pub(super) fn new(
        host: BehaviorHost<Command<ElementRef>, RuntimeClock>,
        key: BehaviorKey<SliderBehavior<ElementRef>>,
        mode: SliderMode,
        range: ValueRange,
        axis: DragAxis,
        direction: Direction,
        model: ValueModel,
        callbacks: Callbacks,
        focus: FocusTarget,
        disabled: SliderFlag,
        read_only: SliderFlag,
        gesture_active: Signal<bool>,
    ) -> Self {
        Self {
            host,
            key,
            mode,
            range,
            axis,
            direction,
            model,
            callbacks,
            focus,
            disabled,
            read_only,
            gesture_active,
            gesture_changed: false,
            gesture_commit: None,
            suppress_blur: false,
            track_level: None,
        }
    }

    /// 指针输入；位置映射使用宿主送入的已提交轨道矩形。
    pub(super) fn pointer(&mut self, event: &PointerEvent) {
        let pointer_id = event.pointer_id();
        let source = Some(ChangeSource::of_input(
            EventSource::Pointer,
            Some(event.pointer_type()),
        ));
        match event.kind() {
            PointerEventKind::Down => {
                self.track_level = event
                    .hit_path()
                    .level(event.current_target())
                    .copied()
                    .filter(|level| level.inv_world_transform().is_some());
                if let Some(geometry) = self.track_geometry(event) {
                    self.set_track(geometry);
                }
                let position = self.track_position(event);
                self.apply(
                    SliderEvent::Drag(DragEvent::PointerDown {
                        pointer_id,
                        primary: primary_pointer(event),
                        position,
                    }),
                    GestureKind::PointerDown,
                    ChangeReason::TrackPress,
                    source,
                );
            }
            PointerEventKind::Move => {
                if let Some(level) = event
                    .hit_path()
                    .level(event.current_target())
                    .copied()
                    .filter(|level| level.inv_world_transform().is_some())
                {
                    self.track_level = Some(level);
                }
                if let Some(geometry) = self.track_geometry(event) {
                    self.set_track(geometry);
                }
                let position = self.track_position(event);
                self.apply(
                    SliderEvent::Drag(DragEvent::PointerMove {
                        pointer_id,
                        position,
                    }),
                    GestureKind::PointerMove,
                    ChangeReason::Drag,
                    source,
                );
            }
            PointerEventKind::Up => {
                self.apply(
                    SliderEvent::Drag(DragEvent::PointerUp { pointer_id }),
                    GestureKind::PointerUp,
                    ChangeReason::Drag,
                    source,
                );
                self.track_level = None;
            }
            PointerEventKind::Cancel => {
                self.apply(
                    SliderEvent::Drag(DragEvent::PointerCancel { pointer_id }),
                    GestureKind::PointerCancel,
                    ChangeReason::Imperative,
                    source,
                );
                self.track_level = None;
            }
            PointerEventKind::Enter | PointerEventKind::Leave | PointerEventKind::LostCapture => {}
        }
    }

    /// 键盘输入；返回是否应消费该按键。
    ///
    /// 指针手势进行中不接受键盘调整：同一次交互仍然只有一个手势结束回调，
    /// 指针抬起也不会被键盘值覆盖成两段。
    pub(super) fn key(&mut self, key: Key, thumb: Option<SliderThumb>) -> bool {
        if self.pointer_active() || !self.key_is_handled(key) {
            return false;
        }
        if let Some(thumb) = thumb {
            let _ = self
                .host
                .dispatch(&self.key, SliderEvent::SetActiveThumb(thumb));
        }
        self.apply(
            SliderEvent::Key(key),
            GestureKind::Key,
            ChangeReason::StepKey,
            Some(ChangeSource::Keyboard),
        );
        true
    }

    /// 焦点落到 thumb；范围滑块据此切换键盘作用端点。
    pub(super) fn focus(&mut self, thumb: Option<SliderThumb>) {
        self.suppress_blur = false;
        if let Some(thumb) = thumb {
            let _ = self
                .host
                .dispatch(&self.key, SliderEvent::SetActiveThumb(thumb));
        }
    }

    /// 轨道代理获得焦点：转给当前活动 thumb。
    ///
    /// 宿主 press intent 只聚焦命中节点的最近可聚焦祖先，轨道因此作为代理
    /// 进入焦点顺序之外的可聚焦节点；焦点在同一个 turn 的结算里转给 thumb。
    pub(super) fn focus_proxy(&mut self) {
        self.suppress_blur = true;
        let Some(state) = self.host.state(&self.key).copied() else {
            return;
        };
        let target = match self.focus {
            FocusTarget::Single(thumb) => thumb,
            FocusTarget::Range { lower, upper } => match state.active_thumb() {
                SliderThumb::Lower => lower,
                SliderThumb::Upper => upper,
            },
        };
        let _ = target.focus();
    }

    /// 失焦取消进行中的指针会话；值不回滚。
    pub(super) fn blur(&mut self) {
        if self.suppress_blur {
            // 这次 blur 是按下时组件把焦点从另一个 thumb 移走引起的。
            self.suppress_blur = false;
            return;
        }
        self.apply(
            SliderEvent::Drag(DragEvent::Blur),
            GestureKind::Other,
            ChangeReason::Imperative,
            None,
        );
        self.track_level = None;
    }

    /// 辅助技术的范围写入；只读或不可解析的输入被忽略。
    ///
    /// 范围端点先夹到另一个端点，因此写入不会交换 thumb；量化与夹取仍由
    /// 行为完成。
    pub(super) fn input(
        &mut self,
        value: f64,
        thumb: Option<SliderThumb>,
        source: Option<ChangeSource>,
    ) -> bool {
        if self.read_only.value_or(true) || !value.is_finite() {
            return false;
        }
        let values = match (self.mode, self.state_values()) {
            (SliderMode::Single, _) => SliderValues::Single(value),
            (SliderMode::Range, Some(SliderValues::Range { lower, upper })) => {
                match thumb.unwrap_or(SliderThumb::Lower) {
                    SliderThumb::Lower => SliderValues::Range {
                        lower: value.min(upper),
                        upper,
                    },
                    SliderThumb::Upper => SliderValues::Range {
                        lower,
                        upper: value.max(lower),
                    },
                }
            }
            (SliderMode::Range, _) => SliderValues::Range {
                lower: value,
                upper: value,
            },
        };
        self.apply(
            SliderEvent::SetValues(values),
            GestureKind::Input,
            ChangeReason::AccessibilityAdjust,
            source,
        );
        true
    }

    fn state_values(&self) -> Option<SliderValues> {
        self.host.state(&self.key).map(|state| state.values())
    }

    fn pointer_active(&self) -> bool {
        self.host
            .state(&self.key)
            .is_some_and(|state| state.drag().is_active())
    }

    fn key_is_handled(&self, key: Key) -> bool {
        if self.disabled.value_or(true) || self.read_only.value_or(true) {
            return false;
        }
        match self.axis {
            DragAxis::Horizontal => matches!(
                key,
                Key::ArrowLeft
                    | Key::ArrowRight
                    | Key::ArrowUp
                    | Key::ArrowDown
                    | Key::PageUp
                    | Key::PageDown
                    | Key::Home
                    | Key::End
            ),
            DragAxis::Vertical => matches!(
                key,
                Key::ArrowUp | Key::ArrowDown | Key::PageUp | Key::PageDown | Key::Home | Key::End
            ),
        }
    }

    /// 轨道坐标下的指针位置：有逆变换时映回轨道本地坐标，缺省回落到场景坐标。
    fn track_position(&self, event: &PointerEvent) -> Point {
        self.track_level
            .and_then(|level| level.scene_to_local(event.position()))
            .unwrap_or_else(|| event.position())
    }

    /// 轨道几何：优先使用轨道本地尺寸（配合 [`Self::track_position`] 实现任意 2D 变换不变），
    /// 缺省回落到场景目标矩形。
    fn track_geometry(&self, event: &PointerEvent) -> Option<TrackGeometry> {
        if let Some(level) = self.track_level {
            let (width, height) = level.local_size();
            return Some(match self.axis {
                DragAxis::Horizontal => {
                    let (start, end) = if self.direction.is_rtl() {
                        (width, 0.0)
                    } else {
                        (0.0, width)
                    };
                    TrackGeometry::new(DragAxis::Horizontal, start, end)
                }
                // 垂直轨道的值从底部向上增长，与 ArrowUp 递增一致。
                DragAxis::Vertical => TrackGeometry::new(DragAxis::Vertical, height, 0.0),
            });
        }
        let rect = event
            .hit_path()
            .level(event.current_target())
            .map(|level| level.rect())
            .unwrap_or_else(|| event.target_rect());
        Some(match self.axis {
            DragAxis::Horizontal => {
                let (start, end) = if self.direction.is_rtl() {
                    (rect.right(), rect.x())
                } else {
                    (rect.x(), rect.right())
                };
                TrackGeometry::new(DragAxis::Horizontal, start, end)
            }
            // 垂直轨道的值从底部向上增长，与 ArrowUp 递增一致。
            DragAxis::Vertical => TrackGeometry::new(DragAxis::Vertical, rect.bottom(), rect.y()),
        })
    }

    fn set_track(&mut self, track: TrackGeometry) {
        let report = self.host.dispatch(&self.key, SliderEvent::SetTrack(track));
        for command in report.into_commands() {
            let _ = command.apply();
        }
    }

    /// 一次完整派发：门控同步、外部值同步、状态过渡、回调（可取消）与手势收尾。
    fn apply(
        &mut self,
        event: SliderEvent,
        kind: GestureKind,
        reason: ChangeReason,
        source: Option<ChangeSource>,
    ) {
        // 一次按下会启动指针会话，宿主随后派发 press intent；这次按下引起的
        // 焦点转移不是“焦点离开滑块”，在 thumb 收到焦点或下一次输入前忽略
        // 失焦。真实的焦点离开发生在后续 turn。
        self.suppress_blur = kind == GestureKind::PointerDown;
        self.sync_gates();
        self.sync_external();
        let before = self.host.state(&self.key).copied();
        let report = self.host.dispatch(&self.key, event);
        for command in report.into_commands() {
            let _ = command.apply();
        }
        let (Some(before), Some(mut after)) = (before, self.host.state(&self.key).copied()) else {
            return;
        };
        let raw_changed = after.values() != before.values();
        let resolved_source = resolve_source(reason, source, None);
        let mut committed = false;
        if raw_changed {
            let details = ChangeDetails::new(reason, resolved_source);
            self.callbacks
                .on_change
                .call(after.values(), details.clone());
            if details.is_canceled() {
                let target = if self.model.is_controlled() {
                    self.model.normalized(self.range, self.mode)
                } else {
                    before.values()
                };
                if after.values() != target {
                    let report = self
                        .host
                        .dispatch(&self.key, SliderEvent::SetValues(target));
                    for command in report.into_commands() {
                        let _ = command.apply();
                    }
                    if let Some(restored) = self.host.state(&self.key).copied() {
                        after = restored;
                    }
                }
            } else {
                committed = true;
                self.model.publish_local(after.values());
                if self.model.is_controlled() {
                    // 外部权威可能已在回调里同步写入；其余情况收敛回外部值，
                    // 避免应用忽略提案时本地状态漂移。
                    let external = self.model.normalized(self.range, self.mode);
                    if after.values() != external {
                        let report = self
                            .host
                            .dispatch(&self.key, SliderEvent::SetValues(external));
                        for command in report.into_commands() {
                            let _ = command.apply();
                        }
                        if let Some(converged) = self.host.state(&self.key).copied() {
                            after = converged;
                        }
                    }
                }
            }
        }
        match kind {
            GestureKind::PointerDown | GestureKind::PointerMove => {
                if committed {
                    self.gesture_changed = true;
                    self.gesture_commit = Some((reason, resolved_source));
                }
            }
            GestureKind::PointerUp => {
                if before.drag().is_active() && self.gesture_changed {
                    let (commit_reason, commit_source) =
                        self.gesture_commit.unwrap_or((reason, resolved_source));
                    self.callbacks.on_change_end.call(
                        after.values(),
                        CommitDetails::new(commit_reason, commit_source),
                    );
                }
                self.gesture_changed = false;
                self.gesture_commit = None;
            }
            GestureKind::Key | GestureKind::Input => {
                if committed {
                    self.callbacks
                        .on_change_end
                        .call(after.values(), CommitDetails::new(reason, resolved_source));
                }
            }
            GestureKind::PointerCancel | GestureKind::Other => {}
        }
        if after.drag().is_cancelled() {
            self.gesture_changed = false;
            self.gesture_commit = None;
        }
        // 拖拽期间轨道保持启用，运行时不会在适配器看到取消事件之前丢弃
        // 指针捕获；会话结束后禁用投影才落到轨道上。
        let active = after.drag().is_active();
        if self.gesture_active.get() != active {
            self.gesture_active.set(active);
        }
    }

    /// 禁用/只读门每次派发前同步；行为只在状态改变时替换。
    fn sync_gates(&mut self) {
        let enabled = !self.disabled.value_or(true);
        let read_only = self.read_only.value_or(true);
        for event in [
            SliderEvent::Drag(DragEvent::SetEnabled(enabled)),
            SliderEvent::SetReadOnly(read_only),
        ] {
            let report = self.host.dispatch(&self.key, event);
            for command in report.into_commands() {
                let _ = command.apply();
            }
        }
        if self
            .host
            .state(&self.key)
            .is_some_and(|state| state.drag().is_cancelled())
        {
            self.gesture_changed = false;
        }
    }

    /// 受控模式在每次输入前对齐外部权威值；受控值变化不需要回调。
    fn sync_external(&mut self) {
        if !self.model.is_controlled() {
            return;
        }
        let external = self.model.normalized(self.range, self.mode);
        if self.state_values() == Some(external) {
            return;
        }
        let report = self
            .host
            .dispatch(&self.key, SliderEvent::SetValues(external));
        for command in report.into_commands() {
            let _ = command.apply();
        }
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

/// 指针事件处理器；滑块消费整段指针序列，阻止同一次交互再合成 click。
pub(super) fn pointer_handler(
    slot: Rc<RefCell<SliderAdapter>>,
) -> impl FnMut(&mut PointerEvent) + 'static {
    move |event: &mut PointerEvent| {
        let kind = event.kind();
        if matches!(kind, PointerEventKind::Enter | PointerEventKind::Leave) {
            return;
        }
        if let Ok(mut adapter) = slot.try_borrow_mut() {
            adapter.pointer(event);
        }
        event.consume();
    }
}

/// 焦点处理器；范围滑块切换活动 thumb。
pub(super) fn focus_handler(
    slot: Rc<RefCell<SliderAdapter>>,
    thumb: Option<SliderThumb>,
) -> impl FnMut(&mut FocusEvent) + 'static {
    move |_event: &mut FocusEvent| {
        if let Ok(mut adapter) = slot.try_borrow_mut() {
            adapter.focus(thumb);
        }
    }
}

/// 轨道代理的焦点处理器；把焦点转给活动 thumb。
pub(super) fn focus_proxy_handler(
    slot: Rc<RefCell<SliderAdapter>>,
) -> impl FnMut(&mut FocusEvent) + 'static {
    move |_event: &mut FocusEvent| {
        if let Ok(mut adapter) = slot.try_borrow_mut() {
            adapter.focus_proxy();
        }
    }
}

/// 失焦处理器；取消进行中的指针会话。
pub(super) fn blur_handler(
    slot: Rc<RefCell<SliderAdapter>>,
) -> impl FnMut(&mut BlurEvent) + 'static {
    move |_event: &mut BlurEvent| {
        if let Ok(mut adapter) = slot.try_borrow_mut() {
            adapter.blur();
        }
    }
}

/// 键盘处理器；只消费滑块实际处理的键。
pub(super) fn key_handler(
    slot: Rc<RefCell<SliderAdapter>>,
    thumb: Option<SliderThumb>,
) -> impl FnMut(&mut KeyEvent) + 'static {
    move |event: &mut KeyEvent| {
        let key = event.key();
        let handled = match slot.try_borrow_mut() {
            Ok(mut adapter) => adapter.key(key, thumb),
            Err(_) => false,
        };
        if handled {
            event.consume();
        }
    }
}

/// 辅助技术 `input` 处理器；值文本由 provider 量化并格式化。
pub(super) fn input_handler(
    slot: Rc<RefCell<SliderAdapter>>,
    thumb: Option<SliderThumb>,
) -> impl FnMut(&mut InputEvent) + 'static {
    move |event: &mut InputEvent| {
        let Ok(value) = event.value().trim().parse::<f64>() else {
            return;
        };
        let source = Some(ChangeSource::of_input(event.source(), None));
        let handled = match slot.try_borrow_mut() {
            Ok(mut adapter) => adapter.input(value, thumb, source),
            Err(_) => false,
        };
        if handled {
            event.consume();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_values_matches_the_behavior_contract() {
        let range = ValueRange::new(0.0, 10.0, 3.0).expect("range");
        assert_eq!(
            normalize_values(range, SliderMode::Single, SliderValues::Single(4.4)),
            SliderValues::Single(3.0)
        );
        assert_eq!(
            normalize_values(
                range,
                SliderMode::Range,
                SliderValues::Range {
                    lower: 9.0,
                    upper: 2.0
                }
            ),
            SliderValues::Range {
                lower: 3.0,
                upper: 9.0
            }
        );
    }
}
