//! 边缘面板控制器：C05 弹层栈的组件适配与受控打开收敛。
//!
//! 每次挂载由一个控制器拥有一个弹层项；打开/关闭阶段、dismiss 原因、单次
//! `Close` 与受控提案都来自 [`PopupStack`]。模态面板声明
//! `FocusRestore::Runtime`，由 B07 模态作用域保存并恢复焦点；非模态面板没有
//! 焦点作用域，关闭不移动焦点。组件没有 trigger 元素，因此模型从不自行
//! 排入焦点命令。

use std::cell::RefCell;
use std::rc::Rc;

use zenui_behavior::kernel::{
    ChangeDetails, ChangeOptions, ChangeReason, ChangeSource, Command, Controller,
    ControllerDiagnostic, ControllerSubscription, resolve_source,
};
use zenui_behavior::popup::{
    FocusRestore, PopupChange, PopupConfig, PopupEvent, PopupId, PopupOwnership, PopupStack,
    PopupUpdate,
};
use zenui_runtime::{ElementRef, MountResult, OpenObservation, Read, Signal, mount_cx};
use zenui_style::Length;

use crate::overlay_shell::OpenChangeGate;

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
/// 绑定生命周期由行为内核 [`Controller`] 管理：owner 卸载时自动解绑，
/// 卸载后的写入调用无副作用并记录诊断，只读查询不告警。
pub struct SheetController {
    controller: Controller<RefCell<SheetCore>>,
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
    open_gate: OpenChangeGate,
    /// 受控关闭提案后父级尚未同步写回 `false`：保留弹层栈里的待消费关闭原因直到延迟写回或新操作到来。
    pending_async_close: bool,
}

