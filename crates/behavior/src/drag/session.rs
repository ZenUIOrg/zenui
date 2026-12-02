//! 指针拖拽会话：阈值、捕获、预览与取消。

use zenui_view::Point;

use crate::kernel::{Behavior, Command, Transition};

use super::auto_scroll::{AutoScroll, ScrollViewport, resolve};
use super::event::{DragCancelReason, DragEvent};

/// 拖拽配置。
///
/// `threshold` 是进入 [`DragPhase::Dragging`] 前允许的最大位移（逻辑像素），
/// 默认 4；`edge_zone` 与 `max_scroll_step` 只在适配器提供
/// [`ScrollViewport`] 时生效，默认关闭 auto-scroll。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DragSettings {
    threshold: f32,
    edge_zone: f32,
    max_scroll_step: f32,
}

impl DragSettings {
    /// 以移动阈值构造；auto-scroll 关闭。
    pub const fn new(threshold: f32) -> Self {
        Self {
            threshold,
            edge_zone: 0.0,
            max_scroll_step: 0.0,
        }
    }

    /// 设置移动阈值。
    #[must_use]
    pub const fn with_threshold(mut self, threshold: f32) -> Self {
        self.threshold = threshold;
        self
    }

    /// 开启 auto-scroll：`edge_zone` 是视口两侧的触发带，`max_scroll_step`
    /// 是单次建议增量的上限。
    #[must_use]
    pub const fn with_auto_scroll(mut self, edge_zone: f32, max_scroll_step: f32) -> Self {
        self.edge_zone = edge_zone;
        self.max_scroll_step = max_scroll_step;
        self
    }

    /// 移动阈值。
    pub const fn threshold(self) -> f32 {
        self.threshold
    }

    /// auto-scroll 触发带宽度。
    pub const fn edge_zone(self) -> f32 {
        self.edge_zone
    }

    /// auto-scroll 单次增量的上限。
    pub const fn max_scroll_step(self) -> f32 {
        self.max_scroll_step
    }
}

impl Default for DragSettings {
    fn default() -> Self {
        Self::new(4.0)
    }
}

/// 拖拽会话的相位。
///
/// `Committed` 与 `Cancelled` 是上一次手势的终态：它们保留到下一次按下，
/// 让适配器在抬起后仍能区分“拖拽已提交”“被取消”与“只是点击候选”。
/// 终态不持有指针，也不产生捕获。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DragPhase {
    /// 没有正在进行的会话。
    Idle,
    /// 指针已按下，位移尚未达到阈值。
    Pending,
    /// 位移达到阈值，拖拽正在进行。
    Dragging,
    /// 会话被取消；指针已释放。
    Cancelled,
    /// 会话在抬起时提交；指针已释放。
    Committed,
}

/// 拖拽预览：按下原点与最近一次指针位置。
///
/// 只在 [`DragPhase::Dragging`] 时存在。适配器用
/// [`translation`](Self::translation) 平移 ghost，或用
/// [`position`](Self::position) 把 ghost 放到指针处；行为不保存元素矩形，
/// 也不复制列表布局。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DragPreview {
    origin: Point,
    position: Point,
}

impl DragPreview {
    /// 按下位置（窗口逻辑坐标）。
    pub const fn origin(self) -> Point {
        self.origin
    }

    /// 最近一次指针位置（窗口逻辑坐标）。
    pub const fn position(self) -> Point {
        self.position
    }

    /// 相对按下位置的位移。
    pub fn translation(self) -> Point {
        Point::new(
            self.position.x() - self.origin.x(),
            self.position.y() - self.origin.y(),
        )
    }
}

/// 拖拽会话的公开状态。
///
/// 状态按实例保存在 [`BehaviorHost`](crate::kernel::BehaviorHost) 中，随挂载
/// owner 释放；行为之间不共享可变引用。位置与几何都是窗口逻辑坐标，状态
/// 不持有元素引用或 runtime 句柄。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DragState {
    phase: DragPhase,
    pointer: Option<u32>,
    origin: Point,
    position: Point,
    enabled: bool,
    viewport: Option<ScrollViewport>,
    cancel_reason: Option<DragCancelReason>,
    settings: DragSettings,
}

impl DragState {
    /// 当前相位。
    pub const fn phase(self) -> DragPhase {
        self.phase
    }

    /// 活动指针身份；没有会话时为 `None`。
    pub const fn pointer_id(self) -> Option<u32> {
        self.pointer
    }

    /// 是否处于待定或拖拽相位。
    pub const fn is_active(self) -> bool {
        matches!(self.phase, DragPhase::Pending | DragPhase::Dragging)
    }

    /// 是否已按下但未达到阈值。
    pub const fn is_pending(self) -> bool {
        matches!(self.phase, DragPhase::Pending)
    }

