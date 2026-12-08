//! 统一控制器内核：attach/detach、代际令牌、未挂载诊断、跨实例监听与 `ChangeOptions`。
//!
//! 对齐 UI SDK 的 `foundation/kernel/controller.ts` 与 `details.ts` 的 `ChangeOptions`：
//! 控制器句柄独立于组件实例创建，挂载时经 [`Controller::attach`] 绑定目标实例并获得
//! 唯一 [`ControllerToken`]，卸载时经 [`Controller::detach`] 释放。旧实例的晚到
//! `detach` 若令牌不匹配（stale）则不拆除新挂载的实例。
//!
//! 读写分离：
//!
//! - [`Controller::read`] 在未挂载或目标失效时返回 `None`，不产生诊断（允许渲染前
//!   安全查询状态，例如 `is_open()`）。
//! - [`Controller::write`] 在未挂载、已卸载或弱引用失效时不产生任何副作用，并记录
//!   显式的 [`ControllerDiagnostic`]（可选同步通知诊断回调）。
//! - [`Controller::subscribe`] 注册的监听器归控制器句柄本身所有，跨组件重挂载存活，
//!   在 attach、detach 与 [`Controller::notify`] 时触发。

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fmt;
use std::rc::{Rc, Weak};

use super::change::{ChangeDetails, ChangeReason, ChangeSource, resolve_source};

/// 单个控制器最多保留的未取走诊断条数；避免长期运行会话无界增长。
const MAX_DIAGNOSTICS: usize = 64;

/// 控制器写入方法接受的原因与来源覆盖。
///
/// 未指定 `reason` 时由写入方法使用默认原因（通常是 [`ChangeReason::Imperative`]）；
/// 最终原因与来源经 [`resolve_source`] 按同一条规则合成，保证控制器路径与事件路径
/// 一致：代理来源优先，程序化原因保持 `Programmatic`（代理除外），其余原因保留
/// 显式传入的输入来源。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ChangeOptions {
    /// 覆盖本次变化的原因；`None` 时使用写入方法的默认原因。
    pub reason: Option<ChangeReason>,
    /// 引起这次变化的输入来源或代理来源；`None` 时按 `resolve_source` 解析。
    pub source: Option<ChangeSource>,
}

impl ChangeOptions {
    /// 空选项：采用方法默认原因，来源由 `resolve_source` 解析。
    pub const fn new() -> Self {
        Self {
            reason: None,
            source: None,
        }
    }

    /// 显式指定变化原因。
    #[must_use]
    pub const fn with_reason(mut self, reason: ChangeReason) -> Self {
        self.reason = Some(reason);
        self
    }

    /// 显式指定引起变化的来源（如 `ChangeSource::Agent` 或路由事件来源）。
    #[must_use]
    pub const fn with_source(mut self, source: ChangeSource) -> Self {
        self.source = Some(source);
        self
    }

    /// 用写入方法的默认原因解析最终 `(ChangeReason, ChangeSource)`。
    pub const fn resolve(self, default_reason: ChangeReason) -> (ChangeReason, ChangeSource) {
        let reason = match self.reason {
            Some(reason) => reason,
            None => default_reason,
        };
        let cause = match self.source {
            Some(ChangeSource::Agent) => Some(ChangeSource::Agent),
            _ => None,
        };
        let source = resolve_source(reason, self.source, cause);
        (reason, source)
    }

    /// 构造本次写入的 [`ChangeDetails`]。
    pub fn details(self, default_reason: ChangeReason) -> ChangeDetails {
        let (reason, source) = self.resolve(default_reason);
        ChangeDetails::new(reason, source)
    }
}

/// 一次 attach 分配的单调代际令牌。
///
/// `detach` 只在令牌与当前已绑定令牌一致时生效；重挂载后旧清理携带过期令牌调用
/// `detach` 是静默无操作，不会误拆新实例。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ControllerToken(u64);

impl ControllerToken {
    /// 控制器内部单调分配的代际编号；用于日志与测试断言。
    pub const fn generation(self) -> u64 {
        self.0
    }
}

