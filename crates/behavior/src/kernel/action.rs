//! 异步 action 契约（[`ActionRunner`]、[`ActionDetails`] 与 [`ActionToken`]）。
//!
//! 把按钮、关闭动作、确认动作等可触发异步工作的交互收敛到统一契约：
//! - `pending` 状态由 [`ActionRunner`] 自身拥有，不要求调用方手工维护 `loading` 布尔值；
//!   进行中拒绝重复进入，结算（成功或失败）后自动退出 `pending`；
//! - 动作发起时的 [`ChangeSource`] 随 [`ActionDetails`] 跨异步边界传回成功回调；
//!   调用方在异步完成后若继续触发下游变更（如保存后关闭对话框），通过
//!   [`ActionDetails::resolve_change`] 或 [`ActionDetails::change_options`] 显式传递：
//!   对默认程序化原因（`Imperative`）仅 [`ChangeSource::Agent`] 跨异步保留，其余交互来源
//!   按 `resolve_source` 规则收敛为 `Programmatic`（传入交互原因时则保留原输入来源）；
//! - 同步或异步失败进入 [`ActionRunner::error`] 状态而不是逃逸为未处理异常；
//! - 组件卸载（[`ActionRunner::bind_owner`] / [`ActionRunner::dispose`]）立即取消
//!   未完成的异步工作并失效令牌，迟到结果不产生任何状态变化或回调；
//! - 若挂载了 [`Announcer`]，持续 `pending` 超过阈值（默认 1000 ms）时经由共享
//!   播报器礼貌播报等待提示；在阈值前完成或卸载则不播报。

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use zenui_runtime::{MountCx, MountResult, Task, TaskError, TaskScope, TaskToken};

static NEXT_RUNNER_ID: AtomicU64 = AtomicU64::new(1);

use crate::announce::Announcer;

use super::change::{ChangeReason, ChangeSource, resolve_source};
use super::clock::Clock;
use super::controller::ChangeOptions;

/// 动作等待超过阈值时的默认礼貌播报文本，与 UI SDK `action.ts` 一致。
pub const DEFAULT_PENDING_ANNOUNCEMENT: &str = "Loading";

/// 触发礼貌等待播报的默认 `pending` 持续时长（1000 ms），与 UI SDK `action.ts` 一致。
pub const DEFAULT_PENDING_ANNOUNCE_DELAY: Duration = Duration::from_secs(1);

/// 传给动作处理器与完成回调的来源详情。
///
/// 异步工作跨越 `await` 或 worker 交付边界后，原始输入事件已经结束；若完成回调希望
/// 后续变更继续归因到最初的触发者（如 `Agent`、`Mouse`、`Keyboard`），需显式携带
/// 本结构并调用 [`resolve_change`](Self::resolve_change) 或
/// [`change_options`](Self::change_options)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ActionDetails {
    source: ChangeSource,
}

impl ActionDetails {
    /// 以给定的触发来源构造动作详情。
    pub const fn new(source: ChangeSource) -> Self {
        Self { source }
    }

    /// 启动本次动作的输入来源。
    pub const fn source(self) -> ChangeSource {
        self.source
    }

    /// 显式把本次动作的来源作为 `cause` 传给 [`resolve_source`]，用于跨异步边界的下游变更。
    pub const fn resolve_change(
        self,
        reason: ChangeReason,
        event_source: Option<ChangeSource>,
    ) -> ChangeSource {
        resolve_source(reason, event_source, Some(self.source))
    }

    /// 转换为控制器写入选项 [`ChangeOptions`]；`Agent` 来源保持代理归因，其他来源按
    /// [`ChangeOptions::with_source`] 透传。
    pub const fn change_options(self) -> ChangeOptions {
        ChangeOptions::new().with_source(self.source)
    }
}

/// [`ActionRunner`] 的播报配置。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionConfig {
    pending_announcement: String,
    announce_delay: Duration,
}

