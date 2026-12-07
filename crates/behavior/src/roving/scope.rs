//! 跨原语 roving 焦点作用域（[`RovingScope`]）。
//!
//! 当成员由不同原语渲染并共同组成一个焦点组时（例如 `ToggleGroup` 或 `Toolbar`
//! 里的多个独立 `ToggleButton`、`Button`），父组创建按实例持有的 [`RovingScope`]
//! 句柄，子原语经 [`RovingScope::register`] 加入并在释放守卫时自动退出：
//! - 组内始终只保留一个 tab stop（由 [`roving_stop`](super::collection::roving_stop) 解析）；
//! - 方向键 / Home / End 跳过禁用与不可聚焦成员，支持 RTL 与循环配置；
//! - [`RovingScope::follow`] 仅在组级状态改变，或 tab stop 移入/移出指定成员键时
//!   触发订阅者（对应 UI SDK `followStop`），避免一次方向键唤醒全组所有成员。

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use zenui_view::Key;

use super::collection::{CollectionStep, RovingCandidate, move_index, roving_stop, step_for};
use super::{RovingAxis, RovingDirection};

/// 跨原语加入 [`RovingScope`] 的成员描述。
pub type RovingMember = RovingCandidate;

type FollowerFn = Rc<dyn Fn()>;

struct FollowerEntry {
    id: u64,
    key: String,
    listener: FollowerFn,
}

struct ScopeInner {
    axis: RovingAxis,
    direction: RovingDirection,
    wrap: bool,
    disabled: bool,
    members: Vec<RovingMember>,
    remembered: Option<String>,
    stop: Option<String>,
    next_follower_id: u64,
    followers: Vec<FollowerEntry>,
}

impl ScopeInner {
    fn recompute_stop(&mut self) -> (Option<String>, Option<String>) {
        let previous = self.stop.clone();
        let next = roving_stop(&self.members, self.remembered.as_deref()).map(str::to_owned);
        self.stop = next.clone();
        (previous, next)
    }

    fn followers_for_stop_change(
        &self,
        previous: Option<&str>,
        next: Option<&str>,
    ) -> Vec<FollowerFn> {
        if previous == next {
            return Vec::new();
        }
        // 当 stop 从 None 变为首个具体键时通知全部关注者（成员可能在首次同步前读过 None），
        // 其余情况只通知失去 stop 与获得 stop 的两个成员键。
        if previous.is_none() || next.is_none() {
            return self
                .followers
                .iter()
                .map(|entry| Rc::clone(&entry.listener))
                .collect();
        }
        self.followers
            .iter()
            .filter(|entry| {
                Some(entry.key.as_str()) == previous || Some(entry.key.as_str()) == next
            })
            .map(|entry| Rc::clone(&entry.listener))
            .collect()
    }

    fn all_followers(&self) -> Vec<FollowerFn> {
        self.followers
            .iter()
            .map(|entry| Rc::clone(&entry.listener))
            .collect()
    }
}

/// 成员注册守卫；释放或调用 [`unregister`](Self::unregister) 时把该成员移出 [`RovingScope`]。
#[must_use = "dropping a RovingMemberGuard immediately unregisters the member from its RovingScope"]
pub struct RovingMemberGuard {
    release: Option<Box<dyn FnOnce()>>,
}

impl RovingMemberGuard {
    /// 显式把成员移出 roving 作用域。
    pub fn unregister(mut self) {
        if let Some(release) = self.release.take() {
            release();
        }
    }
}

impl Drop for RovingMemberGuard {
    fn drop(&mut self) {
        if let Some(release) = self.release.take() {
            release();
        }
    }
}

impl fmt::Debug for RovingMemberGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RovingMemberGuard")
            .field("active", &self.release.is_some())
            .finish()
    }
}

/// [`RovingScope::follow`] 返回的订阅守卫；释放或调用 [`unsubscribe`](Self::unsubscribe) 后停止通知。
#[must_use = "dropping a RovingScopeSubscription immediately unsubscribes the follower"]
pub struct RovingScopeSubscription {
    cancel: Option<Box<dyn FnOnce()>>,
}

impl RovingScopeSubscription {
    /// 显式取消订阅。
    pub fn unsubscribe(mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel();
        }
    }
}

