//! 元素引用句柄与组件能力。
//!
//! 组件 setup 用 [`element_ref`]（或显式 owner 的 [`element_ref_in`]）创建
//! 一个 `Copy` 句柄，再经 `view!` 的 `ref` 属性或
//! [`element_with_ref`](zenui_view::element_with_ref) 绑定到 intrinsic 元素。
//! 句柄本身不拥有界面状态：挂载时绑定当前元素身份，非结构更新保持同一
//! 身份，元素卸载后能力调用返回显式错误。焦点与 blur 能力在事件/交付
//! 处理器中排队，由 turn 收尾统一结算；滚动请求交给宿主在结算后应用。

use std::fmt;
use std::marker::PhantomData;

use crate::context::{self, Phase};
use crate::dispatch::{DispatchError, NodeOperation};
use crate::owner::{CreationError, Owner};
use crate::runtime::{CapabilityCommand, ElementRefLookup};
use crate::window::WindowError;
use zenui_presentation::NodeId;
use zenui_view::{ElementRefId, IntoElementRef, IntoRelationTarget};

/// 隐式创建被拒绝时的哨兵槽位；它不命中任何引用槽。
const REJECTED_SLOT: u32 = u32::MAX;

/// 组件创建的稳定元素引用。
///
/// 句柄是 `Copy` 的槽位描述（runtime + 槽位 + 代际），不拥有元素或界面
/// 状态。它由创建它的 owner 持有：owner 释放后所有能力返回
/// [`ElementRefError::Stale`]，槽位复用也不会让旧句柄命中新引用。绑定后
/// 覆盖整个挂载生命周期；元素的属性、文本与子节点更新不改变引用目标。
///
/// 焦点与 blur 是组件能力命令：只能在事件或任务交付处理器中调用，由 turn
/// 收尾按排队顺序结算，因此不会在处理器执行中重入焦点移动。处理器之外
/// （挂载、绑定求值、memo 计算与 cleanup）调用返回
/// [`ElementRefError::Reentrant`]。
///
/// # Examples
///
/// 组件在 setup 创建引用，把它绑定到一个输入框，并在按钮处理器中聚焦：
///
/// ```rust,ignore
/// #[component]
/// fn SearchBox() -> MountResult<MountPlan> {
///     let input = element_ref();
///     let focus_input = move |_| {
///         let _ = input.focus();
///     };
///     view! {
///         <view>
///             <text-input ref={input} aria:label="Search" />
///             <button on:click={focus_input}>"Focus"</button>
///         </view>
///     }
/// }
/// ```
pub struct ElementRef {
    runtime: u32,
    slot: u32,
    generation: u32,
    _not_send: PhantomData<*const ()>,
}

impl Copy for ElementRef {}

impl Clone for ElementRef {
    fn clone(&self) -> Self {
        *self
    }
}

impl PartialEq for ElementRef {
    /// 两个句柄相等当且仅当它们描述同一 runtime 的同一槽位代际。
    ///
    /// 相等比较的是引用身份，不是当前绑定的元素：同一句柄重新绑定后仍是
    /// 同一引用，两个不同句柄即使绑定到同一元素也不相等。
    fn eq(&self, other: &Self) -> bool {
        self.runtime == other.runtime
            && self.slot == other.slot
            && self.generation == other.generation
    }
}

impl Eq for ElementRef {}

impl ElementRef {
    pub(crate) const fn new(runtime: u32, slot: u32, generation: u32) -> Self {
        Self {
            runtime,
            slot,
            generation,
            _not_send: PhantomData,
        }
    }

    pub(crate) const fn id(self) -> ElementRefId {
        ElementRefId {
            runtime: self.runtime,
            slot: self.slot,
            generation: self.generation,
        }
    }

