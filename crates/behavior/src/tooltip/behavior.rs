//! tooltip / hover card 行为定义与公开状态。

use std::time::Duration;

use crate::kernel::{Behavior, ChangeReason, Command, TimerCommand, TimerId, Transition};
use crate::popup::{
    DismissReason, FocusRestore, PopupChange, PopupConfig, PopupEvent, PopupId, PopupPhase,
    PopupStack,
};

use super::config::TooltipConfig;
use super::event::TooltipEvent;

type TooltipTransition<T> = Transition<TooltipState<T>, Command<T>, TooltipEvent>;

/// 打开延迟计时器；与关闭宽限使用不同标识，两者互不覆盖。
const OPEN_TIMER: TimerId = TimerId::new(1);
/// 关闭宽限计时器。
const CLOSE_TIMER: TimerId = TimerId::new(2);

/// 一次 event 产生的应用命令与计时器命令。
struct Emit<T> {
    commands: Vec<Command<T>>,
    timers: Vec<TimerCommand<TooltipEvent>>,
}

impl<T> Emit<T> {
    fn new() -> Self {
        Self {
            commands: Vec::new(),
            timers: Vec::new(),
        }
    }

    fn cancel_open(&mut self) {
        self.timers.push(TimerCommand::Cancel { id: OPEN_TIMER });
    }

    fn cancel_close(&mut self) {
        self.timers.push(TimerCommand::Cancel { id: CLOSE_TIMER });
    }

    fn open_delay(&mut self, after: Duration) {
        self.timers.push(TimerCommand::Set {
            id: OPEN_TIMER,
            after,
            event: TooltipEvent::OpenDelayElapsed,
        });
    }

    fn close_delay(&mut self, after: Duration) {
        self.timers.push(TimerCommand::Set {
            id: CLOSE_TIMER,
            after,
            event: TooltipEvent::CloseDelayElapsed,
        });
    }
}

/// 一个 tooltip / hover card 实例的可观察状态。
///
/// 状态内嵌一个只注册了一个根项的 [`PopupStack`]；打开、关闭、阶段与
/// dismiss 原因都由该栈拥有，行为只把悬停/焦点生命周期翻译成栈事件与计时器
/// 命令。`phase()` 与 popup 的阶段一致；`is_pending_open()` 与
/// `pending_close_reason()` 暴露延迟窗口。
///
/// 未知输入是静默无操作：状态只在计时器或保持来源变化时替换。
#[derive(Clone, Debug, PartialEq)]
pub struct TooltipState<T> {
    popup: PopupStack<T>,
    id: PopupId,
    config: TooltipConfig<T>,
    pending_open: bool,
    pending_close: Option<DismissReason>,
    pointer_on_anchor: bool,
    pointer_in_content: bool,
    focus_on_anchor: bool,
    focus_in_content: bool,
    last_close: Option<ChangeReason>,
    /// 最新锚点可见性事实；与 popup 内部的重新打开前置条件保持同步。
    anchor_visible: Option<bool>,
}

impl<T: Clone> TooltipState<T> {
    /// overlay 内容的命令目标。
    pub fn content(&self) -> &T {
        self.config.content()
    }

    /// trigger/锚点身份。
    pub fn anchor(&self) -> &T {
        self.config.anchor()
    }

    /// 当前 popup 阶段；tooltip 永远注册在它自己的栈里。
    pub fn phase(&self) -> PopupPhase {
        self.popup.state(self.id).unwrap_or(PopupPhase::Closed)
    }

    /// 浮层是否逻辑打开（`Opening` 或 `Open`）。
    pub fn is_open(&self) -> bool {
        self.phase().is_open()
    }

    /// 是否处于打开延迟窗口。
    pub const fn is_pending_open(&self) -> bool {
        self.pending_open
    }

    /// 待关闭宽限的原因；没有待关闭时为 `None`。
    ///
    /// 公开的原因与提交关闭时报告的原因同源：内部按 [`DismissReason`] 记录
    /// 关闭分类，这里映射到共享词表。
    pub fn pending_close_reason(&self) -> Option<ChangeReason> {
        self.pending_close.map(ChangeReason::from)
    }

