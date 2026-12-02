//! 手势识别结果的 typed 载荷。
//!
//! runtime 在统一指针输入之上识别 tap、long-press、pan 与双指 pinch/rotate，
//! 并以本模块的事件槽交给处理器的最近声明。手势目标在按下时确定；后续
//! move/up/cancel 即使离开原元素也归这次交互，几何来自按下时的命中路径，
//! 不形成第二棵保留树。
//!
//! 一次交互最多产生一类手势：pan、pinch 或 long-press 开始后，同一次按下
//! 不再产生 tap，也不再合成 click；tap 只有在没有更近的手势语义时由 runtime
//! 与 click 二选一。阈值、时间与取消规则由 runtime 的手势设置和指针路由
//! 定义，载荷只携带已经识别的事实。

use std::time::Duration;

use zenui_presentation::NodeId;

use crate::pointer::HitPath;
use crate::{Attr, Event, EventFlow, IntoHandlerOutcome, Modifiers, Point, PointerType, Rect};

/// 一次手势事件的类别。
///
/// tap 与 long-press 只有单个事件；pan 与 pinch 以 Start/Move/End 描述过程，
/// Cancel 表示过程被取消（指针取消、捕获丢失或窗口生命周期结束）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GestureEventKind {
    /// 短按后松开；只在笔/触控与没有其它手势竞争的交互上识别。
    Tap,
    /// 按下超过长按时间且移动未超过 slop；可触发默认上下文菜单。
    LongPress,
    /// 平移开始；移动第一次达到 pan 阈值。
    PanStart,
    /// 平移过程中的一次移动。
    PanMove,
    /// 平移正常结束；指针抬起。
    PanEnd,
    /// 平移被取消；不产生 click。
    PanCancel,
    /// 双指缩放/旋转开始；两指距离变化第一次达到 pinch 阈值。
    PinchStart,
    /// 双指缩放/旋转过程中的一次更新。
    PinchMove,
    /// 双指缩放/旋转正常结束；其中一根手指抬起。
    PinchEnd,
    /// 双指缩放/旋转被取消。
    PinchCancel,
}

/// tap、long-press、pan 与 pinch/rotate 的 typed 载荷。
///
/// `target` 是按下时命中的元素，`current_target` 是正在运行处理器的元素
/// （手势按 closest-wins 只运行最近的声明）。`position` 是窗口逻辑坐标；
/// `local_position` 与 `target_rect` 相对按下时的目标元素。`hit_path` 是
/// 按下时的瞬时命中路径；手势期间不重新命中，也不保留任何几何。
///
/// `translation` 是平移的累计位移：pan 从按下点起算，pinch 从两指质心的
/// 起始点起算。`delta` 是相对上一次同类事件的增量。`scale` 与 `rotation`
/// 是相对 pinch 起始距离与角度的累计比例和弧度；tap、long-press 与 pan 的
/// `scale` 恒为 `1.0`，`rotation` 恒为 `0.0`。`elapsed` 从按下时刻起算。
#[derive(Debug)]
pub struct GestureEvent {
    kind: GestureEventKind,
    target: NodeId,
    current_target: NodeId,
    position: Point,
    local_position: Point,
    target_rect: Rect,
    hit_path: HitPath,
    pointer_id: u32,
    pointer_type: PointerType,
    primary: bool,
    translation: Point,
    delta: Point,
    scale: f32,
    rotation: f32,
    elapsed: Duration,
    modifiers: Modifiers,
    flow: EventFlow,
}

