//! 手势识别：tap、long-press、pan 与双指 pinch/rotate。
//!
//! 识别器只消费已提交指针输入（down/move/up/cancel）与宿主注入的采样时刻，
//! 不读取平台消息。每次按下一棵树至多一个手势会话：第一根手指/鼠标拥有
//! tap、long-press 与 pan；第二根手指加入后独占 pinch/rotate。手势按
//! closest-wins 只运行最近的声明，不冒泡。
//!
//! 不变量：
//!
//! - 一次交互最多产生一类手势；pan、pinch 或 long-press 开始后不再产生 tap。
//! - 手势拥有交互时 runtime 抑制同一次按下的 click 合成；tap 只有处理器
//!   真正运行时才抑制 click，没有 tap 声明时 click 仍是笔/触控的激活事件。
//! - 指针采样使用 turn 的固定时钟读数；long-press 截止由
//!   [`Runtime::dispatch_tick`] 冻结并结算。输入采样也检查截止时间，缺少
//!   timer 也能在抬起时补发。
//! - 捕获丢失、窗口失焦/隐藏/关闭与显式释放在 [`GestureState::clear_tree`]
//!   丢弃会话，不派发 End，也不产生余下的 click。

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;

use zenui_view::{
    GestureEvent, GestureEventKind, HitPath, Modifiers, MouseButton, Point, PointerEventKind,
    PointerInput, PointerType, Rect,
};

use super::input::invoke_gesture_event;
use super::turn::*;
use super::*;

/// 手势识别阈值；与指针采样使用同一单调时间原点。
///
/// 所有距离使用窗口逻辑像素；非有限或负值在构造时折算为 0。阈值是闭区间
/// 边界：移动恰好达到 `move_slop` 仍保留 tap/long-press，恰好达到
/// `pan_threshold` 开始 pan。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GestureSettings {
    long_press_time: Duration,
    move_slop: f32,
    pan_threshold: f32,
    pinch_threshold: f32,
}

impl Default for GestureSettings {
    fn default() -> Self {
        Self {
            long_press_time: Duration::from_millis(500),
            move_slop: 4.0,
            pan_threshold: 8.0,
            pinch_threshold: 8.0,
        }
    }
}

impl GestureSettings {
    /// 以长按时间、移动 slop、pan 阈值与 pinch 阈值构造。
    pub fn new(
        long_press_time: Duration,
        move_slop: f32,
        pan_threshold: f32,
        pinch_threshold: f32,
    ) -> Self {
        Self {
            long_press_time,
            move_slop: sanitize_distance(move_slop),
            pan_threshold: sanitize_distance(pan_threshold),
            pinch_threshold: sanitize_distance(pinch_threshold),
        }
    }

    /// 按下到 long-press 的最短持续时间。
    pub const fn long_press_time(&self) -> Duration {
        self.long_press_time
    }

    /// tap/long-press 允许的最大移动距离。
    pub const fn move_slop(&self) -> f32 {
        self.move_slop
    }

    /// 开始 pan 的最小移动距离。
    pub const fn pan_threshold(&self) -> f32 {
        self.pan_threshold
    }

    /// 开始 pinch/rotate 的最小两指距离变化。
    pub const fn pinch_threshold(&self) -> f32 {
        self.pinch_threshold
    }
}

fn sanitize_distance(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

/// 一次由 long-press 默认动作排队的上下文菜单锚点。
///
/// 运行时只记录请求，不展示菜单；宿主在 turn 之后取走并按位置打开现有的
/// 节点级或窗口级上下文菜单。处理器 `prevent_default` 时不产生请求。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LongPressMenuRequest {
    target: NodeId,
    position: Point,
}

impl LongPressMenuRequest {
    /// 长按命中的元素。
    pub const fn target(self) -> NodeId {
        self.target
    }

    /// 长按的窗口逻辑坐标。
    pub const fn position(self) -> Point {
        self.position
    }
}

/// 识别器的一条指针轨迹；按下时刻的几何是整次手势的固定目标。
struct Track {
    id: u32,
    pointer_type: PointerType,
    primary: bool,
    position: Point,
    down_position: Point,
    down_time: Duration,
    modifiers: Modifiers,
    node: NodeId,
    target_rect: Rect,
    hit_path: HitPath,
}

/// 双指 pinch/rotate 的起始几何与最近质心。
struct Pinch {
    initial_distance: f32,
    initial_angle: Option<f32>,
    initial_centroid: Point,
    last_centroid: Point,
    active: bool,
}

/// 一棵树的手势会话。
struct Session {
    tracks: Vec<Track>,
    max_distance: f32,
    tap_candidate: bool,
    long_press_pending: bool,
    /// 单指手势已经结束（pan/long-press/pinch 已占用这次交互）。
    single_closed: bool,
    pan_active: bool,
    pan_last: Point,
    pinch: Option<Pinch>,
    /// 这次交互已经被手势占用；抬起的 click 必须被抑制。
    suppress_click: bool,
}

/// 一次识别结果中要派发的手势事件。
pub(crate) struct GestureEmit {
    pub(crate) kind: GestureEventKind,
    target: NodeId,
    target_rect: Rect,
    hit_path: HitPath,
    position: Point,
    pub(crate) pointer_id: u32,
    pointer_type: PointerType,
    primary: bool,
    translation: Point,
    delta: Point,
    scale: f32,
    rotation: f32,
    elapsed: Duration,
    modifiers: Modifiers,
}

/// 一次指针采样进入识别器所需的全部事实。
pub(crate) struct GestureSample<'a> {
    pub(crate) kind: PointerEventKind,
    pub(crate) pointer_id: u32,
    pub(crate) pointer_type: PointerType,
    pub(crate) primary: bool,
    pub(crate) position: Point,
    pub(crate) button: Option<MouseButton>,
    pub(crate) modifiers: Modifiers,
    pub(crate) time: Duration,
    /// 按下命中的元素；其它类别由会话保存。
    pub(crate) node: Option<NodeId>,
    pub(crate) hit_path: Option<&'a HitPath>,
}