    /// 指针是否停在锚点上。
    pub const fn pointer_on_anchor(&self) -> bool {
        self.pointer_on_anchor
    }

    /// 指针是否停在交互内容内。
    pub const fn pointer_in_content(&self) -> bool {
        self.pointer_in_content
    }

    /// 锚点是否持有焦点。
    pub const fn focus_on_anchor(&self) -> bool {
        self.focus_on_anchor
    }

    /// 交互内容是否持有焦点。
    pub const fn focus_in_content(&self) -> bool {
        self.focus_in_content
    }

    /// 最近一次关闭的原因；打开时清空。
    pub const fn last_close(&self) -> Option<ChangeReason> {
        self.last_close
    }

    /// 最新锚点可见性事实；没有收到事实时为 `None`。
    ///
    /// `Some(false)` 期间不安排新的延迟打开；`Some(true)` 只更新重新打开的
    /// 前置条件，不自动打开。
    pub const fn anchor_visible(&self) -> Option<bool> {
        self.anchor_visible
    }

    /// 内容是否可交互。
    pub const fn is_interactive(&self) -> bool {
        self.config.is_interactive()
    }

    /// 是否禁用。
    pub const fn is_disabled(&self) -> bool {
        self.config.is_disabled()
    }

    /// 打开延迟。
    pub const fn open_delay(&self) -> Duration {
        self.config.open_delay()
    }

    /// 关闭宽限。
    pub const fn close_delay(&self) -> Duration {
        self.config.close_delay()
    }

    /// 本实例的 popup 是否逻辑打开。
    fn is_popup_open(&self) -> bool {
        self.popup.is_open(self.id)
    }

    /// 是否存在阻止指针离开关闭的保持来源。
    fn keeps_open(&self) -> bool {
        let pointer =
            self.pointer_on_anchor || (self.config.is_interactive() && self.pointer_in_content);
        let focus = self.focus_on_anchor || (self.config.is_interactive() && self.focus_in_content);
        pointer || focus
    }
}

/// 悬停提示与 hover card 行为。
///
/// 定义持有配置；实例状态由 [`BehaviorHost`](crate::kernel::BehaviorHost) 持有。
/// 行为把悬停与焦点生命周期翻译成 [`PopupEvent`]：打开延迟、关闭宽限与
/// Escape 前的待打开取消都以内核一次性计时器表达，时间只经事件载荷进入。
///
/// 不变量：
///
/// - 打开与关闭命令由 popup 栈发出，`DismissReason` 与优先级规则由栈拥有；
///   指针离开使用 [`DismissReason::PointerLeave`] 并经
///   [`PopupEvent::RequestDismiss`] 提交。
/// - 行为从不发出 `Focus` 命令，也不声明初始焦点：tooltip 只附着于锚点，
///   永远不夺取或困住焦点。focus-only 浮层由组件自己声明焦点作用域。
/// - 锚点几何只来自适配器送入的 [`TooltipEvent::AnchorVisibility`]；行为不
///   读取 `ResolvedPlacement`，也不自行翻转或夹取。
/// - 交互内容（hover card）的指针或焦点进入会取消待关闭；纯 tooltip 忽略
///   内容事件，指针离开锚点即关闭。
///
/// # 示例
///
/// ```rust,ignore
/// let clock = FakeClock::new();
/// let mut host = BehaviorHost::<Command<ElementRef>, _>::new(clock.clone());
/// let key = host.start(TooltipBehavior::tooltip(content_ref, anchor_ref))?;
/// host.dispatch(&key, TooltipEvent::PointerEnterAnchor { now: clock.now() });
/// // 适配器在延迟到期时调用 poll_timers，并把 Open 落到 overlay 的 open 信号。
/// ```
pub struct TooltipBehavior<T> {
    config: TooltipConfig<T>,
}

