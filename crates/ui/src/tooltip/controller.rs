//! tooltip / hover card 控制器：tooltip 行为的组件适配、计时器接线与投影。
//!
//! 每个控制器在 setup 期启动一个 [`TooltipBehavior`] 实例；打开延迟、关闭
//! 宽限、悬停意图与 dismiss 原因都由行为拥有。控制器只把组件可观察的指针/
//! 焦点事件翻译成行为事件，并把行为的已提交阶段投影成唯一的 `open` 读源。
//!
//! 时间只经 runtime 注入时钟：事件载荷的 `now` 与计时器截止共用
//! [`RuntimeClock`]，到期由 [`zenui_runtime::Runtime::dispatch_tick`] 结算。
//! `Tooltip`/`HoverCard` 挂载时把行为计时器登记为当前 owner 的截止来源；
//! 组件卸载会向行为送入 `TriggerUnmounted`，取消待打开/待关闭计时器，避免
//! 重新挂载时凭旧计时器打开。

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::{Rc, Weak};
use std::time::Duration;

use zenui_behavior::kernel::{BehaviorHost, BehaviorKey, Command, RuntimeClock, TimerTicket};
use zenui_behavior::popup::DismissReason;
use zenui_behavior::tooltip::{TooltipBehavior, TooltipConfig, TooltipEvent, TooltipState};
use zenui_runtime::{
    DeadlineRegistration, DeadlineSource, DeadlineSourceError, Key, MountResult, PreparedDeadlines,
    Read, Signal, mount_cx,
};

use super::options::TooltipOptions;

/// 行为命令的两个目标：内容与触发器。
///
/// tooltip 行为只会为内容发出 `Open`/`Close`，且从不发出 `Focus`；触发器
/// 目标保留在 popup 配置里用于 trigger-unmounted 语义，不参与命令匹配。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum TooltipZone {
    /// 触发器/锚点。
    Anchor,
    /// overlay 内容。
    Content,
}

/// 一个 tooltip / hover card 实例的共享控制器。
///
/// `Clone` 共享同一份行为状态与打开投影；事件处理器与组件持有同一个控制器。
/// 所有方法都可以在事件处理器中调用；在处理器之外写入信号仍由 runtime 的
/// 阶段检查决定。
pub struct TooltipController {
    core: Rc<RefCell<TooltipCore>>,
}

struct TooltipCore {
    host: BehaviorHost<Command<TooltipZone>, RuntimeClock>,
    key: BehaviorKey<TooltipBehavior<TooltipZone>>,
    options: TooltipOptions,
    /// 视图绑定的唯一有效打开投影；总从行为已提交阶段收敛。
    ///
    /// 投影属于一次挂载：`attach` 用行为已提交阶段初始化一份新的 signal，
    /// 卸载时丢弃句柄。结构 staging 禁止写 signal，重新挂载不能靠写入旧
    /// signal 复位；每次挂载重新取一份就不会把旧的打开值带进新视图。
    open: Option<Signal<bool>>,
    /// `!open` 的派生读源：面板在关闭时标记 `disabled`，内容子树的
    /// 可聚焦后代因此退出 Tab 顺序。关闭的 overlay 子树不进入场景/UIA，
    /// 但运行时焦点顺序遍历挂载树，需要这一道门。
    /// 触发器 `disabled` 数据位的投影；与行为配置同步。
    disabled: Signal<bool>,
    /// 最近一次挂载登记的截止来源；卸载后旧登记句柄是无操作。
    registration: Option<DeadlineRegistration>,
    /// 最近一次挂载的令牌；旧卸载不影响后来的新挂载。
    attachment: u64,
}

/// 组件挂载时登记的截止来源。
///
/// 来源只持控制器的弱引用：控制器可以比某次挂载活得久。`prepare` 冻结
/// 计时器身份，执行时逐项重验；取消、替换或卸载后的冻结项成为 stale。
struct TooltipDeadlineSource {
    core: Weak<RefCell<TooltipCore>>,
    frozen: VecDeque<TimerTicket>,
}