/// 控制器诊断分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ControllerDiagnosticKind {
    /// 从未挂载任何组件实例时调用了写入方法。
    BeforeAttach,
    /// 实例已经显式 `detach` 卸载后调用了写入方法。
    AfterDetach,
    /// 目标实例已释放但未调用 `detach`（弱引用失效）后调用了写入方法。
    StaleTarget,
}

/// 控制器在未挂载、已卸载或目标失效时被写入调用产生的诊断记录。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControllerDiagnostic {
    /// 控制器名称（例如 `"SelectHandle"`、`"DialogController"`）。
    pub controller: &'static str,
    /// 被调用的写入方法名（例如 `"open"`、`"close"`）。
    pub method: &'static str,
    /// 触发诊断时的绑定状态。
    pub kind: ControllerDiagnosticKind,
}

/// 控制器监听器订阅句柄；释放或调用 [`unsubscribe`](Self::unsubscribe) 后停止监听。
#[must_use = "dropping a ControllerSubscription immediately unsubscribes the listener"]
pub struct ControllerSubscription {
    unsubscribe: Option<Box<dyn FnOnce()>>,
}

impl ControllerSubscription {
    /// 显式取消监听。
    pub fn unsubscribe(mut self) {
        if let Some(cancel) = self.unsubscribe.take() {
            cancel();
        }
    }
}

impl Drop for ControllerSubscription {
    fn drop(&mut self) {
        if let Some(cancel) = self.unsubscribe.take() {
            cancel();
        }
    }
}

impl fmt::Debug for ControllerSubscription {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ControllerSubscription")
    }
}

type ListenerFn = Rc<dyn Fn()>;
type DiagnosticSink = Rc<dyn Fn(ControllerDiagnostic)>;

struct Attached<T> {
    token: ControllerToken,
    target: Weak<T>,
}

struct ListenerEntry {
    id: u64,
    active: Rc<Cell<bool>>,
    listener: ListenerFn,
}

struct ControllerState<T> {
    name: &'static str,
    current: Option<Attached<T>>,
    generation: u64,
    has_attached: bool,
    next_listener_id: u64,
    listeners: Vec<ListenerEntry>,
    diagnostics: VecDeque<ControllerDiagnostic>,
    diagnostic_sink: Option<DiagnosticSink>,
}

/// 统一控制器内核句柄；`Clone` 共享同一绑定槽、监听器集合与诊断缓冲。
///
/// 句柄内部只保存对目标实例的弱引用，绝不反向延长组件寿命或制造 `Rc` 环。
/// 组件在挂载期调用 [`attach`](Self::attach) 并在 owner cleanup 中调用
/// [`detach`](Self::detach)。
pub struct Controller<T> {
    state: Rc<RefCell<ControllerState<T>>>,
}

impl<T> Clone for Controller<T> {
    fn clone(&self) -> Self {
        Self {
            state: Rc::clone(&self.state),
        }
    }
}

impl<T> fmt::Debug for Controller<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.state.borrow();
        let attached = state
            .current
            .as_ref()
            .is_some_and(|attached| attached.target.strong_count() > 0);
        f.debug_struct("Controller")
            .field("name", &state.name)
            .field("attached", &attached)
            .field("generation", &state.generation)
            .finish()
    }
}