impl<T> TooltipBehavior<T> {
    /// 用完整配置构造行为。
    pub fn new(config: TooltipConfig<T>) -> Self {
        Self { config }
    }

    /// 纯 tooltip 预设：内容不可交互，指针离开锚点立即关闭。
    pub fn tooltip(content: T, anchor: T) -> Self {
        Self::new(TooltipConfig::new(content, anchor))
    }

    /// hover card 预设：内容可交互，跨间隙关闭使用宽限。
    pub fn hover_card(content: T, anchor: T) -> Self {
        Self::new(TooltipConfig::hover_card(content, anchor))
    }

    /// 行为配置。
    pub const fn config(&self) -> &TooltipConfig<T> {
        &self.config
    }
}

impl<T: Clone + 'static> Behavior for TooltipBehavior<T> {
    type State = TooltipState<T>;
    type Event = TooltipEvent;
    type Command = Command<T>;

    fn initial(&self) -> Self::State {
        let mut popup = PopupStack::new();
        let id = popup
            .register(
                PopupConfig::new(self.config.content.clone())
                    .with_trigger(self.config.anchor.clone())
                    .with_focus_restore(FocusRestore::None)
                    .with_disabled(self.config.disabled)
                    .with_enter_motion(self.config.enter_motion)
                    .with_exit_motion(self.config.exit_motion),
            )
            // 新栈的第一个根项既没有未知父项，也不会耗尽 u64 标识空间。
            .expect("a fresh popup stack always registers one root entry");
        TooltipState {
            popup,
            id,
            config: self.config.clone(),
            pending_open: false,
            pending_close: None,
            pointer_on_anchor: false,
            pointer_in_content: false,
            focus_on_anchor: false,
            focus_in_content: false,
            last_close: None,
            anchor_visible: None,
        }
    }

    fn transition(&self, state: &Self::State, event: Self::Event) -> TooltipTransition<T> {
        match event {
            TooltipEvent::PointerEnterAnchor { .. } => self.pointer_enter_anchor(state),
            TooltipEvent::PointerLeaveAnchor { .. } => self.pointer_leave_anchor(state),
            TooltipEvent::FocusAnchor { .. } => self.focus_anchor(state),
            TooltipEvent::BlurAnchor { .. } => self.blur_anchor(state),
            TooltipEvent::PointerEnterContent { .. } => self.pointer_enter_content(state),
            TooltipEvent::PointerLeaveContent { .. } => self.pointer_leave_content(state),
            TooltipEvent::FocusContent { .. } => self.focus_content(state),
            TooltipEvent::BlurContent { .. } => self.blur_content(state),
            TooltipEvent::Escape => Self::escape(state),
            TooltipEvent::OutsidePress { hit_inside } => Self::outside_press(state, hit_inside),
            TooltipEvent::AnchorVisibility { visible } => Self::anchor_visibility(state, visible),
            TooltipEvent::AnchorLost => Self::forced_close(state, Forced::AnchorLost),
            TooltipEvent::TriggerUnmounted => Self::forced_close(state, Forced::TriggerUnmounted),
            TooltipEvent::EnterFinished => {
                Self::forward(state, PopupEvent::EnterFinished { id: state.id })
            }
            TooltipEvent::ExitFinished => {
                Self::forward(state, PopupEvent::ExitFinished { id: state.id })
            }
            TooltipEvent::SetDisabled { disabled } => Self::set_disabled(state, disabled),
            TooltipEvent::WindowHidden => Self::forced_close(state, Forced::WindowHidden),
            TooltipEvent::WindowClosed => Self::forced_close(state, Forced::WindowClosed),
            TooltipEvent::OpenDelayElapsed => Self::open_delay_elapsed(state),
            TooltipEvent::CloseDelayElapsed => Self::close_delay_elapsed(state),
        }
    }
}

