//! 边缘面板控制器：C05 弹层栈的组件适配与受控打开收敛。
//!
//! 每次挂载由一个控制器拥有一个弹层项；打开/关闭阶段、dismiss 原因、单次
//! `Close` 与受控提案都来自 [`PopupStack`]。模态面板声明
//! `FocusRestore::Runtime`，由 B07 模态作用域保存并恢复焦点；非模态面板没有
//! 焦点作用域，关闭不移动焦点。组件没有 trigger 元素，因此模型从不自行
//! 排入焦点命令。

use std::cell::RefCell;
use std::rc::Rc;

use zenui_behavior::kernel::{ChangeReason, Command};
use zenui_behavior::popup::{
    FocusRestore, PopupChange, PopupConfig, PopupEvent, PopupId, PopupOwnership, PopupStack,
    PopupUpdate,
};
use zenui_runtime::{ElementRef, MountResult, OpenObservation, Read, Signal, mount_cx};
use zenui_style::Length;

use super::options::{SheetOpen, SheetOptions, SheetSide};

/// 弹层栈里的命令目标；边缘面板只渲染一个窗口框架。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum SheetTarget {
    /// 窗口框架；`Open`/`Close` 命令只用于诊断与顺序。
    Frame,
    /// 打开面板的控件；非模态面板关闭时把焦点还给它。
    Trigger,
}

/// 一个 Sheet/Drawer 实例的共享控制器。
///
/// `Clone` 共享同一份状态与弹层栈；事件处理器与组件持有同一个控制器。
/// `DrawerController` 是它的别名，`SheetOptions::drawer()` 提供非模态默认值。
pub struct SheetController {
    core: Rc<RefCell<SheetCore>>,
}

struct SheetCore {
    stack: PopupStack<SheetTarget>,
    id: PopupId,
    options: SheetOptions,
    /// 非受控模式的本地打开信号；受控模式为 `None`。
    open_signal: Option<Signal<bool>>,
    /// 视图绑定使用的唯一有效打开投影。
    view_open: Signal<bool>,
    /// 受控来源的原始读源。
    source_read: Read<bool>,
    observation: Option<OpenObservation>,
    /// 打开面板的控件；组件挂载时交给控制器。
    trigger: Option<ElementRef>,
    /// 面板表面。
    panel: Option<ElementRef>,
    /// 最近一次挂载的令牌。
    attachment: u64,
}

