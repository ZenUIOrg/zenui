use std::any::Any;
use std::cell::RefCell;
use std::error::Error;
use std::fmt;
use std::marker::PhantomData;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::thread::JoinHandle;

use crate::context::{Phase, with_state, with_state_of};
use crate::file_dialog::{
    FileDialogError, FileDialogOutcome, FileDialogRequestError, PendingFileDialog,
};
use crate::runtime::{ReactiveError, Runtime, State, TurnError, TurnReport};
use crate::view::MountError;
use crate::window::WindowCtx;

pub(crate) type WakeCallback = Arc<dyn Fn() + Send + Sync>;

/// 任务由 worker 线程完成，还是由宿主服务完成。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TaskKind {
    Worker,
    FileDialog,
}

/// `App` 拥有的工作可以跨窗口关闭继续提交模型；
/// `Window` 拥有的工作在 activation 关闭时取消交付。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TaskOwner {
    App,
    Window(WindowCtx),
}

impl TaskOwner {
    /// 交付期间创建的 UI 资源归属其任务所有者，而不是上一次命令的 Owner。
    const fn owner_id(self) -> u32 {
        match self {
            Self::App => 0,
            Self::Window(window) => window.owner,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TaskScope {
    pub(crate) runtime: u32,
    owner: TaskOwner,
    _not_send: PhantomData<*const ()>,
}

impl TaskScope {
    pub(crate) const fn app(runtime: u32) -> Self {
        Self {
            runtime,
            owner: TaskOwner::App,
            _not_send: PhantomData,
        }
    }

    pub(crate) const fn for_window(runtime: u32, window: WindowCtx) -> Self {
        Self {
            runtime,
            owner: TaskOwner::Window(window),
            _not_send: PhantomData,
        }
    }

    pub(crate) const fn task_owner(self) -> TaskOwner {
        self.owner
    }

    /// worker 只接收可 Send 的 job；UI 句柄不满足 `Send`，在编译期被拒绝。
    ///
    /// ```compile_fail
    /// use zenui::prelude::*;
    ///
    /// fn capture_ui_handle(scope: TaskScope, draft: Signal<String>) {
    ///     let _ = scope.spawn(move || draft.get());
    /// }
    /// ```
    ///
    /// ```compile_fail
    /// use zenui::prelude::*;
    ///
    /// fn capture_store(scope: TaskScope, todos: Store) {
    ///     let _ = scope.spawn(move || todos.is_empty(Filter::All));
    /// }
    /// ```
    ///
    /// ```compile_fail
    /// use zenui::prelude::*;
    ///
    /// fn capture_window(scope: TaskScope, window: WindowCtx) {
    ///     let _ = scope.spawn(move || window.activation());
    /// }
    /// ```
    ///
    /// ```compile_fail
    /// use zenui::prelude::*;
    ///
    /// fn capture_memo(scope: TaskScope, label: Memo<String>) {
    ///     let _ = scope.spawn(move || label.get());
    /// }
    /// ```
    pub fn spawn<T, F>(self, job: F) -> Result<Task<T>, TaskError>
    where
        T: Send + 'static,
        F: FnOnce(TaskToken) -> T + Send + 'static,
    {
        if crate::context::installed_runtime().is_some_and(|current| current != self.runtime) {
            return Err(TaskError::WrongRuntime);
        }
        let TaskStart { id, sender, token } =
            with_state_of(self.runtime, |state| state.begin_task(self.owner))?;
        let wake_callback = with_state_of(self.runtime, |state| Arc::clone(&state.wake_callback));
        let cancellation = Arc::clone(&token);
        let worker = std::thread::spawn(move || {
            let outcome = catch_unwind(AssertUnwindSafe(|| job(TaskToken { cancelled: token })));
            let deliverable = outcome.is_ok();
            let message = match outcome {
                Ok(value) => WorkerMessage::Value(Box::new(value)),
                Err(_) => WorkerMessage::Panicked,
            };
            let sent = sender.send(message).is_ok();
            // 回调在结果入队之后、State 借用之外执行；已观察到取消或无法交付的结果不唤醒。
            if deliverable && sent && !cancellation.load(Ordering::SeqCst) {
                let wake = wake_callback.read().ok().and_then(|slot| slot.clone());
                if let Some(wake) = wake {
                    let _ = catch_unwind(AssertUnwindSafe(move || wake()));
                }
            }
        });
        with_state_of(self.runtime, |state| state.attach_worker(id, worker));
        Ok(Task {
            runtime: self.runtime,
            id,
            _marker: PhantomData,
            _not_send: PhantomData,
        })
    }
}

#[derive(Clone, Debug)]
pub struct TaskToken {
    cancelled: Arc<AtomicBool>,
}

impl TaskToken {
    /// 窗口关闭后，窗口所有权的工作会看到取消标志；worker 可据此提前结束。
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TaskStatus {
    Running,
    /// worker 已返回或宿主服务已给出结果，值等待 continuation 或交付检查。
    Completed,
    /// continuation 已在 delivery command turn 中执行。
    Delivered,
    /// 所属窗口在交付前关闭，或启动它的失败窗口 setup 被撤销。
    Cancelled,
    /// 完成结果在交付时因目标失效或任务已取消而被丢弃。
    Stale,
    /// worker 发生 panic；结果不会进入交付。
    Panicked,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum TaskError {
    WrongRuntime,
    /// 目标窗口 activation 已关闭；拒绝而不是空成功。
    TargetClosed,
    AlreadySettled,
    Context {
        operation: &'static str,
        phase: Phase,
    },
}

impl fmt::Display for TaskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongRuntime => {
                f.write_str("a task handle from another ZenUI Runtime cannot access this one")
            }
            Self::TargetClosed => f.write_str("the task target is no longer live"),
            Self::AlreadySettled => f.write_str("the task already has a continuation or delivery"),
            Self::Context { operation, phase } => {
                write!(f, "{operation} is not allowed during {phase:?}")
            }
        }
    }
}

impl Error for TaskError {}

/// 一次 `drive_tasks` 批次的交付报告。
///
/// 每个批次是一个 Delivery turn：后续 step 在首个失败处停止，已提交的写入
/// 在批次末统一 flush。continuation 失败、上下文 fault、写入错误、隐式
/// Signal/Memo 创建拒绝、批次末 flush 错误（多树失败、结构写入拒绝与
/// 焦点结算记录的错误）、批次末焦点/blur 处理器的 `Err`/panic、预算超限、
/// 批次末绑定读取失败（`MountError::Read`）、cleanup panic
/// （`MountError::CleanupPanicked`），以及批次内排队 Intent 的嵌套 turn
/// 报告都保留在 `errors` 中，调用方读取报告而不是把它当成会话级错误。
/// 创建拒绝不停止后续 step，即使没有挂载树也会进入报告。
/// 失败停止只作用于本批次：未运行到的 step 留在队列里，由下一次批次继续；
/// 失败不设置持久闩锁，也不会回滚已交付的 step。批次外的 pending 记录
/// （例如公开刷新留给下一次普通 turn 的 handler 错误）不会被批次或它的
/// 嵌套 Intent turn 认领。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeliveryReport {
    pub delivered: usize,
    pub discarded: usize,
    /// 批次结束时仍因所属窗口的待决关闭确认而延迟的交付数。
    ///
    /// 完成值与 continuation 留在队列里，epoch 解除后按任务顺序交付。这是
    /// 批次末的快照，只描述已经被挂起的 step；批次之后才登记的 continuation
    /// 不在其中。宿主用 [`Runtime::has_ready_delivery`] 查询当前是否还有可
    /// 交付的 step，而不是依赖这个计数。
    pub deferred: usize,
    errors: Vec<MountError>,
}

impl DeliveryReport {
    /// 本批次遇到的错误，按发生顺序。
    pub fn errors(&self) -> &[MountError] {
        &self.errors
    }

