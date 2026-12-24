//! 行为实例宿主：启动/停止、事件路由、命令收集与计时器结算。
//!
//! 一个 host 代表一个组件的一次挂载。它按实例持有类型擦除后的状态，只经
//! 类型化 key 把事件交给对应行为；行为之间没有共享可变引用。key 携带 host
//! 身份（共享 token，不是全局编号）与槽位代际，跨 host 或已停止的 key 一律
//! 按 stale 忽略。
//!
//! 计时器事件也在同一 host 内派发：`poll_timers` 取到期快照、按截止时间与
//! 插入顺序派发，然后应用行为新产生的计时器命令。轮询期间新安排的零延迟
//! 计时器留到下一次轮询，避免无限级联。适配 runtime 截止调度时使用
//! `due_timers` + `fire_timer`：前者只冻结身份，后者按代际重验并逐项派发，
//! 已取消或替换的冻结项成为 stale。

use std::any::Any;
use std::cell::Cell;
use std::fmt;
use std::marker::PhantomData;
use std::rc::Rc;
use std::time::Duration;

use zenui_runtime::{CreationError, MountCx};

use super::behavior::{Behavior, TimerCommand, TimerId};
use super::clock::{Clock, HostClock};

/// host 身份；key 与 host 各持一个共享引用，身份比较是指针相等。
struct HostToken;

/// 一个已启动行为实例的类型化句柄。
///
/// key 由 [`BehaviorHost::start`] 返回，绑定行为类型、槽位与代际。克隆 key
/// 不复制状态；停止实例、槽位复用或跨 host 使用都会让旧 key 变为 stale。
pub struct BehaviorKey<B: Behavior> {
    token: Rc<HostToken>,
    slot: u32,
    generation: u64,
    _behavior: PhantomData<fn() -> B>,
}

impl<B: Behavior> Clone for BehaviorKey<B> {
    fn clone(&self) -> Self {
        Self {
            token: Rc::clone(&self.token),
            slot: self.slot,
            generation: self.generation,
            _behavior: PhantomData,
        }
    }
}

impl<B: Behavior> fmt::Debug for BehaviorKey<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BehaviorKey")
            .field("slot", &self.slot)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

/// 行为实例宿主。
///
/// `C` 是同一组件内行为共享的应用命令类型，通常为
/// [`Command`](super::Command)；`Clk` 是注入时钟。宿主不读全局状态，两个
/// 宿主之间没有共享槽位或计时器。
pub struct BehaviorHost<C, Clk: Clock = HostClock> {
    token: Rc<HostToken>,
    clock: Clk,
    stopped: Rc<Cell<bool>>,
    slots: Vec<Slot<C>>,
    free: Vec<u32>,
    timers: Vec<TimerEntry>,
    sequence: u64,
}

struct Slot<C> {
    generation: u64,
    live: Option<Live<C>>,
}

struct Live<C> {
    behavior: Box<dyn ErasedBehavior<C>>,
    state: Box<dyn Any>,
}

struct TimerEntry {
    slot: u32,
    generation: u64,
    id: TimerId,
    deadline: Duration,
    sequence: u64,
    event: Box<dyn Any>,
}

trait ErasedBehavior<C> {
    fn dispatch(&self, state: &mut dyn Any, event: &mut dyn Any) -> ErasedDispatch<C>;
}

struct ErasedDispatch<C> {
    matched: bool,
    changed: bool,
    commands: Vec<C>,
    timers: Vec<ErasedTimerCommand>,
}

impl<C> ErasedDispatch<C> {
    fn mismatch() -> Self {
        Self {
            matched: false,
            changed: false,
            commands: Vec::new(),
            timers: Vec::new(),
        }
    }
}

enum ErasedTimerCommand {
    Set {
        id: TimerId,
        after: Duration,
        event: Box<dyn Any>,
    },
    Cancel {
        id: TimerId,
    },
}

struct Adapter<B: Behavior> {
    definition: B,
}

impl<B: Behavior> ErasedBehavior<B::Command> for Adapter<B> {
    fn dispatch(&self, state: &mut dyn Any, event: &mut dyn Any) -> ErasedDispatch<B::Command> {
        let Some(state) = state.downcast_mut::<B::State>() else {
            return ErasedDispatch::mismatch();
        };
        let Some(event) = event
            .downcast_mut::<Option<B::Event>>()
            .and_then(Option::take)
        else {
            return ErasedDispatch::mismatch();
        };
        let (next, commands, timers) = self.definition.transition(state, event).into_parts();
        let changed = next.is_some();
        if let Some(next) = next {
            *state = next;
        }
        ErasedDispatch {
            matched: true,
            changed,
            commands,
            timers: timers.into_iter().map(erase_timer).collect(),
        }
    }
}

