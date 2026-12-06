//! toast 队列行为定义与公开状态。

use std::marker::PhantomData;
use std::time::Duration;

use crate::kernel::{Behavior, ChangeReason, Command, TimerCommand, TimerId, Transition};
use crate::popup::DismissReason;

use super::config::{ToastConfig, ToastDedupe, ToastId, ToastPriority, ToastQueueConfig};
use super::event::{ToastClose, ToastEvent};

type ToastTransition<T> = Transition<ToastState<T>, Command<T>, ToastEvent<T>>;

/// 一条 toast 的队列阶段。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ToastPhase {
    /// 已入队但未显示；不占可见名额，也没有计时器。
    Pending,
    /// 已显示并占用可见名额；有超时时按注入时钟计时。
    Visible,
}

impl ToastPhase {
    /// 是否正在显示。
    pub const fn is_visible(self) -> bool {
        matches!(self, Self::Visible)
    }

    /// 是否在等待晋升。
    pub const fn is_pending(self) -> bool {
        matches!(self, Self::Pending)
    }
}

/// toast 队列的可观察状态。
///
/// 状态保存队列配置、全部存活条目与最近一次状态替换的关闭记录。条目按入队
/// 顺序保存；可见顺序就是入队顺序，等待晋升的条目留在同一序列里。未知标识
/// 的查询返回 `None`，不会被解析到其它条目。
///
/// [`closed`](Self::closed) 只在最近一次派发报告 `state_changed()` 为真时
/// 有意义：它按对应的 `Close` 命令顺序给出关闭原因，下一次状态替换时清空。
#[derive(Clone, Debug, PartialEq)]
pub struct ToastState<T> {
    queue: ToastQueueConfig,
    entries: Vec<Entry<T>>,
    next_id: u32,
    last_closed: Vec<ToastClose>,
}