    /// 把焦点移到引用当前绑定的元素。
    ///
    /// 命令在调用时校验引用与目标：未绑定返回 [`ElementRefError::Unbound`]，
    /// 已释放返回 [`ElementRefError::Stale`]，不可聚焦或所在窗口隐藏/挂起时
    /// 返回 [`ElementRefError::Dispatch`]。成功返回表示命令已排队，实际焦点
    /// 移动与焦点/blur 处理器的错误进入触发它的 turn 报告。
    ///
    /// # Errors
    ///
    /// 在事件/交付处理器之外调用返回 [`ElementRefError::Reentrant`]；没有
    /// 安装 runtime 时返回 [`ElementRefError::NoRuntime`]。
    pub fn focus(self) -> Result<(), ElementRefError> {
        self.with_element(|state, id| {
            require_handler_phase(state)?;
            let node = state
                .element_for_node(id)
                .map_err(ElementRefError::Dispatch)?;
            if !state.is_focusable(node) {
                return Err(ElementRefError::Dispatch(DispatchError::WrongKind {
                    node: id,
                    operation: NodeOperation::Focus,
                }));
            }
            state
                .queue_capability(CapabilityCommand::Focus(id))
                .map_err(ElementRefError::Dispatch)
        })
    }

    /// 从引用元素上清除焦点。
    ///
    /// 只有该元素当前持有焦点时才排队；否则返回 `Dispatch(Rejected)`，
    /// 不会把焦点改到相邻元素。
    ///
    /// # Errors
    ///
    /// 与 [`ElementRef::focus`] 相同。
    pub fn blur(self) -> Result<(), ElementRefError> {
        self.with_element(|state, id| {
            require_handler_phase(state)?;
            let element = state
                .element_for_node(id)
                .map_err(ElementRefError::Dispatch)?;
            let tree = state
                .tree_for_element(element)
                .ok_or(ElementRefError::Stale)?;
            if state.focused_in(tree) != Some(element) {
                return Err(ElementRefError::Dispatch(DispatchError::Rejected {
                    node: id,
                    operation: NodeOperation::Blur,
                    reason: "node is not focused",
                }));
            }
            state
                .queue_capability(CapabilityCommand::Blur(id))
                .map_err(ElementRefError::Dispatch)
        })
    }

    /// 把引用元素的活动后代设为另一个引用当前绑定的元素。
    ///
    /// 命令在调用时校验两个引用与同树约束；成功返回表示已排队，实际写入
    /// 在 turn 收尾结算并投影进已提交语义。目标失效、跨 runtime、跨树或
    /// 不可接收目标级操作时返回显式错误，不会改指向相邻元素。
    ///
    /// # Errors
    ///
    /// 在事件/交付处理器之外调用返回 [`ElementRefError::Reentrant`]；没有
    /// 安装 runtime 时返回 [`ElementRefError::NoRuntime`]。
    pub fn set_active_descendant(self, target: ElementRef) -> Result<(), ElementRefError> {
        self.queue_active_descendant(Some(target))
    }

    /// 清除引用元素的活动后代；没有活动后代时是静默无操作。
    ///
    /// 与 [`ElementRef::set_active_descendant`] 一样在 turn 收尾结算。
    ///
    /// # Errors
    ///
    /// 与 [`ElementRef::set_active_descendant`] 相同。
    pub fn clear_active_descendant(self) -> Result<(), ElementRefError> {
        self.queue_active_descendant(None)
    }

    fn queue_active_descendant(self, target: Option<ElementRef>) -> Result<(), ElementRefError> {
        if target.is_some_and(|target| target.runtime != self.runtime) {
            return Err(ElementRefError::WrongRuntime);
        }
        self.with_element(|state, id| {
            require_handler_phase(state)?;
            let owner = state
                .element_for_node(id)
                .map_err(ElementRefError::Dispatch)?;
            let tree = state
                .tree_for_element(owner)
                .ok_or(ElementRefError::Stale)?;
            let target = match target {
                Some(target) => {
                    let target_node =
                        state
                            .element_ref_target(target.id())
                            .map_err(|lookup| match lookup {
                                ElementRefLookup::Stale => ElementRefError::Stale,
                                ElementRefLookup::Unbound => ElementRefError::Unbound,
                            })?;
                    let target_id = NodeId::mint(state.id, target_node);
                    let target_element = state
                        .element_for_node(target_id)
                        .map_err(ElementRefError::Dispatch)?;
                    if state.tree_for_element(target_element) != Some(tree) {
                        return Err(ElementRefError::Dispatch(DispatchError::Rejected {
                            node: target_id,
                            operation: NodeOperation::SetActiveDescendant,
                            reason: "the active descendant must be in the same tree",
                        }));
                    }
                    Some(target_id)
                }
                None => None,
            };
            state
                .queue_capability(CapabilityCommand::SetActiveDescendant { owner: id, target })
                .map_err(ElementRefError::Dispatch)
        })
    }

