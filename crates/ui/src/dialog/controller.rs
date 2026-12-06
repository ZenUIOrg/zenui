//! Dialog 控制器：C05 弹层栈的组件适配与受控打开收敛。
//!
//! 每次挂载由一个控制器拥有一个弹层项；打开/关闭阶段、dismiss 原因、单次
//! `Close` 与受控提案都来自 [`PopupStack`]。对话框没有 trigger 元素引用：
//! 打开时的初始焦点与关闭后的焦点恢复由 B07 模态作用域按已提交语义完成，
//! 模型只声明 `FocusRestore::Runtime`，避免两条焦点路径互相覆盖。

use std::cell::RefCell;
use std::rc::Rc;

use zenui_behavior::kernel::ChangeReason;
use zenui_behavior::popup::{
    FocusRestore, PopupChange, PopupConfig, PopupEvent, PopupId, PopupOwnership, PopupStack,
    PopupUpdate,
};
use zenui_runtime::{MountResult, OpenObservation, Read, Signal, mount_cx};

use super::options::{DialogOpen, DialogOptions};

/// 弹层栈里的命令目标；对话框只渲染一个窗口框架。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum DialogTarget {
    /// 窗口框架；`Open`/`Close` 命令只用于诊断与顺序。
    Frame,
}

/// 一个 Dialog 实例的共享控制器。
///
/// `Clone` 共享同一份状态与弹层栈；事件处理器与组件持有同一个控制器。
/// 所有方法都可以在事件处理器中调用；在处理器之外调用时，写信号仍由
/// runtime 的阶段检查决定（与普通 `Signal` 写入相同）。
pub struct DialogController {
    core: Rc<RefCell<DialogCore>>,
}

struct DialogCore {
    stack: PopupStack<DialogTarget>,
    id: PopupId,
    options: DialogOptions,
    /// 非受控模式的本地打开信号；受控模式为 `None`。
    open_signal: Option<Signal<bool>>,
    /// 视图绑定使用的唯一有效打开投影。
    view_open: Signal<bool>,
    /// 受控来源的原始读源。
    source_read: Read<bool>,
    observation: Option<OpenObservation>,
}