impl Default for ActionConfig {
    fn default() -> Self {
        Self {
            pending_announcement: DEFAULT_PENDING_ANNOUNCEMENT.to_owned(),
            announce_delay: DEFAULT_PENDING_ANNOUNCE_DELAY,
        }
    }
}

impl ActionConfig {
    /// 覆盖持续 `pending` 超过阈值时礼貌播报的文本。
    #[must_use]
    pub fn pending_announcement(mut self, text: impl Into<String>) -> Self {
        self.pending_announcement = text.into();
        self
    }

    /// 覆盖触发礼貌等待播报的持续时长阈值。
    #[must_use]
    pub fn announce_delay(mut self, delay: Duration) -> Self {
        self.announce_delay = delay;
        self
    }

    /// 当前配置的等待播报文本。
    pub fn pending_announcement_text(&self) -> &str {
        &self.pending_announcement
    }

    /// 当前配置的等待播报阈值。
    pub fn announce_delay_duration(&self) -> Duration {
        self.announce_delay
    }
}

/// 一次进行中的异步动作令牌，绑定所属 [`ActionRunner`] 身份、代际与触发来源。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ActionToken {
    runner_id: u64,
    generation: u64,
    source: ChangeSource,
}

impl ActionToken {
    /// 启动该异步动作时的输入来源。
    pub const fn source(self) -> ChangeSource {
        self.source
    }
}

/// [`ActionRunner::run_task`] 返回的受管异步任务句柄。
///
/// 通过 [`cancel`](Self::cancel) 取消时会同时取消底层 runtime 任务并立即结算
/// [`ActionRunner`] 的 `pending` 状态；[`task`](Self::task) 供只读查询
/// `Runtime::task_status`。即使底层任务因窗口关闭或外部取消被 runtime 丢弃，
/// continuation 携带的析构守卫也会自动解除 `pending`，防止运行器永久卡在等待态。
pub struct ActionTask<T, E, Clk> {
    task: Task<Result<T, E>>,
    runner: ActionRunner<E, Clk>,
    token: ActionToken,
}

impl<T, E, Clk> fmt::Debug for ActionTask<T, E, Clk> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ActionTask")
            .field("task", &self.task)
            .field("token", &self.token)
            .finish()
    }
}

impl<T, E: 'static, Clk: Clock + 'static> ActionTask<T, E, Clk> {
    /// 底层 runtime 任务句柄（供 `Runtime::task_status` 查询）。
    pub const fn task(&self) -> Task<Result<T, E>> {
        self.task
    }

    /// 本次任务对应的动作令牌。
    pub const fn token(&self) -> ActionToken {
        self.token
    }

    /// 取消本次任务并立即结算运行器的 `pending` 状态。
    pub fn cancel(self) -> Result<(), TaskError> {
        let res = self.task.cancel();
        self.runner.cancel_token(self.token);
        res
    }
}

/// 同步动作调用 [`ActionRunner::run_sync`] 的结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncActionOutcome {
    /// 同步成功并已调用 `on_done`。
    Completed,
    /// 动作显式取消，未调用 `on_done` 且不进入错误态。
    Canceled,
    /// 动作失败，错误已写入部件错误状态。
    Failed,
    /// 实例当前正处于 `pending` 或已卸载，拒绝执行。
    Rejected,
}

/// 经 [`ActionRunner::run_task`] 启动 runtime 任务时的失败原因。
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ActionTaskError {
    /// 实例正在等待上一个异步动作或已卸载，拒绝启动。
    BusyOrDisposed,
    /// runtime 拒绝启动任务或登记 continuation。
    Task(TaskError),
}

type CancelHook = Box<dyn FnOnce()>;

struct ActionInner<E, Clk> {
    runner_id: u64,
    config: ActionConfig,
    announcer: Option<Announcer<Clk>>,
    next_generation: u64,
    active_generation: Option<u64>,
    active_source: Option<ChangeSource>,
    announce_deadline: Option<Duration>,
    announced: bool,
    cancel_hook: Option<CancelHook>,
    error: Option<Rc<E>>,
    disposed: bool,
}

