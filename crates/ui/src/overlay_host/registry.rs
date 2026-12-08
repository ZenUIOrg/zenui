//! overlay host 注册表：条目管理、host 附着计数、串行 `confirm` 与懒挂载 `toast`。
//!
//! 对齐 UI SDK 的 `page/overlays/overlays.ts`、`components/dialog/alert-dialog.ts`
//! （`createConfirm`）与 `components/toast/toaster.ts`（首次 `toast()` 挂 `"toaster"` 条目）。
//! 遵循 ZenUI 行为内核约定，注册表按实例创建与传递，不维护进程级全局单例。

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use zenui_behavior::kernel::{ChangeReason, ChangeSource, RuntimeClock};
use zenui_behavior::toast::ToastId;
use zenui_runtime::{
    DeadlineRegistration, DeadlineSource, DeadlineSourceError, MountResult, PreparedDeadlines,
    Signal,
};

use crate::dialog::AlertDialogOptions;
use crate::toast::{SharedToastCore, ToastHostSignals, ToastOptions, ToastQueue, ToastRequest};

/// 诊断缓冲上限，避免长期运行会话无界增长。
const MAX_DIAGNOSTICS: usize = 64;

/// 注册表分配的稳定 overlay 条目标识。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OverlayEntryId(u64);

impl OverlayEntryId {
    /// 单调递增的条目序号。
    pub const fn value(self) -> u64 {
        self.0
    }
}

/// overlay 条目的类别；`<OverlayHost>` 按类别选择对应渲染器。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OverlayEntryKind {
    /// 代码打开的确认对话框（`"confirm"`）。
    Confirm,
    /// 代码打开的 toast 宿主（`"toaster"`）。
    Toaster,
    /// 自定义扩展类型。
    Custom(&'static str),
}

impl OverlayEntryKind {
    /// 稳定的类别名称。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Confirm => "confirm",
            Self::Toaster => "toaster",
            Self::Custom(name) => name,
        }
    }
}

/// 注册表里一条由宿主渲染的 overlay 描述。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverlayEntry {
    /// 注册表内唯一的稳定标识。
    pub id: OverlayEntryId,
    /// 条目类别。
    pub kind: OverlayEntryKind,
    /// 供诊断与调试识别的标签。
    pub label: String,
}

/// overlay 宿主相关的显式诊断分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OverlayDiagnosticKind {
    /// 调用 `confirm`/`toast` 时没有任何已挂载的 `<OverlayHost>` 渲染该注册表。
    NoHostMounted,
    /// 存在待回答的 `confirm` 时最后一个 `<OverlayHost>` 被卸载，问题以 `false` 结算。
    HostUnmountedDuringConfirm,
}

/// overlay 注册表记录的一条显式诊断。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverlayDiagnostic {
    /// 诊断分类。
    pub kind: OverlayDiagnosticKind,
    /// 触发诊断的条目类别（如 `"confirm"`、`"toaster"`）。
    pub entry_kind: &'static str,
}

type ConfirmSettledCallback = Box<dyn FnOnce(ConfirmOutcome)>;
type ConfirmSettledSlot = Rc<RefCell<Option<ConfirmSettledCallback>>>;

/// 代码打开的确认对话框请求。
#[derive(Clone)]
pub struct ConfirmRequest {
    title: String,
    message: String,
    options: AlertDialogOptions,
    on_settled: Option<ConfirmSettledSlot>,
}

impl fmt::Debug for ConfirmRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConfirmRequest")
            .field("title", &self.title)
            .field("message", &self.message)
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

impl ConfirmRequest {
    /// 用标题与说明文本构造一次确认请求；按钮文案与样式取 [`AlertDialogOptions`] 默认值。
    pub fn new(title: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            message: message.into(),
            options: AlertDialogOptions::default(),
            on_settled: None,
        }
    }

    /// 替换确认对话框选项（按钮文案、危险强调）。
    #[must_use]
    pub fn options(mut self, options: AlertDialogOptions) -> Self {
        self.options = options;
        self
    }

    /// 设置确认按钮文案。
    #[must_use]
    pub fn confirm_label(mut self, label: impl Into<String>) -> Self {
        self.options = self.options.confirm_label(label);
        self
    }

    /// 设置取消按钮文案。
    #[must_use]
    pub fn cancel_label(mut self, label: impl Into<String>) -> Self {
        self.options = self.options.cancel_label(label);
        self
    }

    /// 标记为破坏性操作。
    #[must_use]
    pub fn danger(mut self, danger: bool) -> Self {
        self.options = self.options.danger(danger);
        self
    }

    /// 注册结算回调；确认、取消、Escape 或宿主卸载时恰好调用一次。
    #[must_use]
    pub fn on_settled(mut self, handler: impl FnOnce(ConfirmOutcome) + 'static) -> Self {
        self.on_settled = Some(Rc::new(RefCell::new(Some(Box::new(handler)))));
        self
    }

    /// 标题。
    pub fn title(&self) -> &str {
        &self.title
    }

    /// 说明文本。
    pub fn message(&self) -> &str {
        &self.message
    }

    /// 对话框选项。
    pub fn alert_options(&self) -> &AlertDialogOptions {
        &self.options
    }

    fn is_valid(&self) -> bool {
        !self.title.trim().is_empty()
            && !self.message.trim().is_empty()
            && !self.options.confirm_label_value().trim().is_empty()
            && !self.options.cancel_label_value().trim().is_empty()
    }

    fn take_callback(&self) -> Option<ConfirmSettledCallback> {
        self.on_settled
            .as_ref()
            .and_then(|slot| slot.borrow_mut().take())
    }
}

/// 一次代码确认流的最终结果：答案、关闭原因与来源。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConfirmOutcome {
    /// 用户是否点击确认；取消、Escape、无宿主或宿主提前卸载均为 `false`。
    pub confirmed: bool,
    /// 关闭该确认对话框的原因（`ClosePress`、`EscapeKey`、`WindowHidden`、`WindowClosed`、`Unmount` 或 `Imperative`）。
    pub reason: ChangeReason,
    /// 引起该结果的来源。
    pub source: ChangeSource,
}

/// [`OverlayRegistry::confirm`] 返回的答案句柄。
///
/// `Clone` 共享同一份结算槽；提问进行中或排队中返回 `None`，回答或宿主消失后
/// 永久保持该次提问的 [`ConfirmOutcome`]，绝不与队列里的其它问题串扰。
#[derive(Clone, Debug)]
pub struct ConfirmAnswer {
    slot: Rc<RefCell<Option<ConfirmOutcome>>>,
}

