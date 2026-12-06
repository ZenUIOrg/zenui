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
//! `on_open_change(false)`。每个控制器仍持有自己的弹层栈；跨控制器的模态
//! 屏障不在本层模拟。

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use zenui_behavior::kernel::{ChangeReason, Command};
use zenui_behavior::popup::{
    FocusRestore, PopupChange, PopupConfig, PopupEvent, PopupId, PopupOwnership, PopupStack,
    PopupUpdate,
};
use zenui_runtime::{ElementRef, MountResult, OpenObservation, Read, Signal, mount_cx};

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
/// 所有方法都可以在事件处理器中调用；在处理器之外调用时，写信号仍由
/// runtime 的阶段检查决定（与普通 `Signal` 写入相同）。
pub struct PopoverController {
    core: Rc<RefCell<PopoverCore>>,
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
    children: Vec<Weak<RefCell<PopoverCore>>>,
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
        if let Ok(mut parent) = parent.core.try_borrow_mut() {
            parent.children.push(Rc::downgrade(&child.core));
        }
        Ok(child)
    }

    fn create(options: PopoverOptions) -> MountResult<Self> {
        let cx = mount_cx()?;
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
            children: Vec::new(),
        };
        // 初始打开值与 Dialog/Sheet 一样在创建时提交进弹层栈：只在 signal
        // 里置真会让 close/dismiss 因栈仍处于 Closed 而被忽略。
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
                    core.observed_source(open);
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

    /// 程序化打开；受控模式只产生提案。
    pub fn open(&self) {
        self.with_core(|core| core.request_open(OpenCause::Programmatic));
    }

    /// trigger 被按下（click、tap 或键盘）时打开；受控模式只产生提案。
    ///
    /// 组合控件自己拥有 trigger：它们把触发按钮的激活接到这里，原因记为
    /// `TriggerPress` 而不是控制器调用。
    pub fn open_pressed(&self) {
        self.with_core(|core| core.request_open(OpenCause::User));
    }

    /// 程序化关闭；受控模式只产生提案，非模态时焦点回到触发器。
    pub fn close(&self) {
        self.close_with(ChangeReason::Imperative);
    }

    /// 以指定原因关闭；受控模式只产生提案。
    pub fn close_with(&self, reason: ChangeReason) {
        self.with_core(|core| core.request_close(reason));
    }

    /// Close 部件按下时关闭；受控模式只产生提案。
    pub fn close_pressed(&self) {
        self.with_core(|core| core.request_close(ChangeReason::ClosePress));
    }

    /// 程序化切换；只有声明 click 或 focus 触发器时生效。
    pub fn toggle(&self) {
        self.with_core(|core| {
            if core.stack.is_open(core.id) || core.is_open() {
                core.request_close(ChangeReason::Imperative);
            } else {
                core.request_open(OpenCause::Programmatic);
            }
        });
    }

    /// 请求重新观察受控来源；不直接用未提交读数覆写状态机。
    ///
    /// 观察在 runtime 的下一次独立结算 turn 交付；显式打开/关闭意图即使
    /// 来源值相等也会交付一次。
    pub fn sync(&self) {
        self.with_core(PopoverCore::request_observation);
    }

    /// 把焦点新位置送入模型：`inside` 表示焦点落在面板子树内。
    ///
    /// 挂载组件不自动发送该事件；需要焦点离开关闭的宿主在能解析焦点新
    /// 目标时调用。
    pub fn focus_changed(&self, inside: bool) {
        self.with_core(|core| {
            core.sync_from_source();
            let to = inside.then_some(core.id);
            core.dispatch(PopupEvent::FocusChanged { to });
        });
    }

    /// 把已提交场景的锚点可见性送入模型。
    pub fn anchor_visible(&self, visible: bool) {
        self.with_core(|core| {
            core.sync_from_source();
            let id = core.id;
            core.dispatch(PopupEvent::AnchorVisibility { id, visible });
        });
    }

    /// 已绑定锚点关系失效；关系不再发布时由 runtime 事实交付。
    pub fn anchor_lost(&self) {
        self.with_core(|core| {
            core.sync_from_source();
            let id = core.id;
            core.dispatch(PopupEvent::AnchorLost { id });
        });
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

    /// 窗口隐藏；宿主在窗口失去可见性时调用。
    ///
    /// 按逐项策略关闭并直接结束仍在退出的阶段：隐藏窗口不再调度帧，等待
    /// 一个不会到达的退出完成事件会留下 `Closing`。
    pub fn window_hidden(&self) {
        self.with_core(|core| core.dispatch(PopupEvent::WindowHidden));
    }

    /// 窗口关闭；宿主在窗口关闭时调用，关闭全部打开项。
    pub fn window_closed(&self) {
        self.with_core(|core| core.dispatch(PopupEvent::WindowClosed));
    }

    /// 组件与适配器共享的选项。
    pub fn options(&self) -> PopoverOptions {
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
        if let Ok(mut core) = self.core.try_borrow_mut() {
            core.attachment = core.attachment.wrapping_add(1).max(1);
            token = core.attachment;
            core.trigger = Some(trigger);
            core.panel = Some(panel);
            core.initial_focus = initial_focus;
            core.sync_from_source();
        }
        token
    }

    /// 解除一次挂载；令牌过期时是无操作。
    ///
    /// 只清除本次挂载的元素引用，不改变打开状态：卸载期间 signal 写入被
    /// owner cleanup 拒绝，关闭弹层栈会留下与视图信号不一致的状态。控制器
    /// 通常与组件同生命周期；需要显式收起时调用 [`PopoverController::close`]。
    pub(crate) fn detach(&self, token: u64) {
        if let Ok(mut core) = self.core.try_borrow_mut()
            && core.attachment == token
        {
            core.trigger = None;
            core.panel = None;
            core.initial_focus = None;
        }
    }

    // 触发器事件；组件在视图处理器里调用。
    pub(crate) fn trigger_click(&self) {
        self.with_core(PopoverCore::toggle_from_click);
    }

    pub(crate) fn trigger_keydown(&self, key: zenui_runtime::Key) -> bool {
        self.with_core(PopoverCore::sync_from_source);
        let Some(open) = self.core.try_borrow().ok().map(|core| core.is_open()) else {
            return false;
        };
        if key == zenui_runtime::Key::Escape {
            if !open {
                return false;
            }
            self.with_core(|core| core.dispatch(PopupEvent::Escape));
            return true;
        }
        if matches!(key, zenui_runtime::Key::ArrowDown) {
            self.with_core(|core| {
                let triggers = core.options.triggers;
                if !(triggers.contains(super::options::PopoverTrigger::CLICK)
                    || triggers.contains(super::options::PopoverTrigger::FOCUS))
                {
                    return;
                }
                if !core.is_open() {
                    core.request_open(OpenCause::User);
                }
                if core.is_open() {
                    core.focus_panel();
                }
            });
            return true;
        }
        false
    }

    pub(crate) fn panel_keydown(&self, key: zenui_runtime::Key) -> bool {
        if key != zenui_runtime::Key::Escape {
            return false;
        }
        self.with_core(PopoverCore::sync_from_source);
        let Some(open) = self.core.try_borrow().ok().map(|core| core.is_open()) else {
            return false;
        };
        if !open {
            return false;
        }
        self.with_core(|core| core.dispatch(PopupEvent::Escape));
        true
    }

    pub(crate) fn trigger_pointer_enter(&self) {
        self.with_core(PopoverCore::pointer_enter_trigger);
    }

    pub(crate) fn trigger_pointer_leave(&self) {
        self.with_core(PopoverCore::pointer_leave_trigger);
    }

    pub(crate) fn panel_pointer_enter(&self) {
        self.with_core(PopoverCore::pointer_enter_panel);
    }

    pub(crate) fn panel_pointer_leave(&self) {
        self.with_core(PopoverCore::pointer_leave_panel);
    }

    pub(crate) fn trigger_focused(&self) {
        self.with_core(|core| {
            core.sync_from_source();
            if !core
                .options
                .triggers
                .contains(super::options::PopoverTrigger::FOCUS)
                || core.is_open()
            {
                return;
            }
            core.request_open(OpenCause::Focus);
        });
    }

    pub(crate) fn outside_press(&self) {
        self.with_core(|core| {
            if !core.options.dismisses_on_outside_press() {
                return;
            }
            core.sync_from_source();
            core.hover_open = false;
            core.dispatch(PopupEvent::OutsidePress { hit: None });
        });
    }

    fn with_core(&self, f: impl FnOnce(&mut PopoverCore)) {
        if let Ok(mut core) = self.core.try_borrow_mut() {
            f(&mut core);
        }
    }
}

