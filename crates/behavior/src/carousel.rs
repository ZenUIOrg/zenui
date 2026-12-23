//! 轮播行为：分页、循环、方向键导航与暂停保时的自动轮播计时器。
//!
//! 对齐 UI SDK `components/carousel/{carousel-api,carousel-autoplay}.ts`：
//! - 显式状态机，无 renderer/host/平台依赖，时间通过注入的 `Duration` 推进；
//! - 用户手动切换（上/下一页、指示器点击、方向键、滑动或滚动）自动停止自动轮播，
//!   同时产出 `playing` 变化与 `slide` 变化；
//! - 自动轮播计时器支持多来源叠加暂停（悬停、聚焦、隐藏、离屏、触控、拖拽），
//!   暂停期间保留当前页剩余时间，所有暂停解除后继续倒计时；自动轮播到末页后
//!   始终回绕，与手动按钮的 `loop_slides` 开关解耦。

use std::time::Duration;

use zenui_view::Key;

use crate::kernel::change::{ChangeDetails, ChangeReason, ChangeSource};
use crate::roving::RovingAxis;
use crate::roving::collection::{CollectionStep, move_index, step_for};

/// 轮播主轴方向。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CarouselOrientation {
    /// 水平方向（左右箭头切页，RTL 下互换）。
    #[default]
    Horizontal,
    /// 垂直方向（上下箭头切页）。
    Vertical,
}

/// 暂时挂起自动轮播计时的原因；不影响 `playing` 开关本身。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CarouselPause {
    /// 指针悬停在轮播区域内。
    Hover = 1 << 0,
    /// 键盘焦点进入轮播区域内。
    Focus = 1 << 1,
    /// 页面或窗口隐藏。
    Hidden = 1 << 2,
    /// 轮播离开视口。
    Offscreen = 1 << 3,
    /// 触控按住中。
    Touch = 1 << 4,
    /// 拖拽手势进行中。
    Drag = 1 << 5,
}

/// 轮播构造配置。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CarouselConfig {
    /// 幻灯片总数。
    pub slide_count: usize,
    /// 初始页下标（从 0 开始）。
    pub initial_slide: usize,
    /// 主轴方向。
    pub orientation: CarouselOrientation,
    /// 手动上一页/下一页/方向键在首尾是否循环。
    pub loop_slides: bool,
    /// 自动轮播初始是否开启。
    pub initial_playing: bool,
    /// 自动轮播每页停留间隔。
    pub interval: Duration,
    /// 是否禁用交互。
    pub disabled: bool,
}

impl Default for CarouselConfig {
    fn default() -> Self {
        Self {
            slide_count: 0,
            initial_slide: 0,
            orientation: CarouselOrientation::Horizontal,
            loop_slides: false,
            initial_playing: false,
            interval: Duration::from_secs(5),
            disabled: false,
        }
    }
}

/// 一次幻灯片变更提案与详情。
#[derive(Clone, Debug)]
pub struct CarouselSlideChange {
    /// 目标页下标（从 0 开始）。
    pub slide: usize,
    /// 变更原因与来源。
    pub details: ChangeDetails,
}

/// 一次自动轮播开关变更提案与详情。
#[derive(Clone, Debug)]
pub struct CarouselPlayingChange {
    /// 目标播放状态。
    pub playing: bool,
    /// 变更原因与来源。
    pub details: ChangeDetails,
}

/// 轮播单次输入或计时推进产生的输出。
#[derive(Clone, Debug, Default)]
pub struct CarouselOutcome {
    /// 若页码变化，记录新页与详情。
    pub slide_change: Option<CarouselSlideChange>,
    /// 若播放状态变化，记录新播放状态与详情。
    pub playing_change: Option<CarouselPlayingChange>,
    /// 暂停态是否发生变化。
    pub paused_changed: bool,
}

