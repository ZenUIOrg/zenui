//! toast 队列控制器：C09 队列/计时行为与固定 lane 的组件状态。
//!
//! 每条可见 toast 占用一个固定 lane，lane 在 toast 生命周期内不移动；关闭
//! 后的空 lane 由下一条晋升 toast 接管。这样存活 toast 的 live region 节点
//! 身份保持不变，关闭与新建不会让同一段文本被重复播报。
//!
//! 时间只经 runtime 注入时钟：控制器的事件读数与计时器截止共用同一来源，
//! 到期由 [`zenui_runtime::Runtime::dispatch_tick`] 结算；应用不再调用
//! `advance`，也不需要给 Toast 补 Tick。托管来源在 `ToastHost` 挂载时登记，
//! 悬停/焦点暂停只改变计时器集合，并推进调度修订号。

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::{Rc, Weak};
use std::time::Duration;

use zenui_behavior::kernel::{
    BehaviorHost, BehaviorKey, ChangeOptions, ChangeReason, ChangeSource, Command, Controller,
    ControllerDiagnostic, ControllerSubscription, ControllerToken, RuntimeClock, TimerTicket,
    resolve_source,
};
use zenui_behavior::toast::{
    ToastBehavior, ToastConfig, ToastEvent, ToastId, ToastPhase, ToastPoliteness, ToastState,
};
use zenui_runtime::{
    DeadlineRegistration, DeadlineSource, DeadlineSourceError, Memo, MountCx, MountResult,
    PreparedDeadlines, Read, Signal, mount_cx,
};

use super::options::{ToastAction, ToastOptions, ToastRequest, ToastVariant};

/// 队列内部的命令目标；与 `ToastId` 一一对应，但入队前就要有句柄。
pub(crate) type ToastKey = u64;

/// 一个 lane 的显示快照。
///
/// 快照只包含可呈现数据；动作处理器与超时等队列策略留在控制器内部。存储
/// 在 lane 的 `Signal` 里，同一条 toast 的文本更新（同键替换）走值更新，
/// 不重建节点。
#[derive(Clone, Debug, PartialEq)]
pub struct ToastSlot {
    id: ToastId,
    title: String,
    description: Option<String>,
    variant: ToastVariant,
    politeness: ToastPoliteness,
    action_label: Option<String>,
}

impl ToastSlot {
    /// toast 标识；关闭与动作使用它。
    pub const fn id(&self) -> ToastId {
        self.id
    }

    /// 标题。
    pub fn title(&self) -> &str {
        &self.title
    }

    /// 描述。
    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    /// 状态变体。
    pub const fn variant(&self) -> ToastVariant {
        self.variant
    }

    /// 实时区域礼貌级别；`status` 或 `alert`。
    pub const fn politeness(&self) -> ToastPoliteness {
        self.politeness
    }

    /// 动作按钮文本；没有动作时为 `None`。
    pub fn action_label(&self) -> Option<&str> {
        self.action_label.as_deref()
    }
}

/// 一条 toast 最近一次离开可见的记录。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ToastClosed {
    id: ToastId,
    reason: ChangeReason,
    source: ChangeSource,
}

impl ToastClosed {
    /// 关闭的 toast。
    pub const fn id(self) -> ToastId {
        self.id
    }

    /// 关闭原因；`Timeout`、`Overflow`、`Imperative`、`ClosePress` 或窗口
    /// 生命周期原因。
    pub const fn reason(self) -> ChangeReason {
        self.reason
    }

    /// 触发这次关闭的来源（鼠标、触摸、键盘、程序化或代理）。
    pub const fn source(self) -> ChangeSource {
        self.source
    }
}

/// 未取走的关闭记录保留上限；诊断不随会话长度无界增长。
const RETAINED_CLOSES: usize = 64;

/// 队列与组件共享的 toast 控制器。
///
/// 在挂载期（组件 setup 或窗口 factory）创建；`Clone` 共享同一份队列。
/// 一个队列只应挂载一个 `ToastHost`：每个 lane 是一个实时区域，重复挂载
/// 会重复公告。绑定生命周期由行为内核 [`Controller`] 管理：owner 卸载时
/// 自动解绑，卸载后的写入调用无副作用并记录诊断，只读查询不告警。
pub struct ToastQueue {
    controller: Controller<RefCell<ToastCore>>,
}