/// 识别结果：立即派发的事件、抬起后派发的 tap 与 click 抑制标记。
#[derive(Default)]
pub(crate) struct GestureOutcome {
    pub(crate) emits: Vec<GestureEmit>,
    pub(crate) tap: Option<GestureEmit>,
    pub(crate) suppress_click: bool,
}

#[derive(Default)]
pub(crate) struct GestureState {
    settings: GestureSettings,
    sessions: BTreeMap<TreeSlot, Session>,
    menus: BTreeMap<&'static str, LongPressMenuRequest>,
    /// 已冻结、尚未执行的长按事件；预算耗尽时留到下一轮，不丢失已到期工作。
    frozen: VecDeque<(TreeSlot, GestureEmit)>,
}

/// 手势截止状态的只读签名。
///
/// 指针移动常发生在同一个 pending 会话内；只有最早长按截止或冻结队列
/// 变化才需要让宿主重新布置唯一唤醒，签名因此不包含指针位置与时间。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct DeadlineSignature {
    earliest: Option<Duration>,
    frozen: usize,
}

fn distance(left: Point, right: Point) -> f32 {
    let dx = left.x() - right.x();
    let dy = left.y() - right.y();
    (dx * dx + dy * dy).sqrt()
}

fn translate(from: Point, to: Point) -> Point {
    Point::new(to.x() - from.x(), to.y() - from.y())
}

fn angle(from: Point, to: Point) -> Option<f32> {
    let dx = to.x() - from.x();
    let dy = to.y() - from.y();
    (dx != 0.0 || dy != 0.0).then(|| dy.atan2(dx))
}

fn normalize_angle(mut radians: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    while radians > PI {
        radians -= TAU;
    }
    while radians < -PI {
        radians += TAU;
    }
    radians
}

fn midpoint(left: Point, right: Point) -> Point {
    Point::new((left.x() + right.x()) / 2.0, (left.y() + right.y()) / 2.0)
}

fn is_touch_like(pointer_type: PointerType) -> bool {
    matches!(pointer_type, PointerType::Pen | PointerType::Touch)
}

fn mouse_primary(pointer_type: PointerType, button: Option<MouseButton>) -> bool {
    pointer_type != PointerType::Mouse || button == Some(MouseButton::Primary)
}

impl Track {
    fn new(
        sample: &GestureSample<'_>,
        node: NodeId,
        hit_path: &HitPath,
        target_rect: Rect,
    ) -> Self {
        Self {
            id: sample.pointer_id,
            pointer_type: sample.pointer_type,
            primary: sample.primary,
            position: sample.position,
            down_position: sample.position,
            down_time: sample.time,
            modifiers: sample.modifiers,
            node,
            target_rect,
            hit_path: hit_path.clone(),
        }
    }

    fn emit(&self, kind: GestureEventKind, sample: &GestureSample<'_>) -> GestureEmit {
        GestureEmit {
            kind,
            target: self.node,
            target_rect: self.target_rect,
            hit_path: self.hit_path.clone(),
            position: sample.position,
            pointer_id: self.id,
            pointer_type: self.pointer_type,
            primary: self.primary,
            translation: translate(self.down_position, sample.position),
            delta: Point::new(0.0, 0.0),
            scale: 1.0,
            rotation: 0.0,
            elapsed: sample.time.saturating_sub(self.down_time),
            modifiers: self.modifiers,
        }
    }
}

impl Session {
    fn first(&self) -> &Track {
        &self.tracks[0]
    }

    fn pinch_tracks(&self) -> Option<(&Track, &Track)> {
        Some((self.tracks.first()?, self.tracks.get(1)?))
    }

    fn suppress(&mut self) {
        self.suppress_click = true;
    }
}

impl GestureState {
    pub(crate) fn settings(&self) -> GestureSettings {
        self.settings
    }

    pub(crate) fn set_settings(&mut self, settings: GestureSettings) {
        self.settings = settings;
    }

    /// 影响 [`Self::next_timeout`] 的最小签名。
    pub(crate) fn deadline_signature(&self) -> DeadlineSignature {
        DeadlineSignature {
            earliest: self
                .sessions
                .values()
                .filter(|session| session.long_press_pending)
                .map(|session| {
                    session
                        .first()
                        .down_time
                        .saturating_add(self.settings.long_press_time)
                })
                .min(),
            frozen: self.frozen.len(),
        }
    }

    /// 丢弃一棵树的会话、冻结事件与待取菜单；不派发 End。
    ///
    /// 返回是否改变了截止状态；调用方据此推进调度修订号。
    pub(crate) fn clear_tree(&mut self, tree: TreeSlot) -> bool {
        let pending = self
            .sessions
            .get(&tree)
            .is_some_and(|session| session.long_press_pending);
        self.sessions.remove(&tree);
        if let TreeSlot::Window(key) = tree {
            self.menus.remove(key);
        }
        let frozen = self.frozen.len();
        self.frozen.retain(|(slot, _)| *slot != tree);
        pending || self.frozen.len() != frozen
    }

    pub(crate) fn record_menu(&mut self, key: &'static str, target: NodeId, position: Point) {
        self.menus
            .insert(key, LongPressMenuRequest { target, position });
    }

    pub(crate) fn take_menu(&mut self, key: &str) -> Option<LongPressMenuRequest> {
        self.menus.remove(key)
    }

    /// 最近的 long-press 截止时刻；没有等待中的长按时为 `None`。
    ///
    /// 只用于纯识别器测试；runtime 的宿主查询按 `now` 换算剩余时间。
    #[cfg(test)]
    pub(crate) fn next_deadline(&self) -> Option<Duration> {
        self.sessions
            .values()
            .filter(|session| session.long_press_pending)
            .map(|session| session.first().down_time + self.settings.long_press_time)
            .min()
    }