fn erase_timer<E: 'static>(timer: TimerCommand<E>) -> ErasedTimerCommand {
    match timer {
        TimerCommand::Set { id, after, event } => ErasedTimerCommand::Set {
            id,
            after,
            event: Box::new(Some(event)),
        },
        TimerCommand::Cancel { id } => ErasedTimerCommand::Cancel { id },
    }
}

/// 一次事件派发的结果。
///
/// stale key（已停止、代际不匹配、跨 host 或宿主已被 owner cleanup 停止）
/// 返回 `is_stale()` 为真的报告，事件被忽略且没有命令。
#[non_exhaustive]
#[derive(Debug)]
pub struct DispatchReport<C> {
    delivered: bool,
    state_changed: bool,
    commands: Vec<C>,
    timers_changed: bool,
}

impl<C> DispatchReport<C> {
    fn stale() -> Self {
        Self {
            delivered: false,
            state_changed: false,
            commands: Vec::new(),
            timers_changed: false,
        }
    }

    fn delivered(state_changed: bool, commands: Vec<C>, timers_changed: bool) -> Self {
        Self {
            delivered: true,
            state_changed,
            commands,
            timers_changed,
        }
    }

    /// 事件是否被接受；`false` 表示 stale 并被忽略。
    pub fn is_stale(&self) -> bool {
        !self.delivered
    }

    /// 本次过渡是否替换了状态。
    pub fn state_changed(&self) -> bool {
        self.state_changed
    }

    /// 本次过渡产生的应用命令，按产生顺序。
    pub fn commands(&self) -> &[C] {
        &self.commands
    }

    /// 本次派发是否新增、替换或取消了计时器。
    ///
    /// 适配器据此推进 runtime 的调度修订号：暂停/恢复等入口可能没有可见
    /// 帧变化，但仍要更新宿主的唯一截止唤醒。
    pub fn timers_changed(&self) -> bool {
        self.timers_changed
    }

    /// 取走应用命令。
    pub fn into_commands(self) -> Vec<C> {
        self.commands
    }
}

/// 一次计时器轮询的结果。
#[non_exhaustive]
#[derive(Debug)]
pub struct TimerReport<C> {
    fired: usize,
    state_changes: usize,
    commands: Vec<C>,
    timers_changed: bool,
}

impl<C> TimerReport<C> {
    fn new() -> Self {
        Self {
            fired: 0,
            state_changes: 0,
            commands: Vec::new(),
            timers_changed: false,
        }
    }

    /// 实际派发的计时器事件数；被取消、被替换或实例已停止的计时器不计入。
    pub fn fired(&self) -> usize {
        self.fired
    }

    /// 计时器事件引起状态替换的次数。
    pub fn state_changes(&self) -> usize {
        self.state_changes
    }

    /// 计时器事件产生的应用命令，按到期顺序。
    pub fn commands(&self) -> &[C] {
        &self.commands
    }

    /// 本次轮询是否新增、替换或取消了计时器。
    ///
    /// 到期事件自身会移除计时器，因此正常触发也置位；适配器据此推进调度
    /// 修订号，让宿主动态重新安排下一唤醒。
    pub fn timers_changed(&self) -> bool {
        self.timers_changed
    }

    /// 取走应用命令。
    pub fn into_commands(self) -> Vec<C> {
        self.commands
    }
}

/// 一个已冻结的到期计时器身份。
///
/// 只由 [`BehaviorHost::due_timers`] 产生，交给 [`BehaviorHost::fire_timer`]。
/// 冻结不派发事件；执行前按槽位、代际、计时器 id 与插入版本重验，已取消、
/// 被替换或实例已停止的 ticket 不会触发旧事件。
#[non_exhaustive]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TimerTicket {
    slot: u32,
    generation: u64,
    id: TimerId,
    sequence: u64,
}

/// 一次按冻结身份派发计时器的结果。
#[non_exhaustive]
#[derive(Debug)]
pub struct TimerDispatchReport<C> {
    state_changed: bool,
    commands: Vec<C>,
    timers_changed: bool,
}

impl<C> TimerDispatchReport<C> {
    /// 本次计时器事件是否替换了状态。
    pub fn state_changed(&self) -> bool {
        self.state_changed
    }

    /// 计时器事件产生的应用命令。
    pub fn commands(&self) -> &[C] {
        &self.commands
    }