    /// 本批次是否没有错误。
    pub fn is_ok(&self) -> bool {
        self.errors.is_empty()
    }

    fn push_error(&mut self, error: MountError) {
        self.errors.push(error);
    }

    fn absorb(&mut self, mut other: Self) {
        self.delivered += other.delivered;
        self.discarded += other.discarded;
        // 延迟数是批次末的快照，不是累计值；合并时保留最后一个批次的结果。
        self.deferred = other.deferred;
        self.errors.append(&mut other.errors);
    }

    /// 合并批次内排队 Intent 的嵌套 turn 报告。
    ///
    /// `turn_errors` 是嵌套 turn 的 typed 错误；批次通道只有
    /// [`MountError`]，因此逐项转换（见 [`delivery_error`]）。delivered/
    /// discarded/deferred 不受影响：Intent 不是交付 step。
    pub(crate) fn absorb_turn(&mut self, report: TurnReport) {
        for error in report.into_errors() {
            self.push_error(delivery_error(error));
        }
    }
}

/// 把排队 Intent 的 turn 错误映射到批次通道。
///
/// 绝大多数变体有一一对应的 `MountError`。两处有意保留的压缩：
/// - `TurnError::FactoryPanicked` 无法区分原 `MountError::Panic` 与
///   `FactoryPanicked`（turn 通道已经把两者合并），统一映射为
///   `FactoryPanicked`；
/// - `TurnError::StructureWriteRejected` 不携带 operation，只能使用通用
///   占位串。
///
/// `TurnError::CloseConfirmationNotShown` 在当前 runtime 中从不构造（关闭
/// 协议使用 `WindowError`/`RuntimeDiagnostic`），保留防御性映射。
fn delivery_error(error: TurnError) -> MountError {
    match error {
        TurnError::HandlerFailed(error) => MountError::HandlerFailed(error),
        TurnError::HandlerPanicked(panic) => MountError::HandlerPanicked(panic),
        TurnError::Reactive(ReactiveError::Context { operation, phase }) => {
            MountError::Context { operation, phase }
        }
        TurnError::Reactive(ReactiveError::Write(error)) => MountError::Write(error),
        TurnError::Reactive(ReactiveError::Store(error)) => MountError::Store(error),
        TurnError::Reactive(ReactiveError::WrongStore { expected, found }) => {
            MountError::WrongStore { expected, found }
        }
        TurnError::Reactive(ReactiveError::DuplicateKey) => MountError::DuplicateKey,
        TurnError::FactoryFailed(error) => MountError::FactoryFailed(Box::new(error)),
        TurnError::FactoryPanicked(panic) => MountError::FactoryPanicked(panic),
        TurnError::CleanupPanicked(panic) => MountError::CleanupPanicked(panic),
        TurnError::StructureWriteRejected => MountError::StructureWriteRejected {
            operation: "a UI write",
        },
        TurnError::FieldFault(fault) => MountError::Read(fault),
        TurnError::Creation(error) => MountError::Creation(error),
        TurnError::CloseConfirmationNotShown { .. } => {
            MountError::Delivery("a close confirmation was not shown")
        }
        TurnError::BudgetExceeded(_) => MountError::BudgetExceeded,
    }
}

pub struct Task<T> {
    runtime: u32,
    id: u32,
    _marker: PhantomData<fn() -> T>,
    _not_send: PhantomData<*const ()>,
}

impl<T> Copy for Task<T> {}
impl<T> Clone for Task<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Task<T> {
    /// 宿主任务由运行时创建句柄；字段保持私有，调用方只能通过公开入口取得。
    pub(crate) const fn from_id(runtime: u32, id: u32) -> Self {
        Self {
            runtime,
            id,
            _marker: PhantomData,
            _not_send: PhantomData,
        }
    }
}

impl<T> fmt::Debug for Task<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Task")
            .field("runtime", &self.runtime)
            .field("id", &self.id)
            .finish()
    }
}