impl Drop for RovingScopeSubscription {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel();
        }
    }
}

impl fmt::Debug for RovingScopeSubscription {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RovingScopeSubscription")
            .field("active", &self.cancel.is_some())
            .finish()
    }
}

/// 按实例持有的跨原语 roving focus 作用域。
///
/// `Clone` 共享同一组状态；通知订阅者期间不持有内部可变借用，订阅者可安全读取
/// [`stop`](Self::stop)、[`is_disabled`](Self::is_disabled) 等只读状态。
#[derive(Clone)]
pub struct RovingScope {
    inner: Rc<RefCell<ScopeInner>>,
}

impl fmt::Debug for RovingScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let inner = self.inner.borrow();
        f.debug_struct("RovingScope")
            .field("axis", &inner.axis)
            .field("direction", &inner.direction)
            .field("wrap", &inner.wrap)
            .field("disabled", &inner.disabled)
            .field("members", &inner.members.len())
            .field("stop", &inner.stop)
            .finish()
    }
}

impl RovingScope {
    /// 创建一个跨原语 roving 作用域。
    pub fn new(axis: RovingAxis, direction: RovingDirection, wrap: bool) -> Self {
        Self {
            inner: Rc::new(RefCell::new(ScopeInner {
                axis,
                direction,
                wrap,
                disabled: false,
                members: Vec::new(),
                remembered: None,
                stop: None,
                next_follower_id: 1,
                followers: Vec::new(),
            })),
        }
    }

    /// 导航轴。
    pub fn axis(&self) -> RovingAxis {
        self.inner.borrow().axis
    }

    /// 书写方向。
    pub fn direction(&self) -> RovingDirection {
        self.inner.borrow().direction
    }

    /// 整组是否禁用（如禁用的工具栏或切换按钮组）。
    pub fn is_disabled(&self) -> bool {
        self.inner.borrow().disabled
    }

    /// 切换整组禁用态；值变化时通知所有关注者。
    pub fn set_disabled(&self, disabled: bool) {
        let listeners = {
            let mut inner = self.inner.borrow_mut();
            if inner.disabled == disabled {
                return;
            }
            inner.disabled = disabled;
            inner.all_followers()
        };
        for listener in listeners {
            listener();
        }
    }

    /// 当前持有组内唯一 tab stop 的成员键；没有可聚焦成员时为 `None`。
    pub fn stop(&self) -> Option<String> {
        self.inner.borrow().stop.clone()
    }

    /// 当前已注册的成员数量。
    pub fn member_count(&self) -> usize {
        self.inner.borrow().members.len()
    }

    /// 成员首次渲染且组内尚无已注册成员时，检查自己是否可暂领初始 tab stop。
    pub fn claim(&self, member: &RovingMember) -> bool {
        let inner = self.inner.borrow();
        if inner.disabled || !member.focusable {
            return false;
        }
        match inner.stop.as_deref() {
            Some(stop) => stop == member.key,
            None => !member.disabled || member.preferred,
        }
    }

    /// 注册一个成员并返回守卫；若同键已存在则就地更新其标志。
    pub fn register(&self, member: RovingMember) -> RovingMemberGuard {
        let key = member.key.clone();
        let listeners = {
            let mut inner = self.inner.borrow_mut();
            if let Some(existing) = inner.members.iter_mut().find(|item| item.key == member.key) {
                *existing = member;
            } else {
                inner.members.push(member);
            }
            let (previous, next) = inner.recompute_stop();
            inner.followers_for_stop_change(previous.as_deref(), next.as_deref())
        };
        for listener in listeners {
            listener();
        }
        let scope = self.clone();
        RovingMemberGuard {
            release: Some(Box::new(move || {
                scope.unregister_key(&key);
            })),
        }
    }

    /// 更新已注册成员的禁用/可聚焦/首选状态并重算 tab stop。
    pub fn update_member(&self, member: RovingMember) -> bool {
        let listeners = {
            let mut inner = self.inner.borrow_mut();
            let Some(existing) = inner.members.iter_mut().find(|item| item.key == member.key)
            else {
                return false;
            };
            if *existing == member {
                return false;
            }
            *existing = member;
            let (previous, next) = inner.recompute_stop();
            inner.followers_for_stop_change(previous.as_deref(), next.as_deref())
        };
        for listener in listeners {
            listener();
        }
        true
    }

