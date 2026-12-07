//! 受控/非受控键的收敛规则、未回写诊断与受控列表身份稳定。
//!
//! 解决受控状态机在适配器边界上的四类一致性问题：
//! 1. 回调内再次请求（例如 clamp 或重定向）时，内层请求优先于外层，外层返回后
//!    不能把内层已经提交或提出的值覆盖回去；
//! 2. 回调内以相同目标值再次发起请求（例如视图立即把新值回传进来）时直接去重，
//!    由外层统一决定提交还是取消，避免无限重入或重复触发回调；
//! 3. 受控键在提出非取消请求后，父级若在宽限窗口内既未回写新值也未 `cancel()`，
//!    记录显式的 [`ControlledDiagnostic`] 而不是静默吞掉；父级同步回写时则沿用
//!    提出该请求的 [`ChangeSource`]；
//! 4. [`ControlledList`] 在传入切片内容未变时复用同一份 `Rc<[T]>` 身份，内容
//!    变化时才发布新切片身份。

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use zenui_runtime::{MountCx, MountResult};

use super::change::{ChangeDetails, ChangeReason, ChangeSource, resolve_source};

const MAX_DIAGNOSTICS: usize = 64;

/// 受控键未回写检查的默认宽限时长。
///
/// 预留足够窗口容纳同步后立即接续的导航或保存回写；超出宽限仍停留在请求前的
/// 值时报告 [`ControlledDiagnosticKind::MissingWriteback`]。
pub const DEFAULT_WRITEBACK_GRACE: Duration = Duration::from_secs(1);

/// 受控键的所有权模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ControlledMode {
    /// 组件自身拥有提交值；非取消且未被内层请求覆盖的变更立即生效。
    Uncontrolled,
    /// 父级拥有提交值；请求只发出回调并登记期待回写，真正提交由 [`ControlledValue::sync`] 完成。
    Controlled,
}

/// 受控键收敛产生的显式诊断分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ControlledDiagnosticKind {
    /// 父级在提出受控变更后未回写新值，也未在回调中调用 `details.cancel()`。
    MissingWriteback,
}

/// 受控键记录的一条显式诊断。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlledDiagnostic {
    /// 产生诊断的组件或适配器名称（如 `"Dialog"`、`"Slider"`）。
    pub component: &'static str,
    /// 受控键名称（如 `"open"`、`"value"`）。
    pub key: &'static str,
    /// 触发该次未回写请求的变更原因。
    pub reason: ChangeReason,
    /// 触发该次未回写请求的变更来源。
    pub source: ChangeSource,
    /// 诊断分类。
    pub kind: ControlledDiagnosticKind,
}

/// 单次 [`ControlledValue::request`] 的结算结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlledOutcome {
    /// 非受控模式下已提交新值。
    Committed {
        /// 本次变更生效后的来源。
        source: ChangeSource,
    },
    /// 受控模式下已发出请求，等待父级通过 [`ControlledValue::sync`] 回写。
    Requested {
        /// 本次请求登记的来源；父级按原值回写时将沿用此来源。
        source: ChangeSource,
    },
    /// 目标值与当前已提交值相同，未触发回调。
    Unchanged,
    /// 回调内以相同目标值重入请求，直接去重交由外层决定提交或取消。
    Deduplicated,
    /// 回调内调用了 `details.cancel()`，本次变更未提交且不期待父级回写。
    Canceled,
    /// 回调执行期间发生了更新的内层请求；外层不再覆盖内层结果。
    Superseded,
}

/// 父级调用 [`ControlledValue::sync`] 后的同步结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControlledSync {
    /// 提交值是否相对同步前发生变化。
    pub changed: bool,
    /// 若父级回写的值与最近一次待确认请求一致，返回该请求对应的 [`ChangeSource`]。
    pub source: Option<ChangeSource>,
}

type DiagnosticSink = Rc<dyn Fn(ControlledDiagnostic)>;

struct PendingRequest<T> {
    ask: u64,
    before: Rc<T>,
    expected: Rc<T>,
    reason: ChangeReason,
    source: ChangeSource,
    requested_at: Duration,
    awaiting_writeback: bool,
}

