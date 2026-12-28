//! 截止来源登记、聚合查询与有界 tick。
//!
//! 运行时只登记“截止来源”，不复制行为状态：来源自己保存计时器或队列，
//! 运行时只要求它回答下一截止、冻结本轮到期项并逐项执行。查询、冻结与
//! 执行都发生在 `State` 借用之外，来源不能用闭包反向持有 runtime。
//!
//! tick 的不变量：
//!
//! - 入口采样一次时钟；所有来源先完成准备，才运行第一个回调。新安排的
//!   零延迟工作不在本轮执行。
//! - 每条冻结项执行前重验登记、owner 与窗口 activation；注销、取消、替换
//!   或前序回调造成的失效只让该项成为 stale。
//! - 来源任一入口失败或 panic 只把该登记标为 Faulted；其它来源继续，已执行
//!   工作不重放，剩余冻结项不再执行。预算耗尽不同于失败：未执行的到期项
//!   留在来源里，下一轮重新冻结。
//! - [`TurnReport::changed`](super::TurnReport::changed) 只按已提交帧判定；
//!   调度修订号是独立信号，供宿主重新安排唤醒。

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::rc::{Rc, Weak};
use std::time::Duration;

use zenui_core::{PanicInfo, catch_panic};

use crate::task::TaskStatus;

use super::turn::turn_error_from_mount;
use super::*;

/// 一次截止工作的来源身份。
///
/// 内部来源覆盖长按与应用延迟任务；组件登记来源携带 runtime、槽位与不会
/// 复用的代际。错误与诊断据此指向具体来源，而不是只报“某个计时器失败”。
#[non_exhaustive]
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum DeadlineSourceId {
    /// 手势长按；截止来自按下时刻与手势设置。
    LongPress,
    /// `TaskScope::spawn_after` 登记的应用延迟任务。
    ScheduledTasks,
    /// 组件挂载期登记的来源。
    Registered {
        /// 所属 runtime。
        runtime: u32,
        /// 登记槽位；槽位会复用，必须与代际一起比较。
        slot: u32,
        /// 不重复的登记代际。
        generation: u64,
    },
}

impl fmt::Display for DeadlineSourceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LongPress => f.write_str("long-press deadline"),
            Self::ScheduledTasks => f.write_str("scheduled tasks"),
            Self::Registered {
                runtime,
                slot,
                generation,
            } => write!(f, "deadline source {runtime}:{slot}:{generation}"),
        }
    }
}

/// 失效发生在来源协议的哪个入口。
#[non_exhaustive]
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum DeadlinePhase {
    /// 下一截止查询。
    Query,
    /// 到期集合冻结。
    Prepare,
    /// 冻结项执行。
    Execute,
}

impl fmt::Display for DeadlinePhase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Query => f.write_str("query"),
            Self::Prepare => f.write_str("prepare"),
            Self::Execute => f.write_str("execute"),
        }
    }
}

/// 来源返回的 typed 失败。
///
/// `Stopped` 是生命周期结束（宿主或队列已经释放），runtime 注销登记而不
/// 报告故障；`Failed` 让登记转为 Faulted，必须由适配器在合法处理器里注销
/// 旧登记、重建状态后重新登记。
#[non_exhaustive]
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum DeadlineSourceError {
    /// 来源已经停止；runtime 静默注销该登记。
    Stopped,
    /// 来源内部失败；摘要保留固定操作名与开发者消息。
    Failed {
        /// 发生失败的操作，例如 `"poll toast timers"`。
        operation: &'static str,
        /// 开发者可读的失败原因。
        message: String,
    },
}

impl DeadlineSourceError {
    /// 构造一条内部失败。
    pub fn failed(operation: &'static str, message: impl Into<String>) -> Self {
        Self::Failed {
            operation,
            message: message.into(),
        }
    }
}

impl fmt::Display for DeadlineSourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stopped => f.write_str("the deadline source is stopped"),
            Self::Failed { operation, message } => write!(f, "{operation}: {message}"),
        }
    }
}

impl std::error::Error for DeadlineSourceError {}

/// [`DeadlineSource::prepare`] 冻结的到期项数。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PreparedDeadlines {
    due: u32,
}

impl PreparedDeadlines {
    /// 冻结至少一项到期工作。
    ///
    /// # Panics
    ///
    /// `due` 为零时 panic：没有到期项应返回 `None`，不能用空批次参与排序。
    pub fn new(due: u32) -> Self {
        assert!(due > 0, "a prepared deadline batch is never empty");
        Self { due }
    }

