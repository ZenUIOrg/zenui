//! 统一指针路由：hover 路径、指针捕获、click 合成与滚轮。
//!
//! 宿主把已提交场景算出的命中路径交给 runtime；runtime 在已提交元素树上
//! 执行 capture/target/bubble 阶段，按命中路径变化派生 enter/leave，并维护
//! 每个指针的捕获与 click/dblclick 计数。事件几何是瞬时值，不进入快照。

use std::collections::BTreeMap;
use std::time::Duration;

use super::gesture::GestureState;
use super::input::*;
use super::text_pointer::TextPress;
use super::turn::*;
use super::*;
use zenui_view::{
    HitLevel, HitPath, MouseButton, Point, PointerEvent, PointerEventKind, PointerInput,
    PointerType, Rect as ViewRect, WheelEvent, WheelInput,
};

/// 指针 click 合成阈值。
///
/// 宿主把系统双击时间与距离换算成逻辑像素后写入 runtime；headless 测试可以
/// 直接设置。时间与距离只用于 click/dblclick 计数，不改变 pointer 事件路由。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerSettings {
    double_click_time: Duration,
    double_click_distance: f32,
}

impl Default for PointerSettings {
    fn default() -> Self {
        Self {
            double_click_time: Duration::from_millis(500),
            double_click_distance: 4.0,
        }
    }
}

impl PointerSettings {
    /// 以双击时间窗口与逻辑像素距离构造；非有限或负距离按 0 处理。
    pub fn new(double_click_time: Duration, double_click_distance: f32) -> Self {
        Self {
            double_click_time,
            double_click_distance: if double_click_distance.is_finite() {
                double_click_distance.max(0.0)
            } else {
                0.0
            },
        }
    }

    /// 两次按下之间允许的最大间隔。
    pub const fn double_click_time(&self) -> Duration {
        self.double_click_time
    }

    /// 两次按下之间允许的最大逻辑像素距离。
    pub const fn double_click_distance(&self) -> f32 {
        self.double_click_distance
    }
}

/// runtime 持有的指针状态；不进入快照。
#[derive(Default)]
pub(crate) struct PointerState {
    settings: PointerSettings,
    /// 每棵树当前 hover 路径（最深命中在前），用于 enter/leave 派生。
    hover: BTreeMap<TreeSlot, Vec<NodeId>>,
    /// 当前指针捕获；同一时刻只有一个指针序列。
    capture: Option<PointerCapture>,
    /// 当前按键序列；松开时据此合成 click。
    sequence: Option<PointerSequence>,
    /// 最近一次主键按下的连击记录；在 Down 时刻按系统双击时间与容差盒递增。
    last_click: Option<LastClick>,
    /// 正在派发的指针；能力命令在这里校验捕获目标。
    active: Option<ActivePointer>,
    /// 最近一次按下在文本输入上的多击与拖选锚点；按下即应用词/段选区，
    /// 移动时按对应粒度扩展，抬起若被 `on:click`/`on:dblclick` 消费则回滚。
    pub(crate) text_press: Option<TextPress>,
    /// 键盘 Space 在原生 `<button>` 上按住期间的瞬态按压记录；`keyup` 时激活，
    /// 失焦、Escape、禁用或卸载时取消且不激活。
    pub(crate) keyboard_press: Option<KeyboardPress>,
    /// 手势识别状态；与捕获、按压序列共享同一生命周期。
    pub(crate) gesture: GestureState,
}

impl PointerState {
    pub(crate) fn clear_text_press_for(&mut self, pointer_id: u32) {
        if self
            .text_press
            .is_some_and(|p| p.pointer_id.is_none_or(|id| id == pointer_id))
        {
            self.text_press = None;
        }
    }
}

/// 键盘 Space 按住原生 `<button>` 期间的瞬态记录；不进入快照。
#[derive(Clone, Copy)]
pub(crate) struct KeyboardPress {
    pub(crate) tree: TreeSlot,
    pub(crate) element: usize,
    pub(crate) node: NodeId,
}

/// 一次指针捕获；目标、捕获几何与来源指针元数据一起保存。
pub(crate) struct PointerCapture {
    pub(crate) pointer_id: u32,
    pub(crate) node: NodeId,
    element: usize,
    tree: TreeSlot,
    rect: ViewRect,
    level: Option<HitLevel>,
    pointer_type: PointerType,
    primary: bool,
    position: Point,
    local_position: Point,
    buttons: zenui_view::PointerButtons,
    pressure: f32,
    modifiers: Modifiers,
}

/// 一次按下序列；松开时决定 click/dblclick 合成。
struct PointerSequence {
    pointer_id: u32,
    hit: NodeId,
    element: usize,
    tree: TreeSlot,
    click_target: Option<NodeId>,
    dblclick_target: Option<NodeId>,
    /// 按下时刻按系统双击时间与距离盒判定的连击次数（1=单点、2=双击、3=三击、4+ 递增）。
    click_count: u32,
    /// down 事件被消费或跳过默认时为真；合成 click 被整体抑制。
    suppress_click: bool,
}

/// 最近一次主指针按下产生的连击历史；按按下时间与距离盒判定连击。
struct LastClick {
    /// runtime 时钟读数；与行为计时器共用同一来源，不使用进程级 `Instant`。
    at: Duration,
    position: Point,
    count: u32,
    node: NodeId,
    tree: TreeSlot,
    pointer_type: PointerType,
}

/// 正在派发的指针；用于校验捕获能力与登记捕获几何及来源元数据。
struct ActivePointer {
    id: u32,
    kind: PointerEventKind,
    tree: TreeSlot,
    rect: ViewRect,
    hit_path: HitPath,
    pointer_type: PointerType,
    primary: bool,
    position: Point,
    buttons: zenui_view::PointerButtons,
    pressure: f32,
    modifiers: Modifiers,
}

/// 派发结束时清除活动指针标记；提前返回与 unwind 也不能留下过期状态。
struct ActivePointerGuard;

impl Drop for ActivePointerGuard {
    fn drop(&mut self) {
        with_state(|state| state.pointer.active = None);
    }
}

fn within_double_click_box(left: Point, right: Point, tolerance: f32) -> bool {
    (left.x() - right.x()).abs() <= tolerance && (left.y() - right.y()).abs() <= tolerance
}