struct ToastCore {
    host: BehaviorHost<Command<ToastKey>, RuntimeClock>,
    key: BehaviorKey<ToastBehavior<ToastKey>>,
    options: ToastOptions,
    lanes: Vec<Signal<Option<ToastSlot>>>,
    any_visible: Option<Memo<bool>>,
    contents: HashMap<ToastKey, ToastContent>,
    actions: HashMap<ToastKey, ToastAction>,
    next_key: ToastKey,
    closed: Vec<ToastClosed>,
    /// 最近一次 `ToastHost` 挂载登记的来源；卸载后旧代际是无操作。
    registration: Option<DeadlineRegistration>,
    /// 非 `Event`/`Delivery` 阶段（如 `OverlayHost` 挂载附着或 `on_cleanup` 卸载回调）
    /// 暂停写入 lane `Signal`，仅记录需要后续刷新的脏标记，避免触发 runtime 写信号故障。
    defer_signal_sync: Rc<Cell<usize>>,
    deferred_toast_dirty: Rc<Cell<bool>>,
}

/// `ToastHost` 挂载时登记的截止来源。
///
/// 来源只持队列的弱引用：队列可以比宿主活得久，但登记寿命属于宿主 owner。
/// 队列在 BehaviorHost 里保存计时器；`prepare` 冻结计时器身份，执行时逐项
/// 重验，暂停/恢复/替换都表现为冻结项 stale 或新的下一截止。
struct ToastDeadlineSource {
    core: Weak<RefCell<ToastCore>>,
    controller: Controller<RefCell<ToastCore>>,
    frozen: VecDeque<TimerTicket>,
}

impl DeadlineSource for ToastDeadlineSource {
    fn next_timeout(&mut self) -> Result<Option<Duration>, DeadlineSourceError> {
        let Some(core) = self.core.upgrade() else {
            return Err(DeadlineSourceError::Stopped);
        };
        let core = core.try_borrow().map_err(|_| {
            DeadlineSourceError::failed("query toast timers", "the toast queue is already borrowed")
        })?;
        Ok(core.host.next_timeout())
    }

    fn prepare(&mut self) -> Result<Option<PreparedDeadlines>, DeadlineSourceError> {
        self.frozen.clear();
        let Some(core) = self.core.upgrade() else {
            return Err(DeadlineSourceError::Stopped);
        };
        let core = core.try_borrow().map_err(|_| {
            DeadlineSourceError::failed(
                "prepare toast timers",
                "the toast queue is already borrowed",
            )
        })?;
        let tickets = core.host.due_timers().map_err(|_| {
            DeadlineSourceError::failed("prepare toast timers", "the behavior host is stopped")
        })?;
        let due = u32::try_from(tickets.len()).map_err(|_| {
            DeadlineSourceError::failed("prepare toast timers", "too many due timers")
        })?;
        if due == 0 {
            return Ok(None);
        }
        self.frozen.extend(tickets);
        Ok(Some(PreparedDeadlines::new(due)))
    }

    fn execute_next(&mut self) -> Result<bool, DeadlineSourceError> {
        let Some(ticket) = self.frozen.pop_front() else {
            return Ok(false);
        };
        let Some(core) = self.core.upgrade() else {
            return Err(DeadlineSourceError::Stopped);
        };
        let changed = {
            let mut core = core.try_borrow_mut().map_err(|_| {
                DeadlineSourceError::failed(
                    "execute toast timer",
                    "the toast queue is already borrowed",
                )
            })?;
            core.fire_timer(ticket)?
        };
        if changed {
            self.controller.notify();
        }
        Ok(!self.frozen.is_empty())
    }
}

#[derive(Clone, Debug)]
struct ToastContent {
    title: String,
    description: Option<String>,
    variant: ToastVariant,
    politeness: ToastPoliteness,
    action_label: Option<String>,
}

/// 单个 `<OverlayHost>` 拥有的 lane signal 与可见性 memo，由该宿主自身 owner 托管寿命。
#[allow(dead_code)]
#[derive(Clone)]
pub(crate) struct ToastHostSignals {
    lanes: Vec<Signal<Option<ToastSlot>>>,
    any_visible: Memo<bool>,
}