    /// 冻结的到期项数。
    pub const fn due(self) -> u32 {
        self.due
    }
}

/// 组件登记的截止来源。
///
/// 查询必须只读；准备只冻结到期身份，不运行行为过渡或用户回调；执行由
/// runtime 在 Event turn 中逐项调用，并在每次调用前重验登记。实现者通常
/// 在内部保存冻结集合；每次 [`DeadlineSource::execute_next`] 消费（执行或
/// 跳过 stale）一项，返回 `true` 表示还有冻结项。
pub trait DeadlineSource {
    /// 距离下一项可执行工作的剩余时间；没有工作或全部暂停时返回 `None`。
    ///
    /// 查询不改变来源状态。已经到期返回零。
    fn next_timeout(&mut self) -> Result<Option<Duration>, DeadlineSourceError>;

    /// 冻结本轮到期项；返回 `None` 表示当前没有到期工作。
    ///
    /// 冻结只保存身份与顺序，不运行行为过渡或用户回调。重复调用替换上一次
    /// 未执行完的冻结集合；已取消或替换的项在执行时会成为 stale。
    fn prepare(&mut self) -> Result<Option<PreparedDeadlines>, DeadlineSourceError>;

    /// 执行或跳过一项冻结工作；返回是否还有冻结项。
    ///
    /// 返回 `Ok(false)` 表示冻结集合已经耗尽。来源必须按自己的确定性顺序
    /// 逐项处理，并在每项前重验内部计时器版本。
    fn execute_next(&mut self) -> Result<bool, DeadlineSourceError>;
}

impl<T: DeadlineSource + ?Sized> DeadlineSource for Box<T> {
    fn next_timeout(&mut self) -> Result<Option<Duration>, DeadlineSourceError> {
        (**self).next_timeout()
    }

    fn prepare(&mut self) -> Result<Option<PreparedDeadlines>, DeadlineSourceError> {
        (**self).prepare()
    }

    fn execute_next(&mut self) -> Result<bool, DeadlineSourceError> {
        (**self).execute_next()
    }
}

/// 一次来源失效的 typed 记录。
#[non_exhaustive]
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum DeadlineFaultKind {
    /// 来源返回了 typed 失败。
    Source(DeadlineSourceError),
    /// 来源入口 panic 被 contain。
    Panicked(PanicInfo),
}

/// 带来源身份与入口阶段的失效。
#[non_exhaustive]
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct DeadlineFault {
    source: DeadlineSourceId,
    phase: DeadlinePhase,
    kind: DeadlineFaultKind,
}

impl DeadlineFault {
    pub(crate) fn new(
        source: DeadlineSourceId,
        phase: DeadlinePhase,
        kind: DeadlineFaultKind,
    ) -> Self {
        Self {
            source,
            phase,
            kind,
        }
    }

    /// 出错的来源。
    pub const fn source(&self) -> DeadlineSourceId {
        self.source
    }

    /// 出错时所在的协议入口。
    pub const fn phase(&self) -> DeadlinePhase {
        self.phase
    }

    /// 具体的 typed 原因。
    pub const fn kind(&self) -> &DeadlineFaultKind {
        &self.kind
    }
}

impl fmt::Display for DeadlineFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            DeadlineFaultKind::Source(error) => {
                write!(f, "deadline source failed during {}: {error}", self.phase)
            }
            DeadlineFaultKind::Panicked(panic) => write!(
                f,
                "deadline source panicked during {}: {}",
                self.phase,
                panic.message()
            ),
        }
    }
}

impl std::error::Error for DeadlineFault {}

/// 一次宿主聚合查询的结果。
///
/// 失败的登记已经被标为 Faulted（不再参与后续查询），并同时记录为
/// [`RuntimeDiagnostic::DeadlineFault`]。`next_timeout` 仍给出其余来源的
/// 最早剩余时间，宿主不会因为一个来源失效而丢掉其它唤醒。
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct ScheduleQuery {
    next: Option<Duration>,
    faults: Vec<DeadlineFault>,
}

impl ScheduleQuery {
    /// 所有仍可执行来源的最早剩余时间；没有工作或全部暂停时为 `None`。
    pub const fn next_timeout(&self) -> Option<Duration> {
        self.next
    }

    /// 查询期间失效的来源；每个来源至多一条。
    pub fn faults(&self) -> &[DeadlineFault] {
        &self.faults
    }