    /// 把当前指针按下序列捕获到引用元素。
    ///
    /// 捕获只在指针事件处理器内、且当前确有指针按键序列时可用；目标必须
    /// 与该序列属于同一棵树。捕获在 turn 收尾结算，随后同一指针 id 的
    /// move/up/cancel 都路由到该元素，即使指针已经离开元素。up/cancel、
    /// 窗口失焦、隐藏或关闭会释放捕获。
    ///
    /// # Errors
    ///
    /// 没有活动指针序列、元素已失效或在事件/交付处理器之外调用时返回
    /// [`ElementRefError::Dispatch`]；没有安装 runtime 时返回
    /// [`ElementRefError::NoRuntime`]。
    pub fn capture_pointer(self) -> Result<(), ElementRefError> {
        self.with_element(|state, id| {
            require_handler_phase(state)?;
            state
                .element_for_node(id)
                .map_err(ElementRefError::Dispatch)?;
            if !state.pointer_is_active() {
                return Err(ElementRefError::Dispatch(DispatchError::Rejected {
                    node: id,
                    operation: NodeOperation::CapturePointer,
                    reason: "no pointer sequence is being dispatched",
                }));
            }
            state
                .queue_capability(CapabilityCommand::CapturePointer(id))
                .map_err(ElementRefError::Dispatch)
        })
    }

    /// 释放引用元素持有的指针捕获。
    ///
    /// 只有该元素是当前捕获目标时才生效；没有捕获时是静默无操作。捕获的
    /// 自动释放（up/cancel、失焦、隐藏、关闭）不需要调用本方法。
    ///
    /// # Errors
    ///
    /// 与 [`ElementRef::capture_pointer`] 的处理器阶段校验相同。
    pub fn release_pointer(self) -> Result<(), ElementRefError> {
        self.with_element(|state, id| {
            require_handler_phase(state)?;
            state
                .element_for_node(id)
                .map_err(ElementRefError::Dispatch)?;
            state
                .queue_capability(CapabilityCommand::ReleasePointer(id))
                .map_err(ElementRefError::Dispatch)
        })
    }

    /// 请求宿主把引用元素滚动到视口内。
    ///
    /// 运行时记录一个 [`ScrollRequest`] 队列条目；宿主在 turn 结算后取走并
    /// 按自己的滚动模型应用。滚动偏移仍由宿主持有，本调用不改变快照、
    /// 焦点或元素身份。同一目标在一次结算内只保留最后一个请求。
    ///
    /// # Errors
    ///
    /// 元素未绑定、已卸载或所在窗口隐藏/挂起时返回显式错误；在事件/交付
    /// 处理器之外调用返回 [`ElementRefError::Reentrant`]。
    pub fn scroll_into_view(self) -> Result<(), ElementRefError> {
        self.queue_scroll(ScrollRequestKind::Reveal)
    }

    /// 请求宿主把引用元素作为滚动容器移到给定偏移。
    ///
    /// 偏移按逻辑点解释，正值把内容向物理负方向平移（向上、向左）。宿主在
    /// turn 结算后按最新的已提交容器范围逐轴夹取；目标不是滚动容器、未绑定
    /// 或已卸载时请求被静默丢弃。偏移仍由宿主持有：本调用不改变快照、焦点
    /// 或元素身份，也不提供偏移回读。同一目标在一次结算内只保留最后一个
    /// 请求。
    ///
    /// # Errors
    ///
    /// 与 [`ElementRef::scroll_into_view`] 相同。
    pub fn scroll_to(self, x: i32, y: i32) -> Result<(), ElementRefError> {
        self.queue_scroll(ScrollRequestKind::To { x, y })
    }

    /// 请求宿主把引用元素作为滚动容器按增量滚动。
    ///
    /// 增量相对宿主当前已应用的偏移；内容收缩后的旧偏移先按新范围夹取，
    /// 再叠加增量并再次夹取。其它规则同 [`ElementRef::scroll_to`]。
    ///
    /// # Errors
    ///
    /// 与 [`ElementRef::scroll_into_view`] 相同。
    pub fn scroll_by(self, dx: i32, dy: i32) -> Result<(), ElementRefError> {
        self.queue_scroll(ScrollRequestKind::By { dx, dy })
    }