/// 确定性轮播状态机。
#[derive(Clone, Debug)]
pub struct CarouselModel {
    slide: usize,
    slide_count: usize,
    orientation: CarouselOrientation,
    loop_slides: bool,
    playing: bool,
    disabled: bool,
    interval: Duration,
    pauses: u8,
    remaining: Duration,
    timer_started_at: Option<Duration>,
}

impl CarouselModel {
    /// 按配置与初始单调时钟新建轮播状态机。
    pub fn new(config: CarouselConfig, now: Duration) -> Self {
        let slide = if config.slide_count == 0 {
            0
        } else {
            config.initial_slide.min(config.slide_count - 1)
        };
        let mut model = Self {
            slide,
            slide_count: config.slide_count,
            orientation: config.orientation,
            loop_slides: config.loop_slides,
            playing: config.initial_playing,
            disabled: config.disabled,
            interval: config.interval,
            pauses: 0,
            remaining: config.interval,
            timer_started_at: None,
        };
        model.arm_timer(now);
        model
    }

    /// 当前幻灯片下标（从 0 开始）。
    pub const fn slide(&self) -> usize {
        self.slide
    }

    /// 幻灯片总数。
    pub const fn slide_count(&self) -> usize {
        self.slide_count
    }

    /// 自动轮播是否开启（不含临时暂停）。
    pub const fn playing(&self) -> bool {
        self.playing
    }

    /// 自动轮播当前是否处于临时暂停。
    pub const fn is_paused(&self) -> bool {
        self.playing && self.pauses != 0
    }

    /// 是否禁用。
    pub const fn disabled(&self) -> bool {
        self.disabled
    }

    /// 更新禁用状态；禁用期间暂停自动轮播计时并保留剩余时长，恢复启用后重新挂起。
    pub fn set_disabled(&mut self, disabled: bool, now: Duration) {
        if self.disabled == disabled {
            return;
        }
        if disabled {
            if let Some(started) = self.timer_started_at.take() {
                let elapsed = now.saturating_sub(started);
                self.remaining = self.remaining.saturating_sub(elapsed);
            }
            self.disabled = true;
        } else {
            self.disabled = false;
            self.arm_timer(now);
        }
    }

    /// 更新方向。
    pub fn set_orientation(&mut self, orientation: CarouselOrientation) {
        self.orientation = orientation;
    }

    /// 更新循环策略。
    pub fn set_loop(&mut self, loop_slides: bool) {
        self.loop_slides = loop_slides;
    }

    /// 是否可以向前翻页。
    pub const fn can_prev(&self) -> bool {
        if self.slide_count <= 1 || self.disabled {
            return false;
        }
        self.loop_slides || self.slide > 0
    }

    /// 是否可以向后翻页。
    pub const fn can_next(&self) -> bool {
        if self.slide_count <= 1 || self.disabled {
            return false;
        }
        self.loop_slides || self.slide + 1 < self.slide_count
    }

    /// 下一次自动轮播到期的单调时钟时刻；空闲或暂停时返回 `None`。
    pub fn next_deadline(&self) -> Option<Duration> {
        self.timer_started_at
            .map(|started| started.saturating_add(self.remaining))
    }

    /// 距下一次自动轮播到期的剩余时长；空闲或暂停时返回 `None`。
    pub fn next_timeout(&self, now: Duration) -> Option<Duration> {
        self.next_deadline()
            .map(|deadline| deadline.saturating_sub(now))
    }

    /// 上一页。
    pub fn prev(&mut self, now: Duration, source: ChangeSource) -> CarouselOutcome {
        if self.disabled || self.slide_count == 0 {
            return CarouselOutcome::default();
        }
        let Some(target) = move_index(
            self.slide,
            CollectionStep::Delta(-1),
            self.slide_count,
            self.loop_slides,
        ) else {
            return CarouselOutcome::default();
        };
        self.go_to(target, ChangeReason::PreviousPress, source, now)
    }