/// 跨 `<OverlayHost>` 共享的 toast 队列核心：挂载暂存期即可安全入队/关闭并记录关闭历史，
/// 主宿主卸载交接给备用宿主时保留全部存活 toast、`ToastId`、剩余计时、动作与关闭记录。
#[allow(dead_code)]
#[derive(Clone)]
pub(crate) struct SharedToastCore {
    core: Rc<RefCell<ToastCore>>,
    controller: Controller<RefCell<ToastCore>>,
    token: ControllerToken,
}

#[allow(dead_code)]
impl SharedToastCore {
    pub(crate) fn new(
        clock: RuntimeClock,
        options: ToastOptions,
        defer_signal_sync: Rc<Cell<usize>>,
        deferred_toast_dirty: Rc<Cell<bool>>,
    ) -> MountResult<Self> {
        let mut host = BehaviorHost::new(clock);
        let key = host
            .start(ToastBehavior::new(options.queue_config()))
            .map_err(|_| zenui_runtime::MountError::Component("ToastHost"))?;
        let core = Rc::new(RefCell::new(ToastCore {
            host,
            key,
            options,
            lanes: Vec::new(),
            any_visible: None,
            contents: HashMap::new(),
            actions: HashMap::new(),
            next_key: 1,
            closed: Vec::new(),
            registration: None,
            defer_signal_sync,
            deferred_toast_dirty,
        }));
        let controller = Controller::new("ToastQueue");
        let token = controller.attach(&core);
        Ok(Self {
            core,
            controller,
            token,
        })
    }

    pub(crate) fn queue_handle(&self) -> ToastQueue {
        ToastQueue {
            controller: self.controller.clone(),
        }
    }

    pub(crate) fn push(&self, request: ToastRequest) -> Option<ToastId> {
        let pushed = self.core.try_borrow_mut().ok()?.push(request);
        if pushed.is_some() {
            self.controller.notify();
        }
        pushed
    }

    pub(crate) fn dismiss(&self, id: ToastId) {
        let changed = self
            .core
            .try_borrow_mut()
            .is_ok_and(|mut core| core.dismiss(id, ChangeReason::Imperative, None));
        if changed {
            self.controller.notify();
        }
    }

    /// 显式卸载 `toaster` 条目时清空全部排队与可见 toast，避免旧条目在无宿主计时器下冻结或下次重新挂载时复活。
    pub(crate) fn clear_all(&self) {
        let changed = self.core.try_borrow_mut().is_ok_and(|mut core| {
            let Some(state) = core.host.state(&core.key) else {
                return false;
            };
            let pending: Vec<ToastId> = state.pending().collect();
            let visible: Vec<ToastId> = state.visible().collect();
            let mut any = false;
            for id in pending {
                any |= core.dismiss(id, ChangeReason::Imperative, None);
            }
            for id in visible {
                any |= core.dismiss(id, ChangeReason::Imperative, None);
            }
            any
        });
        if changed {
            self.controller.notify();
        }
    }

    /// 为当前正在挂载的 `<OverlayHost>` 构造由该宿主 owner 拥有的 lane signal；
    /// `populate_current` 为真时直接以当前可见快照初始化（不调用 `Signal::set`）。
    pub(crate) fn create_signals(
        &self,
        cx: &mut MountCx<'_>,
        populate_current: bool,
    ) -> MountResult<ToastHostSignals> {
        let initial_slots = {
            let core = self.core.borrow();
            if populate_current {
                core.initial_lane_slots()
            } else {
                vec![None; core.options.max_visible()]
            }
        };
        let mut lanes = Vec::with_capacity(initial_slots.len());
        for slot in initial_slots {
            lanes.push(cx.signal(slot)?);
        }
        let any_visible = {
            let lanes = lanes.clone();
            cx.memo(move || lanes.iter().any(|lane| lane.get().is_some()))?
        };
        Ok(ToastHostSignals { lanes, any_visible })
    }

