//! 边缘面板控制器：C05 弹层栈的组件适配与受控打开收敛。
//!
//! 每次挂载由一个控制器拥有一个弹层项；打开/关闭阶段、dismiss 原因、单次
//! `Close` 与受控提案都来自 [`PopupStack`]。模态面板声明
//! `FocusRestore::Runtime`，由 B07 模态作用域保存并恢复焦点；非模态面板没有
//! 焦点作用域，关闭不移动焦点。组件没有 trigger 元素，因此模型从不自行
//! 排入焦点命令。

use std::cell::RefCell;
use std::rc::Rc;

use zenui_behavior::popup::{
    FocusRestore, PopupChange, PopupConfig, PopupEvent, PopupId, PopupOwnership, PopupStack,
    PopupUpdate,
};
use zenui_runtime::{MountResult, Read, Signal, mount_cx};
use zenui_style::Length;

use super::options::{SheetOpen, SheetOptions, SheetSide};

/// 弹层栈里的命令目标；边缘面板只渲染一个窗口框架。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum SheetTarget {
    /// 窗口框架；`Open`/`Close` 命令只用于诊断与顺序。
    Frame,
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
    /// 绑定到视图的打开读源；受控模式直接读取外部 signal/memo。
    open_read: Read<bool>,
}

impl SheetController {
    /// 创建控制器；必须在挂载期（组件 setup 或窗口 factory）调用。
    ///
    /// # Errors
    ///
    /// 当前没有挂载上下文或创建本地 signal 被拒绝时返回挂载错误。
    pub fn new(options: SheetOptions) -> MountResult<Self> {
        let cx = mount_cx()?;
        let (open_signal, open_read) = match &options.open {
            SheetOpen::Uncontrolled(initial) => {
                let signal = cx.signal(*initial)?;
                (Some(signal), Read::from(signal))
            }
            SheetOpen::Controlled(signal) => (None, Read::from(*signal)),
            SheetOpen::Computed(memo) => (None, Read::from(*memo)),
        };
        let ownership = if matches!(options.open, SheetOpen::Uncontrolled(_)) {
            PopupOwnership::Uncontrolled
        } else {
            PopupOwnership::Controlled
        };
        let modal = options.is_modal();
        let config = PopupConfig::new(SheetTarget::Frame)
            .with_ownership(ownership)
            .with_modal(modal)
            // 模态面板的焦点由 B07 作用域保存与恢复；非模态面板不移动焦点。
            .with_focus_restore(if modal {
                FocusRestore::Runtime
            } else {
                FocusRestore::None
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
        let mut core = SheetCore {
            stack,
            id,
            options,
            open_signal,
            open_read,
        };
        core.commit_initial_open();
        Ok(Self {
            core: Rc::new(RefCell::new(core)),
        })
    }

    /// 当前打开状态；受控模式读取外部来源。
    pub fn is_open(&self) -> bool {
        self.core.try_borrow().is_ok_and(|core| core.is_open())
    }

    /// 打开；受控模式只产生提案。
    pub fn open(&self) {
        self.with_core(|core| {
            core.sync_from_source();
            if core.stack.is_open(core.id) {
                return;
            }
            let id = core.id;
            core.dispatch(PopupEvent::RequestOpen { id });
        });
    }

    /// 关闭；受控模式只产生提案。关闭原因记为 `Explicit`。
    pub fn close(&self) {
        self.with_core(|core| {
            core.sync_from_source();
            if !core.stack.is_open(core.id) {
                return;
            }
            let id = core.id;
            core.dispatch(PopupEvent::RequestClose { id });
        });
    }

    /// 把弹层栈收敛到当前受控来源；外部写入 signal 后调用。
    pub fn sync(&self) {
        self.with_core(SheetCore::sync_from_source);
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
            .map(|core| core.open_read.clone())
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
        if self.open_signal.is_some() {
            // 非受控模式的弹层栈是打开状态的权威；本地 signal 只服务视图
            // 绑定，写入被阶段检查拒绝时不能改写状态事实。
            return self.stack.is_open(self.id);
        }
        self.open_read
            .clone()
            .read_once()
            .unwrap_or_else(|_| self.stack.is_open(self.id))
    }

    /// 首帧打开状态与弹层栈对齐：声明初始打开的控制器先提交一次
    /// `SetOpen(true)`，树读、Escape 与外点因此从第一帧起就有打开的项。
    fn commit_initial_open(&mut self) {
        let Ok(desired) = self.open_read.clone().read_once() else {
            return;
        };
        if !desired || self.stack.is_open(self.id) {
            return;
        }
        let id = self.id;
        self.dispatch(PopupEvent::SetOpen { id, open: true });
    }

    fn sync_from_source(&mut self) {
        if self.open_signal.is_some() {
            return;
        }
        let Ok(desired) = self.open_read.clone().read_once() else {
            // 读源失效时保留弹层栈的已提交状态，不把故障当作关闭意图。
            return;
        };
        if self.stack.is_open(self.id) == desired {
            if desired {
                // 父级重新断言打开时撤销尚未同步的关闭提案；否则被拒绝的
                // 提案会让之后同原因的用户意图不再回调父级。
                let id = self.id;
                self.dispatch(PopupEvent::SetOpen { id, open: true });
            }
            return;
        }
        let id = self.id;
        self.dispatch(PopupEvent::SetOpen { id, open: desired });
    }

    fn dispatch(&mut self, event: PopupEvent) {
        let update = self.stack.apply(event);
        self.after_update(update);
    }

    fn after_update(&mut self, update: PopupUpdate<SheetTarget>) {
        if update.is_empty() {
            return;
        }
        let (_, changes) = update.into_parts();
        if let Some(signal) = self.open_signal {
            let open = self.stack.is_open(self.id);
            if signal.get() != open {
                signal.set(open);
            }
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
                }
                PopupChange::DismissRequested { .. } => {
                    self.notify_change(false);
                    needs_sync = true;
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
