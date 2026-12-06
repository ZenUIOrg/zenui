//! toast 集成测试共用的小工具与词汇。

use std::time::Duration;

use zenui_behavior::kernel::{
    BehaviorHost, BehaviorKey, ChangeReason, Command, DispatchReport, FakeClock, TimerReport,
};
use zenui_behavior::toast::{
    ToastBehavior, ToastClose, ToastEvent, ToastId, ToastQueueConfig, ToastState,
};

/// 测试命令目标；生产行为使用 `ElementRef`。
pub type TestTarget = &'static str;
/// 测试命令词表。
pub type TestCommand = Command<TestTarget>;
/// 测试事件。
pub type TestEvent = ToastEvent<TestTarget>;
/// 测试状态。
pub type TestState = ToastState<TestTarget>;
/// 测试宿主的命令类型与时钟。
pub type TestHost = BehaviorHost<TestCommand, FakeClock>;
/// 测试实例句柄。
pub type TestKey = BehaviorKey<ToastBehavior<TestTarget>>;
/// 一次派发报告。
pub type TestReport = DispatchReport<TestCommand>;
/// 一次计时器轮询报告。
pub type TestTimerReport = TimerReport<TestCommand>;

/// 一个绑定假时钟的 toast 队列。
pub struct Harness {
    clock: FakeClock,
    host: TestHost,
    key: TestKey,
}

impl Harness {
    /// 默认配置（可见上限 5、Replace 去重）。
    pub fn new() -> Self {
        Self::with_queue(ToastQueueConfig::default())
    }

    /// 指定可见上限，其余取默认。
    pub fn with_max_visible(max_visible: usize) -> Self {
        Self::with_queue(ToastQueueConfig::new(max_visible))
    }

    /// 用完整队列配置启动行为。
    pub fn with_queue(queue: ToastQueueConfig) -> Self {
        let clock = FakeClock::new();
        let mut host = TestHost::new(clock.clone());
        let key = host
            .start(ToastBehavior::<TestTarget>::new(queue))
            .expect("start the toast behavior");
        Self { clock, host, key }
    }

    /// 注入时钟的当前读数。
    pub fn now(&self) -> Duration {
        self.clock.now()
    }

    /// 推进注入时钟。
    pub fn advance(&self, millis: u64) {
        self.clock.advance(Duration::from_millis(millis));
    }

    /// 直接设置注入时钟读数。
    pub fn set_now(&self, now: Duration) {
        self.clock.set(now);
    }

    /// 派发一个事件。
    pub fn dispatch(&mut self, event: TestEvent) -> TestReport {
        self.host.dispatch(&self.key, event)
    }

    /// 以当前时钟读数入队默认配置。
    pub fn enqueue(&mut self, target: TestTarget) -> TestReport {
        self.enqueue_config(zenui_behavior::toast::ToastConfig::new(target))
    }

    /// 以当前时钟读数入队给定配置。
    pub fn enqueue_config(
        &mut self,
        toast: zenui_behavior::toast::ToastConfig<TestTarget>,
    ) -> TestReport {
        let now = self.now();
        self.dispatch(TestEvent::Enqueue { toast, now })
    }

    /// 以当前时钟读数显式关闭。
    pub fn close(&mut self, id: ToastId) -> TestReport {
        let now = self.now();
        self.dispatch(TestEvent::Close {
            id,
            reason: ChangeReason::Imperative,
            now,
        })
    }

    /// 以当前时钟读数派发指针进入。
    pub fn pointer_enter(&mut self, id: ToastId) -> TestReport {
        let now = self.now();
        self.dispatch(TestEvent::PointerEnter { id, now })
    }

    /// 以当前时钟读数派发指针离开。
    pub fn pointer_leave(&mut self, id: ToastId) -> TestReport {
        let now = self.now();
        self.dispatch(TestEvent::PointerLeave { id, now })
    }

    /// 以当前时钟读数派发焦点进入。
    pub fn focus_in(&mut self, id: ToastId) -> TestReport {
        let now = self.now();
        self.dispatch(TestEvent::FocusIn { id, now })
    }

    /// 以当前时钟读数派发焦点离开。
    pub fn focus_out(&mut self, id: ToastId) -> TestReport {
        let now = self.now();
        self.dispatch(TestEvent::FocusOut { id, now })
    }

    /// 以当前时钟读数手动派发到期事件。
    pub fn expire(&mut self, id: ToastId) -> TestReport {
        let now = self.now();
        self.dispatch(TestEvent::Expire { id, now })
    }

    /// 窗口隐藏。
    pub fn window_hidden(&mut self) -> TestReport {
        self.dispatch(TestEvent::WindowHidden)
    }

    /// 窗口关闭。
    pub fn window_closed(&mut self) -> TestReport {
        self.dispatch(TestEvent::WindowClosed)
    }

    /// 结算到期计时器。
    pub fn poll(&mut self) -> TestTimerReport {
        self.host.poll_timers().expect("poll the host timers")
    }

    /// 当前队列状态。
    pub fn state(&self) -> &TestState {
        self.host.state(&self.key).expect("the behavior is running")
    }

    /// 当前可见标识，按显示顺序。
    pub fn visible(&self) -> Vec<ToastId> {
        self.state().visible().collect()
    }

    /// 当前排队标识。
    pub fn pending(&self) -> Vec<ToastId> {
        self.state().pending().collect()
    }

    /// 全部存活标识。
    pub fn ids(&self) -> Vec<ToastId> {
        let mut ids = self.visible();
        ids.extend(self.pending());
        ids
    }

    /// 最近分配的标识；必须至少有一条存活条目。
    pub fn last_id(&self) -> ToastId {
        self.ids()
            .into_iter()
            .max()
            .expect("a live toast is expected")
    }

    /// 最近一次状态替换的关闭记录。
    pub fn closed(&self) -> &[ToastClose] {
        self.state().closed()
    }

    /// 未触发的计时器数。
    pub fn timer_count(&self) -> usize {
        self.host.timer_count()
    }

    /// 宿主本身；用于停止与超时查询。
    pub fn host(&self) -> &TestHost {
        &self.host
    }
}

/// 打开命令。
pub fn open(target: TestTarget, reason: ChangeReason) -> TestCommand {
    Command::Open { target, reason }
}

/// 关闭命令。
pub fn close_command(target: TestTarget, reason: ChangeReason) -> TestCommand {
    Command::Close { target, reason }
}
