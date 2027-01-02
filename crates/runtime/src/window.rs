//! 窗口目录、窗口 activation 与关闭协议。
//!
//! 目录用 [`WindowSpec`] 声明窗口、主窗口、关闭策略与确认窗口角色；
//! [`Runtime::declare_windows`](crate::Runtime::declare_windows) 校验并接受
//! 它。[`WindowCtx`] 是一次打开的身份：旧 activation 的交付与请求在关闭
//! 后失效，重新打开产生新的 activation。`Confirm` 关闭先创建 close epoch，
//! 由父窗口的关闭处理器与声明的确认窗口给出 Allow/Deny。

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::marker::PhantomData;
use std::path::PathBuf;
use std::rc::Rc;

use crate::menu::{
    CommandError, CommandEvent, MENU_ITEM_LIMIT, MenuCommand, MenuCommandState, MenuShortcut,
    MenuSpec, ShortcutError,
};
use crate::runtime::{ContextMenuError, EventTarget, TurnReport};
use crate::task::TaskScope;
use zenui_asset::WindowIcon;
use zenui_presentation::{Appearance, NodeId};
use zenui_view::WindowTarget;
use zenui_view::{
    HandlerOutcome, IntoHandlerOutcome, KeyEvent, MountError, MountPlan, MountResult,
};

/// 窗口激活令牌定义位于 `zenui-view`；这里保持 `crate::window::ActivationId` 路径。
pub use zenui_view::ActivationId;

/// 一次窗口打开的 identity；它不等于目录键，也不保证窗口仍然存活。
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct WindowCtx {
    pub(crate) runtime: u32,
    pub(crate) key: &'static str,
    pub(crate) activation: u32,
    pub(crate) owner: u32,
    id: ActivationId,
    _not_send: PhantomData<*const ()>,
}

impl WindowCtx {
    pub(crate) const fn new(
        runtime: u32,
        key: &'static str,
        activation: u32,
        owner: u32,
        id: ActivationId,
    ) -> Self {
        Self {
            runtime,
            key,
            activation,
            owner,
            id,
            _not_send: PhantomData,
        }
    }