struct ControlledInner<T> {
    component: &'static str,
    key: &'static str,
    mode: ControlledMode,
    committed: Rc<T>,
    version: u64,
    asked: u64,
    changing: Option<Rc<T>>,
    pending: Option<PendingRequest<T>>,
    grace: Duration,
    disposed: bool,
    diagnostics: Vec<ControlledDiagnostic>,
    diagnostic_sink: Option<DiagnosticSink>,
}

impl<T> ControlledInner<T> {
    fn record_diagnostic(&mut self, diagnostic: ControlledDiagnostic) -> Option<DiagnosticSink> {
        if self.diagnostics.len() >= MAX_DIAGNOSTICS {
            let overflow = self.diagnostics.len() + 1 - MAX_DIAGNOSTICS;
            self.diagnostics.drain(0..overflow);
        }
        self.diagnostics.push(diagnostic);
        self.diagnostic_sink.clone()
    }
}

/// 单个受控或非受控键的实例级收敛句柄。
///
/// `Clone` 共享同一份实例状态；在变更回调期间不持有内部可变借用，回调可以安全地
/// 再次调用 [`request`](Self::request)、[`sync`](Self::sync) 或读取 [`value`](Self::value)。
pub struct ControlledValue<T> {
    inner: Rc<RefCell<ControlledInner<T>>>,
}

impl<T> Clone for ControlledValue<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Rc::clone(&self.inner),
        }
    }
}

impl<T: fmt::Debug> fmt::Debug for ControlledValue<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let inner = self.inner.borrow();
        f.debug_struct("ControlledValue")
            .field("component", &inner.component)
            .field("key", &inner.key)
            .field("mode", &inner.mode)
            .field("committed", &inner.committed)
            .field("has_pending", &inner.pending.is_some())
            .field("disposed", &inner.disposed)
            .finish()
    }
}