    /// 把活动宿主的 lane signal 绑定到共享队列；`reconcile_now` 为真时（合法 Event turn 交接）
    /// 立即将所有存活可见 toast 投影到新主宿主的 lane 中。
    pub(crate) fn attach_signals(&self, signals: &ToastHostSignals, reconcile_now: bool) {
        if let Ok(mut core) = self.core.try_borrow_mut() {
            core.lanes = signals.lanes.clone();
            core.any_visible = Some(signals.any_visible);
            if reconcile_now {
                core.reconcile(false, None);
            }
        }
    }

    /// 卸载旧主宿主时仅解绑其 signal 与计时器登记，不调用 `Signal::set`（安全运行于 `on_cleanup`）。
    pub(crate) fn detach_signals(&self) {
        if let Ok(mut core) = self.core.try_borrow_mut() {
            core.lanes.clear();
            core.any_visible = None;
            core.registration = None;
        }
    }

    /// 最后一个宿主卸载时停止行为宿主并解绑控制器句柄，避免残留计时器与悬空状态。
    pub(crate) fn stop_and_detach(&self) {
        if let Ok(mut core) = self.core.try_borrow_mut() {
            core.lanes.clear();
            core.any_visible = None;
            core.registration = None;
            core.host.stop_all();
        }
        let _ = self.controller.detach(self.token);
    }
}

impl ToastQueue {
    /// 用队列选项创建控制器；必须在挂载期调用。
    ///
    /// # Errors
    ///
    /// 没有挂载上下文、owner 拒绝 signal/memo 创建或行为实例启动失败时返回
    /// 挂载错误。
    pub fn new(options: ToastOptions) -> MountResult<Self> {
        let mut cx = mount_cx()?;
        let clock = cx.clock()?;
        let mut host = BehaviorHost::mount(&mut cx, clock)?;
        let key = host
            .start(ToastBehavior::new(options.queue_config()))
            .map_err(|_| zenui_runtime::MountError::Component("ToastHost"))?;
        let mut lanes = Vec::with_capacity(options.max_visible());
        for _ in 0..options.max_visible() {
            lanes.push(cx.signal(None)?);
        }
        let any_visible = {
            let lanes = lanes.clone();
            cx.memo(move || lanes.iter().any(|lane| lane.get().is_some()))?
        };
        let core = Rc::new(RefCell::new(ToastCore {
            host,
            key,
            options,
            lanes,
            any_visible: Some(any_visible),
            contents: HashMap::new(),
            actions: HashMap::new(),
            next_key: 1,
            closed: Vec::new(),
            registration: None,
            defer_signal_sync: Rc::new(Cell::new(0)),
            deferred_toast_dirty: Rc::new(Cell::new(false)),
        }));
        let controller = Controller::new("ToastQueue");
        let token = controller.attach(&core);
        let detach_ctrl = controller.clone();
        let keep_core = Rc::clone(&core);
        cx.on_cleanup(move || {
            detach_ctrl.detach(token);
            drop(keep_core);
        })?;
        Ok(Self { controller })
    }

    /// 当前是否绑定到存活的挂载 owner。
    pub fn is_attached(&self) -> bool {
        self.controller.is_attached()
    }

    /// 取走未挂载、已卸载或目标失效时记录的控制器诊断。
    pub fn take_diagnostics(&self) -> Vec<ControllerDiagnostic> {
        self.controller.take_diagnostics()
    }

    /// 订阅控制器的绑定与状态通知；监听器随句柄存活。
    pub fn subscribe(&self, listener: impl Fn() + 'static) -> ControllerSubscription {
        self.controller.subscribe(listener)
    }

    /// 入队一条 toast；返回分配的标识。
    ///
    /// 标题为空、控制器正在被重入、标识空间耗尽、已卸载或行为宿主已停止时
    /// 返回 `None`。
    pub fn push(&self, request: ToastRequest) -> Option<ToastId> {
        let id = self
            .controller
            .write("push", |core| core.try_borrow_mut().ok()?.push(request))
            .flatten();
        if id.is_some() {
            self.controller.notify();
        }
        id
    }

    /// 程序化关闭一条 toast；排队中的条目直接丢弃。
    pub fn dismiss(&self, id: ToastId) {
        self.dismiss_with_options(id, ChangeOptions::new());
    }