impl<T: Send + 'static> Task<T> {
    /// continuation 在 UI 线程的 delivery command turn 中运行；
    /// 它可以提交模型或写仍存活的 UI Signal，但不具有 worker 侧的类型入口。
    pub fn on_done<F>(self, f: F) -> Result<(), TaskError>
    where
        F: FnOnce(T) -> Result<(), MountError> + 'static,
    {
        if crate::context::installed_runtime().is_some_and(|current| current != self.runtime) {
            return Err(TaskError::WrongRuntime);
        }
        let continuation: Continuation = Box::new(move |value: Box<dyn Any + Send>| {
            let value: T = *value
                .downcast::<T>()
                .map_err(|_| MountError::Delivery("task result has a different type"))?;
            f(value)
        });
        with_state_of(self.runtime, |state| {
            state.register_continuation(self.id, continuation)
        })
    }
}

pub(crate) type Continuation = Box<dyn FnOnce(Box<dyn Any + Send>) -> Result<(), MountError>>;

pub(crate) enum WorkerMessage {
    Value(Box<dyn Any + Send>),
    Panicked,
}

pub(crate) struct TaskStart {
    id: u32,
    sender: Sender<WorkerMessage>,
    token: Arc<AtomicBool>,
}

pub(crate) struct TaskRecord {
    owner: TaskOwner,
    /// 宿主服务与 worker 使用同一交付机制，但完成入口不同。
    kind: TaskKind,
    /// 启动位置的 Owner；失败的挂载会取消在该 setup 子树中创建的任务。
    origin: Option<u32>,
    status: TaskStatus,
    token: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    receiver: Option<Receiver<WorkerMessage>>,
    completion: Option<Box<dyn Any + Send>>,
    continuation: Option<Continuation>,
}

impl TaskRecord {
    /// 接收 worker 消息；返回本次接收退役的用户值。
    ///
    /// 完成值与 continuation 都可能捕获用户 `Drop`。调用方在 `State` 借用
    /// 内接收结果，不能就地把它们析构：panic 会穿过借用并中止整批交付。
    fn accept(&mut self, message: WorkerMessage) -> Vec<Box<dyn Any>> {
        match message {
            WorkerMessage::Value(value) => match self.status {
                TaskStatus::Running => {
                    self.completion = Some(value);
                    self.status = TaskStatus::Completed;
                    Vec::new()
                }
                TaskStatus::Cancelled => {
                    self.completion = Some(value);
                    Vec::new()
                }
                // 重复或过期的结果同样是用户数据；交回调用方在借用外析构。
                _ => vec![value],
            },
            WorkerMessage::Panicked => self.reject(),
        }
    }

    /// 结果不可交付：标记 panic 并退役 completion/continuation。
    ///
    /// 返回值同样必须由调用方在 `State` 借用之外析构。
    fn reject(&mut self) -> Vec<Box<dyn Any>> {
        self.status = TaskStatus::Panicked;
        let mut deferred: Vec<Box<dyn Any>> = Vec::new();
        if let Some(completion) = self.completion.take() {
            deferred.push(completion);
        }
        if let Some(continuation) = self.continuation.take() {
            deferred.push(Box::new(continuation) as Box<dyn Any>);
        }
        deferred
    }
}

pub(crate) enum DeliveryStep {
    Discard,
    Run {
        id: u32,
        owner: u32,
        value: Box<dyn Any + Send>,
        continuation: Continuation,
    },
}

impl State {
    pub(crate) fn begin_task(&mut self, owner: TaskOwner) -> Result<TaskStart, TaskError> {
        if matches!(self.phase, Phase::Binding | Phase::Memo) {
            return Err(TaskError::Context {
                operation: "TaskScope::spawn",
                phase: self.phase,
            });
        }
        if !self.task_target_live(owner) {
            return Err(TaskError::TargetClosed);
        }
        let id = self.next_task;
        self.next_task += 1;
        let (sender, receiver) = channel();
        let token = Arc::new(AtomicBool::new(false));
        self.tasks.insert(
            id,
            TaskRecord {
                owner,
                kind: TaskKind::Worker,
                origin: self.current_owner,
                status: TaskStatus::Running,
                token: Arc::clone(&token),
                worker: None,
                receiver: Some(receiver),
                completion: None,
                continuation: None,
            },
        );
        Ok(TaskStart { id, sender, token })
    }

    /// 创建一个由宿主服务完成的任务；没有 worker channel，因此不会被当成
    /// 已断开的 worker 标记为 Panicked。
    pub(crate) fn begin_host_task(
        &mut self,
        owner: TaskOwner,
        kind: TaskKind,
    ) -> Result<u32, TaskError> {
        if matches!(self.phase, Phase::Binding | Phase::Memo) {
            return Err(TaskError::Context {
                operation: "host task",
                phase: self.phase,
            });
        }
        if !self.task_target_live(owner) {
            return Err(TaskError::TargetClosed);
        }
        let id = self.next_task;
        self.next_task += 1;
        self.tasks.insert(
            id,
            TaskRecord {
                owner,
                kind,
                origin: self.current_owner,
                status: TaskStatus::Running,
                token: Arc::new(AtomicBool::new(false)),
                worker: None,
                receiver: None,
                completion: None,
                continuation: None,
            },
        );
        Ok(id)
    }