    fn queue_scroll(self, kind: ScrollRequestKind) -> Result<(), ElementRefError> {
        self.with_element(|state, id| {
            require_handler_phase(state)?;
            let element = state
                .element_for_node(id)
                .map_err(ElementRefError::Dispatch)?;
            let tree = state
                .tree_for_element(element)
                .ok_or(ElementRefError::Stale)?;
            state.queue_scroll_request(tree, id, kind);
            Ok(())
        })
    }

    /// 引用元素的最近一次同步布局几何（窗口逻辑坐标）。
    ///
    /// 几何由宿主或场景经 [`crate::Runtime::sync_element_geometries`] 写回；
    /// 首次同步之前返回 `Ok(None)`。读取不会触发布局或重入。
    pub fn geometry(self) -> Result<Option<ElementGeometry>, ElementRefError> {
        self.with_element(|state, id| Ok(state.element_geometries.get(&id).copied()))
    }

    /// 引用元素在窗口逻辑坐标下的已提交外边框矩形。
    pub fn rect(self) -> Result<Option<zenui_view::Rect>, ElementRefError> {
        Ok(self.geometry()?.map(|g| g.rect))
    }

    /// 引用元素作为滚动容器时的当前滚动偏移 `(scroll_x, scroll_y)`。
    pub fn scroll_offset(self) -> Result<Option<(f32, f32)>, ElementRefError> {
        Ok(self.geometry()?.map(|g| g.scroll_offset))
    }

    /// 引用元素作为滚动容器时的内容总尺寸 `(scroll_width, scroll_height)`。
    pub fn scroll_size(self) -> Result<Option<(f32, f32)>, ElementRefError> {
        Ok(self.geometry()?.map(|g| g.scroll_size))
    }

    /// 引用元素作为滚动容器时的可视客户区尺寸 `(client_width, client_height)`。
    pub fn client_size(self) -> Result<Option<(f32, f32)>, ElementRefError> {
        Ok(self.geometry()?.map(|g| g.client_size))
    }

    /// 若引用绑定到 `<text-input>`，返回当前已提交的归一化字符选区 `(start, end)`。
    pub fn selection_range(self) -> Result<Option<(usize, usize)>, ElementRefError> {
        self.with_element(|state, id| {
            let slot = state.element_slot(id).ok_or(ElementRefError::Stale)?;
            Ok(state.element_text_selection(slot))
        })
    }

    /// 若引用绑定到 `<text-input>`，返回当前光标字符偏移。
    pub fn caret_offset(self) -> Result<Option<usize>, ElementRefError> {
        self.with_element(|state, id| {
            let slot = state.element_slot(id).ok_or(ElementRefError::Stale)?;
            Ok(state.element_text_caret(slot))
        })
    }

    /// 引用元素的 opaque 锚点身份；供 overlay/popup 放置使用，不含几何。
    ///
    /// 锚点是当前已挂载元素的身份；元素卸载后调用返回 `Unbound`/`Stale`，
    /// 不会改指向相邻元素。放置计算属于场景，组件不读取几何。
    pub fn anchor(self) -> Result<ElementAnchor, ElementRefError> {
        self.with_element(|state, id| {
            let _ = state.element_slot(id).ok_or(ElementRefError::Stale)?;
            Ok(ElementAnchor {
                node: id,
                _not_send: PhantomData,
            })
        })
    }