    /// 目录中声明的稳定窗口键。
    ///
    /// 键不是 activation：同一键重新打开会产生新的 activation，旧
    /// `WindowCtx` 随之失效。宿主用它选择原生窗口与菜单声明。
    pub const fn key(self) -> &'static str {
        self.key
    }

    /// 目录键之外的打开代际；旧 activation 的结果不得命中重新打开的窗口。
    pub const fn activation(self) -> u32 {
        self.activation
    }

    /// 创建这个窗口的 runtime 身份；NodeId 携带同一个值。
    pub const fn runtime_id(self) -> u32 {
        self.runtime
    }

    /// runtime 全局唯一的窗口令牌；`activation()` 是它的打开代际。
    pub const fn activation_id(self) -> ActivationId {
        self.id
    }

    /// 窗口 activation 拥有的工作：关闭后交付被取消。
    pub const fn task_scope(self) -> TaskScope {
        TaskScope::for_window(self.runtime, self)
    }

    /// 应用所有权的工作：窗口关闭后仍可提交共享模型。
    pub const fn app_task_scope(self) -> TaskScope {
        TaskScope::app(self.runtime)
    }

    /// 当前应用外观；在 memo 计算期间读取会建立依赖。
    pub fn appearance(self) -> Result<Appearance, WindowError> {
        crate::context::with_state_of(self.runtime, |state| {
            if !state.window_is_live(self.key, self.activation, self.owner) {
                return Err(WindowError::Stale);
            }
            Ok(state.read_appearance())
        })
    }

    /// 设置应用外观；窗口已关闭时拒绝。
    pub fn set_appearance(self, appearance: Appearance) -> Result<(), WindowError> {
        crate::context::with_state_of(self.runtime, |state| {
            if !state.window_is_live(self.key, self.activation, self.owner) {
                return Err(WindowError::Stale);
            }
            state.set_appearance(appearance);
            Ok(())
        })
    }

    /// 当前窗口的 `:focus-visible` 状态；键盘/无障碍获焦为真，指针按压为假。
    pub fn focus_visible(self) -> Result<bool, WindowError> {
        crate::context::with_state_of(self.runtime, |state| {
            if !state.window_is_live(self.key, self.activation, self.owner) {
                return Err(WindowError::Stale);
            }
            Ok(state.focus_visible_in(crate::runtime::TreeSlot::Window(self.key)))
        })
    }

    /// 请求打开或聚焦目录窗口；宿主在本次事件/交付结算后执行。
    ///
    /// 只能在 `Event` 或 `Delivery` 处理器中调用。目标窗口已可见时只聚焦，
    /// 不重跑 factory；来源 activation 在结算前关闭时请求被丢弃。
    pub fn request_show(self, key: &'static str) -> Result<(), WindowError> {
        self.request(WindowAction::Show(key))
    }

    /// 请求隐藏自身窗口；保留 activation、树与本地编辑状态。
    ///
    /// 若该 activation 有待决关闭，先按 Deny 结算；作为确认窗口时隐藏等价于
    /// 关闭确认窗口并恢复父窗口。
    pub fn request_hide(self) -> Result<(), WindowError> {
        self.request(WindowAction::Hide)
    }

    /// 请求关闭自身窗口；遵循目录的 `ClosePolicy`。
    ///
    /// `Immediate` 释放 activation 的树、资源与窗口任务；`Confirm` 创建或
    /// 复用父窗口的 close epoch，等 Allow 后才释放。
    pub fn request_close(self) -> Result<(), WindowError> {
        self.request(WindowAction::Close)
    }

    fn request(self, action: WindowAction) -> Result<(), WindowError> {
        crate::context::with_state_of(self.runtime, |state| {
            let close_source = matches!(action, WindowAction::Close)
                .then(|| state.close_request_source())
                .flatten();
            state.queue_window_request(WindowRequest {
                from: self,
                action,
                close_source,
            })
        })
    }

    /// 在窗口 factory 中注册关闭处理器；只有 `Confirm` 策略的关闭会调用它。
    ///
    /// 每个 activation 只能注册一次。处理器收到带来源的关闭事件与当前 epoch
    /// 的一次性句柄，返回 [`CloseOutcome`]。显式调用 `request.allow()/deny()`
    /// 时该回复优先于返回值；`Pending` 表示保持 epoch 并显示确认窗口。
    pub fn on_close(
        self,
        handler: impl Fn(CloseEvent) -> CloseOutcome + 'static,
    ) -> Result<(), WindowError> {
        crate::context::with_state_of(self.runtime, |state| {
            state.register_close_handler(self, Rc::new(handler))
        })
    }

    /// 在窗口 factory 中注册窗口根 keydown fallback；每个 activation 一次。
    ///
    /// 没有节点焦点时它作为根 handler 运行；有焦点时作为 closest-wins 的
    /// 最后兜底。处理器可以 consume 或 prevent_default，阻塞控件与宿主默认。
    pub fn on_keydown(
        self,
        handler: impl FnMut(&mut KeyEvent) -> HandlerOutcome + 'static,
    ) -> Result<(), WindowError> {
        crate::context::with_state_of(self.runtime, |state| {
            state.register_keydown_handler(self, Rc::new(RefCell::new(Box::new(handler))))
        })
    }

    /// 在窗口 factory 中注册文件拖放处理器；每个 activation 只能注册一次。
    ///
    /// 处理器由 [`crate::Runtime::drop_files`] 在 `Phase::Event` 中调用，可以写
    /// Store/Signal、排队窗口请求并启动窗口或应用所有权任务。返回 `()`、
    /// `Result<(), E>` 或 [`HandlerOutcome`]；`Err` 与 panic 不作为入口错误，
    /// 而是进入返回的 `TurnReport::errors`，已提交写入保留。没有注册处理器的
    /// 窗口拒绝拖放；关闭窗口释放处理器，重新打开必须重新注册。
    pub fn on_drop<R>(
        self,
        mut handler: impl FnMut(DropEvent) -> R + 'static,
    ) -> Result<(), WindowError>
    where
        R: IntoHandlerOutcome,
    {
        crate::context::with_state_of(self.runtime, |state| {
            state.register_drop_handler(
                self,
                Rc::new(RefCell::new(Box::new(move |event: DropEvent| {
                    handler(event).into_handler_outcome()
                }))),
            )
        })
    }

    /// 在窗口 factory 中为菜单命令注册处理器；每个 activation、每个 id 一次。
    ///
    /// 菜单栏与上下文菜单声明的每个命令都必须有窗口或应用级处理器，否则这次
    /// 打开失败。应用级处理器由 `Runtime::on_app_command` 注册，可被多个窗口
    /// 共享；窗口处理器优先于应用级处理器。注册只发生在窗口 factory 自己的
    /// Setup 中；嵌套组件的 Setup、事件与交付阶段都拒绝。返回 `()`、
    /// `Result<(), E>` 或 [`HandlerOutcome`]；`Err` 与 panic 进入命令派发的
    /// `TurnReport::errors`，已提交写入保留。关闭窗口释放全部窗口处理器，
    /// 重新打开必须重新注册。
    pub fn on_command<R>(
        self,
        id: &'static str,
        mut handler: impl FnMut(&mut CommandEvent) -> R + 'static,
    ) -> Result<(), WindowError>
    where
        R: IntoHandlerOutcome,
    {
        crate::context::with_state_of(self.runtime, |state| {
            state.register_command_handler(
                self,
                id,
                Rc::new(RefCell::new(Box::new(move |event: &mut CommandEvent| {
                    handler(event).into_handler_outcome()
                }))),
            )
        })
    }

    /// 在窗口 factory 中注册只读菜单状态回调；每个 activation 只能注册一次。
    ///
    /// 宿主在菜单打开前按命令调用它，用返回值设置 enabled/checked。回调运行在
    /// 只读作用域：Signal 写与 Store 事务被拒绝并返回 typed error，模型不变；
    /// panic 被 contain 为带 `PanicInfo` 的错误，宿主保持菜单的声明状态。
    /// 没有注册回调时宿主使用命令声明的默认状态。关闭窗口释放回调，重新打开
    /// 必须在新的 factory 中重新注册。
    pub fn on_menu_state(
        self,
        handler: impl Fn(&MenuCommand) -> MenuCommandState + 'static,
    ) -> Result<(), WindowError> {
        crate::context::with_state_of(self.runtime, |state| {
            state.register_menu_state_handler(self, Rc::new(handler))
        })
    }

    /// 在 contextmenu 处理器中排队一个节点级菜单请求。
    ///
    /// 请求只在 `Phase::Event` 中有效；目标必须是本窗口已提交树里仍存活的
    /// 节点，且本 turn 该窗口至多一个请求。运行时与处理器都不展示菜单；
    /// 宿主在 turn 与窗口请求结算之后用
    /// [`Runtime::take_context_menu_request`](crate::Runtime::take_context_menu_request)
    /// 取走请求，再决定显示节点菜单、窗口级回退菜单或不开菜单。
    ///
    /// 菜单按打开次数动态构建：enabled/checked 状态来自这里的 [`MenuSpec`]，
    /// 不存在节点级菜单状态回调。
    ///
    /// # Errors
    ///
    /// 非事件阶段返回 [`ContextMenuError::WrongPhase`]；窗口关闭、隐藏或
    /// 等待关闭确认分别返回 `Stale`/`Hidden`/`Suspended`；目标不属于本窗口
    /// 或已卸载返回 [`ContextMenuError::InvalidTarget`]；同一 turn 的第二个
    /// 请求返回 [`ContextMenuError::AlreadyRequested`]。
    pub fn show_context_menu(self, target: NodeId, menu: MenuSpec) -> Result<(), ContextMenuError> {
        crate::context::with_state_of(self.runtime, |state| {
            state.queue_context_menu(self, target, menu)
        })
    }

    /// 作为关闭确认窗口时，读取父窗口当前 epoch 的请求。
    ///
    /// 没有待决关闭请求、或本窗口不是该父窗口声明的确认窗口时返回 `None`；
    /// 组件据此把按钮接到 `allow` / `deny`。
    pub fn close_request(self) -> Result<Option<CloseRequest>, WindowError> {
        crate::context::with_state_of(self.runtime, |state| state.close_request_for(self))
    }
}