    /// 本次派发是否新增、替换或取消了其它计时器。
    pub fn timers_changed(&self) -> bool {
        self.timers_changed
    }

    /// 取走应用命令。
    pub fn into_commands(self) -> Vec<C> {
        self.commands
    }
}

/// host 级失败。
#[non_exhaustive]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HostError {
    /// owner cleanup 已运行；host 拒绝新实例与计时器轮询。
    Stopped,
    /// 槽位或代际编号耗尽；重新创建 host 即可，不会回绕到旧 key。
    Exhausted,
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stopped => f.write_str("the behavior host was stopped by owner cleanup"),
            Self::Exhausted => f.write_str("the behavior host key space is exhausted"),
        }
    }
}

impl std::error::Error for HostError {}

impl<C, Clk: Clock> BehaviorHost<C, Clk> {
    /// 创建未绑定 owner 的 host；测试与纯 headless 组合使用。
    pub fn new(clock: Clk) -> Self {
        Self {
            token: Rc::new(HostToken),
            clock,
            stopped: Rc::new(Cell::new(false)),
            slots: Vec::new(),
            free: Vec::new(),
            timers: Vec::new(),
            sequence: 0,
        }
    }

    /// 在挂载 owner 上创建 host。
    ///
    /// cleanup 只把 host 置为停止：之后派发按 stale 忽略、
    /// [`BehaviorHost::poll_timers`] 返回 [`HostError::Stopped`]、新实例被拒绝。host 本身通常随组件一起
    /// 释放；停止标记保证泄漏或晚到的引用也不能驱动旧行为。
    ///
    /// # Errors
    ///
    /// owner 不可用或 cleanup 登记被拒绝时返回 [`CreationError`]。
    pub fn mount(mount: &mut MountCx<'_>, clock: Clk) -> Result<Self, CreationError> {
        let host = Self::new(clock);
        let stopped = Rc::clone(&host.stopped);
        mount.on_cleanup(move || stopped.set(true))?;
        Ok(host)
    }

    /// 注入时钟的当前读数。
    pub fn now(&self) -> Duration {
        self.clock.now()
    }

    /// 注入时钟本身。
    pub fn clock(&self) -> &Clk {
        &self.clock
    }

    /// host 是否已被 owner cleanup 停止。
    pub fn is_stopped(&self) -> bool {
        self.stopped.get()
    }

    /// 当前存活的行为实例数。
    pub fn behavior_count(&self) -> usize {
        self.slots.iter().filter(|slot| slot.live.is_some()).count()
    }

    /// 当前未触发的计时器数。
    pub fn timer_count(&self) -> usize {
        self.timers.len()
    }

    /// 启动一个行为实例并返回类型化 key。
    ///
    /// 初始状态只计算一次；实例之间不共享状态。同一行为类型可以启动多个
    /// 实例，每个实例持有自己的定义值。
    ///
    /// # Errors
    ///
    /// host 已被 owner cleanup 停止时返回 [`HostError::Stopped`]；编号耗尽
    /// 返回 [`HostError::Exhausted`]。
    pub fn start<B>(&mut self, behavior: B) -> Result<BehaviorKey<B>, HostError>
    where
        B: Behavior<Command = C>,
    {
        if self.is_stopped() {
            return Err(HostError::Stopped);
        }
        let state = behavior.initial();
        let live = Live {
            behavior: Box::new(Adapter {
                definition: behavior,
            }),
            state: Box::new(state),
        };
        let index = match self.free.pop() {
            Some(index) => {
                let slot = &mut self.slots[index as usize];
                slot.generation = slot.generation.checked_add(1).ok_or(HostError::Exhausted)?;
                slot.live = Some(live);
                index
            }
            None => {
                let index = u32::try_from(self.slots.len()).map_err(|_| HostError::Exhausted)?;
                self.slots.push(Slot {
                    generation: 1,
                    live: Some(live),
                });
                index
            }
        };
        Ok(BehaviorKey {
            token: Rc::clone(&self.token),
            slot: index,
            generation: self.slots[index as usize].generation,
            _behavior: PhantomData,
        })
    }

    /// 停止一个实例并取消它的计时器。
    ///
    /// 返回 `false` 表示 key 是 stale（已停止、跨 host 或宿主已停止）；
    /// 事件之后对该 key 的派发继续按 stale 忽略。实例状态随槽位释放。
    pub fn stop<B>(&mut self, key: &BehaviorKey<B>) -> bool
    where
        B: Behavior,
    {
        if self.is_stopped() {
            return false;
        }
        let Some(index) = self.validate(key) else {
            return false;
        };
        if let Some(slot) = self.slots.get_mut(index) {
            slot.live = None;
        }
        let slot = key.slot;
        let generation = key.generation;
        self.timers
            .retain(|entry| !(entry.slot == slot && entry.generation == generation));
        self.free.push(index as u32);
        true
    }