impl<T: Clone> TooltipBehavior<T> {
    fn pointer_enter_anchor(&self, state: &TooltipState<T>) -> TooltipTransition<T> {
        if state.pointer_on_anchor {
            return Transition::stay();
        }
        let mut next = state.clone();
        let mut emit = Emit::new();
        next.pointer_on_anchor = true;
        cancel_close(&mut next, &mut emit);
        arm_open(&mut next, &mut emit);
        finish(state, next, emit)
    }

    fn pointer_leave_anchor(&self, state: &TooltipState<T>) -> TooltipTransition<T> {
        if !state.pointer_on_anchor {
            return Transition::stay();
        }
        let mut next = state.clone();
        let mut emit = Emit::new();
        next.pointer_on_anchor = false;
        if next.pending_open && !next.focus_on_anchor {
            next.pending_open = false;
            emit.cancel_open();
        }
        if next.is_popup_open() {
            if next.keeps_open() {
                cancel_close(&mut next, &mut emit);
            } else {
                schedule_close(&mut next, &mut emit, DismissReason::PointerLeave);
            }
        }
        finish(state, next, emit)
    }

    fn focus_anchor(&self, state: &TooltipState<T>) -> TooltipTransition<T> {
        if !state.config.opens_on_focus() || state.focus_on_anchor {
            return Transition::stay();
        }
        let mut next = state.clone();
        let mut emit = Emit::new();
        next.focus_on_anchor = true;
        cancel_close(&mut next, &mut emit);
        arm_open(&mut next, &mut emit);
        finish(state, next, emit)
    }

    fn blur_anchor(&self, state: &TooltipState<T>) -> TooltipTransition<T> {
        if !state.config.opens_on_focus() || !state.focus_on_anchor {
            return Transition::stay();
        }
        let mut next = state.clone();
        let mut emit = Emit::new();
        next.focus_on_anchor = false;
        if next.pending_open && !next.pointer_on_anchor {
            next.pending_open = false;
            emit.cancel_open();
        }
        if next.is_popup_open() {
            if next.keeps_open() {
                cancel_close(&mut next, &mut emit);
            } else {
                schedule_close(&mut next, &mut emit, DismissReason::FocusLost);
            }
        }
        finish(state, next, emit)
    }

    fn pointer_enter_content(&self, state: &TooltipState<T>) -> TooltipTransition<T> {
        if !state.config.is_interactive() || !state.is_popup_open() || state.pointer_in_content {
            return Transition::stay();
        }
        let mut next = state.clone();
        let mut emit = Emit::new();
        next.pointer_in_content = true;
        cancel_close(&mut next, &mut emit);
        finish(state, next, emit)
    }

    fn pointer_leave_content(&self, state: &TooltipState<T>) -> TooltipTransition<T> {
        if !state.config.is_interactive() || !state.pointer_in_content {
            return Transition::stay();
        }
        let mut next = state.clone();
        let mut emit = Emit::new();
        next.pointer_in_content = false;
        if next.is_popup_open() {
            if next.keeps_open() {
                cancel_close(&mut next, &mut emit);
            } else {
                schedule_close(&mut next, &mut emit, DismissReason::PointerLeave);
            }
        }
        finish(state, next, emit)
    }

    fn focus_content(&self, state: &TooltipState<T>) -> TooltipTransition<T> {
        if !state.config.is_interactive() || !state.is_popup_open() || state.focus_in_content {
            return Transition::stay();
        }
        let mut next = state.clone();
        let mut emit = Emit::new();
        next.focus_in_content = true;
        cancel_close(&mut next, &mut emit);
        finish(state, next, emit)
    }

    fn blur_content(&self, state: &TooltipState<T>) -> TooltipTransition<T> {
        if !state.config.is_interactive() || !state.focus_in_content {
            return Transition::stay();
        }
        let mut next = state.clone();
        let mut emit = Emit::new();
        next.focus_in_content = false;
        if next.is_popup_open() {
            if next.keeps_open() {
                cancel_close(&mut next, &mut emit);
            } else {
                schedule_close(&mut next, &mut emit, DismissReason::FocusLost);
            }
        }
        finish(state, next, emit)
    }