    /// 查询是否没有失效。
    pub fn is_ok(&self) -> bool {
        self.faults.is_empty()
    }
}

/// 一个已登记截止来源的句柄。
///
/// 句柄由 runtime 身份、槽位与不重复的代际组成，另持 runtime 状态弱引用。
/// 注销幂等；旧代际不会命中复用槽位上的新登记。句柄不延长 owner 寿命：
/// owner 释放、挂载失败、窗口最终关闭或 quit 都会让登记自动失效。
#[derive(Clone)]
pub struct DeadlineRegistration {
    id: RegisteredSource,
    state: Weak<RefCell<State>>,
}

/// 登记身份；与公开 [`DeadlineSourceId::Registered`] 同源。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct RegisteredSource {
    pub(crate) runtime: u32,
    pub(crate) slot: u32,
    pub(crate) generation: u64,
}

impl RegisteredSource {
    pub(crate) fn id(self) -> DeadlineSourceId {
        DeadlineSourceId::Registered {
            runtime: self.runtime,
            slot: self.slot,
            generation: self.generation,
        }
    }
}

impl DeadlineRegistration {
    pub(crate) fn new(
        runtime: u32,
        slot: u32,
        generation: u64,
        state: Weak<RefCell<State>>,
    ) -> Self {
        Self {
            id: RegisteredSource {
                runtime,
                slot,
                generation,
            },
            state,
        }
    }

    /// 所属 runtime。
    pub const fn runtime_id(&self) -> u32 {
        self.id.runtime
    }

    /// 登记是否仍存活且未失效。
    pub fn is_live(&self) -> bool {
        let Some(state) = self.state.upgrade() else {
            return false;
        };
        let Ok(state) = state.try_borrow() else {
            return false;
        };
        state.deadline_source_is_current(self.id)
    }

    /// 注销登记；重复调用与过期代际都是无操作。
    ///
    /// 来源对象在 runtime 借用之外析构，来源捕获的用户值析构 panic 收敛为
    /// cleanup 诊断。
    pub fn unregister(&self) {
        let Some(state) = self.state.upgrade() else {
            return;
        };
        {
            let Ok(mut state) = state.try_borrow_mut() else {
                return;
            };
            if state.unregister_deadline_source(self.id) {
                state.bump_deadline_revision();
            }
        }
        crate::runtime::drain_disposals(&state);
    }

    /// 标记该来源的下一截止、取消状态或可执行性已经变化。
    ///
    /// 这不是可见变化证据：只推进调度修订号，让宿主重新查询唯一截止唤醒。
    /// 暂停/恢复、替换计时器等没有可见帧变化的入口也必须调用它。
    ///
    /// 返回 `false` 表示唤醒没有布置：runtime 已释放、登记已注销或
    /// Faulted，或者 State 正被借用（例如在状态借用内调用）。调用方不能
    /// 把 `false` 当作“截止没有变化”。
    pub fn note_schedule_changed(&self) -> bool {
        let Some(state) = self.state.upgrade() else {
            return false;
        };
        let Ok(mut state) = state.try_borrow_mut() else {
            return false;
        };
        if !state.deadline_source_is_current(self.id) {
            return false;
        }
        state.bump_deadline_revision();
        true
    }
}

impl fmt::Debug for DeadlineRegistration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeadlineRegistration")
            .field("source", &self.id.id())
            .field("live", &self.is_live())
            .finish()
    }
}

struct DeadlineEntry {
    generation: u64,
    order: u64,
    owner: u32,
    tree: Option<TreeSlot>,
    source: Rc<RefCell<Box<dyn DeadlineSource>>>,
    faulted: bool,
}

/// 运行时截止来源登记表。
#[derive(Default)]
pub(crate) struct DeadlineRegistry {
    entries: BTreeMap<u32, DeadlineEntry>,
    free: Vec<u32>,
    next_generation: u64,
    next_order: u64,
    revision: u64,
}

/// 查询阶段取得的来源快照；借用之外逐项调用。
struct DeadlineSnapshot {
    id: RegisteredSource,
    source: Rc<RefCell<Box<dyn DeadlineSource>>>,
    order: u64,
}

enum PreparedWork {
    LongPress {
        due: u32,
    },
    Tasks {
        due: u32,
        ids: VecDeque<u32>,
    },
    Registered {
        id: RegisteredSource,
        source: Rc<RefCell<Box<dyn DeadlineSource>>>,
        due: u32,
        order: u64,
    },
}