    /// 参与聚合的树里的最近长按剩余时间；冻结项尚未执行时为 0。
    ///
    /// 隐藏或待决关闭的窗口不参与；它们的会话保留到重新显示后再结算一次。
    pub(crate) fn next_timeout(
        &self,
        now: Duration,
        allowed: &BTreeSet<TreeSlot>,
    ) -> Option<Duration> {
        if self.frozen.iter().any(|(tree, _)| allowed.contains(tree)) {
            return Some(Duration::ZERO);
        }
        self.sessions
            .iter()
            .filter(|(tree, session)| session.long_press_pending && allowed.contains(tree))
            .map(|(_, session)| {
                session
                    .first()
                    .down_time
                    .saturating_add(self.settings.long_press_time)
                    .saturating_sub(now)
            })
            .min()
    }

    /// 冻结本轮到期的长按事件；返回冻结项数。
    ///
    /// 已有未执行的冻结项时直接返回它们：上一轮预算耗尽的工作仍在队列里，
    /// 不能因为会话已经标记 fired 就丢失。`allowed` 过滤隐藏与待决关闭的树。
    pub(crate) fn prepare_due(&mut self, now: Duration, allowed: &BTreeSet<TreeSlot>) -> u32 {
        // 冻结后隐藏或进入关闭确认的树不再执行：丢弃它的冻结项，恢复可见
        // 后也不能补发旧 long-press。其他树已经冻结的工作继续保留。
        self.frozen.retain(|(tree, _)| allowed.contains(tree));
        if !self.frozen.is_empty() {
            return self.frozen.len() as u32;
        }
        for emit in self.due_long_presses_in(now, allowed) {
            self.frozen.push_back(emit);
        }
        self.frozen.len() as u32
    }

    /// 取下一条冻结的长按事件。
    pub(crate) fn execute_next(&mut self) -> Option<(TreeSlot, GestureEmit)> {
        self.frozen.pop_front()
    }

    /// 结算已经到期的 long-press；纯识别器测试使用，所有会话都参与。
    #[cfg(test)]
    pub(crate) fn due_long_presses(&mut self, now: Duration) -> Vec<(TreeSlot, GestureEmit)> {
        let allowed: BTreeSet<TreeSlot> = self.sessions.keys().copied().collect();
        self.due_long_presses_in(now, &allowed)
    }

    /// 结算参与聚合的树里已经到期的 long-press；抬起与 tick 共用同一规则。
    ///
    /// 隐藏或待决关闭的树不消费自己的截止：会话保持 pending，重新显示后
    /// 下一次 tick 按已过期结算一次。
    fn due_long_presses_in(
        &mut self,
        now: Duration,
        allowed: &BTreeSet<TreeSlot>,
    ) -> Vec<(TreeSlot, GestureEmit)> {
        let mut due = Vec::new();
        for (tree, session) in &mut self.sessions {
            if !allowed.contains(tree) {
                continue;
            }
            if !session.long_press_pending
                || now < session.first().down_time + self.settings.long_press_time
            {
                continue;
            }
            session.long_press_pending = false;
            if session.max_distance > self.settings.move_slop {
                continue;
            }
            session.suppress();
            session.single_closed = true;
            session.tap_candidate = false;
            let first = session.first();
            let sample = GestureSample {
                kind: PointerEventKind::Move,
                pointer_id: first.id,
                pointer_type: first.pointer_type,
                primary: first.primary,
                position: first.position,
                button: None,
                modifiers: first.modifiers,
                time: now,
                node: None,
                hit_path: None,
            };
            due.push((*tree, first.emit(GestureEventKind::LongPress, &sample)));
        }
        due
    }

    /// 送入一次指针采样并返回识别结果。
    pub(crate) fn observe(&mut self, tree: TreeSlot, sample: &GestureSample<'_>) -> GestureOutcome {
        match sample.kind {
            PointerEventKind::Down => self.down(tree, sample),
            PointerEventKind::Move => self.moved(tree, sample),
            PointerEventKind::Up => self.up(tree, sample),
            PointerEventKind::Cancel => self.cancel(tree, sample),
            PointerEventKind::Enter | PointerEventKind::Leave | PointerEventKind::LostCapture => {
                GestureOutcome::default()
            }
        }
    }

    fn down(&mut self, tree: TreeSlot, sample: &GestureSample<'_>) -> GestureOutcome {
        let mut outcome = GestureOutcome::default();
        let Some(node) = sample.node else {
            return outcome;
        };
        let Some(hit_path) = sample.hit_path else {
            return outcome;
        };
        let target_rect = hit_path
            .target_rect()
            .unwrap_or_else(|| Rect::new(sample.position.x(), sample.position.y(), 0.0, 0.0));
        if !mouse_primary(sample.pointer_type, sample.button) {
            return outcome;
        }
        if let Some(session) = self.sessions.get_mut(&tree) {
            if session
                .tracks
                .iter()
                .any(|track| track.id == sample.pointer_id)
            {
                // 同一指针在新的按下中重新开始；旧会话的 click 抑制随序列
                // 一起结束，不能影响新的交互。
                self.sessions.remove(&tree);
            } else if session.tracks.len() >= 2 {
                // 已有双指导航；更多触点不参与 pinch。
                return outcome;
            } else {
                let first = session.first();
                let pinch_eligible =
                    is_touch_like(first.pointer_type) && is_touch_like(sample.pointer_type);
                if !pinch_eligible {
                    return outcome;
                }
                let track = Track::new(sample, node, hit_path, target_rect);
                session.tracks.push(track);
                if session.pan_active {
                    let first = session.first();
                    let cancel_sample = GestureSample {
                        kind: PointerEventKind::Cancel,
                        pointer_id: first.id,
                        pointer_type: first.pointer_type,
                        primary: first.primary,
                        position: first.position,
                        button: None,
                        modifiers: first.modifiers,
                        time: sample.time,
                        node: None,
                        hit_path: None,
                    };
                    let cancel = first.emit(GestureEventKind::PanCancel, &cancel_sample);
                    outcome.emits.push(cancel);
                    session.pan_active = false;
                }
                session.tap_candidate = false;
                session.long_press_pending = false;
                session.single_closed = true;
                session.suppress();
                let (left, right) = session
                    .pinch_tracks()
                    .map(|(left, right)| (left.position, right.position))
                    .unwrap_or((sample.position, sample.position));
                session.pinch = Some(Pinch {
                    initial_distance: distance(left, right),
                    initial_angle: angle(left, right),
                    initial_centroid: midpoint(left, right),
                    last_centroid: midpoint(left, right),
                    active: false,
                });
                outcome.suppress_click = true;
                return outcome;
            }
        }
        if !sample.primary {
            // 非主触点只能加入已有触控会话构成 pinch，不得单独开启新的单指 tap/longpress/pan 会话。
            return outcome;
        }
        let track = Track::new(sample, node, hit_path, target_rect);
        let touch_like = is_touch_like(track.pointer_type);
        // 新交互丢弃上一次未被宿主取走的菜单锚点；旧长按不能借用新按下的
        // 位置重新出现。
        if let TreeSlot::Window(key) = tree {
            self.menus.remove(key);
        }
        self.sessions.insert(
            tree,
            Session {
                tracks: vec![track],
                max_distance: 0.0,
                tap_candidate: touch_like,
                long_press_pending: touch_like,
                single_closed: false,
                pan_active: false,
                pan_last: sample.position,
                pinch: None,
                suppress_click: false,
            },
        );
        outcome
    }