    fn escape(state: &TooltipState<T>) -> TooltipTransition<T> {
        if state.is_popup_open() {
            let mut next = state.clone();
            let mut emit = Emit::new();
            let close_pending = next.pending_close.is_some();
            apply_popup(&mut next, PopupEvent::Escape, &mut emit);
            if close_pending && !next.is_popup_open() {
                // Escape 真正关闭时才取消宽限计时器；被策略消费的 Escape
                // 不能取消一个仍在等待的关闭。
                emit.cancel_close();
            }
            return finish(state, next, emit);
        }
        if state.pending_open {
            let mut next = state.clone();
            let mut emit = Emit::new();
            next.pending_open = false;
            emit.cancel_open();
            return finish(state, next, emit);
        }
        Transition::stay()
    }

    fn outside_press(state: &TooltipState<T>, hit_inside: bool) -> TooltipTransition<T> {
        if !state.is_popup_open() {
            return Transition::stay();
        }
        let mut next = state.clone();
        let mut emit = Emit::new();
        if hit_inside && next.config.is_interactive() {
            // 按在交互内容内是保持来源：取消宽限，并把指针视为停在内容内。
            next.pointer_in_content = true;
            cancel_close(&mut next, &mut emit);
        }
        if !hit_inside {
            cancel_pending(&mut next, &mut emit);
        }
        let id = next.id;
        let hit = hit_inside.then_some(id);
        apply_popup(&mut next, PopupEvent::OutsidePress { hit }, &mut emit);
        finish(state, next, emit)
    }

    fn anchor_visibility(state: &TooltipState<T>, visible: bool) -> TooltipTransition<T> {
        if state.anchor_visible == Some(visible) {
            return Transition::stay();
        }
        let mut next = state.clone();
        let mut emit = Emit::new();
        next.anchor_visible = Some(visible);
        if !visible {
            cancel_pending(&mut next, &mut emit);
            // 锚点可能在同一指针位置下滚回 viewport；没有新的 enter/focus 事件
            // 时不应凭旧来源重新打开，因此把几何失效视作输入来源结束。
            next.pointer_on_anchor = false;
            next.pointer_in_content = false;
            next.focus_on_anchor = false;
            next.focus_in_content = false;
        }
        let id = next.id;
        // 两个方向都要更新 popup 保存的最新事实：`true` 不打开已关闭的浮层，
        // 但必须解除 `AnchorHidden` 关闭留下的“不可见”重开前提；否则锚点
        // 滚回后新的显式打开意图会一直被栈拒绝。
        apply_popup(
            &mut next,
            PopupEvent::AnchorVisibility { id, visible },
            &mut emit,
        );
        finish(state, next, emit)
    }

    fn set_disabled(state: &TooltipState<T>, disabled: bool) -> TooltipTransition<T> {
        if state.config.is_disabled() == disabled {
            return Transition::stay();
        }
        let mut next = state.clone();
        let mut emit = Emit::new();
        next.config.disabled = disabled;
        let id = next.id;
        apply_popup(
            &mut next,
            PopupEvent::SetDisabled { id, disabled },
            &mut emit,
        );
        if disabled {
            cancel_pending(&mut next, &mut emit);
            if next.is_popup_open() {
                // 禁用的锚点不应继续显示提示；这是程序化关闭，不是用户
                // 悬停原因，因此记录 Explicit。
                apply_popup(
                    &mut next,
                    PopupEvent::RequestDismiss {
                        id,
                        reason: DismissReason::Explicit,
                    },
                    &mut emit,
                );
            }
        }
        finish(state, next, emit)
    }