impl PreparedWork {
    fn due(&self) -> u32 {
        match self {
            Self::LongPress { due } | Self::Tasks { due, .. } | Self::Registered { due, .. } => {
                *due
            }
        }
    }

    fn order(&self) -> u64 {
        match self {
            Self::LongPress { .. } => 0,
            Self::Tasks { .. } => 1,
            Self::Registered { order, .. } => order.saturating_add(2),
        }
    }
}

impl DeadlineRegistry {
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    /// 注销一个槽位代际；返回要移交到借用之外析构的来源对象。
    pub(crate) fn remove(
        &mut self,
        slot: u32,
        generation: u64,
    ) -> Option<Rc<RefCell<Box<dyn DeadlineSource>>>> {
        let entry = self.entries.get(&slot)?;
        if entry.generation != generation {
            return None;
        }
        let entry = self.entries.remove(&slot)?;
        self.free.push(slot);
        Some(entry.source)
    }
}

impl State {
    /// 登记一个组件来源；返回登记身份，句柄由调用方构造。
    pub(crate) fn register_deadline(
        &mut self,
        owner: Owner,
        source: Box<dyn DeadlineSource>,
    ) -> Result<RegisteredSource, CreationError> {
        if owner.runtime_id() != self.id {
            return Err(CreationError::WrongRuntime);
        }
        if self.disposing > 0 {
            return Err(CreationError::Cleanup);
        }
        if matches!(self.phase, Phase::Memo) {
            return Err(CreationError::ForbiddenPhase { phase: self.phase });
        }
        let owner_slot = owner.slot();
        let Some(record) = self.owners.get(&owner_slot) else {
            return Err(CreationError::StaleOwner);
        };
        if record.disposed {
            return Err(CreationError::StaleOwner);
        }
        let tree = record.tree.or(self.building_tree);
        let generation = self.deadline.next_generation;
        self.deadline.next_generation = generation
            .checked_add(1)
            .expect("deadline registration generation exhausted");
        let order = self.deadline.next_order;
        self.deadline.next_order = order.saturating_add(1);
        let slot = match self.deadline.free.pop() {
            Some(slot) => slot,
            None => u32::try_from(self.deadline.entries.len())
                .expect("deadline source slot space exhausted"),
        };
        self.deadline.entries.insert(
            slot,
            DeadlineEntry {
                generation,
                order,
                owner: owner_slot,
                tree,
                source: Rc::new(RefCell::new(source)),
                faulted: false,
            },
        );
        if let Some(record) = self.owners.get_mut(&owner_slot) {
            record.resources.push(Resource::Deadline(slot, generation));
        }
        // 新来源可能立即有截止；宿主必须重新核对唯一唤醒，即使本次登记
        // 没有可见帧变化。挂载首批登记发生在宿主接管前，通知是空操作。
        self.bump_deadline_revision();
        Ok(RegisteredSource {
            runtime: self.id,
            slot,
            generation,
        })
    }

    /// 注销一个登记；代际不匹配时无操作并返回 `false`。
    pub(crate) fn unregister_deadline_source(&mut self, id: RegisteredSource) -> bool {
        if id.runtime != self.id {
            return false;
        }
        let Some(entry) = self.deadline.entries.get(&id.slot) else {
            return false;
        };
        if entry.generation != id.generation {
            return false;
        }
        let entry_owner = self
            .deadline
            .entries
            .get(&id.slot)
            .map(|entry| entry.owner)
            .expect("the entry was just validated");
        let Some(source) = self.deadline.remove(id.slot, id.generation) else {
            return false;
        };
        if let Some(owner) = self.owners.get_mut(&entry_owner) {
            owner.resources.retain(|resource| {
                !matches!(resource, Resource::Deadline(slot, generation)
                    if *slot == id.slot && *generation == id.generation)
            });
        }
        self.pending_value_drops
            .push(crate::reactive::value_slot::PendingDrop::BoxAny(Box::new(
                source,
            )));
        true
    }

    pub(crate) fn deadline_source_is_current(&self, id: RegisteredSource) -> bool {
        id.runtime == self.id
            && self
                .deadline
                .entries
                .get(&id.slot)
                .is_some_and(|entry| entry.generation == id.generation && !entry.faulted)
    }