impl ConfirmAnswer {
    fn pending() -> Self {
        Self {
            slot: Rc::new(RefCell::new(None)),
        }
    }

    fn settle(&self, outcome: ConfirmOutcome) -> bool {
        let mut slot = self.slot.borrow_mut();
        if slot.is_some() {
            return false;
        }
        *slot = Some(outcome);
        true
    }

    /// 已结算的完整结果；仍在等待回答时为 `None`。
    pub fn outcome(&self) -> Option<ConfirmOutcome> {
        *self.slot.borrow()
    }

    /// 是否已确认；未结算时为 `None`。
    pub fn confirmed(&self) -> Option<bool> {
        self.outcome().map(|outcome| outcome.confirmed)
    }

    /// 是否已经结算。
    pub fn is_settled(&self) -> bool {
        self.slot.borrow().is_some()
    }
}

/// 注册表变化订阅句柄；释放或调用 [`unsubscribe`](Self::unsubscribe) 后停止接收通知。
#[must_use = "dropping an OverlaySubscription immediately unsubscribes the listener"]
pub struct OverlaySubscription {
    cancel: Option<Box<dyn FnOnce()>>,
}

impl OverlaySubscription {
    /// 显式取消订阅。
    pub fn unsubscribe(mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel();
        }
    }
}

impl Drop for OverlaySubscription {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel();
        }
    }
}

impl fmt::Debug for OverlaySubscription {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OverlaySubscription")
    }
}

/// 宿主附着守卫；由 [`OverlayRegistry::attach_host`] 返回，释放时自动解除附着。
#[must_use = "dropping an OverlayHostGuard detaches the overlay host"]
pub struct OverlayHostGuard {
    release: Option<Box<dyn FnOnce()>>,
}

impl OverlayHostGuard {
    /// 显式解除宿主附着。
    pub fn detach(mut self) {
        if let Some(release) = self.release.take() {
            release();
        }
    }
}

impl Drop for OverlayHostGuard {
    fn drop(&mut self) {
        if let Some(release) = self.release.take() {
            release();
        }
    }
}

impl fmt::Debug for OverlayHostGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OverlayHostGuard")
    }
}

/// 当前由 `<OverlayHost>` 渲染的一条活动确认问题。
#[derive(Clone)]
pub(crate) struct ActiveConfirm {
    pub(crate) entry_id: OverlayEntryId,
    pub(crate) slot_even: bool,
    pub(crate) request: ConfirmRequest,
    pub(crate) answer: ConfirmAnswer,
    pub(crate) confirmed_flag: Rc<Cell<bool>>,
}

struct QueuedConfirm {
    request: ConfirmRequest,
    answer: ConfirmAnswer,
}

/// 挂在 `<OverlayHost>` 上的响应式投影槽。
#[derive(Clone)]
pub(crate) struct HostSlots {
    pub(crate) toaster_mounted: Signal<bool>,
    pub(crate) slot_a_open: Signal<bool>,
    pub(crate) slot_b_open: Signal<bool>,
    pub(crate) toast_signals: ToastHostSignals,
}

#[derive(Clone)]
enum HostStage {
    /// `<OverlayHost>` 正在执行挂载与附着监听通知；允许提前 `toast()`/`dismiss_toast()`/`confirm()`
    /// 而不调用 `Signal::set`。
    Mounting,
    /// `<OverlayHost>` 挂载完成，可经信号投影到视图。
    Ready(HostSlots),
}

struct HostBinding {
    stage: HostStage,
    deadline: Option<DeadlineRegistration>,
}

/// 备用 `<OverlayHost>` 接管主宿主后的零延迟截止来源：在合法 Event turn 中同步信号，
/// 避免在 `on_cleanup`（`disposing > 0`）里调用 `Signal::set` 被 runtime 拒绝。
pub(crate) struct OverlayHostDeadlineSource {
    registry: OverlayRegistry,
    token: u64,
    due: bool,
}

impl OverlayHostDeadlineSource {
    pub(crate) fn new(registry: OverlayRegistry, token: u64) -> Self {
        Self {
            registry,
            token,
            due: false,
        }
    }
}

impl DeadlineSource for OverlayHostDeadlineSource {
    fn next_timeout(&mut self) -> Result<Option<Duration>, DeadlineSourceError> {
        if self.registry.needs_handoff_sync(self.token) {
            Ok(Some(Duration::ZERO))
        } else {
            Ok(None)
        }
    }

    fn prepare(&mut self) -> Result<Option<PreparedDeadlines>, DeadlineSourceError> {
        if self.registry.needs_handoff_sync(self.token) {
            self.due = true;
            Ok(Some(PreparedDeadlines::new(1)))
        } else {
            self.due = false;
            Ok(None)
        }
    }

    fn execute_next(&mut self) -> Result<bool, DeadlineSourceError> {
        if self.due {
            self.due = false;
            self.registry.flush_handoff_sync(self.token);
        }
        Ok(false)
    }
}

type ListenerFn = Rc<dyn Fn()>;
pub(crate) type ListenerSnapshot = Vec<(u64, Rc<Cell<bool>>, ListenerFn)>;

struct ListenerEntry {
    id: u64,
    active: Rc<Cell<bool>>,
    listener: ListenerFn,
}

struct DeferSignalSyncGuard {
    registry: OverlayRegistry,
    depth: Rc<Cell<usize>>,
    toast_dirty: Rc<Cell<bool>>,
}

impl DeferSignalSyncGuard {
    fn enter(registry: &OverlayRegistry) -> Self {
        let (depth, toast_dirty) = {
            let state = registry.state.borrow();
            (
                Rc::clone(&state.defer_signal_sync),
                Rc::clone(&state.deferred_toast_dirty),
            )
        };
        depth.set(depth.get() + 1);
        Self {
            registry: registry.clone(),
            depth,
            toast_dirty,
        }
    }
}

impl Drop for DeferSignalSyncGuard {
    fn drop(&mut self) {
        let next = self.depth.get().saturating_sub(1);
        self.depth.set(next);
        if next == 0 && self.toast_dirty.replace(false) {
            let deadline = if let Ok(mut state) = self.registry.state.try_borrow_mut() {
                OverlayRegistry::mark_primary_handoff_if_ready(&mut state)
            } else {
                None
            };
            if let Some(reg) = deadline {
                reg.note_schedule_changed();
            }
        }
    }
}