    /// 宿主结果只写入完成值；continuation 仍由 `drive_tasks` 在 Delivery turn
    /// 中执行，且不会覆盖已有状态。
    pub(crate) fn complete_host_task(
        &mut self,
        id: u32,
        kind: TaskKind,
        value: Box<dyn Any + Send>,
    ) -> Result<(), FileDialogRequestError> {
        let Some(record) = self.tasks.get_mut(&id) else {
            return Err(FileDialogRequestError::Stale);
        };
        if record.kind != kind {
            return Err(FileDialogRequestError::Stale);
        }
        match record.status {
            TaskStatus::Running if record.completion.is_none() => {
                record.completion = Some(value);
                record.status = TaskStatus::Completed;
                Ok(())
            }
            TaskStatus::Cancelled | TaskStatus::Stale => Err(FileDialogRequestError::Stale),
            _ => Err(FileDialogRequestError::AlreadySettled),
        }
    }

    /// 锚点已经不可用时结算一个排队请求：窗口所有权取消，应用所有权把
    /// `AnchorClosed` 作为正常结果交付，避免 continuation 永远等待。
    ///
    /// 返回是否把用户值登记到了延迟析构队列。`with_state` 调用方会在借用
    /// 释放后自行 drain；直接借用 State 的调用方必须安排同一次借用之外的
    /// 析构。
    pub(crate) fn settle_orphaned_file_dialog(&mut self, pending: PendingFileDialog) -> bool {
        let deferred = {
            let Some(record) = self.tasks.get_mut(&pending.task) else {
                return false;
            };
            match record.owner {
                TaskOwner::App => {
                    if record.status == TaskStatus::Running && record.completion.is_none() {
                        record.completion = Some(Box::new(FileDialogOutcome::Failed(
                            FileDialogError::AnchorClosed,
                        )));
                        record.status = TaskStatus::Completed;
                    }
                    None
                }
                TaskOwner::Window(_) => {
                    if record.status == TaskStatus::Running {
                        record.status = TaskStatus::Cancelled;
                        record.token.store(true, Ordering::SeqCst);
                        Some((record.completion.take(), record.continuation.take()))
                    } else {
                        None
                    }
                }
            }
        };
        if let Some((completion, continuation)) = deferred {
            self.defer_value_drop(completion);
            self.defer_value_drop(continuation);
            true
        } else {
            false
        }
    }

    pub(crate) fn attach_worker(&mut self, id: u32, worker: JoinHandle<()>) {
        if let Some(record) = self.tasks.get_mut(&id) {
            record.worker = Some(worker);
        }
    }

    pub(crate) fn register_continuation(
        &mut self,
        id: u32,
        continuation: Continuation,
    ) -> Result<(), TaskError> {
        let Some((owner, status, registered)) = self
            .tasks
            .get(&id)
            .map(|record| (record.owner, record.status, record.continuation.is_some()))
        else {
            return Err(TaskError::AlreadySettled);
        };
        if !self.task_target_live(owner) {
            return Err(TaskError::TargetClosed);
        }
        if registered || !matches!(status, TaskStatus::Running | TaskStatus::Completed) {
            return Err(TaskError::AlreadySettled);
        }
        self.tasks
            .get_mut(&id)
            .expect("task is registered")
            .continuation = Some(continuation);
        Ok(())
    }

    /// 失败的窗口计划会取消在它 setup 子树中启动的所有任务，包括 app 所有权任务。
    pub(crate) fn cancel_tasks_started_under(&mut self, ancestor: u32) {
        let ids: Vec<u32> = self.tasks.keys().copied().collect();
        let mut continuations: Vec<Option<Continuation>> = Vec::new();
        for id in ids {
            let cancel = self.tasks.get(&id).is_some_and(|record| {
                matches!(record.status, TaskStatus::Running | TaskStatus::Completed)
                    && record
                        .origin
                        .is_some_and(|origin| self.owner_is_within(origin, ancestor))
            });
            if cancel {
                let record = self.tasks.get_mut(&id).expect("task is registered");
                record.status = TaskStatus::Cancelled;
                record.token.store(true, Ordering::SeqCst);
                continuations.push(record.continuation.take());
            }
        }
        for continuation in continuations {
            self.defer_value_drop(continuation);
        }
        let pending = std::mem::take(&mut self.pending_file_dialogs);
        let tasks = &self.tasks;
        self.pending_file_dialogs = pending
            .into_iter()
            .filter(|request| {
                tasks
                    .get(&request.task)
                    .is_some_and(|record| record.status == TaskStatus::Running)
            })
            .collect();
    }

    pub(crate) fn cancel_window_tasks(&mut self, key: &'static str, activation: u32) {
        let mut continuations: Vec<Option<Continuation>> = Vec::new();
        for record in self.tasks.values_mut() {
            if !matches!(record.status, TaskStatus::Running | TaskStatus::Completed) {
                continue;
            }
            if let TaskOwner::Window(window) = record.owner
                && window.key == key
                && window.activation == activation
            {
                record.status = TaskStatus::Cancelled;
                record.token.store(true, Ordering::SeqCst);
                continuations.push(record.continuation.take());
            }
        }
        // continuation 捕获用户值；析构必须发生在 State 借用之外，单条
        // panic 不能穿过 close_window/quit。
        for continuation in continuations {
            self.defer_value_drop(continuation);
        }
        let pending = std::mem::take(&mut self.pending_file_dialogs);
        let mut kept = Vec::with_capacity(pending.len());
        for request in pending {
            if request.anchor.key == key && request.anchor.activation == activation {
                // 外层的 `with_state` 在借用释放后 drain 延迟析构队列。
                let _ = self.settle_orphaned_file_dialog(request);
            } else {
                kept.push(request);
            }
        }
        self.pending_file_dialogs = kept;
    }

    fn task_target_live(&self, owner: TaskOwner) -> bool {
        match owner {
            TaskOwner::App => true,
            TaskOwner::Window(window) => {
                self.window_is_live(window.key, window.activation, window.owner)
            }
        }
    }

