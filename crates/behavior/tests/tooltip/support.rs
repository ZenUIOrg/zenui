//! tooltip / hover card 集成 harness。
//!
//! 用例只经 `zenui_behavior::tooltip` 与 `kernel` 的公开 API 驱动状态机；
//! 目标使用静态标签代替 `ElementRef`，时间来自 `FakeClock`。

use std::time::Duration;

use zenui_behavior::kernel::{
    BehaviorHost, BehaviorKey, ChangeReason, Command, DispatchReport, FakeClock, TimerReport,
};
use zenui_behavior::popup::DismissReason;
use zenui_behavior::tooltip::{TooltipBehavior, TooltipConfig, TooltipEvent, TooltipState};

/// 测试命令目标；生产行为使用 `ElementRef`。
pub type TestTarget = &'static str;
/// 测试命令词表。
pub type TestCommand = Command<TestTarget>;
/// 测试事件。
pub type TestEvent = TooltipEvent;
/// 测试状态。
pub type TestState = TooltipState<TestTarget>;
/// 测试宿主的命令类型与时钟。
pub type TestHost = BehaviorHost<TestCommand, FakeClock>;
/// 测试实例句柄。
pub type TestKey = BehaviorKey<TooltipBehavior<TestTarget>>;
/// 一次派发报告。
pub type TestReport = DispatchReport<TestCommand>;
/// 一次计时器轮询报告。
pub type TestTimerReport = TimerReport<TestCommand>;

/// tooltip 的内容目标。
pub const CONTENT: TestTarget = "content";
/// tooltip 的锚点目标。
pub const ANCHOR: TestTarget = "anchor";

/// 一个绑定假时钟的 tooltip 行为。
pub struct Harness {
    clock: FakeClock,
    host: TestHost,
    key: TestKey,
}

impl Harness {
    /// 纯 tooltip 预设。
    pub fn tooltip() -> Self {
        Self::with_config(TooltipConfig::new(CONTENT, ANCHOR))
    }

    /// hover card 预设。
    pub fn hover_card() -> Self {
        Self::with_config(TooltipConfig::hover_card(CONTENT, ANCHOR))
    }

    /// 用完整配置启动行为。
    pub fn with_config(config: TooltipConfig<TestTarget>) -> Self {
        let clock = FakeClock::new();
        let mut host = TestHost::new(clock.clone());
        let key = host
            .start(TooltipBehavior::new(config))
            .expect("start the tooltip behavior");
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

    /// 派发一个事件。
    pub fn dispatch(&mut self, event: TestEvent) -> TestReport {
        self.host.dispatch(&self.key, event)
    }

    /// 以当前时钟读数进入锚点。
    pub fn enter_anchor(&mut self) -> TestReport {
        let now = self.now();
        self.dispatch(TestEvent::PointerEnterAnchor { now })
    }

    /// 以当前时钟读数离开锚点。
    pub fn leave_anchor(&mut self) -> TestReport {
        let now = self.now();
        self.dispatch(TestEvent::PointerLeaveAnchor { now })
    }

    /// 以当前时钟读数聚焦锚点。
    pub fn focus_anchor(&mut self) -> TestReport {
        let now = self.now();
        self.dispatch(TestEvent::FocusAnchor { now })
    }

    /// 以当前时钟读数让锚点失焦。
    pub fn blur_anchor(&mut self) -> TestReport {
        let now = self.now();
        self.dispatch(TestEvent::BlurAnchor { now })
    }

    /// 以当前时钟读数进入内容。
    pub fn enter_content(&mut self) -> TestReport {
        let now = self.now();
        self.dispatch(TestEvent::PointerEnterContent { now })
    }

    /// 以当前时钟读数离开内容。
    pub fn leave_content(&mut self) -> TestReport {
        let now = self.now();
        self.dispatch(TestEvent::PointerLeaveContent { now })
    }

    /// 以当前时钟读数让内容获得焦点。
    pub fn focus_content(&mut self) -> TestReport {
        let now = self.now();
        self.dispatch(TestEvent::FocusContent { now })
    }

    /// 以当前时钟读数让内容失焦。
    pub fn blur_content(&mut self) -> TestReport {
        let now = self.now();
        self.dispatch(TestEvent::BlurContent { now })
    }

    /// Escape。
    pub fn escape(&mut self) -> TestReport {
        self.dispatch(TestEvent::Escape)
    }

    /// 指针按在内容内或外。
    pub fn outside_press(&mut self, hit_inside: bool) -> TestReport {
        self.dispatch(TestEvent::OutsidePress { hit_inside })
    }

    /// 已提交场景的锚点可见性。
    pub fn anchor_visible(&mut self, visible: bool) -> TestReport {
        self.dispatch(TestEvent::AnchorVisibility { visible })
    }

    /// 锚点身份失效。
    pub fn anchor_lost(&mut self) -> TestReport {
        self.dispatch(TestEvent::AnchorLost)
    }

    /// 锚点卸载。
    pub fn trigger_unmounted(&mut self) -> TestReport {
        self.dispatch(TestEvent::TriggerUnmounted)
    }

    /// 同步禁用状态。
    pub fn set_disabled(&mut self, disabled: bool) -> TestReport {
        self.dispatch(TestEvent::SetDisabled { disabled })
    }

    /// 进入动画完成。
    pub fn enter_finished(&mut self) -> TestReport {
        self.dispatch(TestEvent::EnterFinished)
    }

    /// 退出动画完成。
    pub fn exit_finished(&mut self) -> TestReport {
        self.dispatch(TestEvent::ExitFinished)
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

    /// 当前状态。
    pub fn state(&self) -> &TestState {
        self.host.state(&self.key).expect("the behavior is running")
    }

    /// 未触发的计时器数。
    pub fn timer_count(&self) -> usize {
        self.host.timer_count()
    }

    /// 宿主本身；用于超时与停止查询。
    pub fn host(&self) -> &TestHost {
        &self.host
    }

    /// 进入锚点、推进完整打开延迟并轮询计时器。
    ///
    /// 返回轮询产生的应用命令；调用方断言打开命令与阶段。
    pub fn open_after_delay(&mut self) -> Vec<TestCommand> {
        let delay = self.state().open_delay();
        let entered = self.enter_anchor();
        assert!(
            entered.commands().is_empty(),
            "the entry only arms the delay"
        );
        self.clock.advance(delay);
        let polled = self.poll();
        assert_eq!(polled.fired(), 1, "the open delay fires once");
        polled.into_commands()
    }

    /// 最近一次关闭原因。
    pub fn last_close(&self) -> Option<DismissReason> {
        self.state().last_close()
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