struct RegistryState {
    next_id: u64,
    entries: Vec<OverlayEntry>,
    hosts: usize,
    next_listener_id: u64,
    listeners: Vec<ListenerEntry>,
    diagnostics: VecDeque<OverlayDiagnostic>,
    toast_options: ToastOptions,
    shared_toast: Option<SharedToastCore>,
    /// 当前存活的内建 `<OverlayHost>` 绑定的 `Runtime` 标识；同一注册表的多宿主交接仅支持同一 `Runtime`。
    shared_toast_runtime_id: Option<u32>,
    toaster_entry: Option<OverlayEntryId>,
    active_confirm: Option<ActiveConfirm>,
    next_confirm_slot_even: bool,
    confirm_queue: VecDeque<QueuedConfirm>,
    next_host_token: u64,
    host_bindings: Vec<(u64, HostBinding)>,
    handoff_pending: bool,
    defer_signal_sync: Rc<Cell<usize>>,
    deferred_toast_dirty: Rc<Cell<bool>>,
}

/// 应用内 overlay 宿主注册表。
///
/// `Clone` 共享同一份注册表、串行确认队列与诊断缓冲；将它传给根处的
/// [`OverlayHost`](super::OverlayHost)，随后在任意事件处理器中调用
/// [`confirm`](Self::confirm) 或 [`toast`](Self::toast)。
#[derive(Clone)]
pub struct OverlayRegistry {
    state: Rc<RefCell<RegistryState>>,
}

impl Default for OverlayRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for OverlayRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.state.borrow();
        f.debug_struct("OverlayRegistry")
            .field("entries", &state.entries.len())
            .field("hosts", &state.hosts)
            .field("queued_confirms", &state.confirm_queue.len())
            .finish()
    }
}

impl OverlayRegistry {
    /// 创建空注册表，使用默认 [`ToastOptions`]。
    pub fn new() -> Self {
        Self::with_toast_options(ToastOptions::default())
    }

    /// 以指定 [`ToastOptions`] 创建空注册表；首次调用 [`toast`](Self::toast) 时
    /// 宿主按该选项挂载内建 `ToastHost`。
    pub fn with_toast_options(toast_options: ToastOptions) -> Self {
        Self {
            state: Rc::new(RefCell::new(RegistryState {
                next_id: 1,
                entries: Vec::new(),
                hosts: 0,
                next_listener_id: 1,
                listeners: Vec::new(),
                diagnostics: VecDeque::new(),
                toast_options,
                shared_toast: None,
                shared_toast_runtime_id: None,
                toaster_entry: None,
                active_confirm: None,
                next_confirm_slot_even: false,
                confirm_queue: VecDeque::new(),
                next_host_token: 1,
                host_bindings: Vec::new(),
                handoff_pending: false,
                defer_signal_sync: Rc::new(Cell::new(0)),
                deferred_toast_dirty: Rc::new(Cell::new(false)),
            })),
        }
    }

    /// 内建 `ToastHost` 使用的队列配置。
    pub fn toast_options(&self) -> ToastOptions {
        self.state.borrow().toast_options
    }

    /// 登记一条由注册表追踪的 overlay 条目，返回稳定标识。
    ///
    /// 内建 `confirm` 与 `toast` 应通过 [`confirm`](Self::confirm) 和
    /// [`toast`](Self::toast) 发起；若以 [`OverlayEntryKind::Toaster`] 调用本方法
    /// 且尚无已挂载的 toaster，则同时启用宿主内的 `ToastHost`。[`OverlayEntryKind::Custom`]
    /// 条目作为宿主可观察的元数据条目，供调用方经 [`entries`](Self::entries) 与
    /// [`subscribe`](Self::subscribe) 同步自定义浮层。
    ///
    /// 若当前没有已挂载宿主，会记录一条 [`OverlayDiagnosticKind::NoHostMounted`] 诊断。
    pub fn mount(&self, kind: OverlayEntryKind, label: impl Into<String>) -> OverlayEntryId {
        let label = label.into();
        let (id, deferred_reg, listeners) = {
            let mut state = self.state.borrow_mut();
            let id = Self::alloc_id(&mut state);
            state.entries.push(OverlayEntry { id, kind, label });
            let deferred_reg = if kind == OverlayEntryKind::Toaster && state.toaster_entry.is_none()
            {
                state.toaster_entry = Some(id);
                Self::sync_host_signals(&mut state)
            } else {
                None
            };
            if state.hosts == 0 {
                Self::push_diagnostic(
                    &mut state,
                    OverlayDiagnosticKind::NoHostMounted,
                    kind.as_str(),
                );
            }
            (id, deferred_reg, Self::snapshot_listeners(&state))
        };
        if let Some(reg) = deferred_reg {
            reg.note_schedule_changed();
        }
        self.notify_listeners(listeners);
        id
    }

    /// 移除一条已登记的 overlay；未知或已移除返回 `false`。
    ///
    /// 若移除的是活动中的 `confirm` 条目，会以 `(false, Imperative, Programmatic)`
    /// 结算其 [`ConfirmAnswer`] 并推进队列中的下一题；若移除的是 `toaster` 条目，
    /// 会清空共享队列中的存活与排队 toast 并同步卸载宿主内的 `ToastHost`。
    pub fn unmount(&self, id: OverlayEntryId) -> bool {
        let (removed, settled_cb, cleared_toast, deferred_reg, listeners) = {
            let mut state = self.state.borrow_mut();
            let before = state.entries.len();
            state.entries.retain(|entry| entry.id != id);
            let removed = state.entries.len() != before;
            let mut settled_cb = None;
            let mut cleared_toast = None;
            let mut needs_sync = false;
            let mut deferred_reg = None;
            if state.toaster_entry == Some(id) {
                state.toaster_entry = None;
                cleared_toast = state.shared_toast.clone();
                needs_sync = true;
            }
            if state
                .active_confirm
                .as_ref()
                .is_some_and(|active| active.entry_id == id)
                && let Some(active) = state.active_confirm.take()
            {
                let outcome = ConfirmOutcome {
                    confirmed: false,
                    reason: ChangeReason::Imperative,
                    source: ChangeSource::Programmatic,
                };
                if active.answer.settle(outcome) {
                    settled_cb = active.request.take_callback().map(|cb| (cb, outcome));
                }
                deferred_reg = Self::promote_next_confirm(&mut state);
                needs_sync = false;
            }
            if needs_sync {
                deferred_reg = Self::sync_host_signals(&mut state);
            }
            let listeners = if removed {
                Self::snapshot_listeners(&state)
            } else {
                Vec::new()
            };
            (removed, settled_cb, cleared_toast, deferred_reg, listeners)
        };
        if let Some(shared) = cleared_toast {
            shared.clear_all();
        }
        if let Some(reg) = deferred_reg {
            reg.note_schedule_changed();
        }
        let callbacks: Vec<_> = settled_cb.into_iter().collect();
        self.finish_confirm_notifications(callbacks, if removed { listeners } else { Vec::new() });
        removed
    }