impl<T> ToastState<T> {
    /// 可见条目，按入队顺序。
    pub fn visible(&self) -> impl Iterator<Item = ToastId> + '_ {
        self.entries
            .iter()
            .filter(|entry| entry.visible)
            .map(|entry| entry.id)
    }

    /// 等待晋升的条目，按入队顺序；晋升顺序见 [`ToastPriority`]。
    pub fn pending(&self) -> impl Iterator<Item = ToastId> + '_ {
        self.entries
            .iter()
            .filter(|entry| !entry.visible)
            .map(|entry| entry.id)
    }

    /// 全部存活条目及其配置，按入队顺序。
    ///
    /// 适配器用它把命令目标或去重键对应到稳定标识：入队不返回标识，新条目
    /// 由前后状态差异识别；替换条目保留标识，配置反映最新一次同键入队。
    pub fn entries(&self) -> impl Iterator<Item = (ToastId, &ToastConfig<T>)> + '_ {
        self.entries.iter().map(|entry| (entry.id, &entry.config))
    }

    /// 条目的队列阶段；未知标识返回 `None`。
    pub fn phase(&self, id: ToastId) -> Option<ToastPhase> {
        self.entry(id).map(|entry| {
            if entry.visible {
                ToastPhase::Visible
            } else {
                ToastPhase::Pending
            }
        })
    }

    /// 条目是否正在显示。
    pub fn is_visible(&self, id: ToastId) -> bool {
        self.entry(id).is_some_and(|entry| entry.visible)
    }

    /// 条目是否在等待晋升。
    pub fn is_pending(&self, id: ToastId) -> bool {
        self.entry(id).is_some_and(|entry| !entry.visible)
    }

    /// 条目是否被悬停或焦点暂停。
    ///
    /// 排队项从未显示，恒为 `Some(false)`；未知标识返回 `None`。
    pub fn paused(&self, id: ToastId) -> Option<bool> {
        self.entry(id).map(Entry::is_paused)
    }

    /// 条目配置；排队项的配置在晋升时生效。
    pub fn config(&self, id: ToastId) -> Option<&ToastConfig<T>> {
        self.entry(id).map(|entry| &entry.config)
    }

    /// 条目的命令目标。
    pub fn target(&self, id: ToastId) -> Option<&T> {
        self.entry(id).map(|entry| &entry.config.target)
    }

    /// 存活条目数（可见加排队）。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 可见条目数。
    pub fn visible_len(&self) -> usize {
        self.entries.iter().filter(|entry| entry.visible).count()
    }

    /// 排队条目数。
    pub fn pending_len(&self) -> usize {
        self.entries.len() - self.visible_len()
    }

    /// 是否没有存活条目。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 最近一次状态替换关闭的条目，按 `Close` 命令顺序。
    pub fn closed(&self) -> &[ToastClose] {
        &self.last_closed
    }

    /// 队列可见上限。
    pub const fn max_visible(&self) -> usize {
        self.queue.max_visible()
    }

    /// 同键去重策略。
    pub const fn dedupe(&self) -> ToastDedupe {
        self.queue.dedupe()
    }

    fn entry(&self, id: ToastId) -> Option<&Entry<T>> {
        self.entries.iter().find(|entry| entry.id == id)
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Entry<T> {
    id: ToastId,
    config: ToastConfig<T>,
    visible: bool,
    pointer_paused: bool,
    focus_paused: bool,
    /// 当前剩余时间的锚点；暂停时也停在暂停时刻。
    shown_at: Duration,
    /// 最近一次显示/恢复时的剩余时间；`None` 表示常驻或排队。
    remaining: Option<Duration>,
}

impl<T> Entry<T> {
    fn visible(id: ToastId, config: ToastConfig<T>, now: Duration) -> Self {
        let remaining = config.timeout;
        Self {
            id,
            config,
            visible: true,
            pointer_paused: false,
            focus_paused: false,
            shown_at: now,
            remaining,
        }
    }

    fn pending(id: ToastId, config: ToastConfig<T>, now: Duration) -> Self {
        Self {
            id,
            config,
            visible: false,
            pointer_paused: false,
            focus_paused: false,
            shown_at: now,
            remaining: None,
        }
    }

    fn is_paused(&self) -> bool {
        self.pointer_paused || self.focus_paused
    }

    fn paused_by(&self, source: PauseSource) -> bool {
        match source {
            PauseSource::Pointer => self.pointer_paused,
            PauseSource::Focus => self.focus_paused,
        }
    }

    fn set_paused(&mut self, source: PauseSource, paused: bool) {
        match source {
            PauseSource::Pointer => self.pointer_paused = paused,
            PauseSource::Focus => self.focus_paused = paused,
        }
    }
}

#[derive(Clone, Copy)]
enum PauseSource {
    Pointer,
    Focus,
}

/// toast 队列行为。
///
/// 定义只持有队列配置；条目状态由
/// [`BehaviorHost`](crate::kernel::BehaviorHost) 持有。过渡在条目变为可见时
/// 产生 [`Command::Open`]，离开可见时产生 [`Command::Close`]；计时器命令由
/// host 按注入时钟结算。行为不读时钟、不公告、不绘制：适配器在事件里携带
/// `now`，并按 `ToastPoliteness::role` 把内容投射为实时区域。
///
/// # 示例
///
/// ```rust,ignore
/// let clock = FakeClock::new();
/// let mut host = BehaviorHost::<Command<ElementRef>, _>::new(clock.clone());
/// let key = host.start(ToastBehavior::new(ToastQueueConfig::new(3)))?;
/// host.dispatch(
///     &key,
///     ToastEvent::Enqueue {
///         toast: ToastConfig::new(toast_ref).with_dedupe("saved"),
///         now: clock.now(),
///     },
/// );
/// // 适配器把 Open 落到 overlay，把 clock.now() 放进后续的悬停/关闭事件。
/// ```
pub struct ToastBehavior<T> {
    queue: ToastQueueConfig,
    _target: PhantomData<fn() -> T>,
}

impl<T> ToastBehavior<T> {
    /// 用队列配置构造行为。
    pub const fn new(queue: ToastQueueConfig) -> Self {
        Self {
            queue,
            _target: PhantomData,
        }
    }

    /// 队列配置。
    pub const fn config(&self) -> ToastQueueConfig {
        self.queue
    }
}

impl<T> Default for ToastBehavior<T> {
    fn default() -> Self {
        Self::new(ToastQueueConfig::default())
    }
}

impl<T: Clone + 'static> Behavior for ToastBehavior<T> {
    type State = ToastState<T>;
    type Event = ToastEvent<T>;
    type Command = Command<T>;

    fn initial(&self) -> Self::State {
        ToastState {
            queue: self.queue,
            entries: Vec::new(),
            next_id: 1,
            last_closed: Vec::new(),
        }
    }

    fn transition(&self, state: &Self::State, event: Self::Event) -> ToastTransition<T> {
        match event {
            ToastEvent::Enqueue { toast, now } => self.enqueue(state, toast, now),
            ToastEvent::Close { id, reason, now } => Self::close(state, id, reason, now),
            ToastEvent::PointerEnter { id, now } => {
                Self::pause(state, id, now, PauseSource::Pointer)
            }
            ToastEvent::PointerLeave { id, now } => {
                Self::resume(state, id, now, PauseSource::Pointer)
            }
            ToastEvent::FocusIn { id, now } => Self::pause(state, id, now, PauseSource::Focus),
            ToastEvent::FocusOut { id, now } => Self::resume(state, id, now, PauseSource::Focus),
            ToastEvent::Expire { id, now } => Self::expire(state, id, now),
            ToastEvent::WindowHidden => Self::close_all(state, DismissReason::WindowHidden),
            ToastEvent::WindowClosed => Self::close_all(state, DismissReason::WindowClosed),
        }
    }
}