    pub(crate) fn bump_deadline_revision(&mut self) {
        self.deadline.revision = self.deadline.revision.wrapping_add(1);
        // 回调在 State 借用内运行；契约只允许线程安全、不能访问 runtime 的
        // 通知动作（生产宿主投递一条私有消息）。panic 被 contain，不影响
        // 本次 turn。
        let callback = self
            .schedule_wake_callback
            .read()
            .ok()
            .and_then(|slot| slot.clone());
        if let Some(callback) = callback {
            let _ = catch_panic(|| callback());
        }
    }

    /// 登记待决关闭 epoch 并推进调度修订号。
    pub(super) fn insert_close_epoch(&mut self, parent: &'static str, epoch: CloseEpoch) {
        self.close_epochs.insert(parent, epoch);
        self.bump_deadline_revision();
    }

    /// 取出待决关闭 epoch；状态真实变化时推进调度修订号。
    pub(super) fn take_close_epoch(&mut self, parent: &'static str) -> Option<CloseEpoch> {
        let epoch = self.close_epochs.remove(parent);
        if epoch.is_some() {
            self.bump_deadline_revision();
        }
        epoch
    }

    fn deadline_source_active(&self, entry: &DeadlineEntry) -> bool {
        match entry.tree {
            None => true,
            Some(tree) => self.tree_accepts_deadline_work(tree),
        }
    }

    /// 该树当前是否参与截止聚合；根树挂载即参与，窗口要求可见且没有待决关闭。
    pub(crate) fn tree_accepts_deadline_work(&self, tree: TreeSlot) -> bool {
        match tree {
            TreeSlot::Root => self.trees.contains_key(&TreeSlot::Root),
            TreeSlot::Window(key) => self.window_accepts_input(key),
        }
    }

    fn deadline_snapshots(&self) -> Vec<DeadlineSnapshot> {
        let mut snapshots: Vec<DeadlineSnapshot> = self
            .deadline
            .entries
            .iter()
            .filter(|(_, entry)| !entry.faulted && self.deadline_source_active(entry))
            .map(|(slot, entry)| DeadlineSnapshot {
                id: RegisteredSource {
                    runtime: self.id,
                    slot: *slot,
                    generation: entry.generation,
                },
                source: Rc::clone(&entry.source),
                order: entry.order,
            })
            .collect();
        snapshots.sort_by_key(|snapshot| snapshot.order);
        snapshots
    }

    fn deadline_source_faulted(&mut self, id: RegisteredSource) {
        if let Some(entry) = self.deadline.entries.get_mut(&id.slot)
            && entry.generation == id.generation
            && !entry.faulted
        {
            entry.faulted = true;
            self.bump_deadline_revision();
        }
    }

    fn long_press_timeout(&self) -> Option<Duration> {
        let now = self.runtime_now();
        let allowed = self.deadline_trees();
        self.pointer.gesture.next_timeout(now, &allowed)
    }

    fn scheduled_task_timeout(&self) -> Option<Duration> {
        let now = self.runtime_now();
        self.scheduled_task_timeout_at(now)
    }

    pub(crate) fn runtime_now(&self) -> Duration {
        self.clock.now()
    }

    fn deadline_trees(&self) -> BTreeSet<TreeSlot> {
        let mut trees = BTreeSet::new();
        if self.trees.contains_key(&TreeSlot::Root) {
            trees.insert(TreeSlot::Root);
        }
        for key in self.windows.keys() {
            let tree = TreeSlot::Window(key);
            if self.tree_accepts_deadline_work(tree) {
                trees.insert(tree);
            }
        }
        trees
    }

    fn prepare_long_press(&mut self) -> u32 {
        let now = self.runtime_now();
        let allowed = self.deadline_trees();
        self.pointer.gesture.prepare_due(now, &allowed)
    }

    fn prepare_scheduled_tasks(&mut self) -> (u32, VecDeque<u32>) {
        let now = self.runtime_now();
        let mut ids = VecDeque::new();
        for (id, record) in &self.tasks {
            if record.status == TaskStatus::Scheduled
                && record.deadline.is_some_and(|deadline| deadline <= now)
                && self.task_target_live(record.owner)
            {
                ids.push_back(*id);
            }
        }
        (ids.len() as u32, ids)
    }
}