    fn moved(&mut self, tree: TreeSlot, sample: &GestureSample<'_>) -> GestureOutcome {
        let mut outcome = GestureOutcome::default();
        let Some(session) = self.sessions.get_mut(&tree) else {
            return outcome;
        };
        let Some(index) = session
            .tracks
            .iter()
            .position(|track| track.id == sample.pointer_id)
        else {
            return outcome;
        };
        session.tracks[index].position = sample.position;
        session.tracks[index].modifiers = sample.modifiers;
        if index == 0 {
            session.max_distance = session
                .max_distance
                .max(distance(session.first().down_position, sample.position));
        }
        if session.tracks.len() >= 2 {
            return pinch_moved(session, sample, self.settings.pinch_threshold);
        }
        if session.tap_candidate && session.max_distance > self.settings.move_slop {
            session.tap_candidate = false;
        }
        if session.long_press_pending && session.max_distance > self.settings.move_slop {
            session.long_press_pending = false;
        }
        if session.pan_active {
            let first = session.first();
            let mut emit = first.emit(GestureEventKind::PanMove, sample);
            emit.delta = translate(session.pan_last, sample.position);
            session.pan_last = sample.position;
            outcome.emits.push(emit);
            outcome.suppress_click = true;
        } else if !session.single_closed
            && distance(session.first().down_position, sample.position)
                >= self.settings.pan_threshold
        {
            session.pan_active = true;
            session.single_closed = true;
            session.tap_candidate = false;
            session.long_press_pending = false;
            session.suppress();
            session.pan_last = sample.position;
            let emit = session.first().emit(GestureEventKind::PanStart, sample);
            outcome.emits.push(emit);
            outcome.suppress_click = true;
        }
        outcome
    }

    fn up(&mut self, tree: TreeSlot, sample: &GestureSample<'_>) -> GestureOutcome {
        let mut outcome = GestureOutcome::default();
        let Some(session) = self.sessions.get_mut(&tree) else {
            return outcome;
        };
        let Some(index) = session
            .tracks
            .iter()
            .position(|track| track.id == sample.pointer_id)
        else {
            return outcome;
        };
        session.tracks[index].position = sample.position;
        session.tracks[index].modifiers = sample.modifiers;
        if session.tracks.len() >= 2 {
            let pinch_active = session.pinch.as_ref().is_some_and(|pinch| pinch.active);
            if pinch_active {
                let emit = pinch_emit(session, sample, GestureEventKind::PinchEnd);
                outcome.emits.push(emit);
            }
            session.pinch = None;
            session.tracks.remove(index);
            session.tap_candidate = false;
            session.long_press_pending = false;
            session.single_closed = true;
            session.suppress();
            outcome.suppress_click = true;
            if session.tracks.is_empty() {
                self.sessions.remove(&tree);
            }
            return outcome;
        }
        let deadline = session
            .first()
            .down_time
            .saturating_add(self.settings.long_press_time);
        if session.long_press_pending
            && sample.time >= deadline
            && session.max_distance <= self.settings.move_slop
        {
            session.long_press_pending = false;
            session.suppress();
            session.single_closed = true;
            session.tap_candidate = false;
            let emit = session.first().emit(GestureEventKind::LongPress, sample);
            outcome.emits.push(emit);
            outcome.suppress_click = true;
        } else if session.pan_active {
            let mut emit = session.first().emit(GestureEventKind::PanEnd, sample);
            emit.delta = translate(session.pan_last, sample.position);
            session.pan_active = false;
            session.suppress();
            outcome.emits.push(emit);
            outcome.suppress_click = true;
        } else if session.tap_candidate
            && is_touch_like(session.first().pointer_type)
            && sample.time < deadline
            && session.max_distance <= self.settings.move_slop
        {
            let emit = session.first().emit(GestureEventKind::Tap, sample);
            outcome.tap = Some(emit);
        }
        outcome.suppress_click |= session.suppress_click;
        self.sessions.remove(&tree);
        outcome
    }

    fn cancel(&mut self, tree: TreeSlot, sample: &GestureSample<'_>) -> GestureOutcome {
        let mut outcome = GestureOutcome::default();
        let belongs = self.sessions.get(&tree).is_some_and(|session| {
            session
                .tracks
                .iter()
                .any(|track| track.id == sample.pointer_id)
        });
        if !belongs {
            return outcome;
        }
        let Some(mut session) = self.sessions.remove(&tree) else {
            return outcome;
        };
        if session.tracks.len() >= 2 {
            if session.pinch.as_ref().is_some_and(|pinch| pinch.active) {
                let emit = pinch_emit(&session, sample, GestureEventKind::PinchCancel);
                outcome.emits.push(emit);
            }
        } else if session.pan_active {
            let first = session.first();
            let mut emit = first.emit(GestureEventKind::PanCancel, sample);
            emit.delta = translate(session.pan_last, sample.position);
            outcome.emits.push(emit);
        }
        outcome.suppress_click = true;
        session.suppress();
        outcome
    }
}

