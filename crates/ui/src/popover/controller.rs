//! popover 控制器：C05 弹层栈的组件适配、打开来源收敛与嵌套级联。
//!
//! 每个控制器在 setup 期注册一个弹层项；打开/关闭阶段、dismiss 原因与
//! 命令顺序都由 [`PopupStack`] 拥有。控制器只把组件可观察的事件送入模型，
//! 并把 `Open`/`Close`/`Focus` 命令落到本地打开信号与元素引用。受控来源
//! 的用户意图只产生提案；父级回写 signal 后，控制器在本次事件入口或显式
//! [`PopoverController::sync`] 时把栈收敛到最终值。
//!
//! 嵌套 popover 由父控制器级联关闭：子控制器注册在父控制器上，父项提交
//! 关闭后子项以 `ParentClose` 强制关闭，受控子项也随父项消失并补一次
//! `on_open_change(false, details)`。每个控制器仍持有自己的弹层栈；跨控制器的模态
//! 屏障不在本层模拟。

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

use crate::overlay_shell::OpenChangeGate;

use super::options::{PopoverOpen, PopoverOptions};

/// 弹层栈里的两个命令目标；控制器把它们映射到当前绑定的元素引用。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum PopoverZone {
    /// 触发器/锚点；焦点恢复目标。
    Trigger,
    /// 面板；打开时的初始焦点目标。
    Panel,
}

/// 一次打开请求的来源；决定栈记录的原因与焦点是否移动。
///
/// 焦点规则只有一条：只有 `Hover` 不把焦点移入面板。原因由
/// [`OpenCause::reason`] 给出，四者各不相同，控制器不把它们合并。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum OpenCause {
    /// 点击或键盘激活 trigger：打开后把焦点移入面板。
    User,
    /// 键盘焦点到达 trigger：打开后把焦点移入面板。
    Focus,
    /// 指针悬停：不移动焦点。
    Hover,
    /// 控制器调用：打开后把焦点移入面板。
    Programmatic,
}

impl OpenCause {
    /// 这次打开在共享 change 词表里的原因。
    const fn reason(self) -> ChangeReason {
        match self {
            Self::User => ChangeReason::TriggerPress,
            Self::Focus => ChangeReason::TriggerFocus,
            Self::Hover => ChangeReason::TriggerHover,
            Self::Programmatic => ChangeReason::Imperative,
        }
    }
}

/// 一个 popover 实例的共享控制器。
///
/// `Clone` 共享同一份状态与弹层栈；事件处理器与组件持有同一个控制器。
/// 绑定生命周期由行为内核 [`Controller`] 管理：owner 卸载时自动解绑，
/// 卸载后的写入调用无副作用并记录诊断，只读查询不告警。
pub struct PopoverController {
    controller: Controller<RefCell<PopoverCore>>,
}

struct PopoverCore {
    stack: PopupStack<PopoverZone>,
    id: PopupId,
    options: PopoverOptions,
    /// 非受控模式的本地打开信号；受控模式为 `None`。
    open_signal: Option<Signal<bool>>,
    /// 视图绑定使用的唯一有效打开投影；两类模式都从弹层栈收敛。
    view_open: Signal<bool>,
    /// 受控来源的原始读源；观察回调与事件边界同步都读它。
    source_read: Read<bool>,
    /// 受控来源的提交观察；显式意图与 `sync()` 请求它重新交付。
    observation: Option<OpenObservation>,
    trigger: Option<ElementRef>,
    panel: Option<ElementRef>,
    initial_focus: Option<ElementRef>,
    cause: OpenCause,
    /// 最近一次 attach 的令牌；卸载令牌不匹配时不关闭新实例。
    attachment: u64,
    hover_open: bool,
    trigger_hover: bool,
    panel_hover: bool,
    /// 关闭浮层并把焦点恢复回触发器时，抑制随后那次内部焦点恢复重新触发 `PopoverTrigger::FOCUS`。
    suppress_next_trigger_focus: bool,
    /// 仅启用 `FOCUS`（不含 `CLICK`）时，指针按下已在聚焦阶段发起打开；抑制同一次按压抬起合成的指针 click 重复触发。
    suppress_next_pointer_click: bool,
    /// 触发器当前是否持有焦点；用于模态浮层判断是否应为焦点恢复布防一次性抑制。
    trigger_focused: bool,
    /// 本次打开时焦点是否位于触发器上，避免程序化打开关闭后误吞无关触发器落焦。
    opened_from_trigger_focus: bool,
    /// `on_open_change` 回调的防重入与后发取代门。
    open_gate: OpenChangeGate,
    /// 受控关闭提案等待父级异步回写 `false` 期间，保留原始来源并跳过同值 `SyncOpen(true)`。
    pending_async_close: Option<ChangeSource>,
    /// 受控打开提案等待父级异步回写 `true` 期间，保留触发成因（如 Hover/Focus）并跳过同值 `SyncOpen(false)`。
    pending_async_open: Option<OpenCause>,
    children: Vec<PopoverController>,
}

impl PopoverController {
    /// 用默认打开来源创建独立控制器；必须在挂载期（组件 setup 或窗口
    /// factory）调用。
    ///
    /// # Errors
    ///
    /// 当前没有挂载上下文或创建本地 signal 被拒绝时返回挂载错误。
    pub fn new(options: PopoverOptions) -> MountResult<Self> {
        Self::create(options)
    }

    /// 创建属于 `parent` 的嵌套控制器。
    ///
    /// 父项关闭时子项级联关闭；子控制器仍拥有自己的弹层栈与打开来源。
    ///
    /// # Errors
    ///
    /// 与 [`PopoverController::new`] 相同。
    pub fn child_of(parent: &Self, options: PopoverOptions) -> MountResult<Self> {
        let child = Self::create(options)?;
        parent.controller.read(|parent_core| {
            if let Ok(mut parent_core) = parent_core.try_borrow_mut() {
                parent_core.children.push(child.clone());
            }
        });
        Ok(child)
    }