impl Runtime {
    /// 聚合查询：来源方法在 State 借用之外调用。
    ///
    /// 内部来源（长按、延迟任务）不运行用户代码，在借用内读取；组件来源的
    /// `next_timeout` 在借用外逐项调用，失败或 panic 只标记该登记。
    fn deadline_query(&mut self) -> ScheduleQuery {
        let snapshots = self.state.borrow().deadline_snapshots();
        let mut next = None;
        let mut faults = Vec::new();
        for snapshot in snapshots {
            let outcome = catch_panic(|| snapshot.source.borrow_mut().next_timeout());
            match outcome {
                Ok(Ok(timeout)) => {
                    if let Some(timeout) = timeout
                        && next.is_none_or(|current| timeout < current)
                    {
                        next = Some(timeout);
                    }
                }
                Ok(Err(DeadlineSourceError::Stopped)) => {
                    let mut state = self.state.borrow_mut();
                    if state.unregister_deadline_source(snapshot.id) {
                        state.bump_deadline_revision();
                    }
                }
                Ok(Err(error)) => {
                    let fault = DeadlineFault::new(
                        snapshot.id.id(),
                        DeadlinePhase::Query,
                        DeadlineFaultKind::Source(error),
                    );
                    let mut state = self.state.borrow_mut();
                    state.deadline_source_faulted(snapshot.id);
                    faults.push(fault);
                }
                Err(panic) => {
                    let fault = DeadlineFault::new(
                        snapshot.id.id(),
                        DeadlinePhase::Query,
                        DeadlineFaultKind::Panicked(panic),
                    );
                    let mut state = self.state.borrow_mut();
                    state.deadline_source_faulted(snapshot.id);
                    faults.push(fault);
                }
            }
        }
        let state = self.state.borrow();
        let internal = [state.long_press_timeout(), state.scheduled_task_timeout()];
        drop(state);
        for timeout in internal.into_iter().flatten() {
            next = Some(next.map_or(timeout, |current| current.min(timeout)));
        }
        ScheduleQuery { next, faults }
    }

    /// 只读时钟句柄。
    ///
    /// 句柄在 turn 内读取外层 turn 的固定读数，turn 外读取来源当前值。
    pub fn clock(&self) -> crate::clock::RuntimeClock {
        self.state.borrow().clock.clone()
    }

    /// 当前读数；与 [`Self::clock`] 的 `now()` 同源。
    pub fn now(&self) -> Duration {
        self.clock().now()
    }

    /// 假时钟的共享推进句柄；生产 runtime 返回 `None`。
    ///
    /// headless 测试在每次派发前推进读数，然后调用 [`Runtime::dispatch_tick`]
    /// 结算到期工作。生产来源没有可推进入口，返回 `None` 而不是制造第二套
    /// 时间权威。
    pub fn fake_clock(&self) -> Option<crate::FakeClock> {
        self.state.borrow().clock.fake_handle()
    }

    /// 在显式 owner 上登记一个截止来源；headless 与系统适配器使用。
    ///
    /// 与 [`crate::MountCx::register_deadline_source`] 共享所有权语义：
    /// 登记随 owner 释放注销，结构 staging 失败会回滚。`source` 的实现必须
    /// 自行保存冻结集合；runtime 在每次 tick 调用 `prepare`，再逐项调用
    /// `execute_next`。
    pub fn register_deadline_source(
        &mut self,
        owner: Owner,
        source: impl DeadlineSource + 'static,
    ) -> Result<DeadlineRegistration, CreationError> {
        if owner.runtime_id() != self.state.borrow().id {
            return Err(CreationError::WrongRuntime);
        }
        let id = {
            let mut state = self.state.borrow_mut();
            state.register_deadline(owner, Box::new(source))?
        };
        crate::runtime::drain_disposals(&self.state);
        Ok(DeadlineRegistration::new(
            id.runtime,
            id.slot,
            id.generation,
            Rc::downgrade(&self.state),
        ))
    }

    /// 注销一个截止来源；重复调用与旧代际是无操作。
    ///
    /// 句柄属于另一个 runtime 时不产生任何效果；登记身份只在创建它的
    /// runtime 内有效。
    pub fn unregister_deadline_source(&mut self, registration: &DeadlineRegistration) {
        if registration.runtime_id() != self.state.borrow().id {
            return;
        }
        registration.unregister();
    }

    /// 当前调度修订号；来源登记、注销、可执行性变化与 tick 结算会推进它。
    ///
    /// 它与呈现 revision 相互独立：暂停/恢复计时可能没有可见帧变化，但仍
    /// 需要宿主重新安排唯一截止唤醒。
    pub fn schedule_revision(&self) -> u64 {
        self.state.borrow().deadline.revision()
    }