fn is_primary_click_input(input: &PointerInput) -> bool {
    match input.button() {
        Some(MouseButton::Primary) => true,
        None => matches!(input.pointer_type(), PointerType::Touch | PointerType::Pen),
        Some(MouseButton::Secondary | MouseButton::Middle | MouseButton::Other) => false,
    }
}

fn origin_rect(position: Point) -> ViewRect {
    ViewRect::new(position.x(), position.y(), 0.0, 0.0)
}

/// 命中几何：窗口位置、目标矩形与完整路径。
fn geometry(input: &PointerInput) -> (Point, ViewRect, HitPath) {
    let position = input.position();
    let rect = input
        .hit_path()
        .and_then(HitPath::target_rect)
        .unwrap_or_else(|| origin_rect(position));
    let path = input.hit_path().cloned().unwrap_or_default();
    (position, rect, path)
}

fn local_point(position: Point, rect: ViewRect, level: Option<HitLevel>) -> Point {
    level
        .and_then(|level| level.scene_to_local(position))
        .unwrap_or_else(|| Point::new(position.x() - rect.x(), position.y() - rect.y()))
}

fn pointer_event(
    input: &PointerInput,
    target: NodeId,
    rect: ViewRect,
    fallback_level: Option<HitLevel>,
    now_ms: u64,
) -> PointerEvent {
    let (position, _, path) = geometry(input);
    let level = path.level(target).copied().or(fallback_level);
    let local = local_point(position, rect, level);
    let ts = if input.timestamp_ms() != 0 {
        input.timestamp_ms()
    } else {
        now_ms
    };
    PointerEvent::new(
        input.kind(),
        target,
        position,
        local,
        rect,
        path,
        input.pointer_id(),
        input.pointer_type(),
        input.primary(),
        input.button(),
        input.buttons(),
        input.pressure(),
        input.modifiers(),
    )
    .with_timestamp_ms(ts)
}

fn boundary_event(
    input: &PointerInput,
    kind: PointerEventKind,
    target: NodeId,
    rect: ViewRect,
    now_ms: u64,
) -> PointerEvent {
    let (position, _, path) = geometry(input);
    let local = local_point(position, rect, path.level(target).copied());
    let ts = if input.timestamp_ms() != 0 {
        input.timestamp_ms()
    } else {
        now_ms
    };
    PointerEvent::new(
        kind,
        target,
        position,
        local,
        rect,
        path,
        input.pointer_id(),
        input.pointer_type(),
        input.primary(),
        input.button(),
        input.buttons(),
        input.pressure(),
        input.modifiers(),
    )
    .with_timestamp_ms(ts)
}

fn wheel_event(input: &WheelInput, target: NodeId) -> WheelEvent {
    let position = input.position();
    let path = input.hit_path().cloned().unwrap_or_default();
    let level = path.level(target).copied();
    let rect = level
        .map(HitLevel::rect)
        .or_else(|| path.target_rect())
        .unwrap_or_else(|| origin_rect(position));
    let local = local_point(position, rect, level);
    WheelEvent::new(
        target,
        position,
        local,
        rect,
        path,
        input.delta(),
        input.modifiers(),
    )
}

impl State {
    pub(crate) fn pointer_settings(&self) -> PointerSettings {
        self.pointer.settings
    }

    /// 窗口失焦或捕获丢失：释放捕获、按压序列与 hover，但保留 click 计数。
    ///
    /// 双击判定跨捕获释放继续有效；只有窗口关闭或隐藏才清空计数历史。
    pub(crate) fn release_pointer_capture_tree(&mut self, tree: TreeSlot) {
        self.pointer.hover.remove(&tree);
        if self
            .pointer
            .capture
            .as_ref()
            .is_some_and(|capture| capture.tree == tree)
        {
            self.pointer.capture = None;
        }
        if self
            .pointer
            .sequence
            .as_ref()
            .is_some_and(|sequence| sequence.tree == tree)
        {
            self.pointer.sequence = None;
        }
        // 手势随捕获与按压序列取消：End 不再派发，之后的抬起也不能命中
        // 已经结束的交互。文本拖选提示与按压序列共享生命周期。
        let deadline_changed = self.pointer.gesture.clear_tree(tree);
        self.clear_text_press_in_tree(tree);
        self.clear_keyboard_press_in_tree(tree);
        if deadline_changed {
            self.bump_deadline_revision();
        }
    }

    /// 一棵树关闭或隐藏时清理它的指针状态；捕获目标不再接收后续事件。
    pub(crate) fn release_pointer_tree(&mut self, tree: TreeSlot) {
        let deadline_changed = self.pointer.gesture.clear_tree(tree);
        self.pointer.hover.remove(&tree);
        if self
            .pointer
            .capture
            .as_ref()
            .is_some_and(|capture| capture.tree == tree)
        {
            self.pointer.capture = None;
        }
        if self
            .pointer
            .sequence
            .as_ref()
            .is_some_and(|sequence| sequence.tree == tree)
        {
            self.pointer.sequence = None;
        }
        if self
            .pointer
            .last_click
            .as_ref()
            .is_some_and(|click| click.tree == tree)
        {
            self.pointer.last_click = None;
        }
        self.clear_text_press_in_tree(tree);
        self.clear_keyboard_press_in_tree(tree);
        if deadline_changed {
            self.bump_deadline_revision();
        }
    }

    /// 清除指定树上未完成的键盘 Space 按压瞬态（失焦、Escape、隐藏或关闭时调用）。
    pub(crate) fn clear_keyboard_press_in_tree(&mut self, tree: TreeSlot) {
        if self.pointer.keyboard_press.is_some_and(|press| {
            press.tree == tree
                || !self.element_is_current(press.element, press.node)
                || self.tree_for_element(press.element) == Some(tree)
        }) {
            self.pointer.keyboard_press = None;
        }
    }

    /// 树失焦、隐藏或关闭时丢弃它的文本拖选/多击提示。
    fn clear_text_press_in_tree(&mut self, tree: TreeSlot) {
        if self.pointer.text_press.is_some_and(|press| {
            !self.element_is_current(press.element, press.node)
                || self.tree_for_element(press.element) == Some(tree)
        }) {
            self.pointer.text_press = None;
        }
    }