impl From<WindowCtx> for EventTarget {
    fn from(window: WindowCtx) -> Self {
        Self::Window(WindowTarget::new(
            window.runtime_id(),
            window.activation_id(),
        ))
    }
}

/// 一个待决关闭 epoch 的一次性句柄；`Copy` 不能延长期限。
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct CloseRequest {
    runtime: u32,
    pub(crate) parent: WindowCtx,
    pub(crate) epoch: u64,
    _not_send: PhantomData<*const ()>,
}

impl CloseRequest {
    pub(crate) const fn new(runtime: u32, parent: WindowCtx, epoch: u64) -> Self {
        Self {
            runtime,
            parent,
            epoch,
            _not_send: PhantomData,
        }
    }

    /// 父窗口本次关闭请求的 epoch；重开后不会复用。
    pub const fn epoch(self) -> u64 {
        self.epoch
    }

    /// 允许关闭：父窗口与确认窗口作为一组释放。
    pub fn allow(self) -> Result<(), WindowError> {
        self.reply(CloseReply::Allow)
    }

    /// 拒绝关闭：关闭确认窗口，恢复父窗口输入与焦点。
    pub fn deny(self) -> Result<(), WindowError> {
        self.reply(CloseReply::Deny)
    }

    fn reply(self, reply: CloseReply) -> Result<(), WindowError> {
        crate::context::with_state_of(self.runtime, |state| state.queue_close_reply(self, reply))
    }
}

impl fmt::Debug for CloseRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CloseRequest")
            .field("parent", &self.parent)
            .field("epoch", &self.epoch)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloseReply {
    Allow,
    Deny,
}

/// 一次 Confirm 关闭的 handler 结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseOutcome {
    /// 释放确认窗口与父窗口。
    Allow,
    /// 关闭确认窗口并恢复父窗口。
    Deny,
    /// 保持 epoch 待决；关闭 turn 内必须让确认窗口变为可见。
    Pending,
}

/// 关闭请求的来源；确认窗口的回复单独标记。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseSource {
    /// 系统菜单的“关闭”；宿主按 SC_CLOSE 且 Alt 未按下判定。
    SystemMenu,
    /// 键盘 Alt+F4；宿主按 SC_CLOSE 且 Alt 仍按下判定。
    AltF4,
    /// 菜单/托盘命令处理器中排队的关闭请求。
    Command,
    /// 应用直接调用运行时关闭入口，或非命令处理器中的窗口请求。
    Programmatic,
    /// 声明的关闭确认窗口自身收到 X、Escape 或关闭请求；epoch 待决时
    /// 表示 Deny。
    ConfirmationWindow,
}

/// 传给 `on_close` 的值语义事件。
#[derive(Clone, Copy, Debug)]
pub struct CloseEvent {
    request: CloseRequest,
    source: CloseSource,
}

impl CloseEvent {
    pub(crate) const fn new(request: CloseRequest, source: CloseSource) -> Self {
        Self { request, source }
    }

    /// 本次关闭 epoch 的一次性句柄。
    pub const fn request(self) -> CloseRequest {
        self.request
    }

    /// 关闭请求的来源；处理器据此区分用户手势、命令与程序化关闭。
    pub const fn source(self) -> CloseSource {
        self.source
    }
}