    /// 窗口关闭确认挂起期间，窗口所有权 continuation 不得运行，避免在
    /// Allow/Deny 结算前修改确认状态。应用所有权任务不经过这个门。
    fn task_delivery_suspended(&self, owner: TaskOwner) -> bool {
        match owner {
            TaskOwner::App => false,
            TaskOwner::Window(window) => self.window_close_pending(window),
        }
    }

    /// 已完成、已登记 continuation，但被所属窗口的关闭确认挂起的交付数。
    ///
    /// 只统计本可以立即交付的 step：目标失效或任务已取消的条目由
    /// `next_delivery` 当作丢弃处理，不属于延迟。
    pub(crate) fn suspended_delivery_count(&self) -> usize {
        self.tasks
            .values()
            .filter(|record| {
                record.status == TaskStatus::Completed
                    && record.completion.is_some()
                    && record.continuation.is_some()
                    && self.task_target_live(record.owner)
                    && self.task_delivery_suspended(record.owner)
            })
            .count()
    }

    /// 是否存在当前可以运行的交付 step（交付或丢弃）。
    ///
    /// 与 [`State::next_delivery`] 的可运行集合一致：完成值已就绪的已取消或
    /// 目标失效任务可立即丢弃；已登记 continuation、所属窗口没有待决关闭的
    /// 任务可立即交付。尚未登记 continuation 的完成值只是等待，不算就绪。
    /// 查询不改变状态。
    pub(crate) fn has_ready_delivery(&self) -> bool {
        self.tasks.values().any(|record| {
            if record.completion.is_none() || record.status == TaskStatus::Panicked {
                return false;
            }
            if record.status == TaskStatus::Cancelled || !self.task_target_live(record.owner) {
                // `next_delivery` 会在下一次驱动时把它计为丢弃。
                return true;
            }
            record.status == TaskStatus::Completed
                && record.continuation.is_some()
                && !self.task_delivery_suspended(record.owner)
        })
    }

    /// 每次只取一个可执行的交付，避免在 State 借用内调用 continuation。
    pub(crate) fn next_delivery(&mut self) -> Option<DeliveryStep> {
        let candidates: Vec<u32> = self
            .tasks
            .iter()
            .filter(|(_, record)| record.completion.is_some())
            .map(|(id, _)| *id)
            .collect();
        for id in candidates {
            let (owner, status, registered) = {
                let record = self.tasks.get(&id)?;
                (record.owner, record.status, record.continuation.is_some())
            };
            if status == TaskStatus::Panicked {
                continue;
            }
            if status == TaskStatus::Cancelled || !self.task_target_live(owner) {
                let (completion, continuation) = {
                    let record = self.tasks.get_mut(&id)?;
                    record.status = TaskStatus::Stale;
                    (record.completion.take(), record.continuation.take())
                };
                // 丢弃的完成值与 continuation 仍是用户数据；在借用之外析构。
                self.defer_value_drop(completion);
                self.defer_value_drop(continuation);
                return Some(DeliveryStep::Discard);
            }
            if registered {
                // 关闭确认挂起期间窗口所有权交付延迟到 epoch 解除；完成值与
                // continuation 留在队列里，后续批次仍按任务顺序执行。应用所有权
                // 与其他窗口不受这个 epoch 影响。
                if self.task_delivery_suspended(owner) {
                    continue;
                }
                let owner = owner.owner_id();
                let record = self.tasks.get_mut(&id)?;
                let value = record.completion.take()?;
                let continuation = record.continuation.take()?;
                return Some(DeliveryStep::Run {
                    id,
                    owner,
                    value,
                    continuation,
                });
            }
        }
        None
    }

    pub(crate) fn mark_delivered(&mut self, id: u32) {
        let deferred = self.tasks.get_mut(&id).map(|record| {
            record.status = TaskStatus::Delivered;
            record.receiver = None;
            (record.completion.take(), record.continuation.take())
        });
        if let Some((completion, continuation)) = deferred {
            self.defer_value_drop(completion);
            self.defer_value_drop(continuation);
        }
    }

    pub(crate) fn mark_panicked(&mut self, id: u32) {
        let deferred = self.tasks.get_mut(&id).map(|record| {
            record.status = TaskStatus::Panicked;
            record.receiver = None;
            (record.completion.take(), record.continuation.take())
        });
        if let Some((completion, continuation)) = deferred {
            self.defer_value_drop(completion);
            self.defer_value_drop(continuation);
        }
    }

    /// 非阻塞地接收已经返回的 worker 结果，供真实事件循环轮询。
    pub(crate) fn accept_ready_tasks(&mut self) {
        let mut deferred: Vec<Box<dyn Any>> = Vec::new();
        for record in self.tasks.values_mut() {
            if record.completion.is_some() || record.receiver.is_none() {
                continue;
            }
            let outcome = record.receiver.as_ref().expect("checked").try_recv();
            match outcome {
                Ok(message) => {
                    record.receiver = None;
                    deferred.extend(record.accept(message));
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    record.receiver = None;
                    deferred.extend(record.reject());
                }
            }
        }
        // `with_state` 在借用释放后析构这些值；单条 panic 收敛为诊断。
        for value in deferred {
            self.defer_value_drop(Some(value));
        }
    }
}

/// continuation 可能 panic；恢复执行上下文不能依赖调用方正常返回。
struct DeliveryContext {
    state: Rc<RefCell<State>>,
    owner: Option<u32>,
    read_only: u32,
    phase: Phase,
}

impl Drop for DeliveryContext {
    fn drop(&mut self) {
        if let Ok(mut state) = self.state.try_borrow_mut() {
            state.current_owner = self.owner;
            state.read_only = self.read_only;
            state.phase = self.phase;
        }
    }
}

impl Runtime {
    pub fn task_scope(&self) -> TaskScope {
        TaskScope::app(self.state.borrow().id)
    }