    /// 下一页。
    pub fn next(&mut self, now: Duration, source: ChangeSource) -> CarouselOutcome {
        if self.disabled || self.slide_count == 0 {
            return CarouselOutcome::default();
        }
        let Some(target) = move_index(
            self.slide,
            CollectionStep::Delta(1),
            self.slide_count,
            self.loop_slides,
        ) else {
            return CarouselOutcome::default();
        };
        self.go_to(target, ChangeReason::NextPress, source, now)
    }

    /// 跳转到指定页（夹紧到合法范围）。
    ///
    /// 若原因为用户交互（上/下一页、指示器点击、方向键、滑动、滚动）且当前正在
    /// 自动轮播，自动停止轮播并一并回报 `playing_change`。
    pub fn go_to(
        &mut self,
        index: usize,
        reason: ChangeReason,
        source: ChangeSource,
        now: Duration,
    ) -> CarouselOutcome {
        if self.disabled
            && reason != ChangeReason::Imperative
            && reason != ChangeReason::ContentResize
        {
            return CarouselOutcome::default();
        }
        if self.slide_count == 0 {
            return CarouselOutcome::default();
        }
        let mut outcome = CarouselOutcome::default();
        if is_user_slide_reason(reason) && self.playing {
            let stop_outcome = self.set_playing(false, reason, source, now);
            outcome.playing_change = stop_outcome.playing_change;
            outcome.paused_changed = stop_outcome.paused_changed;
        }
        let target = index.min(self.slide_count - 1);
        if target == self.slide {
            return outcome;
        }
        self.slide = target;
        self.remaining = self.interval;
        self.arm_timer(now);
        outcome.slide_change = Some(CarouselSlideChange {
            slide: target,
            details: ChangeDetails::new(reason, source),
        });
        outcome
    }

    /// 处理方向键、Home 与 End。
    pub fn handle_key(&mut self, key: Key, rtl: bool, now: Duration) -> CarouselOutcome {
        if self.disabled || self.slide_count == 0 {
            return CarouselOutcome::default();
        }
        let axis = match self.orientation {
            CarouselOrientation::Horizontal => RovingAxis::Horizontal,
            CarouselOrientation::Vertical => RovingAxis::Vertical,
        };
        let Some(step) = step_for(key, axis, rtl) else {
            return CarouselOutcome::default();
        };
        let Some(target) = move_index(self.slide, step, self.slide_count, self.loop_slides) else {
            return CarouselOutcome::default();
        };
        self.go_to(
            target,
            ChangeReason::ListNavigation,
            ChangeSource::Keyboard,
            now,
        )
    }

    /// 开关自动轮播；重新开启时当前页获得完整间隔。
    pub fn set_playing(
        &mut self,
        playing: bool,
        reason: ChangeReason,
        source: ChangeSource,
        now: Duration,
    ) -> CarouselOutcome {
        if self.disabled && reason != ChangeReason::Imperative {
            return CarouselOutcome::default();
        }
        if self.playing == playing {
            return CarouselOutcome::default();
        }
        let was_paused = self.is_paused();
        self.playing = playing;
        self.remaining = self.interval;
        self.arm_timer(now);
        CarouselOutcome {
            slide_change: None,
            playing_change: Some(CarouselPlayingChange {
                playing,
                details: ChangeDetails::new(reason, source),
            }),
            paused_changed: self.is_paused() != was_paused,
        }
    }

    /// 按暂停原因挂起或恢复自动轮播倒计时，保留当前页剩余时长。
    pub fn set_paused(&mut self, cause: CarouselPause, paused: bool, now: Duration) -> bool {
        let bit = cause as u8;
        let had = (self.pauses & bit) != 0;
        if paused == had {
            return false;
        }
        let was_paused = self.is_paused();
        if paused {
            if self.pauses == 0
                && let Some(started) = self.timer_started_at.take()
            {
                let elapsed = now.saturating_sub(started);
                self.remaining = self.remaining.saturating_sub(elapsed);
            }
            self.pauses |= bit;
        } else {
            self.pauses &= !bit;
            self.arm_timer(now);
        }
        self.is_paused() != was_paused
    }