pub(crate) type CloseHandler = Rc<dyn Fn(CloseEvent) -> CloseOutcome>;

/// 一次已接受的窗口文件拖放。
///
/// 只在 `on_drop` 处理器调用期间存在。路径保持源顺序、重复项与 Unicode；
/// 宿主不规范化、不去重，也不把文件夹展开成子项。
#[derive(Debug)]
pub struct DropEvent {
    window: WindowCtx,
    paths: Vec<PathBuf>,
}

impl DropEvent {
    pub(crate) fn new(window: WindowCtx, paths: Vec<PathBuf>) -> Self {
        Self { window, paths }
    }

    /// 接收这次拖放的窗口 activation。
    pub const fn window(&self) -> WindowCtx {
        self.window
    }

    /// 这次拖放的目标；Drop 只属于窗口 activation，不做 closest-wins。
    pub const fn target(&self) -> EventTarget {
        EventTarget::Window(WindowTarget::new(
            self.window.runtime_id(),
            self.window.activation_id(),
        ))
    }

    /// 按源顺序读取路径；处理器可以检查后克隆需要保留的部分。
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// 取走有序路径，通常交给应用所有权 worker。
    pub fn into_paths(self) -> Vec<PathBuf> {
        self.paths
    }
}

pub(crate) type DropHandler = Rc<RefCell<Box<dyn FnMut(DropEvent) -> HandlerOutcome>>>;

/// 文件拖放被拒绝的原因。
///
/// 验证发生在用户处理器运行之前；被拒绝的拖放不写模型、不启动任务，也不
/// 进入 `Phase::Event`。
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum DropError {
    /// `WindowCtx` 属于另一个 Runtime。
    WrongRuntime,
    /// 该 activation 已关闭或被新的一代取代。
    Stale,
    /// 窗口仍然存活但处于隐藏状态。
    Hidden,
    /// 窗口正在等待关闭确认；父窗口与确认窗口都拒绝拖放。
    Suspended,
    /// 路径列表为空。
    Empty,
    /// 窗口没有在 factory 中注册 `on_drop` 处理器。
    NoHandler,
}

impl fmt::Display for DropError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongRuntime => {
                f.write_str("a WindowCtx from another ZenUI Runtime cannot receive this drop")
            }
            Self::Stale => f.write_str("the window activation is no longer live"),
            Self::Hidden => f.write_str("the window is hidden"),
            Self::Suspended => f.write_str("the window is awaiting close confirmation"),
            Self::Empty => f.write_str("a file drop needs at least one path"),
            Self::NoHandler => f.write_str("the window has no on_drop handler"),
        }
    }
}

impl std::error::Error for DropError {}

/// 关闭确认协议本身失败；父窗口保持打开，绝不回退为 Allow。
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum CloseError {
    /// `Confirm` 窗口没有在 factory 中注册 close handler。
    MissingHandler,
    /// 目录没有为这个父窗口声明确认窗口。
    ConfirmationNotDeclared,
    /// 处理器没有让声明的确认窗口变为可见。
    ConfirmationNotShown,
    /// 处理器 panic；取消本次 epoch，已提交写入仍随关闭 turn 收尾。
    ///
    /// `report` 是这次关闭 turn 的 [`TurnReport`]：首项是同一个
    /// `HandlerPanicked`，其后按固定顺序是 panic 前写入收尾产生的 typed
    /// 错误：处理器创建拒绝、处理器 Context/Write、处理器预算、首个 flush
    /// 失败、收尾残留 Context/Write、收尾暂存的焦点/blur 处理器结果与创建
    /// 拒绝、结构写入标记、绑定 fault、cleanup panic、多树其余失败与收尾
    /// 预算。关闭入口运行在既有 turn 内（内部路径，没有独立报告）时，
    /// 处理器创建拒绝与处理器预算留给外层 turn，Context/Write 经收尾通道
    /// 进入本报告。`changed` 按已提交帧与处理器写入证据判定；关闭没有原生
    /// 默认动作，`outcome`/`reveal` 保持默认。
    HandlerPanicked {
        /// 关闭处理器所属的窗口目录键。
        window: &'static str,
        /// panic 消息与位置。
        panic: zenui_core::PanicInfo,
        /// 关闭 turn 的完整报告；panic 与收尾错误都在其中。
        report: TurnReport,
    },
}

/// UI 处理期挂起的窗口生命周期请求；由 `Runtime::apply_window_requests` 结算。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WindowRequest {
    pub(crate) from: WindowCtx,
    pub(crate) action: WindowAction,
    pub(crate) close_source: Option<CloseSource>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowAction {
    Show(&'static str),
    Hide,
    Close,
}

impl fmt::Debug for WindowCtx {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WindowCtx")
            .field("runtime", &self.runtime)
            .field("key", &self.key)
            .field("activation", &self.activation)
            .finish_non_exhaustive()
    }
}

/// 窗口收到关闭请求时的策略；确认窗口自身必须使用 `Immediate`，目录拒绝嵌套确认。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClosePolicy {
    /// 关闭请求立即释放 activation。
    #[default]
    Immediate,
    /// 关闭请求创建一个 epoch，并调用窗口注册的 close handler。
    Confirm,
}

