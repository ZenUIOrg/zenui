//! runtime `context_menu` 子模块。
//!
//! 节点级上下文菜单：contextmenu 事件路由、每窗口每 turn 至多一个的待决
//! 请求，以及宿主在 turn 之后取走请求的结算 seam。运行时与处理器都不展示
//! 菜单；窗口级回退菜单仍由宿主按目录声明决定。

use std::fmt;

use zenui_view::{ContextMenuEvent, Point};

use super::input::invoke_event;
use super::turn::*;
use super::*;

/// 节点级上下文菜单请求或结算失败的原因。
///
/// 非穷尽：宿主 seam 随平台入口增加拒绝原因；下游匹配必须保留通配分支。
#[non_exhaustive]
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ContextMenuError {
    /// `WindowCtx` 属于另一个 Runtime；不跨运行时排队请求。
    WrongRuntime,
    /// activation 已关闭或被新一代替换。
    Stale,
    /// 窗口仍存活但处于隐藏状态。
    Hidden,
    /// 窗口正在等待关闭确认，输入已挂起。
    Suspended,
    /// 目标不是该窗口里仍存活的元素；不回退到标签、下标或相邻节点。
    InvalidTarget(NodeId),
    /// 请求只能在 `Phase::Event` 的处理器中发出。
    WrongPhase(Phase),
    /// 本 turn 该窗口已经有待决请求；第二个请求被拒绝，不是 last-wins。
    AlreadyRequested,
}

impl fmt::Display for ContextMenuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongRuntime => {
                f.write_str("a WindowCtx from another ZenUI Runtime cannot request a context menu")
            }
            Self::Stale => f.write_str("the window activation is no longer live"),
            Self::Hidden => f.write_str("the window is hidden"),
            Self::Suspended => f.write_str("the window is awaiting close confirmation"),
            Self::InvalidTarget(node) => {
                write!(
                    f,
                    "context menu target {node:?} is not a live node of this window"
                )
            }
            Self::WrongPhase(phase) => {
                write!(
                    f,
                    "a context menu can only be requested during event handlers ({phase:?})"
                )
            }
            Self::AlreadyRequested => {
                f.write_str("this window already has a pending context menu request")
            }
        }
    }
}

impl std::error::Error for ContextMenuError {}

impl From<ContextMenuError> for HandlerError {
    fn from(error: ContextMenuError) -> Self {
        Self::new(error.to_string())
    }
}

/// 一次已排队、等待宿主取走的节点级上下文菜单。
pub(crate) struct PendingContextMenu {
    /// 发起请求的 turn；同一 turn 的第二个请求被拒绝。
    pub(crate) turn: u64,
    pub(crate) target: NodeId,
    /// 本次 contextmenu 事件的逻辑指针位置；键盘调用为 `None`。
    pub(crate) position: Option<Point>,
    pub(crate) menu: MenuSpec,
}

/// 一次由处理器请求、宿主在 turn 结束后取走的节点级上下文菜单。
///
/// 菜单按打开次数动态构建：enabled/checked 来自处理器交给
/// [`WindowCtx::show_context_menu`] 的 [`MenuSpec`]，不存在第二套节点菜单
/// 状态回调。
#[derive(Clone, Debug, PartialEq)]
pub struct NodeContextMenuRequest {
    window: WindowCtx,
    target: NodeId,
    position: Option<Point>,
    menu: MenuSpec,
}

impl NodeContextMenuRequest {
    /// 请求所属的窗口 activation。
    pub const fn window(&self) -> WindowCtx {
        self.window
    }

    /// 菜单作用的节点；选择命令时作为 `CommandEvent::target` 派发。
    pub const fn target(&self) -> NodeId {
        self.target
    }

    /// 打开菜单的逻辑指针位置；键盘调用为 `None`，锚点由宿主决定。
    pub const fn position(&self) -> Option<Point> {
        self.position
    }

    /// 处理器为这次打开构建的菜单声明。
    pub const fn menu(&self) -> &MenuSpec {
        &self.menu
    }

    /// 取走菜单声明；宿主构建原生菜单后不再需要这个请求。
    pub fn into_menu(self) -> MenuSpec {
        self.menu
    }
}