/// 实例级异步 action 契约运行器。
///
/// `Clone` 共享同一份实例状态，时间由注入时钟 `Clk` 驱动，不设全局单例。
/// 可直接配合纯令牌（[`start`](Self::start) / [`complete`](Self::complete)）做确定性测试，
/// 也可经 [`run_task`](Self::run_task) 接入 runtime 的 [`TaskScope`] 与卸载取消。
pub struct ActionRunner<E, Clk> {
    clock: Rc<Clk>,
    inner: Rc<RefCell<ActionInner<E, Clk>>>,
}

impl<E, Clk> Clone for ActionRunner<E, Clk> {
    fn clone(&self) -> Self {
        Self {
            clock: Rc::clone(&self.clock),
            inner: Rc::clone(&self.inner),
        }
    }
}

impl<E: fmt::Debug, Clk> fmt::Debug for ActionRunner<E, Clk> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let inner = self.inner.borrow();
        f.debug_struct("ActionRunner")
            .field("pending", &inner.active_generation.is_some())
            .field("active_source", &inner.active_source)
            .field("announced", &inner.announced)
            .field("error", &inner.error)
            .field("disposed", &inner.disposed)
            .finish()
    }
}

impl<E: 'static, Clk: Clock + 'static> ActionRunner<E, Clk> {
    /// 以默认配置（1000 ms 后礼貌播报 `"Loading"`）创建异步 action 运行器。
    pub fn new(clock: Clk) -> Self {
        Self::with_config(clock, ActionConfig::default())
    }

    /// 以显式配置创建异步 action 运行器。
    pub fn with_config(clock: Clk, config: ActionConfig) -> Self {
        let runner_id = NEXT_RUNNER_ID.fetch_add(1, Ordering::Relaxed);
        Self {
            clock: Rc::new(clock),
            inner: Rc::new(RefCell::new(ActionInner {
                runner_id,
                config,
                announcer: None,
                next_generation: 1,
                active_generation: None,
                active_source: None,
                announce_deadline: None,
                announced: false,
                cancel_hook: None,
                error: None,
                disposed: false,
            })),
        }
    }

    /// 接入共享播报器，用于在 `pending` 超过阈值时发出礼貌播报。
    #[must_use]
    pub fn with_announcer(self, announcer: Announcer<Clk>) -> Self {
        self.set_announcer(Some(announcer));
        self
    }

    /// 安装或移除共享播报器。
    pub fn set_announcer(&self, announcer: Option<Announcer<Clk>>) {
        let _old = std::mem::replace(&mut self.inner.borrow_mut().announcer, announcer);
    }

    /// 绑定到组件挂载 owner；卸载时立即取消未完成的异步工作并失效令牌。
    pub fn bind_owner(&self, cx: &mut MountCx<'_>) -> MountResult<()> {
        let runner = self.clone();
        cx.on_cleanup(move || {
            runner.dispose();
        })?;
        Ok(())
    }

    /// 动作契约当前是否处于 `pending` 状态（由本结构拥有，不由调用方自管）。
    pub fn is_pending(&self) -> bool {
        self.inner.borrow().active_generation.is_some()
    }

    /// 当前进行中异步动作的触发来源；非 `pending` 时为 `None`。
    pub fn active_source(&self) -> Option<ChangeSource> {
        self.inner.borrow().active_source
    }

    /// 实例是否已经卸载/停止。
    pub fn is_disposed(&self) -> bool {
        self.inner.borrow().disposed
    }

    /// 借用当前捕获的错误状态（失败进入部件 error 状态，不逃逸）。
    pub fn with_error<R>(&self, f: impl FnOnce(Option<&E>) -> R) -> R {
        let error = self.inner.borrow().error.clone();
        f(error.as_deref())
    }

    /// 清除上一次动作留下的错误状态。
    pub fn clear_error(&self) {
        let old = self.inner.borrow_mut().error.take();
        drop(old);
    }