impl GestureEvent {
    #[doc(hidden)]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        kind: GestureEventKind,
        target: NodeId,
        position: Point,
        local_position: Point,
        target_rect: Rect,
        hit_path: HitPath,
        pointer_id: u32,
        pointer_type: PointerType,
        primary: bool,
        translation: Point,
        delta: Point,
        scale: f32,
        rotation: f32,
        elapsed: Duration,
        modifiers: Modifiers,
    ) -> Self {
        Self {
            kind,
            target,
            current_target: target,
            position,
            local_position,
            target_rect,
            hit_path,
            pointer_id,
            pointer_type,
            primary,
            translation,
            delta,
            scale,
            rotation,
            elapsed,
            modifiers,
            flow: EventFlow::NONE,
        }
    }

    /// 本次手势事件的类别。
    pub const fn kind(&self) -> GestureEventKind {
        self.kind
    }

    /// 按下时命中的元素；捕获/目标处理器不应把它当作自身。
    pub const fn target(&self) -> NodeId {
        self.target
    }

    /// 正在运行处理器的元素；手势按 closest-wins 只在该元素上运行一次。
    pub const fn current_target(&self) -> NodeId {
        self.current_target
    }

    /// 手势当前的窗口逻辑坐标。
    pub const fn position(&self) -> Point {
        self.position
    }

    /// 手势位置相对按下时目标元素的局部坐标。
    pub const fn local_position(&self) -> Point {
        self.local_position
    }

    /// 按下时目标元素的已提交矩形。
    pub const fn target_rect(&self) -> Rect {
        self.target_rect
    }

    /// 按下时的瞬时命中路径。
    pub const fn hit_path(&self) -> &HitPath {
        &self.hit_path
    }

    /// 参与本次手势的主指针身份。
    pub const fn pointer_id(&self) -> u32 {
        self.pointer_id
    }

    /// 参与本次手势的主指针类型。
    pub const fn pointer_type(&self) -> PointerType {
        self.pointer_type
    }

    /// 主指针是否被宿主标记为主指针。
    pub const fn is_primary(&self) -> bool {
        self.primary
    }

    /// 累计位移：pan 从按下点起算，pinch 从起始质心起算。
    pub const fn translation(&self) -> Point {
        self.translation
    }

    /// 相对上一次同类手势事件的位移增量。
    pub const fn delta(&self) -> Point {
        self.delta
    }

    /// 相对 pinch 起始距离的累计缩放比例；其它手势恒为 `1.0`。
    pub const fn scale(&self) -> f32 {
        self.scale
    }

    /// 相对 pinch 起始角度的累计旋转，单位弧度；其它手势恒为 `0.0`。
    pub const fn rotation(&self) -> f32 {
        self.rotation
    }

    /// 从按下到本次事件的时间。
    pub const fn elapsed(&self) -> Duration {
        self.elapsed
    }

    /// 事件发生时的修饰键快照。
    pub const fn modifiers(&self) -> Modifiers {
        self.modifiers
    }

    /// 停止后续默认动作；手势没有祖先传播阶段。
    pub fn consume(&mut self) {
        self.flow.consume();
    }

    /// 只跳过默认动作（long-press 的上下文菜单），处理器继续正常返回。
    pub fn prevent_default(&mut self) {
        self.flow.prevent_default();
    }

    /// 是否已消费。
    pub const fn is_consumed(&self) -> bool {
        self.flow.is_consumed()
    }

    /// 是否跳过默认动作。
    pub const fn prevents_default(&self) -> bool {
        self.flow.prevents_default()
    }

    #[doc(hidden)]
    pub fn set_current_target(&mut self, node: NodeId) {
        self.current_target = node;
    }
}

fn gesture_attr(event: Event) -> Attr {
    Attr::Event(event)
}

/// 注册元素最近继承的 tap 处理器。
///
/// tap 只在笔/触控上识别；处理器运行后同一次交互不再合成 click。
pub fn on_tap<R>(mut handler: impl FnMut(&mut GestureEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    gesture_attr(Event::GestureTap(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册元素最近继承的 long-press 处理器。
///
/// 处理器未消费且未跳过默认时，runtime 记录一次上下文菜单请求；宿主在
/// turn 之后按请求位置打开菜单。
pub fn on_long_press<R>(mut handler: impl FnMut(&mut GestureEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    gesture_attr(Event::GestureLongPress(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册元素最近继承的 pan 开始处理器。
pub fn on_pan_start<R>(mut handler: impl FnMut(&mut GestureEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    gesture_attr(Event::GesturePanStart(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册元素最近继承的 pan 移动处理器。
pub fn on_pan_move<R>(mut handler: impl FnMut(&mut GestureEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    gesture_attr(Event::GesturePanMove(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册元素最近继承的 pan 结束处理器。
pub fn on_pan_end<R>(mut handler: impl FnMut(&mut GestureEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    gesture_attr(Event::GesturePanEnd(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册元素最近继承的 pan 取消处理器。
pub fn on_pan_cancel<R>(mut handler: impl FnMut(&mut GestureEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    gesture_attr(Event::GesturePanCancel(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册元素最近继承的 pinch/rotate 开始处理器。
pub fn on_pinch_start<R>(mut handler: impl FnMut(&mut GestureEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    gesture_attr(Event::GesturePinchStart(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册元素最近继承的 pinch/rotate 更新处理器。
pub fn on_pinch_move<R>(mut handler: impl FnMut(&mut GestureEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    gesture_attr(Event::GesturePinchMove(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册元素最近继承的 pinch/rotate 结束处理器。
pub fn on_pinch_end<R>(mut handler: impl FnMut(&mut GestureEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    gesture_attr(Event::GesturePinchEnd(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}

/// 注册元素最近继承的 pinch/rotate 取消处理器。
pub fn on_pinch_cancel<R>(mut handler: impl FnMut(&mut GestureEvent) -> R + 'static) -> Attr
where
    R: IntoHandlerOutcome,
{
    gesture_attr(Event::GesturePinchCancel(Box::new(move |event| {
        handler(event).into_handler_outcome()
    })))
}