/// 一次节点级上下文菜单路由的结果；宿主据此选择节点菜单、窗口级回退或
/// 不开菜单。
///
/// 它不是 [`TurnReport`] 的字段：报告承载 turn 的通用结果，菜单选择是
/// 这个单一入口的附加 seam。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContextMenuReport {
    report: TurnReport,
    handled: bool,
    request_pending: bool,
}

impl ContextMenuReport {
    /// 本次 turn 的报告：错误、`changed`、`reveal` 与 flow outcome。
    pub const fn report(&self) -> &TurnReport {
        &self.report
    }

    /// 是否有 contextmenu 处理器（捕获或普通阶段）运行过；处理器返回
    /// `Err`/panic 或消费事件不影响该值。
    pub const fn handled(&self) -> bool {
        self.handled
    }

    /// turn 结束时该窗口是否有待决的节点菜单请求；请求由
    /// [`Runtime::take_context_menu_request`] 取走。
    pub const fn request_pending(&self) -> bool {
        self.request_pending
    }

    /// 宿主是否可以回退到窗口级 `WindowCatalog::context_menu`。
    ///
    /// 事件被 `consume` 或 `prevent_default` 时抑制回退；turn 报告有错误时
    /// 同样不回退（处理器失败不能触发另一份菜单）。节点菜单请求优先于
    /// 回退，由宿主先调用 [`Runtime::take_context_menu_request`] 判断。
    pub fn allows_window_fallback(&self) -> bool {
        let outcome = self.report.outcome();
        self.report.is_ok() && !outcome.consumed() && !outcome.prevent_default()
    }

    /// 取走完整 turn 报告。
    pub fn into_report(self) -> TurnReport {
        self.report
    }
}

/// 路由期间记录的 contextmenu 指针位置，供同一窗口的请求携带锚点。
pub(super) struct ContextMenuPositionGuard {
    previous: Option<Option<Point>>,
}

impl ContextMenuPositionGuard {
    pub(super) fn enter(position: Option<Point>) -> Self {
        Self {
            previous: with_state(|state| {
                let previous = state.turn.context_menu_position;
                state.turn.context_menu_position = Some(position);
                previous
            }),
        }
    }
}

impl Drop for ContextMenuPositionGuard {
    fn drop(&mut self) {
        with_state(|state| state.turn.context_menu_position = self.previous);
    }
}

impl State {
    /// 在事件处理器中排队一个节点菜单请求。
    ///
    /// 目标必须属于这个窗口的已提交树；请求只记录，不展示。同一 turn 的
    /// 第二个请求返回 [`ContextMenuError::AlreadyRequested`]；更早 turn 未
    /// 结算的请求会在新 turn 的请求发生时被覆盖。
    pub(crate) fn queue_context_menu(
        &mut self,
        window: WindowCtx,
        target: NodeId,
        menu: MenuSpec,
    ) -> Result<(), ContextMenuError> {
        if self.phase != Phase::Event || !self.turn.active {
            return Err(ContextMenuError::WrongPhase(self.phase));
        }
        if !self.window_live_in_tree(window) {
            return Err(ContextMenuError::Stale);
        }
        if !self.window_is_visible(window.key) {
            return Err(ContextMenuError::Hidden);
        }
        if self.close_epochs.contains_key(window.key) {
            return Err(ContextMenuError::Suspended);
        }
        if !self.context_menu_target_live(window.key, target) {
            return Err(ContextMenuError::InvalidTarget(target));
        }
        let epoch = self.turn.epoch;
        if self
            .pending_context_menus
            .get(window.key)
            .is_some_and(|pending| pending.turn == epoch)
        {
            return Err(ContextMenuError::AlreadyRequested);
        }
        let position = self.turn.context_menu_position.flatten();
        self.pending_context_menus.insert(
            window.key,
            PendingContextMenu {
                turn: epoch,
                target,
                position,
                menu,
            },
        );
        Ok(())
    }

    /// 目标是否是该窗口已提交树里仍挂载的元素。
    pub(super) fn context_menu_target_live(&self, key: &'static str, target: NodeId) -> bool {
        self.element_slot(target).is_some_and(|element| {
            self.element_is_mounted(element)
                && self.tree_for_element(element) == Some(TreeSlot::Window(key))
        })
    }
}