    /// 当前登记的全部 overlay 条目，按挂载先后排序（最旧在前）。
    pub fn entries(&self) -> Vec<OverlayEntry> {
        self.state.borrow().entries.clone()
    }

    /// 订阅注册表条目增删与宿主附着变化。
    pub fn subscribe(&self, listener: impl Fn() + 'static) -> OverlaySubscription {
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
        OverlaySubscription {
            cancel: Some(Box::new(move || {
                // 先标记失效，即使嵌套重入取消无法获取可变借用也不会继续触发；
                // 并把移除条目带出借用作用域再释放，防止用户析构重入借用冲突。
                active.set(false);
                let removed = if let Some(state) = weak.upgrade()
                    && let Ok(mut state) = state.try_borrow_mut()
                {
                    let mut dropped = Vec::new();
                    let mut idx = 0;
                    while idx < state.listeners.len() {
                        if state.listeners[idx].id == id || !state.listeners[idx].active.get() {
                            dropped.push(state.listeners.swap_remove(idx));
                        } else {
                            idx += 1;
                        }
                    }
                    dropped
                } else {
                    Vec::new()
                };
                drop(removed);
            })),
        }
    }

    /// 附着一个自定义或无头宿主生命周期守卫，返回释放时自动解除附着的守卫。
    ///
    /// 自定义宿主经 [`entries`](Self::entries)、[`subscribe`](Self::subscribe)、
    /// [`active_confirm`](Self::active_confirm)、[`settle_confirm`](Self::settle_confirm) 与
    /// [`unmount`](Self::unmount) 驱动并结算自身浮层（包括串行 `confirm`）；内建
    /// `<AlertDialog>` 与 `<ToastHost>` 渲染由挂载 [`OverlayHost`](super::OverlayHost) 提供
    /// （仅持有本守卫而未挂载 `<OverlayHost>` 时调用 [`toast`](Self::toast) 会记录
    /// [`OverlayDiagnosticKind::NoHostMounted`] 并返回 `None`）。
    ///
    /// 当最后一个宿主解除附着且存在未完成的 `confirm` 时，会记录
    /// [`OverlayDiagnosticKind::HostUnmountedDuringConfirm`] 并将活动与排队中的
    /// 全部确认请求按 `confirmed: false, reason: ChangeReason::Unmount` 结算。
    pub fn attach_host(&self) -> OverlayHostGuard {
        let listeners = {
            let mut state = self.state.borrow_mut();
            state.hosts += 1;
            Self::snapshot_listeners(&state)
        };
        // 若监听器 panic，守卫不会返回给调用方；栈展开时复用最后一个宿主卸载语义：
        // 记录 `HostUnmountedDuringConfirm`、结算全部待确认项并在借用外逐一运行回调（隔离二次 panic）。
        struct AttachHostRollback {
            registry: OverlayRegistry,
            armed: bool,
        }
        impl Drop for AttachHostRollback {
            fn drop(&mut self) {
                if !self.armed {
                    return;
                }
                let (settled_callbacks, stopped, listeners) =
                    if let Ok(mut state) = self.registry.state.try_borrow_mut() {
                        state.hosts = state.hosts.saturating_sub(1);
                        let (callbacks, stopped) = if state.hosts == 0 {
                            OverlayRegistry::teardown_last_host_state(&mut state)
                        } else {
                            (Vec::new(), None)
                        };
                        (
                            callbacks,
                            stopped,
                            OverlayRegistry::snapshot_listeners(&state),
                        )
                    } else {
                        (Vec::new(), None, Vec::new())
                    };
                if let Some(shared) = stopped {
                    shared.stop_and_detach();
                }
                self.registry
                    .finish_confirm_notifications(settled_callbacks, listeners);
            }
        }
        let mut rollback = AttachHostRollback {
            registry: self.clone(),
            armed: true,
        };
        self.invoke_listeners(listeners);
        rollback.armed = false;
        let registry = self.clone();
        OverlayHostGuard {
            release: Some(Box::new(move || {
                registry.detach_host_one();
            })),
        }
    }

    /// 当前是否有至少一个已附着的宿主（`<OverlayHost>` 或自定义宿主守卫）。
    pub fn has_host(&self) -> bool {
        self.state.borrow().hosts > 0
    }

    /// 查看当前记录的全部诊断（不清空）。
    pub fn diagnostics(&self) -> Vec<OverlayDiagnostic> {
        self.state.borrow().diagnostics.iter().cloned().collect()
    }

    /// 取走并清空记录的全部诊断。
    pub fn take_diagnostics(&self) -> Vec<OverlayDiagnostic> {
        self.state.borrow_mut().diagnostics.drain(..).collect()
    }