    /// 运行一次同步动作：不进入 `pending`；返回 `Ok(true)` 时以原 `source` 调用 `on_done`，
    /// 返回 `Ok(false)` 视为取消，返回 `Err(e)` 时把错误写入部件状态而不逃逸。
    pub fn run_sync(
        &self,
        source: ChangeSource,
        action: impl FnOnce(ActionDetails) -> Result<bool, E>,
        on_done: impl FnOnce(ActionDetails),
    ) -> SyncActionOutcome {
        let old_error = {
            let mut inner = self.inner.borrow_mut();
            if inner.disposed || inner.active_generation.is_some() {
                return SyncActionOutcome::Rejected;
            }
            inner.error.take()
        };
        drop(old_error);
        // 释放旧错误期间 `E::Drop` 可能重入 `dispose` 或 `start`；执行用户动作前重新校验存活与空闲。
        let blocked = {
            let inner = self.inner.borrow();
            inner.disposed || inner.active_generation.is_some()
        };
        if blocked {
            return SyncActionOutcome::Rejected;
        }
        let details = ActionDetails::new(source);
        match action(details) {
            Ok(true) => {
                if self.is_disposed() {
                    return SyncActionOutcome::Rejected;
                }
                on_done(details);
                SyncActionOutcome::Completed
            }
            Ok(false) => SyncActionOutcome::Canceled,
            Err(err) => {
                let err = Rc::new(err);
                let (disposed, old_error) = {
                    let mut inner = self.inner.borrow_mut();
                    if !inner.disposed {
                        (false, inner.error.replace(err))
                    } else {
                        (true, Some(err))
                    }
                };
                drop(old_error);
                if disposed {
                    SyncActionOutcome::Rejected
                } else {
                    SyncActionOutcome::Failed
                }
            }
        }
    }

    /// 开启一次异步动作并把实例置为 `pending`；正在执行或已卸载时返回 `None`。
    ///
    /// 返回的 [`ActionToken`] 携带代际与触发来源，供异步完成后传入
    /// [`complete`](Self::complete)。
    pub fn start(&self, source: ChangeSource) -> Option<ActionToken> {
        // 先取走并释放旧错误与残余取消钩子，再重新校验并提交 `active_generation`：
        // 若 `E::Drop` 重入 `dispose`/`start` 或发生 panic，绝不留下无令牌的永久 pending 状态。
        let (old_hook, old_error) = {
            let mut inner = self.inner.borrow_mut();
            if inner.disposed || inner.active_generation.is_some() {
                return None;
            }
            (inner.cancel_hook.take(), inner.error.take())
        };
        drop(old_hook);
        drop(old_error);
        // 在内部借用外读取注入时钟，防止自定义 `Clock::now` 重入 `ActionRunner` 引发借用冲突。
        let now = self.clock.now();

        let mut inner = self.inner.borrow_mut();
        if inner.disposed || inner.active_generation.is_some() {
            return None;
        }
        let runner_id = inner.runner_id;
        let generation = inner.next_generation;
        inner.next_generation = inner.next_generation.saturating_add(1);
        let delay = inner.config.announce_delay;
        inner.active_generation = Some(generation);
        inner.active_source = Some(source);
        inner.announce_deadline = Some(now.saturating_add(delay));
        inner.announced = false;
        Some(ActionToken {
            runner_id,
            generation,
            source,
        })
    }

    /// 为当前活动异步动作登记取消钩子；当动作取消或组件卸载时调用一次。
    ///
    /// 令牌属于其它 [`ActionRunner`] 实例或已过时时静默忽略。
    pub fn set_cancel_hook(&self, token: ActionToken, hook: impl FnOnce() + 'static) {
        let mut _old_hook = None;
        {
            let mut inner = self.inner.borrow_mut();
            if !inner.disposed
                && inner.runner_id == token.runner_id
                && inner.active_generation == Some(token.generation)
            {
                _old_hook = inner.cancel_hook.replace(Box::new(hook));
            }
        }
    }

