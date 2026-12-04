//! 注入时钟：行为内核唯一的“现在”。
//!
//! 挂载到 runtime 的组件使用 [`zenui_runtime::RuntimeClock`]：它的读数来自
//! runtime 的统一时钟来源，turn 内是外层 turn 的固定采样。脱离 runtime 的
//! 独立行为模型仍可注入 [`HostClock`]（`std::time::Instant` 的单调读法）或
//! [`FakeClock`] 手动推进。行为本身不读取系统时间，也不 sleep 或轮询；需要
//! 时间的输入以事件载荷进入过渡，计时器到期后同样以事件派发。

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// 单调时钟读数。
///
/// `now` 返回自任意固定起点以来的时间。生产实现必须单调不降；计时器截止
/// 时间与读数比较，回拨不会提前触发。测试替身可以重置读数，用来覆盖乱序
/// 与过期输入。
pub trait Clock {
    /// 当前读数。
    fn now(&self) -> Duration;
}

/// 独立行为模型的时钟：以构造时刻为起点读取 `Instant`。
///
/// 挂载到 runtime 的组件不使用它，而是由 [`zenui_runtime::MountCx::clock`]
/// 注入 `RuntimeClock`。不依赖平台 API；`Instant` 在支持的宿主上单调。时钟
/// 本身不调度帧或线程，只回答读数；适配器按
/// [`BehaviorHost::next_timeout`](super::BehaviorHost::next_timeout) 决定何时
/// 轮询。
#[derive(Clone, Copy, Debug)]
pub struct HostClock {
    start: Instant,
}

impl HostClock {
    /// 以当前时刻为起点创建。
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

impl Default for HostClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for HostClock {
    fn now(&self) -> Duration {
        self.start.elapsed()
    }
}

/// 测试时钟：共享读数的可推进句柄。
///
/// 克隆共享同一读数。`advance` 饱和推进，不会 panic 或回绕；`set` 允许倒退，
/// 用来验证过期计时器不会提前触发。独立行为模型的测试在推进后调用
/// `poll_timers`；挂载到 runtime 的组件改用 [`zenui_runtime::FakeClock`] 并
/// 驱动 `Runtime::dispatch_tick`。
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

    /// 推进读数并返回新读数；`Duration` 溢出时停在最大值，不 panic。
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

impl Clock for FakeClock {
    fn now(&self) -> Duration {
        self.now.get()
    }
}

/// runtime 时钟句柄满足行为层 `Clock`：turn 内返回外层 turn 的固定读数。
///
/// 组件适配器通过 [`zenui_runtime::MountCx::clock`] 取得句柄后交给
/// [`BehaviorHost::mount`](super::BehaviorHost::mount)，不再自建
/// [`HostClock`]；同一 host 的计时器截止与事件载荷因此共用一个时间来源。
impl Clock for zenui_runtime::RuntimeClock {
    fn now(&self) -> Duration {
        zenui_runtime::RuntimeClock::now(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fake_clock_reads_share_one_cursor() {
        let clock = FakeClock::new();
        let handle = clock.clone();
        assert_eq!(handle.now(), Duration::ZERO);
        assert_eq!(clock.advance(Duration::from_millis(40)), clock.now());
        assert_eq!(handle.now(), Duration::from_millis(40));
        handle.set(Duration::from_millis(10));
        assert_eq!(clock.now(), Duration::from_millis(10));
    }

    #[test]
    fn fake_clock_advance_saturates_instead_of_panicking() {
        let clock = FakeClock::at(Duration::MAX - Duration::from_millis(1));
        assert_eq!(clock.advance(Duration::from_secs(10)), Duration::MAX);
        assert_eq!(Clock::now(&clock), Duration::MAX);
    }

    #[test]
    fn host_clock_is_monotonic_for_this_thread() {
        let clock = HostClock::new();
        let first = clock.now();
        let second = clock.now();
        assert!(second >= first);
    }
}