    /// 代码打开一条确认提问；返回该次提问专属的 [`ConfirmAnswer`]。
    ///
    /// - 严格 FIFO 串行：前一题回答并卸载后才挂载下一题，答案绝不串扰。
    /// - 若当前没有已挂载宿主，记录 [`OverlayDiagnosticKind::NoHostMounted`] 并
    ///   立即以 `confirmed: false, reason: ChangeReason::Imperative` 结算。
    pub fn confirm(&self, request: ConfirmRequest) -> ConfirmAnswer {
        let answer = ConfirmAnswer::pending();
        let (immediate_cb, deferred_reg, listeners) = {
            let mut state = self.state.borrow_mut();
            if state.hosts == 0 {
                Self::push_diagnostic(
                    &mut state,
                    OverlayDiagnosticKind::NoHostMounted,
                    OverlayEntryKind::Confirm.as_str(),
                );
                let outcome = ConfirmOutcome {
                    confirmed: false,
                    reason: ChangeReason::Imperative,
                    source: ChangeSource::Programmatic,
                };
                answer.settle(outcome);
                (
                    request.take_callback().map(|cb| (cb, outcome)),
                    None,
                    Vec::new(),
                )
            } else if !request.is_valid() {
                // 标题、说明或按钮文案为空会被 AlertDialog 拒绝挂载；提前结算避免卡死 FIFO 队列。
                let outcome = ConfirmOutcome {
                    confirmed: false,
                    reason: ChangeReason::Imperative,
                    source: ChangeSource::Programmatic,
                };
                answer.settle(outcome);
                (
                    request.take_callback().map(|cb| (cb, outcome)),
                    None,
                    Vec::new(),
                )
            } else {
                state.confirm_queue.push_back(QueuedConfirm {
                    request,
                    answer: answer.clone(),
                });
                let (deferred_reg, listeners) = if state.active_confirm.is_none() {
                    let reg = Self::promote_next_confirm(&mut state);
                    (reg, Self::snapshot_listeners(&state))
                } else {
                    (None, Vec::new())
                };
                (None, deferred_reg, listeners)
            }
        };
        if let Some(reg) = deferred_reg {
            reg.note_schedule_changed();
        }
        let callbacks: Vec<_> = immediate_cb.into_iter().collect();
        self.finish_confirm_notifications(callbacks, listeners);
        answer
    }

    /// 查看当前处于活动态的确认条目与其只读请求快照（标题、说明与按钮选项）。
    ///
    /// 供自定义或无头宿主读取当前待回答的提问内容，并经 [`settle_confirm`](Self::settle_confirm)
    /// 结算。返回的快照不持有 `on_settled` 回调所有权。
    pub fn active_confirm(&self) -> Option<(OverlayEntryId, ConfirmRequest)> {
        let state = self.state.borrow();
        let active = state.active_confirm.as_ref()?;
        Some((
            active.entry_id,
            ConfirmRequest {
                title: active.request.title.clone(),
                message: active.request.message.clone(),
                options: active.request.options.clone(),
                on_settled: None,
            },
        ))
    }

    /// 结算当前处于活动态的确认条目并推进队列中的下一题。
    ///
    /// 供自定义或无头宿主在用户确认/取消后结算提问；`id` 与当前活动确认不匹配时返回 `false`。
    pub fn settle_confirm(&self, id: OverlayEntryId, outcome: ConfirmOutcome) -> bool {
        self.settle_active_confirm(id, outcome.confirmed, outcome.reason, outcome.source)
    }

    /// 代码打开一条 toast 通知；首次使用时懒挂载 `"toaster"` 条目到宿主。
    ///
    /// 若当前没有已挂载的 `<OverlayHost>`（含仅持无头 [`attach_host`](Self::attach_host) 守卫的情况），
    /// 记录 [`OverlayDiagnosticKind::NoHostMounted`] 并返回 `None`。
    pub fn toast(&self, request: ToastRequest) -> Option<ToastId> {
        let (shared, mounted_now, toaster_id, pre_deferred_reg, listeners) = {
            let mut state = self.state.borrow_mut();
            // 仅当存在至少一个存活的内建 `<OverlayHost>` 绑定时才接受 toast；
            // 即使仍持有无头 `attach_host()` 守卫，只要已无 `<OverlayHost>` 就必须报告 `NoHostMounted`。
            let Some(shared) = (!state.host_bindings.is_empty())
                .then(|| state.shared_toast.clone())
                .flatten()
            else {
                Self::push_diagnostic(
                    &mut state,
                    OverlayDiagnosticKind::NoHostMounted,
                    OverlayEntryKind::Toaster.as_str(),
                );
                return None;
            };
            let pre_deferred_reg = if state.handoff_pending {
                Self::sync_host_signals(&mut state)
            } else {
                None
            };
            let mut mounted_now = false;
            let mut toaster_id = state.toaster_entry;
            if toaster_id.is_none() {
                let id = Self::alloc_id(&mut state);
                state.entries.push(OverlayEntry {
                    id,
                    kind: OverlayEntryKind::Toaster,
                    label: String::from("Toaster"),
                });
                state.toaster_entry = Some(id);
                toaster_id = Some(id);
                mounted_now = true;
            }
            let listeners = if mounted_now {
                Self::snapshot_listeners(&state)
            } else {
                Vec::new()
            };
            (shared, mounted_now, toaster_id, pre_deferred_reg, listeners)
        };
        if let Some(reg) = pre_deferred_reg {
            reg.note_schedule_changed();
        }
        // 先入队当前 toast，再同步宿主信号并通知懒挂载订阅者：若订阅者重入调用 `toast(B)`，
        // 保证外层 `toast(A)` 始终排在 `B` 之前；若 `request` 无效返回 `None`，回滚懒挂载条目。
        let pushed = shared.push(request);
        if pushed.is_none() {
            if mounted_now && let Some(id) = toaster_id {
                let mut state = self.state.borrow_mut();
                if state.toaster_entry == Some(id) {
                    state.toaster_entry = None;
                }
                state.entries.retain(|entry| entry.id != id);
            }
            return None;
        }
        let post_deferred_reg = {
            let mut state = self.state.borrow_mut();
            if mounted_now {
                Self::sync_host_signals(&mut state)
            } else if state.defer_signal_sync.get() > 0 {
                Self::mark_primary_handoff_if_ready(&mut state)
            } else {
                None
            }
        };
        if let Some(reg) = post_deferred_reg {
            reg.note_schedule_changed();
        }
        if !listeners.is_empty() {
            self.notify_listeners(listeners);
        }
        pushed
    }

    /// 关闭内建 `ToastHost` 中的一条 toast（含 `<OverlayHost>` 附着回调暂存期内的有效 ID）。
    pub fn dismiss_toast(&self, id: ToastId) {
        let shared = self.state.borrow().shared_toast.clone();
        if let Some(shared) = shared {
            shared.dismiss(id);
            let deferred_reg = {
                let mut state = self.state.borrow_mut();
                if state.defer_signal_sync.get() > 0 {
                    Self::mark_primary_handoff_if_ready(&mut state)
                } else {
                    None
                }
            };
            if let Some(reg) = deferred_reg {
                reg.note_schedule_changed();
            }
        }
    }