fn pinch_moved(
    session: &mut Session,
    sample: &GestureSample<'_>,
    threshold: f32,
) -> GestureOutcome {
    let mut outcome = GestureOutcome::default();
    let Some((left, right)) = session.pinch_tracks() else {
        return outcome;
    };
    let current_distance = distance(left.position, right.position);
    let Some(pinch) = session.pinch.as_mut() else {
        return outcome;
    };
    let changed = (current_distance - pinch.initial_distance).abs();
    let kind = if pinch.active {
        GestureEventKind::PinchMove
    } else if changed >= threshold {
        pinch.active = true;
        GestureEventKind::PinchStart
    } else {
        return outcome;
    };
    let emit = pinch_emit(session, sample, kind);
    if let Some(pinch) = session.pinch.as_mut() {
        pinch.last_centroid = midpoint(session.tracks[0].position, session.tracks[1].position);
    }
    outcome.emits.push(emit);
    outcome.suppress_click = true;
    outcome
}

fn pinch_emit(
    session: &Session,
    sample: &GestureSample<'_>,
    kind: GestureEventKind,
) -> GestureEmit {
    let (left, right) = session
        .pinch_tracks()
        .map(|(left, right)| (left.position, right.position))
        .unwrap_or((sample.position, sample.position));
    let centroid = midpoint(left, right);
    let current_distance = distance(left, right);
    let current_angle = angle(left, right);
    let pinch = session.pinch.as_ref();
    let initial_distance = pinch.map_or(0.0, |pinch| pinch.initial_distance);
    let scale = if initial_distance > 0.0 {
        current_distance / initial_distance
    } else {
        1.0
    };
    let rotation = match (pinch.and_then(|pinch| pinch.initial_angle), current_angle) {
        (Some(initial), Some(current)) => normalize_angle(current - initial),
        _ => 0.0,
    };
    let initial_centroid = pinch.map_or(centroid, |pinch| pinch.initial_centroid);
    let last_centroid = pinch.map_or(centroid, |pinch| pinch.last_centroid);
    let first = session.first();
    GestureEmit {
        kind,
        target: first.node,
        target_rect: first.target_rect,
        hit_path: first.hit_path.clone(),
        position: sample.position,
        pointer_id: first.id,
        pointer_type: first.pointer_type,
        primary: first.primary,
        translation: translate(initial_centroid, centroid),
        delta: translate(last_centroid, centroid),
        scale,
        rotation,
        elapsed: sample.time.saturating_sub(first.down_time),
        modifiers: first.modifiers,
    }
}

/// 手势事件类别映射到 runtime 的事件槽。
pub(crate) const fn gesture_event_kind(kind: GestureEventKind) -> EventKind {
    match kind {
        GestureEventKind::Tap => EventKind::GestureTap,
        GestureEventKind::LongPress => EventKind::GestureLongPress,
        GestureEventKind::PanStart => EventKind::GesturePanStart,
        GestureEventKind::PanMove => EventKind::GesturePanMove,
        GestureEventKind::PanEnd => EventKind::GesturePanEnd,
        GestureEventKind::PanCancel => EventKind::GesturePanCancel,
        GestureEventKind::PinchStart => EventKind::GesturePinchStart,
        GestureEventKind::PinchMove => EventKind::GesturePinchMove,
        GestureEventKind::PinchEnd => EventKind::GesturePinchEnd,
        GestureEventKind::PinchCancel => EventKind::GesturePinchCancel,
    }
}

impl State {
    /// 从命中元素沿父链找最近的指定手势处理器；手势不冒泡。
    pub(super) fn closest_gesture_target(&self, element: usize, kind: EventKind) -> Option<usize> {
        self.element_path(element)
            .into_iter()
            .rev()
            .find(|slot| self.has_event(*slot, kind))
    }
}

impl Runtime {
    /// 设置手势阈值；宿主通常在启动时一次写入。
    ///
    /// 修改 pending 长按的最早截止时推进调度修订号，让宿主重新布置唤醒。
    pub fn set_gesture_settings(&mut self, settings: GestureSettings) {
        let mut state = self.state.borrow_mut();
        let before = state.pointer.gesture.deadline_signature();
        state.pointer.gesture.set_settings(settings);
        if state.pointer.gesture.deadline_signature() != before {
            state.bump_deadline_revision();
        }
    }

    /// 当前手势阈值。
    pub fn gesture_settings(&self) -> GestureSettings {
        self.state.borrow().pointer.gesture.settings()
    }

    /// 取走该窗口由 long-press 默认动作排队的上下文菜单锚点。
    ///
    /// 窗口已关闭、隐藏或 activation 被替换时返回 `None`；节点可能在宿主
    /// 打开菜单前被卸载，宿主按当时的场景重新命中。
    pub fn take_long_press_menu(&mut self, window: WindowCtx) -> Option<LongPressMenuRequest> {
        let state = self.state.clone();
        {
            let borrowed = state.borrow();
            if window.runtime != borrowed.id
                || !borrowed.window_live_in_tree(window)
                || !borrowed.window_is_visible(window.key)
            {
                return None;
            }
        }
        state.borrow_mut().pointer.gesture.take_menu(window.key)
    }