    /// 当前是否有指针正在派发；捕获能力只在按键序列内可用。
    pub(crate) fn pointer_is_active(&self) -> bool {
        self.pointer.active.is_some()
    }

    /// 若当前按压序列命中（或位于其子树内）`element` 且与 `pointer_id` 匹配（`Some` 时要求严格相等），
    /// 返回 `(click_count, pointer_id)`；序列已被 `PointerDown` 抑制时 `click_count` 降为 `1`。
    pub(crate) fn sequence_for_element(
        &self,
        element: usize,
        pointer_id: Option<u32>,
    ) -> Option<(u32, u32)> {
        let sequence = self.pointer.sequence.as_ref()?;
        if pointer_id.is_some_and(|pid| sequence.pointer_id != pid) {
            return None;
        }
        if sequence.element == element || self.element_path(sequence.element).contains(&element) {
            let count = if sequence.suppress_click {
                1
            } else {
                sequence.click_count
            };
            Some((count, sequence.pointer_id))
        } else {
            None
        }
    }

    /// 结算一次捕获能力；目标不在当前按键序列的树内时忽略。
    pub(crate) fn settle_capture_pointer(&mut self, node: NodeId) -> bool {
        let Some(active) = self.pointer.active.as_ref() else {
            return false;
        };
        // 捕获只允许主/归属指针在按下或移动序列内建立，且不得覆盖其它指针持有的有效捕获。
        if !active.primary
            || !matches!(active.kind, PointerEventKind::Down | PointerEventKind::Move)
            || self.pointer.capture.as_ref().is_some_and(|c| {
                c.pointer_id != active.id
                    && self.element_is_current(c.element, c.node)
                    && !self.element_effectively_disabled(c.element)
                    && !self.element_is_inert_for_pointer(c.element)
            })
        {
            return false;
        }
        let Some(element) = self.element_slot(node) else {
            return false;
        };
        if !self.element_is_current(element, node)
            || self.element_effectively_disabled(element)
            || self.tree_for_element(element) != Some(active.tree)
        {
            return false;
        }
        let level = active.hit_path.level(node).copied();
        let rect = level.map_or(active.rect, HitLevel::rect);
        let local_position = local_point(active.position, rect, level);
        self.pointer.capture = Some(PointerCapture {
            pointer_id: active.id,
            node,
            element,
            tree: active.tree,
            rect,
            level,
            pointer_type: active.pointer_type,
            primary: active.primary,
            position: active.position,
            local_position,
            buttons: active.buttons,
            pressure: active.pressure,
            modifiers: active.modifiers,
        });
        true
    }

    /// 释放指定节点的捕获；指针事件内仅允许当前归属指针释放，返回捕获记录以便派发 `lostpointercapture`。
    pub(crate) fn settle_release_pointer(&mut self, node: NodeId) -> Option<PointerCapture> {
        let active_id = self.pointer.active.as_ref().map(|active| active.id);
        self.pointer
            .capture
            .take_if(|c| c.node == node && active_id.is_none_or(|id| id == c.pointer_id))
    }
}

impl Runtime {
    /// 设置 click 合成阈值；宿主在启动时用系统双击设置换算。
    pub fn set_pointer_settings(&mut self, settings: PointerSettings) {
        self.state.borrow_mut().pointer.settings = settings;
    }

    /// 当前 click 合成阈值。
    pub fn pointer_settings(&self) -> PointerSettings {
        self.state.borrow().pointer.settings
    }

    /// 当前因按住 Space 处于键盘按压态的原生按钮节点（供宿主并入 `:active` 路径）。
    pub fn keyboard_pressed_node(&self, window: Option<WindowCtx>) -> Option<NodeId> {
        let state = self.state.borrow();
        let tree = match window {
            Some(window) => {
                if window.runtime != state.id || !state.window_live_in_tree(window) {
                    return None;
                }
                TreeSlot::Window(window.key)
            }
            None => TreeSlot::Root,
        };
        let press = state.pointer.keyboard_press?;
        if press.tree != tree
            || !state.element_is_current(press.element, press.node)
            || state.element_activation_blocked(press.element)
        {
            return None;
        }
        Some(press.node)
    }

    /// 手势占用一次按压序列后抑制抬起时的 click 合成。
    ///
    /// 序列按指针身份匹配；非主指针没有 click 序列时什么也不做。
    pub(crate) fn suppress_pointer_click_sequence(&mut self, pointer_id: u32) {
        with_state(|state| {
            if let Some(sequence) = state.pointer.sequence.as_mut()
                && sequence.pointer_id == pointer_id
            {
                sequence.suppress_click = true;
            }
            // 手势占用的交互不能成为下一次 click 的双击前序。
            state.pointer.last_click = None;
        });
    }

    /// 抑制指定树当前按压序列的 click 合成。
    ///
    /// 多指手势由会话的第一根指针拥有 click 序列；第二根手指加入时按树
    /// 找到它，不误伤其它窗口里的按压序列。
    pub(crate) fn suppress_pointer_click_sequence_in_tree(&mut self, tree: TreeSlot) {
        with_state(|state| {
            if let Some(sequence) = state.pointer.sequence.as_mut()
                && sequence.tree == tree
            {
                sequence.suppress_click = true;
            }
            state.pointer.last_click = None;
        });
    }