    /// 聚合查询下一次截止唤醒的剩余时间。
    ///
    /// 整次查询采样一次时钟，所有来源共用该读数。查询失败的来源被标为
    /// Faulted、记录 [`RuntimeDiagnostic::DeadlineFault`]，不再参与后续查询；
    /// 其余来源的最早剩余时间仍通过 [`ScheduleQuery::next_timeout`] 返回。
    /// 宿主在 turn 外调用；查询不运行来源的行为过渡或用户回调。
    pub fn next_timeout(&mut self) -> ScheduleQuery {
        let _sample = crate::clock::sample_runtime(&self.state);
        self.deadline_query()
    }

    /// 结算到期的行为计时器、长按与应用延迟任务。
    ///
    /// 一次 tick 是有界的 Event turn：入口采样一次时钟，冻结所有来源的到期
    /// 集合后才运行第一个回调；每条冻结项执行前重验登记、owner 与窗口
    /// activation。新安排的工作（包括零延迟）留到下一轮。
    ///
    /// 没有到期工作且没有来源故障时不开启写入 turn，返回空报告；来源查询
    /// 或准备失败即使没有工作也进入 [`TurnReport::errors`]。来源失败只影响
    /// 自身，已消费工作不重放；预算耗尽时未执行的有效工作保留到下一轮。
    ///
    /// # Errors
    ///
    /// 在事件/交付处理器内调用返回 [`DispatchError::Reentrant`]。
    pub fn dispatch_tick(&mut self) -> Result<TurnReport, DispatchError> {
        {
            let state = self.state.borrow();
            if matches!(
                state.phase,
                Phase::Event | Phase::Delivery | Phase::Binding | Phase::Memo
            ) {
                return Err(DispatchError::Reentrant);
            }
        }
        let _sample = crate::clock::sample_runtime(&self.state);
        // 查询与准备都在 State 借用和写入 turn 之外完成。
        let query = self.deadline_query();
        let mut faults = query.faults;
        let mut prepared = Vec::new();
        {
            // 内部来源不运行用户代码，可以在借用内冻结。
            let mut state = self.state.borrow_mut();
            let gesture_due = state.prepare_long_press();
            if gesture_due > 0 {
                prepared.push(PreparedWork::LongPress { due: gesture_due });
            }
            let (task_due, task_ids) = state.prepare_scheduled_tasks();
            if task_due > 0 {
                prepared.push(PreparedWork::Tasks {
                    due: task_due,
                    ids: task_ids,
                });
            }
        }
        // 组件来源的 prepare 在借用外调用；失败只标记该登记。
        let snapshots = self.state.borrow().deadline_snapshots();
        for snapshot in snapshots {
            let outcome = catch_panic(|| snapshot.source.borrow_mut().prepare());
            match outcome {
                Ok(Ok(Some(batch))) => prepared.push(PreparedWork::Registered {
                    id: snapshot.id,
                    source: snapshot.source,
                    due: batch.due(),
                    order: snapshot.order,
                }),
                Ok(Ok(None)) => {}
                Ok(Err(DeadlineSourceError::Stopped)) => {
                    let mut state = self.state.borrow_mut();
                    if state.unregister_deadline_source(snapshot.id) {
                        state.bump_deadline_revision();
                    }
                }
                Ok(Err(error)) => {
                    let fault = DeadlineFault::new(
                        snapshot.id.id(),
                        DeadlinePhase::Prepare,
                        DeadlineFaultKind::Source(error),
                    );
                    let mut state = self.state.borrow_mut();
                    state.deadline_source_faulted(snapshot.id);
                    faults.push(fault);
                }
                Err(panic) => {
                    let fault = DeadlineFault::new(
                        snapshot.id.id(),
                        DeadlinePhase::Prepare,
                        DeadlineFaultKind::Panicked(panic),
                    );
                    let mut state = self.state.borrow_mut();
                    state.deadline_source_faulted(snapshot.id);
                    faults.push(fault);
                }
            }
        }
        prepared.sort_by_key(|work| work.order());

        // 来源的 due 计数来自公开 trait；饱和求和保证极端计数只在预算处
        // 被截断，不会在 debug 构建里溢出 panic 或回绕成空批次。
        let work = prepared
            .iter()
            .map(PreparedWork::due)
            .fold(0_u32, u32::saturating_add);
        if work == 0 {
            let mut report = TurnReport::default();
            for fault in faults {
                report.push_error(TurnError::Schedule(fault));
            }
            return Ok(report);
        }

        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let frames = CommittedFrameBaseline::capture();
            let writes_before = with_state(State::write_witness);
            let mut report = TurnReport::default();
            for fault in faults {
                report.push_error(TurnError::Schedule(fault));
            }
            let _phase = self.enter_event_phase();
            let mut budget = TurnBudget::DEFAULT.handlers;
            let mut dispatch_error = None;

            for work in prepared {
                if budget == 0 || with_state(|state| state.turn.budget_exceeded) {
                    if budget == 0 {
                        // 还有冻结项未执行：与普通 turn 一样把预算超限计入
                        // 报告，未执行工作留在来源里由下一轮重新冻结。
                        with_state(|state| state.turn.budget_exceeded = true);
                    }
                    break;
                }
                match work {
                    PreparedWork::LongPress { due } => {
                        for _ in 0..due {
                            if budget == 0 {
                                break;
                            }
                            let next = with_state(|state| state.pointer.gesture.execute_next());
                            let Some((tree, emit)) = next else {
                                break;
                            };
                            budget = budget.saturating_sub(1);
                            if !with_state(|state| state.tree_accepts_deadline_work(tree)) {
                                continue;
                            }
                            self.suppress_pointer_click_sequence(emit.pointer_id);
                            match self.dispatch_gesture_emit(tree, emit, &mut report) {
                                Ok(_) => {}
                                Err(error) => {
                                    dispatch_error = Some(error);
                                    break;
                                }
                            }
                        }
                        if dispatch_error.is_some() {
                            break;
                        }
                    }
                    PreparedWork::Tasks { ids, .. } => {
                        for id in ids {
                            if budget == 0 || with_state(|state| state.turn.budget_exceeded) {
                                if budget == 0 {
                                    with_state(|state| state.turn.budget_exceeded = true);
                                }
                                break;
                            }
                            budget = budget.saturating_sub(1);
                            match self.start_scheduled_task(id) {
                                Ok(()) => {}
                                Err(fault) => {
                                    report.push_error(TurnError::Schedule(fault));
                                }
                            }
                        }
                    }
                    PreparedWork::Registered {
                        id, source, due, ..
                    } => {
                        for _ in 0..due {
                            if budget == 0 || with_state(|state| state.turn.budget_exceeded) {
                                if budget == 0 {
                                    with_state(|state| state.turn.budget_exceeded = true);
                                }
                                break;
                            }
                            if !with_state(|state| state.deadline_source_is_current(id)) {
                                break;
                            }
                            budget = budget.saturating_sub(1);
                            let outcome = catch_panic(|| {
                                let mut source = source.borrow_mut();
                                source.execute_next()
                            });
                            match outcome {
                                Ok(Ok(true)) => {}
                                Ok(Ok(false)) => break,
                                Ok(Err(DeadlineSourceError::Stopped)) => {
                                    with_state(|state| {
                                        if state.unregister_deadline_source(id) {
                                            state.bump_deadline_revision();
                                        }
                                    });
                                    break;
                                }
                                Ok(Err(error)) => {
                                    let fault = DeadlineFault::new(
                                        id.id(),
                                        DeadlinePhase::Execute,
                                        DeadlineFaultKind::Source(error),
                                    );
                                    with_state(|state| state.deadline_source_faulted(id));
                                    report.push_error(TurnError::Schedule(fault));
                                    break;
                                }
                                Err(panic) => {
                                    let fault = DeadlineFault::new(
                                        id.id(),
                                        DeadlinePhase::Execute,
                                        DeadlineFaultKind::Panicked(panic),
                                    );
                                    with_state(|state| state.deadline_source_faulted(id));
                                    report.push_error(TurnError::Schedule(fault));
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            with_state(|state| state.phase = Phase::Idle);
            // 没有已提交界面时不能调用刷新（`refresh` 会返回前置条件错误）；
            // 延迟任务与长按仍必须结算。与窗口关闭后的命令路径一致：结算
            // 延迟清理并收走本 turn 的错误与排队 Intent。
            let has_tree = with_state(|state| state.has_tree());
            let committed = if has_tree {
                self.finish_turn_committed(&mut report)
            } else {
                if let Err(error) = self.finish_command_without_ui() {
                    report.push_error(turn_error_from_mount(error));
                }
                self.drain_turn_state(&mut report);
                self.drain_queued_intents(&mut report);
                false
            };
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since_all();
            if diff.moved || (committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            with_state(|state| state.bump_deadline_revision());
            match dispatch_error {
                Some(error) => Err(error),
                None => Ok(report),
            }
        })
    }
}
