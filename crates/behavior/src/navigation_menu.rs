//! 导航菜单行为：悬停延迟/热窗口、共享视口切换方向与关闭宽限。
//!
//! 对齐 UI SDK `components/navigation-menu/navigation-menu-api.ts`：
//! - 首次悬停触发器按 `open_delay` 延迟打开，已在打开态切换到另一项或刚关闭
//!   不久（`warm_window`，默认 300 ms）内再次悬停则跳过延迟立即打开；
//! - 移出触发器/面板按 `close_delay` 延迟关闭，期间重新进入触发器或共享视口面板
//!   立即取消关闭计时；
//! - 维护 `value`（当前打开项）、`active`（退场期间保留上次打开项以驱动视口动画）、
//!   `previous` 与 `forward`（按项顺序判定左右切换方向）；
//! - 链接点击（`close_on_select`）以 `LinkPress` 关闭，Escape/外点/父菜单切换分别
//!   携带对应 `ChangeReason`。

use std::time::Duration;

use crate::kernel::change::{ChangeDetails, ChangeReason, ChangeSource};

/// 导航菜单排列方向。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum NavigationMenuOrientation {
    /// 水平导航栏。
    #[default]
    Horizontal,
    /// 垂直导航栏。
    Vertical,
}

/// 导航菜单配置。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NavigationMenuConfig {
    /// 排列方向。
    pub orientation: NavigationMenuOrientation,
    /// 首次悬停打开延迟（默认 200 ms）。
    pub open_delay: Duration,
    /// 悬停离开后的关闭宽限（默认 150 ms）。
    pub close_delay: Duration,
    /// 关闭后跳过打开延迟的热窗口（默认 300 ms，对齐 UI SDK `warmFor`）。
    pub warm_window: Duration,
    /// 是否允许指针悬停打开。
    pub open_on_hover: bool,
    /// 点击菜单内链接时是否自动关闭。
    pub close_on_select: bool,
}

impl Default for NavigationMenuConfig {
    fn default() -> Self {
        Self {
            orientation: NavigationMenuOrientation::Horizontal,
            open_delay: Duration::from_millis(200),
            close_delay: Duration::from_millis(150),
            warm_window: Duration::from_millis(300),
            open_on_hover: true,
            close_on_select: true,
        }
    }
}

/// 导航菜单一次值变化。
#[derive(Clone, Debug)]
pub struct NavigationMenuChange {
    /// 新的激活菜单项键；`None` 表示关闭。
    pub value: Option<String>,
    /// 变更原因与来源。
    pub details: ChangeDetails,
}

/// 共享视口内内容切换的方向元数据。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NavigationMenuMotion {
    /// 最近打开过的项键（关闭动画期间保持，直到动画结算）。
    pub active: Option<String>,
    /// 切换前的项键；从关闭态打开或关闭时为 `None`。
    pub previous: Option<String>,
    /// `Some(true)` 表示按触发器顺序向后切换，`Some(false)` 表示向前切换。
    pub forward: Option<bool>,
}

#[derive(Clone, Debug)]
enum PendingTimer {
    Open { id: String, deadline: Duration },
    Close { deadline: Duration },
}

/// 确定性导航菜单状态机。
#[derive(Clone, Debug)]
pub struct NavigationMenuModel {
    config: NavigationMenuConfig,
    order: Vec<String>,
    value: Option<String>,
    motion: NavigationMenuMotion,
    closed_at: Option<Duration>,
    pending: Option<PendingTimer>,
    hovering_content: bool,
}

impl NavigationMenuModel {
    /// 以配置和触发器顺序构造状态机。
    pub fn new(config: NavigationMenuConfig, order: Vec<String>) -> Self {
        Self {
            config,
            order,
            value: None,
            motion: NavigationMenuMotion::default(),
            closed_at: None,
            pending: None,
            hovering_content: false,
        }
    }