    fn unregister_key(&self, key: &str) {
        let listeners = {
            let mut inner = self.inner.borrow_mut();
            let before_len = inner.members.len();
            inner.members.retain(|item| item.key != key);
            if inner.members.len() == before_len {
                return;
            }
            if inner.remembered.as_deref() == Some(key) {
                inner.remembered = None;
            }
            let (previous, next) = inner.recompute_stop();
            inner.followers_for_stop_change(previous.as_deref(), next.as_deref())
        };
        for listener in listeners {
            listener();
        }
    }

    /// 记住外部获得焦点的成员键并同步 tab stop；成员不存在或不可聚焦时返回 `false`。
    pub fn focus(&self, key: &str) -> bool {
        let listeners = {
            let mut inner = self.inner.borrow_mut();
            let valid = inner
                .members
                .iter()
                .any(|item| item.key == key && item.focusable);
            if !valid {
                return false;
            }
            inner.remembered = Some(key.to_owned());
            let (previous, next) = inner.recompute_stop();
            inner.followers_for_stop_change(previous.as_deref(), next.as_deref())
        };
        for listener in listeners {
            listener();
        }
        true
    }

    /// 处理在成员 `from_key` 上按下的导航键，返回下一个应获得焦点的成员键。
    ///
    /// 自动跳过禁用与不可聚焦成员；整组禁用、非导航键或没有可移动目标时返回 `None`。
    pub fn handle_key(&self, key: Key, from_key: &str) -> Option<String> {
        let (target, listeners) = {
            let mut inner = self.inner.borrow_mut();
            if inner.disabled {
                return None;
            }
            let rtl = inner.direction == RovingDirection::Rtl;
            let step = step_for(key, inner.axis, rtl)?;
            let eligible: Vec<usize> = inner
                .members
                .iter()
                .enumerate()
                .filter_map(|(idx, item)| (item.focusable && !item.disabled).then_some(idx))
                .collect();
            if eligible.is_empty() {
                return None;
            }
            let target_member_idx = match step {
                CollectionStep::First => eligible[0],
                CollectionStep::Last => *eligible.last().expect("non-empty eligible"),
                CollectionStep::Delta(delta) => {
                    let current_pos = eligible
                        .iter()
                        .position(|&member_idx| inner.members[member_idx].key == from_key);
                    let next_pos = match current_pos {
                        Some(pos) => move_index(
                            pos,
                            CollectionStep::Delta(delta),
                            eligible.len(),
                            inner.wrap,
                        )?,
                        None => {
                            if delta >= 0 {
                                0
                            } else {
                                eligible.len() - 1
                            }
                        }
                    };
                    eligible[next_pos]
                }
            };
            let target_key = inner.members[target_member_idx].key.clone();
            if target_key == from_key && inner.stop.as_deref() == Some(target_key.as_str()) {
                return None;
            }
            inner.remembered = Some(target_key.clone());
            let (previous, next) = inner.recompute_stop();
            let listeners = inner.followers_for_stop_change(previous.as_deref(), next.as_deref());
            (target_key, listeners)
        };
        for listener in listeners {
            listener();
        }
        Some(target)
    }

    /// 订阅与指定成员键 `key` 相关的变化（对应 UI SDK `followStop`）。
    ///
    /// 仅在组级状态变化、或 tab stop 移入/移出 `key`（含从 `None` 首次确定）时
    /// 触发 `listener`；在另外两个成员之间移动焦点时本订阅者不会被调用。
    pub fn follow(
        &self,
        key: impl Into<String>,
        listener: impl Fn() + 'static,
    ) -> RovingScopeSubscription {
        let id = {
            let mut inner = self.inner.borrow_mut();
            let id = inner.next_follower_id;
            inner.next_follower_id = inner.next_follower_id.saturating_add(1);
            inner.followers.push(FollowerEntry {
                id,
                key: key.into(),
                listener: Rc::new(listener),
            });
            id
        };
        let weak = Rc::downgrade(&self.inner);
        RovingScopeSubscription {
            cancel: Some(Box::new(move || {
                if let Some(rc) = weak.upgrade() {
                    rc.borrow_mut().followers.retain(|entry| entry.id != id);
                }
            })),
        }
    }
}