    /// 取回当前主宿主绑定的内建 [`ToastQueue`]；尚未挂载宿主时返回 `None`。
    pub fn toast_queue(&self) -> Option<ToastQueue> {
        let state = self.state.borrow();
        let ready = state
            .host_bindings
            .first()
            .is_some_and(|(_, binding)| matches!(binding.stage, HostStage::Ready(_)));
        if !ready {
            return None;
        }
        state
            .shared_toast
            .as_ref()
            .map(SharedToastCore::queue_handle)
    }

    pub(crate) fn allocate_host_token(&self) -> u64 {
        let mut state = self.state.borrow_mut();
        let token = state.next_host_token;
        state.next_host_token = token.wrapping_add(1).max(1);
        token
    }

    /// 原子登记正在挂载的 `<OverlayHost>`（含共享 toast 核心与 `hosts += 1`）并拍下附着监听器快照。
    ///
    /// 调用方须先向 runtime 登记 `on_cleanup` 再调用 [`notify_host_attached`](Self::notify_host_attached)，
    /// 保证监听器重入调用 `confirm()` / `toast()` / `dismiss_toast()` 或失败回滚时均不丢条目、不泄漏宿主计数。
    pub(crate) fn begin_host_mount(
        &self,
        token: u64,
        clock: RuntimeClock,
        deadline: DeadlineRegistration,
    ) -> MountResult<(SharedToastCore, ListenerSnapshot)> {
        let mut state = self.state.borrow_mut();
        let runtime_id = clock.runtime_id();
        if let Some(bound_runtime_id) = state.shared_toast_runtime_id
            && bound_runtime_id != runtime_id
        {
            return Err(zenui_runtime::MountError::Component(
                "OverlayHost: shared OverlayRegistry cannot mount across different runtimes",
            ));
        }
        let shared = match &state.shared_toast {
            Some(existing) => existing.clone(),
            None => {
                let created = SharedToastCore::new(
                    clock,
                    state.toast_options,
                    Rc::clone(&state.defer_signal_sync),
                    Rc::clone(&state.deferred_toast_dirty),
                )?;
                state.shared_toast = Some(created.clone());
                state.shared_toast_runtime_id = Some(runtime_id);
                created
            }
        };
        state.hosts += 1;
        state.host_bindings.push((
            token,
            HostBinding {
                stage: HostStage::Mounting,
                deadline: Some(deadline),
            },
        ));
        let listeners = Self::snapshot_listeners(&state);
        Ok((shared, listeners))
    }

    pub(crate) fn notify_host_attached(&self, listeners: ListenerSnapshot) {
        // 附着通知执行在 Setup/Binding 阶段：若已有主宿主处于 Ready，期间回调写入的
        // overlay/toast 必须推迟到主宿主截止来源在合法 Event turn 同步，防止写信号故障。
        let _defer = DeferSignalSyncGuard::enter(self);
        self.notify_listeners(listeners);
    }

    pub(crate) fn initial_slot_flags_for(&self, token: u64) -> (bool, bool, bool, bool) {
        let state = self.state.borrow();
        // 只有当前排在首位的宿主渲染活动条目；备用宿主初始化为全关，避免同时渲染两份对话框。
        let is_primary = state
            .host_bindings
            .first()
            .is_some_and(|(id, _)| *id == token);
        if !is_primary {
            return (false, false, false, false);
        }
        let toaster = state.toaster_entry.is_some();
        let (a, b) = match &state.active_confirm {
            Some(active) if active.slot_even => (true, false),
            Some(_) => (false, true),
            None => (false, false),
        };
        (true, toaster, a, b)
    }

    pub(crate) fn finish_host_mount(&self, token: u64, slots: HostSlots) {
        let mut state = self.state.borrow_mut();
        let is_primary = state
            .host_bindings
            .first()
            .is_some_and(|(id, _)| *id == token);
        if is_primary {
            if let Some(shared) = &state.shared_toast {
                shared.attach_signals(&slots.toast_signals, false);
            }
            state.handoff_pending = false;
        }
        if let Some((_, binding)) = state.host_bindings.iter_mut().find(|(id, _)| *id == token) {
            binding.stage = HostStage::Ready(slots);
        }
    }

    /// `<OverlayHost>` 卸载清理入口（按 `token` 幂等）：不在 `on_cleanup`（`disposing > 0`）中
    /// 调用 `Signal::set`，而是解绑旧主宿主 signal 并标记交接待同步，唤醒备用宿主的零延迟截止来源。
    pub(crate) fn unmount_host(&self, token: u64) {
        let (removed_binding, handoff_reg, stopped_toast) = {
            let mut state = self.state.borrow_mut();
            let Some(index) = state.host_bindings.iter().position(|(id, _)| *id == token) else {
                // 同一令牌已卸载过：保持严格幂等，绝不二次扣减其它存活宿主的计数。
                return;
            };
            let was_primary = index == 0;
            let removed = state.host_bindings.remove(index);
            let mut stopped_toast = None;
            let reg = if was_primary {
                if let Some(shared) = &state.shared_toast {
                    shared.detach_signals();
                }
                if !state.host_bindings.is_empty() {
                    state.handoff_pending = true;
                    state
                        .host_bindings
                        .first()
                        .and_then(|(_, binding)| binding.deadline.clone())
                } else {
                    state.handoff_pending = false;
                    // 最后一个内建 `<OverlayHost>` 已卸载：即使仍持有无头 `attach_host()` 守卫，
                    // 也立即清理 `"Toaster"` 条目并停止/解绑 `SharedToastCore`，避免残留僵尸队列或跨 Runtime 复用旧时钟。
                    if let Some(toaster_id) = state.toaster_entry.take() {
                        state.entries.retain(|entry| entry.id != toaster_id);
                    }
                    stopped_toast = state.shared_toast.take();
                    state.shared_toast_runtime_id = None;
                    None
                }
            } else {
                None
            };
            (removed, reg, stopped_toast)
        };
        drop(removed_binding);
        if let Some(shared) = stopped_toast {
            shared.stop_and_detach();
        }
        if let Some(reg) = handoff_reg {
            reg.note_schedule_changed();
        }
        // 仍在 `on_cleanup`（`disposing > 0`）阶段：延迟期间卸载回调对备用宿主的任何信号同步，
        // 确保 `handoff_pending` 不会被拒绝的写信号清零，留给备用宿主截止来源统一落盘。
        let _defer = DeferSignalSyncGuard::enter(self);
        self.detach_host_one();
    }