/// 窗口在目录中的角色；确认窗口绑定到一个 `Confirm` 父窗口。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindowRole {
    /// 普通应用窗口。
    #[default]
    Normal,
    /// 父窗口关闭时用来放置确认界面的窗口。
    CloseConfirmation {
        /// 本窗口作为关闭确认窗口所绑定的父窗口目录键；父窗口必须使用
        /// `Confirm` 策略。
        parent: &'static str,
    },
}

/// 声明期的窗口描述；登记身份、原生标题/尺寸/图标、primary 标记、关闭策略与角色。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowSpec {
    key: &'static str,
    title: &'static str,
    width: u32,
    height: u32,
    primary: bool,
    close_policy: ClosePolicy,
    role: WindowRole,
    icon: WindowIcon,
}

impl WindowSpec {
    /// 以目录键作为标题、900×700 逻辑客户区、平台默认图标的普通窗口。
    pub const fn new(key: &'static str) -> Self {
        Self {
            key,
            title: key,
            width: 900,
            height: 700,
            primary: false,
            close_policy: ClosePolicy::Immediate,
            role: WindowRole::Normal,
            icon: WindowIcon::Default,
        }
    }

    /// 标记目录中的 primary 窗口；每个目录恰好有一个。
    pub const fn primary(mut self) -> Self {
        self.primary = true;
        self
    }

    /// 原生窗口标题；缺省是目录键。
    pub const fn titled(mut self, title: &'static str) -> Self {
        self.title = title;
        self
    }

    /// 初始客户区的逻辑尺寸；原生宿主按系统 DPI 换算为物理像素。
    pub const fn sized(mut self, width: u32, height: u32) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    /// 关闭策略；`Confirm` 会先创建一个 close epoch。
    pub const fn close_policy(mut self, policy: ClosePolicy) -> Self {
        self.close_policy = policy;
        self
    }

    /// 把窗口声明为父窗口的关闭确认窗口。
    pub const fn confirmation_for(mut self, parent: &'static str) -> Self {
        self.role = WindowRole::CloseConfirmation { parent };
        self
    }

    /// 声明跨平台原生窗口图标（标题栏、任务栏、Alt-Tab）；缺省为 [`WindowIcon::Default`]。
    pub fn with_icon(mut self, icon: WindowIcon) -> Self {
        self.icon = icon;
        self
    }

    /// 目录中的稳定键。
    pub const fn key(&self) -> &'static str {
        self.key
    }

    /// 原生窗口标题。
    pub const fn title(&self) -> &'static str {
        self.title
    }

    /// 初始客户区的逻辑尺寸。
    pub const fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// 是否为目录中的 primary 窗口。
    pub const fn is_primary(&self) -> bool {
        self.primary
    }

    /// 收到关闭请求时的策略。
    pub const fn policy(&self) -> ClosePolicy {
        self.close_policy
    }

    /// 目录角色。
    pub const fn role(&self) -> WindowRole {
        self.role
    }

    /// 作为确认窗口时绑定的父窗口键。
    pub const fn confirmation_parent(&self) -> Option<&'static str> {
        match self.role {
            WindowRole::Normal => None,
            WindowRole::CloseConfirmation { parent } => Some(parent),
        }
    }

    /// 原生窗口图标声明。
    pub const fn icon(&self) -> &WindowIcon {
        &self.icon
    }
}

/// 目录中的一个窗口：静态描述、每次打开都执行的 factory 与可选静态菜单。
pub(crate) struct CatalogEntry {
    pub(crate) spec: WindowSpec,
    pub(crate) factory: WindowFactory,
    pub(crate) menu: Option<MenuSpec>,
    pub(crate) context_menu: Option<MenuSpec>,
}

/// 一个仍然存活的窗口及它的目录描述；原生宿主据此同步 HWND。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowInfo {
    /// 本次打开的 identity。
    pub window: WindowCtx,
    /// 目录声明的标题与初始尺寸。
    pub spec: WindowSpec,
    /// 运行时可见性；隐藏窗口保留 activation 与树。
    pub visible: bool,
}

pub(crate) type WindowFactory = Rc<dyn Fn(WindowCtx) -> MountResult<MountPlan>>;