    /// 按显式原因与来源关闭一条 toast；未指定原因时默认 [`ChangeReason::Imperative`]。
    pub fn dismiss_with_options(&self, id: ToastId, options: ChangeOptions) {
        let (reason, source) = options.resolve(ChangeReason::Imperative);
        let changed = self
            .controller
            .write("dismiss", |core| {
                core.try_borrow_mut()
                    .is_ok_and(|mut core| core.dismiss(id, reason, Some(source)))
            })
            .unwrap_or(false);
        if changed {
            self.controller.notify();
        }
    }

    /// 内置关闭按钮按下时关闭一条 toast。
    pub fn dismiss_pressed(&self, id: ToastId) {
        self.dismiss_pressed_with_source(id, None);
    }

    /// 内置关闭按钮按下时关闭一条 toast 并携带路由输入来源。
    pub fn dismiss_pressed_with_source(&self, id: ToastId, source: Option<ChangeSource>) {
        let changed = self
            .controller
            .write("dismiss_pressed", |core| {
                core.try_borrow_mut()
                    .is_ok_and(|mut core| core.dismiss(id, ChangeReason::ClosePress, source))
            })
            .unwrap_or(false);
        if changed {
            self.controller.notify();
        }
    }

    /// 指针进入/离开一条可见 toast。
    pub fn hover(&self, id: ToastId, entered: bool) {
        let changed = self
            .controller
            .write("hover", |core| {
                core.try_borrow_mut()
                    .is_ok_and(|mut core| core.pause(id, entered, Pause::Pointer))
            })
            .unwrap_or(false);
        if changed {
            self.controller.notify();
        }
    }

    /// 焦点进入/离开一条可见 toast。
    pub fn focus(&self, id: ToastId, entered: bool) {
        let changed = self
            .controller
            .write("focus", |core| {
                core.try_borrow_mut()
                    .is_ok_and(|mut core| core.pause(id, entered, Pause::Focus))
            })
            .unwrap_or(false);
        if changed {
            self.controller.notify();
        }
    }

    /// 窗口隐藏：关闭全部可见 toast、丢弃排队项并取消计时器。
    pub fn window_hidden(&self) {
        let changed = self
            .controller
            .write("window_hidden", |core| {
                core.try_borrow_mut().is_ok_and(|mut core| {
                    let core = &mut *core;
                    let report = core.host.dispatch(&core.key, ToastEvent::WindowHidden);
                    core.schedule_tracked(report.timers_changed());
                    core.reconcile(report.state_changed(), None);
                    report.state_changed()
                })
            })
            .unwrap_or(false);
        if changed {
            self.controller.notify();
        }
    }

    /// 窗口关闭：原因记为 `WindowClosed`，其余同隐藏。
    pub fn window_closed(&self) {
        let changed = self
            .controller
            .write("window_closed", |core| {
                core.try_borrow_mut().is_ok_and(|mut core| {
                    let core = &mut *core;
                    let report = core.host.dispatch(&core.key, ToastEvent::WindowClosed);
                    core.schedule_tracked(report.timers_changed());
                    core.reconcile(report.state_changed(), None);
                    report.state_changed()
                })
            })
            .unwrap_or(false);
        if changed {
            self.controller.notify();
        }
    }

    /// `ToastHost` 挂载时登记本队列的截止来源。
    ///
    /// 登记属于宿主 owner；卸载、窗口最终关闭或 quit 自动注销。重复挂载会
    /// 用新登记替换控制器持有的句柄；一个队列仍只应挂载一个宿主。
    pub(crate) fn register_timer_source(&self) -> MountResult<()> {
        let cx = mount_cx()?;
        let core_rc = self
            .controller
            .target()
            .ok_or(zenui_runtime::MountError::Component("ToastHost"))?;
        let source = ToastDeadlineSource {
            core: Rc::downgrade(&core_rc),
            controller: self.controller.clone(),
            frozen: VecDeque::new(),
        };
        let registration = cx.register_deadline_source(source)?;
        let mut core = core_rc
            .try_borrow_mut()
            .map_err(|_| zenui_runtime::MountError::Component("ToastHost"))?;
        core.registration = Some(registration);
        Ok(())
    }