impl SheetController {
    /// 创建控制器；必须在挂载期（组件 setup 或窗口 factory）调用。
    ///
    /// # Errors
    ///
    /// 当前没有挂载上下文或创建本地 signal 被拒绝时返回挂载错误。
    pub fn new(options: SheetOptions) -> MountResult<Self> {
        let mut cx = mount_cx()?;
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
            open_gate: OpenChangeGate::new(),
            pending_async_close: false,
        };
        core.commit_initial_open();
        let mut initial_closes = Vec::new();
        core.sync_from_source(&mut initial_closes);
        let core = Rc::new(RefCell::new(core));
        let controller = Controller::new("SheetController");
        let token = controller.attach(&core);
        if controlled {
            let weak = Rc::downgrade(&core);
            let read = core.borrow().source_read.clone();
            let notify_ctrl = controller.clone();
            let observation = cx.observe_open(read, move |open| {
                let Some(core_rc) = weak.upgrade() else {
                    return;
                };
                let (changed, on_close, closes) = {
                    let Ok(mut core) = core_rc.try_borrow_mut() else {
                        return;
                    };
                    if open && core.pending_async_close && core.stack.is_open(core.id) {
                        (false, None, Vec::new())
                    } else {
                        core.pending_async_close = false;
                        let id = core.id;
                        let mut closes = Vec::new();
                        let changed = core.apply_event(
                            PopupEvent::SyncOpen {
                                id,
                                open,
                                reason: ChangeReason::Imperative,
                            },
                            &mut closes,
                        );
                        (changed, core.options.on_close.clone(), closes)
                    }
                };
                if changed {
                    notify_ctrl.notify();
                }
                if let Some(handler) = on_close {
                    for reason in closes {
                        handler.call(reason);
                    }
                }
            })?;
            core.borrow_mut().observation = Some(observation);
        }
        let detach_ctrl = controller.clone();
        let keep_core = Rc::clone(&core);
        cx.on_cleanup(move || {
            detach_ctrl.detach(token);
            drop(keep_core);
        })?;
        Ok(Self { controller })
    }

    /// 当前是否绑定到存活的组件/挂载 owner。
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

    /// 当前已提交的有效打开状态（受控模式经弹层栈同步后的有效值）。
    pub fn is_open(&self) -> bool {
        self.controller
            .read(|core| core.try_borrow().is_ok_and(|core| core.is_open()))
            .unwrap_or(false)
    }

    /// 打开；受控模式只产生提案。
    pub fn open(&self) {
        self.open_with_options(ChangeOptions::new());
    }

    /// 按显式原因与来源打开；未指定原因时默认 [`ChangeReason::Imperative`]。
    pub fn open_with_options(&self, options: ChangeOptions) {
        let (reason, source) = options.resolve(ChangeReason::Imperative);
        self.controller.write("open", |_| {
            self.request_open_with(reason, Some(source));
        });
    }

    /// 程序化关闭；受控模式只产生提案。
    pub fn close(&self) {
        self.close_with_options(ChangeOptions::new());
    }

    /// 按显式原因与来源关闭；未指定原因时默认 [`ChangeReason::Imperative`]。
    pub fn close_with_options(&self, options: ChangeOptions) {
        let (reason, source) = options.resolve(ChangeReason::Imperative);
        self.controller.write("close", |_| {
            self.close_with(reason, Some(source));
        });
    }

    /// Close 部件按下时关闭；受控模式只产生提案。
    pub fn close_pressed(&self) {
        self.close_pressed_with_source(None);
    }

    /// Close 部件按下时关闭并携带路由输入来源；受控模式只产生提案。
    pub fn close_pressed_with_source(&self, source: Option<ChangeSource>) {
        self.controller.write("close_pressed", |_| {
            self.close_with(ChangeReason::ClosePress, source);
        });
    }

    fn request_open_with(&self, reason: ChangeReason, source: Option<ChangeSource>) {
        let Some(id) = self
            .controller
            .read(|core| core.try_borrow().ok().map(|core| core.id))
            .flatten()
        else {
            return;
        };
        self.dispatch_change(PopupEvent::RequestOpen { id, reason }, source, true);
    }

    fn close_with(&self, reason: ChangeReason, source: Option<ChangeSource>) {
        let Some(id) = self
            .controller
            .read(|core| core.try_borrow().ok().map(|core| core.id))
            .flatten()
        else {
            return;
        };
        self.dispatch_change(PopupEvent::RequestClose { id, reason }, source, true);
    }

    /// 把组件本次挂载的触发器与面板交给控制器。
    ///
    /// 返回的令牌在卸载时交给 [`SheetController::detach`]；重挂载先 attach
    /// 新令牌，旧卸载随后到达时不会清掉新实例的引用。
    pub(crate) fn attach(&self, trigger: Option<ElementRef>, panel: ElementRef) -> u64 {
        let mut token = 0;
        self.controller.read(|core| {
            if let Ok(mut core) = core.try_borrow_mut() {
                core.attachment = core.attachment.wrapping_add(1).max(1);
                token = core.attachment;
                core.trigger = trigger;
                core.panel = Some(panel);
            }
        });
        token
    }

    /// 解除一次挂载；令牌过期时是无操作。
    pub(crate) fn detach(&self, token: u64) {
        self.controller.read(|core| {
            if let Ok(mut core) = core.try_borrow_mut()
                && core.attachment == token
            {
                core.trigger = None;
                core.panel = None;
            }
        });
    }

    /// 请求重新观察受控来源；不直接用未提交读数覆写状态机。
    pub fn sync(&self) {
        self.controller.write("sync", |core| {
            if let Ok(mut core) = core.try_borrow_mut() {
                core.pending_async_close = false;
                core.request_observation();
            }
        });
    }

    /// 背板或 dismiss 层按下；外点关闭关闭时是静默无操作。
    pub fn outside_press(&self) {
        self.outside_press_with_source(None);
    }

    /// 背板或 dismiss 层按下并携带指针来源；外点关闭关闭时是静默无操作。
    pub fn outside_press_with_source(&self, source: Option<ChangeSource>) {
        self.controller.write("outside_press", |core| {
            let allowed = core
                .try_borrow()
                .ok()
                .is_some_and(|core| core.options.dismisses_on_outside_press());
            if !allowed {
                return;
            }
            self.dispatch_change(PopupEvent::OutsidePress { hit: None }, source, true);
        });
    }

    /// Escape；只有逻辑打开时消费。返回是否消费这次按键。
    pub fn escape(&self) -> bool {
        self.escape_with_source(None)
    }

    /// Escape 并携带键盘来源；只有逻辑打开时消费。返回是否消费这次按键。
    pub fn escape_with_source(&self, source: Option<ChangeSource>) -> bool {
        let Some(core_rc) = self.controller.target() else {
            self.controller.write("escape", |_| {});
            return false;
        };
        let preserve_async_close = core_rc.try_borrow().is_ok_and(|core| {
            !core.options.dismisses_on_escape()
                && core.pending_async_close
                && core.stack.is_open(core.id)
                && core.source_read.clone().read_once() == Ok(true)
        });
        if preserve_async_close {
            return true;
        }
        let (synced, pre_closes, on_close, gate, gate_before) = {
            let Ok(mut core) = core_rc.try_borrow_mut() else {
                return false;
            };
            core.pending_async_close = false;
            let gate = core.open_gate.clone();
            let gate_before = gate.generation();
            let mut pre_closes = Vec::new();
            let synced = core.sync_from_source(&mut pre_closes);
            (
                synced,
                pre_closes,
                core.options.on_close.clone(),
                gate,
                gate_before,
            )
        };
        if synced {
            self.controller.notify();
        }
        if let Some(handler) = on_close {
            for reason in pre_closes {
                handler.call(reason);
            }
        }
        if gate.generation() != gate_before {
            return false;
        }
        let Some((is_open, dismisses_escape)) = core_rc.try_borrow().ok().map(|core| {
            (
                core.stack.is_open(core.id),
                core.options.dismisses_on_escape(),
            )
        }) else {
            return false;
        };
        if !is_open {
            gate.note_noop_target(false);
            return false;
        }
        if !dismisses_escape {
            return true;
        }
        self.dispatch_change(PopupEvent::Escape, source, false);
        true
    }

    /// 窗口隐藏；宿主在窗口失去可见性时调用。
    pub fn window_hidden(&self) {
        self.controller.write("window_hidden", |_| {
            self.dispatch_lifecycle(PopupEvent::WindowHidden);
        });
    }

    /// 已提交场景完成 overlay 进入动画；适配器从 `on:enterfinished` 送入。
    pub fn enter_finished(&self) {
        self.controller.write("enter_finished", |_| {
            self.dispatch_plain(|core| {
                let id = core.id;
                PopupEvent::EnterFinished { id }
            });
        });
    }

    /// 已提交场景完成 overlay 退出动画；适配器从 `on:exitfinished` 送入。
    pub fn exit_finished(&self) {
        self.controller.write("exit_finished", |_| {
            self.dispatch_plain(|core| {
                let id = core.id;
                PopupEvent::ExitFinished { id }
            });
        });
    }

    /// 窗口关闭；宿主在窗口关闭时调用，关闭打开项。
    pub fn window_closed(&self) {
        self.controller.write("window_closed", |_| {
            self.dispatch_lifecycle(PopupEvent::WindowClosed);
        });
    }

    fn dispatch_plain(&self, make_event: impl FnOnce(&SheetCore) -> PopupEvent) {
        let Some(core_rc) = self.controller.target() else {
            return;
        };
        let (changed, on_close, closes) = {
            let Ok(mut core) = core_rc.try_borrow_mut() else {
                return;
            };
            let mut closes = Vec::new();
            let preserve_async_close = core.pending_async_close
                && core.stack.is_open(core.id)
                && core.source_read.clone().read_once() == Ok(true);
            let mut changed = if preserve_async_close {
                false
            } else {
                core.pending_async_close = false;
                core.sync_from_source(&mut closes)
            };
            let event = make_event(&core);
            changed |= core.apply_event(event, &mut closes);
            (changed, core.options.on_close.clone(), closes)
        };
        if changed {
            self.controller.notify();
        }
        if let Some(handler) = on_close {
            for reason in closes {
                handler.call(reason);
            }
        }
    }

    /// 在提交或记录提案之前调用 `on_open_change`；`details.cancel()` 阻止提交
    /// 或撤回本次提案，同时不持有核心借用。
    fn dispatch_change(&self, event: PopupEvent, source: Option<ChangeSource>, sync_before: bool) {
        let Some(core_rc) = self.controller.target() else {
            return;
        };
        if sync_before {
            let (synced, on_close, pre_closes, gate, gate_before) = {
                let Ok(mut core) = core_rc.try_borrow_mut() else {
                    return;
                };
                core.pending_async_close = false;
                let gate = core.open_gate.clone();
                let gate_before = gate.generation();
                let mut pre_closes = Vec::new();
                let synced = core.sync_from_source(&mut pre_closes);
                (
                    synced,
                    core.options.on_close.clone(),
                    pre_closes,
                    gate,
                    gate_before,
                )
            };
            if synced {
                self.controller.notify();
            }
            if let Some(handler) = &on_close {
                for reason in pre_closes {
                    handler.call(reason);
                }
            }
            // 同步通知期间若订阅者或关闭回调重入了更新的开合请求，外层事件已过期，立即放弃。
            if gate.generation() != gate_before {
                return;
            }
        }
        let (preview, controlled, on_open_change, gate) = {
            let Ok(mut core) = core_rc.try_borrow_mut() else {
                return;
            };
            let preview = core.preview_change(event);
            let controlled = core.open_signal.is_none();
            if preview.is_none() {
                core.open_gate.note_noop_event(event);
                if controlled {
                    core.request_observation();
                }
            }
            (
                preview,
                controlled,
                core.options.on_open_change.clone(),
                core.open_gate.clone(),
            )
        };
        let Some((target_open, reason)) = preview else {
            return;
        };
        let Some(scope) = gate.enter(target_open) else {
            return;
        };
        let cause = (source == Some(ChangeSource::Agent)).then_some(ChangeSource::Agent);
        let details = ChangeDetails::new(reason, resolve_source(reason, source, cause));
        if let Some(handler) = on_open_change {
            handler.call(target_open, details.clone());
        }
        let superseded = scope.is_superseded();
        drop(scope);
        if superseded {
            return;
        }
        if details.is_canceled() {
            if controlled {
                let (changed, on_close, closes) = {
                    let Ok(mut core) = core_rc.try_borrow_mut() else {
                        return;
                    };
                    core.pending_async_close = false;
                    let mut closes = Vec::new();
                    let changed = core.sync_from_source(&mut closes);
                    core.request_observation();
                    (changed, core.options.on_close.clone(), closes)
                };
                if changed {
                    self.controller.notify();
                }
                if let Some(handler) = on_close {
                    for reason in closes {
                        handler.call(reason);
                    }
                }
            }
            return;
        }
        let (changed, on_close, closes) = {
            let Ok(mut core) = core_rc.try_borrow_mut() else {
                return;
            };
            let mut closes = Vec::new();
            let mut changed = core.apply_event(event, &mut closes);
            if controlled {
                let awaiting_async_close = !target_open
                    && core.stack.is_open(core.id)
                    && core.source_read.clone().read_once() == Ok(true);
                if awaiting_async_close {
                    core.pending_async_close = true;
                } else {
                    core.pending_async_close = false;
                    changed |= core.sync_from_source(&mut closes);
                }
                core.request_observation();
            }
            (changed, core.options.on_close.clone(), closes)
        };
        if changed {
            self.controller.notify();
        }
        if let Some(handler) = on_close {
            for reason in closes {
                handler.call(reason);
            }
        }
    }

    /// 生命周期强制关闭：先提交关闭，再通知 `on_open_change` 与 `on_close`。
    fn dispatch_lifecycle(&self, event: PopupEvent) {
        let Some(core_rc) = self.controller.target() else {
            return;
        };
        let (changed, on_open_change, on_close, closes) = {
            let Ok(mut core) = core_rc.try_borrow_mut() else {
                return;
            };
            let mut closes = Vec::new();
            let changed = core.apply_event(event, &mut closes);
            if !closes.is_empty() || !core.stack.is_open(core.id) {
                core.pending_async_close = false;
            }
            (
                changed,
                core.options.on_open_change.clone(),
                core.options.on_close.clone(),
                closes,
            )
        };
        if changed {
            self.controller.notify();
        }
        for reason in closes {
            if let Some(handler) = &on_open_change {
                let details = ChangeDetails::new(reason, resolve_source(reason, None, None));
                handler.call(false, details);
            }
            if let Some(handler) = &on_close {
                handler.call(reason);
            }
        }
    }

    /// 组件与适配器共享的选项。
    pub fn options(&self) -> SheetOptions {
        self.controller
            .read(|core| {
                core.try_borrow()
                    .map(|core| core.options.clone())
                    .unwrap_or_default()
            })
            .unwrap_or_default()
    }

    /// 面板是否模态；决定 B07 作用域与 dismiss 默认值。
    pub fn is_modal(&self) -> bool {
        self.controller
            .read(|core| core.try_borrow().is_ok_and(|core| core.options.is_modal()))
            .unwrap_or(false)
    }

    /// 面板贴边方向。
    pub fn side(&self) -> SheetSide {
        self.controller
            .read(|core| {
                core.try_borrow()
                    .map(|core| core.options.side_value())
                    .unwrap_or_default()
            })
            .unwrap_or_default()
    }

    /// 面板沿交叉轴的尺寸。
    pub fn size(&self) -> Length {
        self.controller
            .read(|core| {
                core.try_borrow()
                    .map(|core| core.options.size_value())
                    .unwrap_or_else(|_| Length::em(24.0))
            })
            .unwrap_or_else(|| Length::em(24.0))
    }

    pub(crate) fn open_read(&self) -> Read<bool> {
        self.controller
            .read(|core| {
                core.try_borrow()
                    .map(|core| Read::from(core.view_open))
                    .unwrap_or(Read::Static(false))
            })
            .unwrap_or(Read::Static(false))
    }
}