    /// 实例是否仍在运行；stale key 返回 `false`。
    pub fn is_running<B>(&self, key: &BehaviorKey<B>) -> bool
    where
        B: Behavior,
    {
        !self.is_stopped() && self.validate(key).is_some()
    }

    /// 读取实例状态；stale key 或宿主已停止时返回 `None`。
    pub fn state<B>(&self, key: &BehaviorKey<B>) -> Option<&B::State>
    where
        B: Behavior,
    {
        if self.is_stopped() {
            return None;
        }
        let index = self.validate(key)?;
        let live = self.slots[index].live.as_ref()?;
        live.state.downcast_ref()
    }

    /// 把事件派发给一个实例。
    ///
    /// 返回报告中的命令按过渡产生顺序排列。stale key 不产生状态变化或
    /// 命令；事件在进入 host 后不再排队或延迟交付。
    ///
    /// 派发不与宿主重入：过渡拿不到 host，因此不能从过渡内部再次派发；
    /// 组合由适配器在看到命令或状态后顺序进行。
    pub fn dispatch<B>(&mut self, key: &BehaviorKey<B>, event: B::Event) -> DispatchReport<C>
    where
        B: Behavior<Command = C>,
    {
        if self.is_stopped() {
            return DispatchReport::stale();
        }
        let Some(index) = self.validate(key) else {
            return DispatchReport::stale();
        };
        let mut event = Some(event);
        let outcome = {
            let Some(live) = self.slots[index].live.as_mut() else {
                return DispatchReport::stale();
            };
            let Live { behavior, state } = live;
            behavior.dispatch(state.as_mut(), &mut event)
        };
        let ErasedDispatch {
            matched,
            changed,
            commands,
            timers,
        } = outcome;
        if !matched {
            return DispatchReport::stale();
        }
        let slot = key.slot;
        let generation = key.generation;
        let mut timers_changed = false;
        for timer in timers {
            timers_changed |= self.apply_timer(slot, generation, timer);
        }
        DispatchReport::delivered(changed, commands, timers_changed)
    }

    /// 结算所有到期计时器。
    ///
    /// 每次轮询先取到期快照（截止时间不晚于当前读数），按 `(截止时间,
    /// 插入顺序)` 排序后逐个派发；派发期间新安排的计时器即使零延迟也不在
    /// 本次轮询触发。回调不存在的实例（理论上被 stop 移除）被跳过。
    ///
    /// # Errors
    ///
    /// 宿主已被 owner cleanup 停止时返回 [`HostError::Stopped`]，计时器不会
    /// 触发。
    pub fn poll_timers(&mut self) -> Result<TimerReport<C>, HostError> {
        let tickets = self.due_timers()?;
        let mut report = TimerReport::new();
        for ticket in tickets {
            let Some(fired) = self.fire_timer(ticket)? else {
                continue;
            };
            report.fired += 1;
            report.state_changes += usize::from(fired.state_changed);
            report.commands.extend(fired.commands);
            report.timers_changed |= fired.timers_changed;
        }
        Ok(report)
    }

    /// 冻结当前到期计时器的身份，不派发事件。
    ///
    /// 结果按 `(截止时间, 插入顺序)` 排序；调用方逐项交给
    /// [`BehaviorHost::fire_timer`]。冻结后取消、替换或停止的计时器在执行时
    /// 成为 stale，不会触发旧事件；冻结期间新安排的计时器不在本批内。
    ///
    /// # Errors
    ///
    /// 宿主已被 owner cleanup 停止时返回 [`HostError::Stopped`]。
    pub fn due_timers(&self) -> Result<Vec<TimerTicket>, HostError> {
        if self.is_stopped() {
            return Err(HostError::Stopped);
        }
        let now = self.clock.now();
        // `self.timers` 始终按 `(deadline, sequence)` 升序维护，遇到首个未到期项即止。
        let mut due = Vec::new();
        for entry in &self.timers {
            if entry.deadline > now {
                break;
            }
            due.push(TimerTicket {
                slot: entry.slot,
                generation: entry.generation,
                id: entry.id,
                sequence: entry.sequence,
            });
        }
        Ok(due)
    }

