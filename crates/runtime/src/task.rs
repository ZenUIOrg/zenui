//! worker 任务：启动、延迟启动、取消、结果登记与 Delivery 批次。
//!
//! 任务由 [`TaskScope::spawn`] 在 worker 线程执行，或由
//! [`TaskScope::spawn_after`] 先登记为延迟任务、到期后由 runtime tick 启动
//! worker；两者都只收到 [`TaskToken`]。UI 句柄不满足 `Send`，不会被捕获进
//! job。结果在 [`Runtime::drive_tasks`](crate::Runtime::drive_tasks) 的
//! `Delivery` turn 中交给 [`Task::on_done`] 登记的 continuation。窗口所有权
//! 任务在 activation 关闭时取消交付，应用所有权任务继续提交共享模型；显式
//! `quit` 取消全部任务。

use std::any::Any;
use std::error::Error;
use std::fmt;
use std::marker::PhantomData;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::context::{Phase, with_state_of};
use crate::runtime::{ReactiveError, TurnError, TurnReport};
use crate::window::WindowCtx;
use zenui_view::MountError;

pub(crate) type WakeCallback = Arc<dyn Fn() + Send + Sync>;

/// 延迟任务尚未启动时保存的 job；结果类型已擦除为 `Send` 值。
pub(crate) type ScheduledJob = Box<dyn FnOnce(TaskToken) -> Box<dyn Any + Send> + Send + 'static>;

/// 启动一个 worker 线程；失败返回创建错误，由调用方决定如何报告。
///
/// job 直接返回已擦除的结果值：延迟任务在登记时已经擦除，立即任务在这里
/// 包装一次，两条路径共用同一套 `WorkerMessage` 与类型检查。
pub(crate) fn spawn_worker(
    sender: Sender<WorkerMessage>,
    token: Arc<AtomicBool>,
    job: impl FnOnce(TaskToken) -> Box<dyn Any + Send> + Send + 'static,
    wake_callback: Arc<RwLock<Option<WakeCallback>>>,
) -> std::io::Result<JoinHandle<()>> {
    let cancellation = Arc::clone(&token);
    std::thread::Builder::new()
        .name(String::from("zenui-task"))
        .spawn(move || {
            let outcome = catch_unwind(AssertUnwindSafe(|| job(TaskToken { cancelled: token })));
            let deliverable = outcome.is_ok();
            let message = match outcome {
                Ok(value) => WorkerMessage::Value(value),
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
        })
}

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
    pub(crate) const fn owner_id(self) -> u32 {
        match self {
            Self::App => 0,
            Self::Window(window) => window.owner,
        }
    }
}