impl Clone for SheetController {
    fn clone(&self) -> Self {
        Self {
            controller: self.controller.clone(),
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
        let mut ignored = Vec::new();
        self.apply_event(
            PopupEvent::SetOpen {
                id,
                open: true,
                reason: ChangeReason::Imperative,
            },
            &mut ignored,
        );
    }

    fn sync_from_source(&mut self, closes: &mut Vec<ChangeReason>) -> bool {
        if self.open_signal.is_some() {
            return false;
        }
        let Ok(desired) = self.source_read.clone().read_once() else {
            // 读源失效时保留弹层栈的已提交状态，不把故障当作关闭意图。
            return false;
        };
        let id = self.id;
        self.apply_event(
            PopupEvent::SyncOpen {
                id,
                open: desired,
                reason: ChangeReason::Imperative,
            },
            closes,
        )
    }

    /// 在克隆栈上试跑一次事件，确认它是否会产生一次可取消的打开/关闭变化。
    fn preview_change(&self, event: PopupEvent) -> Option<(bool, ChangeReason)> {
        let mut preview = self.stack.clone();
        let update = preview.apply(event);
        for change in update.changes() {
            match change {
                PopupChange::Opened { .. } | PopupChange::OpenRequested { .. } => {
                    let reason = match event {
                        PopupEvent::RequestOpen { reason, .. } => reason,
                        _ => ChangeReason::Imperative,
                    };
                    return Some((true, reason));
                }
                PopupChange::Closed { reason, .. }
                | PopupChange::DismissRequested { reason, .. } => {
                    return Some((false, *reason));
                }
                _ => {}
            }
        }
        None
    }

    fn apply_event(&mut self, event: PopupEvent, closes: &mut Vec<ChangeReason>) -> bool {
        let update = self.stack.apply(event);
        self.after_update(update, closes)
    }

    fn after_update(
        &mut self,
        update: PopupUpdate<SheetTarget>,
        closes: &mut Vec<ChangeReason>,
    ) -> bool {
        if update.is_empty() {
            return false;
        }
        let (commands, changes) = update.into_parts();
        let open = self.stack.is_open(self.id);
        let mut changed = false;
        if self.view_open.get() != open {
            self.view_open.set(open);
            changed = true;
        }
        for command in commands {
            if let Command::Focus(SheetTarget::Trigger) = command {
                self.focus_trigger();
            }
        }
        for change in changes {
            match change {
                PopupChange::Opened { .. } => {
                    changed = true;
                    // 有 trigger 的非模态面板是打开它的控件的延续：焦点移进
                    // 面板，关闭时再还给 trigger。没有 trigger 时保持工具窗口
                    // 语义，不移动焦点。
                    if !self.options.is_modal() {
                        self.focus_panel();
                    }
                }
                PopupChange::Closed { reason, .. } => {
                    changed = true;
                    closes.push(reason);
                }
                _ => {}
            }
        }
        changed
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