impl<T: Clone + PartialEq + 'static> ControlledValue<T> {
    /// 创建一个受控或非受控键的收敛句柄。
    pub fn new(
        component: &'static str,
        key: &'static str,
        mode: ControlledMode,
        initial: T,
    ) -> Self {
        Self {
            inner: Rc::new(RefCell::new(ControlledInner {
                component,
                key,
                mode,
                committed: Rc::new(initial),
                version: 0,
                asked: 0,
                changing: None,
                pending: None,
                grace: DEFAULT_WRITEBACK_GRACE,
                disposed: false,
                diagnostics: Vec::new(),
                diagnostic_sink: None,
            })),
        }
    }

    /// 创建非受控键句柄。
    pub fn uncontrolled(component: &'static str, key: &'static str, initial: T) -> Self {
        Self::new(component, key, ControlledMode::Uncontrolled, initial)
    }

    /// 创建受控键句柄。
    pub fn controlled(component: &'static str, key: &'static str, initial: T) -> Self {
        Self::new(component, key, ControlledMode::Controlled, initial)
    }

    /// 覆盖受控键未回写检查的宽限时长。
    pub fn set_writeback_grace(&self, grace: Duration) {
        self.inner.borrow_mut().grace = grace;
    }

    /// 绑定到组件挂载 owner；owner 清理时遗忘待确认回写，避免卸载后误报诊断。
    pub fn bind_owner(&self, cx: &mut MountCx<'_>) -> MountResult<()> {
        let handle = self.clone();
        cx.on_cleanup(move || {
            handle.dispose();
        })?;
        Ok(())
    }

    /// 标记实例已经卸载，遗忘未结算的受控回写期待并停止后续受控未回写诊断。
    ///
    /// 该操作仅停止未回写诊断与待确认追踪，不使已持有的句柄读取或同步接口报错。
    pub fn dispose(&self) {
        // 先把待确认请求移出借用再释放，防止用户值 `T` 的 `Drop` 重入同一 `RefCell`。
        let old_pending = {
            let mut inner = self.inner.borrow_mut();
            inner.disposed = true;
            inner.version = inner.version.wrapping_add(1);
            inner.pending.take()
        };
        drop(old_pending);
    }

    /// 当前所有权模式。
    pub fn mode(&self) -> ControlledMode {
        self.inner.borrow().mode
    }

    /// 读取当前已提交值的克隆。
    pub fn value(&self) -> T {
        let current = Rc::clone(&self.inner.borrow().committed);
        (*current).clone()
    }

    /// 借用当前已提交值执行只读投影。
    pub fn with_value<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        let current = Rc::clone(&self.inner.borrow().committed);
        f(&current)
    }

    /// 当前是否存在待父级回写的受控请求。
    pub fn has_pending_writeback(&self) -> bool {
        self.inner
            .borrow()
            .pending
            .as_ref()
            .is_some_and(|pending| pending.awaiting_writeback)
    }

    /// 下一条未回写检查到期的绝对单调时间；没有待检请求时返回 `None`。
    pub fn next_writeback_deadline(&self) -> Option<Duration> {
        let inner = self.inner.borrow();
        if inner.disposed {
            return None;
        }
        inner
            .pending
            .as_ref()
            .filter(|pending| pending.awaiting_writeback)
            .map(|pending| pending.requested_at.saturating_add(inner.grace))
    }

    /// 安装显式诊断接收器；每条诊断在写入缓冲的同时也会通知该接收器。
    pub fn set_diagnostic_sink(&self, sink: impl Fn(ControlledDiagnostic) + 'static) {
        // 先把旧闭包移出借用再释放，防止其 `Drop` 重入同一 `RefCell`。
        let _old = self
            .inner
            .borrow_mut()
            .diagnostic_sink
            .replace(Rc::new(sink));
    }

    /// 取出并清空迄今记录的全部显式诊断。
    pub fn take_diagnostics(&self) -> Vec<ControlledDiagnostic> {
        std::mem::take(&mut self.inner.borrow_mut().diagnostics)
    }

    /// 提出一次值变更，按受控/非受控收敛规则执行回调与提交。
    ///
    /// - 回调执行期间不持有内部可变借用，回调内允许再次调用 `request` 或 `sync`；
    /// - 若回调内以相同值重入，直接返回 [`ControlledOutcome::Deduplicated`]；
    /// - 若回调内以不同值重入，内层请求优先，外层返回 [`ControlledOutcome::Superseded`]；
    /// - `now` 为注入时钟的当前单调读数，用于受控模式下计算未回写宽限截止时间。
    pub fn request(
        &self,
        next: T,
        reason: ChangeReason,
        event_source: Option<ChangeSource>,
        cause: Option<ChangeSource>,
        now: Duration,
        on_change: impl FnOnce(&T, ChangeDetails),
    ) -> ControlledOutcome {
        let next_rc = Rc::new(next);
        // 在 `RefCell` 借用外执行全部用户 `PartialEq` 比较，并使用 `Rc<T>` 避免在借用内调用用户
        // `Clone` 或 `Drop`；若比较期间发生重入状态变更，按最新快照重试直至原子收敛。
        let (my_ask, outer_changing, mode, details, replaced_pending) = loop {
            let (snapshot_version, changing_snap, committed_snap) = {
                let inner = self.inner.borrow();
                (
                    inner.version,
                    inner.changing.as_ref().map(Rc::clone),
                    Rc::clone(&inner.committed),
                )
            };
            let same_as_changing = changing_snap
                .as_ref()
                .is_some_and(|changing| **changing == *next_rc);
            if same_as_changing {
                let still_same = self.inner.borrow().version == snapshot_version;
                drop(changing_snap);
                drop(committed_snap);
                if still_same {
                    return ControlledOutcome::Deduplicated;
                }
                continue;
            }
            let same_as_committed = *committed_snap == *next_rc;
            drop(changing_snap);
            drop(committed_snap);

            let mut inner = self.inner.borrow_mut();
            if inner.version != snapshot_version {
                continue;
            }
            if same_as_committed {
                inner.asked = inner.asked.saturating_add(1);
                inner.version = inner.version.wrapping_add(1);
                drop(inner);
                return ControlledOutcome::Unchanged;
            }
            let source = resolve_source(reason, event_source, cause);
            let next_ask = inner.asked.saturating_add(1);
            let pending_entry = if inner.mode == ControlledMode::Controlled && !inner.disposed {
                Some(PendingRequest {
                    ask: next_ask,
                    before: Rc::clone(&inner.committed),
                    expected: Rc::clone(&next_rc),
                    reason,
                    source,
                    requested_at: now,
                    awaiting_writeback: true,
                })
            } else {
                None
            };
            inner.asked = next_ask;
            inner.version = inner.version.wrapping_add(1);
            let details = ChangeDetails::new(reason, source);
            let outer_changing = inner.changing.replace(Rc::clone(&next_rc));
            // 在执行 `on_change` 之前先登记本次待回写请求，确保父级在回调内同步调用
            // `sync()` 时也能匹配到本次请求的 `ChangeSource`。
            let replaced_pending = match pending_entry {
                Some(entry) => inner.pending.replace(entry),
                None => None,
            };
            break (
                next_ask,
                outer_changing,
                inner.mode,
                details,
                replaced_pending,
            );
        };

        // 紧接借用释放立即挂载 `ChangingGuard`（延后至本次请求结算完毕再释放 `replaced_pending`），
        // 避免旧待确认值的 `Drop` 在 `on_change` 前重入破坏本轮状态，且回调 panic 时必能干净还原。
        struct ChangingGuard<T> {
            inner: Rc<RefCell<ControlledInner<T>>>,
            outer: Option<Rc<T>>,
            ask: u64,
            completed: bool,
        }
        impl<T> Drop for ChangingGuard<T> {
            fn drop(&mut self) {
                if self.completed {
                    return;
                }
                let (old_changing, old_pending) = {
                    let mut inner = self.inner.borrow_mut();
                    let old_changing = std::mem::replace(&mut inner.changing, self.outer.take());
                    let old_pending = if inner
                        .pending
                        .as_ref()
                        .is_some_and(|pending| pending.ask == self.ask)
                    {
                        inner.pending.take()
                    } else {
                        None
                    };
                    inner.version = inner.version.wrapping_add(1);
                    (old_changing, old_pending)
                };
                drop(old_changing);
                drop(old_pending);
            }
        }
        let mut guard = ChangingGuard {
            inner: Rc::clone(&self.inner),
            outer: outer_changing,
            ask: my_ask,
            completed: false,
        };
        on_change(&next_rc, details.clone());

        let (outcome, old_changing, old_committed, old_pending) = {
            let mut inner = self.inner.borrow_mut();
            let old_changing = std::mem::replace(&mut inner.changing, guard.outer.take());
            guard.completed = true;
            inner.version = inner.version.wrapping_add(1);
            let asked_inside = inner.asked != my_ask;
            if asked_inside {
                // 若内层请求直接命中 `committed` 返回 `Unchanged` 而未覆盖 `pending`，
                // 外层被取代的待回写期待必须清除，否则宽限到期后会误报 `MissingWriteback`。
                let old_pending = if inner
                    .pending
                    .as_ref()
                    .is_some_and(|pending| pending.ask == my_ask)
                {
                    inner.pending.take()
                } else {
                    None
                };
                (
                    ControlledOutcome::Superseded,
                    old_changing,
                    None,
                    old_pending,
                )
            } else if details.is_canceled() {
                let old_pending = if inner
                    .pending
                    .as_ref()
                    .is_some_and(|pending| pending.ask == my_ask)
                {
                    inner.pending.take()
                } else {
                    None
                };
                (ControlledOutcome::Canceled, old_changing, None, old_pending)
            } else {
                let source = details.source();
                match mode {
                    ControlledMode::Uncontrolled => {
                        let old_committed = std::mem::replace(&mut inner.committed, next_rc);
                        (
                            ControlledOutcome::Committed { source },
                            old_changing,
                            Some(old_committed),
                            None,
                        )
                    }
                    ControlledMode::Controlled => {
                        let old_pending = if inner.disposed
                            && inner
                                .pending
                                .as_ref()
                                .is_some_and(|pending| pending.ask == my_ask)
                        {
                            inner.pending.take()
                        } else {
                            None
                        };
                        (
                            ControlledOutcome::Requested { source },
                            old_changing,
                            None,
                            old_pending,
                        )
                    }
                }
            }
        };
        drop(guard);
        drop(old_changing);
        drop(old_committed);
        drop(old_pending);
        drop(replaced_pending);
        outcome
    }

    /// 同步父级给出的受控值。
    ///
    /// 若值离开请求前的旧值，则立即解除未回写期待；若恰好等于待确认请求的期望值，
    /// 返回该请求的 [`ChangeSource`] 供适配器沿用。
    pub fn sync(&self, parent_value: T) -> ControlledSync {
        let parent_rc = Rc::new(parent_value);
        let (result, old_committed, old_pending) = loop {
            let (snapshot_version, committed_snap, pending_snap) = {
                let inner = self.inner.borrow();
                let pending_snap = inner.pending.as_ref().map(|pending| {
                    (
                        Rc::clone(&pending.before),
                        Rc::clone(&pending.expected),
                        pending.source,
                    )
                });
                (inner.version, Rc::clone(&inner.committed), pending_snap)
            };
            let changed = *committed_snap != *parent_rc;
            let (clear_pending, matched_source) = match &pending_snap {
                Some((before, expected, source)) if *parent_rc != **before => {
                    let matched = (*parent_rc == **expected).then_some(*source);
                    (true, matched)
                }
                _ => (false, None),
            };
            drop(committed_snap);
            drop(pending_snap);

            let mut inner = self.inner.borrow_mut();
            if inner.version != snapshot_version {
                continue;
            }
            let old_committed = std::mem::replace(&mut inner.committed, Rc::clone(&parent_rc));
            let old_pending = if clear_pending {
                inner.pending.take()
            } else {
                None
            };
            inner.version = inner.version.wrapping_add(1);
            break (
                ControlledSync {
                    changed,
                    source: matched_source,
                },
                old_committed,
                old_pending,
            );
        };
        drop(old_committed);
        drop(old_pending);
        result
    }

    /// 在给定注入时钟读数 `now` 下轮询未回写诊断。
    ///
    /// 当待确认请求已超过宽限时长且受控值仍停留在请求前的值时，产生一条
    /// [`ControlledDiagnosticKind::MissingWriteback`] 并返回 `Some(diagnostic)`。
    pub fn poll_writeback(&self, now: Duration) -> Option<ControlledDiagnostic> {
        let taken = {
            let mut inner = self.inner.borrow_mut();
            if inner.disposed {
                let dropped = inner.pending.take();
                inner.version = inner.version.wrapping_add(1);
                drop(inner);
                drop(dropped);
                return None;
            }
            let deadline = inner
                .pending
                .as_ref()
                .filter(|pending| pending.awaiting_writeback)
                .map(|pending| pending.requested_at.saturating_add(inner.grace));
            match deadline {
                Some(deadline) if now >= deadline => {
                    let pending = inner.pending.take()?;
                    inner.version = inner.version.wrapping_add(1);
                    Some((
                        inner.version,
                        pending,
                        Rc::clone(&inner.committed),
                        inner.component,
                        inner.key,
                    ))
                }
                _ => None,
            }
        };
        let (check_version, pending, committed_snap, component, key) = taken?;
        self.finish_writeback_check(check_version, pending, committed_snap, component, key)
    }

    /// 立即结算未回写检查（用于已知父级已完成本轮同步的场景）。
    ///
    /// 与 [`poll_writeback`](Self::poll_writeback) 规则相同，只是不等待宽限计时。
    pub fn check_writeback_now(&self) -> Option<ControlledDiagnostic> {
        let taken = {
            let mut inner = self.inner.borrow_mut();
            if inner.disposed {
                let dropped = inner.pending.take();
                inner.version = inner.version.wrapping_add(1);
                drop(inner);
                drop(dropped);
                return None;
            }
            let pending = inner.pending.take()?;
            inner.version = inner.version.wrapping_add(1);
            Some((
                inner.version,
                pending,
                Rc::clone(&inner.committed),
                inner.component,
                inner.key,
            ))
        };
        let (check_version, pending, committed_snap, component, key) = taken?;
        self.finish_writeback_check(check_version, pending, committed_snap, component, key)
    }

    fn finish_writeback_check(
        &self,
        check_version: u64,
        pending: PendingRequest<T>,
        committed_snap: Rc<T>,
        component: &'static str,
        key: &'static str,
    ) -> Option<ControlledDiagnostic> {
        // 在借用外比较用户值 `PartialEq` 与释放旧值，防止自定义比较或析构重入 `RefCell`。
        let should_diagnose = pending.awaiting_writeback
            && *committed_snap == *pending.before
            && *pending.before != *pending.expected;
        let reason = pending.reason;
        let source = pending.source;
        drop(committed_snap);
        drop(pending);
        if !should_diagnose {
            return None;
        }
        let diagnostic = ControlledDiagnostic {
            component,
            key,
            reason,
            source,
            kind: ControlledDiagnosticKind::MissingWriteback,
        };
        let sink = {
            let mut inner = self.inner.borrow_mut();
            // 比较或析构期间若发生重入 `sync` / 新 `request` / `dispose`（推进了版本号），
            // 说明旧待检快照已过期，放弃写入过时的 `MissingWriteback` 诊断。
            if inner.disposed || inner.version != check_version {
                return None;
            }
            inner.record_diagnostic(diagnostic.clone())
        };
        if let Some(sink) = sink {
            sink(diagnostic.clone());
        }
        Some(diagnostic)
    }
}