    /// 设置 worker 结果就绪时的唤醒回调。
    ///
    /// 回调在结果发送到交付通道之后由 worker 线程调用，因此必须线程安全，且不能
    /// 借用或修改运行时状态；它只通知宿主调用 `drive_tasks`，不交付结果。
    /// 运行时不做合并：每个已发送结果且未观察到取消的任务唤醒一次，worker panic
    /// 不唤醒。回调 panic 会被捕获，已发送的结果仍可交付。替换回调会影响之后
    /// 完成的任务。
    pub fn set_wake_callback(&mut self, callback: impl Fn() + Send + Sync + 'static) {
        let slot = Arc::clone(&self.state.borrow().wake_callback);
        let mut slot = slot
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *slot = Some(Arc::new(callback));
    }

    pub fn task_status<T>(&self, task: Task<T>) -> Option<TaskStatus> {
        let state = self.state.borrow();
        if task.runtime != state.id {
            return None;
        }
        state.tasks.get(&task.id).map(|record| record.status)
    }

    /// headless 驱动入口：没有平台事件循环时可直接创建 app 所有权任务。
    pub fn spawn_task<T, F>(&mut self, scope: TaskScope, job: F) -> Result<Task<T>, TaskError>
    where
        T: Send + 'static,
        F: FnOnce(TaskToken) -> T + Send + 'static,
    {
        let state = self.state.clone();
        if scope.runtime != state.borrow().id {
            return Err(TaskError::WrongRuntime);
        }
        crate::context::install(&state, || scope.spawn(job))
    }

    pub fn task_done<T, F>(&mut self, task: Task<T>, f: F) -> Result<(), TaskError>
    where
        T: Send + 'static,
        F: FnOnce(T) -> Result<(), MountError> + 'static,
    {
        let state = self.state.clone();
        if task.runtime != state.borrow().id {
            return Err(TaskError::WrongRuntime);
        }
        crate::context::install(&state, || task.on_done(f))
    }

    /// 等待所有 worker 返回，包括结果发送之后的唤醒步骤；窗口已取消的任务也会
    /// 等到其完成，以便确认结果被丢弃。宿主任务（例如文件选择器）没有 worker
    /// channel，不在这里等待，由对应后端通过完成入口给出结果。
    pub fn wait_for_tasks(&mut self) {
        loop {
            let next = {
                let mut state = self.state.borrow_mut();
                let id = state
                    .tasks
                    .iter()
                    .find(|(_, record)| record.receiver.is_some() && record.completion.is_none())
                    .map(|(id, _)| *id);
                let Some(id) = id else {
                    break;
                };
                let receiver = state
                    .tasks
                    .get_mut(&id)
                    .and_then(|record| record.receiver.take());
                match receiver {
                    Some(receiver) => (id, receiver),
                    None => continue,
                }
            };
            let message = next.1.recv();
            let (worker, deferred) = {
                let mut state = self.state.borrow_mut();
                let Some(record) = state.tasks.get_mut(&next.0) else {
                    continue;
                };
                let deferred = match message {
                    Ok(message) => record.accept(message),
                    Err(_) => record.reject(),
                };
                (record.worker.take(), deferred)
            };
            if !deferred.is_empty() {
                {
                    let mut state = self.state.borrow_mut();
                    for value in deferred {
                        state.defer_value_drop(Some(value));
                    }
                }
                // 本入口直接借用 State，不经过 `with_state`；退役值必须在这里
                // 立即于借用之外析构，不能留到下一次交付或 runtime 结束。
                crate::runtime::drain_disposals(&self.state);
            }
            if let Some(worker) = worker {
                let _ = worker.join();
            }
        }
    }

    /// 当前是否有可以立即运行的交付 step（交付或丢弃）。
    ///
    /// 宿主在输入路径结算窗口/会话请求后查询它，决定是否再次调用
    /// [`Runtime::drive_tasks`]：Deny、隐藏待决窗口、直接关闭或 quit 会解除
    /// close epoch，让被挂起的 step 重新就绪，包括上一交付批次之后才登记的
    /// continuation。这些 step 没有新的 worker 完成，不会触发唤醒，因此宿主
    /// 不能只依赖唤醒或上一批次的延迟计数。查询不改变任务状态，也不消费
    /// 唤醒；所属窗口仍在关闭确认挂起的 step 不算就绪。
    pub fn has_ready_delivery(&self) -> bool {
        self.state.borrow().has_ready_delivery()
    }