    /// 结算一次异步动作。
    ///
    /// 若令牌来自其它运行器或已因取消、卸载而失效，直接忽略迟到结果并返回 `false`：
    /// 不修改 `pending`/`error`，也不调用 `on_done`。
    pub fn complete(
        &self,
        token: ActionToken,
        result: Result<(), E>,
        on_done: impl FnOnce(ActionDetails),
    ) -> bool {
        let (expected_next_generation, details, old_hook, old_error) = {
            let mut inner = self.inner.borrow_mut();
            if inner.disposed
                || inner.runner_id != token.runner_id
                || inner.active_generation != Some(token.generation)
            {
                return false;
            }
            inner.active_generation = None;
            inner.active_source = None;
            inner.announce_deadline = None;
            inner.announced = false;
            let expected_next_generation = inner.next_generation;
            let old_hook = inner.cancel_hook.take();
            let mut old_error = None;
            let details = match result {
                Ok(()) => Some(ActionDetails::new(token.source)),
                Err(err) => {
                    old_error = inner.error.replace(Rc::new(err));
                    None
                }
            };
            (expected_next_generation, details, old_hook, old_error)
        };
        drop(old_hook);
        drop(old_error);
        if let Some(details) = details {
            // 释放旧取消钩子或旧错误期间可能重入 `dispose()` 或启动新一轮 `start()`；
            // 仅当运行器仍存活且未被新一轮动作取代时才执行完成副作用。
            let stale = {
                let inner = self.inner.borrow();
                inner.disposed
                    || inner.next_generation != expected_next_generation
                    || inner.active_generation.is_some()
            };
            if stale {
                return false;
            }
            on_done(details);
        }
        true
    }

    /// 在 runtime [`TaskScope`] 上启动异步 worker 任务并由本契约拥有 `pending`、
    /// 错误状态、卸载取消与跨交付边界的 [`ActionDetails`] 来源保留。
    pub fn run_task<T, Job, Done>(
        &self,
        scope: TaskScope,
        source: ChangeSource,
        job: Job,
        on_done: Done,
    ) -> Result<ActionTask<T, E, Clk>, ActionTaskError>
    where
        T: Send + 'static,
        E: Send + 'static,
        Job: FnOnce(TaskToken) -> Result<T, E> + Send + 'static,
        Done: FnOnce(T, ActionDetails) + 'static,
    {
        let Some(token) = self.start(source) else {
            return Err(ActionTaskError::BusyOrDisposed);
        };
        let task = match scope.spawn(job) {
            Ok(task) => task,
            Err(err) => {
                self.cancel_token(token);
                return Err(ActionTaskError::Task(err));
            }
        };
        self.set_cancel_hook(token, move || {
            let _ = task.cancel();
        });

        // 无论任务是正常交付，还是因外部 `Task::cancel()`、窗口关闭或 worker panic 被
        // runtime 丢弃 continuation，都保证 `pending` 状态一定被清理而不会永久卡死。
        struct PendingTaskGuard<E: 'static, Clk: Clock + 'static> {
            runner: ActionRunner<E, Clk>,
            token: ActionToken,
            settled: bool,
        }
        impl<E: 'static, Clk: Clock + 'static> Drop for PendingTaskGuard<E, Clk> {
            fn drop(&mut self) {
                if !self.settled {
                    self.runner.cancel_token(self.token);
                }
            }
        }
        let pending_guard = PendingTaskGuard {
            runner: self.clone(),
            token,
            settled: false,
        };
        let runner = self.clone();
        if let Err(err) = task.on_done(move |result| {
            // 整块移动 `pending_guard` 进闭包，确保外部取消丢弃 continuation 时触发 `Drop`。
            let mut guard = pending_guard;
            guard.settled = true;
            match result {
                Ok(value) => {
                    let mut payload = Some(value);
                    let mut callback = Some(on_done);
                    let _ = runner.complete(token, Ok(()), move |details| {
                        if let (Some(value), Some(cb)) = (payload.take(), callback.take()) {
                            cb(value, details);
                        }
                    });
                }
                Err(err) => {
                    let _ = runner.complete(token, Err(err), |_| {});
                }
            }
            Ok(())
        }) {
            let _ = task.cancel();
            self.cancel_token(token);
            return Err(ActionTaskError::Task(err));
        }
        Ok(ActionTask {
            task,
            runner: self.clone(),
            token,
        })
    }

