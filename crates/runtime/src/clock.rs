//! 运行时时钟：每个 runtime 唯一的注入来源与 turn 固定读数。
//!
//! 生产 runtime 读取单调 [`Instant`]；headless runtime 用可推进的 [`FakeClock`]。
//! 来源在构造时选定，挂载后不替换。所有可运行处理器的入口在最外层 turn
//! 采样一次读数，并通过 RAII 作用域安装为该 runtime 的固定读数；行为层经
//! [`RuntimeClock`] 读取它，因此事件载荷、计时器截止算术与剩余时间查询共用
//! 同一个“现在”，而不是各自读取系统时间。
//!
//! 不变量：
//!
//! - 同一 runtime 同时至多有一个固定读数；嵌套结算继承外层读数，不重新采样。
//! - 读数只增不减的来源（生产 `Instant`）；假时钟允许倒退，迟到或重复的
//!   到期请求只按当前读数重新核对，不会把仍在未来的截止提前触发。
//! - [`RuntimeClock`] 不创建线程、不安排唤醒；宿主按截止查询自行设置定时器。

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// headless 与测试使用的可推进时钟。
///
/// 克隆共享同一读数。`advance` 饱和推进、不 panic 或回绕；`set` 允许倒退，
/// 用来验证过期计时器不会提前触发。runtime 构造时注入它，之后所有行为
/// 适配器都通过 [`RuntimeClock`] 读到同一个读数。
#[derive(Clone, Debug, Default)]
pub struct FakeClock {
    now: Rc<Cell<Duration>>,
}

impl FakeClock {
    /// 从读数 `0` 开始。
    pub fn new() -> Self {
        Self {
            now: Rc::new(Cell::new(Duration::ZERO)),
        }
    }

    /// 从给定读数开始。
    pub fn at(now: Duration) -> Self {
        Self {
            now: Rc::new(Cell::new(now)),
        }
    }

    /// 当前读数。
    pub fn now(&self) -> Duration {
        self.now.get()
    }

    /// 推进读数并返回新读数；溢出时停在 [`Duration::MAX`]。
    pub fn advance(&self, delta: Duration) -> Duration {
        let next = self.now.get().saturating_add(delta);
        self.now.set(next);
        next
    }

    /// 直接设置读数；用于倒退与跨越大间隔的测试。
    pub fn set(&self, now: Duration) {
        self.now.set(now);
    }
}

/// runtime 时钟来源；构造时二选一，之后只读。
#[derive(Clone)]
pub(crate) enum ClockSource {
    Real { start: Instant },
    Fake(FakeClock),
}

impl ClockSource {
    pub(crate) fn real() -> Self {
        Self::Real {
            start: Instant::now(),
        }
    }

    pub(crate) fn fake(clock: FakeClock) -> Self {
        Self::Fake(clock)
    }

    fn now(&self) -> Duration {
        match self {
            Self::Real { start } => start.elapsed(),
            Self::Fake(clock) => clock.now(),
        }
    }
}

/// 一个 runtime 共享的时钟来源。
pub(crate) struct ClockShared {
    source: ClockSource,
}

impl ClockShared {
    pub(crate) fn new(source: ClockSource) -> Rc<Self> {
        Rc::new(Self { source })
    }

    fn now(&self) -> Duration {
        self.source.now()
    }
}

/// runtime 的只读时钟句柄。
///
/// 在 turn 内读取外层 turn 的固定读数；没有安装读数时读取来源当前值。
/// 句柄只回答时间，不创建线程、不安排唤醒，也不暴露来源选择入口。
#[derive(Clone)]
pub struct RuntimeClock {
    runtime: u32,
    shared: Rc<ClockShared>,
}

impl RuntimeClock {
    pub(crate) fn new(runtime: u32, shared: Rc<ClockShared>) -> Self {
        Self { runtime, shared }
    }

    /// 所属 runtime 身份。
    pub const fn runtime_id(&self) -> u32 {
        self.runtime
    }

    /// 当前读数：turn 外的来源值，或最外层 turn 安装的固定读数。
    pub fn now(&self) -> Duration {
        reading(self.runtime).unwrap_or_else(|| self.shared.now())
    }

    /// 假时钟的共享推进句柄；生产来源返回 `None`。
    pub(crate) fn fake_handle(&self) -> Option<FakeClock> {
        match &self.shared.source {
            ClockSource::Real { .. } => None,
            ClockSource::Fake(clock) => Some(clock.clone()),
        }
    }
}

impl fmt::Debug for RuntimeClock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RuntimeClock")
            .field("runtime", &self.runtime)
            .field("now", &self.now())
            .finish_non_exhaustive()
    }
}

thread_local! {
    /// 当前线程安装的固定读数；按 runtime 身份查找，栈保证嵌套 turn 继承外层。
    static READINGS: RefCell<Vec<(u32, Duration)>> = const { RefCell::new(Vec::new()) };
}