    /// 是否正在拖拽。
    pub const fn is_dragging(self) -> bool {
        matches!(self.phase, DragPhase::Dragging)
    }

    /// 上一次会话是否已提交。
    pub const fn is_committed(self) -> bool {
        matches!(self.phase, DragPhase::Committed)
    }

    /// 上一次会话是否被取消。
    pub const fn is_cancelled(self) -> bool {
        matches!(self.phase, DragPhase::Cancelled)
    }

    /// 是否接受新的指针按下。
    pub const fn is_enabled(self) -> bool {
        self.enabled
    }

    /// 按下位置；没有按下过时为原点。
    pub const fn origin(self) -> Point {
        self.origin
    }

    /// 最近一次指针位置；没有按下过时为原点。
    pub const fn position(self) -> Point {
        self.position
    }

    /// 最近一次指针位置相对按下位置的位移。
    pub fn translation(self) -> Point {
        Point::new(
            self.position.x() - self.origin.x(),
            self.position.y() - self.origin.y(),
        )
    }

    /// 正在进行的拖拽预览；待定、终态与空闲时为空。
    pub const fn preview(self) -> Option<DragPreview> {
        if matches!(self.phase, DragPhase::Dragging) {
            Some(DragPreview {
                origin: self.origin,
                position: self.position,
            })
        } else {
            None
        }
    }

    /// 上一次取消的原因；未被取消或尚未取消时为 `None`。
    pub const fn cancel_reason(self) -> Option<DragCancelReason> {
        self.cancel_reason
    }

    /// 最近一次设置的滚动几何。
    pub const fn viewport(self) -> Option<ScrollViewport> {
        self.viewport
    }

    /// 生效的拖拽配置。
    pub const fn settings(self) -> DragSettings {
        self.settings
    }

    /// 当前指针位置下的 auto-scroll 建议。
    ///
    /// 只在拖拽相位、存在滚动几何且指针进入边带时返回；增量已夹到剩余
    /// 可滚动范围。行为不在此处应用滚动。
    pub fn auto_scroll(self) -> Option<AutoScroll> {
        if !matches!(self.phase, DragPhase::Dragging) {
            return None;
        }
        let viewport = self.viewport?;
        resolve(
            viewport,
            self.position,
            self.settings.edge_zone,
            self.settings.max_scroll_step,
        )
    }

    /// 适配器是否应消费这次指针交互、抑制 click 激活。
    ///
    /// 拖拽、已提交与被取消的会话都为真；待定会话是合法的点击候选，抬起
    /// 未达阈值时仍允许 click。
    pub const fn suppresses_click(self) -> bool {
        matches!(
            self.phase,
            DragPhase::Dragging | DragPhase::Committed | DragPhase::Cancelled
        )
    }
}

/// 共享指针拖拽行为。
///
/// 一个实例服务滑块、分栏与拖拽重排：按下即捕获指针并进入待定；位移达到
/// 阈值后进入拖拽；抬起提交，`pointercancel`、捕获丢失、失焦、隐藏、关闭、
/// 禁用或显式取消都收束到取消。捕获与释放是行为生成的
/// [`Command`] 意图，由组件适配器落到元素引用。
///
/// `T` 是命令目标；生产代码通常是 [`ElementRef`](zenui_runtime::ElementRef)，
/// 测试可用可比较的标签。
#[derive(Clone, Debug)]
pub struct DragBehavior<T> {
    target: T,
    settings: DragSettings,
    enabled: bool,
}

impl<T> DragBehavior<T> {
    /// 以默认配置构造：4 逻辑像素阈值、启用、auto-scroll 关闭。
    pub fn new(target: T) -> Self {
        Self {
            target,
            settings: DragSettings::default(),
            enabled: true,
        }
    }

    /// 设置拖拽配置。
    #[must_use]
    pub fn with_settings(mut self, settings: DragSettings) -> Self {
        self.settings = settings;
        self
    }

    /// 设置移动阈值。
    #[must_use]
    pub fn threshold(mut self, threshold: f32) -> Self {
        self.settings = self.settings.with_threshold(threshold);
        self
    }

    /// 开启 auto-scroll。
    #[must_use]
    pub fn auto_scroll(mut self, edge_zone: f32, max_scroll_step: f32) -> Self {
        self.settings = self.settings.with_auto_scroll(edge_zone, max_scroll_step);
        self
    }

    /// 初始可交互性；禁用状态也可在运行中用
    /// [`DragEvent::SetEnabled`] 改变。
    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// 命令目标。
    pub const fn target(&self) -> &T {
        &self.target
    }

    /// 拖拽配置。
    pub const fn settings(&self) -> DragSettings {
        self.settings
    }

    /// 初始是否启用。
    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }
}