impl<T: Clone> ToastBehavior<T> {
    fn enqueue(
        &self,
        state: &ToastState<T>,
        toast: ToastConfig<T>,
        now: Duration,
    ) -> ToastTransition<T> {
        if let Some(key) = toast.dedupe.as_deref()
            && let Some(index) = state
                .entries
                .iter()
                .position(|entry| entry.config.dedupe.as_deref() == Some(key))
        {
            return self.replace(state, index, toast, now);
        }
        if state.next_id == 0 {
            // 标识空间耗尽：不回绕，之后的入队继续被忽略。
            return Transition::stay();
        }
        let id = ToastId::new(state.next_id);
        let mut next = Self::fresh(state);
        next.next_id = state.next_id.checked_add(1).unwrap_or(0);

        let mut commands = Vec::new();
        let mut timers = Vec::new();
        let weakest = next
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.visible)
            .map(|(index, entry)| (entry.config.priority, index))
            .min();
        if next.visible_len() >= self.queue.max_visible() {
            if let Some((priority, index)) = weakest
                && toast.priority > priority
            {
                Self::remove_visible(
                    &mut next,
                    index,
                    DismissReason::Overflow,
                    ChangeReason::Overflow,
                    &mut commands,
                    &mut timers,
                );
            } else {
                // 名额已满且新条目不够强：排队等待晋升，不产生命令。
                next.entries.push(Entry::pending(id, toast, now));
                return Transition::to(next);
            }
        }
        let after = toast.timeout;
        commands.push(Command::Open {
            target: toast.target.clone(),
            reason: ChangeReason::Imperative,
        });
        next.entries.push(Entry::visible(id, toast, now));
        if let Some(after) = after {
            timers.push(TimerCommand::Set {
                id: timer_id(id),
                after,
                event: ToastEvent::Expire {
                    id,
                    now: now.saturating_add(after),
                },
            });
        }
        Self::finish(next, commands, timers)
    }

    /// 同键替换：保留既有标识与目标，刷新配置与计时。
    fn replace(
        &self,
        state: &ToastState<T>,
        index: usize,
        toast: ToastConfig<T>,
        now: Duration,
    ) -> ToastTransition<T> {
        if self.queue.dedupe() == ToastDedupe::Ignore {
            return Transition::stay();
        }
        let mut next = Self::fresh(state);
        let entry = &mut next.entries[index];
        let target = entry.config.target.clone();
        entry.config = toast;
        // 目标已绑定到显示中的元素；替换内容不改变它的身份。
        entry.config.target = target;
        entry.remaining = if entry.visible {
            entry.config.timeout
        } else {
            None
        };
        entry.shown_at = now;
        let id = entry.id;
        let visible = entry.visible;
        let paused = entry.is_paused();
        let mut timers = Vec::new();
        if visible && !paused {
            match entry.config.timeout {
                Some(after) => timers.push(TimerCommand::Set {
                    id: timer_id(id),
                    after,
                    event: ToastEvent::Expire {
                        id,
                        now: now.saturating_add(after),
                    },
                }),
                None => timers.push(TimerCommand::Cancel { id: timer_id(id) }),
            }
        }
        Self::finish(next, Vec::new(), timers)
    }

    fn pause(
        state: &ToastState<T>,
        id: ToastId,
        now: Duration,
        source: PauseSource,
    ) -> ToastTransition<T> {
        let Some(index) = Self::visible_index(state, id) else {
            return Transition::stay();
        };
        let entry = &state.entries[index];
        let Some(remaining) = entry.remaining else {
            return Transition::stay();
        };
        if entry.paused_by(source) {
            return Transition::stay();
        }
        let mut next = Self::fresh(state);
        if entry.is_paused() {
            next.entries[index].set_paused(source, true);
            return Transition::to(next);
        }
        let remaining = remaining.saturating_sub(now.saturating_sub(entry.shown_at));
        if remaining.is_zero() {
            // 到期优先：不取消计时器，下一次轮询会关闭它。
            return Transition::stay();
        }
        let entry = &mut next.entries[index];
        entry.remaining = Some(remaining);
        entry.shown_at = now;
        entry.set_paused(source, true);
        Self::finish(
            next,
            Vec::new(),
            vec![TimerCommand::Cancel { id: timer_id(id) }],
        )
    }

    fn resume(
        state: &ToastState<T>,
        id: ToastId,
        now: Duration,
        source: PauseSource,
    ) -> ToastTransition<T> {
        let Some(index) = Self::visible_index(state, id) else {
            return Transition::stay();
        };
        if !state.entries[index].paused_by(source) {
            return Transition::stay();
        }
        let mut next = Self::fresh(state);
        let entry = &mut next.entries[index];
        entry.set_paused(source, false);
        if entry.is_paused() {
            return Transition::to(next);
        }
        let Some(remaining) = entry.remaining else {
            return Transition::to(next);
        };
        if remaining.is_zero() {
            return Transition::to(next);
        }
        entry.shown_at = now;
        Self::finish(
            next,
            Vec::new(),
            vec![TimerCommand::Set {
                id: timer_id(id),
                after: remaining,
                event: ToastEvent::Expire {
                    id,
                    now: now.saturating_add(remaining),
                },
            }],
        )
    }

    fn close(
        state: &ToastState<T>,
        id: ToastId,
        reason: ChangeReason,
        now: Duration,
    ) -> ToastTransition<T> {
        Self::dismiss(state, id, DismissReason::Explicit, reason, now)
    }

    fn expire(state: &ToastState<T>, id: ToastId, now: Duration) -> ToastTransition<T> {
        let expired = state.entries.iter().any(|entry| {
            entry.id == id && entry.visible && !entry.is_paused() && entry.remaining.is_some()
        });
        if !expired {
            return Transition::stay();
        }
        Self::dismiss(
            state,
            id,
            DismissReason::Timeout,
            ChangeReason::Timeout,
            now,
        )
    }

    /// 显式关闭与到期的关闭路径。
    ///
    /// 可见项经 [`remove_visible`](Self::remove_visible) 发一条 `Close`、记录
    /// 原因并晋升一条排队项；排队项从未显示过，只从队列移除。驱逐与窗口
    /// 生命周期共用同一个 `remove_visible` 出口。stale 标识不产生命令或变化。
    fn dismiss(
        state: &ToastState<T>,
        id: ToastId,
        reason: DismissReason,
        change: ChangeReason,
        now: Duration,
    ) -> ToastTransition<T> {
        let Some(index) = state.entries.iter().position(|entry| entry.id == id) else {
            return Transition::stay();
        };
        let mut next = Self::fresh(state);
        if !next.entries[index].visible {
            // 排队项从未显示过：移除不产生 Close 命令或关闭记录。
            next.entries.remove(index);
            return Transition::to(next);
        }
        let mut commands = Vec::new();
        let mut timers = Vec::new();
        Self::remove_visible(&mut next, index, reason, change, &mut commands, &mut timers);
        Self::promote(&mut next, now, &mut commands, &mut timers);
        Self::finish(next, commands, timers)
    }

    /// 可见项离开显示的唯一出口：一条 `Close`、一条关闭记录与一次计时器取消。
    fn remove_visible(
        next: &mut ToastState<T>,
        index: usize,
        reason: DismissReason,
        change: ChangeReason,
        commands: &mut Vec<Command<T>>,
        timers: &mut Vec<TimerCommand<ToastEvent<T>>>,
    ) {
        let removed = next.entries.remove(index);
        commands.push(Command::Close {
            target: removed.config.target,
            reason: change,
        });
        timers.push(TimerCommand::Cancel {
            id: timer_id(removed.id),
        });
        next.last_closed.push(ToastClose::new(removed.id, reason));
    }

    /// 窗口生命周期：可见项按显示顺序逆序关闭（最新在前），排队项静默丢弃。
    fn close_all(state: &ToastState<T>, reason: DismissReason) -> ToastTransition<T> {
        if state.entries.is_empty() {
            return Transition::stay();
        }
        let mut next = Self::fresh(state);
        let mut commands = Vec::new();
        let mut timers = Vec::new();
        let mut indices: Vec<usize> = next
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.visible)
            .map(|(index, _)| index)
            .collect();
        indices.reverse();
        for index in indices {
            Self::remove_visible(
                &mut next,
                index,
                reason,
                reason.into(),
                &mut commands,
                &mut timers,
            );
        }
        next.entries.clear();
        Self::finish(next, commands, timers)
    }

    /// 把一个排队项晋升为可见；优先级最高者优先，同级取最早入队。
    fn promote(
        next: &mut ToastState<T>,
        now: Duration,
        commands: &mut Vec<Command<T>>,
        timers: &mut Vec<TimerCommand<ToastEvent<T>>>,
    ) {
        if next.visible_len() >= next.queue.max_visible() {
            return;
        }
        let mut best: Option<(usize, ToastPriority)> = None;
        for (index, entry) in next.entries.iter().enumerate() {
            if entry.visible {
                continue;
            }
            match best {
                Some((_, priority)) if priority >= entry.config.priority => {}
                _ => best = Some((index, entry.config.priority)),
            }
        }
        let Some((index, _)) = best else {
            return;
        };
        let entry = &mut next.entries[index];
        entry.visible = true;
        entry.shown_at = now;
        entry.remaining = entry.config.timeout;
        let id = entry.id;
        let after = entry.remaining;
        commands.push(Command::Open {
            target: entry.config.target.clone(),
            reason: ChangeReason::Imperative,
        });
        if let Some(after) = after {
            timers.push(TimerCommand::Set {
                id: timer_id(id),
                after,
                event: ToastEvent::Expire {
                    id,
                    now: now.saturating_add(after),
                },
            });
        }
    }

    fn visible_index(state: &ToastState<T>, id: ToastId) -> Option<usize> {
        state
            .entries
            .iter()
            .position(|entry| entry.id == id && entry.visible)
    }

    fn fresh(state: &ToastState<T>) -> ToastState<T> {
        let mut next = state.clone();
        next.last_closed.clear();
        next
    }

    fn finish(
        next: ToastState<T>,
        commands: Vec<Command<T>>,
        timers: Vec<TimerCommand<ToastEvent<T>>>,
    ) -> ToastTransition<T> {
        let mut transition = Transition::to(next);
        for command in commands {
            transition = transition.with_command(command);
        }
        for timer in timers {
            transition = transition.with_timer(timer);
        }
        transition
    }
}

/// 一条 toast 的计时器与条目一一对应，因此标识空间与 [`ToastId`] 相同。
fn timer_id(id: ToastId) -> TimerId {
    TimerId::new(id.value())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases_report_their_state() {
        assert!(ToastPhase::Visible.is_visible());
        assert!(!ToastPhase::Visible.is_pending());
        assert!(ToastPhase::Pending.is_pending());
        assert!(!ToastPhase::Pending.is_visible());
    }

    #[test]
    fn timer_ids_track_toast_ids() {
        assert_eq!(timer_id(ToastId::new(3)).value(), 3);
        assert_eq!(timer_id(ToastId::new(u32::MAX)).value(), u32::MAX);
    }
}