    fn forced_close(state: &TooltipState<T>, forced: Forced) -> TooltipTransition<T> {
        let mut next = state.clone();
        let mut emit = Emit::new();
        cancel_pending(&mut next, &mut emit);
        // 身份与窗口生命周期结束后，悬停/焦点来源不再代表可用的锚点；
        // 清空它们可以避免迟到的内容事件让下一轮保持来源失真。
        next.pointer_on_anchor = false;
        next.pointer_in_content = false;
        next.focus_on_anchor = false;
        next.focus_in_content = false;
        if matches!(forced, Forced::AnchorLost) {
            // AnchorLost 会把 popup 的最新锚点事实置为不可见。清空本地的
            // 读数，让新关系交付的同值 `visible: true` 仍是一次事实更新，
            // 而不是被同值短路丢掉、把栈永久留在“不可重开”状态。
            next.anchor_visible = None;
        }
        let id = next.id;
        let event = match forced {
            Forced::AnchorLost => PopupEvent::AnchorLost { id },
            Forced::TriggerUnmounted => PopupEvent::TriggerUnmounted { id },
            Forced::WindowHidden => PopupEvent::WindowHidden,
            Forced::WindowClosed => PopupEvent::WindowClosed,
        };
        apply_popup(&mut next, event, &mut emit);
        finish(state, next, emit)
    }

    fn forward(state: &TooltipState<T>, event: PopupEvent) -> TooltipTransition<T> {
        let mut next = state.clone();
        let mut emit = Emit::new();
        apply_popup(&mut next, event, &mut emit);
        finish(state, next, emit)
    }

    fn open_delay_elapsed(state: &TooltipState<T>) -> TooltipTransition<T> {
        if !state.pending_open {
            return Transition::stay();
        }
        let mut next = state.clone();
        let mut emit = Emit::new();
        next.pending_open = false;
        if next.config.is_disabled() || !next.keeps_open() {
            emit.cancel_open();
            return finish(state, next, emit);
        }
        // 悬停与焦点共用打开延迟；原因是此刻仍在保持它的那一侧。指针
        // 在锚点或内容里就是悬停打开，否则是焦点打开。
        let reason = if next.pointer_on_anchor || next.pointer_in_content {
            ChangeReason::TriggerHover
        } else {
            ChangeReason::TriggerFocus
        };
        let id = next.id;
        apply_popup(&mut next, PopupEvent::RequestOpen { id, reason }, &mut emit);
        finish(state, next, emit)
    }

    fn close_delay_elapsed(state: &TooltipState<T>) -> TooltipTransition<T> {
        let Some(reason) = state.pending_close else {
            // 关闭宽限已被取消；kernel 不会为同一标识再次派发，这里仍按
            // stale 事件忽略。
            return Transition::stay();
        };
        let mut next = state.clone();
        let mut emit = Emit::new();
        next.pending_close = None;
        if next.is_popup_open() && !next.keeps_open() {
            dismiss_now(&mut next, reason, &mut emit);
        }
        finish(state, next, emit)
    }
}

#[derive(Clone, Copy)]
enum Forced {
    AnchorLost,
    TriggerUnmounted,
    WindowHidden,
    WindowClosed,
}

/// 打开或者幂等保持：只有尚未打开、未在延迟中、未禁用且锚点未被最新
/// 事实判为不可见时才安排计时器。
fn arm_open<T: Clone>(next: &mut TooltipState<T>, emit: &mut Emit<T>) {
    if next.config.is_disabled()
        || next.is_popup_open()
        || next.pending_open
        || next.anchor_visible == Some(false)
    {
        return;
    }
    next.pending_open = true;
    emit.open_delay(next.config.open_delay());
}

fn cancel_open<T>(next: &mut TooltipState<T>, emit: &mut Emit<T>) {
    if next.pending_open {
        next.pending_open = false;
        emit.cancel_open();
    }
}

fn cancel_close<T>(next: &mut TooltipState<T>, emit: &mut Emit<T>) {
    if next.pending_close.take().is_some() {
        emit.cancel_close();
    }
}

fn cancel_pending<T>(next: &mut TooltipState<T>, emit: &mut Emit<T>) {
    cancel_open(next, emit);
    cancel_close(next, emit);
}