/// 声明窗口目录的临时收集器；`Runtime::declare_windows` 接收它。
pub struct WindowCatalog {
    entries: Vec<(WindowSpec, WindowFactory)>,
    menus: Vec<(&'static str, MenuSpec)>,
    context_menus: Vec<(&'static str, MenuSpec)>,
}

impl WindowCatalog {
    pub(crate) fn new() -> Self {
        Self {
            entries: Vec::new(),
            menus: Vec::new(),
            context_menus: Vec::new(),
        }
    }

    /// 登记一个窗口；重复键立即报错，不保留第二份 factory。
    pub fn window(
        &mut self,
        spec: WindowSpec,
        factory: impl Fn(WindowCtx) -> MountResult<MountPlan> + 'static,
    ) -> Result<(), CatalogError> {
        if self.entries.iter().any(|(entry, _)| entry.key == spec.key) {
            return Err(CatalogError::DuplicateKey(spec.key));
        }
        self.entries.push((spec, Rc::new(factory)));
        Ok(())
    }

    /// 为一个目录窗口附加静态菜单；菜单不创建原生界面。
    ///
    /// 菜单项可以由窗口 factory 或应用级处理器承接。可以在 `window` 之前或
    /// 之后调用；未知窗口键、重复菜单、重复命令 id 与超限在
    /// `Runtime::declare_windows` 完成时校验，重复菜单立即报错。
    pub fn menu(&mut self, window: &'static str, menu: MenuSpec) -> Result<(), CatalogError> {
        if self.menus.iter().any(|(key, _)| *key == window) {
            return Err(CatalogError::DuplicateMenu(window));
        }
        self.menus.push((window, menu));
        Ok(())
    }

    /// 为一个目录窗口附加窗口级上下文菜单；菜单不创建原生界面。
    ///
    /// 与菜单栏共享窗口或应用级命令处理器，但两者的命令 id 不能重复；上下文
    /// 菜单不声明快捷键，也不参与 `HACCEL`。未知窗口、重复声明、重复命令 id
    /// 与超限在 `Runtime::declare_windows` 完成时校验，重复上下文菜单立即报错。
    pub fn context_menu(
        &mut self,
        window: &'static str,
        menu: MenuSpec,
    ) -> Result<(), CatalogError> {
        if self.context_menus.iter().any(|(key, _)| *key == window) {
            return Err(CatalogError::DuplicateContextMenu(window));
        }
        self.context_menus.push((window, menu));
        Ok(())
    }

    pub(crate) fn finish(
        self,
    ) -> Result<(BTreeMap<&'static str, CatalogEntry>, &'static str), CatalogError> {
        let mut primary = None;
        let mut entries = BTreeMap::new();
        for (spec, factory) in self.entries {
            if spec.primary && primary.replace(spec.key).is_some() {
                return Err(CatalogError::MultiplePrimaries);
            }
            entries.insert(
                spec.key,
                CatalogEntry {
                    spec,
                    factory,
                    menu: None,
                    context_menu: None,
                },
            );
        }
        let Some(primary) = primary else {
            return Err(CatalogError::MissingPrimary);
        };
        for (key, menu) in self.menus {
            let Some(entry) = entries.get_mut(key) else {
                return Err(CatalogError::UnknownMenuWindow(key));
            };
            validate_menu_commands(key, &menu)?;
            if let Some((id, shortcut)) = menu.first_duplicate_shortcut() {
                return Err(CatalogError::DuplicateMenuShortcut {
                    window: key,
                    id,
                    shortcut,
                });
            }
            entry.menu = Some(menu);
        }
        for (key, menu) in self.context_menus {
            let Some(entry) = entries.get_mut(key) else {
                return Err(CatalogError::UnknownContextMenuWindow(key));
            };
            validate_menu_commands(key, &menu)?;
            if let Some(id) = menu.first_shortcut_command() {
                return Err(CatalogError::ContextMenuShortcut { window: key, id });
            }
            if let Some(menu_bar) = entry.menu.as_ref() {
                let declared: BTreeSet<_> = menu_bar.command_ids().into_iter().collect();
                if let Some(id) = menu
                    .command_ids()
                    .into_iter()
                    .find(|id| declared.contains(id))
                {
                    return Err(CatalogError::DuplicateMenuCommand { window: key, id });
                }
            }
            entry.context_menu = Some(menu);
        }
        let mut confirmation_parents = BTreeSet::new();
        for (key, entry) in &entries {
            let WindowRole::CloseConfirmation { parent } = entry.spec.role else {
                continue;
            };
            if parent == *key {
                return Err(CatalogError::ConfirmationParentIsSelf(key));
            }
            let Some(parent_entry) = entries.get(parent) else {
                return Err(CatalogError::UnknownConfirmationParent(key));
            };
            if parent_entry.spec.close_policy != ClosePolicy::Confirm {
                return Err(CatalogError::ConfirmationParentNotConfirm(parent));
            }
            if entry.spec.close_policy != ClosePolicy::Immediate {
                return Err(CatalogError::ConfirmationMustBeImmediate(key));
            }
            if !confirmation_parents.insert(parent) {
                return Err(CatalogError::DuplicateConfirmation(parent));
            }
        }
        Ok((entries, primary))
    }
}

/// 菜单栏与上下文菜单共享的声明校验：项数上限与树内重复命令 id。
fn validate_menu_commands(window: &'static str, menu: &MenuSpec) -> Result<(), CatalogError> {
    if let Some(items) = menu.items_over_limit() {
        return Err(CatalogError::MenuTooLarge { window, items });
    }
    if let Some(id) = menu.first_duplicate_command() {
        return Err(CatalogError::DuplicateMenuCommand { window, id });
    }
    Ok(())
}

/// 窗口目录声明或完成校验失败的原因。
///
/// `WindowCatalog::window`、`menu`、`context_menu` 在登记时返回重复键与重复
/// 菜单错误；其余结构问题在 `Runtime::declare_windows` 完成目录时一次性
/// 校验。错误不会部分生效：目录整体被拒绝，运行时保持声明前状态。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CatalogError {
    /// 同一个目录键被登记了两次。
    DuplicateKey(&'static str),
    /// 目录必须恰好有一个 primary 窗口。
    MissingPrimary,
    /// 目录声明了不止一个 primary 窗口。
    MultiplePrimaries,
    /// 目录只能声明一次。
    AlreadyDeclared,
    /// 窗口目录必须先于任何窗口 factory。
    DeclaredAfterWindow,
    /// 确认窗口绑定的父窗口不在目录中。
    UnknownConfirmationParent(&'static str),
    /// 确认窗口只能绑定到 `Confirm` 父窗口。
    ConfirmationParentNotConfirm(&'static str),
    /// 窗口不能作为自己的关闭确认窗口。
    ConfirmationParentIsSelf(&'static str),
    /// 同一个父窗口只能声明一个关闭确认窗口。
    DuplicateConfirmation(&'static str),
    /// 关闭确认窗口自身必须使用 Immediate 策略，避免嵌套确认。
    ConfirmationMustBeImmediate(&'static str),
    /// 菜单绑定的窗口键不在目录中。
    UnknownMenuWindow(&'static str),
    /// 同一个目录窗口声明了不止一个菜单。
    DuplicateMenu(&'static str),
    /// 上下文菜单绑定的窗口键不在目录中。
    UnknownContextMenuWindow(&'static str),
    /// 同一个目录窗口声明了不止一个上下文菜单。
    DuplicateContextMenu(&'static str),
    /// 上下文菜单声明了快捷键；窗口级上下文菜单不参与 HACCEL。
    ContextMenuShortcut {
        /// 声明上下文菜单的窗口目录键。
        window: &'static str,
        /// 声明了快捷键的命令 id。
        id: &'static str,
    },
    /// 一个窗口的菜单树里命令 id 重复。
    DuplicateMenuCommand {
        /// 菜单或上下文菜单所属的窗口目录键。
        window: &'static str,
        /// 重复出现的命令 id：同一菜单树内，或菜单栏与上下文菜单之间。
        id: &'static str,
    },
    /// 菜单命令声明了无法解析的快捷键。
    InvalidMenuShortcut(ShortcutError),
    /// 一个窗口的菜单树里两个命令使用同一个归一化快捷键。
    DuplicateMenuShortcut {
        /// 菜单所属的窗口目录键。
        window: &'static str,
        /// 与已有命令共享同一归一化快捷键的命令 id。
        id: &'static str,
        /// 重复的归一化快捷键。
        shortcut: MenuShortcut,
    },
    /// 菜单树超过可表示的命令项上限。
    MenuTooLarge {
        /// 菜单所属的窗口目录键。
        window: &'static str,
        /// 声明树中的项数。
        items: usize,
    },
}

impl From<ShortcutError> for CatalogError {
    fn from(error: ShortcutError) -> Self {
        Self::InvalidMenuShortcut(error)
    }
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateKey(key) => write!(f, "window key {key} is declared twice"),
            Self::MissingPrimary => {
                f.write_str("the window catalog needs exactly one primary window")
            }
            Self::MultiplePrimaries => {
                f.write_str("the window catalog declares more than one primary window")
            }
            Self::AlreadyDeclared => f.write_str("the window catalog was already declared"),
            Self::DeclaredAfterWindow => {
                f.write_str("the window catalog must be declared before any window opens")
            }
            Self::UnknownConfirmationParent(key) => {
                write!(f, "close confirmation window {key} has no declared parent")
            }
            Self::ConfirmationParentNotConfirm(parent) => {
                write!(f, "window {parent} is not a Confirm parent")
            }
            Self::ConfirmationParentIsSelf(key) => {
                write!(f, "window {key} cannot confirm its own close")
            }
            Self::DuplicateConfirmation(parent) => {
                write!(
                    f,
                    "window {parent} declares more than one close confirmation window"
                )
            }
            Self::ConfirmationMustBeImmediate(key) => {
                write!(
                    f,
                    "close confirmation window {key} must use Immediate close policy"
                )
            }
            Self::UnknownMenuWindow(key) => {
                write!(f, "menu window {key} is not in the catalog")
            }
            Self::DuplicateMenu(key) => {
                write!(f, "window {key} declares more than one menu")
            }
            Self::UnknownContextMenuWindow(key) => {
                write!(f, "context menu window {key} is not in the catalog")
            }
            Self::DuplicateContextMenu(key) => {
                write!(f, "window {key} declares more than one context menu")
            }
            Self::ContextMenuShortcut { window, id } => write!(
                f,
                "window {window} declares a shortcut on context menu command {id}"
            ),
            Self::DuplicateMenuCommand { window, id } => {
                write!(f, "window {window} declares command id {id} more than once")
            }
            Self::InvalidMenuShortcut(error) => write!(f, "{error}"),
            Self::DuplicateMenuShortcut {
                window,
                id,
                shortcut,
            } => write!(
                f,
                "window {window} declares shortcut {shortcut} for command {id} more than once"
            ),
            Self::MenuTooLarge { window, items } => {
                write!(
                    f,
                    "window {window} declares {items} menu items; the limit is {MENU_ITEM_LIMIT}"
                )
            }
        }
    }
}

impl std::error::Error for CatalogError {}

/// 窗口生命周期入口的 typed 失败。
///
/// 非穷尽：窗口能力与 containment 策略继续增加失败模式；下游匹配必须保留
/// 通配分支。
#[non_exhaustive]
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum WindowError {
    /// headless 边界不执行该能力；返回错误而不是空成功。
    Unsupported(&'static str),
    /// 当前生命周期状态不允许该操作。
    State(&'static str),
    /// 窗口仍然存活，但处于隐藏状态。
    Hidden,
    /// 窗口仍有待结算的关闭确认，输入与结构写入挂起。
    Suspended,
    /// 该 activation 已关闭或被更新的一代取代。
    Stale,
    /// 本 turn 的窗口请求预算已耗尽；后续请求被拒绝。
    BudgetExceeded,
    /// 一个行窗口批次里同一个行带出现了不止一次。
    DuplicateRowBand,
    /// `WindowCtx` 属于另一个 Runtime；不会跨运行时访问窗口。
    WrongRuntime,
    /// 目录中没有这个窗口键。
    UnknownWindow(&'static str),
    /// 目录声明失败。
    Catalog(CatalogError),
    /// 关闭确认协议失败，父窗口保持打开。
    Close(CloseError),
    /// 命令注册或派发失败。
    Command(CommandError),
    /// 窗口挂载、首帧刷新或确认窗口 show 失败。
    ///
    /// 确认关闭的 Pending 分支会立即结算确认窗口的 show；该 show 的
    /// factory/首帧刷新失败（包括内层 [`MountError::Creation`]）经本变体
    /// 返回，父窗口按 Deny 结算。处理器自身的创建拒绝使用
    /// [`WindowError::Creation`]。
    Mount(MountError),
    /// 关闭处理器或 owner cleanup 中的 Signal/Memo 创建被拒绝。
    ///
    /// 窗口生命周期取决于发生位置：
    /// - [`Runtime::request_close_from`](crate::Runtime::request_close_from) 的
    ///   Confirm close handler：错误撤销 close epoch，窗口保持打开；
    /// - [`Runtime::close_window`](crate::Runtime::close_window) 或确认结算的
    ///   owner cleanup：错误在窗口已经关闭之后产生，只描述 cleanup 违反，
    ///   调用方不得把窗口视为仍然存活；
    /// - [`Runtime::quit`](crate::Runtime::quit)：同一 cleanup 拒绝作为会话
    ///   错误返回，原生宿主把它降级为诊断并继续收尾。
    ///
    /// 关闭/cleanup 同时记录 Context 或 Write 错误时，入口只有一个 typed
    /// 错误通道，按 Creation → Context → Write 的优先级返回；其余错误已
    /// 消费，不会留给之后无关的刷新。
    Creation(crate::owner::CreationError),
}

impl fmt::Display for WindowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(operation) => {
                write!(
                    f,
                    "{operation} is not supported by the headless window boundary"
                )
            }
            Self::State(message) => f.write_str(message),
            Self::Hidden => f.write_str("the window is hidden"),
            Self::Suspended => f.write_str("the window is suspended by a pending close"),
            Self::Stale => f.write_str("the window activation is no longer live"),
            Self::BudgetExceeded => {
                f.write_str("this turn already queued the maximum number of window requests")
            }
            Self::DuplicateRowBand => {
                f.write_str("a row-window batch names the same band more than once")
            }
            Self::WrongRuntime => {
                f.write_str("a WindowCtx from another ZenUI Runtime cannot access this one")
            }
            Self::UnknownWindow(key) => write!(f, "window key {key} is not in the catalog"),
            Self::Catalog(error) => write!(f, "{error}"),
            Self::Close(error) => write!(f, "{error}"),
            Self::Command(error) => write!(f, "{error}"),
            Self::Mount(error) => write!(f, "{error}"),
            Self::Creation(error) => write!(f, "reactive creation rejected: {error}"),
        }
    }
}

impl std::error::Error for WindowError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Catalog(error) => Some(error),
            Self::Close(error) => Some(error),
            Self::Command(error) => Some(error),
            Self::Mount(error) => Some(error),
            Self::Creation(error) => Some(error),
            _ => None,
        }
    }
}

impl fmt::Display for CloseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingHandler => {
                f.write_str("a Confirm window needs a close handler registered during its factory")
            }
            Self::ConfirmationNotDeclared => {
                f.write_str("the catalog declares no confirmation window for this parent")
            }
            Self::ConfirmationNotShown => {
                f.write_str("the close handler did not show the declared confirmation window")
            }
            Self::HandlerPanicked { window, panic, .. } => write!(
                f,
                "the close handler of window {window} panicked; the window stays open: {panic}"
            ),
        }
    }
}

impl std::error::Error for CloseError {}

impl From<MountError> for WindowError {
    fn from(error: MountError) -> Self {
        Self::Mount(error)
    }
}

impl From<CatalogError> for WindowError {
    fn from(error: CatalogError) -> Self {
        Self::Catalog(error)
    }
}

/// 目录键的稳定记录；activation 只随真正打开递增。
pub(crate) struct WindowRecord {
    pub(crate) activation: u32,
    pub(crate) id: ActivationId,
    pub(crate) owner: u32,
    pub(crate) open: bool,
    /// `visible` 只在 `open` 时有效；关闭同时清掉两者。
    pub(crate) visible: bool,
}