    /// 把一次指针采样送入手势识别；立即派发除 tap 外的结果。
    ///
    /// tap 由调用方在 pointerup 路由之后派发，以保持“先 pointerup、再
    /// click 等价物”的顺序。
    pub(super) fn observe_pointer_gesture(
        &mut self,
        tree: TreeSlot,
        node: Option<NodeId>,
        hit_path: Option<&HitPath>,
        input: &PointerInput,
        now: Duration,
        report: &mut TurnReport,
    ) -> Result<GestureOutcome, DispatchError> {
        // 识别器与时长比较使用 turn 的固定读数；输入不再携带第二个时间原点。
        let sample = GestureSample {
            kind: input.kind(),
            pointer_id: input.pointer_id(),
            pointer_type: input.pointer_type(),
            primary: input.primary(),
            position: input.position(),
            button: input.button(),
            modifiers: input.modifiers(),
            time: now,
            node,
            hit_path,
        };
        let before = with_state(|state| state.pointer.gesture.deadline_signature());
        let mut outcome = with_state(|state| state.pointer.gesture.observe(tree, &sample));
        // 识别结果可能在派发前就改变最早长按截止；先推进修订号，派发失败
        // 也不能让宿主停在旧的唤醒计划上。
        if with_state(|state| state.pointer.gesture.deadline_signature()) != before {
            with_state(|state| state.bump_deadline_revision());
        }
        if outcome.suppress_click {
            // 第二根手指加入时发起抑制的是会话的第一根指针，而不是本次
            // 采样；按树抑制当前按压序列，跨窗口的序列不受影响。
            self.suppress_pointer_click_sequence_in_tree(tree);
        }
        for emit in std::mem::take(&mut outcome.emits) {
            self.dispatch_gesture_emit(tree, emit, report)?;
        }
        Ok(outcome)
    }

    /// 派发一个识别结果；返回是否有处理器运行。
    ///
    /// 目标已卸载、禁用或进入 inert 子树时丢弃整个会话：手势的几何属于
    /// 按下时的元素，不能迁移到复用槽位上的新元素。
    pub(super) fn dispatch_gesture_emit(
        &mut self,
        tree: TreeSlot,
        emit: GestureEmit,
        report: &mut TurnReport,
    ) -> Result<bool, DispatchError> {
        let element = with_state(|state| {
            state.element_for_node(emit.target).ok().filter(|element| {
                let blocked = if emit.kind == GestureEventKind::Tap {
                    state.element_activation_blocked(*element)
                } else {
                    state.element_effectively_disabled(*element)
                };
                state.element_is_current(*element, emit.target) && !blocked
            })
        });
        let Some(element) = element else {
            with_state(|state| {
                if state.pointer.gesture.clear_tree(tree) {
                    state.bump_deadline_revision();
                }
            });
            return Ok(false);
        };
        let kind = gesture_event_kind(emit.kind);
        let local = emit
            .hit_path
            .level(emit.target)
            .and_then(|level| level.scene_to_local(emit.position))
            .unwrap_or_else(|| {
                Point::new(
                    emit.position.x() - emit.target_rect.x(),
                    emit.position.y() - emit.target_rect.y(),
                )
            });
        let mut event = GestureEvent::new(
            emit.kind,
            emit.target,
            emit.position,
            local,
            emit.target_rect,
            emit.hit_path,
            emit.pointer_id,
            emit.pointer_type,
            emit.primary,
            emit.translation,
            emit.delta,
            emit.scale,
            emit.rotation,
            emit.elapsed,
            emit.modifiers,
        );
        let mut handled = false;
        if let Some(target) = with_state(|state| state.closest_gesture_target(element, kind)) {
            self.run_gesture_event(target, kind, &mut event, report)?;
            handled = true;
        }
        let consumed = event.is_consumed();
        let prevented = event.prevents_default();
        report.extend_outcome(consumed, prevented);
        // long-press 只有在处理器没有消费/跳过默认且没有错误时才保留默认
        // 上下文菜单；没有处理器时默认动作仍然成立。
        if emit.kind == GestureEventKind::LongPress
            && !consumed
            && !prevented
            && report.is_ok()
            && let TreeSlot::Window(key) = tree
        {
            with_state(|state| {
                state
                    .pointer
                    .gesture
                    .record_menu(key, emit.target, emit.position)
            });
        }
        Ok(handled)
    }