    /// 按冻结身份重验并派发一个到期的计时器。
    ///
    /// 返回 `Ok(None)` 表示 ticket 已经 stale：计时器被取消、替换、实例已
    /// 停止或已由更早的调用派发。命中时报文与应用命令与 `poll_timers` 相同，
    /// 新安排的计时器即使零延迟也留到下一次轮询。
    ///
    /// # Errors
    ///
    /// 宿主已被 owner cleanup 停止时返回 [`HostError::Stopped`]。
    pub fn fire_timer(
        &mut self,
        ticket: TimerTicket,
    ) -> Result<Option<TimerDispatchReport<C>>, HostError> {
        if self.is_stopped() {
            return Err(HostError::Stopped);
        }
        let Some(index) = self.timers.iter().position(|entry| {
            entry.slot == ticket.slot
                && entry.generation == ticket.generation
                && entry.id == ticket.id
                && entry.sequence == ticket.sequence
        }) else {
            return Ok(None);
        };
        let TimerEntry {
            slot,
            generation,
            event,
            ..
        } = self.timers.remove(index);
        // 到期事件本身移除了一个计时器；即使过渡不再安排新计时器，宿主的
        // 截止唤醒也必须重算。报告因此从命中起就置位。
        let mut timers_changed = true;
        let outcome = {
            let Some(entry_slot) = self.slots.get_mut(slot as usize) else {
                return Ok(None);
            };
            if entry_slot.generation != generation {
                return Ok(None);
            }
            let Some(live) = entry_slot.live.as_mut() else {
                return Ok(None);
            };
            let Live { behavior, state } = live;
            let mut event = event;
            behavior.dispatch(state.as_mut(), event.as_mut())
        };
        let ErasedDispatch {
            matched,
            changed,
            commands,
            timers,
        } = outcome;
        if !matched {
            return Ok(None);
        }
        for timer in timers {
            timers_changed |= self.apply_timer(slot, generation, timer);
        }
        Ok(Some(TimerDispatchReport {
            state_changed: changed,
            commands,
            timers_changed,
        }))
    }

    /// 距离下一个计时器到期的剩余时间；没有计时器或宿主已停止时返回
    /// `None`。
    ///
    /// 已经过期的计时器返回 `Some(Duration::ZERO)`；适配器据此立即轮询。
    pub fn next_timeout(&self) -> Option<Duration> {
        if self.is_stopped() {
            return None;
        }
        let earliest = self.timers.first()?;
        Some(earliest.deadline.saturating_sub(self.clock.now()))
    }

    /// 停止全部实例并清空计时器；host 本身仍可继续启动新实例。
    pub fn stop_all(&mut self) {
        for slot in &mut self.slots {
            slot.live = None;
        }
        self.free.clear();
        self.free.extend(0..self.slots.len() as u32);
        self.timers.clear();
    }

    fn validate<B: Behavior>(&self, key: &BehaviorKey<B>) -> Option<usize> {
        if !Rc::ptr_eq(&self.token, &key.token) {
            return None;
        }
        let index = key.slot as usize;
        let slot = self.slots.get(index)?;
        if slot.generation != key.generation || slot.live.is_none() {
            return None;
        }
        Some(index)
    }

    /// 应用一条计时器命令；返回计时器集合是否真的变化。
    fn apply_timer(&mut self, slot: u32, generation: u64, timer: ErasedTimerCommand) -> bool {
        match timer {
            ErasedTimerCommand::Set { id, after, event } => {
                let deadline = self.clock.now().saturating_add(after);
                self.timers.retain(|entry| {
                    !(entry.slot == slot && entry.generation == generation && entry.id == id)
                });
                self.sequence = self.sequence.wrapping_add(1);
                let key = (deadline, self.sequence);
                let pos = self
                    .timers
                    .partition_point(|entry| (entry.deadline, entry.sequence) <= key);
                self.timers.insert(
                    pos,
                    TimerEntry {
                        slot,
                        generation,
                        id,
                        deadline,
                        sequence: self.sequence,
                        event,
                    },
                );
                true
            }
            ErasedTimerCommand::Cancel { id } => {
                let before = self.timers.len();
                self.timers.retain(|entry| {
                    !(entry.slot == slot && entry.generation == generation && entry.id == id)
                });
                self.timers.len() != before
            }
        }
    }
}

impl<C, Clk: Clock> fmt::Debug for BehaviorHost<C, Clk> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BehaviorHost")
            .field("behaviors", &self.behavior_count())
            .field("timers", &self.timer_count())
            .field("stopped", &self.is_stopped())
            .finish_non_exhaustive()
    }
}