impl DeadlineSource for TooltipDeadlineSource {
    fn next_timeout(&mut self) -> Result<Option<Duration>, DeadlineSourceError> {
        let Some(core) = self.core.upgrade() else {
            return Err(DeadlineSourceError::Stopped);
        };
        let core = core.try_borrow().map_err(|_| {
            DeadlineSourceError::failed("query tooltip timers", "the tooltip is already borrowed")
        })?;
        Ok(core.host.next_timeout())
    }

    fn prepare(&mut self) -> Result<Option<PreparedDeadlines>, DeadlineSourceError> {
        self.frozen.clear();
        let Some(core) = self.core.upgrade() else {
            return Err(DeadlineSourceError::Stopped);
        };
        let core = core.try_borrow().map_err(|_| {
            DeadlineSourceError::failed("prepare tooltip timers", "the tooltip is already borrowed")
        })?;
        let tickets = core.host.due_timers().map_err(|_| {
            DeadlineSourceError::failed("prepare tooltip timers", "the behavior host is stopped")
        })?;
        let due = u32::try_from(tickets.len()).map_err(|_| {
            DeadlineSourceError::failed("prepare tooltip timers", "too many due timers")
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
        let mut core = core.try_borrow_mut().map_err(|_| {
            DeadlineSourceError::failed("execute tooltip timer", "the tooltip is already borrowed")
        })?;
        core.fire_timer(ticket)?;
        Ok(!self.frozen.is_empty())
    }
}

impl TooltipController {
    /// 用选项创建控制器；必须在挂载期（组件 setup 或窗口 factory）调用。
    ///
    /// # Errors
    ///
    /// 没有挂载上下文、owner 拒绝 signal 创建、行为实例启动失败时返回挂载
    /// 错误。
    pub fn new(options: TooltipOptions) -> MountResult<Self> {
        let mut cx = mount_cx()?;
        let clock = cx.clock()?;
        let mut host = BehaviorHost::mount(&mut cx, clock)?;
        let config = TooltipConfig::new(TooltipZone::Content, TooltipZone::Anchor)
            .with_open_delay(options.open_delay_value())
            .with_close_delay(options.close_delay_value())
            .with_interactive(options.is_interactive())
            .with_focus_open(options.opens_on_focus())
            .with_disabled(options.is_disabled())
            .with_enter_motion(options.has_enter_motion())
            .with_exit_motion(options.has_exit_motion());
        let key = host
            .start(TooltipBehavior::new(config))
            .map_err(|_| zenui_runtime::MountError::Component("Tooltip"))?;
        let disabled = cx.signal(options.is_disabled())?;
        Ok(Self {
            core: Rc::new(RefCell::new(TooltipCore {
                host,
                key,
                options,
                // 打开投影随组件挂载创建；组件尚未挂载时没有视图需要它。
                open: None,
                disabled,
                registration: None,
                attachment: 0,
            })),
        })
    }

    /// 行为已提交的打开状态（`Opening` 或 `Open`）。
    pub fn is_open(&self) -> bool {
        self.core
            .try_borrow()
            .is_ok_and(|core| core.state().is_some_and(TooltipState::is_open))
    }

    /// 是否处于打开延迟窗口。
    pub fn is_pending_open(&self) -> bool {
        self.core
            .try_borrow()
            .is_ok_and(|core| core.state().is_some_and(TooltipState::is_pending_open))
    }

    /// 待关闭宽限的原因；没有待关闭时为 `None`。
    pub fn pending_close_reason(&self) -> Option<DismissReason> {
        self.core
            .try_borrow()
            .ok()
            .and_then(|core| core.state().and_then(TooltipState::pending_close_reason))
    }

    /// 最近一次关闭的原因；下一次打开时清空。
    pub fn last_close(&self) -> Option<DismissReason> {
        self.core
            .try_borrow()
            .ok()
            .and_then(|core| core.state().and_then(TooltipState::last_close))
    }

    /// 同步禁用状态。
    ///
    /// 禁用取消待打开并关闭已打开的浮层；重新启用不会让已经悬停或聚焦的
    /// 锚点自动打开，必须重新进入或聚焦。禁用期间触发器也不接收指针与
    /// 焦点事件。
    pub fn set_disabled(&self, disabled: bool) {
        self.with_core(|core| {
            if core.disabled.get() == disabled {
                return;
            }
            core.disabled.set(disabled);
            core.dispatch(TooltipEvent::SetDisabled { disabled });
        });
    }

    /// 组件与适配器共享的选项。
    pub fn options(&self) -> TooltipOptions {
        self.core
            .try_borrow()
            .map(|core| core.options.clone())
            .unwrap_or_default()
    }

    /// 视图绑定的打开投影；没有挂载时是静态关闭。
    pub(crate) fn open_read(&self) -> Read<bool> {
        self.core
            .try_borrow()
            .ok()
            .and_then(|core| core.open)
            .map(Read::from)
            .unwrap_or(Read::Static(false))
    }

    /// 触发器 `disabled` 数据位的投影。
    pub(crate) fn disabled_read(&self) -> Read<bool> {
        self.core
            .try_borrow()
            .map(|core| Read::from(core.disabled))
            .unwrap_or(Read::Static(false))
    }

    /// 登记一次组件挂载的计时器来源并返回卸载令牌。
    ///
    /// 打开投影属于这次挂载：用行为已提交阶段初始化一份新的 signal。
    /// 结构 staging 禁止写 signal，因此重新挂载不能靠写入旧投影复位；
    /// 行为在上一次卸载时已经经 `TriggerUnmounted` 收尾，新投影从关闭开始。
    pub(crate) fn attach(&self) -> MountResult<u64> {
        let cx = mount_cx()?;
        let source = TooltipDeadlineSource {
            core: Rc::downgrade(&self.core),
            frozen: VecDeque::new(),
        };
        let registration = cx.register_deadline_source(source)?;
        let open = {
            let core = self
                .core
                .try_borrow()
                .map_err(|_| zenui_runtime::MountError::Component("Tooltip"))?;
            core.state().is_some_and(TooltipState::is_open)
        };
        let projection = cx.signal(open)?;
        let mut core = self
            .core
            .try_borrow_mut()
            .map_err(|_| zenui_runtime::MountError::Component("Tooltip"))?;
        core.registration = Some(registration);
        core.attachment = core.attachment.wrapping_add(1).max(1);
        core.open = Some(projection);
        Ok(core.attachment)
    }

    /// 解除一次挂载；令牌过期时是无操作。
    ///
    /// 只向行为送入 `TriggerUnmounted`：取消两个延迟窗口并清除悬停/焦点
    /// 来源，避免重新挂载后旧计时器再次打开浮层。投影句柄随挂载丢弃；
    /// cleanup 不写 signal，下一次 [`TooltipController::attach`] 重新取一份。
    pub(crate) fn detach(&self, token: u64) {
        if let Ok(mut core) = self.core.try_borrow_mut()
            && core.attachment == token
        {
            core.attachment = 0;
            core.open = None;
            // cleanup 禁止写 signal；行为状态本身可以收尾。
            let key = core.key.clone();
            let _ = core.host.dispatch(&key, TooltipEvent::TriggerUnmounted);
        }
    }

    pub(crate) fn pointer_enter_anchor(&self) {
        self.with_core(|core| {
            let now = core.host.now();
            core.dispatch(TooltipEvent::PointerEnterAnchor { now });
        });
    }

    pub(crate) fn pointer_leave_anchor(&self) {
        self.with_core(|core| {
            let now = core.host.now();
            core.dispatch(TooltipEvent::PointerLeaveAnchor { now });
        });
    }

    pub(crate) fn focus_anchor(&self) {
        self.with_core(|core| {
            let now = core.host.now();
            core.dispatch(TooltipEvent::FocusAnchor { now });
        });
    }

    pub(crate) fn blur_anchor(&self) {
        self.with_core(|core| {
            let now = core.host.now();
            core.dispatch(TooltipEvent::BlurAnchor { now });
        });
    }

    pub(crate) fn pointer_enter_content(&self) {
        self.with_core(|core| {
            let now = core.host.now();
            core.dispatch(TooltipEvent::PointerEnterContent { now });
        });
    }

    pub(crate) fn pointer_leave_content(&self) {
        self.with_core(|core| {
            let now = core.host.now();
            core.dispatch(TooltipEvent::PointerLeaveContent { now });
        });
    }

    pub(crate) fn focus_content(&self) {
        self.with_core(|core| {
            let now = core.host.now();
            core.dispatch(TooltipEvent::FocusContent { now });
        });
    }

    pub(crate) fn blur_content(&self) {
        self.with_core(|core| {
            let now = core.host.now();
            core.dispatch(TooltipEvent::BlurContent { now });
        });
    }

    /// Escape 只作用于这个 tooltip；没有打开或待打开时返回 `false`。
    pub(crate) fn escape(&self, key: Key) -> bool {
        if key != Key::Escape {
            return false;
        }
        self.with_core(|core| {
            let active = core
                .state()
                .is_some_and(|state| state.is_open() || state.is_pending_open());
            if !active {
                return false;
            }
            core.dispatch(TooltipEvent::Escape);
            true
        })
        .unwrap_or(false)
    }

    pub(crate) fn anchor_visible(&self, visible: bool) {
        self.with_core(|core| core.dispatch(TooltipEvent::AnchorVisibility { visible }));
    }

    pub(crate) fn anchor_lost(&self) {
        self.with_core(|core| core.dispatch(TooltipEvent::AnchorLost));
    }

    pub(crate) fn window_hidden(&self) {
        self.with_core(|core| core.dispatch(TooltipEvent::WindowHidden));
    }

    pub(crate) fn window_closed(&self) {
        self.with_core(|core| core.dispatch(TooltipEvent::WindowClosed));
    }

    /// 已提交场景完成 overlay 进入动画；适配器从 `on:enterfinished` 送入。
    pub(crate) fn enter_finished(&self) {
        self.with_core(|core| core.dispatch(TooltipEvent::EnterFinished));
    }

    /// 已提交场景完成 overlay 退出动画；适配器从 `on:exitfinished` 送入。
    pub(crate) fn exit_finished(&self) {
        self.with_core(|core| core.dispatch(TooltipEvent::ExitFinished));
    }

    fn with_core<R>(&self, f: impl FnOnce(&mut TooltipCore) -> R) -> Option<R> {
        self.core.try_borrow_mut().ok().map(|mut core| f(&mut core))
    }
}

impl Clone for TooltipController {
    fn clone(&self) -> Self {
        Self {
            core: Rc::clone(&self.core),
        }
    }
}

impl std::fmt::Debug for TooltipController {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // 打开状态读取行为宿主，可能需要已安装的 runtime；Debug 不能因为
        // 日志调用而 panic。
        f.debug_struct("TooltipController").finish_non_exhaustive()
    }
}

impl TooltipCore {
    fn state(&self) -> Option<&TooltipState<TooltipZone>> {
        self.host.state(&self.key)
    }