    fn run_gesture_event(
        &mut self,
        element: usize,
        kind: EventKind,
        event: &mut GestureEvent,
        report: &mut TurnReport,
    ) -> Result<bool, DispatchError> {
        let Some((event_id, slot)) = with_state(|state| state.take_element_event(element, kind))
        else {
            return Ok(false);
        };
        let node = with_state(|state| state.elements[element].id);
        event.set_current_target(node);
        let outcome = invoke_gesture_event(event_id, slot, event);
        let stop = record_handler_stop(outcome, report)
            || event.is_consumed()
            || self.turn_budget_exceeded();
        Ok(stop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zenui_presentation::NodeRef;

    struct Harness {
        state: GestureState,
        path: HitPath,
        node: NodeId,
    }

    impl Harness {
        fn new() -> Self {
            let node = NodeId::mint(1, NodeRef::new(1, 1).expect("node identity"));
            Self {
                state: GestureState::default(),
                path: HitPath::new(vec![zenui_view::HitLevel::new(
                    node,
                    Rect::new(0.0, 0.0, 200.0, 200.0),
                )]),
                node,
            }
        }

        fn down(
            &mut self,
            id: u32,
            pointer_type: PointerType,
            position: Point,
            time: u64,
        ) -> GestureOutcome {
            let node = self.node;
            let path = self.path.clone();
            let sample = GestureSample {
                kind: PointerEventKind::Down,
                pointer_id: id,
                pointer_type,
                primary: id == 1,
                position,
                button: (pointer_type == PointerType::Mouse).then_some(MouseButton::Primary),
                modifiers: Modifiers::default(),
                time: Duration::from_millis(time),
                node: Some(node),
                hit_path: Some(&path),
            };
            self.state.observe(TreeSlot::Root, &sample)
        }

        fn moved(
            &mut self,
            id: u32,
            pointer_type: PointerType,
            position: Point,
            time: u64,
        ) -> GestureOutcome {
            let sample = GestureSample {
                kind: PointerEventKind::Move,
                pointer_id: id,
                pointer_type,
                primary: id == 1,
                position,
                button: None,
                modifiers: Modifiers::default(),
                time: Duration::from_millis(time),
                node: None,
                hit_path: None,
            };
            self.state.observe(TreeSlot::Root, &sample)
        }

        fn up(
            &mut self,
            id: u32,
            pointer_type: PointerType,
            position: Point,
            time: u64,
        ) -> GestureOutcome {
            let sample = GestureSample {
                kind: PointerEventKind::Up,
                pointer_id: id,
                pointer_type,
                primary: id == 1,
                position,
                button: None,
                modifiers: Modifiers::default(),
                time: Duration::from_millis(time),
                node: None,
                hit_path: None,
            };
            self.state.observe(TreeSlot::Root, &sample)
        }

        fn cancel(
            &mut self,
            id: u32,
            pointer_type: PointerType,
            position: Point,
            time: u64,
        ) -> GestureOutcome {
            let sample = GestureSample {
                kind: PointerEventKind::Cancel,
                pointer_id: id,
                pointer_type,
                primary: id == 1,
                position,
                button: None,
                modifiers: Modifiers::default(),
                time: Duration::from_millis(time),
                node: None,
                hit_path: None,
            };
            self.state.observe(TreeSlot::Root, &sample)
        }

        fn due(&mut self, millis: u64) -> Vec<GestureEmit> {
            self.state
                .due_long_presses(Duration::from_millis(millis))
                .into_iter()
                .map(|(_, emit)| emit)
                .collect()
        }
    }

    fn kinds(outcome: &GestureOutcome) -> Vec<GestureEventKind> {
        outcome.emits.iter().map(|emit| emit.kind).collect()
    }

    fn point(x: f32, y: f32) -> Point {
        Point::new(x, y)
    }

    #[test]
    fn a_touch_tap_is_recognized_and_a_mouse_tap_is_not() {
        let mut touch = Harness::new();
        touch.down(1, PointerType::Touch, point(10.0, 10.0), 0);
        let outcome = touch.up(1, PointerType::Touch, point(10.0, 10.0), 100);
        let tap = outcome.tap.expect("touch tap");
        assert_eq!(tap.kind, GestureEventKind::Tap);

        let mut mouse = Harness::new();
        mouse.down(1, PointerType::Mouse, point(10.0, 10.0), 0);
        let outcome = mouse.up(1, PointerType::Mouse, point(10.0, 10.0), 100);
        assert!(outcome.tap.is_none(), "mouse tap is the click itself");
    }

    #[test]
    fn move_slop_is_inclusive_and_past_it_cancels_tap() {
        let mut within = Harness::new();
        within.down(1, PointerType::Touch, point(0.0, 0.0), 0);
        within.moved(1, PointerType::Touch, point(4.0, 0.0), 50);
        assert!(
            within
                .up(1, PointerType::Touch, point(4.0, 0.0), 60)
                .tap
                .is_some()
        );

        let mut past = Harness::new();
        past.down(1, PointerType::Touch, point(0.0, 0.0), 0);
        past.moved(1, PointerType::Touch, point(5.0, 0.0), 50);
        assert!(
            past.up(1, PointerType::Touch, point(5.0, 0.0), 60)
                .tap
                .is_none()
        );
    }

    #[test]
    fn long_press_fires_at_the_deadline_and_suppresses_later_events() {
        let mut harness = Harness::new();
        harness.down(1, PointerType::Touch, point(10.0, 10.0), 0);
        assert!(harness.due(499).is_empty());
        assert_eq!(
            harness.state.next_deadline(),
            Some(Duration::from_millis(500))
        );
        let due = harness.due(500);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].kind, GestureEventKind::LongPress);
        let outcome = harness.up(1, PointerType::Touch, point(10.0, 10.0), 600);
        assert!(outcome.tap.is_none());
        assert!(outcome.suppress_click);
    }

    #[test]
    fn long_press_after_slop_is_cancelled() {
        let mut harness = Harness::new();
        harness.down(1, PointerType::Touch, point(0.0, 0.0), 0);
        harness.moved(1, PointerType::Touch, point(5.0, 0.0), 100);
        assert!(harness.due(500).is_empty());
        let outcome = harness.up(1, PointerType::Touch, point(5.0, 0.0), 600);
        assert!(outcome.tap.is_none());
        assert!(outcome.emits.is_empty());
    }

    #[test]
    fn long_press_fires_on_up_without_a_timer_tick() {
        let mut harness = Harness::new();
        harness.down(1, PointerType::Touch, point(0.0, 0.0), 0);
        let outcome = harness.up(1, PointerType::Touch, point(0.0, 0.0), 700);
        assert_eq!(kinds(&outcome), [GestureEventKind::LongPress]);
        assert!(outcome.tap.is_none());
        assert!(outcome.suppress_click);
    }

    #[test]
    fn pan_starts_at_the_threshold_and_reports_cumulative_and_incremental_deltas() {
        let mut harness = Harness::new();
        harness.down(1, PointerType::Mouse, point(0.0, 0.0), 0);
        assert!(
            harness
                .moved(1, PointerType::Mouse, point(7.0, 0.0), 10)
                .emits
                .is_empty()
        );
        let start = harness.moved(1, PointerType::Mouse, point(8.0, 0.0), 20);
        assert_eq!(kinds(&start), [GestureEventKind::PanStart]);
        assert_eq!(start.emits[0].translation, point(8.0, 0.0));
        assert_eq!(start.emits[0].delta, point(0.0, 0.0));
        let moved = harness.moved(1, PointerType::Mouse, point(12.0, 3.0), 30);
        assert_eq!(kinds(&moved), [GestureEventKind::PanMove]);
        assert_eq!(moved.emits[0].translation, point(12.0, 3.0));
        assert_eq!(moved.emits[0].delta, point(4.0, 3.0));
        let end = harness.up(1, PointerType::Mouse, point(14.0, 3.0), 40);
        assert_eq!(kinds(&end), [GestureEventKind::PanEnd]);
        assert_eq!(end.emits[0].translation, point(14.0, 3.0));
        assert_eq!(end.emits[0].delta, point(2.0, 0.0));
        assert!(end.suppress_click);
    }