    /// 比较两个已绑定元素在当前已提交挂载树中的前序文档顺序。
    ///
    /// 返回 `Ok(Some(Ordering))` 表示两者位于同一棵树（含 `<Show>` 分支与 `<For>`
    /// 重排后的真实提交序）；位于不同树或其中一棵树正在暂存刷新而暂不可比时返回
    /// `Ok(None)`。只读查询，可在 setup/binding、事件处理器与截止回调中安全调用。
    ///
    /// # Errors
    ///
    /// 跨 runtime 返回 [`ElementRefError::WrongRuntime`]；任一引用未绑定或已释放
    /// 返回 [`ElementRefError::Unbound`] / [`ElementRefError::Stale`]；没有安装
    /// runtime 返回 [`ElementRefError::NoRuntime`]。
    pub fn compare_document_order(
        self,
        other: ElementRef,
    ) -> Result<Option<std::cmp::Ordering>, ElementRefError> {
        if self.runtime != other.runtime {
            return Err(ElementRefError::WrongRuntime);
        }
        let Some(state) = context::current_state() else {
            return Err(ElementRefError::NoRuntime);
        };
        let Ok(borrowed) = state.try_borrow() else {
            return Err(ElementRefError::Reentrant);
        };
        if borrowed.id != self.runtime {
            return Err(ElementRefError::WrongRuntime);
        }
        let node_a = borrowed
            .element_ref_target(self.id())
            .map_err(|lookup| match lookup {
                ElementRefLookup::Stale => ElementRefError::Stale,
                ElementRefLookup::Unbound => ElementRefError::Unbound,
            })?;
        let node_b = borrowed
            .element_ref_target(other.id())
            .map_err(|lookup| match lookup {
                ElementRefLookup::Stale => ElementRefError::Stale,
                ElementRefLookup::Unbound => ElementRefError::Unbound,
            })?;
        let id_a = NodeId::mint(self.runtime, node_a);
        let id_b = NodeId::mint(self.runtime, node_b);
        if borrowed.element_slot(id_a).is_none() || borrowed.element_slot(id_b).is_none() {
            return Err(ElementRefError::Stale);
        }
        Ok(borrowed.compare_nodes_document_order(node_a, node_b))
    }

    /// 在 `Phase::Memo` 求值中订阅本元素引用所指向子树内的结构变更（`<Show>` 切分支、
    /// `<For>` 增删/重排以及该引用的绑定/解绑）；只要引用仍存活（含挂载期尚未绑定的活引用）
    /// 即可登记订阅，非 memo 阶段、跨 runtime、已释放或重入借用时静默无操作。
    pub fn track_subtree_structure(self) {
        let Some(state) = context::current_state() else {
            return;
        };
        let Ok(mut borrowed) = state.try_borrow_mut() else {
            return;
        };
        if borrowed.id != self.runtime || borrowed.phase != crate::context::Phase::Memo {
            return;
        }
        if borrowed.element_ref_cell(self.id()).is_err() {
            return;
        }
        // 仅在活跃 `Eval` 帧中登记依赖，由 `commit_memo_links` 统一维护观察者集合，
        // 避免 compute panic 或中止时留下孤立观察者。
        borrowed.reactive.ensure_subtree_slot(self.slot);
        borrowed.reactive.note_dep_if_eval(
            crate::reactive::compact_dep::CompactDep::subtree_structure(self.slot),
        );
    }

    /// 请求关闭引用元素所在的窗口；遵循窗口目录的关闭策略。
    ///
    /// 这是窗口 `request_close` 的引用入口：与 [`crate::WindowCtx::request_close`]
    /// 一样，只在事件或任务交付处理器中排队；没有新窗口生命周期通道。
    ///
    /// # Errors
    ///
    /// 元素位于 headless 根树时返回 [`ElementRefError::NotInWindow`]；窗口
    /// 请求被拒绝时保留 [`WindowError`]。
    pub fn request_close(self) -> Result<(), ElementRefError> {
        let window = self.with_element(|state, id| {
            let element = state.element_slot(id).ok_or(ElementRefError::Stale)?;
            let tree = state
                .tree_for_element(element)
                .ok_or(ElementRefError::Stale)?;
            match tree {
                crate::runtime::TreeSlot::Root => Err(ElementRefError::NotInWindow),
                crate::runtime::TreeSlot::Window(key) => {
                    Ok(state.window_ctx(key).ok_or(ElementRefError::Stale)?)
                }
            }
        })?;
        window.request_close().map_err(ElementRefError::Window)
    }