    fn dispatch(&mut self, event: TooltipEvent) {
        let report = self.host.dispatch(&self.key, event);
        self.after_report(report.timers_changed());
    }

    fn after_report(&mut self, timers_changed: bool) {
        self.sync_projection();
        if timers_changed {
            self.mark_schedule();
        }
    }

    /// 把行为已提交阶段投影到当前挂载的打开读源；行为是唯一权威。
    ///
    /// 没有挂载时没有视图需要投影；投影像素由 `attach` 重建，因此这里不
    /// 保留第二份打开值。
    fn sync_projection(&mut self) {
        let open = self.state().is_some_and(TooltipState::is_open);
        if let Some(signal) = self.open
            && signal.get() != open
        {
            signal.set(open);
        }
    }

    fn mark_schedule(&self) {
        if let Some(registration) = &self.registration {
            registration.note_schedule_changed();
        }
    }

    /// 按冻结身份派发一条到期计时器；stale ticket 是无操作。
    fn fire_timer(&mut self, ticket: TimerTicket) -> Result<(), DeadlineSourceError> {
        let report = match self.host.fire_timer(ticket) {
            Ok(Some(report)) => report,
            Ok(None) => return Ok(()),
            Err(_) => return Err(DeadlineSourceError::Stopped),
        };
        self.after_report(report.timers_changed());
        Ok(())
    }
}

impl crate::overlay_shell::AnchoredFacts for TooltipController {
    fn anchor_visible(&self, visible: bool) {
        TooltipController::anchor_visible(self, visible);
    }

    fn anchor_lost(&self) {
        TooltipController::anchor_lost(self);
    }

    fn enter_finished(&self) {
        TooltipController::enter_finished(self);
    }

    fn exit_finished(&self) {
        TooltipController::exit_finished(self);
    }
}