/// 任务所有权作用域：应用级，或绑定到一个窗口 activation。
///
/// 由 [`crate::Runtime::task_scope`]、[`WindowCtx::task_scope`] 与
/// [`WindowCtx::app_task_scope`] 取得；`Copy`、`!Send`。作用域决定任务结果
/// 的交付边界：窗口所有权任务在 activation 关闭时被取消，应用所有权任务
/// 在窗口关闭后仍继续并提交共享模型。worker 只收到 [`TaskToken`]，UI 句柄
/// 不满足 `Send`，在编译期被拒绝。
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

    // 文档示例按 facade 路径展示；隐藏行把被测试 crate 别名为 `zenui`，
    // doctest 因此不需要依赖 facade。
    /// worker 只接收可 Send 的 job；UI 句柄不满足 `Send`，在编译期被拒绝。
    ///
    /// ```compile_fail
    /// # use zenui_runtime as zenui;
    /// use zenui::prelude::*;
    ///
    /// fn capture_ui_handle(scope: TaskScope, draft: Signal<String>) {
    ///     let _ = scope.spawn(move || draft.get());
    /// }
    /// ```
    ///
    /// ```compile_fail
    /// # use zenui_runtime as zenui;
    /// use zenui::prelude::*;
    ///
    /// fn capture_store<R: Row + 'static>(scope: TaskScope, rows: RowStore<R>) {
    ///     let _ = scope.spawn(move || rows.len());
    /// }
    /// ```
    ///
    /// ```compile_fail
    /// # use zenui_runtime as zenui;
    /// use zenui::prelude::*;
    ///
    /// fn capture_window(scope: TaskScope, window: WindowCtx) {
    ///     let _ = scope.spawn(move || window.activation());
    /// }
    /// ```
    ///
    /// ```compile_fail
    /// # use zenui_runtime as zenui;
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
        let worker = spawn_worker(
            sender,
            token,
            move |token| Box::new(job(token)) as Box<dyn Any + Send>,
            wake_callback,
        )
        .expect("the operating system refused a task worker thread");
        with_state_of(self.runtime, |state| state.attach_worker(id, worker));
        Ok(Task {
            runtime: self.runtime,
            id,
            _marker: PhantomData,
            _not_send: PhantomData,
        })
    }

    /// 登记一个延迟任务；到期后由 runtime tick 启动一次 worker。
    ///
    /// 延迟从成功登记所在 turn 的入口读数起算；零延迟也不会在登记调用内联
    /// 执行，而是留给下一次 [`crate::Runtime::dispatch_tick`]。等待期间任务处于
    /// [`TaskStatus::Scheduled`]，不创建 worker 或 sleep 线程，也不占用交付
    /// 通道。结果仍经 [`Task::on_done`] 的 Delivery 路径交付。
    pub fn spawn_after<T, F>(self, after: Duration, job: F) -> Result<Task<T>, TaskError>
    where
        T: Send + 'static,
        F: FnOnce(TaskToken) -> T + Send + 'static,
    {
        if crate::context::installed_runtime().is_some_and(|current| current != self.runtime) {
            return Err(TaskError::WrongRuntime);
        }
        let erased: ScheduledJob =
            Box::new(move |token| Box::new(job(token)) as Box<dyn Any + Send>);
        let id = with_state_of(self.runtime, |state| {
            state.schedule_task(self.owner, after, erased)
        })?;
        Ok(Task {
            runtime: self.runtime,
            id,
            _marker: PhantomData,
            _not_send: PhantomData,
        })
    }
}

/// worker 收到的取消令牌。
///
/// 令牌在窗口 activation 关闭（窗口所有权任务）或任务被取消时置位；它只
/// 通知 worker 提前结束，不强制停止线程。`Clone`，可在线程内传递。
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

/// 一个任务记录的生命周期状态。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TaskStatus {
    /// 延迟任务已登记，等待 runtime tick 到期启动；没有 worker 或 sleep 线程。
    Scheduled,
    /// worker 尚未返回，宿主服务也还没有给出结果。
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