/// 关闭宽限：零延迟直接关闭，否则记录原因并安排一次性计时器。
///
/// 已经有一个待关闭原因时保持第一个：关闭原因互斥，后到的状态变化只取消
/// 或保持，不叠加第二套计时器。
fn schedule_close<T: Clone>(next: &mut TooltipState<T>, emit: &mut Emit<T>, reason: DismissReason) {
    if !next.is_popup_open() || next.pending_close.is_some() {
        return;
    }
    if next.config.close_delay().is_zero() {
        dismiss_now(next, reason, emit);
    } else {
        next.pending_close = Some(reason);
        emit.close_delay(next.config.close_delay());
    }
}

/// 提交一次关闭；焦点离开走 popup 的 `FocusChanged`，其余原因走
/// `RequestDismiss`，因此栈仍拥有策略与原因收敛。
fn dismiss_now<T: Clone>(next: &mut TooltipState<T>, reason: DismissReason, emit: &mut Emit<T>) {
    let event = if reason == DismissReason::FocusLost {
        PopupEvent::FocusChanged { to: None }
    } else {
        PopupEvent::RequestDismiss {
            id: next.id,
            reason,
        }
    };
    apply_popup(next, event, emit);
}

fn apply_popup<T: Clone>(next: &mut TooltipState<T>, event: PopupEvent, emit: &mut Emit<T>) {
    let update = next.popup.apply(event);
    let (commands, changes) = update.into_parts();
    emit.commands.extend(commands);
    for change in changes {
        match change {
            PopupChange::Opened { .. } => next.last_close = None,
            PopupChange::Closed { reason, .. } => {
                next.last_close = Some(reason);
                next.pending_open = false;
                next.pending_close = None;
                // 关闭后内容不再可命中也无法持有焦点；锚点自身的悬停/焦点
                // 是真实输入状态，保留到适配器送入 leave/blur。
                next.pointer_in_content = false;
                next.focus_in_content = false;
            }
            _ => {}
        }
    }
}

/// 行为可观察状态的廉价签名。
///
/// 不比较命令目标：目标只需 `Clone`，不需要 `PartialEq`。签名覆盖工具提示
/// 自己维护的标志、popup 阶段/关闭原因与 trigger 身份是否存在，足以判断一次
/// 过渡是否真的改变了状态。
#[derive(Clone, Copy, PartialEq)]
struct Signature {
    phase: PopupPhase,
    last_close: Option<ChangeReason>,
    trigger_present: bool,
    pending_open: bool,
    pending_close: Option<DismissReason>,
    pointer_on_anchor: bool,
    pointer_in_content: bool,
    focus_on_anchor: bool,
    focus_in_content: bool,
    disabled: bool,
    anchor_visible: Option<bool>,
}

fn signature<T: Clone>(state: &TooltipState<T>) -> Signature {
    Signature {
        phase: state.phase(),
        last_close: state.last_close,
        trigger_present: state.popup.trigger(state.id).is_some(),
        pending_open: state.pending_open,
        pending_close: state.pending_close,
        pointer_on_anchor: state.pointer_on_anchor,
        pointer_in_content: state.pointer_in_content,
        focus_on_anchor: state.focus_on_anchor,
        focus_in_content: state.focus_in_content,
        disabled: state.config.is_disabled(),
        anchor_visible: state.anchor_visible,
    }
}

/// 把一次过渡收束成 `Transition`；状态与命令都为空时保持不分配。
fn finish<T: Clone>(
    original: &TooltipState<T>,
    next: TooltipState<T>,
    emit: Emit<T>,
) -> TooltipTransition<T> {
    let changed = signature(original) != signature(&next);
    if !changed && emit.commands.is_empty() && emit.timers.is_empty() {
        return Transition::stay();
    }
    let mut transition = if changed {
        Transition::to(next)
    } else {
        Transition::stay()
    };
    transition = transition.with_commands(emit.commands);
    for timer in emit.timers {
        transition = transition.with_timer(timer);
    }
    transition
}