    /// 派发一次指针输入；返回本 turn 的报告。
    ///
    /// 命中路径由宿主从已提交场景计算。down/move/up/cancel 走
    /// capture/target/bubble，enter/leave 只在该元素上运行；指针捕获的目标
    /// 接收同 id 的后续 move/up/cancel。按下与松开落在同一 click 目标时
    /// 在 up 之后合成 click，计数达到 2 时照常派发 `on:dblclick`。
    ///
    /// # Errors
    ///
    /// 在事件/交付处理器内调用返回 [`DispatchError::Reentrant`]；输入属于
    /// 已关闭、隐藏或待决关闭的窗口时返回 [`DispatchError::TargetClosed`]。
    pub fn dispatch_pointer(&mut self, input: PointerInput) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        self.dispatch_pointer_now(input)
    }

    /// 派发一次滚轮输入；宿主在未消费且未跳过默认时应用滚动默认动作。
    ///
    /// # Errors
    ///
    /// 与 [`Runtime::dispatch_pointer`] 相同。
    pub fn dispatch_wheel(&mut self, input: WheelInput) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        self.dispatch_wheel_now(input)
    }

    /// 清除 headless 根树的指针捕获、hover 与按压序列；返回是否清除了状态。
    ///
    /// 若存在已捕获元素，同时向其派发 `on:lostpointercapture`。
    pub fn release_pointer_capture(&mut self) -> bool {
        let (released, lost) = {
            let mut state = self.state.borrow_mut();
            let released = state.pointer.capture.is_some()
                || state.pointer.sequence.is_some()
                || state.pointer.hover.contains_key(&TreeSlot::Root);
            let lost = state
                .pointer
                .capture
                .as_ref()
                .is_some_and(|c| c.tree == TreeSlot::Root)
                .then(|| state.pointer.capture.take())
                .flatten();
            state.release_pointer_tree(TreeSlot::Root);
            (released, lost)
        };
        if let Some(capture) = lost {
            let _ = self.dispatch_lost_pointer_capture_turn(capture);
        }
        released
    }

    /// 清除指定窗口的指针捕获、hover 与按压序列。
    ///
    /// 已经隐藏的窗口仍可清理（宿主在隐藏或失焦后调用）；若存在已捕获元素，
    /// 同步向其派发 `on:lostpointercapture`。
    ///
    /// # Errors
    ///
    /// 窗口属于另一个 runtime 或不再存活时返回对应 [`WindowError`]。
    pub fn release_pointer_capture_of(
        &mut self,
        window: crate::window::WindowCtx,
    ) -> Result<(), crate::window::WindowError> {
        let tree = TreeSlot::Window(window.key());
        let lost = {
            let mut state = self.state.borrow_mut();
            if window.runtime != state.id {
                return Err(crate::window::WindowError::WrongRuntime);
            }
            if !state.window_live_in_tree(window) {
                return Err(crate::window::WindowError::Stale);
            }
            let lost = state
                .pointer
                .capture
                .as_ref()
                .is_some_and(|c| c.tree == tree)
                .then(|| state.pointer.capture.take())
                .flatten();
            state.release_pointer_capture_tree(tree);
            lost
        };
        if let Some(capture) = lost {
            let _ = self.dispatch_lost_pointer_capture_turn(capture);
        }
        Ok(())
    }

    /// 在完整 turn 生命周期中向原捕获元素派发 `on:lostpointercapture`，
    /// 负责 `begin_turn`、响应式提交、排队意图与 `TurnReport::changed` 汇总。
    pub(super) fn dispatch_lost_pointer_capture_turn(
        &mut self,
        capture: PointerCapture,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let tree = Some(capture.tree);
            let frames = CommittedFrameBaseline::capture();
            let writes_before = with_state(State::write_witness);
            let mut report = TurnReport::default();
            let _phase = self.enter_event_phase();
            self.fire_lost_pointer_capture(capture, &mut report)?;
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

    /// 指定窗口当前的指针捕获目标；没有捕获、窗口已不再存活或捕获属于
    /// 另一棵树时返回 `None`。
    ///
    /// 宿主在捕获期间用捕获目标解析光标，因此指针离开目标矩形后仍保持同一
    /// 语义；窗口失焦、隐藏、关闭或显式释放时运行时已经清理捕获，本查询
    /// 只读取状态，不改变捕获。
    pub fn pointer_capture_of(&self, window: crate::window::WindowCtx) -> Option<NodeId> {
        let state = self.state.borrow();
        if window.runtime != state.id || !state.window_live_in_tree(window) {
            return None;
        }
        let capture = state.pointer.capture.as_ref()?;
        (capture.tree == TreeSlot::Window(window.key())).then_some(capture.node)
    }

    fn dispatch_pointer_now(&mut self, input: PointerInput) -> Result<TurnReport, DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            if let Some(window) = input.window()
                && !self.state.borrow().intent_window_usable(window)
            {
                return Err(DispatchError::TargetClosed);
            }
            let position = input.position();
            let hit_element = input
                .hit_path()
                .and_then(HitPath::target)
                .and_then(|node| with_state(|state| state.element_for_node(node).ok()));
            let hit_node =
                hit_element.map(|element| with_state(|state| state.elements[element].id));
            let tree = hit_element
                .and_then(|element| with_state(|state| state.tree_for_element(element)))
                .or_else(|| {
                    input.window().and_then(|target| {
                        self.state
                            .borrow()
                            .window_ctx_for_target(target)
                            .map(|window| TreeSlot::Window(window.key()))
                    })
                })
                .unwrap_or(TreeSlot::Root);
            let disabled_or_inert = hit_element.is_some_and(|element| {
                with_state(|state| {
                    state.element_effectively_disabled(element)
                        || state.element_is_inert_for_pointer(element)
                })
            });
            // 指针交互整次不进入禁用或惰性子树：down/move/up/cancel 都不派发，hover
            // 路径按空处理，保证禁用元素仍会收到离开事件。
            let target_element = hit_element.filter(|_| !disabled_or_inert);
            let kind = input.kind();
            // 捕获只匹配同一指针，同时记录同树是否存在其他指针的有效捕获以冻结 hover。
            let (capture, tree_captured) = with_state(|state| {
                let Some(c) = state.pointer.capture.as_ref().filter(|c| {
                    state.element_is_current(c.element, c.node)
                        && !state.element_effectively_disabled(c.element)
                        && !state.element_is_inert_for_pointer(c.element)
                }) else {
                    return (None, false);
                };
                let owned = (c.pointer_id == input.pointer_id())
                    .then_some((c.element, c.node, c.rect, c.level));
                (owned, c.tree == tree)
            });
            let stale_capture = if capture.is_none()
                && with_state(|state| {
                    state
                        .pointer
                        .capture
                        .as_ref()
                        .is_some_and(|capture| capture.pointer_id == input.pointer_id())
                }) {
                with_state(|state| state.pointer.capture.take())
            } else {
                None
            };

            with_state(|state| {
                let hit_path = input.hit_path().cloned().unwrap_or_default();
                let rect = hit_path
                    .target_rect()
                    .unwrap_or_else(|| origin_rect(position));
                state.pointer.active = Some(ActivePointer {
                    id: input.pointer_id(),
                    kind,
                    tree,
                    rect,
                    hit_path,
                    pointer_type: input.pointer_type(),
                    primary: input.primary(),
                    position,
                    buttons: input.buttons(),
                    pressure: input.pressure(),
                    modifiers: input.modifiers(),
                });
                if let Some(cap) = state.pointer.capture.as_mut()
                    && cap.pointer_id == input.pointer_id()
                {
                    cap.position = position;
                    cap.local_position = local_point(position, cap.rect, cap.level);
                    cap.buttons = input.buttons();
                    cap.pressure = input.pressure();
                    cap.modifiers = input.modifiers();
                }
            });
            let _active = ActivePointerGuard;

            let writes_before = with_state(State::write_witness);
            // 拖选会提交 selection 的树 revision；turn 开始时的已提交影子
            // 是 changed/reveal 的比较基线。
            let frames = CommittedFrameBaseline::capture();
            let mut text_drag = false;
            let mut report = TurnReport::default();
            let _phase = self.enter_event_phase();
            // 本 turn 全部分支共用入口采样；手势时长与多击计数都读它。
            let now = with_state(|state| state.runtime_now());
            let now_ms = now.as_millis() as u64;
            if let Some(lost) = stale_capture {
                let _ = self.fire_lost_pointer_capture(lost, &mut report);
            }
            // 手势识别只看按下时的目标与之后同一次交互的采样；pointerdown
            // 之外的类别由会话保存几何。tap 延后到 pointerup 路由之后派发。
            let gesture_node = (kind == PointerEventKind::Down)
                .then_some(hit_node)
                .flatten()
                .filter(|_| target_element.is_some());
            let mut gesture_outcome = self.observe_pointer_gesture(
                tree,
                gesture_node,
                input.hit_path(),
                &input,
                now,
                &mut report,
            )?;

            // hover 只在非捕获时更新；捕获期间边界事件冻结在捕获目标上。
            if capture.is_none()
                && !tree_captured
                && (input.primary() || kind == PointerEventKind::Leave)
                && matches!(
                    kind,
                    PointerEventKind::Down
                        | PointerEventKind::Move
                        | PointerEventKind::Up
                        | PointerEventKind::Enter
                        | PointerEventKind::Leave
                )
            {
                let hover_target = if kind == PointerEventKind::Leave {
                    None
                } else {
                    target_element
                };
                self.update_pointer_hover(tree, hover_target, &input, now_ms, &mut report)?;
            }

            match kind {
                PointerEventKind::Enter
                | PointerEventKind::Leave
                | PointerEventKind::LostCapture => {}
                PointerEventKind::Down => {
                    if input.primary() {
                        with_state(|state| state.set_focus_visible_in(tree, false));
                    }
                    // 仅取代同一指针（或无归属）的旧文本拖选提示，避免并发第二触点打断第一指针拖选。
                    with_state(|state| state.pointer.clear_text_press_for(input.pointer_id()));
                    if let (Some(node), Some(element)) = (hit_node, target_element) {
                        // 新的按下序列只取代同一指针的旧序列与捕获；并发的
                        // 第二个触点保留第一个指针的捕获与 click 合成状态。
                        let same_sequence =
                            with_state(|state| {
                                state.pointer.sequence.as_ref().is_some_and(|sequence| {
                                    sequence.pointer_id == input.pointer_id()
                                })
                            });
                        let replaced_capture = with_state(|state| {
                            if same_sequence {
                                state.pointer.sequence = None;
                                state.pointer.capture.take()
                            } else {
                                None
                            }
                        });
                        if let Some(lost) = replaced_capture {
                            let _ = self.fire_lost_pointer_capture(lost, &mut report);
                        }
                        let click_target = with_state(|state| state.closest_click_target(node))
                            .ok()
                            .flatten()
                            .map(|target| with_state(|state| state.elements[target].id));
                        let dblclick_target =
                            with_state(|state| state.closest_dblclick_target(element))
                                .map(|target| with_state(|state| state.elements[target].id));
                        let primary_click = input.primary() && is_primary_click_input(&input);
                        if primary_click
                            && (same_sequence
                                || with_state(|state| state.pointer.sequence.is_none()))
                        {
                            let count_node = click_target.or(dblclick_target).unwrap_or(node);
                            let click_count = self.next_pointer_click_count(
                                count_node,
                                tree,
                                input.position(),
                                input.pointer_type(),
                                now,
                            );
                            with_state(|state| {
                                state.pointer.sequence = Some(PointerSequence {
                                    pointer_id: input.pointer_id(),
                                    hit: node,
                                    element,
                                    tree,
                                    click_target,
                                    dblclick_target,
                                    click_count,
                                    suppress_click: false,
                                });
                            });
                        } else if input.primary() && !is_primary_click_input(&input) {
                            // 右键/中键按下打断主键连击链，防止「左-右-左」误判为双击。
                            with_state(|state| state.pointer.last_click = None);
                        }
                        let mut event =
                            pointer_event(&input, node, geometry(&input).1, None, now_ms);
                        self.route_pointer(
                            element,
                            EventKind::PointerDownCapture,
                            EventKind::PointerDown,
                            EventKind::PointerDownBubble,
                            &mut event,
                            &mut report,
                        )?;
                        let suppressed =
                            event.is_consumed() || event.prevents_default() || !report.is_ok();
                        if suppressed {
                            with_state(|state| match state.pointer.sequence.as_mut() {
                                Some(seq) if seq.pointer_id == input.pointer_id() => {
                                    seq.suppress_click = true;
                                    state.pointer.last_click = None;
                                }
                                None if primary_click => state.pointer.last_click = None,
                                None | Some(_) => {}
                            });
                        }
                    } else if input.primary() {
                        // 点击空白区域打断连击链。
                        with_state(|state| state.pointer.last_click = None);
                    }
                }
                PointerEventKind::Move => {
                    if let Some(element) = capture.map(|capture| capture.0).or(target_element) {
                        let (rect, node, level) = match capture {
                            Some((_, node, rect, level)) => (rect, node, level),
                            None => {
                                let node = with_state(|state| state.elements[element].id);
                                (geometry(&input).1, node, None)
                            }
                        };
                        let mut event = pointer_event(&input, node, rect, level, now_ms);
                        self.route_pointer(
                            element,
                            EventKind::PointerMoveCapture,
                            EventKind::PointerMove,
                            EventKind::PointerMoveBubble,
                            &mut event,
                            &mut report,
                        )?;
                        report.extend_outcome(event.is_consumed(), event.prevents_default());
                        if !event.prevents_default() && report.is_ok() {
                            text_drag |= self.extend_text_drag(&input);
                        }
                    } else if report.is_ok() {
                        // 指针离开元素/窗口后仍由捕获或宿主提示维持拖选。
                        text_drag |= self.extend_text_drag(&input);
                    }
                }
                PointerEventKind::Up | PointerEventKind::Cancel => {
                    let up_click = hit_element.and_then(|element| {
                        let node = with_state(|state| state.elements[element].id);
                        with_state(|state| state.closest_click_target(node))
                            .ok()
                            .flatten()
                            .map(|target| with_state(|state| state.elements[target].id))
                    });
                    let up_dblclick = hit_element.and_then(|element| {
                        with_state(|state| state.closest_dblclick_target(element))
                            .map(|target| with_state(|state| state.elements[target].id))
                    });
                    let route_target = capture.map(|capture| capture.0).or(target_element);
                    let mut suppressed = false;
                    if let Some(element) = route_target {
                        let (rect, node, level) = match capture {
                            Some((_, node, rect, level)) => (rect, node, level),
                            None => {
                                let node = with_state(|state| state.elements[element].id);
                                (geometry(&input).1, node, None)
                            }
                        };
                        let mut event = pointer_event(&input, node, rect, level, now_ms);
                        let (capture_kind, target_kind, bubble_kind) =
                            if kind == PointerEventKind::Up {
                                (
                                    EventKind::PointerUpCapture,
                                    EventKind::PointerUp,
                                    EventKind::PointerUpBubble,
                                )
                            } else {
                                (
                                    EventKind::PointerCancelCapture,
                                    EventKind::PointerCancel,
                                    EventKind::PointerCancelBubble,
                                )
                            };
                        self.route_pointer(
                            element,
                            capture_kind,
                            target_kind,
                            bubble_kind,
                            &mut event,
                            &mut report,
                        )?;
                        report.extend_outcome(event.is_consumed(), event.prevents_default());
                        suppressed = event.is_consumed() || event.prevents_default();
                    }
                    // tap 是 pointerup 的 click 等价物：先运行 pointerup，
                    // 再由 tap 处理器决定是否抑制同一次交互的 click。
                    if kind == PointerEventKind::Up
                        && report.is_ok()
                        && let Some(tap) = gesture_outcome.tap.take()
                    {
                        suppressed |= self.dispatch_gesture_emit(tree, tap, &mut report)?;
                    }
                    suppressed |= gesture_outcome.suppress_click;
                    let released_capture = with_state(|state| {
                        if state
                            .pointer
                            .capture
                            .as_ref()
                            .is_some_and(|capture| capture.pointer_id == input.pointer_id())
                        {
                            state.pointer.capture.take()
                        } else {
                            None
                        }
                    });
                    if let Some(lost) = released_capture {
                        let _ = self.fire_lost_pointer_capture(lost, &mut report);
                    }
                    if kind == PointerEventKind::Up {
                        self.synthesize_pointer_click(
                            &input,
                            hit_element,
                            up_click,
                            up_dblclick,
                            suppressed,
                            &mut report,
                        )?;
                    } else {
                        with_state(|state| {
                            if state
                                .pointer
                                .sequence
                                .as_ref()
                                .is_some_and(|sequence| sequence.pointer_id == input.pointer_id())
                            {
                                state.pointer.sequence = None;
                                state.pointer.last_click = None;
                            }
                        });
                    }
                }
            }
            with_state(|state| state.phase = Phase::Idle);
            let committed = self.finish_turn_committed(&mut report);
            // 抬起/取消只结束匹配指针的文本交互，避免并发第二触点抬起清掉第一指针的拖选。
            if matches!(kind, PointerEventKind::Up | PointerEventKind::Cancel) {
                with_state(|state| state.pointer.clear_text_press_for(input.pointer_id()));
            }
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(Some(tree));
            if diff.moved || (committed && handler_wrote) {
                report.mark_changed();
            }
            // 拖选的 selection 提交发生在本次 pointer turn 里；宿主据此
            // 显露拖选活动端（内部滚动容器与页面偏移共用 B05 路径）。
            if text_drag {
                report.merge_reveal(diff.reveal);
            }
            Ok(report)
        })
    }

    fn dispatch_wheel_now(&mut self, input: WheelInput) -> Result<TurnReport, DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            let hit_element = input
                .hit_path()
                .and_then(HitPath::target)
                .and_then(|node| with_state(|state| state.element_for_node(node).ok()));
            let disabled_or_inert = hit_element.is_some_and(|element| {
                with_state(|state| {
                    state.element_effectively_disabled(element)
                        || state.element_is_inert_for_pointer(element)
                })
            });
            // 滚轮没有节点目标时用输入窗口定位树；headless 根回退到 Root。
            let tree = hit_element
                .and_then(|element| with_state(|state| state.tree_for_element(element)))
                .or_else(|| {
                    input.window().and_then(|target| {
                        self.state
                            .borrow()
                            .window_ctx_for_target(target)
                            .map(|window| TreeSlot::Window(window.key()))
                    })
                })
                .unwrap_or(TreeSlot::Root);
            // 模态作用域阻止背景滚动：命中 inert/空白或模态内的任何滚轮都
            // 阻止宿主默认动作。嵌套滚动容器接管内部滚动后由它消费。
            let modal = with_state(|state| state.topmost_pointer_modal_root(tree).is_some());
            let Some(element) = hit_element.filter(|_| !disabled_or_inert) else {
                let mut report = TurnReport::default();
                if modal {
                    report.extend_outcome(true, true);
                }
                return Ok(report);
            };
            let node = with_state(|state| state.elements[element].id);
            let writes_before = with_state(State::write_witness);
            let mut report = TurnReport::default();
            let mut event = wheel_event(&input, node);
            let _phase = self.enter_event_phase();
            let path = with_state(|state| state.element_path(element));
            let mut stopped = false;
            for slot in &path {
                if self
                    .run_wheel_event(*slot, EventKind::WheelCapture, &mut event, &mut report)?
                    .unwrap_or(false)
                {
                    stopped = true;
                    break;
                }
            }
            if !stopped
                && let Some(slot) = with_state(|state| {
                    path.iter()
                        .rev()
                        .copied()
                        .find(|slot| state.has_event(*slot, EventKind::Wheel))
                })
                && self
                    .run_wheel_event(slot, EventKind::Wheel, &mut event, &mut report)?
                    .unwrap_or(false)
            {
                stopped = true;
            }
            if !stopped {
                for slot in path.iter().rev().skip(1) {
                    if self
                        .run_wheel_event(*slot, EventKind::WheelBubble, &mut event, &mut report)?
                        .unwrap_or(false)
                    {
                        break;
                    }
                }
            }
            report.extend_outcome(event.is_consumed(), event.prevents_default());
            if modal {
                report.extend_outcome(false, true);
            }
            with_state(|state| state.phase = Phase::Idle);
            let committed = self.finish_turn_committed(&mut report);
            let handler_wrote = with_state(State::write_witness) != writes_before;
            if committed && handler_wrote {
                report.mark_changed();
            }
            Ok(report)
        })
    }

    /// 释放指针捕获后在原捕获元素上派发 `on:lostpointercapture`。
    pub(super) fn fire_lost_pointer_capture(
        &mut self,
        capture: PointerCapture,
        report: &mut TurnReport,
    ) -> Result<(), DispatchError> {
        if !with_state(|state| state.element_is_current(capture.element, capture.node)) {
            return Ok(());
        }
        let now_ms = with_state(|state| state.runtime_now().as_millis() as u64);
        let mut event = PointerEvent::new(
            PointerEventKind::LostCapture,
            capture.node,
            capture.position,
            capture.local_position,
            capture.rect,
            HitPath::default(),
            capture.pointer_id,
            capture.pointer_type,
            capture.primary,
            None,
            capture.buttons,
            capture.pressure,
            capture.modifiers,
        )
        .with_timestamp_ms(now_ms);
        let _ = self.run_boundary_event(
            capture.element,
            EventKind::LostPointerCapture,
            &mut event,
            report,
        )?;
        Ok(())
    }

    /// 更新树的 hover 路径并派发 enter/leave；事件不冒泡。
    fn update_pointer_hover(
        &mut self,
        tree: TreeSlot,
        target: Option<usize>,
        input: &PointerInput,
        now_ms: u64,
        report: &mut TurnReport,
    ) -> Result<(), DispatchError> {
        // 零分配快路径：已挂载节点的父链在生命周期内不可变，因此最深命中 `NodeId`
        // 相同即等价于整条 hover 路径完全相同。
        let unchanged = with_state(|state| {
            let old = state.pointer.hover.get(&tree);
            match target {
                None => old.is_none_or(Vec::is_empty),
                Some(element) => {
                    let id = state.elements[element].id;
                    old.and_then(|ids| ids.first().copied()) == Some(id)
                }
            }
        });
        if unchanged {
            return Ok(());
        }
        let new_ids: Vec<NodeId> = target
            .map(|element| {
                with_state(|state| {
                    state
                        .element_path(element)
                        .iter()
                        .rev()
                        .map(|slot| state.elements[*slot].id)
                        .collect()
                })
            })
            .unwrap_or_default();
        let old_ids =
            with_state(|state| state.pointer.hover.get(&tree).cloned()).unwrap_or_default();
        if old_ids == new_ids {
            return Ok(());
        }
        with_state(|state| {
            state.pointer.hover.insert(tree, new_ids.clone());
        });
        let position = input.position();
        let fallback = input
            .hit_path()
            .and_then(HitPath::target_rect)
            .unwrap_or_else(|| origin_rect(position));
        let path = input.hit_path();
        let rect_for = |node: NodeId| {
            path.and_then(|path| path.level(node))
                .map(|level| level.rect())
                .unwrap_or(fallback)
        };
        // leave 从最深到根；enter 从根到最深。只运行该元素自己的处理器。
        for node in &old_ids {
            if new_ids.contains(node) {
                continue;
            }
            let Some(element) = with_state(|state| state.element_for_node(*node).ok()) else {
                continue;
            };
            let mut event = boundary_event(
                input,
                PointerEventKind::Leave,
                *node,
                rect_for(*node),
                now_ms,
            );
            if self
                .run_boundary_event(element, EventKind::PointerLeave, &mut event, report)?
                .unwrap_or(false)
            {
                break;
            }
        }
        for node in new_ids.iter().rev() {
            if old_ids.contains(node) {
                continue;
            }
            let Some(element) = with_state(|state| state.element_for_node(*node).ok()) else {
                continue;
            };
            let mut event = boundary_event(
                input,
                PointerEventKind::Enter,
                *node,
                rect_for(*node),
                now_ms,
            );
            if self
                .run_boundary_event(element, EventKind::PointerEnter, &mut event, report)?
                .unwrap_or(false)
            {
                break;
            }
        }
        Ok(())
    }

    /// capture → closest target → bubble；返回是否被消费/错误停止。
    fn route_pointer(
        &mut self,
        hit: usize,
        capture_kind: EventKind,
        target_kind: EventKind,
        bubble_kind: EventKind,
        event: &mut PointerEvent,
        report: &mut TurnReport,
    ) -> Result<(), DispatchError> {
        let path = with_state(|state| state.element_path(hit));
        for element in &path {
            if self
                .run_pointer_event(*element, capture_kind, event, report)?
                .unwrap_or(false)
            {
                return Ok(());
            }
        }
        if let Some(element) = with_state(|state| {
            path.iter()
                .rev()
                .copied()
                .find(|slot| state.has_event(*slot, target_kind))
        }) && self
            .run_pointer_event(element, target_kind, event, report)?
            .unwrap_or(false)
        {
            return Ok(());
        }
        for element in path.iter().rev().skip(1) {
            if self
                .run_pointer_event(*element, bubble_kind, event, report)?
                .unwrap_or(false)
            {
                return Ok(());
            }
        }
        Ok(())
    }

    fn run_pointer_event(
        &mut self,
        element: usize,
        kind: EventKind,
        event: &mut PointerEvent,
        report: &mut TurnReport,
    ) -> Result<Option<bool>, DispatchError> {
        let Some((event_id, slot)) = with_state(|state| state.take_element_event(element, kind))
        else {
            return Ok(None);
        };
        let node = with_state(|state| state.elements[element].id);
        event.set_current_target(node);
        let outcome = invoke_pointer_event(event_id, slot, event);
        let stop = record_handler_stop(outcome, report)
            || event.is_consumed()
            || self.turn_budget_exceeded();
        Ok(Some(stop))
    }

    /// enter/leave 的单一处理器：consume 不阻断其它元素的边界事件，
    /// 只有错误、panic 与预算超限停止本趟边界派发。
    fn run_boundary_event(
        &mut self,
        element: usize,
        kind: EventKind,
        event: &mut PointerEvent,
        report: &mut TurnReport,
    ) -> Result<Option<bool>, DispatchError> {
        let Some((event_id, slot)) = with_state(|state| state.take_element_event(element, kind))
        else {
            return Ok(None);
        };
        let node = with_state(|state| state.elements[element].id);
        event.set_current_target(node);
        let outcome = invoke_pointer_event(event_id, slot, event);
        Ok(Some(
            record_handler_stop(outcome, report) || self.turn_budget_exceeded(),
        ))
    }

    fn run_wheel_event(
        &mut self,
        element: usize,
        kind: EventKind,
        event: &mut WheelEvent,
        report: &mut TurnReport,
    ) -> Result<Option<bool>, DispatchError> {
        let Some((event_id, slot)) = with_state(|state| state.take_element_event(element, kind))
        else {
            return Ok(None);
        };
        let node = with_state(|state| state.elements[element].id);
        event.set_current_target(node);
        let outcome = invoke_wheel_event(event_id, slot, event);
        let stop = record_handler_stop(outcome, report)
            || event.is_consumed()
            || self.turn_budget_exceeded();
        Ok(Some(stop))
    }

    /// 松开后合成 click/dblclick；计数与目标在同一序列内匹配才派发。
    ///
    /// 文本输入即使没有 click/dblclick 处理器也会在抬起时合成点击：多击
    /// 选择走同一条 click 路由，双击处理器仍可消费事件阻止选择。
    fn synthesize_pointer_click(
        &mut self,
        input: &PointerInput,
        up_element: Option<usize>,
        up_click: Option<NodeId>,
        up_dblclick: Option<NodeId>,
        suppressed: bool,
        report: &mut TurnReport,
    ) -> Result<(), DispatchError> {
        let primary = is_primary_click_input(input);
        let Some(sequence) = with_state(|state| {
            state
                .pointer
                .sequence
                .take_if(|seq| seq.pointer_id == input.pointer_id())
        }) else {
            return Ok(());
        };
        // 本次按下发生了文本拖选时，释放不再延续连击链，避免拖选后紧接着单击误触发双击。
        let text_dragged = with_state(|state| {
            state.pointer.text_press.is_some_and(|press| {
                press.pointer_id.is_none_or(|id| id == input.pointer_id()) && press.dragged
            })
        });
        if text_dragged {
            with_state(|state| state.pointer.last_click = None);
        }
        if !primary || sequence.suppress_click || suppressed || !report.is_ok() {
            // 被消费或抑制的释放不能保留连击基线，防止下一次独立单击误升格为双击。
            with_state(|state| state.pointer.last_click = None);
            return Ok(());
        }
        let (target, fallback_dbl) = match sequence.click_target {
            Some(click) if up_click == Some(click) => (Some(click), false),
            None => match (sequence.dblclick_target, up_dblclick) {
                (Some(down), Some(up)) if down == up => (Some(down), true),
                _ => (None, false),
            },
            _ => (None, false),
        };
        // 多击选择的目标：释放仍落在按下元素上，且按下保存了文本提示。
        // 提示按指针身份校验，第二个触点不会借用第一根手指的多击区间。
        let text = with_state(|state| {
            let press = state.pointer.text_press?;
            if press.pointer_id.is_some_and(|id| id != input.pointer_id()) {
                return None;
            }
            let released = up_element?;
            state
                .element_path(released)
                .contains(&press.element)
                .then_some(press.node)
        });
        let Some(_count_node) = target.or(text) else {
            with_state(|state| state.pointer.last_click = None);
            return Ok(());
        };
        let count = sequence.click_count.min(u32::from(u8::MAX)) as u8;
        // 只有 dblclick 目标的元素在单击时没有可激活对象；第一次按下不派发。
        if fallback_dbl && count < 2 {
            return Ok(());
        }
        // 没有 click 目标时只有多击文本选择需要一次 click 路由（供 dblclick 拦截或兜底）。
        if target.is_none() && count < 2 {
            return Ok(());
        }
        if !with_state(|state| state.element_is_current(sequence.element, sequence.hit)) {
            return Ok(());
        }
        let intent = Intent::click_detailed(
            sequence.hit,
            Some(input.position()),
            Some(MouseButton::Primary),
            count,
            Some(input.pointer_type()),
            input.modifiers(),
        );
        match self.dispatch_intent(intent) {
            Ok(nested) => report.absorb(nested),
            Err(
                DispatchError::UnknownNode(_)
                | DispatchError::StaleNode(_)
                | DispatchError::Hidden(_)
                | DispatchError::Suspended(_)
                | DispatchError::TargetClosed
                | DispatchError::Rejected { .. }
                | DispatchError::WrongKind { .. },
            ) => {}
            Err(error) => return Err(error),
        }
        Ok(())
    }

    fn next_pointer_click_count(
        &self,
        node: NodeId,
        tree: TreeSlot,
        position: Point,
        pointer_type: PointerType,
        now: Duration,
    ) -> u32 {
        let settings = with_state(|state| state.pointer_settings());
        let count = with_state(|state| match state.pointer.last_click.as_ref() {
            Some(last)
                if last.node == node
                    && last.tree == tree
                    && last.pointer_type == pointer_type
                    && now.saturating_sub(last.at) <= settings.double_click_time()
                    && within_double_click_box(
                        last.position,
                        position,
                        settings.double_click_distance(),
                    ) =>
            {
                last.count.checked_add(1).unwrap_or(1)
            }
            _ => 1,
        });
        with_state(|state| {
            state.pointer.last_click = Some(LastClick {
                at: now,
                position,
                count,
                node,
                tree,
                pointer_type,
            });
        });
        count
    }
}