impl<T: Clone + 'static> Behavior for DragBehavior<T> {
    type State = DragState;
    type Event = DragEvent;
    type Command = Command<T>;

    fn initial(&self) -> Self::State {
        DragState {
            phase: DragPhase::Idle,
            pointer: None,
            origin: Point::new(0.0, 0.0),
            position: Point::new(0.0, 0.0),
            enabled: self.enabled,
            viewport: None,
            cancel_reason: None,
            settings: self.settings,
        }
    }

    fn transition(
        &self,
        state: &Self::State,
        event: Self::Event,
    ) -> Transition<Self::State, Self::Command, Self::Event> {
        let state = *state;
        match event {
            DragEvent::PointerDown {
                pointer_id,
                primary,
                position,
            } => {
                if !state.enabled
                    || !primary
                    || state.pointer.is_some()
                    || !position.x().is_finite()
                    || !position.y().is_finite()
                {
                    return Transition::stay();
                }
                Transition::to(DragState {
                    phase: DragPhase::Pending,
                    pointer: Some(pointer_id),
                    origin: position,
                    position,
                    cancel_reason: None,
                    ..state
                })
                .with_command(Command::CapturePointer(self.target.clone()))
            }
            DragEvent::PointerMove {
                pointer_id,
                position,
            } => {
                if state.pointer != Some(pointer_id)
                    || !state.is_active()
                    || !position.x().is_finite()
                    || !position.y().is_finite()
                {
                    return Transition::stay();
                }
                let started = state.phase == DragPhase::Pending
                    && reached_threshold(state.origin, position, state.settings.threshold());
                if position == state.position && !started {
                    return Transition::stay();
                }
                Transition::to(DragState {
                    phase: if started {
                        DragPhase::Dragging
                    } else {
                        state.phase
                    },
                    position,
                    ..state
                })
            }
            DragEvent::PointerUp { pointer_id } => {
                if state.pointer != Some(pointer_id) || !state.is_active() {
                    return Transition::stay();
                }
                // 未达到阈值的抬起是点击候选：不提交拖拽，也不抑制 click。
                let phase = if state.phase == DragPhase::Dragging {
                    DragPhase::Committed
                } else {
                    DragPhase::Idle
                };
                Transition::to(DragState {
                    phase,
                    pointer: None,
                    ..state
                })
                .with_command(Command::ReleasePointer(self.target.clone()))
            }
            DragEvent::PointerCancel { pointer_id } | DragEvent::CaptureLost { pointer_id } => {
                if state.pointer != Some(pointer_id) {
                    return Transition::stay();
                }
                let reason = if matches!(event, DragEvent::PointerCancel { .. }) {
                    DragCancelReason::PointerCancel
                } else {
                    DragCancelReason::CaptureLost
                };
                cancel(&self.target, state, reason)
            }
            DragEvent::Blur => cancel(&self.target, state, DragCancelReason::Blur),
            DragEvent::Hidden => cancel(&self.target, state, DragCancelReason::Hidden),
            DragEvent::Closed => cancel(&self.target, state, DragCancelReason::Closed),
            DragEvent::Cancel(reason) => cancel(&self.target, state, reason),
            DragEvent::SetEnabled(enabled) => {
                if enabled == state.enabled {
                    return Transition::stay();
                }
                let active = state.is_active();
                let mut next = DragState { enabled, ..state };
                if active {
                    next.phase = DragPhase::Cancelled;
                    next.pointer = None;
                    next.cancel_reason = Some(DragCancelReason::Disabled);
                    Transition::to(next).with_command(Command::ReleasePointer(self.target.clone()))
                } else {
                    // 终态保留上一次会话的结果；只改变可交互性。
                    Transition::to(next)
                }
            }
            DragEvent::SetScrollViewport(viewport) => {
                if state.viewport == viewport {
                    return Transition::stay();
                }
                Transition::to(DragState { viewport, ..state })
            }
        }
    }
}

/// 取消活动会话；空闲或终态不产生变化。
fn cancel<T: Clone>(
    target: &T,
    state: DragState,
    reason: DragCancelReason,
) -> Transition<DragState, Command<T>, DragEvent> {
    if !state.is_active() {
        return Transition::stay();
    }
    Transition::to(DragState {
        phase: DragPhase::Cancelled,
        pointer: None,
        cancel_reason: Some(reason),
        ..state
    })
    .with_command(Command::ReleasePointer(target.clone()))
}

fn reached_threshold(origin: Point, position: Point, threshold: f32) -> bool {
    let threshold = if threshold.is_finite() {
        threshold.max(0.0)
    } else {
        0.0
    };
    let dx = position.x() - origin.x();
    let dy = position.y() - origin.y();
    dx * dx + dy * dy >= threshold * threshold
}
