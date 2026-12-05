//! runtime `task` 子模块。
//!
//! 任务层：任务交付/轮询、结果提交与取消/丢弃语义。

use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{TryRecvError, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::file_dialog::{
    FileDialogError, FileDialogOutcome, FileDialogRequestError, PendingFileDialog,
};
use crate::task::{
    Continuation, DeliveryReport, DeliveryStep, ScheduledJob, Task, TaskError, TaskKind, TaskOwner,
    TaskRecord, TaskScope, TaskStart, TaskStartWithJob, TaskStatus, TaskToken, spawn_worker,
};

use super::*;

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
                deadline: None,
                job: None,
            },
        );
        Ok(TaskStart { id, sender, token })
    }

    /// 登记延迟任务；延迟从当前 turn 的固定时钟读数起算。
    ///
    /// 等待期间没有 worker、channel 或 sleep 线程。零延迟同样只在下一次 tick
    /// 到期，不在登记调用内联执行。
    pub(crate) fn schedule_task(
        &mut self,
        owner: TaskOwner,
        after: Duration,
        job: ScheduledJob,
    ) -> Result<u32, TaskError> {
        if matches!(self.phase, Phase::Binding | Phase::Memo) {
            return Err(TaskError::Context {
                operation: "TaskScope::spawn_after",
                phase: self.phase,
            });
        }
        if !self.task_target_live(owner) {
            return Err(TaskError::TargetClosed);
        }
        let deadline = self.runtime_now().saturating_add(after);
        let id = self.next_task;
        self.next_task += 1;
        self.tasks.insert(
            id,
            TaskRecord {
                owner,
                kind: TaskKind::Worker,
                origin: self.current_owner,
                status: TaskStatus::Scheduled,
                token: Arc::new(AtomicBool::new(false)),
                worker: None,
                receiver: None,
                completion: None,
                continuation: None,
                deadline: Some(deadline),
                job: Some(job),
            },
        );
        self.bump_deadline_revision();
        Ok(id)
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
                deadline: None,
                job: None,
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
        if registered
            || !matches!(
                status,
                TaskStatus::Scheduled | TaskStatus::Running | TaskStatus::Completed
            )
        {
            return Err(TaskError::AlreadySettled);
        }
        self.tasks
            .get_mut(&id)
            .expect("task is registered")
            .continuation = Some(continuation);
        Ok(())
    }

    /// 取消一个任务；取消可重复调用，已交付任务不撤销业务结果。
    pub(crate) fn cancel_task(&mut self, id: u32) -> Result<(), TaskError> {
        let Some(status) = self.tasks.get(&id).map(|record| record.status) else {
            return Err(TaskError::AlreadySettled);
        };
        match status {
            TaskStatus::Scheduled | TaskStatus::Running | TaskStatus::Completed => {
                let (job, continuation, completion) = {
                    let record = self.tasks.get_mut(&id).expect("the task is registered");
                    // 等待中的延迟任务没有 worker；运行中的 worker 只能观察
                    // 令牌提前结束，不强制终止线程。取消值在借用之外析构。
                    record.status = TaskStatus::Cancelled;
                    record.token.store(true, Ordering::SeqCst);
                    record.deadline = None;
                    let job = record.job.take();
                    let continuation = record.continuation.take();
                    // 已完成但尚未交付：取消阻止交付，结果在这里退役。
                    let completion = record.completion.take();
                    if completion.is_some() {
                        record.receiver = None;
                    }
                    (job, continuation, completion)
                };
                self.defer_value_drop(job.map(|job| Box::new(job) as Box<dyn Any>));
                self.defer_value_drop(continuation);
                self.defer_value_drop(completion);
                self.bump_deadline_revision();
                Ok(())
            }
            // 已经交付的业务结果不撤销；重复取消是幂等成功。
            TaskStatus::Delivered
            | TaskStatus::Cancelled
            | TaskStatus::Stale
            | TaskStatus::Panicked => Ok(()),
        }
    }

    /// 取消全部任务；quit 在释放应用 owner 之前调用。
    pub(crate) fn cancel_all_tasks(&mut self) {
        let ids: Vec<u32> = self.tasks.keys().copied().collect();
        for id in ids {
            let _ = self.cancel_task(id);
        }
        self.pending_file_dialogs.clear();
    }

    /// 该任务当前是否参与延迟启动排序。
    pub(crate) fn scheduled_task_timeout_at(&self, now: Duration) -> Option<Duration> {
        self.tasks
            .values()
            .filter(|record| {
                record.status == TaskStatus::Scheduled
                    && self.task_target_live(record.owner)
                    && record.deadline.is_some()
            })
            .filter_map(|record| record.deadline.map(|deadline| deadline.saturating_sub(now)))
            .min()
    }

    /// 取下一个已经到期的延迟任务；启动前重验所有权、状态与截止。
    ///
    /// 返回 `None` 表示任务在 prepare 之后被取消、关闭或替换；它不再是本轮
    /// 有效工作。成功时任务进入 `Running` 并保留 channel，worker 在 State
    /// 借用之外启动。
    pub(crate) fn take_scheduled_task(
        &mut self,
        id: u32,
        now: Duration,
    ) -> Option<TaskStartWithJob> {
        let owner = self.tasks.get(&id)?.owner;
        if !self.task_target_live(owner) {
            return None;
        }
        let record = self.tasks.get_mut(&id)?;
        if record.status != TaskStatus::Scheduled
            || !record.deadline.is_some_and(|deadline| deadline <= now)
        {
            return None;
        }
        let job = record.job.take()?;
        record.deadline = None;
        record.status = TaskStatus::Running;
        let (sender, receiver) = channel();
        record.receiver = Some(receiver);
        let token = Arc::clone(&record.token);
        Some(TaskStartWithJob {
            id,
            sender,
            token,
            job,
        })
    }

    /// 失败的窗口计划会取消在它 setup 子树中启动的所有任务，包括 app 所有权任务。
    pub(crate) fn cancel_tasks_started_under(&mut self, ancestor: u32) {
        let ids: Vec<u32> = self.tasks.keys().copied().collect();
        let mut continuations: Vec<Option<Continuation>> = Vec::new();
        let mut jobs: Vec<Option<ScheduledJob>> = Vec::new();
        let mut cancelled = false;
        for id in ids {
            let cancel = self.tasks.get(&id).is_some_and(|record| {
                matches!(
                    record.status,
                    TaskStatus::Scheduled | TaskStatus::Running | TaskStatus::Completed
                ) && record
                    .origin
                    .is_some_and(|origin| self.owner_is_within(origin, ancestor))
            });
            if cancel {
                cancelled = true;
                let record = self.tasks.get_mut(&id).expect("task is registered");
                record.status = TaskStatus::Cancelled;
                record.token.store(true, Ordering::SeqCst);
                record.deadline = None;
                continuations.push(record.continuation.take());
                jobs.push(record.job.take());
            }
        }
        for continuation in continuations {
            self.defer_value_drop(continuation);
        }
        for job in jobs {
            self.defer_value_drop(job.map(|job| Box::new(job) as Box<dyn Any>));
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
        if cancelled {
            self.bump_deadline_revision();
        }
    }

    pub(crate) fn cancel_window_tasks(&mut self, key: &'static str, activation: u32) {
        let mut continuations: Vec<Option<Continuation>> = Vec::new();
        let mut jobs: Vec<Option<ScheduledJob>> = Vec::new();
        let mut cancelled = false;
        for record in self.tasks.values_mut() {
            if !matches!(
                record.status,
                TaskStatus::Scheduled | TaskStatus::Running | TaskStatus::Completed
            ) {
                continue;
            }
            if let TaskOwner::Window(window) = record.owner
                && window.key == key
                && window.activation == activation
            {
                cancelled = true;
                record.status = TaskStatus::Cancelled;
                record.token.store(true, Ordering::SeqCst);
                record.deadline = None;
                continuations.push(record.continuation.take());
                jobs.push(record.job.take());
            }
        }
        // continuation 与 job 捕获用户值；析构必须发生在 State 借用之外，
        // 单条 panic 不能穿过 close_window/quit。
        for continuation in continuations {
            self.defer_value_drop(continuation);
        }
        for job in jobs {
            self.defer_value_drop(job.map(|job| Box::new(job) as Box<dyn Any>));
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
        if cancelled {
            self.bump_deadline_revision();
        }
    }

    pub(crate) fn task_target_live(&self, owner: TaskOwner) -> bool {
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
    /// 应用所有权任务作用域，不绑定任何窗口。
    ///
    /// 用它在没有窗口的 headless 驱动里启动任务；结果在窗口关闭后仍可提交
    /// 共享模型，并随 Runtime 结束而停止交付。窗口所有权作用域见
    /// [`WindowCtx::task_scope`](crate::WindowCtx::task_scope)。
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

    /// 设置调度修订号变化时的宿主通知回调。
    ///
    /// 回调在 runtime 处理内部、持有状态借用时调用；必须线程安全，且不能
    /// 访问本 runtime。它只应让宿主重新核对 [`Runtime::next_timeout`] 并
    /// 重新安排唯一截止唤醒；它不交付 worker 结果，也不消费 worker 唤醒的
    /// 合并标志。回调 panic 被捕获，不影响产生调度的 turn。
    pub fn set_schedule_wake_callback(&mut self, callback: impl Fn() + Send + Sync + 'static) {
        let slot = Arc::clone(&self.state.borrow().schedule_wake_callback);
        let mut slot = slot
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *slot = Some(Arc::new(callback));
    }

    /// 任务当前的生命周期状态。
    ///
    /// 句柄属于另一个 Runtime 或任务记录已被回收时返回 `None`；查询不改变
    /// 状态，也不消费结果。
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

    /// headless 驱动入口：登记一个延迟任务；到期后由 [`Runtime::dispatch_tick`]
    /// 启动一次 worker。
    ///
    /// 延迟从本次调用的采样读数起算；没有外层 turn 时这个入口自己建立采样
    /// 作用域。零延迟也不会内联执行 job。
    pub fn spawn_task_after<T, F>(
        &mut self,
        scope: TaskScope,
        after: Duration,
        job: F,
    ) -> Result<Task<T>, TaskError>
    where
        T: Send + 'static,
        F: FnOnce(TaskToken) -> T + Send + 'static,
    {
        let state = self.state.clone();
        if scope.runtime != state.borrow().id {
            return Err(TaskError::WrongRuntime);
        }
        let _sample = crate::clock::sample_runtime(&state);
        crate::context::install(&state, || scope.spawn_after(after, job))
    }

    /// 取消一个任务；取消可重复调用，已交付任务不撤销业务结果。
    ///
    /// headless 入口；处理器内可以直接调用 [`Task::cancel`]。
    pub fn cancel_task<T>(&mut self, task: Task<T>) -> Result<(), TaskError> {
        let state = self.state.clone();
        if task.runtime != state.borrow().id {
            return Err(TaskError::WrongRuntime);
        }
        let result = {
            let mut borrowed = state.borrow_mut();
            borrowed.cancel_task(task.id)
        };
        crate::runtime::drain_disposals(&state);
        result
    }

    /// 启动一个已经到期的延迟任务；worker 在 State 借用之外创建。
    ///
    /// `take_scheduled_task` 已经重验状态、所有权与截止；启动失败把任务记为
    /// Panicked 并返回带来源身份的 typed 失效，tick 报告携带它。
    pub(super) fn start_scheduled_task(
        &mut self,
        id: u32,
    ) -> Result<(), crate::runtime::DeadlineFault> {
        let now = with_state(|state| state.runtime_now());
        let Some(start) = with_state(|state| state.take_scheduled_task(id, now)) else {
            return Ok(());
        };
        let wake_callback = with_state(|state| std::sync::Arc::clone(&state.wake_callback));
        match spawn_worker(start.sender, start.token, start.job, wake_callback) {
            Ok(worker) => {
                with_state(|state| state.attach_worker(start.id, worker));
                Ok(())
            }
            Err(error) => {
                with_state(|state| state.mark_panicked(start.id));
                Err(crate::runtime::DeadlineFault::new(
                    crate::runtime::DeadlineSourceId::ScheduledTasks,
                    crate::runtime::DeadlinePhase::Execute,
                    crate::runtime::DeadlineFaultKind::Source(
                        crate::runtime::DeadlineSourceError::failed(
                            "start scheduled task",
                            error.to_string(),
                        ),
                    ),
                ))
            }
        }
    }

    /// 为任务登记 continuation；headless 与宿主之外的入口使用。
    ///
    /// continuation 在 [`Runtime::drive_tasks`] 的 `Delivery` turn 中运行，
    /// 可以提交模型或写仍存活的 UI Signal。任务结果只交付一次；窗口所有权
    /// 任务在 activation 关闭后不再交付。
    ///
    /// # Errors
    ///
    /// 句柄属于另一个 Runtime 返回 [`TaskError::WrongRuntime`]；目标窗口
    /// activation 已关闭或任务已取消时返回 [`TaskError::TargetClosed`]；任务
    /// 已经有 continuation，或已经交付/取消/panic 时返回
    /// [`TaskError::AlreadySettled`]。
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