impl SheetController {
    /// 创建控制器；必须在挂载期（组件 setup 或窗口 factory）调用。
    ///
    /// # Errors
    ///
    /// 当前没有挂载上下文或创建本地 signal 被拒绝时返回挂载错误。
    pub fn new(options: SheetOptions) -> MountResult<Self> {
        let cx = mount_cx()?;
        let (open_signal, source_read) = match &options.open {
            SheetOpen::Uncontrolled(initial) => {
                let signal = cx.signal(*initial)?;
                (Some(signal), Read::from(signal))
            }
            SheetOpen::Controlled(signal) => (None, Read::from(*signal)),
            SheetOpen::Computed(memo) => (None, Read::from(*memo)),
        };
        let view_open = match open_signal {
            Some(signal) => signal,
            None => cx.signal(source_read.clone().read_once().unwrap_or(false))?,
        };
        let ownership = if matches!(options.open, SheetOpen::Uncontrolled(_)) {
            PopupOwnership::Uncontrolled
        } else {
            PopupOwnership::Controlled
        };
        let modal = options.is_modal();
        let config = PopupConfig::new(SheetTarget::Frame)
            .with_trigger(SheetTarget::Trigger)
            .with_ownership(ownership)
            .with_modal(modal)
            // 模态面板的焦点由 B07 作用域保存与恢复；非模态面板在 Escape 与
            // 显式关闭时把焦点还给 trigger，组件没有传 trigger 时无处可还。
            .with_focus_restore(if modal {
                FocusRestore::Runtime
            } else {
                FocusRestore::Trigger
            })
            .with_enter_motion(options.has_enter_motion())
            .with_exit_motion(options.has_exit_motion())
            // 焦点离开不是关闭原因：非模态面板必须允许焦点回到页面。
            .with_focus_loss_dismiss(false)
            .with_anchor_hidden_dismiss(false)
            .with_trigger_unmount_close(false)
            .with_outside_press_dismiss(options.dismisses_on_outside_press())
            .with_escape_dismiss(options.dismisses_on_escape());
        let mut stack = PopupStack::new();
        let id = stack
            .register(config)
            .map_err(|_| zenui_runtime::MountError::Component("Sheet"))?;
        let controlled = ownership == PopupOwnership::Controlled;
        let mut core = SheetCore {
            stack,
            id,
            options,
            open_signal,
            view_open,
            source_read,
            observation: None,
            trigger: None,
            panel: None,
            attachment: 0,
        };
        core.commit_initial_open();
        core.sync_from_source();
        let core = Rc::new(RefCell::new(core));
        if controlled {
            let weak = Rc::downgrade(&core);
            let read = core.borrow().source_read.clone();
            let observation = cx.observe_open(read, move |open| {
                if let Some(core) = weak.upgrade()
                    && let Ok(mut core) = core.try_borrow_mut()
                {
                    let id = core.id;
                    core.dispatch(PopupEvent::SyncOpen {
                        id,
                        open,
                        reason: ChangeReason::Imperative,
                    });
                }
            })?;
            core.borrow_mut().observation = Some(observation);
        }
        Ok(Self { core })
    }

    /// 当前打开状态；受控模式读取外部来源。
    pub fn is_open(&self) -> bool {
        self.core.try_borrow().is_ok_and(|core| core.is_open())
    }

    /// 打开；受控模式只产生提案。
    pub fn open(&self) {
        self.with_core(|core| {
            if core.open_signal.is_none() {
                let id = core.id;
                core.dispatch(PopupEvent::RequestOpen {
                    id,
                    reason: ChangeReason::Imperative,
                });
                core.request_observation();
                return;
            }
            core.sync_from_source();
            if core.stack.is_open(core.id) {
                return;
            }
            let id = core.id;
            core.dispatch(PopupEvent::RequestOpen {
                id,
                reason: ChangeReason::Imperative,
            });
        });
    }

    /// 关闭；受控模式只产生提案。关闭原因记为 `Explicit`。
    pub fn close(&self) {
        self.with_core(|core| {
            if core.open_signal.is_none() {
                if core.stack.is_open(core.id) {
                    let id = core.id;
                    core.dispatch(PopupEvent::RequestClose {
                        id,
                        reason: ChangeReason::Imperative,
                    });
                }
                core.request_observation();
                return;
            }
            core.sync_from_source();
            if !core.stack.is_open(core.id) {
                return;
            }
            let id = core.id;
            core.dispatch(PopupEvent::RequestClose {
                id,
                reason: ChangeReason::Imperative,
            });
        });
    }

    /// 把组件本次挂载的触发器与面板交给控制器。
    ///
    /// 返回的令牌在卸载时交给 [`SheetController::detach`]；重挂载先 attach
    /// 新令牌，旧卸载随后到达时不会清掉新实例的引用。
    pub(crate) fn attach(&self, trigger: Option<ElementRef>, panel: ElementRef) -> u64 {
        let mut token = 0;
        if let Ok(mut core) = self.core.try_borrow_mut() {
            core.attachment = core.attachment.wrapping_add(1).max(1);
            token = core.attachment;
            core.trigger = trigger;
            core.panel = Some(panel);
        }
        token
    }

    /// 解除一次挂载；令牌过期时是无操作。
    pub(crate) fn detach(&self, token: u64) {
        if let Ok(mut core) = self.core.try_borrow_mut()
            && core.attachment == token
        {
            core.trigger = None;
            core.panel = None;
        }
    }