    /// 在已安装的 runtime 上执行一次只读/排队操作。
    fn with_element<R>(
        self,
        f: impl FnOnce(&mut crate::runtime::State, NodeId) -> Result<R, ElementRefError>,
    ) -> Result<R, ElementRefError> {
        let Some(state) = context::current_state() else {
            return Err(ElementRefError::NoRuntime);
        };
        if context::installed_runtime() != Some(self.runtime) {
            return Err(ElementRefError::WrongRuntime);
        }
        let result = {
            let mut borrowed = state.borrow_mut();
            (|| {
                // 解析失败与运行时身份无关：槽位/generation 校验在 State 内。
                let node =
                    borrowed
                        .element_ref_target(self.id())
                        .map_err(|lookup| match lookup {
                            ElementRefLookup::Stale => ElementRefError::Stale,
                            ElementRefLookup::Unbound => ElementRefError::Unbound,
                        })?;
                let id = NodeId::mint(self.runtime, node);
                // 绑定目标必须仍是已提交元素；节点已退役时不能把操作转到新人。
                if borrowed.element_slot(id).is_none() {
                    return Err(ElementRefError::Stale);
                }
                f(&mut borrowed, id)
            })()
        };
        crate::runtime::drain_disposals(&state);
        result
    }
}

impl fmt::Debug for ElementRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ElementRef")
            .field("runtime", &self.runtime)
            .field("slot", &self.slot)
            .finish()
    }
}

impl IntoElementRef for ElementRef {
    fn into_element_ref(self) -> ElementRefId {
        self.id()
    }
}

impl IntoRelationTarget for ElementRef {
    fn into_relation_targets(self) -> Vec<ElementRefId> {
        vec![self.id()]
    }
}

/// 当前阶段是否允许排队能力命令。
fn require_handler_phase(state: &crate::runtime::State) -> Result<(), ElementRefError> {
    if matches!(state.phase, Phase::Event | Phase::Delivery) {
        Ok(())
    } else {
        Err(ElementRefError::Reentrant)
    }
}

/// 宿主或场景同步回运行时的元素几何快照（逻辑点）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ElementGeometry {
    /// 元素外边框盒在窗口逻辑坐标下的矩形。
    pub rect: zenui_view::Rect,
    /// 元素内容盒在窗口逻辑坐标下的矩形。
    pub content_rect: zenui_view::Rect,
    /// 滚动容器当前滚动偏移 `(scroll_x, scroll_y)`。
    pub scroll_offset: (f32, f32),
    /// 滚动容器内容总尺寸 `(scroll_width, scroll_height)`。
    pub scroll_size: (f32, f32),
    /// 滚动容器可视客户区尺寸 `(client_width, client_height)`。
    pub client_size: (f32, f32),
}

/// 引用当前绑定元素的 opaque 锚点身份。
///
/// 只保证身份稳定（元素挂载期间）；不包含矩形、变换或滚动偏移。放置与
/// 翻转由场景在布局后计算，组件不读取几何。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ElementAnchor {
    node: NodeId,
    _not_send: PhantomData<*const ()>,
}

impl ElementAnchor {
    /// 锚点身份对应的呈现节点；宿主与场景内部使用，不是公共元素身份。
    #[doc(hidden)]
    pub const fn node(self) -> NodeId {
        self.node
    }

    /// 呈现键；用于缓存与诊断，不承诺对应内部槽位布局。
    pub const fn presentation_key(self) -> zenui_presentation::PresentationKey {
        self.node.presentation_key()
    }
}

impl fmt::Debug for ElementAnchor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ElementAnchor({})", self.node.slot())
    }
}

/// 滚动请求的意图。
///
/// 偏移都是逻辑点；正 `x` / `y` 把内容向物理负方向（左、上）平移。宿主持有
/// 实际偏移与夹取后的值。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum ScrollRequestKind {
    /// 把目标元素显露到最近的滚动祖先内。
    Reveal,
    /// 把目标元素（必须是滚动容器）移到给定偏移。
    To {
        /// 目标水平偏移。
        x: i32,
        /// 目标垂直偏移。
        y: i32,
    },
    /// 把目标元素（必须是滚动容器）按增量滚动。
    By {
        /// 水平增量。
        dx: i32,
        /// 垂直增量。
        dy: i32,
    },
}

/// 一次待宿主应用的滚动请求。
///
/// 运行时只记录目标身份与意图；宿主在 turn 结算后用 [`crate::Runtime::take_scroll_requests`]
/// 或 [`crate::Runtime::take_scroll_requests_of`] 取走，并按自己的滚动模型
/// 计算偏移。请求不改变快照、焦点或元素身份。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ScrollRequest {
    target: NodeId,
    kind: ScrollRequestKind,
}