    /// 当前打开的菜单项键。
    pub fn value(&self) -> Option<&str> {
        self.value.as_deref()
    }

    /// 是否有打开的面板。
    pub const fn is_open(&self) -> bool {
        self.value.is_some()
    }

    /// 视口切换方向元数据。
    pub const fn motion(&self) -> &NavigationMenuMotion {
        &self.motion
    }

    /// 排列方向。
    pub const fn orientation(&self) -> NavigationMenuOrientation {
        self.config.orientation
    }

    /// 更新触发器顺序（用于计算切换方向）。
    pub fn set_order(&mut self, order: Vec<String>) {
        self.order = order;
    }

    /// 下一个待结算的打开或关闭延迟截止时刻。
    pub fn next_deadline(&self) -> Option<Duration> {
        match &self.pending {
            Some(PendingTimer::Open { deadline, .. }) | Some(PendingTimer::Close { deadline }) => {
                Some(*deadline)
            }
            None => None,
        }
    }

    /// 距下一个待结算截止的剩余时间。
    pub fn next_timeout(&self, now: Duration) -> Option<Duration> {
        self.next_deadline()
            .map(|deadline| deadline.saturating_sub(now))
    }

    /// 指针移入指定触发器。
    pub fn trigger_hover_enter(&mut self, id: &str, now: Duration) -> Option<NavigationMenuChange> {
        if !self.config.open_on_hover {
            return None;
        }
        if matches!(self.pending, Some(PendingTimer::Close { .. })) {
            self.pending = None;
        }
        if self.value.as_deref() == Some(id) {
            return None;
        }
        let warm = self.is_open()
            || self
                .closed_at
                .is_some_and(|closed| now.saturating_sub(closed) <= self.config.warm_window);
        if warm || self.config.open_delay.is_zero() {
            self.pending = None;
            return self.set_value_internal(
                Some(id.to_owned()),
                ChangeReason::TriggerHover,
                ChangeSource::Mouse,
                now,
            );
        }
        self.pending = Some(PendingTimer::Open {
            id: id.to_owned(),
            deadline: now.saturating_add(self.config.open_delay),
        });
        None
    }

    /// 指针移出触发器。
    pub fn trigger_hover_leave(&mut self, id: &str, now: Duration) -> Option<NavigationMenuChange> {
        if !self.config.open_on_hover {
            return None;
        }
        if let Some(PendingTimer::Open { id: pending_id, .. }) = &self.pending
            && pending_id == id
        {
            self.pending = None;
            return None;
        }
        if self.value.as_deref() != Some(id) || self.hovering_content {
            return None;
        }
        self.schedule_close(now)
    }

    /// 指针进入共享视口或内容面板：取消待执行的关闭。
    pub fn content_hover_enter(&mut self) {
        self.hovering_content = true;
        if matches!(self.pending, Some(PendingTimer::Close { .. })) {
            self.pending = None;
        }
    }

    /// 指针离开共享视口或内容面板：按 `close_delay` 安排关闭。
    pub fn content_hover_leave(&mut self, now: Duration) -> Option<NavigationMenuChange> {
        self.hovering_content = false;
        if !self.config.open_on_hover || self.value.is_none() {
            return None;
        }
        self.schedule_close(now)
    }

    /// 点击或键盘激活触发器：立即切换开合。
    pub fn trigger_press(
        &mut self,
        id: &str,
        source: ChangeSource,
        now: Duration,
    ) -> Option<NavigationMenuChange> {
        self.pending = None;
        let next = if self.value.as_deref() == Some(id) {
            None
        } else {
            Some(id.to_owned())
        };
        self.set_value_internal(next, ChangeReason::TriggerPress, source, now)
    }

    /// 点击内容面板中的导航链接。
    pub fn link_press(
        &mut self,
        source: ChangeSource,
        now: Duration,
    ) -> Option<NavigationMenuChange> {
        if !self.config.close_on_select || self.value.is_none() {
            return None;
        }
        self.pending = None;
        self.hovering_content = false;
        self.set_value_internal(None, ChangeReason::LinkPress, source, now)
    }