    /// 取走最近一次状态替换产生的关闭记录，按 `Close` 命令顺序。
    ///
    /// 未取走的记录最多保留 64 条；更早的记录被丢弃，避免长会话里诊断
    /// 缓冲无界增长。
    pub fn take_closed(&self) -> Vec<ToastClosed> {
        self.controller
            .read(|core| {
                core.try_borrow_mut()
                    .map(|mut core| std::mem::take(&mut core.closed))
                    .unwrap_or_default()
            })
            .unwrap_or_default()
    }

    /// 当前可见条目，按队列顺序。
    pub fn visible(&self) -> Vec<ToastId> {
        self.controller
            .read(|core| {
                core.try_borrow()
                    .ok()
                    .map(|core| core.visible_ids())
                    .unwrap_or_default()
            })
            .unwrap_or_default()
    }

    /// 一条 toast 是否正在显示。
    pub fn is_visible(&self, id: ToastId) -> bool {
        self.controller
            .read(|core| {
                core.try_borrow()
                    .is_ok_and(|core| core.phase(id) == Some(ToastPhase::Visible))
            })
            .unwrap_or(false)
    }

    /// 一条 toast 是否被悬停或焦点暂停；未知标识返回 `None`。
    pub fn is_paused(&self, id: ToastId) -> Option<bool> {
        self.controller
            .read(|core| {
                core.try_borrow().ok().and_then(|core| {
                    core.host
                        .state(&core.key)
                        .and_then(|state| state.paused(id))
                })
            })
            .flatten()
    }

    /// 存活条目数（可见加排队）。
    pub fn len(&self) -> usize {
        self.controller
            .read(|core| {
                core.try_borrow()
                    .ok()
                    .and_then(|core| core.host.state(&core.key).map(ToastState::len))
                    .unwrap_or(0)
            })
            .unwrap_or(0)
    }

    /// 是否没有存活条目。
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 队列选项。
    pub fn options(&self) -> ToastOptions {
        self.controller
            .read(|core| {
                core.try_borrow()
                    .map(|core| core.options)
                    .unwrap_or_default()
            })
            .unwrap_or_default()
    }

    pub(crate) fn slots(&self) -> Vec<Signal<Option<ToastSlot>>> {
        self.controller
            .read(|core| {
                core.try_borrow()
                    .map(|core| core.lanes.clone())
                    .unwrap_or_default()
            })
            .unwrap_or_default()
    }

    pub(crate) fn any_visible_read(&self) -> Read<bool> {
        self.controller
            .read(|core| {
                core.try_borrow()
                    .ok()
                    .and_then(|core| core.any_visible.map(Read::from))
                    .unwrap_or(Read::Static(false))
            })
            .unwrap_or(Read::Static(false))
    }

    /// 调用一次条目的动作处理器；未知或已关闭条目是无操作。
    pub(crate) fn invoke_action(&self, id: ToastId) {
        let action = self
            .controller
            .read(|core| {
                core.try_borrow().ok().and_then(|core| {
                    let state = core.host.state(&core.key)?;
                    let target = state
                        .entries()
                        .find(|(entry, _)| *entry == id)
                        .map(|(_, config)| *config.target())?;
                    core.actions.get(&target).cloned()
                })
            })
            .flatten();
        if let Some(action) = action {
            action.call();
        }
    }
}

impl Clone for ToastQueue {
    fn clone(&self) -> Self {
        Self {
            controller: self.controller.clone(),
        }
    }
}

impl std::fmt::Debug for ToastQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToastQueue")
            .field("visible", &self.visible().len())
            .field("len", &self.len())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy)]
enum Pause {
    Pointer,
    Focus,
}