/// 查询当前线程是否为该 runtime 安装了固定读数。
pub(crate) fn reading(runtime: u32) -> Option<Duration> {
    READINGS.with(|readings| {
        readings
            .borrow()
            .iter()
            .rev()
            .find(|(id, _)| *id == runtime)
            .map(|(_, now)| *now)
    })
}

/// 一次采样作用域；只有最外层为某 runtime 建立读数，Drop 时清除。
///
/// 嵌套结算（同一公开入口内的排队 Intent、结构刷新或生命周期分批）看到
/// 已有读数就直接继承，不重新采样；退出或 unwind 后外层读数仍然有效。
pub(crate) struct ClockSample {
    runtime: u32,
    installed: bool,
}

impl ClockSample {
    /// 为 runtime 建立固定读数；已有读数时不重复安装。
    pub(crate) fn enter(runtime: u32, shared: &ClockShared) -> Self {
        let installed = READINGS.with(|readings| {
            let mut readings = readings.borrow_mut();
            if readings.iter().any(|(id, _)| *id == runtime) {
                return false;
            }
            readings.push((runtime, shared.now()));
            true
        });
        Self { runtime, installed }
    }

    /// 用只读句柄建立固定读数。
    pub(crate) fn enter_clock(clock: &RuntimeClock) -> Self {
        Self::enter(clock.runtime, &clock.shared)
    }
}

impl Drop for ClockSample {
    fn drop(&mut self) {
        if !self.installed {
            return;
        }
        READINGS.with(|readings| {
            let mut readings = readings.borrow_mut();
            if readings.last().is_some_and(|(id, _)| *id == self.runtime) {
                readings.pop();
            } else {
                // unwind 穿过其它 runtime 的嵌套读数时仍要移除本 runtime 的
                // 条目，不能让过期读数留在栈里。
                if let Some(index) = readings.iter().rposition(|(id, _)| *id == self.runtime) {
                    readings.remove(index);
                }
            }
        });
    }
}

/// 从安装的 runtime 状态采样；用于 [`crate::context::install`] 的最外层入口。
pub(crate) fn sample_installed(state: &Rc<RefCell<crate::runtime::State>>) -> Option<ClockSample> {
    // install 边界不持有 State 的可变借用；借用失败说明调用方在活动借用内
    // 安装上下文，这时不伪造读数，行为读取来源当前值。
    let clock = state.try_borrow().ok().map(|state| state.clock.clone())?;
    Some(ClockSample::enter_clock(&clock))
}

/// 在显式入口（tick、宿主查询、无 turn 的任务登记）建立采样作用域。
pub(crate) fn sample_runtime(state: &Rc<RefCell<crate::runtime::State>>) -> ClockSample {
    let clock = state.borrow().clock.clone();
    ClockSample::enter_clock(&clock)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handle(shared: &Rc<ClockShared>, runtime: u32) -> RuntimeClock {
        RuntimeClock::new(runtime, Rc::clone(shared))
    }

    #[test]
    fn a_fake_source_advances_and_saturates() {
        let fake = FakeClock::new();
        let shared = ClockShared::new(ClockSource::fake(fake.clone()));
        let clock = handle(&shared, 1);
        assert_eq!(clock.now(), Duration::ZERO);
        fake.advance(Duration::from_millis(40));
        assert_eq!(clock.now(), Duration::from_millis(40));
        fake.set(Duration::MAX - Duration::from_millis(1));
        fake.advance(Duration::from_secs(1));
        assert_eq!(clock.now(), Duration::MAX);
    }

    #[test]
    fn an_installed_reading_wins_and_nested_samples_inherit() {
        let fake = FakeClock::new();
        let shared = ClockShared::new(ClockSource::fake(fake.clone()));
        let clock = handle(&shared, 7);
        let outer = ClockSample::enter_clock(&clock);
        assert_eq!(clock.now(), Duration::ZERO);
        fake.advance(Duration::from_millis(10));
        assert_eq!(clock.now(), Duration::ZERO, "the outer sample is fixed");
        {
            let _inner = ClockSample::enter_clock(&clock);
            fake.advance(Duration::from_millis(10));
            assert_eq!(clock.now(), Duration::ZERO, "nested turns inherit");
        }
        drop(outer);
        assert_eq!(
            clock.now(),
            Duration::from_millis(20),
            "outside a turn the source value is read"
        );
    }

    #[test]
    fn another_runtime_does_not_steal_the_reading() {
        let fake = FakeClock::new();
        let shared = ClockShared::new(ClockSource::fake(fake.clone()));
        let first = handle(&shared, 1);
        let second = handle(&shared, 2);
        let _outer = ClockSample::enter_clock(&first);
        fake.advance(Duration::from_millis(5));
        let inner = ClockSample::enter_clock(&second);
        assert_eq!(second.now(), Duration::from_millis(5));
        drop(inner);
        assert_eq!(first.now(), Duration::ZERO);
    }
}