    /// 推进注入时钟：到期时按循环语义前进一页（原因 `Timeout`）。
    pub fn tick(&mut self, now: Duration) -> CarouselOutcome {
        if self.disabled {
            return CarouselOutcome::default();
        }
        let Some(deadline) = self.next_deadline() else {
            return CarouselOutcome::default();
        };
        if now < deadline {
            return CarouselOutcome::default();
        }
        self.timer_started_at = None;
        self.remaining = self.interval;
        if self.slide_count <= 1 {
            self.arm_timer(now);
            return CarouselOutcome::default();
        }
        // 自动轮播始终循环到首页，与手动翻页按钮的 `loop_slides` 解耦。
        let target = (self.slide + 1) % self.slide_count;
        self.slide = target;
        self.arm_timer(now);
        CarouselOutcome {
            slide_change: Some(CarouselSlideChange {
                slide: target,
                details: ChangeDetails::new(ChangeReason::Timeout, ChangeSource::Programmatic),
            }),
            playing_change: None,
            paused_changed: false,
        }
    }

    /// 同步幻灯片数量；当前页越界时夹紧并报告 `ContentResize`。
    ///
    /// 若当前页未变化且倒计时已在运行，保持既有截止时刻，避免无变化同步不断向后推移到期时间。
    pub fn set_slide_count(&mut self, count: usize, now: Duration) -> CarouselOutcome {
        self.slide_count = count;
        let clamped = if count == 0 {
            0
        } else {
            self.slide.min(count - 1)
        };
        if clamped == self.slide {
            if self.slide_count <= 1 {
                self.timer_started_at = None;
            } else if self.timer_started_at.is_none() {
                self.arm_timer(now);
            }
            return CarouselOutcome::default();
        }
        self.slide = clamped;
        self.remaining = self.interval;
        self.arm_timer(now);
        CarouselOutcome {
            slide_change: Some(CarouselSlideChange {
                slide: clamped,
                details: ChangeDetails::new(
                    ChangeReason::ContentResize,
                    ChangeSource::Programmatic,
                ),
            }),
            playing_change: None,
            paused_changed: false,
        }
    }

    fn arm_timer(&mut self, now: Duration) {
        if !self.disabled
            && self.playing
            && self.pauses == 0
            && !self.interval.is_zero()
            && self.slide_count > 1
        {
            self.timer_started_at = Some(now);
        } else {
            self.timer_started_at = None;
        }
    }
}