impl DialogController {
    /// 创建控制器；必须在挂载期（组件 setup 或窗口 factory）调用。
    ///
    /// # Errors
    ///
    /// 当前没有挂载上下文或创建本地 signal 被拒绝时返回挂载错误。
    pub fn new(options: DialogOptions) -> MountResult<Self> {
        let cx = mount_cx()?;
        let (open_signal, source_read) = match &options.open {
            DialogOpen::Uncontrolled(initial) => {
                let signal = cx.signal(*initial)?;
                (Some(signal), Read::from(signal))
            }
            DialogOpen::Controlled(signal) => (None, Read::from(*signal)),
            DialogOpen::Computed(memo) => (None, Read::from(*memo)),
        };
        let view_open = match open_signal {
            Some(signal) => signal,
            None => cx.signal(source_read.clone().read_once().unwrap_or(false))?,
        };
        let ownership = if matches!(options.open, DialogOpen::Uncontrolled(_)) {
            PopupOwnership::Uncontrolled
        } else {
            PopupOwnership::Controlled
        };
        let config = PopupConfig::new(DialogTarget::Frame)
            .with_ownership(ownership)
            .with_modal(true)
            // 模态作用域自己保存并恢复焦点；模型不再排入第二次恢复。
            .with_focus_restore(FocusRestore::Runtime)
            .with_enter_motion(options.has_enter_motion())
            .with_exit_motion(options.has_exit_motion())
            // 焦点被 B07 锁在作用域内，焦点离开不是关闭原因。
            .with_focus_loss_dismiss(false)
            .with_anchor_hidden_dismiss(false)
            .with_trigger_unmount_close(false)
            .with_outside_press_dismiss(options.dismisses_on_outside_press())
            .with_escape_dismiss(options.dismisses_on_escape());
        let mut stack = PopupStack::new();
        let id = stack
            .register(config)
            .map_err(|_| zenui_runtime::MountError::Component("Dialog"))?;
        let controlled = ownership == PopupOwnership::Controlled;
        let mut core = DialogCore {
            stack,
            id,
            options,
            open_signal,
            view_open,
            source_read,
            observation: None,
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

    /// 程序化关闭；受控模式只产生提案。
    pub fn close(&self) {
        self.close_with(ChangeReason::Imperative);
    }

    /// Close 部件按下时关闭；受控模式只产生提案。
    pub fn close_pressed(&self) {
        self.close_with(ChangeReason::ClosePress);
    }

    fn close_with(&self, reason: ChangeReason) {
        self.with_core(|core| {
            if core.open_signal.is_none() {
                if core.stack.is_open(core.id) {
                    let id = core.id;
                    core.dispatch(PopupEvent::RequestClose { id, reason });
                }
                core.request_observation();
                return;
            }
            core.sync_from_source();
            if !core.stack.is_open(core.id) {
                return;
            }
            let id = core.id;
            core.dispatch(PopupEvent::RequestClose { id, reason });
        });
    }

    /// 请求重新观察受控来源；不直接用未提交读数覆写状态机。
    pub fn sync(&self) {
        self.with_core(DialogCore::request_observation);
    }

    /// 背板按下；`outside_press_dismiss(false)` 时是静默无操作。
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
    pub fn options(&self) -> DialogOptions {
        self.core
            .try_borrow()
            .map(|core| core.options.clone())
            .unwrap_or_default()
    }

    pub(crate) fn open_read(&self) -> Read<bool> {
        self.core
            .try_borrow()
            .map(|core| Read::from(core.view_open))
            .unwrap_or(Read::Static(false))
    }

    fn with_core<R>(&self, f: impl FnOnce(&mut DialogCore) -> R) -> R
    where
        R: Default,
    {
        match self.core.try_borrow_mut() {
            Ok(mut core) => f(&mut core),
            Err(_) => R::default(),
        }
    }
}

impl Clone for DialogController {
    fn clone(&self) -> Self {
        Self {
            core: Rc::clone(&self.core),
        }
    }
}

impl std::fmt::Debug for DialogController {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DialogController").finish_non_exhaustive()
    }
}

impl DialogCore {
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
        #[cfg(test)]
        crate::test_seam::record_dispatch(event);
        let update = self.stack.apply(event);
        self.after_update(update);
    }

    fn after_update(&mut self, update: PopupUpdate<DialogTarget>) {
        #[cfg(test)]
        crate::test_seam::record(&update);
        if update.is_empty() {
            return;
        }
        let (_, changes) = update.into_parts();
        let open = self.stack.is_open(self.id);
        if self.view_open.get() != open {
            self.view_open.set(open);
        }
        let mut needs_sync = false;
        for change in changes {
            match change {
                PopupChange::Closed { reason, .. } => {
                    // 受控模式下用户原因已经由 DismissRequested 通知父级；
                    // 生命周期原因强制关闭，不回写提案，这里补一次回调让
                    // 父级可以同步自己的 open 值。
                    if self.open_signal.is_none()
                        && matches!(
                            reason,
                            ChangeReason::AnchorLost
                                | ChangeReason::AnchorHidden
                                | ChangeReason::WindowHidden
                                | ChangeReason::WindowClosed
                                | ChangeReason::TriggerUnmounted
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
}

impl crate::overlay_shell::WindowFacts for DialogController {
    fn window_hidden(&self) {
        DialogController::window_hidden(self);
    }

    fn window_closed(&self) {
        DialogController::window_closed(self);
    }

    fn enter_finished(&self) {
        DialogController::enter_finished(self);
    }

    fn exit_finished(&self) {
        DialogController::exit_finished(self);
    }
}