    fn cancel_token(&self, token: ActionToken) -> bool {
        let hook = {
            let mut inner = self.inner.borrow_mut();
            if inner.runner_id != token.runner_id
                || inner.active_generation != Some(token.generation)
            {
                return false;
            }
            inner.active_generation = None;
            inner.active_source = None;
            inner.announce_deadline = None;
            inner.announced = false;
            inner.cancel_hook.take()
        };
        if let Some(hook) = hook {
            hook();
        }
        true
    }

    /// 取消当前进行中的异步动作，触发取消钩子并失效活动令牌。
    pub fn cancel_active(&self) -> bool {
        let hook = {
            let mut inner = self.inner.borrow_mut();
            if inner.active_generation.is_none() {
                return false;
            }
            inner.active_generation = None;
            inner.active_source = None;
            inner.announce_deadline = None;
            inner.announced = false;
            inner.cancel_hook.take()
        };
        if let Some(hook) = hook {
            hook();
        }
        true
    }

    /// 卸载/停止运行器：取消当前活动异步动作并拒绝之后所有启动与迟到结算。
    pub fn dispose(&self) {
        let hook = {
            let mut inner = self.inner.borrow_mut();
            inner.disposed = true;
            inner.active_generation = None;
            inner.active_source = None;
            inner.announce_deadline = None;
            inner.announced = false;
            inner.cancel_hook.take()
        };
        if let Some(hook) = hook {
            hook();
        }
    }

    /// 距礼貌等待播报触发的剩余时长；未接入 [`Announcer`]、非等待或已播报时返回 `None`。
    ///
    /// 共享 [`Announcer`] 的写入定时由播报器自身的 `next_timeout`/`poll` 驱动，
    /// 不混入本方法，避免宿主调度器对 `ActionRunner::poll()` 产生 0 ms 空转。
    pub fn next_timeout(&self) -> Option<Duration> {
        let deadline = {
            let inner = self.inner.borrow();
            if inner.disposed
                || inner.announcer.is_none()
                || inner.announced
                || inner.active_generation.is_none()
            {
                return None;
            }
            inner.announce_deadline?
        };
        Some(deadline.saturating_sub(self.clock.now()))
    }

    /// 按注入时钟轮询等待播报阈值；达到阈值时经由所接 [`Announcer`] 发出礼貌播报并返回 `true`。
    pub fn poll(&self) -> bool {
        let now = self.clock.now();
        let to_announce = {
            let mut inner = self.inner.borrow_mut();
            if inner.disposed || inner.announced || inner.active_generation.is_none() {
                return false;
            }
            let Some(deadline) = inner.announce_deadline else {
                return false;
            };
            let Some(announcer) = inner.announcer.clone() else {
                // 尚未接入播报器时不消费阈值，以便后续调用 `set_announcer(Some(..))` 后仍可补发等待播报。
                return false;
            };
            if now < deadline {
                return false;
            }
            inner.announced = true;
            inner.announce_deadline = None;
            (announcer, inner.config.pending_announcement.clone())
        };
        to_announce.0.announce_polite(to_announce.1)
    }
}

impl<E: Clone + 'static, Clk: Clock + 'static> ActionRunner<E, Clk> {
    /// 读取当前捕获的错误克隆。
    pub fn error(&self) -> Option<E> {
        let error = self.inner.borrow().error.clone();
        error.map(|err| (*err).clone())
    }
}