impl ToastCore {
    fn push(&mut self, request: ToastRequest) -> Option<ToastId> {
        if request.title.trim().is_empty() {
            return None;
        }
        let politeness = request
            .politeness
            .unwrap_or_else(|| request.variant.default_politeness());
        let content = ToastContent {
            title: request.title.clone(),
            description: request.description.clone(),
            variant: request.variant,
            politeness,
            action_label: request
                .action
                .as_ref()
                .map(|action| action.label().to_owned()),
        };
        let now = self.host.now();
        let existing = self.host.state(&self.key).and_then(|state| {
            let dedupe = request.dedupe.as_deref()?;
            state
                .entries()
                .find(|(_, config)| config.dedupe() == Some(dedupe))
                .map(|(id, config)| (id, *config.target()))
        });
        if let Some((id, target)) = existing {
            // C09 的同键替换保留既有标识与目标；内容也写到旧目标下。
            self.contents.insert(target, content);
            match &request.action {
                Some(action) => {
                    self.actions.insert(target, action.clone());
                }
                None => {
                    self.actions.remove(&target);
                }
            }
            let changed = self.enqueue_config(target, &request, politeness, now);
            self.reconcile(changed, None);
            return Some(id);
        }
        if self.next_key == 0 {
            return None;
        }
        let target = self.next_key;
        self.next_key = self.next_key.wrapping_add(1);
        self.contents.insert(target, content);
        if let Some(action) = &request.action {
            self.actions.insert(target, action.clone());
        } else {
            self.actions.remove(&target);
        }
        let changed = self.enqueue_config(target, &request, politeness, now);
        self.reconcile(changed, None);
        self.host.state(&self.key).and_then(|state| {
            state
                .entries()
                .find(|(_, config)| *config.target() == target)
                .map(|(id, _)| id)
        })
    }

    fn enqueue_config(
        &mut self,
        target: ToastKey,
        request: &ToastRequest,
        politeness: ToastPoliteness,
        now: Duration,
    ) -> bool {
        let mut config = ToastConfig::new(target)
            .with_priority(request.priority)
            .with_politeness(politeness);
        config = match request.timeout {
            Some(timeout) => config.with_timeout(timeout),
            None => config.persistent(),
        };
        if let Some(dedupe) = &request.dedupe {
            config = config.with_dedupe(dedupe.clone());
        }
        let report = self
            .host
            .dispatch(&self.key, ToastEvent::Enqueue { toast: config, now });
        self.schedule_tracked(report.timers_changed());
        report.state_changed()
    }

    fn dismiss(&mut self, id: ToastId, reason: ChangeReason, source: Option<ChangeSource>) -> bool {
        let now = self.host.now();
        let report = self
            .host
            .dispatch(&self.key, ToastEvent::Close { id, reason, now });
        self.schedule_tracked(report.timers_changed());
        self.reconcile(report.state_changed(), source);
        report.state_changed()
    }

    fn pause(&mut self, id: ToastId, entered: bool, source: Pause) -> bool {
        let now = self.host.now();
        let event = match (source, entered) {
            (Pause::Pointer, true) => ToastEvent::PointerEnter { id, now },
            (Pause::Pointer, false) => ToastEvent::PointerLeave { id, now },
            (Pause::Focus, true) => ToastEvent::FocusIn { id, now },
            (Pause::Focus, false) => ToastEvent::FocusOut { id, now },
        };
        let report = self.host.dispatch(&self.key, event);
        // 暂停/恢复可能没有可见帧变化，但确实改变了下一次截止。
        self.schedule_tracked(report.timers_changed());
        report.state_changed()
    }

    /// 按冻结身份派发一条到期计时器；返回该 ticket 是否被消费。
    ///
    /// 已被取消、替换或暂停的 ticket 是 stale：不关闭条目，也不重放旧事件。
    fn fire_timer(&mut self, ticket: TimerTicket) -> Result<bool, DeadlineSourceError> {
        let report = match self.host.fire_timer(ticket) {
            Ok(Some(report)) => report,
            Ok(None) => return Ok(false),
            Err(_) => return Err(DeadlineSourceError::Stopped),
        };
        self.schedule_tracked(report.timers_changed());
        // 被取消、已关闭或暂停的条目不会触发关闭；队列状态仍是唯一事实。
        self.reconcile(report.state_changed(), None);
        Ok(report.state_changed())
    }

    fn mark_schedule(&self) {
        if let Some(registration) = &self.registration {
            registration.note_schedule_changed();
        }
    }

    fn schedule_tracked(&self, changed: bool) {
        if changed {
            self.mark_schedule();
        }
    }

    fn phase(&self, id: ToastId) -> Option<ToastPhase> {
        self.host.state(&self.key).and_then(|state| state.phase(id))
    }

    fn visible_ids(&self) -> Vec<ToastId> {
        self.host
            .state(&self.key)
            .map(|state| state.visible().collect())
            .unwrap_or_default()
    }