impl ScrollRequest {
    pub(crate) const fn new(target: NodeId, kind: ScrollRequestKind) -> Self {
        Self { target, kind }
    }

    /// 请求的目标元素；显露请求是待显露元素，偏移请求是滚动容器。
    pub const fn target(self) -> NodeId {
        self.target
    }

    /// 请求意图与目标偏移/增量。
    pub const fn kind(self) -> ScrollRequestKind {
        self.kind
    }
}

/// 元素引用能力失败。
///
/// 所有变体都是显式错误：运行时不按标签、兄弟节点或遍历顺序寻找替代目标。
#[non_exhaustive]
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ElementRefError {
    /// 当前线程没有安装 ZenUI runtime；能力只能在 runtime 执行期间调用。
    NoRuntime,
    /// 句柄属于另一个 Runtime；不会跨运行时访问元素。
    WrongRuntime,
    /// 句柄的 owner 已释放或槽位代际已推进。
    Stale,
    /// 句柄存活但当前没有绑定到已挂载元素。
    Unbound,
    /// 元素位于 headless 根树，没有可关闭的窗口。
    NotInWindow,
    /// 运行时阶段不允许该操作；能力命令只在事件/交付处理器中排队。
    ///
    /// 保留独立变体，让调用方区分“重入”和普通派发拒绝。
    Reentrant,
    /// 运行时拒绝了目标级操作；载荷保留原始 [`DispatchError`]。
    Dispatch(DispatchError),
    /// 窗口请求被拒绝；载荷保留原始 [`WindowError`]。
    Window(WindowError),
}

impl fmt::Display for ElementRefError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoRuntime => f.write_str("element ref capabilities require an installed runtime"),
            Self::WrongRuntime => f.write_str("the element ref belongs to another ZenUI Runtime"),
            Self::Stale => f.write_str("the element ref has been released"),
            Self::Unbound => f.write_str("the element ref is not bound to a mounted element"),
            Self::NotInWindow => f.write_str("the element is not mounted in a window"),
            Self::Reentrant => f.write_str(
                "element ref capabilities are only available in event or delivery handlers",
            ),
            Self::Dispatch(error) => write!(f, "{error}"),
            Self::Window(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ElementRefError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Dispatch(error) => Some(error),
            Self::Window(error) => Some(error),
            _ => None,
        }
    }
}

impl From<DispatchError> for ElementRefError {
    fn from(error: DispatchError) -> Self {
        Self::Dispatch(error)
    }
}

/// 隐式创建元素引用，挂到当前 owner。
///
/// 只在挂载期（组件 setup、窗口 factory、结构 factory）与
/// [`crate::Runtime::setup`] 允许。被拒绝时返回惰性哨兵：之后所有能力返回
/// [`ElementRefError::Stale`]，创建拒绝进入本次 turn/flush 的错误通道。
/// 事件处理器、任务交付与 memo 计算里需要引用时用 [`element_ref_in`] 显式
/// 给出 owner。
///
/// # Panics
///
/// 当前线程没有安装任何 ZenUI runtime 时 panic；这是调用契约错误。
pub fn element_ref() -> ElementRef {
    let (runtime, created) = crate::context::with_state(|state| {
        let runtime = state.id;
        (runtime, state.create_element_ref())
    });
    match created {
        Ok((slot, generation)) => ElementRef::new(runtime, slot, generation),
        Err(_) => ElementRef::new(runtime, REJECTED_SLOT, 0),
    }
}

/// 以显式 owner 创建元素引用。
///
/// owner 必须属于当前安装的 runtime 且尚未释放；cleanup 期间拒绝。资源
/// 登记在给定 owner 上，随它释放。
pub fn element_ref_in(owner: Owner) -> Result<ElementRef, CreationError> {
    let Some(state) = crate::context::current_state() else {
        return Err(CreationError::NoRuntime);
    };
    let created = {
        let mut borrowed = state.borrow_mut();
        borrowed.create_element_ref_in(owner)
    };
    crate::runtime::drain_disposals(&state);
    created.map(|(slot, generation)| ElementRef::new(owner.runtime_id(), slot, generation))
}