/// 启动任务或登记 continuation 的 typed 失败。
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum TaskError {
    /// 任务句柄或作用域属于另一个 Runtime；不会跨运行时提交结果。
    WrongRuntime,
    /// 目标窗口 activation 已关闭；拒绝而不是空成功。
    TargetClosed,
    /// 任务已经有 continuation 或完成结果；每个任务只交付一次。
    AlreadySettled,
    /// 当前阶段不允许启动任务；结构绑定与 memo 计算中拒绝创建任务。
    Context {
        /// 被拒绝的操作名。
        operation: &'static str,
        /// 拒绝发生时的阶段。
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
    /// 本批次成功运行 continuation 的 step 数；continuation 返回 `Err` 仍
    /// 算已交付，错误列在 [`Self::errors`]。
    pub delivered: usize,
    /// 完成结果因所属 activation 关闭或目标失效而被丢弃的 step 数；丢弃
    /// 不是错误，只是结果不再可交付。
    pub discarded: usize,
    /// 批次结束时仍因所属窗口的待决关闭确认而延迟的交付数。
    ///
    /// 完成值与 continuation 留在队列里，epoch 解除后按任务顺序交付。这是
    /// 批次末的快照，只描述已经被挂起的 step；批次之后才登记的 continuation
    /// 不在其中。宿主用 [`crate::runtime::Runtime::has_ready_delivery`] 查询当前是否还有可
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

    pub(crate) fn push_error(&mut self, error: MountError) {
        self.errors.push(error);
    }

    pub(crate) fn absorb(&mut self, mut other: Self) {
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
        // 截止来源失效有自己的 typed 通道；批次通道只保留固定诊断消息。
        TurnError::Schedule(_) => {
            MountError::Delivery("a deadline source failed during a task turn")
        }
    }
}

/// 一个 worker 任务的类型化句柄。
///
/// `Copy`、`!Send`；字段是 runtime 身份与任务槽位，不拥有结果。任务由
/// [`TaskScope::spawn`] 创建，结果在 `drive_tasks` 的 `Delivery` turn 中
/// 交给 [`Task::on_done`] 登记的 continuation；每个任务只能登记一次
/// continuation，且 `T` 必须 `Send + 'static`。任务记录当前不回收，句柄在
/// 交付后仍可查询状态（[`crate::Runtime::task_status`]），但不会重新交付
/// 结果。
pub struct Task<T> {
    pub(crate) runtime: u32,
    pub(crate) id: u32,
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

impl<T> Task<T> {
    /// 取消任务；取消可重复调用，已交付任务不撤销业务结果。
    ///
    /// 等待中的延迟任务移除截止并释放 job；已经启动的任务设置取消令牌并
    /// 阻止结果交付，不强制终止线程。在处理器内调用；headless 入口使用
    /// [`crate::Runtime::cancel_task`]。
    pub fn cancel(self) -> Result<(), TaskError> {
        if crate::context::installed_runtime().is_some_and(|current| current != self.runtime) {
            return Err(TaskError::WrongRuntime);
        }
        with_state_of(self.runtime, |state| state.cancel_task(self.id))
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
    pub(crate) id: u32,
    pub(crate) sender: Sender<WorkerMessage>,
    pub(crate) token: Arc<AtomicBool>,
}

/// 一个已经到期的延迟任务：channel、令牌与 job 已从记录取出。
pub(crate) struct TaskStartWithJob {
    pub(crate) id: u32,
    pub(crate) sender: Sender<WorkerMessage>,
    pub(crate) token: Arc<AtomicBool>,
    pub(crate) job: ScheduledJob,
}

pub(crate) struct TaskRecord {
    pub(crate) owner: TaskOwner,
    /// 宿主服务与 worker 使用同一交付机制，但完成入口不同。
    pub(crate) kind: TaskKind,
    /// 启动位置的 Owner；失败的挂载会取消在该 setup 子树中创建的任务。
    pub(crate) origin: Option<u32>,
    pub(crate) status: TaskStatus,
    pub(crate) token: Arc<AtomicBool>,
    pub(crate) worker: Option<JoinHandle<()>>,
    pub(crate) receiver: Option<Receiver<WorkerMessage>>,
    pub(crate) completion: Option<Box<dyn Any + Send>>,
    pub(crate) continuation: Option<Continuation>,
    /// 延迟任务的 runtime 时钟域截止；启动、取消或非延迟任务为 `None`。
    pub(crate) deadline: Option<Duration>,
    /// 延迟任务尚未启动的 job；取消时在 State 借用之外析构。
    pub(crate) job: Option<ScheduledJob>,
}

impl TaskRecord {
    /// 接收 worker 消息；返回本次接收退役的用户值。
    ///
    /// 完成值与 continuation 都可能捕获用户 `Drop`。调用方在 `State` 借用
    /// 内接收结果，不能就地把它们析构：panic 会穿过借用并中止整批交付。
    pub(crate) fn accept(&mut self, message: WorkerMessage) -> Vec<Box<dyn Any>> {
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
    pub(crate) fn reject(&mut self) -> Vec<Box<dyn Any>> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FakeClock;
    use crate::file_dialog::{FileDialogOutcome, FileDialogRequestError};
    use crate::menu::CommandSource;
    use crate::runtime::Runtime;
    use crate::runtime::tests::todo_fixture::{TodoFilter, TodoStore};
    use crate::{RowStore, RowStoreField};
    use zenui_core::model::{FieldDef, FieldId, Row, SchemaBuilder};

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

    /// 窗口全部关闭后的任务批次：continuation 删除被观察行后，批次末的
    /// `!has_tree` 分支必须同步失效应用级 `Memo` 并结算延迟清理，释放该行的
    /// 字段写尝试与推进标记，计数回到仅剩过滤依赖的基线。
    #[test]
    fn a_windowless_delivery_batch_purges_deleted_rows() {
        use std::cell::Cell;
        use std::rc::Rc;

        let mut app = Runtime::with_clock(FakeClock::new());
        let (store, tracked, count_memo, title_memo) = app
            .setup(|| {
                let store = TodoStore::new();
                let tracked = crate::signal::signal(None::<zenui_core::model::RowId>);
                let s_count = store.clone();
                let count_memo = crate::signal::memo(move || s_count.rows(TodoFilter::All).len());
                let s_title = store.clone();
                let title_memo =
                    crate::signal::memo(move || tracked.get().map(|row| s_title.title(row).get()));
                (store, tracked, count_memo, title_memo)
            })
            .expect("application setup");
        let seed_store = store.clone();
        app.on_app_command("seed", move |_| {
            let (_, id) = seed_store.insert("row").expect("seed the row");
            tracked.set(Some(id));
            // 求值两个应用级 Memo，使过滤依赖与精确字段依赖真正驻留并安装提交观察者。
            assert_eq!(count_memo.get(), 1);
            assert_eq!(title_memo.get(), Some(Ok(String::from("row"))));
            // 再次更新被观察字段，确保删除前该行的字段推进标记为非零。
            seed_store
                .set_title(id, "edited")
                .expect("bump observed field");
        })
        .expect("register the seed command");
        let clear_store = store.clone();
        app.on_app_command("clear", move |_| {
            clear_store.remove_all().expect("delete the rows");
        })
        .expect("register the clear command");
        let observed_count = Rc::new(Cell::new(usize::MAX));
        let observed_missing = Rc::new(Cell::new(false));
        let seen_count = Rc::clone(&observed_count);
        let seen_missing = Rc::clone(&observed_missing);
        app.on_app_command("probe", move |_| {
            seen_count.set(count_memo.get());
            seen_missing.set(matches!(
                title_memo.get(),
                Some(Err(crate::store::FieldError::MissingRow(_)))
            ));
        })
        .expect("register the probe command");

        // 先预热过滤依赖并建立含活跃过滤依赖的删除后基线。
        app.dispatch_app_command("probe", CommandSource::Tray, None)
            .expect("warm up filter dep");
        assert_eq!(observed_count.get(), 0);
        app.dispatch_app_command("seed", CommandSource::Tray, None)
            .expect("seed without a window");
        let after_first_seed = app.storage_report();
        app.dispatch_app_command("clear", CommandSource::Tray, None)
            .expect("delete without a window");
        let baseline = app.storage_report();
        assert_eq!(baseline.field_write_entries, 0);
        assert_eq!(baseline.pending_row_purges, 0);
        assert_eq!(
            after_first_seed.write_epoch_entries,
            baseline.write_epoch_entries + 1,
            "seed+update must create a real bumped field epoch before clear purges it"
        );

        // 种子行从窗口无关的命令写入并被观察字段推进，删除发生在窗口无关的交付批次里。
        app.dispatch_app_command("seed", CommandSource::Tray, None)
            .expect("seed again without a window");
        let before_task_delete = app.storage_report();
        assert_eq!(
            before_task_delete.write_epoch_entries,
            baseline.write_epoch_entries + 1,
            "the newly seeded and edited row must add one observed bumped field epoch"
        );

        let task = app.spawn_task(app.task_scope(), |_| ()).expect("spawn");
        let task_store = store.clone();
        app.task_done(task, move |()| {
            task_store.remove_all().expect("delete the rows");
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
            "the batch-end purge releases the deleted rows' bumped field epoch"
        );

        // 应用级 Memo 必须立即观察到无窗口任务批次的删除，不能停留在旧缓存值。
        app.dispatch_app_command("probe", CommandSource::Tray, None)
            .expect("probe after windowless batch");
        assert_eq!(observed_count.get(), 0);
        assert!(observed_missing.get());
    }

    /// 窗口全部关闭后的任务批次：continuation 的等值写入经观察者进入提交
    /// 日志，批次末的 `!has_tree` 分支必须丢弃它。观察者由 setup 里的字段
    /// 句柄安装；没有观察者时这条日志根本不会产生，断言会退化成空转。
    #[test]
    fn a_windowless_delivery_batch_discards_the_observed_commit_log() {
        let mut app = Runtime::with_clock(FakeClock::new());
        let store = task_note_store();
        let row = store
            .insert(TaskNote {
                key: 1,
                text: String::from("alpha"),
            })
            .expect("insert the note")
            .0;
        let setup_store = store.clone();
        app.setup(move || {
            let _observer = setup_store.field::<String>(row, TASK_TEXT);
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
        let app = Runtime::with_clock(FakeClock::new());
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
        let app = Runtime::with_clock(FakeClock::new());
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