    /// 在当前线程交付已完成的结果；旧 activation 的结果在交付前被丢弃。
    ///
    /// 所有已就绪的 continuation 按 FIFO 在同一个 Delivery turn 中运行；首个
    /// 失败停止后续 step，已写入的状态仍在批次末 flush 一次。错误随报告返回，
    /// 因此调用方可以继续运行运行时。失败不设置持久闩锁：未运行到的 step
    /// 留在队列里，由下一次交付批次按原顺序继续。
    ///
    /// 所属窗口仍在关闭确认挂起的窗口所有权交付留在队列里，并计入
    /// [`DeliveryReport::deferred`]；宿主在 epoch 解除后调用本方法即可交付
    /// 它们，不需要新的 worker 结果或唤醒。判定“epoch 是否解除”应使用
    /// [`Runtime::has_ready_delivery`]，而不是上一批次的 `deferred` 计数：
    /// 批次之后才登记的 continuation 不在那个计数里。
    ///
    /// 批次末 flush 与错误收集完成后，处理器内排队的 Intent 在同一个公开
    /// 入口内按 FIFO drain；每个 Intent 拥有自己的嵌套 turn，它的 typed
    /// 错误转换成批次通道的错误并入本报告。批次之外暂存的 pending 记录
    /// 不会被这些嵌套 turn 认领。
    pub fn drive_tasks(&mut self) -> Result<DeliveryReport, MountError> {
        let state = self.state.clone();
        crate::context::install(&state, || {
            with_state(State::begin_turn);
            with_state(State::accept_ready_tasks);
            let mut report = DeliveryReport::default();
            let mut ran_step = false;
            let mut failed = false;
            while !failed {
                let Some(step) = with_state(State::next_delivery) else {
                    break;
                };
                match step {
                    DeliveryStep::Discard => {
                        report.discarded += 1;
                    }
                    DeliveryStep::Run {
                        id,
                        owner,
                        value,
                        continuation,
                    } => {
                        ran_step = true;
                        let previous = with_state(|state| {
                            let previous = (state.current_owner, state.read_only, state.phase);
                            state.current_owner = Some(owner);
                            state.phase = Phase::Delivery;
                            state.fault = None;
                            state.write_error = None;
                            previous
                        });
                        let context = DeliveryContext {
                            state: Rc::clone(&state),
                            owner: previous.0,
                            read_only: previous.1,
                            phase: previous.2,
                        };
                        let outcome = zenui_core::catch_panic(|| continuation(value));
                        // 创建拒绝必须在本 step 结束时取走：没有挂载树时批次末
                        // 不会 flush，下一个 `begin_turn` 会把它清掉，报告就再也
                        // 看不到它。它不停止后续 step：拒绝没有改变已交付结果，
                        // 与 turn 内创建错误一样只是 typed 报告项。
                        let (fault, write_error, creation) = with_state(|state| {
                            (
                                state.fault.take(),
                                state.write_error.take(),
                                state.creation_error.take(),
                            )
                        });
                        drop(context);
                        match outcome {
                            Ok(result) => {
                                with_state(|state| state.mark_delivered(id));
                                report.delivered += 1;
                                if let Err(error) = result {
                                    report.push_error(error);
                                    failed = true;
                                }
                            }
                            Err(panic) => {
                                with_state(|state| state.mark_panicked(id));
                                report.push_error(MountError::Panic(panic));
                                failed = true;
                            }
                        }
                        if let Some(error) = creation {
                            report.push_error(MountError::Creation(error));
                        }
                        if let Some(fault) = fault {
                            report.push_error(MountError::Context {
                                operation: fault.operation,
                                phase: fault.phase,
                            });
                            failed = true;
                        }
                        if let Some(error) = write_error {
                            report.push_error(MountError::Write(error));
                            failed = true;
                        }
                    }
                }
            }
            // step 之间的结构、绑定与焦点结算必须留到批次末；一次批次只 flush
            // 一次，后续 continuation 看不到中间已提交结构。
            if ran_step {
                if with_state(State::has_tree) {
                    if let Err(error) = self.refresh_internal() {
                        report.push_error(error);
                    }
                    // 一次多树 flush 的其余失败树与未消费的 staging 写入也属于
                    // 本批次；不能静默清空。
                    for error in with_state(State::take_turn_extras) {
                        report.push_error(error);
                    }
                } else {
                    // 没有界面时没有绑定需要读取删除帧；批次末立即结算
                    // 延迟清理并丢弃已消费的提交日志，窗口关闭后的任务
                    // 删除与等值写入都不会留下行历史或日志条目。
                    self.settle_windowless_cleanup();
                }
            }
            // 批次末 flush 的 typed 错误（焦点/blur 处理器结果、创建拒绝、
            // 并发 Context/Write、预算超限、绑定 fault 与 cleanup panic）
            // 没有独立 `TurnReport`；批次报告是它们的错误通道，且只消费
            // 本批次 epoch 的记录。没有挂载树时 flush 不运行，但
            // `accept_ready_tasks` 等批次内步骤仍可能记录 cleanup panic，
            // 因此 `finish_delivery_turn` 总是调用。
            for error in with_state(State::finish_delivery_turn) {
                report.push_error(error);
            }
            // 批次内排队的 Intent 在公开入口返回前按 FIFO 执行；每个嵌套
            // turn 的错误并入本批次报告。`deferred` 是批次末快照，在 drain
            // 之后重新取样。
            self.drain_delivery_intents(&mut report);
            report.deferred = with_state(|state| state.suspended_delivery_count());
            Ok(report)
        })
    }

    /// headless 驱动入口：等待 worker 并交付结果。宿主任务不会让这里阻塞；
    /// 后端完成宿主任务后仍需调用 [`Runtime::drive_tasks`]（或本方法）执行
    /// continuation。
    pub fn settle_tasks(&mut self) -> Result<DeliveryReport, MountError> {
        let mut report = DeliveryReport::default();
        loop {
            self.wait_for_tasks();
            let delivered = self.drive_tasks()?;
            let failed = !delivered.is_ok();
            report.absorb(delivered);
            if failed || !self.has_pending_tasks() {
                break;
            }
        }
        Ok(report)
    }