    fn create(options: PopoverOptions) -> MountResult<Self> {
        let mut cx = mount_cx()?;
        let (open_signal, source_read) = match &options.open {
            PopoverOpen::Uncontrolled(initial) => {
                let signal = cx.signal(*initial)?;
                (Some(signal), Read::from(signal))
            }
            PopoverOpen::Controlled(signal) => (None, Read::from(*signal)),
            PopoverOpen::Computed(memo) => (None, Read::from(*memo)),
        };
        // 视图只读有效投影；受控来源的旧 `true` 不能绕过生命周期关闭。
        let view_open = match open_signal {
            Some(signal) => signal,
            None => cx.signal(source_read.clone().read_once().unwrap_or(false))?,
        };
        let ownership = if matches!(options.open, PopoverOpen::Uncontrolled(_)) {
            PopupOwnership::Uncontrolled
        } else {
            PopupOwnership::Controlled
        };
        let controlled = ownership == PopupOwnership::Controlled;
        let focus_restore = if options.is_modal() {
            // 模态作用域自己保存并恢复焦点，模型不再排入第二次恢复。
            FocusRestore::Runtime
        } else {
            FocusRestore::Trigger
        };
        let config = PopupConfig::new(PopoverZone::Panel)
            .with_trigger(PopoverZone::Trigger)
            .with_ownership(ownership)
            .with_modal(options.is_modal())
            .with_focus_restore(focus_restore)
            .with_enter_motion(options.has_enter_motion())
            .with_exit_motion(options.has_exit_motion())
            // 外点策略在控制器/挂载层执行：关闭时仍允许悬停关闭（同一
            // OutsidePress 出口），但不渲染 dismiss 层，也不接受宿主外点事件。
            .with_outside_press_dismiss(true)
            .with_escape_dismiss(options.dismisses_on_escape())
            .with_focus_loss_dismiss(options.dismisses_on_focus_loss())
            .with_anchor_hidden_dismiss(options.dismisses_on_anchor_hidden());
        let mut stack = PopupStack::new();
        let id = stack
            .register(config)
            .map_err(|_| zenui_runtime::MountError::Component("Popover"))?;
        let mut core = PopoverCore {
            stack,
            id,
            options,
            open_signal,
            view_open,
            source_read,
            observation: None,
            trigger: None,
            panel: None,
            initial_focus: None,
            cause: OpenCause::User,
            attachment: 0,
            hover_open: false,
            trigger_hover: false,
            panel_hover: false,
            suppress_next_trigger_focus: false,
            suppress_next_pointer_click: false,
            trigger_focused: false,
            opened_from_trigger_focus: false,
            open_gate: OpenChangeGate::new(),
            pending_async_close: None,
            pending_async_open: None,
            children: Vec::new(),
        };
        // 初始打开值与 Dialog/Sheet 一样在创建时提交进弹层栈：只在 signal
        // 里置真会让 close/dismiss 因栈仍处于 Closed 而被忽略。
        core.commit_initial_open();
        let _ = core.sync_from_source_collect();
        let core = Rc::new(RefCell::new(core));
        let controller = Controller::new("PopoverController");
        let token = controller.attach(&core);
        if controlled {
            let weak = Rc::downgrade(&core);
            let read = core.borrow().source_read.clone();
            let notify_ctrl = controller.clone();
            let observation = cx.observe_open(read, move |open| {
                let Some(core_rc) = weak.upgrade() else {
                    return;
                };
                let (changed, children, cascade_source) = {
                    let Ok(mut core) = core_rc.try_borrow_mut() else {
                        return;
                    };
                    if (open && core.pending_async_close.is_some() && core.stack.is_open(core.id))
                        || (!open
                            && core.pending_async_open.is_some()
                            && !core.stack.is_open(core.id))
                    {
                        (false, Vec::new(), None)
                    } else {
                        let pending_close_source = core.pending_async_close.take();
                        let pending_open_cause = core.pending_async_open.take();
                        if open && let Some(cause) = pending_open_cause {
                            core.cause = cause;
                        }
                        let id = core.id;
                        let mut ignored = Vec::new();
                        let (changed, children) = core.apply_event(
                            PopupEvent::SyncOpen {
                                id,
                                open,
                                reason: ChangeReason::Imperative,
                            },
                            &mut ignored,
                        );
                        (changed, children, pending_close_source)
                    }
                };
                if changed {
                    notify_ctrl.notify();
                }
                if !children.is_empty() {
                    cascade_children(
                        children,
                        cascade_source.or(Some(ChangeSource::Programmatic)),
                    );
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

    /// 程序化打开；受控模式只产生提案。
    pub fn open(&self) {
        self.open_with_options(ChangeOptions::new());
    }

    /// 按显式原因与来源打开；未指定原因时默认 [`ChangeReason::Imperative`]。
    pub fn open_with_options(&self, options: ChangeOptions) {
        let (reason, source) = options.resolve(ChangeReason::Imperative);
        self.controller.write("open", |core_rc| {
            let event = {
                let Ok(core) = core_rc.try_borrow() else {
                    return;
                };
                PopupEvent::RequestOpen {
                    id: core.id,
                    reason,
                }
            };
            let cause = (source == ChangeSource::Agent).then_some(ChangeSource::Agent);
            self.dispatch_change(
                event,
                Some(source),
                cause,
                Some(OpenCause::Programmatic),
                true,
            );
        });
    }

    /// trigger 被按下（click、tap 或键盘）时打开；受控模式只产生提案。
    ///
    /// 组合控件自己拥有 trigger：它们把触发按钮的激活接到这里，原因记为
    /// `TriggerPress` 而不是控制器调用。
    pub fn open_pressed(&self) {
        self.open_pressed_with_source(None);
    }

    /// trigger 被按下（click、tap 或键盘）时打开并携带输入来源；受控模式只产生提案。
    pub fn open_pressed_with_source(&self, source: Option<ChangeSource>) {
        self.controller.write("open_pressed", |_| {
            self.request_open_with(OpenCause::User, source);
        });
    }

    /// 程序化关闭；受控模式只产生提案，非模态时焦点回到触发器。
    pub fn close(&self) {
        self.close_with_options(ChangeOptions::new());
    }

    /// 按显式原因与来源关闭；未指定原因时默认 [`ChangeReason::Imperative`]。
    pub fn close_with_options(&self, options: ChangeOptions) {
        let (reason, source) = options.resolve(ChangeReason::Imperative);
        self.controller.write("close", |_| {
            self.request_close_with(reason, Some(source));
        });
    }

    /// 以指定原因关闭；受控模式只产生提案。
    pub fn close_with(&self, reason: ChangeReason) {
        self.close_with_source(reason, None);
    }

    /// 以指定原因与来源关闭；受控模式只产生提案。
    pub fn close_with_source(&self, reason: ChangeReason, source: Option<ChangeSource>) {
        self.controller.write("close", |_| {
            self.request_close_with(reason, source);
        });
    }

    /// Close 部件按下时关闭；受控模式只产生提案。
    pub fn close_pressed(&self) {
        self.close_pressed_with_source(None);
    }

    /// Close 部件按下时关闭并携带路由输入来源；受控模式只产生提案。
    pub fn close_pressed_with_source(&self, source: Option<ChangeSource>) {
        self.controller.write("close_pressed", |_| {
            self.request_close_with(ChangeReason::ClosePress, source);
        });
    }

    /// 程序化切换；只有声明 click 或 focus 触发器时生效。
    pub fn toggle(&self) {
        self.controller.write("toggle", |core_rc| {
            if !self.sync_from_source_unless_preempted(core_rc) {
                return;
            }
            let Some(should_close) = core_rc
                .try_borrow()
                .ok()
                .map(|core| core.stack.is_open(core.id))
            else {
                return;
            };
            if should_close {
                self.request_close_with(ChangeReason::Imperative, None);
            } else {
                self.request_open_with(OpenCause::Programmatic, None);
            }
        });
    }

    /// 请求重新观察受控来源；不直接用未提交读数覆写状态机。
    ///
    /// 观察在 runtime 的下一次独立结算 turn 交付；显式打开/关闭意图即使
    /// 来源值相等也会交付一次。
    pub fn sync(&self) {
        self.controller.write("sync", |core_rc| {
            if let Ok(mut core) = core_rc.try_borrow_mut() {
                core.pending_async_close = None;
                core.pending_async_open = None;
                core.request_observation();
            }
        });
    }

    /// 把焦点新位置送入模型：`inside` 表示焦点落在面板子树内。
    ///
    /// 挂载组件不自动发送该事件；需要焦点离开关闭的宿主在能解析焦点新
    /// 目标时调用。
    pub fn focus_changed(&self, inside: bool) {
        self.focus_changed_with_source(inside, None);
    }

    /// 把焦点新位置与焦点移动来源送入模型：`inside` 表示焦点落在面板子树内。
    pub fn focus_changed_with_source(&self, inside: bool, source: Option<ChangeSource>) {
        self.controller.write("focus_changed", |core_rc| {
            let allowed = core_rc.try_borrow().is_ok_and(|core| {
                !inside
                    && core.options.dismisses_on_focus_loss()
                    && !core.has_in_flight_async_open()
            });
            if !allowed {
                return;
            }
            self.dispatch_change(
                PopupEvent::FocusChanged { to: None },
                source,
                None,
                None,
                true,
            );
        });
    }

    /// 把已提交场景的锚点可见性送入模型。
    pub fn anchor_visible(&self, visible: bool) {
        self.controller.write("anchor_visible", |core_rc| {
            let preserve_plain = visible
                || core_rc
                    .try_borrow()
                    .is_ok_and(|core| core.is_open() && !core.options.dismisses_on_anchor_hidden());
            if preserve_plain {
                // `visible == true` 或打开态且 `anchor_hidden_dismiss(false)` 不触发关闭或撤销提案，
                // 走 `dispatch_plain`，保留在途受控异步开合状态与级联来源。
                self.dispatch_plain(|core| PopupEvent::AnchorVisibility {
                    id: core.id,
                    visible,
                });
                return;
            }
            let event = {
                let Ok(core) = core_rc.try_borrow() else {
                    return;
                };
                PopupEvent::AnchorVisibility {
                    id: core.id,
                    visible: false,
                }
            };
            self.dispatch_lifecycle(event, None);
        });
    }

    /// 已绑定锚点关系失效；关系不再发布时由 runtime 事实交付。
    pub fn anchor_lost(&self) {
        self.controller.write("anchor_lost", |core_rc| {
            let event = {
                let Ok(core) = core_rc.try_borrow() else {
                    return;
                };
                PopupEvent::AnchorLost { id: core.id }
            };
            self.dispatch_lifecycle(event, None);
        });
    }

    /// 已提交场景完成 overlay 进入动画；适配器从 `on:enterfinished` 送入。
    pub fn enter_finished(&self) {
        self.controller.write("enter_finished", |_| {
            self.dispatch_plain(|core| PopupEvent::EnterFinished { id: core.id });
        });
    }

    /// 已提交场景完成 overlay 退出动画；适配器从 `on:exitfinished` 送入。
    pub fn exit_finished(&self) {
        self.controller.write("exit_finished", |_| {
            self.dispatch_plain(|core| PopupEvent::ExitFinished { id: core.id });
        });
    }

    /// 窗口隐藏；宿主在窗口失去可见性时调用。
    ///
    /// 按逐项策略关闭并直接结束仍在退出的阶段：隐藏窗口不再调度帧，等待
    /// 一个不会到达的退出完成事件会留下 `Closing`。
    pub fn window_hidden(&self) {
        self.controller.write("window_hidden", |_| {
            self.dispatch_lifecycle(PopupEvent::WindowHidden, None);
        });
    }

    /// 窗口关闭；宿主在窗口关闭时调用，关闭全部打开项。
    pub fn window_closed(&self) {
        self.controller.write("window_closed", |_| {
            self.dispatch_lifecycle(PopupEvent::WindowClosed, None);
        });
    }

    /// 组件与适配器共享的选项。
    pub fn options(&self) -> PopoverOptions {
        self.controller
            .read(|core| {
                core.try_borrow()
                    .map(|core| core.options.clone())
                    .unwrap_or_default()
            })
            .unwrap_or_default()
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

    /// 把组件本次挂载的触发器、面板与初始焦点交给控制器。
    ///
    /// 返回的令牌在卸载时交给 [`PopoverController::detach`]；重挂载先
    /// attach 新令牌，旧卸载随后到达时不会关闭新实例。
    pub(crate) fn attach(
        &self,
        trigger: ElementRef,
        panel: ElementRef,
        initial_focus: Option<ElementRef>,
    ) -> u64 {
        let mut token = 0;
        let mut sync_effects = (false, Vec::new());
        let mut pending_close_source = None;
        self.controller.read(|core_rc| {
            if let Ok(mut core) = core_rc.try_borrow_mut() {
                core.attachment = core.attachment.wrapping_add(1).max(1);
                token = core.attachment;
                core.trigger = Some(trigger);
                core.panel = Some(panel);
                core.initial_focus = initial_focus;
                pending_close_source = core.pending_async_close.take();
                let pending_open_cause = core.pending_async_open.take();
                sync_effects =
                    core.sync_from_source_with_cause(pending_open_cause.unwrap_or(OpenCause::User));
            }
        });
        self.flush_sync_effects(sync_effects.0, sync_effects.1, pending_close_source);
        token
    }

    /// 解除一次挂载；令牌过期时是无操作。
    ///
    /// 只清除本次挂载的元素引用，不改变打开状态：卸载期间 signal 写入被
    /// owner cleanup 拒绝，关闭弹层栈会留下与视图信号不一致的状态。控制器
    /// 通常与组件同生命周期；需要显式收起时调用 [`PopoverController::close`]。
    pub(crate) fn detach(&self, token: u64) {
        self.controller.read(|core_rc| {
            if let Ok(mut core) = core_rc.try_borrow_mut()
                && core.attachment == token
            {
                core.trigger = None;
                core.panel = None;
                core.initial_focus = None;
            }
        });
    }

    // 触发器事件；组件在视图处理器里调用。
    pub(crate) fn trigger_click(&self, source: ChangeSource, is_pointer: bool) {
        enum Action {
            None,
            Open,
            Close,
        }
        let Some(core_rc) = self.controller.target() else {
            return;
        };
        let may_act = core_rc.try_borrow_mut().is_ok_and(|mut core| {
            let triggers = core.options.triggers;
            if triggers.contains(super::options::PopoverTrigger::CLICK) {
                core.suppress_next_pointer_click = false;
                true
            } else if triggers.contains(super::options::PopoverTrigger::FOCUS) {
                let suppressed = core.suppress_next_pointer_click;
                core.suppress_next_pointer_click = false;
                if suppressed && is_pointer {
                    return false;
                }
                !core.has_in_flight_async_close()
                    && !core.has_in_flight_async_open_for(OpenCause::Focus)
                    && (!core.is_open() || core.source_read.clone().read_once() == Ok(false))
            } else {
                core.suppress_next_pointer_click = false;
                false
            }
        });
        if !may_act {
            return;
        }
        if !self.sync_from_source_unless_preempted(&core_rc) {
            return;
        }
        let action = {
            let Ok(mut core) = core_rc.try_borrow_mut() else {
                return;
            };
            let triggers = core.options.triggers;
            if triggers.contains(super::options::PopoverTrigger::CLICK) {
                if core.hover_open && core.stack.is_open(core.id) {
                    // 悬停已经打开时，点击是“固定”而不是立即关闭；随后指针
                    // 离开不再触发悬停关闭。
                    core.hover_open = false;
                    Action::None
                } else if core.stack.is_open(core.id) || core.is_open() {
                    Action::Close
                } else {
                    Action::Open
                }
            } else if triggers.contains(super::options::PopoverTrigger::FOCUS) && !core.is_open() {
                // 只有 focus 触发器时，按下已经由 focus 打开；click 不能再把它
                // 立即切回关闭。
                Action::Open
            } else {
                Action::None
            }
        };
        match action {
            Action::None => {}
            Action::Open => self.request_open_with(OpenCause::User, Some(source)),
            Action::Close => self.request_close_with(ChangeReason::TriggerPress, Some(source)),
        }
    }

    fn handle_escape_key(&self, core_rc: &RefCell<PopoverCore>) -> bool {
        enum PreCheck {
            NoopClosed(crate::overlay_shell::OpenChangeGate),
            ConsumeOnly,
            Proceed,
        }
        let pre = match core_rc.try_borrow() {
            Ok(core) => {
                if core.has_in_flight_async_open() {
                    PreCheck::NoopClosed(core.open_gate.clone())
                } else if !core.options.dismisses_on_escape() && core.has_in_flight_async_close() {
                    PreCheck::ConsumeOnly
                } else {
                    PreCheck::Proceed
                }
            }
            Err(_) => return false,
        };
        match pre {
            PreCheck::NoopClosed(gate) => {
                gate.note_noop_target(false);
                return false;
            }
            PreCheck::ConsumeOnly => return true,
            PreCheck::Proceed => {}
        }
        if !self.sync_from_source_unless_preempted(core_rc) {
            return false;
        }
        let Some((open, dismisses_escape, gate)) = core_rc.try_borrow().ok().map(|core| {
            (
                core.is_open(),
                core.options.dismisses_on_escape(),
                core.open_gate.clone(),
            )
        }) else {
            return false;
        };
        if !open {
            gate.note_noop_target(false);
            return false;
        }
        if !dismisses_escape {
            return true;
        }
        self.dispatch_change(
            PopupEvent::Escape,
            Some(ChangeSource::Keyboard),
            None,
            None,
            false,
        );
        true
    }

    pub(crate) fn trigger_keydown(&self, key: zenui_runtime::Key) -> bool {
        if !matches!(
            key,
            zenui_runtime::Key::Escape | zenui_runtime::Key::ArrowDown
        ) {
            return false;
        }
        let Some(core_rc) = self.controller.target() else {
            return false;
        };
        if key == zenui_runtime::Key::Escape {
            return self.handle_escape_key(&core_rc);
        }
        let (allowed, focus_only_while_pending_close) = match core_rc.try_borrow() {
            Ok(core) => {
                let triggers = core.options.triggers;
                let allowed = triggers.contains(super::options::PopoverTrigger::CLICK)
                    || triggers.contains(super::options::PopoverTrigger::FOCUS);
                (allowed, allowed && core.has_in_flight_async_close())
            }
            Err(_) => return false,
        };
        if !allowed {
            return true;
        }
        if focus_only_while_pending_close {
            self.with_core(|core| {
                if core.is_open() {
                    core.focus_panel();
                }
            });
            return true;
        }
        if !self.sync_from_source_unless_preempted(&core_rc) {
            return false;
        }
        let already_open = match core_rc.try_borrow() {
            Ok(core) => core.is_open(),
            Err(_) => return false,
        };
        if !already_open {
            self.request_open_with(OpenCause::User, Some(ChangeSource::Keyboard));
        }
        self.with_core(|core| {
            if core.is_open() {
                core.focus_panel();
            }
        });
        true
    }

    pub(crate) fn panel_keydown(&self, key: zenui_runtime::Key) -> bool {
        if key != zenui_runtime::Key::Escape {
            return false;
        }
        let Some(core_rc) = self.controller.target() else {
            return false;
        };
        self.handle_escape_key(&core_rc)
    }

    pub(crate) fn trigger_pointer_enter(&self, source: ChangeSource) {
        let Some(core_rc) = self.controller.target() else {
            return;
        };
        let proceed = {
            let Ok(mut core) = core_rc.try_borrow_mut() else {
                return;
            };
            core.trigger_hover = true;
            core.options
                .triggers
                .contains(super::options::PopoverTrigger::HOVER)
                && !core.has_in_flight_async_close()
                && !core.has_in_flight_async_open_for(OpenCause::Hover)
        };
        if !proceed {
            return;
        }
        if !self.sync_from_source_unless_preempted(&core_rc) {
            return;
        }
        let should_open = core_rc.try_borrow().is_ok_and(|core| {
            core.trigger_hover
                && core
                    .options
                    .triggers
                    .contains(super::options::PopoverTrigger::HOVER)
                && !core.is_open()
        });
        if should_open {
            self.request_open_with(OpenCause::Hover, Some(source));
        }
    }

    pub(crate) fn trigger_pointer_down(&self) {
        self.with_core(|core| {
            core.suppress_next_pointer_click = false;
        });
    }

    pub(crate) fn trigger_pointer_leave(
        &self,
        source: ChangeSource,
        hover_enabled: bool,
        buttons_empty: bool,
    ) {
        let Some(core_rc) = self.controller.target() else {
            return;
        };
        let (should_close, sync_changed, sync_children) = {
            let Ok(mut core) = core_rc.try_borrow_mut() else {
                return;
            };
            if buttons_empty {
                core.suppress_next_pointer_click = false;
            }
            if !hover_enabled {
                return;
            }
            core.trigger_hover = false;
            let mut sync_changed = false;
            let mut sync_children = Vec::new();
            if !core.is_open()
                && !core.panel_hover
                && core.pending_async_open == Some(OpenCause::Hover)
            {
                core.pending_async_open = None;
                let (c, ch) = core.sync_from_source_with_cause(OpenCause::Hover);
                sync_changed = c;
                sync_children = ch;
            }
            (
                core.hover_open && !core.panel_hover,
                sync_changed,
                sync_children,
            )
        };
        self.flush_sync_effects(sync_changed, sync_children, None);
        if should_close {
            self.hover_close_with(Some(source));
        }
    }

    pub(crate) fn trigger_pointer_cancel(&self) {
        self.with_core(|core| {
            core.suppress_next_pointer_click = false;
        });
    }

    pub(crate) fn panel_pointer_enter(&self, source: ChangeSource) {
        let Some(core_rc) = self.controller.target() else {
            return;
        };
        let proceed = {
            let Ok(mut core) = core_rc.try_borrow_mut() else {
                return;
            };
            core.panel_hover = true;
            core.options
                .triggers
                .contains(super::options::PopoverTrigger::HOVER)
                && !core.has_in_flight_async_close()
                && !core.has_in_flight_async_open_for(OpenCause::Hover)
        };
        if !proceed {
            return;
        }
        if !self.sync_from_source_unless_preempted(&core_rc) {
            return;
        }
        let should_open = core_rc.try_borrow().is_ok_and(|core| {
            // 指针从触发器直接移入面板时，同一次 move 先派发触发器 leave、
            // 再派发面板 enter；leave 已经关闭时在这里把悬停打开补回来，净
            // 状态仍是打开，不会提交一帧关闭。离开到页面时没有 panel enter，
            // 关闭保持生效。
            core.panel_hover
                && core
                    .options
                    .triggers
                    .contains(super::options::PopoverTrigger::HOVER)
                && !core.is_open()
        });
        if should_open {
            self.request_open_with(OpenCause::Hover, Some(source));
        }
    }

    pub(crate) fn panel_pointer_leave(&self, source: ChangeSource) {
        let Some(core_rc) = self.controller.target() else {
            return;
        };
        let (should_close, sync_changed, sync_children) = {
            let Ok(mut core) = core_rc.try_borrow_mut() else {
                return;
            };
            core.panel_hover = false;
            let mut sync_changed = false;
            let mut sync_children = Vec::new();
            if !core.is_open()
                && !core.trigger_hover
                && core.pending_async_open == Some(OpenCause::Hover)
            {
                core.pending_async_open = None;
                let (c, ch) = core.sync_from_source_with_cause(OpenCause::Hover);
                sync_changed = c;
                sync_children = ch;
            }
            (
                core.hover_open && !core.trigger_hover,
                sync_changed,
                sync_children,
            )
        };
        self.flush_sync_effects(sync_changed, sync_children, None);
        if should_close {
            self.hover_close_with(Some(source));
        }
    }

    pub(crate) fn trigger_focused_with_origin(&self, origin: zenui_runtime::FocusOrigin) {
        let Some(core_rc) = self.controller.target() else {
            return;
        };
        let source = Some(ChangeSource::of_focus_origin(origin));
        let pointer_focus = matches!(origin, zenui_runtime::FocusOrigin::Pointer(_));
        let proceed = {
            let Ok(mut core) = core_rc.try_borrow_mut() else {
                return;
            };
            core.trigger_focused = true;
            if core.suppress_next_trigger_focus {
                core.suppress_next_trigger_focus = false;
                if source == Some(ChangeSource::Programmatic) {
                    return;
                }
            }
            let triggers = core.options.triggers;
            // 同时启用 CLICK 与 FOCUS 时，指针按下导致的聚焦由随后的抬起 click
            // 执行单次切换，避免“按下聚焦打开 + 抬起点击立刻关闭”或受控重复提案；
            // 仅启用 FOCUS 时指针按下仍按聚焦打开。
            let allow_focus_open = triggers.contains(super::options::PopoverTrigger::FOCUS)
                && !(pointer_focus && triggers.contains(super::options::PopoverTrigger::CLICK));
            allow_focus_open
                && !core.has_in_flight_async_close()
                && !core.has_in_flight_async_open_for(OpenCause::Focus)
        };
        if !proceed || !self.sync_from_source_unless_preempted(&core_rc) {
            return;
        }
        let should_open = core_rc.try_borrow_mut().is_ok_and(|mut core| {
            let open = core.trigger_focused
                && core
                    .options
                    .triggers
                    .contains(super::options::PopoverTrigger::FOCUS)
                && !core.is_open();
            if open
                && pointer_focus
                && !core
                    .options
                    .triggers
                    .contains(super::options::PopoverTrigger::CLICK)
            {
                core.suppress_next_pointer_click = true;
            }
            open
        });
        if should_open {
            self.request_open_with(OpenCause::Focus, source);
        }
    }

    pub(crate) fn trigger_blurred(&self) {
        let Some(core_rc) = self.controller.target() else {
            return;
        };
        let (sync_changed, sync_children) = {
            let Ok(mut core) = core_rc.try_borrow_mut() else {
                return;
            };
            core.trigger_focused = false;
            core.suppress_next_trigger_focus = false;
            core.suppress_next_pointer_click = false;
            if !core.is_open() && core.pending_async_open == Some(OpenCause::Focus) {
                core.pending_async_open = None;
                core.sync_from_source_with_cause(OpenCause::Focus)
            } else {
                (false, Vec::new())
            }
        };
        self.flush_sync_effects(sync_changed, sync_children, None);
    }

    /// 外点按下并携带指针来源；`outside_press_dismiss(false)` 时是静默无操作。
    pub fn outside_press_with_source(&self, source: Option<ChangeSource>) {
        self.outside_press(source);
    }

    pub(crate) fn outside_press(&self, source: Option<ChangeSource>) {
        self.controller.write("outside_press", |core_rc| {
            let allowed = core_rc.try_borrow().is_ok_and(|core| {
                core.options.dismisses_on_outside_press() && !core.has_in_flight_async_open()
            });
            if !allowed {
                return;
            }
            self.dispatch_change(
                PopupEvent::OutsidePress { hit: None },
                source,
                None,
                None,
                true,
            );
        });
    }

    fn request_open_with(&self, cause: OpenCause, source: Option<ChangeSource>) {
        let Some(id) = self
            .controller
            .read(|core| core.try_borrow().ok().map(|core| core.id))
            .flatten()
        else {
            return;
        };
        self.dispatch_change(
            PopupEvent::RequestOpen {
                id,
                reason: cause.reason(),
            },
            source,
            None,
            Some(cause),
            true,
        );
    }

    fn request_close_with(&self, reason: ChangeReason, source: Option<ChangeSource>) {
        let Some(id) = self
            .controller
            .read(|core| core.try_borrow().ok().map(|core| core.id))
            .flatten()
        else {
            return;
        };
        let cause = (source == Some(ChangeSource::Agent)).then_some(ChangeSource::Agent);
        self.dispatch_change(
            PopupEvent::RequestClose { id, reason },
            source,
            cause,
            None,
            true,
        );
    }

    fn hover_close_with(&self, source: Option<ChangeSource>) {
        let Some(id) = self
            .controller
            .read(|core| core.try_borrow().ok().map(|core| core.id))
            .flatten()
        else {
            return;
        };
        // 指针离开不是外点：外点会移动焦点并可能关闭更深的层。悬停关闭走
        // 与 tooltip 相同的 `RequestDismiss { reason: TriggerHover }` 路径，
        // 不恢复焦点，仍由弹层栈拥有唯一的关闭顺序。
        self.dispatch_change(
            PopupEvent::RequestDismiss {
                id,
                reason: ChangeReason::TriggerHover,
            },
            source,
            None,
            None,
            true,
        );
    }

    /// 受控模式下先从外部来源同步再读取打开状态；若同步通知期间被更内层请求抢占则返回 `None`。
    #[allow(dead_code)]
    pub(crate) fn sync_and_is_open(&self) -> Option<bool> {
        let core_rc = self.controller.target()?;
        if !self.sync_from_source_unless_preempted(&core_rc) {
            return None;
        }
        Some(core_rc.try_borrow().is_ok_and(|core| core.is_open()))
    }

    fn flush_sync_effects(
        &self,
        changed: bool,
        children: Vec<PopoverController>,
        cascade_source: Option<ChangeSource>,
    ) {
        if changed {
            self.controller.notify();
        }
        if !children.is_empty() {
            cascade_children(
                children,
                cascade_source.or(Some(ChangeSource::Programmatic)),
            );
        }
    }

    fn sync_from_source_unless_preempted(&self, core_rc: &RefCell<PopoverCore>) -> bool {
        let (sync_changed, sync_children, pending_close_source, gate, gate_before) = {
            let Ok(mut core) = core_rc.try_borrow_mut() else {
                return false;
            };
            let pending_close_source = core.pending_async_close.take();
            let pending_open_cause = core.pending_async_open.take();
            let gate = core.open_gate.clone();
            let gate_before = gate.generation();
            let (sync_changed, sync_children) =
                core.sync_from_source_with_cause(pending_open_cause.unwrap_or(OpenCause::User));
            (
                sync_changed,
                sync_children,
                pending_close_source,
                gate,
                gate_before,
            )
        };
        self.flush_sync_effects(sync_changed, sync_children, pending_close_source);
        gate.generation() == gate_before
    }

    fn dispatch_plain(&self, make_event: impl FnOnce(&PopoverCore) -> PopupEvent) {
        let Some(core_rc) = self.controller.target() else {
            return;
        };
        let (changed, children, cascade_source) = {
            let Ok(mut core) = core_rc.try_borrow_mut() else {
                return;
            };
            let preserve_async_pending = core.has_in_flight_async_pending();
            let (sync_changed, mut children, pending_close_source) = if preserve_async_pending {
                (false, Vec::new(), None)
            } else {
                let pending_close_source = core.pending_async_close.take();
                let pending_open_cause = core.pending_async_open.take();
                let (c, ch) =
                    core.sync_from_source_with_cause(pending_open_cause.unwrap_or(OpenCause::User));
                (c, ch, pending_close_source)
            };
            let event = make_event(&core);
            let mut ignored = Vec::new();
            let (event_changed, more) = core.apply_event(event, &mut ignored);
            children.extend(more);
            (
                sync_changed || event_changed,
                children,
                pending_close_source,
            )
        };
        self.flush_sync_effects(changed, children, cascade_source);
    }

    /// 在提交或记录提案之前调用 `on_open_change`；`details.cancel()` 在非受控下
    /// 阻止提交，在受控下撤回本次提案，同时不持有核心借用。
    fn dispatch_change(
        &self,
        event: PopupEvent,
        source: Option<ChangeSource>,
        cause: Option<ChangeSource>,
        open_cause: Option<OpenCause>,
        sync_before: bool,
    ) {
        let Some(core_rc) = self.controller.target() else {
            return;
        };
        if sync_before && !self.sync_from_source_unless_preempted(&core_rc) {
            return;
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
                let (changed, children) = {
                    let Ok(mut core) = core_rc.try_borrow_mut() else {
                        return;
                    };
                    core.pending_async_close = None;
                    core.pending_async_open = None;
                    let (changed, children) = core.sync_from_source_collect();
                    core.request_observation();
                    (changed, children)
                };
                if changed {
                    self.controller.notify();
                }
                if !children.is_empty() {
                    cascade_children(children, Some(details.source()));
                }
            }
            return;
        }
        let (changed, children) = {
            let Ok(mut core) = core_rc.try_borrow_mut() else {
                return;
            };
            if let Some(open_cause) = open_cause {
                core.cause = open_cause;
            }
            let mut ignored = Vec::new();
            let (mut changed, mut children) = core.apply_event(event, &mut ignored);
            if controlled {
                let awaiting_async_close = !target_open
                    && core.stack.is_open(core.id)
                    && core.source_read.clone().read_once() == Ok(true);
                let awaiting_async_open = target_open
                    && !core.stack.is_open(core.id)
                    && core.source_read.clone().read_once() == Ok(false);
                if awaiting_async_close {
                    core.pending_async_close = Some(details.source());
                    core.pending_async_open = None;
                } else if awaiting_async_open {
                    core.pending_async_close = None;
                    core.pending_async_open = open_cause
                        .filter(|cause| matches!(cause, OpenCause::Hover | OpenCause::Focus));
                } else {
                    core.pending_async_close = None;
                    core.pending_async_open = None;
                    let (sync_changed, sync_children) =
                        core.sync_from_source_with_cause(open_cause.unwrap_or(OpenCause::User));
                    changed |= sync_changed;
                    children.extend(sync_children);
                }
                core.request_observation();
            }
            (changed, children)
        };
        if changed {
            self.controller.notify();
        }
        if !children.is_empty() {
            cascade_children(children, Some(details.source()));
        }
    }

    /// 生命周期强制关闭：先提交关闭，再通知 `on_open_change` 并级联子控制器。
    fn dispatch_lifecycle(&self, event: PopupEvent, cause: Option<ChangeSource>) {
        let Some(core_rc) = self.controller.target() else {
            return;
        };
        let (changed, on_open_change, closes, children) = {
            let Ok(mut core) = core_rc.try_borrow_mut() else {
                return;
            };
            core.suppress_next_pointer_click = false;
            let mut closes = Vec::new();
            let (changed, mut children) = core.apply_event(event, &mut closes);
            if !closes.is_empty()
                || (!core.is_open()
                    && matches!(
                        event,
                        PopupEvent::WindowHidden
                            | PopupEvent::WindowClosed
                            | PopupEvent::AnchorLost { .. }
                            | PopupEvent::AnchorVisibility { visible: false, .. }
                            | PopupEvent::ParentClose { .. }
                    ))
            {
                core.pending_async_close = None;
                core.pending_async_open = None;
                if matches!(
                    event,
                    PopupEvent::ParentClose { .. }
                        | PopupEvent::AnchorLost { .. }
                        | PopupEvent::AnchorVisibility { visible: false, .. }
                        | PopupEvent::WindowHidden
                        | PopupEvent::WindowClosed
                ) && children.is_empty()
                {
                    children = core.live_children();
                }
            }
            (
                changed,
                core.options.on_open_change.clone(),
                closes,
                children,
            )
        };
        if changed {
            self.controller.notify();
        }
        let mut cascade_source = cause;
        for reason in closes {
            let resolved = resolve_source(reason, None, cause);
            cascade_source = Some(resolved);
            if let Some(handler) = &on_open_change {
                handler.call(false, ChangeDetails::new(reason, resolved));
            }
        }
        if !children.is_empty() {
            cascade_children(children, cascade_source);
        }
    }

    fn with_core(&self, f: impl FnOnce(&mut PopoverCore)) {
        self.controller.read(|core_rc| {
            if let Ok(mut core) = core_rc.try_borrow_mut() {
                f(&mut core);
            }
        });
    }
}

fn cascade_children(children: Vec<PopoverController>, parent_source: Option<ChangeSource>) {
    for child in children {
        let Some(core_rc) = child.controller.target() else {
            continue;
        };
        let event = {
            let Ok(core) = core_rc.try_borrow() else {
                continue;
            };
            // 父项关闭时子项随之关闭（包括受控子项），不恢复焦点；子项的
            // 原因是「父层关闭」，并沿用父项的关闭来源；未打开的子项同样
            // 经由 `ParentClose` 清除在途的受控异步打开提案。
            PopupEvent::ParentClose { id: core.id }
        };
        child.dispatch_lifecycle(event, parent_source);
    }
}

impl Clone for PopoverController {
    fn clone(&self) -> Self {
        Self {
            controller: self.controller.clone(),
        }
    }
}

impl std::fmt::Debug for PopoverController {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // 打开状态读取受控 signal，需要安装的 runtime；Debug 不能因为日志
        // 调用而 panic。
        f.debug_struct("PopoverController").finish_non_exhaustive()
    }
}

impl PopoverCore {
    fn is_open(&self) -> bool {
        // 弹层栈是唯一有效打开状态；外部来源只是受控期望。
        self.stack.is_open(self.id)
    }

    fn request_observation(&mut self) {
        if let Some(observation) = &self.observation {
            observation.request();
        }
    }

    /// 预演一次事件在弹层栈上是否会打开、关闭或产生受控提案，不修改状态。
    fn preview_change(&self, event: PopupEvent) -> Option<(bool, ChangeReason)> {
        let mut dry = self.stack.clone();
        let (_, changes) = dry.apply(event).into_parts();
        let open_reason = match event {
            PopupEvent::RequestOpen { reason, .. }
            | PopupEvent::SetOpen { reason, .. }
            | PopupEvent::SyncOpen { reason, .. } => reason,
            _ => ChangeReason::Imperative,
        };
        for change in changes {
            match change {
                PopupChange::Opened { .. } | PopupChange::OpenRequested { .. } => {
                    return Some((true, open_reason));
                }
                PopupChange::Closed { reason, .. }
                | PopupChange::DismissRequested { reason, .. } => return Some((false, reason)),
                _ => {}
            }
        }
        None
    }

    /// 把创建时的打开值提交给弹层栈。
    ///
    /// 非受控初始值已经写进本地 signal，但弹层栈仍是 `Closed`；不提交会
    /// 让首帧显示为打开、后续 `close`/dismiss 却被栈当成未打开而忽略。
    fn commit_initial_open(&mut self) {
        let Ok(desired) = self.source_read.clone().read_once() else {
            return;
        };
        if !desired || self.stack.is_open(self.id) {
            return;
        }
        let id = self.id;
        let mut ignored = Vec::new();
        let _ = self.apply_event(
            PopupEvent::SetOpen {
                id,
                open: true,
                reason: ChangeReason::Imperative,
            },
            &mut ignored,
        );
    }

    fn has_in_flight_async_close(&self) -> bool {
        self.pending_async_close.is_some()
            && self.stack.is_open(self.id)
            && self.source_read.clone().read_once() == Ok(true)
    }

    fn has_in_flight_async_open(&self) -> bool {
        self.pending_async_open.is_some()
            && !self.stack.is_open(self.id)
            && self.source_read.clone().read_once() == Ok(false)
    }

    fn has_in_flight_async_open_for(&self, cause: OpenCause) -> bool {
        self.pending_async_open == Some(cause) && self.has_in_flight_async_open()
    }

    fn has_in_flight_async_pending(&self) -> bool {
        self.has_in_flight_async_close() || self.has_in_flight_async_open()
    }

    fn sync_from_source_collect(&mut self) -> (bool, Vec<PopoverController>) {
        self.sync_from_source_with_cause(OpenCause::User)
    }

    fn sync_from_source_with_cause(&mut self, cause: OpenCause) -> (bool, Vec<PopoverController>) {
        if self.open_signal.is_some() {
            return (false, Vec::new());
        }
        let Ok(desired) = self.source_read.clone().read_once() else {
            // 读源失效时保留弹层栈的已提交状态，不把故障当作关闭意图。
            return (false, Vec::new());
        };
        let id = self.id;
        self.cause = cause;
        let mut ignored = Vec::new();
        self.apply_event(
            PopupEvent::SyncOpen {
                id,
                open: desired,
                reason: ChangeReason::Imperative,
            },
            &mut ignored,
        )
    }

    fn apply_event(
        &mut self,
        event: PopupEvent,
        closes: &mut Vec<ChangeReason>,
    ) -> (bool, Vec<PopoverController>) {
        #[cfg(test)]
        crate::test_seam::record_dispatch(event);
        let update = self.stack.apply(event);
        self.after_update(update, closes)
    }

    fn after_update(
        &mut self,
        update: PopupUpdate<PopoverZone>,
        closes: &mut Vec<ChangeReason>,
    ) -> (bool, Vec<PopoverController>) {
        #[cfg(test)]
        crate::test_seam::record(&update);
        if update.is_empty() {
            self.cause = OpenCause::User;
            return (false, Vec::new());
        }
        let (commands, changes) = update.into_parts();
        let open = self.stack.is_open(self.id);
        let mut changed = false;
        if self.view_open.get() != open {
            self.view_open.set(open);
            changed = true;
        }
        let mut open_reason = None;
        for command in commands {
            match command {
                Command::Focus(zone) => self.focus_zone(zone),
                Command::Open { reason, .. } => open_reason = Some(reason),
                _ => {}
            }
        }
        let mut cascade = Vec::new();
        for change in changes {
            match change {
                PopupChange::Opened { .. } => {
                    changed = true;
                    let is_hover_open = open_reason == Some(ChangeReason::TriggerHover)
                        || self.cause == OpenCause::Hover;
                    // 仅在真正提交打开时写入 `hover_open`，防止受控拒绝 hover 打开后污染后续程序化打开。
                    self.hover_open = is_hover_open;
                    self.suppress_next_trigger_focus = false;
                    self.suppress_next_pointer_click = false;
                    self.opened_from_trigger_focus =
                        self.trigger_focused || self.cause == OpenCause::Focus;
                    // 模态作用域在提交时自己保存当前焦点并选择初始焦点；
                    // 组件先移入面板会让 B07 认为焦点原本就在作用域内，
                    // 关闭时没有可恢复的触发者。
                    if !is_hover_open && !self.options.is_modal() {
                        self.focus_panel();
                    }
                }
                PopupChange::Closed { reason, .. } => {
                    changed = true;
                    self.hover_open = false;
                    // 模态 Popover 使用 `FocusRestore::Runtime` 由模态作用域恢复焦点，
                    // 不走 `focus_zone(Trigger)`；仅当打开前焦点确实在触发器上时才标记
                    // 一次性抑制，避免焦点回到带 `PopoverTrigger::FOCUS` 的触发器时立刻重开，
                    // 同时不误吞无关程序化打开/关闭之后的后续触发器聚焦。
                    if self.options.is_modal()
                        && self.opened_from_trigger_focus
                        && self
                            .options
                            .triggers
                            .contains(super::options::PopoverTrigger::FOCUS)
                    {
                        self.suppress_next_trigger_focus = true;
                    }
                    self.opened_from_trigger_focus = false;
                    self.suppress_next_pointer_click = false;
                    closes.push(reason);
                    cascade.extend(self.live_children());
                }
                _ => {}
            }
        }
        self.cause = OpenCause::User;
        (changed, cascade)
    }

    fn focus_zone(&mut self, zone: PopoverZone) {
        let target = match zone {
            PopoverZone::Trigger => self.trigger,
            PopoverZone::Panel => self.panel,
        };
        if let Some(target) = target {
            // 元素引用失效或不在处理器阶段时是显式错误；组件不把焦点错误
            // 升级成业务失败，仍保持已提交的打开状态。
            if target.focus().is_ok()
                && zone == PopoverZone::Trigger
                && self
                    .options
                    .triggers
                    .contains(super::options::PopoverTrigger::FOCUS)
            {
                self.suppress_next_trigger_focus = true;
            }
        }
    }

    fn focus_panel(&self) {
        if let Some(target) = self.initial_focus.or(self.panel) {
            let _ = target.focus();
        }
    }

    fn live_children(&mut self) -> Vec<PopoverController> {
        self.children.retain(PopoverController::is_attached);
        self.children.clone()
    }
}

impl crate::overlay_shell::AnchoredFacts for PopoverController {
    fn anchor_visible(&self, visible: bool) {
        PopoverController::anchor_visible(self, visible);
    }

    fn anchor_lost(&self) {
        PopoverController::anchor_lost(self);
    }

    fn enter_finished(&self) {
        PopoverController::enter_finished(self);
    }

    fn exit_finished(&self) {
        PopoverController::exit_finished(self);
    }
}