    /// Escape、外点、失焦或父菜单关闭导致的关闭。
    pub fn dismiss(
        &mut self,
        reason: ChangeReason,
        source: ChangeSource,
        now: Duration,
    ) -> Option<NavigationMenuChange> {
        self.pending = None;
        self.hovering_content = false;
        self.set_value_internal(None, reason, source, now)
    }

    /// 推进注入时钟以结算打开或关闭延迟。
    pub fn tick(&mut self, now: Duration) -> Option<NavigationMenuChange> {
        let timer = self.pending.clone()?;
        match timer {
            PendingTimer::Open { id, deadline } if now >= deadline => {
                self.pending = None;
                self.set_value_internal(
                    Some(id),
                    ChangeReason::TriggerHover,
                    ChangeSource::Mouse,
                    now,
                )
            }
            PendingTimer::Close { deadline } if now >= deadline => {
                self.pending = None;
                self.hovering_content = false;
                self.set_value_internal(None, ChangeReason::TriggerHover, ChangeSource::Mouse, now)
            }
            _ => None,
        }
    }

    /// 退出动画结束后清理残留的 `active` 标记。
    pub fn finish_exit(&mut self) {
        if self.value.is_none() {
            self.motion.active = None;
            self.motion.previous = None;
            self.motion.forward = None;
        }
    }

    fn schedule_close(&mut self, now: Duration) -> Option<NavigationMenuChange> {
        if self.config.close_delay.is_zero() {
            self.pending = None;
            return self.set_value_internal(
                None,
                ChangeReason::TriggerHover,
                ChangeSource::Mouse,
                now,
            );
        }
        self.pending = Some(PendingTimer::Close {
            deadline: now.saturating_add(self.config.close_delay),
        });
        None
    }

    fn set_value_internal(
        &mut self,
        next: Option<String>,
        reason: ChangeReason,
        source: ChangeSource,
        now: Duration,
    ) -> Option<NavigationMenuChange> {
        if self.value == next {
            return None;
        }
        let Some(next_key) = next else {
            return self.close_internal(reason, source, now);
        };
        let prev = self.value.replace(next_key.clone());
        if let Some(prev_key) = prev {
            let from_idx = self.order.iter().position(|k| k == &prev_key);
            let to_idx = self.order.iter().position(|k| k == &next_key);
            self.motion = NavigationMenuMotion {
                active: Some(next_key.clone()),
                previous: Some(prev_key),
                forward: from_idx.zip(to_idx).map(|(f, t)| t > f),
            };
        } else {
            self.motion = NavigationMenuMotion {
                active: Some(next_key.clone()),
                previous: None,
                forward: None,
            };
        }
        Some(NavigationMenuChange {
            value: Some(next_key),
            details: ChangeDetails::new(reason, source),
        })
    }