const fn is_user_slide_reason(reason: ChangeReason) -> bool {
    matches!(
        reason,
        ChangeReason::PreviousPress
            | ChangeReason::NextPress
            | ChangeReason::ItemPress
            | ChangeReason::ListNavigation
            | ChangeReason::Swipe
            | ChangeReason::Scroll
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_navigation_respects_loop_and_rtl() {
        let t0 = Duration::ZERO;
        let mut model = CarouselModel::new(
            CarouselConfig {
                slide_count: 3,
                loop_slides: false,
                ..Default::default()
            },
            t0,
        );
        assert!(!model.can_prev());
        assert!(model.can_next());
        assert!(model.prev(t0, ChangeSource::Mouse).slide_change.is_none());

        let out = model.handle_key(Key::ArrowRight, false, t0);
        assert_eq!(out.slide_change.as_ref().map(|c| c.slide), Some(1));
        assert_eq!(
            out.slide_change.as_ref().map(|c| c.details.reason()),
            Some(ChangeReason::ListNavigation)
        );
        // RTL 下 ArrowLeft 向下一页前进。
        let rtl_next = model.handle_key(Key::ArrowLeft, true, t0);
        assert_eq!(rtl_next.slide_change.as_ref().map(|c| c.slide), Some(2));
        assert!(!model.can_next());

        model.set_loop(true);
        assert!(model.can_next());
        let wrapped = model.next(t0, ChangeSource::Mouse);
        assert_eq!(wrapped.slide_change.as_ref().map(|c| c.slide), Some(0));
    }

    #[test]
    fn autoplay_preserves_remaining_time_across_overlapping_pauses_and_stops_on_user_step() {
        let mut model = CarouselModel::new(
            CarouselConfig {
                slide_count: 2,
                loop_slides: false,
                initial_playing: true,
                interval: Duration::from_millis(1000),
                ..Default::default()
            },
            Duration::ZERO,
        );
        assert_eq!(model.next_deadline(), Some(Duration::from_millis(1000)));
        // 400ms 后悬停暂停，剩余 600ms。
        assert!(model.set_paused(CarouselPause::Hover, true, Duration::from_millis(400)));
        assert!(model.is_paused());
        assert_eq!(model.next_deadline(), None);
        // 叠加焦点暂停不重复触发 paused_changed。
        assert!(!model.set_paused(CarouselPause::Focus, true, Duration::from_millis(500)));
        // 解除悬停但焦点仍在，继续保持暂停。
        assert!(!model.set_paused(CarouselPause::Hover, false, Duration::from_millis(800)));
        assert!(model.is_paused());
        // 1000ms 时解除焦点暂停，剩余 600ms -> 1600ms 到期。
        assert!(model.set_paused(CarouselPause::Focus, false, Duration::from_millis(1000)));
        assert!(!model.is_paused());
        assert_eq!(model.next_deadline(), Some(Duration::from_millis(1600)));

        // 未到期不翻页。
        assert!(
            model
                .tick(Duration::from_millis(1599))
                .slide_change
                .is_none()
        );
        // 到期推进到页 1。
        let tick1 = model.tick(Duration::from_millis(1600));
        assert_eq!(tick1.slide_change.as_ref().map(|c| c.slide), Some(1));
        assert_eq!(
            tick1.slide_change.as_ref().map(|c| c.details.reason()),
            Some(ChangeReason::Timeout)
        );
        // 自动轮播在 loop_slides=false 下也回绕回页 0。
        let tick2 = model.tick(Duration::from_millis(2600));
        assert_eq!(tick2.slide_change.as_ref().map(|c| c.slide), Some(0));

        // 用户手动翻页自动停止轮播。
        let manual = model.next(Duration::from_millis(2700), ChangeSource::Mouse);
        assert_eq!(manual.slide_change.as_ref().map(|c| c.slide), Some(1));
        assert_eq!(
            manual.playing_change.as_ref().map(|c| c.playing),
            Some(false)
        );
        assert!(!model.playing());
        assert_eq!(model.next_deadline(), None);
    }

    #[test]
    fn slide_count_noop_preserves_deadline_and_disabled_pauses_autoplay() {
        let mut model = CarouselModel::new(
            CarouselConfig {
                slide_count: 3,
                initial_playing: true,
                interval: Duration::from_millis(1000),
                ..Default::default()
            },
            Duration::ZERO,
        );
        assert_eq!(model.next_deadline(), Some(Duration::from_millis(1000)));

        // 无变化同步 slide_count 不得将到期时间重置推后。
        let synced = model.set_slide_count(3, Duration::from_millis(600));
        assert!(synced.slide_change.is_none());
        assert_eq!(model.next_deadline(), Some(Duration::from_millis(1000)));

        // 禁用后挂起倒计时并阻止 tick；重新启用后沿剩余 400ms 继续。
        model.set_disabled(true, Duration::from_millis(600));
        assert_eq!(model.next_deadline(), None);
        assert!(
            model
                .tick(Duration::from_millis(5000))
                .slide_change
                .is_none()
        );
        assert_eq!(model.slide(), 0);

        model.set_disabled(false, Duration::from_millis(2000));
        assert_eq!(model.next_deadline(), Some(Duration::from_millis(2400)));
        let ticked = model.tick(Duration::from_millis(2400));
        assert_eq!(ticked.slide_change.as_ref().map(|c| c.slide), Some(1));
    }
}
