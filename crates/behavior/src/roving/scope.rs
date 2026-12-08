//! 跨原语 roving 焦点作用域（[`RovingScope`]）。
//!
//! 当成员由不同原语渲染并共同组成一个焦点组时（例如 `ToggleGroup` 或 `Toolbar`
//! 里的多个独立 `ToggleButton`、`Button`），父组创建按实例持有的 [`RovingScope`]
//! 句柄，子原语经 [`RovingScope::register`] 加入并在释放守卫时自动退出：
//! - 组内始终只保留一个 tab stop（由 [`roving_stop`](super::collection::roving_stop) 解析）；
//! - 方向键 / Home / End 跳过禁用与不可聚焦成员，支持 RTL 与循环配置；
//! - [`RovingScope::follow`] 仅在组级状态改变，或 tab stop 移入/移出指定成员键时
//!   触发订阅者（对应 UI SDK `followStop`），避免一次方向键唤醒全组所有成员。

use std::cell::{Cell, RefCell};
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
    active: Rc<Cell<bool>>,
    key: String,
    listener: FollowerFn,
}

struct RegisteredMember {
    token: u64,
    member: RovingMember,
}

struct ScopeInner {
    axis: RovingAxis,
    direction: RovingDirection,
    wrap: bool,
    disabled: bool,
    next_member_token: u64,
    members: Vec<RegisteredMember>,
    /// 成员注册前 `claim()` 锁存的首个有资格成员键；一旦计算出真实 `stop` 即清除。
    claimed: Option<String>,
    remembered: Option<String>,
    stop: Option<String>,
    next_follower_id: u64,
    followers: Vec<FollowerEntry>,
}

impl ScopeInner {
    fn recompute_stop(&mut self) -> (Option<String>, Option<String>) {
        let previous = self.stop.clone();
        let candidates: Vec<RovingMember> = self
            .members
            .iter()
            .map(|entry| entry.member.clone())
            .collect();
        let next = roving_stop(&candidates, self.remembered.as_deref()).map(str::to_owned);
        self.stop = next.clone();
        if self.stop.is_some() {
            self.claimed = None;
        }
        (previous, next)
    }

    fn followers_for_stop_change(
        &self,
        previous: Option<&str>,
        next: Option<&str>,
    ) -> Vec<(u64, FollowerFn)> {
        if previous == next {
            return Vec::new();
        }
        // 当 stop 从 None 变为首个具体键时通知全部关注者（成员可能在首次同步前读过 None），
        // 其余情况只通知失去 stop 与获得 stop 的两个成员键。
        if previous.is_none() || next.is_none() {
            return self.all_followers();
        }
        self.followers
            .iter()
            .filter(|entry| {
                entry.active.get()
                    && (Some(entry.key.as_str()) == previous || Some(entry.key.as_str()) == next)
            })
            .map(|entry| (entry.id, Rc::clone(&entry.listener)))
            .collect()
    }