/// 受控列表的身份稳定快照器。
///
/// 父级每次渲染传入新的 `Vec<T>` 或切片时，只要逐项内容相等，[`sync`](Self::sync)
/// 与 [`sync_owned`](Self::sync_owned) 都会返回同一份 `Rc<[T]>`（`Rc::ptr_eq` 为
/// `true`）且不推进 [`revision`](Self::revision)；只有内容真正变化时才分配新快照。
#[derive(Clone, Debug)]
pub struct ControlledList<T> {
    snapshot: Rc<[T]>,
    revision: u64,
}

impl<T> Default for ControlledList<T> {
    fn default() -> Self {
        Self {
            snapshot: Rc::from([]),
            revision: 0,
        }
    }
}

impl<T: PartialEq> ControlledList<T> {
    /// 以初始列表构造快照器。
    pub fn new(initial: impl Into<Vec<T>>) -> Self {
        let vec = initial.into();
        Self {
            snapshot: Rc::from(vec),
            revision: 0,
        }
    }

    /// 读取当前稳定快照句柄。
    pub fn current(&self) -> Rc<[T]> {
        Rc::clone(&self.snapshot)
    }

    /// 借用当前切片。
    pub fn as_slice(&self) -> &[T] {
        &self.snapshot
    }

    /// 内容发生实际变化时递增的修订号；内容不变时保持不动。
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// 同步一份拥有所有权的列表；内容不变时丢弃入参并返回既有 `Rc<[T]>` 身份。
    pub fn sync_owned(&mut self, incoming: Vec<T>) -> Rc<[T]> {
        if self.snapshot.as_ref() == incoming.as_slice() {
            return Rc::clone(&self.snapshot);
        }
        self.snapshot = Rc::from(incoming);
        self.revision = self.revision.saturating_add(1);
        Rc::clone(&self.snapshot)
    }
}

impl<T: Clone + PartialEq> ControlledList<T> {
    /// 同步一份列表切片；内容不变时复用既有 `Rc<[T]>` 身份，变化时克隆出新快照。
    pub fn sync(&mut self, incoming: &[T]) -> Rc<[T]> {
        if self.snapshot.as_ref() == incoming {
            return Rc::clone(&self.snapshot);
        }
        self.snapshot = Rc::from(incoming);
        self.revision = self.revision.saturating_add(1);
        Rc::clone(&self.snapshot)
    }
}