impl Runtime {
    /// 运行一个 contextmenu 槽；返回该阶段是否有处理器以及是否停止传播。
    pub(super) fn run_context_menu_event(
        &mut self,
        element: usize,
        kind: EventKind,
        context_menu: &mut ContextMenuEvent,
        report: &mut TurnReport,
    ) -> Result<Option<bool>, DispatchError> {
        let Some((event_id, event)) = with_state(|state| state.take_element_event(element, kind))
        else {
            return Ok(None);
        };
        let node = with_state(|state| state.elements[element].id);
        context_menu.set_current_target(node);
        let outcome = invoke_context_menu_event(event_id, event, context_menu);
        let stop = record_handler_stop(outcome, report)
            || context_menu.is_consumed()
            || self.turn_budget_exceeded();
        Ok(Some(stop))
    }

    /// 完整 contextmenu 路由：capture → closest 普通处理器 → bubble。
    ///
    /// 与 click 相同的固定锚点与停止规则，但没有节点默认动作；宿主的
    /// 窗口级回退菜单由 [`Runtime::dispatch_context_menu`] 的报告决定。
    /// 禁用子树整次不派发，返回值 `handled` 为假。
    pub(super) fn route_context_menu(
        &mut self,
        hit: NodeId,
        position: Option<Point>,
        modifiers: Modifiers,
    ) -> Result<(TurnReport, bool), DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            let writes_before = with_state(State::write_witness);
            let revision_before = with_state(|state| state.next_tree_revision);
            let hit_element = with_state(|state| state.element_for_node(hit))?;
            // 新的一次派发丢弃更早 turn 未结算的请求：宿主错过了它，旧菜单
            // 不能带着旧锚点在新事件之后出现。
            if let Some(TreeSlot::Window(key)) =
                with_state(|state| state.tree_for_element(hit_element))
            {
                with_state(|state| {
                    state.pending_context_menus.remove(&key);
                });
            }
            if with_state(|state| state.element_effectively_disabled(hit_element)) {
                return Ok((TurnReport::default(), false));
            }
            let tree = with_state(|state| state.tree_for_element(hit_element));
            // 收尾 flush 可能发布早先失败 turn 保留的帧；turn 开始时的已提交
            // 影子才是宿主看到的上一次提交。
            let frames = CommittedFrameBaseline::capture();
            let path = with_state(|state| state.element_path(hit_element));
            let normal = with_state(|state| state.closest_context_menu_target(hit_element));
            let mut context_menu = ContextMenuEvent::new(hit, position, modifiers);
            let _position = ContextMenuPositionGuard::enter(position);
            let _phase = self.enter_event_phase();
            let mut report = TurnReport::default();
            let mut handled = false;
            let mut stopped = false;