    fn all_followers(&self) -> Vec<(u64, FollowerFn)> {
        self.followers
            .iter()
            .filter(|entry| entry.active.get())
            .map(|entry| (entry.id, Rc::clone(&entry.listener)))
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
                next_member_token: 1,
                members: Vec::new(),
                claimed: None,
                remembered: None,
                stop: None,
                next_follower_id: 1,
                followers: Vec::new(),
            })),
        }
    }

    fn invoke_followers(&self, listeners: Vec<(u64, FollowerFn)>) {
        // 栈展开期间（例如关注者在 `register` 内 panic 触发守卫 Drop）只完成内部状态
        // 清理而不再次调用外部关注者闭包，防止二次 panic 导致进程中止。
        if std::thread::panicking() {
            return;
        }
        for (id, listener) in listeners {
            let still_live = self
                .inner
                .borrow()
                .followers
                .iter()
                .any(|e| e.id == id && e.active.get());
            if still_live {
                listener();
            }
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
        self.invoke_followers(listeners);
    }

    /// 当前持有组内唯一 tab stop 的成员键；没有可聚焦成员时为 `None`。
    pub fn stop(&self) -> Option<String> {
        self.inner.borrow().stop.clone()
    }

    /// 当前已注册的成员数量。
    pub fn member_count(&self) -> usize {
        self.inner.borrow().members.len()
    }

    /// 成员首次渲染且组内尚无已注册成员时，独占暂领初始 tab stop。
    ///
    /// 在真实 `stop` 尚为 `None` 时锁存首个有资格的成员键，保证注册前同一组内
    /// 至多一个成员渲染 `tabindex=0`；一旦成员注册并计算出 `stop`，以 `stop` 为准。
    pub fn claim(&self, member: &RovingMember) -> bool {
        let mut inner = self.inner.borrow_mut();
        if inner.disabled || !member.focusable {
            return false;
        }
        if let Some(stop) = inner.stop.as_deref() {
            return stop == member.key;
        }
        if let Some(claimed) = inner.claimed.as_deref() {
            return claimed == member.key;
        }
        if !member.disabled {
            inner.claimed = Some(member.key.clone());
            return true;
        }
        false
    }

    /// 注册一个成员并返回带代际令牌的守卫；若同键已存在则替换其令牌与标志。
    ///
    /// 旧实例的守卫随后释放时因令牌不匹配而成为无操作，不会误删新实例。
    /// 守卫在调用关注者回调前构造，即使回调 panic 也会在栈展开时自动注销。
    pub fn register(&self, member: RovingMember) -> RovingMemberGuard {
        let key = member.key.clone();
        let (token, listeners) = {
            let mut inner = self.inner.borrow_mut();
            let token = inner.next_member_token;
            inner.next_member_token = token.wrapping_add(1).max(1);
            if let Some(existing) = inner
                .members
                .iter_mut()
                .find(|item| item.member.key == member.key)
            {
                existing.token = token;
                existing.member = member;
            } else {
                inner.members.push(RegisteredMember { token, member });
            }
            let (previous, next) = inner.recompute_stop();
            let listeners = inner.followers_for_stop_change(previous.as_deref(), next.as_deref());
            (token, listeners)
        };
        let scope = self.clone();
        let guard = RovingMemberGuard {
            release: Some(Box::new(move || {
                scope.unregister_key(&key, token);
            })),
        };
        self.invoke_followers(listeners);
        guard
    }

    /// 更新已注册成员的禁用/可聚焦/首选状态并重算 tab stop。
    ///
    /// 成员元数据变更属于非纯 stop 移动的组状态变化，通知全部关注者（即使 `stop` 未变）。
    pub fn update_member(&self, member: RovingMember) -> bool {
        let listeners = {
            let mut inner = self.inner.borrow_mut();
            let Some(existing) = inner
                .members
                .iter_mut()
                .find(|item| item.member.key == member.key)
            else {
                return false;
            };
            if existing.member == member {
                return false;
            }
            existing.member = member;
            let _ = inner.recompute_stop();
            inner.all_followers()
        };
        self.invoke_followers(listeners);
        true
    }

    fn unregister_key(&self, key: &str, token: u64) {
        let listeners = {
            let mut inner = self.inner.borrow_mut();
            let before_len = inner.members.len();
            inner
                .members
                .retain(|item| !(item.member.key == key && item.token == token));
            if inner.members.len() == before_len {
                return;
            }
            if inner.remembered.as_deref() == Some(key) {
                inner.remembered = None;
            }
            let (previous, next) = inner.recompute_stop();
            inner.followers_for_stop_change(previous.as_deref(), next.as_deref())
        };
        self.invoke_followers(listeners);
    }

    /// 记住外部获得焦点的成员键并同步 tab stop；成员不存在或不可聚焦时返回 `false`。
    pub fn focus(&self, key: &str) -> bool {
        let listeners = {
            let mut inner = self.inner.borrow_mut();
            let valid = inner
                .members
                .iter()
                .any(|item| item.member.key == key && item.member.focusable);
            if !valid {
                return false;
            }
            inner.remembered = Some(key.to_owned());
            let (previous, next) = inner.recompute_stop();
            inner.followers_for_stop_change(previous.as_deref(), next.as_deref())
        };
        self.invoke_followers(listeners);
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
                .filter_map(|(idx, item)| {
                    (item.member.focusable && !item.member.disabled).then_some(idx)
                })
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
                        .position(|&member_idx| inner.members[member_idx].member.key == from_key);
                    let next_pos = match current_pos {
                        Some(pos) => move_index(
                            pos,
                            CollectionStep::Delta(delta),
                            eligible.len(),
                            inner.wrap,
                        )?,
                        None => {
                            // 若当前焦点位于“禁用但仍可聚焦”的成员上，按其原始成员序向请求方向
                            // 寻找相邻的启用成员，而不是直接跳回首位。
                            if let Some(raw_pos) = inner
                                .members
                                .iter()
                                .position(|item| item.member.key == from_key)
                            {
                                if delta > 0 {
                                    let first_after = eligible
                                        .iter()
                                        .position(|&member_idx| member_idx > raw_pos)
                                        .or_else(|| inner.wrap.then_some(0))?;
                                    if delta == 1 {
                                        first_after
                                    } else {
                                        move_index(
                                            first_after,
                                            CollectionStep::Delta(delta - 1),
                                            eligible.len(),
                                            inner.wrap,
                                        )?
                                    }
                                } else if delta < 0 {
                                    let first_before = eligible
                                        .iter()
                                        .rposition(|&member_idx| member_idx < raw_pos)
                                        .or_else(|| inner.wrap.then_some(eligible.len() - 1))?;
                                    if delta == -1 {
                                        first_before
                                    } else {
                                        move_index(
                                            first_before,
                                            CollectionStep::Delta(delta + 1),
                                            eligible.len(),
                                            inner.wrap,
                                        )?
                                    }
                                } else {
                                    return None;
                                }
                            } else if delta >= 0 {
                                0
                            } else {
                                eligible.len() - 1
                            }
                        }
                    };
                    eligible[next_pos]
                }
            };
            let target_key = inner.members[target_member_idx].member.key.clone();
            if target_key == from_key && inner.stop.as_deref() == Some(target_key.as_str()) {
                return None;
            }
            inner.remembered = Some(target_key.clone());
            let (previous, next) = inner.recompute_stop();
            let listeners = inner.followers_for_stop_change(previous.as_deref(), next.as_deref());
            (target_key, listeners)
        };
        self.invoke_followers(listeners);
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
        let key = key.into();
        let active = Rc::new(Cell::new(true));
        let id = {
            let mut inner = self.inner.borrow_mut();
            let id = inner.next_follower_id;
            inner.next_follower_id = inner.next_follower_id.saturating_add(1);
            inner.followers.push(FollowerEntry {
                id,
                active: Rc::clone(&active),
                key,
                listener: Rc::new(listener),
            });
            id
        };
        let weak = Rc::downgrade(&self.inner);
        RovingScopeSubscription {
            cancel: Some(Box::new(move || {
                active.set(false);
                let Some(rc) = weak.upgrade() else {
                    return;
                };
                // 把待移除关注者移出可变借用后再析构，防止其捕获值的 `Drop` 重入同一 `RefCell`。
                let removed = {
                    let Ok(mut inner) = rc.try_borrow_mut() else {
                        return;
                    };
                    let mut removed = Vec::new();
                    let mut idx = 0;
                    while idx < inner.followers.len() {
                        if inner.followers[idx].id == id || !inner.followers[idx].active.get() {
                            removed.push(inner.followers.remove(idx));
                        } else {
                            idx += 1;
                        }
                    }
                    removed
                };
                drop(removed);
            })),
        }
    }
}