    #[test]
    fn pan_is_cancelled_without_a_pan_end() {
        let mut harness = Harness::new();
        harness.down(1, PointerType::Touch, point(0.0, 0.0), 0);
        harness.moved(1, PointerType::Touch, point(20.0, 0.0), 10);
        let outcome = harness.cancel(1, PointerType::Touch, point(20.0, 0.0), 20);
        assert_eq!(kinds(&outcome), [GestureEventKind::PanCancel]);
        assert!(outcome.suppress_click);
    }

    #[test]
    fn a_second_touch_turns_into_pinch_at_the_distance_threshold() {
        let mut harness = Harness::new();
        harness.down(1, PointerType::Touch, point(0.0, 0.0), 0);
        harness.down(2, PointerType::Touch, point(100.0, 0.0), 10);
        assert!(
            harness
                .moved(2, PointerType::Touch, point(106.0, 0.0), 20)
                .emits
                .is_empty()
        );
        let start = harness.moved(2, PointerType::Touch, point(108.0, 0.0), 30);
        assert_eq!(kinds(&start), [GestureEventKind::PinchStart]);
        assert!((start.emits[0].scale - 1.08).abs() < 1e-4);
        let moved = harness.moved(2, PointerType::Touch, point(120.0, 0.0), 40);
        assert_eq!(kinds(&moved), [GestureEventKind::PinchMove]);
        assert!((moved.emits[0].scale - 1.2).abs() < 1e-4);
        assert_eq!(moved.emits[0].translation, point(10.0, 0.0));
        let end = harness.up(2, PointerType::Touch, point(120.0, 0.0), 50);
        assert_eq!(kinds(&end), [GestureEventKind::PinchEnd]);
        assert!(end.suppress_click);
        let last = harness.up(1, PointerType::Touch, point(0.0, 0.0), 60);
        assert!(last.tap.is_none());
        assert!(last.suppress_click);
    }

    #[test]
    fn pinch_reports_rotation_and_cancel_ends_the_gesture() {
        let mut harness = Harness::new();
        harness.down(1, PointerType::Touch, point(0.0, 0.0), 0);
        harness.down(2, PointerType::Touch, point(100.0, 0.0), 10);
        let start = harness.moved(2, PointerType::Touch, point(100.0, 100.0), 20);
        assert_eq!(kinds(&start), [GestureEventKind::PinchStart]);
        assert!((start.emits[0].rotation - std::f32::consts::FRAC_PI_4).abs() < 1e-4);
        let cancel = harness.cancel(2, PointerType::Touch, point(100.0, 100.0), 30);
        assert_eq!(kinds(&cancel), [GestureEventKind::PinchCancel]);
        assert!(cancel.suppress_click);
    }

    #[test]
    fn a_second_touch_without_movement_never_clicks() {
        let mut harness = Harness::new();
        harness.down(1, PointerType::Touch, point(10.0, 10.0), 0);
        harness.down(2, PointerType::Touch, point(30.0, 30.0), 10);
        assert!(
            harness.due(500).is_empty(),
            "a second pointer cancels the pending long press"
        );
        assert!(
            harness
                .up(2, PointerType::Touch, point(30.0, 30.0), 20)
                .tap
                .is_none()
        );
        let last = harness.up(1, PointerType::Touch, point(10.0, 10.0), 30);
        assert!(last.tap.is_none());
        assert!(last.suppress_click);
    }

    #[test]
    fn a_third_touch_is_ignored_by_the_pinch() {
        let mut harness = Harness::new();
        harness.down(1, PointerType::Touch, point(0.0, 0.0), 0);
        harness.down(2, PointerType::Touch, point(100.0, 0.0), 10);
        assert!(
            harness
                .down(3, PointerType::Touch, point(50.0, 50.0), 20)
                .emits
                .is_empty()
        );
        assert!(
            harness
                .moved(3, PointerType::Touch, point(0.0, 200.0), 30)
                .emits
                .is_empty()
        );
        let start = harness.moved(2, PointerType::Touch, point(120.0, 0.0), 40);
        assert_eq!(kinds(&start), [GestureEventKind::PinchStart]);
    }

    #[test]
    fn clearing_a_tree_drops_the_session_and_pending_long_press() {
        let mut harness = Harness::new();
        harness.down(1, PointerType::Touch, point(0.0, 0.0), 0);
        assert!(harness.state.next_deadline().is_some());
        assert!(harness.state.clear_tree(TreeSlot::Root));
        assert!(harness.state.next_deadline().is_none());
        assert!(harness.due(600).is_empty());
        let outcome = harness.up(1, PointerType::Touch, point(0.0, 0.0), 700);
        assert!(outcome.tap.is_none());
        assert!(!outcome.suppress_click);
    }

    #[test]
    fn clearing_a_tree_drops_its_frozen_long_presses() {
        let mut harness = Harness::new();
        harness.down(1, PointerType::Touch, point(0.0, 0.0), 0);
        let allowed = BTreeSet::from([TreeSlot::Root]);
        assert_eq!(
            harness
                .state
                .prepare_due(Duration::from_millis(600), &allowed),
            1
        );
        assert!(harness.state.clear_tree(TreeSlot::Root));
        assert!(harness.state.execute_next().is_none());
        assert!(
            harness
                .state
                .next_timeout(Duration::from_millis(600), &allowed)
                .is_none()
        );
    }

    #[test]
    fn moving_after_long_press_does_not_start_a_pan() {
        let mut harness = Harness::new();
        harness.down(1, PointerType::Touch, point(0.0, 0.0), 0);
        assert_eq!(harness.due(500).len(), 1);
        let moved = harness.moved(1, PointerType::Touch, point(30.0, 0.0), 600);
        assert!(moved.emits.is_empty());
        let end = harness.up(1, PointerType::Touch, point(30.0, 0.0), 700);
        assert!(end.emits.is_empty());
        assert!(end.suppress_click);
    }
}