    /// 请求重新观察受控来源；不直接用未提交读数覆写状态机。
    pub fn sync(&self) {
        self.with_core(SheetCore::request_observation);
    }

    /// 背板或 dismiss 层按下；外点关闭关闭时是静默无操作。
    pub fn outside_press(&self) {
        self.with_core(|core| {
            if !core.options.dismisses_on_outside_press() {
                return;
            }
            core.sync_from_source();
            core.dispatch(PopupEvent::OutsidePress { hit: None });
        });
    }

    /// Escape；只有逻辑打开时消费。返回是否消费这次按键。
    pub fn escape(&self) -> bool {
        self.with_core(|core| {
            core.sync_from_source();
            if !core.stack.is_open(core.id) {
                return false;
            }
            core.dispatch(PopupEvent::Escape);
            true
        })
    }

    /// 窗口隐藏；宿主在窗口失去可见性时调用。
    pub fn window_hidden(&self) {
        self.with_core(|core| core.dispatch(PopupEvent::WindowHidden));
    }

    /// 已提交场景完成 overlay 进入动画；适配器从 `on:enterfinished` 送入。
    pub fn enter_finished(&self) {
        self.with_core(|core| {
            core.sync_from_source();
            let id = core.id;
            core.dispatch(PopupEvent::EnterFinished { id });
        });
    }

    /// 已提交场景完成 overlay 退出动画；适配器从 `on:exitfinished` 送入。
    pub fn exit_finished(&self) {
        self.with_core(|core| {
            core.sync_from_source();
            let id = core.id;
            core.dispatch(PopupEvent::ExitFinished { id });
        });
    }

    /// 窗口关闭；宿主在窗口关闭时调用，关闭打开项。
    pub fn window_closed(&self) {
        self.with_core(|core| core.dispatch(PopupEvent::WindowClosed));
    }

    /// 组件与适配器共享的选项。
    pub fn options(&self) -> SheetOptions {
        self.core
            .try_borrow()
            .map(|core| core.options.clone())
            .unwrap_or_default()
    }

    /// 面板是否模态；决定 B07 作用域与 dismiss 默认值。
    pub fn is_modal(&self) -> bool {
        self.core
            .try_borrow()
            .is_ok_and(|core| core.options.is_modal())
    }

    /// 面板贴边方向。
    pub fn side(&self) -> SheetSide {
        self.core
            .try_borrow()
            .map(|core| core.options.side_value())
            .unwrap_or_default()
    }

    /// 面板沿交叉轴的尺寸。
    pub fn size(&self) -> Length {
        self.core
            .try_borrow()
            .map(|core| core.options.size_value())
            .unwrap_or_else(|_| Length::em(24.0))
    }

    pub(crate) fn open_read(&self) -> Read<bool> {
        self.core
            .try_borrow()
            .map(|core| Read::from(core.view_open))
            .unwrap_or(Read::Static(false))
    }

    fn with_core<R>(&self, f: impl FnOnce(&mut SheetCore) -> R) -> R
    where
        R: Default,
    {
        match self.core.try_borrow_mut() {
            Ok(mut core) => f(&mut core),
            Err(_) => R::default(),
        }
    }
}

impl Clone for SheetController {
    fn clone(&self) -> Self {
        Self {
            core: Rc::clone(&self.core),
        }
    }
}

impl std::fmt::Debug for SheetController {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SheetController").finish_non_exhaustive()
    }
}

impl SheetCore {
    fn is_open(&self) -> bool {
        self.stack.is_open(self.id)
    }

    fn request_observation(&mut self) {
        if let Some(observation) = &self.observation {
            observation.request();
        }
    }