    /// 挂载期完成前根据当前可见条目计算各 lane 初始快照，不调用 `Signal::set`。
    fn initial_lane_slots(&self) -> Vec<Option<ToastSlot>> {
        let mut slots = vec![None; self.options.max_visible()];
        let Some(state) = self.host.state(&self.key) else {
            return slots;
        };
        let mut idx = 0;
        for (id, config) in state.entries() {
            if !state.is_visible(id) || idx >= slots.len() {
                continue;
            }
            let target = *config.target();
            let Some(content) = self.contents.get(&target) else {
                continue;
            };
            slots[idx] = Some(ToastSlot {
                id,
                title: content.title.clone(),
                description: content.description.clone(),
                variant: content.variant,
                politeness: content.politeness,
                action_label: content.action_label.clone(),
            });
            idx += 1;
        }
        slots
    }

    /// 把 lane 与 C09 队列状态对齐。
    ///
    /// 存活 lane 不移动：消失的条目清空 lane，新晋升条目占用第一个空 lane。
    /// 可见条目的内容快照每次都对账，同键替换因此原地更新文本而不重建节点。
    /// 即使在挂载暂存期或主备宿主交接窗口内（`lanes` 为空），仍记录关闭历史并清理失效内容。
    fn reconcile(&mut self, state_changed: bool, source: Option<ChangeSource>) {
        let Some(state) = self.host.state(&self.key) else {
            return;
        };
        if !self.lanes.is_empty() {
            if self.defer_signal_sync.get() > 0 {
                self.deferred_toast_dirty.set(true);
            } else {
                let mut desired: HashMap<ToastId, ToastSlot> = HashMap::new();
                let mut order: Vec<ToastId> = Vec::new();
                for (id, config) in state.entries() {
                    if !state.is_visible(id) {
                        continue;
                    }
                    let target = *config.target();
                    let Some(content) = self.contents.get(&target) else {
                        continue;
                    };
                    desired.insert(
                        id,
                        ToastSlot {
                            id,
                            title: content.title.clone(),
                            description: content.description.clone(),
                            variant: content.variant,
                            politeness: content.politeness,
                            action_label: content.action_label.clone(),
                        },
                    );
                    order.push(id);
                }
                let alive: HashSet<ToastId> = order.iter().copied().collect();
                for lane in &self.lanes {
                    if let Some(slot) = lane.get()
                        && !alive.contains(&slot.id)
                    {
                        lane.set(None);
                    }
                }
                for lane in &self.lanes {
                    if let Some(slot) = lane.get()
                        && let Some(next) = desired.get(&slot.id)
                        && *next != slot
                    {
                        lane.set(Some(next.clone()));
                    }
                }
                let mut assigned: HashSet<ToastId> = self
                    .lanes
                    .iter()
                    .filter_map(|lane| lane.get().map(|slot| slot.id))
                    .collect();
                for id in order {
                    if assigned.contains(&id) {
                        continue;
                    }
                    let Some(slot) = desired.get(&id).cloned() else {
                        continue;
                    };
                    if let Some(lane) = self.lanes.iter().find(|lane| lane.get().is_none()) {
                        lane.set(Some(slot));
                        assigned.insert(id);
                    }
                }
            }
        }
        // 关闭记录来自最近一次状态替换；只在状态确实替换时消费，避免把
        // 上一次的关闭重复报告。
        if state_changed {
            let cause = (source == Some(ChangeSource::Agent)).then_some(ChangeSource::Agent);
            for close in state.closed() {
                let reason = close.reason();
                self.closed.push(ToastClosed {
                    id: close.id(),
                    reason,
                    source: resolve_source(reason, source, cause),
                });
            }
            if self.closed.len() > RETAINED_CLOSES {
                let excess = self.closed.len() - RETAINED_CLOSES;
                self.closed.drain(..excess);
            }
        }
        let alive_targets: HashSet<ToastKey> = state
            .entries()
            .map(|(_, config)| *config.target())
            .collect();
        self.contents
            .retain(|target, _| alive_targets.contains(target));
        self.actions
            .retain(|target, _| alive_targets.contains(target));
    }
}