    fn needs_handoff_sync(&self, token: u64) -> bool {
        let state = self.state.borrow();
        state.handoff_pending
            && state.host_bindings.first().is_some_and(|(id, binding)| {
                *id == token && matches!(binding.stage, HostStage::Ready(_))
            })
    }

    fn flush_handoff_sync(&self, token: u64) {
        let deferred_reg = {
            let mut state = self.state.borrow_mut();
            if !state.handoff_pending {
                return;
            }
            let is_primary = state
                .host_bindings
                .first()
                .is_some_and(|(id, _)| *id == token);
            if is_primary {
                Self::sync_host_signals(&mut state)
            } else {
                None
            }
        };
        if let Some(reg) = deferred_reg {
            reg.note_schedule_changed();
        }
    }

    pub(crate) fn active_confirm_for_slot(&self, even_slot: bool) -> Option<ActiveConfirm> {
        let state = self.state.borrow();
        let active = state.active_confirm.as_ref()?;
        (active.slot_even == even_slot).then(|| active.clone())
    }

    /// 确认槽位挂载意外失败时结算并推进下一题；运行在挂载期，因此延迟信号同步到下一合法 turn。
    pub(crate) fn fail_active_confirm_mount(&self, entry_id: OverlayEntryId) {
        let _defer = DeferSignalSyncGuard::enter(self);
        self.settle_active_confirm(
            entry_id,
            false,
            ChangeReason::Imperative,
            ChangeSource::Programmatic,
        );
    }

    pub(crate) fn settle_active_confirm(
        &self,
        entry_id: OverlayEntryId,
        confirmed: bool,
        reason: ChangeReason,
        source: ChangeSource,
    ) -> bool {
        let (callback, outcome, deferred_reg, listeners) = {
            let mut state = self.state.borrow_mut();
            let matches = state
                .active_confirm
                .as_ref()
                .is_some_and(|active| active.entry_id == entry_id);
            if !matches {
                return false;
            }
            let Some(active) = state.active_confirm.take() else {
                return false;
            };
            state.entries.retain(|entry| entry.id != entry_id);
            let outcome = ConfirmOutcome {
                confirmed,
                reason,
                source,
            };
            let settled = active.answer.settle(outcome);
            let callback = if settled {
                active.request.take_callback()
            } else {
                None
            };
            let deferred_reg = Self::promote_next_confirm(&mut state);
            (
                callback,
                outcome,
                deferred_reg,
                Self::snapshot_listeners(&state),
            )
        };
        if let Some(reg) = deferred_reg {
            reg.note_schedule_changed();
        }
        let callbacks: Vec<_> = callback.map(|cb| (cb, outcome)).into_iter().collect();
        self.finish_confirm_notifications(callbacks, listeners);
        true
    }

    fn teardown_last_host_state(
        state: &mut RegistryState,
    ) -> (
        Vec<(ConfirmSettledCallback, ConfirmOutcome)>,
        Option<SharedToastCore>,
    ) {
        let mut callbacks = Vec::new();
        let mut had_pending = false;
        let outcome = ConfirmOutcome {
            confirmed: false,
            reason: ChangeReason::Unmount,
            source: ChangeSource::Programmatic,
        };
        if let Some(active) = state.active_confirm.take() {
            had_pending = true;
            state.entries.retain(|entry| entry.id != active.entry_id);
            if active.answer.settle(outcome)
                && let Some(cb) = active.request.take_callback()
            {
                callbacks.push((cb, outcome));
            }
        }
        while let Some(queued) = state.confirm_queue.pop_front() {
            had_pending = true;
            if queued.answer.settle(outcome)
                && let Some(cb) = queued.request.take_callback()
            {
                callbacks.push((cb, outcome));
            }
        }
        if had_pending {
            Self::push_diagnostic(
                state,
                OverlayDiagnosticKind::HostUnmountedDuringConfirm,
                OverlayEntryKind::Confirm.as_str(),
            );
        }
        if let Some(toaster_id) = state.toaster_entry.take() {
            state.entries.retain(|entry| entry.id != toaster_id);
        }
        let stopped_toast = state.shared_toast.take();
        state.shared_toast_runtime_id = None;
        (callbacks, stopped_toast)
    }