    /// 首帧打开状态与弹层栈对齐：声明初始打开的控制器先提交一次
    /// `SetOpen(true)`，树读、Escape 与外点因此从第一帧起就有打开的项。
    fn commit_initial_open(&mut self) {
        let Ok(desired) = self.source_read.clone().read_once() else {
            return;
        };
        if !desired || self.stack.is_open(self.id) {
            return;
        }
        let id = self.id;
        self.dispatch(PopupEvent::SetOpen {
            id,
            open: true,
            reason: ChangeReason::Imperative,
        });
    }

    fn sync_from_source(&mut self) {
        if self.open_signal.is_some() {
            return;
        }
        let Ok(desired) = self.source_read.clone().read_once() else {
            // 读源失效时保留弹层栈的已提交状态，不把故障当作关闭意图。
            return;
        };
        let id = self.id;
        self.dispatch(PopupEvent::SyncOpen {
            id,
            open: desired,
            reason: ChangeReason::Imperative,
        });
    }

    fn dispatch(&mut self, event: PopupEvent) {
        let update = self.stack.apply(event);
        self.after_update(update);
    }

    fn after_update(&mut self, update: PopupUpdate<SheetTarget>) {
        if update.is_empty() {
            return;
        }
        let (commands, changes) = update.into_parts();
        let open = self.stack.is_open(self.id);
        if self.view_open.get() != open {
            self.view_open.set(open);
        }
        for command in commands {
            if let Command::Focus(SheetTarget::Trigger) = command {
                self.focus_trigger();
            }
        }
        let mut needs_sync = false;
        for change in changes {
            match change {
                PopupChange::Opened { .. } => {
                    // 有 trigger 的非模态面板是打开它的控件的延续：焦点移进
                    // 面板，关闭时再还给 trigger。没有 trigger 时保持工具窗口
                    // 语义，不移动焦点。
                    if !self.options.is_modal() {
                        self.focus_panel();
                    }
                }
                PopupChange::Closed { reason, .. } => {
                    // 受控模式下用户原因已经由 DismissRequested 通知父级；
                    // 生命周期原因强制关闭，不回写提案，这里补一次回调让
                    // 父级可以同步自己的 open 值。
                    if self.open_signal.is_none()
                        && matches!(
                            reason,
                            zenui_behavior::popup::DismissReason::AnchorLost
                                | zenui_behavior::popup::DismissReason::AnchorHidden
                                | zenui_behavior::popup::DismissReason::WindowHidden
                                | zenui_behavior::popup::DismissReason::WindowClosed
                                | zenui_behavior::popup::DismissReason::TriggerUnmounted
                        )
                    {
                        self.notify_change(false);
                    }
                    if let Some(handler) = self.options.on_close.clone() {
                        handler.call(reason);
                    }
                }
                PopupChange::OpenRequested { .. } => {
                    self.notify_change(true);
                    needs_sync = true;
                    self.request_observation();
                }
                PopupChange::DismissRequested { .. } => {
                    self.notify_change(false);
                    needs_sync = true;
                    self.request_observation();
                }
                _ => {}
            }
        }
        if needs_sync {
            self.sync_from_source();
        }
    }

    fn notify_change(&mut self, open: bool) {
        if let Some(handler) = self.options.on_open_change.clone() {
            handler.call(open);
        }
    }

    fn focus_panel(&self) {
        if self.trigger.is_some()
            && let Some(panel) = self.panel
        {
            // 焦点失败不升级成业务失败：面板仍保持已提交的打开状态。
            let _ = panel.focus();
        }
    }

    fn focus_trigger(&self) {
        if let Some(trigger) = self.trigger {
            let _ = trigger.focus();
        }
    }
}

impl crate::overlay_shell::WindowFacts for SheetController {
    fn window_hidden(&self) {
        SheetController::window_hidden(self);
    }

    fn window_closed(&self) {
        SheetController::window_closed(self);
    }

    fn enter_finished(&self) {
        SheetController::enter_finished(self);
    }

    fn exit_finished(&self) {
        SheetController::exit_finished(self);
    }
}