            for element in &path {
                if let Some(stop) = self.run_context_menu_event(
                    *element,
                    EventKind::ContextMenuCapture,
                    &mut context_menu,
                    &mut report,
                )? {
                    handled = true;
                    if stop {
                        stopped = true;
                        break;
                    }
                }
            }
            if !stopped
                && let Some(element) = normal
                && let Some(stop) = self.run_context_menu_event(
                    element,
                    EventKind::ContextMenu,
                    &mut context_menu,
                    &mut report,
                )?
            {
                handled = true;
                stopped = stop;
            }
            if !stopped {
                for element in path.iter().rev().skip(1) {
                    if let Some(stop) = self.run_context_menu_event(
                        *element,
                        EventKind::ContextMenuBubble,
                        &mut context_menu,
                        &mut report,
                    )? {
                        handled = true;
                        if stop {
                            break;
                        }
                    }
                }
            }
            report.extend_outcome(context_menu.is_consumed(), context_menu.prevents_default());
            with_state(|state| state.phase = Phase::Idle);
            self.finish_turn_committed(&mut report);
            let turn_committed = with_state(|state| state.next_tree_revision) != revision_before;
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (turn_committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok((report, handled))
        })
    }

    /// 派发一次节点级上下文菜单：路由 `on:contextmenu` 并报告宿主决策所需
    /// 的信息。
    ///
    /// 宿主在原生右键或键盘 Apps 调用时使用它；`position` 是逻辑指针位置，
    /// 键盘调用为 `None`。窗口必须存活、可见且不在关闭确认中，`target`
    /// 必须属于这个窗口的已提交树。返回的 [`ContextMenuReport`] 携带 turn
    /// 报告、是否有处理器运行过，以及该窗口是否有待决请求；请求本身由
    /// [`Runtime::take_context_menu_request`] 在 turn 与窗口请求结算之后取走，
    /// 运行时与处理器都不展示菜单。
    ///
    /// # Errors
    ///
    /// 窗口已关闭、隐藏、等待关闭确认，或目标不属于该窗口时返回
    /// [`DispatchError`]；处理器错误进入报告的 [`TurnReport::errors`]。
    pub fn dispatch_context_menu(
        &mut self,
        window: WindowCtx,
        target: NodeId,
        position: Option<Point>,
        modifiers: Modifiers,
    ) -> Result<ContextMenuReport, DispatchError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(DispatchError::TargetClosed);
        }
        let _turn = self.begin_direct_turn()?;
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(DispatchError::TargetClosed);
            }
            if !with_state(|state| state.window_is_visible(window.key)) {
                return Err(DispatchError::Hidden(target));
            }
            if with_state(|state| state.close_epochs.contains_key(window.key)) {
                return Err(DispatchError::Suspended(target));
            }
            let element = with_state(|state| state.element_for_node(target))?;
            if with_state(|state| state.tree_for_element(element))
                != Some(TreeSlot::Window(window.key))
            {
                return Err(DispatchError::WrongKind {
                    node: target,
                    operation: NodeOperation::ContextMenu,
                });
            }
            let (report, handled) = self.route_context_menu(target, position, modifiers)?;
            let request_pending =
                with_state(|state| state.pending_context_menus.contains_key(window.key));
            Ok(ContextMenuReport {
                report,
                handled,
                request_pending,
            })
        })
    }

    /// 在 turn 之后取走该窗口的节点菜单请求。
    ///
    /// 宿主先结算窗口生命周期请求（隐藏/关闭可能在处理器里排队），再调用
    /// 这里。窗口已隐藏、关闭、等待关闭确认或 activation 被替换时请求被
    /// 丢弃并返回 `Ok(None)`；目标节点已卸载或被新元素替换时返回
    /// [`ContextMenuError::InvalidTarget`]，不回退到标签、下标或相邻节点。
    /// 请求只能从空闲阶段取走；处理器运行期间返回
    /// [`ContextMenuError::WrongPhase`]。
    pub fn take_context_menu_request(
        &mut self,
        window: WindowCtx,
    ) -> Result<Option<NodeContextMenuRequest>, ContextMenuError> {
        let state = self.state.clone();
        {
            let borrowed = state.borrow();
            if window.runtime != borrowed.id {
                return Err(ContextMenuError::WrongRuntime);
            }
            if borrowed.phase != Phase::Idle {
                return Err(ContextMenuError::WrongPhase(borrowed.phase));
            }
        }
        let pending = state.borrow_mut().pending_context_menus.remove(window.key);
        let Some(pending) = pending else {
            return Ok(None);
        };
        let usable = {
            let borrowed = state.borrow();
            borrowed.window_live_in_tree(window)
                && borrowed.window_is_visible(window.key)
                && !borrowed.close_epochs.contains_key(window.key)
        };
        if !usable {
            return Ok(None);
        }
        if !state
            .borrow()
            .context_menu_target_live(window.key, pending.target)
        {
            return Err(ContextMenuError::InvalidTarget(pending.target));
        }
        Ok(Some(NodeContextMenuRequest {
            window,
            target: pending.target,
            position: pending.position,
            menu: pending.menu,
        }))
    }
}

/// contextmenu 槽返回 `HandlerOutcome`；event 槽在 panic 后也必须放回。
fn invoke_context_menu_event(
    event_id: usize,
    event: Event,
    context_menu: &mut ContextMenuEvent,
) -> Result<HandlerOutcome, PanicInfo> {
    invoke_event(event_id, event, |event| match event {
        Event::ContextMenu(handler)
        | Event::ContextMenuCapture(handler)
        | Event::ContextMenuBubble(handler) => handler(context_menu),
        _ => HandlerOutcome::Ok,
    })
}