    fn invoke_confirm_callbacks_catching(
        callbacks: Vec<(ConfirmSettledCallback, ConfirmOutcome)>,
    ) -> Option<Box<dyn std::any::Any + Send>> {
        let mut first_panic = None;
        for (cb, outcome) in callbacks {
            if let Err(payload) =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                    cb(outcome);
                }))
                && first_panic.is_none()
            {
                first_panic = Some(payload);
            }
        }
        first_panic
    }

    /// 逐一执行快照中的监听器并隔离单条 panic，确保其余监听器仍能收到状态变更通知。
    fn invoke_listeners_catching(
        &self,
        listeners: ListenerSnapshot,
    ) -> Option<Box<dyn std::any::Any + Send>> {
        let mut first_panic = None;
        for (id, active, listener) in listeners {
            if !active.get() {
                continue;
            }
            let alive = self
                .state
                .borrow()
                .listeners
                .iter()
                .any(|entry| entry.id == id && entry.active.get());
            if alive
                && let Err(payload) =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                        listener();
                    }))
                && first_panic.is_none()
            {
                first_panic = Some(payload);
            }
        }
        first_panic
    }

    /// 逐条隔离通知全部监听器；非栈展开上下文下在全部执行完毕后恢复首个 panic。
    fn notify_listeners(&self, listeners: ListenerSnapshot) {
        if let Some(payload) = self.invoke_listeners_catching(listeners)
            && !std::thread::panicking()
        {
            std::panic::resume_unwind(payload);
        }
    }

    /// 先逐条隔离执行确认回调，再逐条隔离通知全部监听器，最后在非栈展开时恢复首个 panic。
    fn finish_confirm_notifications(
        &self,
        callbacks: Vec<(ConfirmSettledCallback, ConfirmOutcome)>,
        listeners: ListenerSnapshot,
    ) {
        let first_panic = Self::invoke_confirm_callbacks_catching(callbacks);
        let listener_panic = self.invoke_listeners_catching(listeners);
        if let Some(payload) = first_panic.or(listener_panic)
            && !std::thread::panicking()
        {
            std::panic::resume_unwind(payload);
        }
    }

    fn detach_host_one(&self) {
        let (settled_callbacks, stopped_toast, listeners) = {
            let mut state = self.state.borrow_mut();
            state.hosts = state.hosts.saturating_sub(1);
            let (callbacks, stopped_toast) = if state.hosts == 0 {
                Self::teardown_last_host_state(&mut state)
            } else {
                (Vec::new(), None)
            };
            (callbacks, stopped_toast, Self::snapshot_listeners(&state))
        };
        if let Some(shared) = stopped_toast {
            shared.stop_and_detach();
        }
        self.finish_confirm_notifications(settled_callbacks, listeners);
    }

    fn promote_next_confirm(state: &mut RegistryState) -> Option<DeadlineRegistration> {
        if let Some(next) = state.confirm_queue.pop_front() {
            let entry_id = Self::alloc_id(state);
            // 独立的双槽交替位，与 toast/custom 条目的全局 ID 彻底解耦，确保连续两题
            // 始终落到相反槽位，绝不因中间分配了其他条目 ID 而同槽撞车。
            let slot_even = state.next_confirm_slot_even;
            state.next_confirm_slot_even = !state.next_confirm_slot_even;
            state.entries.push(OverlayEntry {
                id: entry_id,
                kind: OverlayEntryKind::Confirm,
                label: next.request.title.clone(),
            });
            state.active_confirm = Some(ActiveConfirm {
                entry_id,
                slot_even,
                request: next.request,
                answer: next.answer,
                confirmed_flag: Rc::new(Cell::new(false)),
            });
        }
        Self::sync_host_signals(state)
    }

    fn mark_primary_handoff_if_ready(state: &mut RegistryState) -> Option<DeadlineRegistration> {
        let (_, binding) = state.host_bindings.first()?;
        if !matches!(binding.stage, HostStage::Ready(_)) {
            return None;
        }
        state.handoff_pending = true;
        binding.deadline.clone()
    }

    fn sync_host_signals(state: &mut RegistryState) -> Option<DeadlineRegistration> {
        if state.defer_signal_sync.get() > 0 {
            return Self::mark_primary_handoff_if_ready(state);
        }
        let Some((_, binding)) = state.host_bindings.first() else {
            state.handoff_pending = false;
            return None;
        };
        let HostStage::Ready(slots) = &binding.stage else {
            return None;
        };
        if state.handoff_pending
            && let Some(shared) = &state.shared_toast
        {
            shared.attach_signals(&slots.toast_signals, true);
        }
        let toaster_on = state.toaster_entry.is_some();
        if slots.toaster_mounted.get() != toaster_on {
            slots.toaster_mounted.set(toaster_on);
        }
        let (a_on, b_on) = match &state.active_confirm {
            Some(active) if active.slot_even => (true, false),
            Some(_) => (false, true),
            None => (false, false),
        };
        if slots.slot_a_open.get() != a_on {
            slots.slot_a_open.set(a_on);
        }
        if slots.slot_b_open.get() != b_on {
            slots.slot_b_open.set(b_on);
        }
        state.handoff_pending = false;
        None
    }

    fn alloc_id(state: &mut RegistryState) -> OverlayEntryId {
        let id = OverlayEntryId(state.next_id);
        state.next_id = state.next_id.wrapping_add(1).max(1);
        id
    }

    fn push_diagnostic(
        state: &mut RegistryState,
        kind: OverlayDiagnosticKind,
        entry_kind: &'static str,
    ) {
        if state.diagnostics.len() >= MAX_DIAGNOSTICS {
            state.diagnostics.pop_front();
        }
        state
            .diagnostics
            .push_back(OverlayDiagnostic { kind, entry_kind });
    }

    fn snapshot_listeners(state: &RegistryState) -> ListenerSnapshot {
        state
            .listeners
            .iter()
            .filter(|entry| entry.active.get())
            .map(|entry| {
                (
                    entry.id,
                    Rc::clone(&entry.active),
                    Rc::clone(&entry.listener),
                )
            })
            .collect()
    }

    fn invoke_listeners(&self, listeners: ListenerSnapshot) {
        for (id, active, listener) in listeners {
            if !active.get() {
                continue;
            }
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use zenui_runtime::{FakeClock, Runtime, mount_cx};

    #[test]
    fn unmount_host_is_strictly_idempotent_and_preserves_live_primary_host() {
        let registry = OverlayRegistry::new();
        let token1_slot = Rc::new(Cell::new(0u64));
        let token2_slot = Rc::new(Cell::new(0u64));
        let mut rt = Runtime::with_clock(FakeClock::new());
        rt.mount({
            let reg = registry.clone();
            let t1_slot = Rc::clone(&token1_slot);
            let t2_slot = Rc::clone(&token2_slot);
            move || {
                let cx = mount_cx()?;
                let clock = cx.clock()?;
                let t1 = reg.allocate_host_token();
                let d1 =
                    cx.register_deadline_source(OverlayHostDeadlineSource::new(reg.clone(), t1))?;
                let _ = reg.begin_host_mount(t1, clock.clone(), d1)?;
                t1_slot.set(t1);

                let t2 = reg.allocate_host_token();
                let d2 =
                    cx.register_deadline_source(OverlayHostDeadlineSource::new(reg.clone(), t2))?;
                let _ = reg.begin_host_mount(t2, clock, d2)?;
                t2_slot.set(t2);
                Ok(zenui_runtime::MountPlan::new(Vec::new()))
            }
        })
        .expect("mount two staged hosts");

        let answer = registry.confirm(ConfirmRequest::new("Keep alive?", "Primary stays open"));
        assert!(registry.has_host());
        assert!(!answer.is_settled());

        // 对同一失败次宿主令牌连续调用两次 `unmount_host`（模拟手动回滚 + runtime owner cleanup）：
        // 第二次必须静默幂等，不得把存活主宿主的计数扣成 0 或强制结算活动 confirm。
        let token2 = token2_slot.get();
        registry.unmount_host(token2);
        registry.unmount_host(token2);

        assert!(registry.has_host());
        assert!(!answer.is_settled());
        assert!(registry.take_diagnostics().is_empty());

        registry.unmount_host(token1_slot.get());
        assert!(!registry.has_host());
        assert!(answer.is_settled());
    }
}