impl Clone for PopoverController {
    fn clone(&self) -> Self {
        Self {
            core: Rc::clone(&self.core),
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

    /// 交付一次观察到的受控来源值；等值显式意图也由栈决定是否交付。
    fn observed_source(&mut self, open: bool) {
        let id = self.id;
        self.dispatch(PopupEvent::SyncOpen {
            id,
            open,
            reason: ChangeReason::Imperative,
        });
    }

    fn toggle_from_click(&mut self) {
        let triggers = self.options.triggers;
        self.sync_from_source();
        if triggers.contains(super::options::PopoverTrigger::CLICK) {
            if self.hover_open && self.stack.is_open(self.id) {
                // 悬停已经打开时，点击是“固定”而不是立即关闭；随后指针
                // 离开不再触发悬停关闭。
                self.hover_open = false;
                return;
            }
            if self.stack.is_open(self.id) || self.is_open() {
                self.hover_open = false;
                self.request_close(ChangeReason::TriggerPress);
            } else {
                self.request_open(OpenCause::User);
            }
            return;
        }
        // 只有 focus 触发器时，按下已经由 focus 打开；click 不能再把它
        // 立即切回关闭。
        if triggers.contains(super::options::PopoverTrigger::FOCUS) && !self.is_open() {
            self.request_open(OpenCause::User);
        }
    }

    fn request_open(&mut self, cause: OpenCause) {
        self.sync_from_source();
        self.cause = cause;
        self.hover_open = cause == OpenCause::Hover;
        let id = self.id;
        if self.open_signal.is_none() {
            // 受控模式：记录一次新的显式意图，即使当前已经打开也让父级
            // 收到一次提案回调；最终值由随后的观察决定。
            self.dispatch(PopupEvent::RequestOpen {
                id,
                reason: cause.reason(),
            });
            self.request_observation();
            return;
        }
        if self.stack.is_open(id) {
            return;
        }
        self.dispatch(PopupEvent::RequestOpen {
            id,
            reason: cause.reason(),
        });
    }

    fn request_close(&mut self, reason: ChangeReason) {
        self.sync_from_source();
        if !self.stack.is_open(self.id) {
            return;
        }
        let id = self.id;
        self.dispatch(PopupEvent::RequestClose { id, reason });
        if self.open_signal.is_none() {
            self.request_observation();
        }
    }

    fn hover_close(&mut self) {
        self.sync_from_source();
        self.hover_open = false;
        // 指针离开不是外点：外点会移动焦点并可能关闭更深的层。悬停关闭走
        // 与 tooltip 相同的 `RequestDismiss { reason: TriggerHover }` 路径，
        // 不恢复焦点，仍由弹层栈拥有唯一的关闭顺序。
        self.dispatch(PopupEvent::RequestDismiss {
            id: self.id,
            reason: ChangeReason::TriggerHover,
        });
    }

    fn pointer_enter_trigger(&mut self) {
        self.trigger_hover = true;
        if !self
            .options
            .triggers
            .contains(super::options::PopoverTrigger::HOVER)
            || self.is_open()
        {
            return;
        }
        self.request_open(OpenCause::Hover);
    }

    fn pointer_leave_trigger(&mut self) {
        self.trigger_hover = false;
        if self.hover_open && !self.panel_hover {
            self.hover_close();
        }
    }

    fn pointer_enter_panel(&mut self) {
        self.panel_hover = true;
        // 指针从触发器直接移入面板时，同一次 move 先派发触发器 leave、
        // 再派发面板 enter；leave 已经关闭时在这里把悬停打开补回来，净
        // 状态仍是打开，不会提交一帧关闭。离开到页面时没有 panel enter，
        // 关闭保持生效。
        if self
            .options
            .triggers
            .contains(super::options::PopoverTrigger::HOVER)
            && !self.is_open()
        {
            self.request_open(OpenCause::Hover);
        }
    }

    fn pointer_leave_panel(&mut self) {
        self.panel_hover = false;
        if self.hover_open && !self.trigger_hover {
            self.hover_close();
        }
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
        self.cause = OpenCause::User;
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

    fn after_update(&mut self, update: PopupUpdate<PopoverZone>) {
        #[cfg(test)]
        crate::test_seam::record(&update);
        if update.is_empty() {
            return;
        }
        let (commands, changes) = update.into_parts();
        let open = self.stack.is_open(self.id);
        if self.view_open.get() != open {
            self.view_open.set(open);
        }
        for command in commands {
            if let Command::Focus(zone) = command {
                self.focus_zone(zone);
            }
        }
        let mut needs_sync = false;
        for change in changes {
            match change {
                PopupChange::Opened { .. } => {
                    // 模态作用域在提交时自己保存当前焦点并选择初始焦点；
                    // 组件先移入面板会让 B07 认为焦点原本就在作用域内，
                    // 关闭时没有可恢复的触发者。
                    if self.cause != OpenCause::Hover && !self.options.is_modal() {
                        self.focus_panel();
                    }
                }
                PopupChange::Closed { reason, .. } => {
                    self.hover_open = false;
                    // 受控模式下用户原因已经由 DismissRequested 通知父级；
                    // 生命周期原因（锚点、窗口、父层关闭）强制关闭，不回写
                    // 提案，这里补一次回调让父级可以同步自己的 open 值。
                    // 父层关闭同样要通知：受控子项的外部 open 信号不会自己
                    // 变 false，父级没有这次回调就无从收敛。
                    if self.open_signal.is_none()
                        && matches!(
                            reason,
                            ChangeReason::AnchorLost
                                | ChangeReason::AnchorHidden
                                | ChangeReason::WindowHidden
                                | ChangeReason::WindowClosed
                                | ChangeReason::TriggerUnmounted
                                | ChangeReason::ParentClose
                        )
                    {
                        self.notify_change(false);
                    }
                    self.close_children();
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
        self.cause = OpenCause::User;
        if needs_sync {
            self.sync_from_source();
        }
    }

    fn notify_change(&mut self, open: bool) {
        if let Some(handler) = self.options.on_open_change.clone() {
            handler.call(open);
        }
    }

    fn focus_zone(&self, zone: PopoverZone) {
        let target = match zone {
            PopoverZone::Trigger => self.trigger,
            PopoverZone::Panel => self.panel,
        };
        if let Some(target) = target {
            // 元素引用失效或不在处理器阶段时是显式错误；组件不把焦点错误
            // 升级成业务失败，仍保持已提交的打开状态。
            let _ = target.focus();
        }
    }

    fn focus_panel(&self) {
        if let Some(target) = self.initial_focus.or(self.panel) {
            let _ = target.focus();
        }
    }

    fn close_children(&mut self) {
        let live: Vec<Rc<RefCell<PopoverCore>>> =
            self.children.iter().filter_map(Weak::upgrade).collect();
        self.children.retain(|child| child.strong_count() > 0);
        for child in live {
            if let Ok(mut child) = child.try_borrow_mut()
                && child.stack.is_open(child.id)
            {
                // 父项关闭时子项随之关闭（包括受控子项），不恢复焦点；子项的
                // 原因是「父层关闭」，不是锚点失效。
                let id = child.id;
                child.dispatch(PopupEvent::ParentClose { id });
            }
        }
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