impl<T: 'static> Controller<T> {
    /// 创建未绑定的控制器句柄。
    pub fn new(name: &'static str) -> Self {
        Self {
            state: Rc::new(RefCell::new(ControllerState {
                name,
                current: None,
                generation: 0,
                has_attached: false,
                next_listener_id: 1,
                listeners: Vec::new(),
                diagnostics: VecDeque::new(),
                diagnostic_sink: None,
            })),
        }
    }

    /// 控制器名称（用于诊断）。
    pub fn name(&self) -> &'static str {
        self.state.borrow().name
    }

    /// 绑定一个组件实例，返回本次绑定的单调代际令牌。
    ///
    /// 若之前已绑定其他实例，新绑定直接取代旧绑定并推进代际；随后通知全部监听器。
    pub fn attach(&self, target: &Rc<T>) -> ControllerToken {
        let (token, prev_current, prev_has_attached, listeners) = {
            let mut state = self.state.borrow_mut();
            state.generation = state.generation.wrapping_add(1).max(1);
            let token = ControllerToken(state.generation);
            let prev_current = state.current.replace(Attached {
                token,
                target: Rc::downgrade(target),
            });
            let prev_has_attached = state.has_attached;
            state.has_attached = true;
            let listeners = Self::snapshot_listeners(&state);
            (token, prev_current, prev_has_attached, listeners)
        };
        // 若附着监听器 panic，令牌不会返回给调用方；栈展开时回滚本次绑定，避免残留无法清理的句柄。
        struct AttachRollback<T: 'static> {
            state: Rc<RefCell<ControllerState<T>>>,
            token: ControllerToken,
            prev_current: Option<Attached<T>>,
            prev_has_attached: bool,
            armed: bool,
        }
        impl<T: 'static> Drop for AttachRollback<T> {
            fn drop(&mut self) {
                if !self.armed {
                    return;
                }
                if let Ok(mut state) = self.state.try_borrow_mut()
                    && state
                        .current
                        .as_ref()
                        .is_some_and(|attached| attached.token == self.token)
                {
                    state.current = self.prev_current.take();
                    state.has_attached = self.prev_has_attached;
                }
            }
        }
        let mut rollback = AttachRollback {
            state: Rc::clone(&self.state),
            token,
            prev_current,
            prev_has_attached,
            armed: true,
        };
        self.invoke_listeners(listeners);
        rollback.armed = false;
        token
    }

    /// 解除绑定；只有当 `token` 与当前绑定一致时生效并返回 `true`。
    ///
    /// 令牌过期或控制器已处于未绑定状态时返回 `false`，不触发监听器。
    pub fn detach(&self, token: ControllerToken) -> bool {
        let listeners = {
            let mut state = self.state.borrow_mut();
            let matches = state
                .current
                .as_ref()
                .is_some_and(|attached| attached.token == token);
            if !matches {
                return false;
            }
            state.current = None;
            Self::snapshot_listeners(&state)
        };
        self.invoke_listeners(listeners);
        true
    }

    /// 当前是否绑定到一个仍存活的组件实例。
    pub fn is_attached(&self) -> bool {
        let state = self.state.borrow();
        self.is_attached_inner(&state)
    }

    /// 最近一次 attach 分配的代际编号；从未 attach 过时为 `0`。
    pub fn generation(&self) -> u64 {
        self.state.borrow().generation
    }

    /// 取回当前已绑定实例的强引用副本；未绑定或目标已释放时返回 `None`。
    pub fn target(&self) -> Option<Rc<T>> {
        let state = self.state.borrow();
        state
            .current
            .as_ref()
            .and_then(|attached| attached.target.upgrade())
    }

    /// 在当前已绑定实例上执行只读查询。
    ///
    /// 未挂载、已卸载或目标已失效时返回 `None`，不产生诊断。闭包在释放内部借用后
    /// 运行，允许重入读取控制器状态。
    pub fn read<R>(&self, run: impl FnOnce(&T) -> R) -> Option<R> {
        let target = self.target()?;
        Some(run(&target))
    }

    /// 在当前已绑定实例上执行写入动作。
    ///
    /// 未挂载、已卸载或弱引用失效时不产生副作用、返回 `None`，并记录一条
    /// [`ControllerDiagnostic`]。闭包在释放内部借用后运行，允许回调重入控制器。
    pub fn write<R>(&self, method: &'static str, run: impl FnOnce(&T) -> R) -> Option<R> {
        let outcome = {
            let mut state = self.state.borrow_mut();
            match &state.current {
                Some(attached) => match attached.target.upgrade() {
                    Some(target) => Ok(target),
                    None => {
                        // 弱引用已失效：清理过期槽并按 StaleTarget 上报。
                        state.current = None;
                        let diag = ControllerDiagnostic {
                            controller: state.name,
                            method,
                            kind: ControllerDiagnosticKind::StaleTarget,
                        };
                        let sink = Self::push_diagnostic(&mut state, diag.clone());
                        Err((diag, sink))
                    }
                },
                None => {
                    let kind = if state.has_attached {
                        ControllerDiagnosticKind::AfterDetach
                    } else {
                        ControllerDiagnosticKind::BeforeAttach
                    };
                    let diag = ControllerDiagnostic {
                        controller: state.name,
                        method,
                        kind,
                    };
                    let sink = Self::push_diagnostic(&mut state, diag.clone());
                    Err((diag, sink))
                }
            }
        };
        match outcome {
            Ok(target) => Some(run(&target)),
            Err((diag, sink)) => {
                if let Some(sink) = sink {
                    sink(diag);
                }
                None
            }
        }
    }

    /// 注册一个随控制器存活的监听器；跨组件卸载与重挂载保持有效。
    pub fn subscribe(&self, listener: impl Fn() + 'static) -> ControllerSubscription {
        let active = Rc::new(Cell::new(true));
        let id = {
            let mut state = self.state.borrow_mut();
            let id = state.next_listener_id;
            state.next_listener_id = id.wrapping_add(1).max(1);
            state.listeners.push(ListenerEntry {
                id,
                active: Rc::clone(&active),
                listener: Rc::new(listener),
            });
            id
        };
        let weak = Rc::downgrade(&self.state);
        ControllerSubscription {
            unsubscribe: Some(Box::new(move || {
                active.set(false);
                let Some(state_rc) = weak.upgrade() else {
                    return;
                };
                // 把待移除监听器移出可变借用后再析构，防止其捕获值的 `Drop` 重入同一 `RefCell`。
                let removed = {
                    let Ok(mut state) = state_rc.try_borrow_mut() else {
                        return;
                    };
                    let mut removed = Vec::new();
                    let mut idx = 0;
                    while idx < state.listeners.len() {
                        if state.listeners[idx].id == id || !state.listeners[idx].active.get() {
                            removed.push(state.listeners.remove(idx));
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

    /// 通知全部监听器（例如已绑定实例状态变化后）。
    pub fn notify(&self) {
        let listeners = {
            let state = self.state.borrow();
            Self::snapshot_listeners(&state)
        };
        self.invoke_listeners(listeners);
    }

    /// 查看当前缓存的全部诊断记录（不清空）。
    pub fn diagnostics(&self) -> Vec<ControllerDiagnostic> {
        self.state.borrow().diagnostics.iter().cloned().collect()
    }

    /// 取走并清空当前缓存的全部诊断记录。
    pub fn take_diagnostics(&self) -> Vec<ControllerDiagnostic> {
        self.state.borrow_mut().diagnostics.drain(..).collect()
    }

    /// 安装或移除诊断接收回调（用于测试或开发期诊断汇聚）。
    pub fn set_diagnostic_sink(&self, sink: Option<Rc<dyn Fn(ControllerDiagnostic)>>) {
        // 先把旧回调移出可变借用再释放，防止其 `Drop` 重入同一 `RefCell`。
        let _old = std::mem::replace(&mut self.state.borrow_mut().diagnostic_sink, sink);
    }

    fn is_attached_inner(&self, state: &ControllerState<T>) -> bool {
        state
            .current
            .as_ref()
            .is_some_and(|attached| attached.target.strong_count() > 0)
    }

    fn snapshot_listeners(state: &ControllerState<T>) -> Vec<(u64, ListenerFn)> {
        state
            .listeners
            .iter()
            .filter(|entry| entry.active.get())
            .map(|entry| (entry.id, Rc::clone(&entry.listener)))
            .collect()
    }

    fn invoke_listeners(&self, listeners: Vec<(u64, ListenerFn)>) {
        for (id, listener) in listeners {
            let alive = self
                .state
                .borrow()
                .listeners
                .iter()
                .any(|entry| entry.id == id && entry.active.get());
            if alive {
                listener();
            }
        }
    }

    fn push_diagnostic(
        state: &mut ControllerState<T>,
        diag: ControllerDiagnostic,
    ) -> Option<DiagnosticSink> {
        if state.diagnostics.len() >= MAX_DIAGNOSTICS {
            state.diagnostics.pop_front();
        }
        state.diagnostics.push_back(diag);
        state.diagnostic_sink.clone()
    }
}