    fn has_pending_tasks(&self) -> bool {
        self.state
            .borrow()
            .tasks
            .values()
            .any(|record| record.receiver.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu::CommandSource;
    use crate::model::{FieldDef, FieldId, Row, SchemaBuilder};
    use crate::prelude::Filter;
    use crate::store::{Store, Transaction};
    use crate::{RowStore, RowStoreField};

    const TASK_TEXT: FieldId = FieldId::new(0);

    #[derive(Clone, Debug, PartialEq)]
    struct TaskNote {
        key: u32,
        text: String,
    }

    impl Row for TaskNote {
        type Key = u32;

        fn key(&self) -> u32 {
            self.key
        }
    }

    fn task_note_store() -> RowStore<TaskNote> {
        RowStore::new(
            SchemaBuilder::new()
                .field(FieldDef::comparing(TASK_TEXT, |note: &TaskNote| &note.text))
                .build()
                .expect("task note schema"),
        )
    }

    /// 窗口全部关闭后的任务批次：continuation 删除行后，批次末的
    /// `!has_tree` 分支必须结算延迟清理，计数回到已删除后的基线。
    #[test]
    fn a_windowless_delivery_batch_purges_deleted_rows() {
        let mut app = Runtime::new();
        let store = app.setup(Store::new).expect("application setup");
        app.on_app_command("seed", move |_| {
            Transaction::new()
                .write(store.insert("row"))
                .finish()
                .expect("seed the row");
        })
        .expect("register the seed command");
        app.on_app_command("clear", move |_| {
            let ids = store.keys(Filter::All);
            let mut transaction = Transaction::new();
            for id in ids {
                transaction = transaction.write(store.remove(id));
            }
            transaction.finish().expect("delete the rows");
        })
        .expect("register the clear command");

        // 先建立一个已删除后的基线：三个有界过滤投影代数，没有字段条目。
        app.dispatch_app_command("seed", CommandSource::Tray, None)
            .expect("seed without a window");
        app.dispatch_app_command("clear", CommandSource::Tray, None)
            .expect("delete without a window");
        let baseline = app.storage_report();
        assert_eq!(baseline.field_write_entries, 0);
        assert_eq!(baseline.pending_row_purges, 0);

        // 种子行从窗口无关的命令写入，删除发生在窗口无关的交付批次里。
        app.dispatch_app_command("seed", CommandSource::Tray, None)
            .expect("seed again without a window");
        let task = app.spawn_task(app.task_scope(), |_| ()).expect("spawn");
        app.task_done(task, move |()| {
            let ids = store.keys(Filter::All);
            let mut transaction = Transaction::new();
            for id in ids {
                transaction = transaction.write(store.remove(id));
            }
            transaction.finish().expect("delete the rows");
            Ok(())
        })
        .expect("register the delete continuation");
        app.settle_tasks().expect("deliver the windowless batch");

        let report = app.storage_report();
        assert_eq!(
            report.field_write_entries, baseline.field_write_entries,
            "the batch-end purge releases the deleted rows' field attempts"
        );
        assert_eq!(
            report.pending_row_purges, baseline.pending_row_purges,
            "the batch-end purge settles the deferred rows"
        );
        assert_eq!(
            report.write_epoch_entries, baseline.write_epoch_entries,
            "the batch-end purge releases the deleted rows' field epochs"
        );
    }

    /// 窗口全部关闭后的任务批次：continuation 的等值写入经观察者进入提交
    /// 日志，批次末的 `!has_tree` 分支必须丢弃它。观察者由 setup 里的字段
    /// 句柄安装；没有观察者时这条日志根本不会产生，断言会退化成空转。
    #[test]
    fn a_windowless_delivery_batch_discards_the_observed_commit_log() {
        let mut app = Runtime::new();
        let (store, row) = app
            .setup(|| {
                let store = task_note_store();
                let row = store
                    .insert(TaskNote {
                        key: 1,
                        text: String::from("alpha"),
                    })
                    .expect("insert the note")
                    .0;
                let _observer = store.field::<String>(row, TASK_TEXT);
                (store, row)
            })
            .expect("application setup");
        store
            .update(row, |note| note.text = note.text.clone())
            .expect("equal write");
        assert_eq!(
            app.pending_change_count(),
            1,
            "the installed observer records the equal commit"
        );

        let task = app.spawn_task(app.task_scope(), |_| ()).expect("spawn");
        app.task_done(task, move |()| {
            store
                .update(row, |note| note.text = note.text.clone())
                .expect("the delivery equal write");
            Ok(())
        })
        .expect("register the equal continuation");
        app.settle_tasks().expect("deliver the windowless batch");
        assert_eq!(
            app.pending_change_count(),
            0,
            "the windowless delivery batch discards the commit log"
        );
    }

    /// `deferred` 是批次末快照：合并后续批次时保留最后一个值，而不是累加。
    ///
    /// 两个 epoch 的窗口在同一批次各挂起两个 step 时报告 4；解除其中一个后
    /// 的批次只报告剩下的 2，汇总不能变成 6。
    #[test]
    fn a_merged_delivery_report_keeps_the_last_deferred_snapshot() {
        let mut merged = DeliveryReport {
            delivered: 1,
            discarded: 2,
            deferred: 4,
            errors: Vec::new(),
        };
        let later = DeliveryReport {
            delivered: 3,
            discarded: 4,
            deferred: 2,
            errors: Vec::new(),
        };
        merged.absorb(later);
        assert_eq!(merged.delivered, 4, "deliveries still accumulate");
        assert_eq!(merged.discarded, 6, "discards still accumulate");
        assert_eq!(
            merged.deferred, 2,
            "the deferred snapshot is replaced by the last batch"
        );
    }

    #[test]
    fn a_host_task_accepts_exactly_one_completion() {
        let app = Runtime::new();
        let mut state = app.state.borrow_mut();
        let id = state
            .begin_host_task(TaskOwner::App, TaskKind::FileDialog)
            .expect("begin the host task");
        assert!(
            state
                .complete_host_task(
                    id,
                    TaskKind::FileDialog,
                    Box::new(FileDialogOutcome::Cancelled)
                )
                .is_ok()
        );
        assert_eq!(
            state.complete_host_task(
                id,
                TaskKind::FileDialog,
                Box::new(FileDialogOutcome::Cancelled)
            ),
            Err(FileDialogRequestError::AlreadySettled)
        );
        assert_eq!(state.tasks[&id].status, TaskStatus::Completed);
    }

    #[test]
    fn a_worker_task_cannot_be_completed_as_a_host_task() {
        let app = Runtime::new();
        let mut state = app.state.borrow_mut();
        let worker = state.begin_task(TaskOwner::App).expect("begin the worker");
        assert_eq!(
            state.complete_host_task(
                worker.id,
                TaskKind::FileDialog,
                Box::new(FileDialogOutcome::Cancelled)
            ),
            Err(FileDialogRequestError::Stale)
        );
    }
}