    fn close_internal(
        &mut self,
        reason: ChangeReason,
        source: ChangeSource,
        now: Duration,
    ) -> Option<NavigationMenuChange> {
        self.value.take()?;
        self.hovering_content = false;
        self.closed_at = Some(now);
        self.motion.previous = None;
        self.motion.forward = None;
        Some(NavigationMenuChange {
            value: None,
            details: ChangeDetails::new(reason, source),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_nav() -> NavigationMenuModel {
        NavigationMenuModel::new(
            NavigationMenuConfig {
                open_delay: Duration::from_millis(200),
                close_delay: Duration::from_millis(150),
                warm_window: Duration::from_millis(300),
                ..Default::default()
            },
            vec![
                "docs".to_owned(),
                "components".to_owned(),
                "blog".to_owned(),
            ],
        )
    }

    #[test]
    fn hover_delay_switching_direction_and_warm_reopen_work_deterministically() {
        let mut nav = sample_nav();

        // 首次悬停等待 200ms。
        assert!(nav.trigger_hover_enter("docs", Duration::ZERO).is_none());
        assert_eq!(nav.next_deadline(), Some(Duration::from_millis(200)));
        assert!(nav.tick(Duration::from_millis(199)).is_none());

        let opened = nav.tick(Duration::from_millis(200)).expect("open");
        assert_eq!(opened.value.as_deref(), Some("docs"));
        assert_eq!(opened.details.reason(), ChangeReason::TriggerHover);
        assert_eq!(nav.motion().active.as_deref(), Some("docs"));
        assert_eq!(nav.motion().forward, None);

        // 已打开状态下悬停另一项跳过延迟立即切换，且方向为 forward=true。
        let switched = nav
            .trigger_hover_enter("blog", Duration::from_millis(250))
            .expect("switch");
        assert_eq!(switched.value.as_deref(), Some("blog"));
        assert_eq!(nav.motion().previous.as_deref(), Some("docs"));
        assert_eq!(nav.motion().forward, Some(true));

        // 反向切换到 components：forward=false。
        let back = nav
            .trigger_hover_enter("components", Duration::from_millis(260))
            .expect("switch back");
        assert_eq!(back.value.as_deref(), Some("components"));
        assert_eq!(nav.motion().forward, Some(false));

        // 离开触发器进入内容面板取消关闭计时。
        assert!(
            nav.trigger_hover_leave("components", Duration::from_millis(300))
                .is_none()
        );
        assert_eq!(nav.next_deadline(), Some(Duration::from_millis(450)));
        nav.content_hover_enter();
        assert_eq!(nav.next_deadline(), None);

        // 离开面板并在 150ms 后关闭。
        assert!(
            nav.content_hover_leave(Duration::from_millis(500))
                .is_none()
        );
        let closed = nav.tick(Duration::from_millis(650)).expect("close");
        assert_eq!(closed.value, None);
        assert_eq!(nav.motion().active.as_deref(), Some("components"));

        // 热窗口（300ms）内再次悬停立即打开，不重新排队 200ms 延迟。
        let warm_open = nav
            .trigger_hover_enter("docs", Duration::from_millis(900))
            .expect("warm open");
        assert_eq!(warm_open.value.as_deref(), Some("docs"));

        // 点击链接以 LinkPress 关闭，退场完成后清理 active。
        let link = nav
            .link_press(ChangeSource::Mouse, Duration::from_millis(950))
            .expect("link press");
        assert_eq!(link.value, None);
        assert_eq!(link.details.reason(), ChangeReason::LinkPress);
        nav.finish_exit();
        assert_eq!(nav.motion().active, None);
    }

    #[test]
    fn closing_while_hovering_content_resets_hover_flag_for_next_open() {
        let mut nav = sample_nav();
        nav.trigger_hover_enter("docs", Duration::ZERO);
        let opened = nav.tick(Duration::from_millis(200)).expect("open");
        assert_eq!(opened.value.as_deref(), Some("docs"));

        // 指针停在面板内期间通过点击链接关闭，必须清掉 hovering_content。
        nav.content_hover_enter();
        let closed = nav
            .link_press(ChangeSource::Mouse, Duration::from_millis(250))
            .expect("close on link press");
        assert_eq!(closed.value, None);

        // 再次打开后离开触发器必须正常排队关闭计时，而不是误以为仍在内容面板上。
        let reopened = nav
            .trigger_hover_enter("components", Duration::from_millis(300))
            .expect("warm reopen");
        assert_eq!(reopened.value.as_deref(), Some("components"));
        assert!(
            nav.trigger_hover_leave("components", Duration::from_millis(320))
                .is_none()
        );
        assert_eq!(nav.next_deadline(), Some(Duration::from_millis(470)));
        let closed_again = nav
            .tick(Duration::from_millis(470))
            .expect("close after delay");
        assert_eq!(closed_again.value, None);
    }
}
