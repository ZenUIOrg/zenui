use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, RwLock};

use zenui_core::model::{ChangeSet, FieldId, FilterId, Row, RowId, StoreError, StoreId};
use zenui_core::{Counters, PanicInfo, RowSet, catch_panic};
use zenui_style::{Color, Length, Opacity, Property, StyleValue};

use crate::context::{self, ContextFault, DepKey, Phase, with_state};
use crate::dispatch::{DispatchError, NodeOperation};
use crate::menu::{
    CommandError, CommandEvent, CommandHandler, CommandSource, MenuCommand, MenuCommandState,
    MenuSpec, MenuStateError, MenuStateHandler,
};
use crate::node::{
    AttrListId, AuxHandles, BindingList, BindingListId, BindingPart, BindingPatchLog,
    BindingPatchMark, BindingRef, BindingTable, BindingType, BindingValue, EditStateId,
    ElementData, ElementFlags, EventListId, NO_PAYLOAD, NodeKindTag, NodeRef, PartId, Pool,
    PresentationKey, ReadSlot, SemanticsId, SlotArena, StyleListId, TagId, TreeKey,
};
use crate::owner::{CreationError, MountCx, Owner};
use crate::presentation::{
    Appearance, NodeId, NodeStatus, PresentationDelta, PresentationSnapshot, PresentationUpdate,
    SnapshotAction, SnapshotActions, SnapshotAttr, SnapshotElement, SnapshotNode, SnapshotRowBand,
    SnapshotSemantics, SnapshotText, SnapshotValue, TextEditState,
};
use crate::session::{SessionAction, SessionCtx, SessionError, SessionPolicy};
use crate::signal::{MemoCell, SignalCell};
use crate::store::{CachedRowSet, TodoRow, WriteError};
use crate::task::{TaskRecord, WakeCallback};
use crate::text_edit::{self, Edit, Movement};
use crate::tray::{TrayError, TraySpec};
use crate::view::{
    Attr, AttrValue, BlurEvent, ChangeEvent, ChildrenFactory, ClickEvent, Code, CompositionEvent,
    CompositionPhase, ErasedRowView, ErasedStore, Event, FocusCause, FocusEvent, ForDriver,
    ForRows, HandlerError, HandlerOutcome, InlineStyle, InputEvent, Key, KeyEvent, MountError,
    MountPlan, MountResult, PlanNode, ReadFault, ReadValue, StyleSlot, SubmitEvent,
};
use crate::window::{
    ActivationId, CatalogEntry, CatalogError, CloseError, CloseEvent, CloseHandler, CloseOutcome,
    ClosePolicy, CloseReply, CloseRequest, CloseSource, DropError, DropEvent, DropHandler,
    WindowAction, WindowCatalog, WindowCtx, WindowError, WindowInfo, WindowRecord, WindowRequest,
    WindowRole,
};

/// 路由型输入的来源；指针、键盘、菜单等共享同一套目标校验与错误通道。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EventSource {
    Pointer,
    Keyboard,
    Menu,
    Tray,
    Accessibility,
    Window,
}

/// 一次 Intent 的目标；窗口目标携带打开时的 activation。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EventTarget {
    Node(NodeId),
    Window(WindowCtx),
    App,
}

impl EventTarget {
    pub const fn node(self) -> Option<NodeId> {
        match self {
            Self::Node(node) => Some(node),
            Self::Window(_) | Self::App => None,
        }
    }

    pub const fn window(self) -> Option<WindowCtx> {
        match self {
            Self::Window(window) => Some(window),
            Self::Node(_) | Self::App => None,
        }
    }
}

impl fmt::Debug for EventTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Node(node) => write!(f, "Node({node:?})"),
            Self::Window(window) => write!(f, "Window({:?})", window.key),
            Self::App => f.write_str("App"),
        }
    }
}

/// 类型化载荷；后续切片的键盘、菜单等 intent 在此扩展。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum IntentPayload {
    Click {
        position: Option<crate::view::Point>,
        button: Option<crate::view::MouseButton>,
        click_count: u8,
    },
    Activate,
    /// 指针按下；宿主已算好 text-input 的字符偏移。
    Press {
        caret: Option<usize>,
    },
    KeyDown {
        key: Key,
        code: Code,
        modifiers: Modifiers,
        repeat: bool,
    },
}

/// 键盘修饰键快照；指针点击当前只带默认值。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    shift: bool,
    control: bool,
    alt: bool,
    meta: bool,
}

impl Modifiers {
    pub const fn new(shift: bool, control: bool, alt: bool, meta: bool) -> Self {
        Self {
            shift,
            control,
            alt,
            meta,
        }
    }

    pub const fn shift(self) -> bool {
        self.shift
    }

    pub const fn control(self) -> bool {
        self.control
    }

    pub const fn alt(self) -> bool {
        self.alt
    }

    pub const fn meta(self) -> bool {
        self.meta
    }
}

/// 一个路由型用户意图。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Intent {
    source: EventSource,
    target: EventTarget,
    payload: IntentPayload,
    modifiers: Modifiers,
}

impl Intent {
    pub const fn new(
        source: EventSource,
        target: EventTarget,
        payload: IntentPayload,
        modifiers: Modifiers,
    ) -> Self {
        Self {
            source,
            target,
            payload,
            modifiers,
        }
    }

    /// 指针点击一个元素；路由时使用 closest-wins。
    pub const fn click(target: NodeId) -> Self {
        Self::new(
            EventSource::Pointer,
            EventTarget::Node(target),
            IntentPayload::Click {
                position: None,
                button: None,
                click_count: 1,
            },
            Modifiers::new(false, false, false, false),
        )
    }

    /// 激活一个窗口；携带的 activation 在派发前校验。
    pub const fn activate_window(window: WindowCtx) -> Self {
        Self::new(
            EventSource::Window,
            EventTarget::Window(window),
            IntentPayload::Activate,
            Modifiers::new(false, false, false, false),
        )
    }

    pub const fn activate_app() -> Self {
        Self::new(
            EventSource::Window,
            EventTarget::App,
            IntentPayload::Activate,
            Modifiers::new(false, false, false, false),
        )
    }

    /// 带指针细节的点击；宿主在松开时构造，UIA 与测试使用默认细节。
    pub const fn click_detailed(
        target: NodeId,
        position: Option<crate::view::Point>,
        button: Option<crate::view::MouseButton>,
        click_count: u8,
        modifiers: Modifiers,
    ) -> Self {
        Self::new(
            EventSource::Pointer,
            EventTarget::Node(target),
            IntentPayload::Click {
                position,
                button,
                click_count,
            },
            modifiers,
        )
    }

    /// 指针按下；`caret` 是宿主从场景算出的字符偏移，runtime 不依赖 render。
    pub const fn press(target: NodeId, caret: Option<usize>) -> Self {
        Self::new(
            EventSource::Pointer,
            EventTarget::Node(target),
            IntentPayload::Press { caret },
            Modifiers::new(false, false, false, false),
        )
    }

    /// 一个节点 keydown；target 通常是焦点节点。
    pub const fn keydown(target: NodeId, key: Key, modifiers: Modifiers) -> Self {
        Self::keydown_with(target, key, Code::Other(0), modifiers, false)
    }

    /// 带物理键、修饰键与 repeat 状态的节点 keydown。
    pub const fn keydown_with(
        target: NodeId,
        key: Key,
        code: Code,
        modifiers: Modifiers,
        repeat: bool,
    ) -> Self {
        Self::new(
            EventSource::Keyboard,
            EventTarget::Node(target),
            IntentPayload::KeyDown {
                key,
                code,
                modifiers,
                repeat,
            },
            modifiers,
        )
    }

    /// 没有节点焦点时的窗口根 keydown。
    pub const fn keydown_window(window: WindowCtx, key: Key, modifiers: Modifiers) -> Self {
        Self::keydown_window_with(window, key, Code::Other(0), modifiers, false)
    }

    /// 带物理键、修饰键与 repeat 状态的窗口根 keydown。
    pub const fn keydown_window_with(
        window: WindowCtx,
        key: Key,
        code: Code,
        modifiers: Modifiers,
        repeat: bool,
    ) -> Self {
        Self::new(
            EventSource::Keyboard,
            EventTarget::Window(window),
            IntentPayload::KeyDown {
                key,
                code,
                modifiers,
                repeat,
            },
            modifiers,
        )
    }

    pub const fn source(self) -> EventSource {
        self.source
    }

    pub const fn target(self) -> EventTarget {
        self.target
    }

    pub const fn payload(self) -> IntentPayload {
        self.payload
    }

    pub const fn modifiers(self) -> Modifiers {
        self.modifiers
    }
}

/// 一次 turn 中可能改变显露目标的三类位置变化。
///
/// 宿主在 turn 结束后据此置位待决显露；显式滚动仍会清除该请求。标志描述的是
/// 变化本身，不表示目标当前是否在视口内。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RevealFlags {
    focus_changed: bool,
    caret_changed: bool,
    composition_changed: bool,
}

impl RevealFlags {
    /// 焦点节点发生了变化。
    pub const fn focus_changed(self) -> bool {
        self.focus_changed
    }

    /// 聚焦输入的 caret 或 selection 发生了变化；节点目标 keydown 的
    /// caret 默认作用在不持有焦点的输入上时，也报告该输入的已提交变化。
    pub const fn caret_changed(self) -> bool {
        self.caret_changed
    }

    /// 组合的 preedit 发生了变化。
    pub const fn composition_changed(self) -> bool {
        self.composition_changed
    }

    /// 任一位置变化需要宿主执行显露。
    pub const fn needs_reveal(self) -> bool {
        self.focus_changed || self.caret_changed || self.composition_changed
    }

    fn merge(&mut self, other: Self) {
        self.focus_changed |= other.focus_changed;
        self.caret_changed |= other.caret_changed;
        self.composition_changed |= other.composition_changed;
    }
}

/// 一棵树中与显露有关的焦点、caret/selection 与 preedit 指纹。
///
/// turn 开始与结束时各取一次；两次之间的差异就是该 turn 的 [`RevealFlags`]。
#[derive(Clone, PartialEq, Eq)]
struct RevealProbe {
    focused: Option<NodeId>,
    caret: usize,
    anchor: usize,
    preedit: Option<String>,
}

impl RevealProbe {
    fn diff(before: &Self, after: &Self) -> RevealFlags {
        let focus_changed = before.focused != after.focused;
        // 焦点换了输入时 caret 数值没有可比性，只报告焦点变化。选择区间由
        // caret/anchor 派生，不单独比较存储编码：折叠选择的 `None` 与
        // `Some((c, c))` 表示同一位置。
        let caret_changed =
            !focus_changed && (before.caret != after.caret || before.anchor != after.anchor);
        RevealFlags {
            focus_changed,
            caret_changed,
            composition_changed: before.preedit != after.preedit,
        }
    }
}

/// 路由 keydown 收尾后的已提交帧结果；外层把它并入 reveal。
///
/// `changed` 的门禁在 `Runtime::route_keydown` 内使用；焦点、caret/selection
/// 与组合标志由外层合并进 `TurnReport.reveal`，节点目标移动未持有焦点的
/// 输入时宿主也能看到这次已提交的位置变化。所有字段都比较**上一次提交的
/// 呈现**与本次收尾提交的呈现，而不是派发前的本地帧：失败的 turn 留下的
/// 未发布帧（组合取消移除、保留的文本编辑）与值阶段延后发布的模型写入
/// 都由真正提交它们的 turn 报告。
#[derive(Clone, Copy, Default)]
struct RoutedKeyFrame {
    /// 这棵树的已提交呈现变了：文本帧、复选值、焦点、挂载结构，或快照
    /// 渲染的纯文本/属性/样式内容。
    moved: bool,
    /// 已提交的焦点变化。
    focus_changed: bool,
    /// 已提交的 caret/anchor/selection 变化（路由元素或提交前的焦点元素）。
    caret_changed: bool,
    /// 已提交的 preedit 变化（树内任一仍挂载的文本帧）。
    composition_changed: bool,
}

impl RoutedKeyFrame {
    fn reveal(self) -> RevealFlags {
        RevealFlags {
            focus_changed: self.focus_changed,
            caret_changed: self.caret_changed,
            composition_changed: self.composition_changed,
        }
    }
}

/// 一棵树最近一次提交时的已发布帧。
///
/// 本地帧并不总是已发布：失败的 turn 可能保留未发布的组合移除或文本编辑，
/// 值阶段的模型写入也可能等到之后的 turn 才发布。turn 报告必须与宿主看到
/// 的上一次提交比较，而不是与派发前的本地帧比较；每次提交时按仍挂载的
/// 元素重建这份影子，`route_keydown` 在派发前取、收尾后与新的影子比较。
/// 重建沿已提交的挂载树线性遍历一次：克隆文本帧与复选值，并把快照渲染的
/// 其余内容（纯文本节点文本、属性与样式值）哈希成 [`Self::content`]。
#[derive(Clone, Default)]
struct CommittedPresentation {
    /// 挂载节点身份与顺序的指纹：值刷新不改变它，Show 分支、For 已挂载
    /// 行集、窗口化 For 的行带字段与挂载/卸载会改变它。
    structure: u64,
    /// `structure`/`frames`/`checkboxes`/焦点之外，快照渲染的已提交内容
    /// 指纹：纯文本节点文本、属性值与样式值（class 声明、inline 已提交值，
    /// 以及文本输入的 `value` 与复选框的 `checked` 本地覆盖）。
    ///
    /// 与 `structure` 一样是 64 位指纹：相同内容总有相同指纹，不同内容以
    /// 约 2 的 64 次方分之一的概率碰撞，碰撞只会漏报变化、不会让相同内容
    /// 报出变化。
    /// 提交时直接哈希绑定表里的已提交字符串，不克隆；代价与快照构建同一
    /// 量级，随仍挂载的渲染字节数线性增长。
    content: u64,
    /// 提交时仍挂载的文本输入帧。
    frames: BTreeMap<usize, (NodeId, TextFrame)>,
    /// 提交时的复选本地值。
    checkboxes: BTreeMap<usize, (NodeId, bool)>,
    /// 提交时的树内焦点身份。
    focused: Option<NodeId>,
    /// 焦点元素槽位；`focused` 是身份，查帧需要槽位键。
    focused_element: Option<usize>,
}

impl CommittedPresentation {
    /// 两次提交之间的呈现是否不同。
    fn differs(&self, after: &Self) -> bool {
        self.structure != after.structure
            || self.content != after.content
            || self.focused != after.focused
            || self.frames != after.frames
            || self.checkboxes != after.checkboxes
    }

    /// 焦点元素自己的已提交文本帧；焦点不是文本输入时为空。
    fn focused_frame(&self) -> Option<&(NodeId, TextFrame)> {
        self.frames.get(&self.focused_element?)
    }
}

/// 两次已提交影子之间的路由帧差异。
///
/// 焦点变化按身份比较；caret/selection 只在焦点没有换元素时比较焦点元素，
/// 另加被路由元素自己的已提交变化（节点目标的 caret 默认可以作用在不持有
/// 焦点的输入上）。preedit 比较树内所有仍挂载的输入：组合移除与外部替换
/// 取消组合都是这棵树的呈现变化，即使被路由的是别的节点。
fn committed_routed_frame(
    before: &CommittedPresentation,
    after: &CommittedPresentation,
    routed: Option<(usize, NodeId)>,
    focused_before: Option<(usize, NodeId)>,
) -> RoutedKeyFrame {
    let focus_changed = before.focused != after.focused;
    let mut caret_changed = false;
    if !focus_changed {
        caret_changed |= committed_caret_moved(before, after, focused_before);
    }
    caret_changed |= committed_caret_moved(before, after, routed);
    let composition_changed = before.frames.iter().any(|(element, (node, frame))| {
        after
            .frames
            .get(element)
            .is_some_and(|(after_node, after_frame)| {
                after_node == node && after_frame.preedit != frame.preedit
            })
    });
    RoutedKeyFrame {
        moved: before.differs(after),
        focus_changed,
        caret_changed,
        composition_changed,
    }
}

/// 同一个仍挂载的元素在两次提交之间的 caret/anchor 是否变化。
fn committed_caret_moved(
    before: &CommittedPresentation,
    after: &CommittedPresentation,
    identity: Option<(usize, NodeId)>,
) -> bool {
    let Some((element, node)) = identity else {
        return false;
    };
    let Some((before_node, before_frame)) = before.frames.get(&element) else {
        return false;
    };
    let Some((after_node, after_frame)) = after.frames.get(&element) else {
        return false;
    };
    *before_node == node
        && *after_node == node
        && (before_frame.caret != after_frame.caret || before_frame.anchor != after_frame.anchor)
}

/// 一次 turn 开始时的全部已提交影子。
///
/// 收尾 flush 可能发布早先失败 turn 保留的帧（文本编辑、组合移除、复选
/// 切换），也可能在别的树里发布延迟的模型写入。`changed` 与 `reveal` 必须
/// 与 turn 开始时宿主看到的上一次提交比较，而不是与派发前的本地帧比较。
/// 只克隆每棵树影子的 `Rc`，不复制帧内容；比较只覆盖 revision 推进了的
/// 树。
#[derive(Default)]
struct CommittedFrameBaseline {
    /// 每棵树的槽位、turn 开始时的 revision 与已提交影子。
    trees: Vec<(TreeSlot, u64, Option<Rc<CommittedPresentation>>)>,
}

impl CommittedFrameBaseline {
    /// 记录当前所有树的已提交影子。
    fn capture() -> Self {
        Self {
            trees: with_state(|state| {
                state
                    .trees
                    .iter()
                    .map(|(key, tree)| (*key, tree.revision, tree.committed.clone()))
                    .collect()
            }),
        }
    }

    /// 收尾之后与 turn 开始时的影子比较。
    ///
    /// `reveal_tree` 的已提交焦点、caret/selection 与 preedit 差异同时作为
    /// 显露标志返回；changed 覆盖所有推进了 revision 的树，即使变化发生在
    /// 被处理元素之外。
    fn diff_since(&self, reveal_tree: Option<TreeSlot>) -> CommittedFrameDiff {
        self.diff_matching(|key| Some(key) == reveal_tree)
    }

    /// 收尾之后与 turn 开始时的影子比较，并入每棵受影响树的显露差异。
    ///
    /// 窗口命令与拖放没有单一目标树：收尾 flush、排队 Intent 与跨窗口
    /// 写入都可能结算任意树的焦点或编辑位置，因此这里合并所有推进了
    /// revision 且帧有差异的树的显露标志。
    fn diff_since_all(&self) -> CommittedFrameDiff {
        self.diff_matching(|_| true)
    }

    /// 逐树比较影子；`reveal` 选中的树才并入显露差异。
    fn diff_matching(&self, reveal: impl Fn(TreeSlot) -> bool) -> CommittedFrameDiff {
        with_state(|state| {
            let mut diff = CommittedFrameDiff::default();
            for (key, revision, before) in &self.trees {
                let Some(tree) = state.tree(*key) else {
                    continue;
                };
                if tree.revision == *revision {
                    continue;
                }
                let (Some(before), Some(after)) = (before.as_deref(), tree.committed.as_deref())
                else {
                    // 影子在首次提交时才建立；缺失时不能证明帧相同。
                    diff.moved = true;
                    continue;
                };
                if !before.differs(after) {
                    continue;
                }
                diff.moved = true;
                if reveal(*key) {
                    diff.reveal.merge(committed_reveal(before, after));
                }
            }
            diff
        })
    }
}

/// 两次已提交影子之间与 turn 报告有关的差异。
#[derive(Clone, Copy, Default)]
struct CommittedFrameDiff {
    /// 任一树的已提交呈现变了。
    moved: bool,
    /// 受影响树的已提交焦点、caret/selection 与 preedit 差异。
    reveal: RevealFlags,
}

/// 两次已提交影子之间的显露差异。
///
/// 判定与 [`RevealProbe::diff`] 一致，但读取已提交帧而不是本地帧：焦点换了
/// 输入时只报告焦点变化；caret/selection 只在焦点没有换元素时比较焦点元素；
/// preedit 比较焦点元素在两次提交中的 preedit。
fn committed_reveal(before: &CommittedPresentation, after: &CommittedPresentation) -> RevealFlags {
    let focus_changed = before.focused != after.focused;
    let caret_changed = !focus_changed
        && match (before.focused_frame(), after.focused_frame()) {
            (Some((before_node, before_frame)), Some((after_node, after_frame))) => {
                before_node == after_node
                    && (before_frame.caret != after_frame.caret
                        || before_frame.anchor != after_frame.anchor)
            }
            _ => false,
        };
    let composition_changed = focused_preedit(before) != focused_preedit(after);
    RevealFlags {
        focus_changed,
        caret_changed,
        composition_changed,
    }
}

/// 已提交影子里焦点元素的 preedit；没有焦点或焦点不是文本输入时为空。
fn focused_preedit(presentation: &CommittedPresentation) -> Option<&str> {
    presentation
        .focused_frame()
        .and_then(|(_, frame)| frame.preedit.as_deref())
}

/// 已提交影子缺失时的防御性回退：按派发前后的本地帧计算路由差异。
///
/// 每棵已挂载树在首次提交时都会建立影子，公开入口走不到这里；保留它只为
/// 让缺失快照的内部路径不静默丢失 reveal 与 changed。
fn live_routed_frame(
    frame_before: Option<&(TreeSlot, RevealProbe)>,
    hit_frame_before: Option<&(usize, NodeId, TextFrame)>,
) -> (RoutedKeyFrame, bool) {
    let mut frame = RoutedKeyFrame::default();
    if let Some((tree, before)) = frame_before {
        let diff = with_state(|state| RevealProbe::diff(before, &state.reveal_probe(*tree)));
        frame.focus_changed = diff.focus_changed();
        frame.caret_changed = diff.caret_changed();
        frame.composition_changed = diff.composition_changed();
    }
    if let Some((element, node, before)) = hit_frame_before {
        let after = with_state(|state| text_frame(state, *node, *element));
        frame.moved = after.as_ref() != Some(before);
        frame.caret_changed |= after
            .as_ref()
            .is_some_and(|after| after.caret != before.caret || after.anchor != before.anchor);
        frame.composition_changed |= after
            .as_ref()
            .is_some_and(|after| after.preedit != before.preedit);
    }
    let moved =
        frame.moved || frame.focus_changed || frame.caret_changed || frame.composition_changed;
    (frame, moved)
}

/// 一次 turn 的 flow 结果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TurnOutcome {
    consumed: bool,
    prevent_default: bool,
}

impl TurnOutcome {
    pub const fn consumed(self) -> bool {
        self.consumed
    }

    pub const fn prevent_default(self) -> bool {
        self.prevent_default
    }
}

/// 一个 turn 的处理器、窗口/会话请求与结构结算轮数上限。
///
/// 超限后不再运行用户处理器或接受请求，已执行写入保留；turn 收尾把
/// [`TurnError::BudgetExceeded`] 并入报告。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct TurnBudget {
    pub handlers: u32,
    pub window_requests: u32,
    pub structure_rounds: u32,
}

impl TurnBudget {
    pub const DEFAULT: Self = Self {
        handlers: 1024,
        window_requests: 64,
        structure_rounds: 8,
    };
}

/// 一个 turn 的运行时计数与暂存的处理器错误。
///
/// 处理器错误在事件槽或焦点结算内部产生；普通 turn 并入该 turn 的
/// [`TurnReport::errors`]，Delivery 批次并入它的 `DeliveryReport`。
/// 计数从 Idle 进入 turn 时清零。
#[derive(Default)]
struct TurnState {
    /// 本 turn 是否仍在结算；只有活动 turn 才把 flush 期间的
    /// [`ReadFault`]/cleanup panic 归入它的报告。
    active: bool,
    /// 本 turn 的单调身份；0 表示从未开始 turn。暂存的处理器错误与排队
    /// Intent 在记录时带上它，收尾只消费属于自己的记录。
    epoch: u64,
    handlers: u32,
    window_requests: u32,
    structure_rounds: u32,
    budget_exceeded: bool,
    pending_errors: Vec<PendingError>,
    /// 本 turn 绑定读取失败；收尾时按值去重并入报告。
    field_faults: Vec<ReadFault>,
    /// 本 turn 被捕获的 cleanup panic；清理链继续执行。
    cleanup_panics: Vec<PanicInfo>,
    /// 多树 flush 中第一棵树之外的失败；第一棵仍经返回值传播。
    extra_flush_errors: Vec<MountError>,
    /// 处理器内再次派发的 Intent；外层 turn flush 后按 FIFO 执行。
    /// 每项记录入队 turn；提前返回的直接原语只清自己的项。
    queued_intents: std::collections::VecDeque<QueuedIntent>,
    /// 正在 drain 队列；嵌套 turn 不再递归 drain，保证 FIFO。
    draining_intents: bool,
    /// 本 settlement 的刷新是否已经运行并失败。
    ///
    /// 失败的 Show/For 仍带 dirty 标记，下一次独立 turn 会重试一次；但在
    /// 同一个公开入口内（剩余排队 Intent 的嵌套 turn、同 turn 的后续收尾）
    /// 重跑刷新只会再次执行用户 factory 并把同一个错误重复写进报告。置位
    /// 后 `refresh_internal` 在活动 turn 内直接返回 `Ok`，`changed` 仍按
    /// 已提交帧差判定。`begin_turn` 为独立 turn 清零；drain 排队 Intent 时
    /// 由 [`Runtime::drain_queued_intents_with`] 为嵌套 turn 保留。
    flush_failed: bool,
}

/// 没有独立报告可写的 typed 错误。
///
/// 两类来源共用一条暂存队列：焦点/blur、组合取消等结算内部的 handler
/// 结果，以及 flush/结构结算里已经取走 `fault`/`write_error`/
/// `creation_error` 的失败。收尾时按通道转换：[`TurnReport`] 用
/// [`TurnError`]，Delivery 批次用 [`MountError`]（批次报告的错误类型）。
/// 保留 typed 结果而不是就地压成字符串，两个通道都无需再解析文本。
///
/// `epoch` 记录产生错误的活动 turn；0 表示不在任何 turn 内（例如公开
/// [`Runtime::refresh`] 结算焦点）。Delivery 批次只收走本批次的记录，
/// 非 turn 刷新产生的错误留给下一次带报告的普通 turn，不能冒充批次错误。
///
/// 队列不做去重：不同树/不同结算记录相同 typed 错误时，每一条都分别属于
/// 报告（`creation_guard` 的多树用例依赖这一点）。因此连续的非 turn 刷新
/// 若每次都产生新的 typed 失败且之后没有 turn 收尾，队列会按“每次刷新每个
/// 失败”增长；正常驱动在每次输入/交付 turn 收尾时清空它。需要长期无 turn
/// 地反复刷新时，调用方应读取 `RefreshReport::errors` 而不是依赖暂存项。
struct PendingError {
    epoch: u64,
    result: PendingResult,
}

enum PendingResult {
    HandlerFailed(HandlerError),
    HandlerPanicked(PanicInfo),
    /// flush、staging 或 owner cleanup 阶段记录的 typed 失败；两个报告
    /// 通道各自把它转换成自己的错误类型。
    Mount(MountError),
}

impl PendingError {
    fn into_turn_error(self) -> TurnError {
        match self.result {
            PendingResult::HandlerFailed(error) => TurnError::HandlerFailed(error),
            PendingResult::HandlerPanicked(panic) => TurnError::HandlerPanicked(panic),
            PendingResult::Mount(error) => turn_error_from_mount(error),
        }
    }

    fn into_mount_error(self) -> MountError {
        match self.result {
            PendingResult::HandlerFailed(error) => MountError::HandlerFailed(error),
            PendingResult::HandlerPanicked(panic) => MountError::HandlerPanicked(panic),
            PendingResult::Mount(error) => error,
        }
    }
}

/// 处理器内再次派发的 Intent 及其入队 turn 的归属。
struct QueuedIntent {
    /// 入队时活动 turn 的 epoch；0 表示入队时不在 turn 内（阶段注入等）。
    epoch: u64,
    intent: Intent,
}

/// turn 内出现的用户错误；写入已保留，错误不静默丢弃。
///
/// 非穷尽：turn 的结算阶段与错误通道随运行时能力增加；下游匹配必须保留
/// 通配分支。
#[non_exhaustive]
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum TurnError {
    HandlerFailed(HandlerError),
    HandlerPanicked(PanicInfo),
    /// 响应式/结构结算的 typed 失败；具体原因保留在 [`ReactiveError`]。
    Reactive(ReactiveError),
    FactoryFailed(MountError),
    FactoryPanicked(PanicInfo),
    CleanupPanicked(PanicInfo),
    /// 结构 staging 的受门写入（`Signal::set`、Todo `Transaction::finish`）
    /// 被拒绝；该写入不改变模型，拟议结构不发布。通用 `RowStore` 的立即
    /// 写入不经过写入门，同一 turn 里仍可能提交。
    StructureWriteRejected,
    /// 绑定读取失败；最后已提交值保留。
    FieldFault(ReadFault),
    /// Signal/Memo 创建被拒绝；已提交写入保留，turn 继续收尾。
    Creation(crate::owner::CreationError),
    CloseConfirmationNotShown {
        window: ActivationId,
        key: String,
    },
    BudgetExceeded(TurnBudget),
}

/// turn 内响应式或结构结算的 typed 失败。
///
/// 每个变体保留原始错误，不压成字符串；绑定读取失败单独走
/// [`TurnError::FieldFault`]。
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ReactiveError {
    /// 只读阶段尝试创建资源或写入；操作与 phase 来自写入门。
    Context {
        operation: &'static str,
        phase: Phase,
    },
    /// Store/Signal 写入被拒绝；具体原因保留。
    Write(WriteError),
    /// `For` 的 key 投影重复；不提交任何行变化。
    DuplicateKey,
    /// Store 拒绝的读取或投影。
    Store(StoreError),
    /// 行集来自另一个 Store。
    WrongStore { expected: StoreId, found: StoreId },
}

impl fmt::Display for ReactiveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Context { operation, phase } => {
                write!(f, "{operation} is not allowed during {phase:?}")
            }
            Self::Write(error) => write!(f, "{error}"),
            Self::DuplicateKey => f.write_str("duplicate For key before interface publication"),
            Self::Store(error) => write!(f, "{error}"),
            Self::WrongStore { expected, found } => write!(
                f,
                "For rows belong to store {found:?}, expected {expected:?}"
            ),
        }
    }
}

impl std::error::Error for ReactiveError {}

impl fmt::Display for TurnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HandlerFailed(error) => write!(f, "handler failed: {error}"),
            Self::HandlerPanicked(panic) => write!(f, "handler panicked: {panic}"),
            Self::Reactive(error) => write!(f, "reactive failure: {error}"),
            Self::FactoryFailed(error) => write!(f, "factory failed: {error}"),
            Self::FactoryPanicked(panic) => write!(f, "factory panicked: {panic}"),
            Self::CleanupPanicked(panic) => write!(f, "cleanup panicked: {panic}"),
            Self::StructureWriteRejected => f.write_str("a structure turn rejected a UI write"),
            Self::FieldFault(error) => write!(f, "field read failed: {error}"),
            Self::Creation(error) => write!(f, "reactive creation rejected: {error}"),
            Self::CloseConfirmationNotShown { window, key } => write!(
                f,
                "window {key} kept close request {:?} without a visible confirmation window",
                window
            ),
            Self::BudgetExceeded(budget) => write!(
                f,
                "turn budget exceeded (handlers {}, window requests {}, structure rounds {})",
                budget.handlers, budget.window_requests, budget.structure_rounds
            ),
        }
    }
}

impl std::error::Error for TurnError {}

/// 一次用户输入 turn 的报告；宿主据此决定是否执行原生默认动作。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnReport {
    outcome: TurnOutcome,
    errors: Vec<TurnError>,
    reveal: RevealFlags,
    changed: bool,
}

impl TurnReport {
    pub const fn outcome(&self) -> TurnOutcome {
        self.outcome
    }

    pub fn errors(&self) -> &[TurnError] {
        &self.errors
    }

    pub fn is_ok(&self) -> bool {
        self.errors.is_empty()
    }

    /// 本 turn 中焦点、caret/selection 与组合的变化；宿主据此申请显露。
    pub const fn reveal(&self) -> RevealFlags {
        self.reveal
    }

    /// 本 turn 是否改变了已提交的呈现。
    ///
    /// 判定依据是本 turn 收尾实际提交的帧，而不是命令形状：提交帧在焦点、
    /// 文本值、caret/anchor/selection、preedit 或结构上与 turn 前不同，或
    /// 处理器写下了随收尾提交的可见状态时置位。文本输入的整体替换与文本
    /// 编辑都比较完整帧：绑定丢弃的替换/编辑只有连 caret/selection 都还原
    /// 时才静默，等值替换移动到末尾的 caret 仍算变化；重复提交相同的
    /// preedit 本身不改变帧；其收尾 flush 若发布了别处保留的帧，仍按已
    /// 提交帧差置位。空的 keydown、未移动的焦点遍历本身、
    /// 无写入的处理器、等值写入、没有已挂载消费者的写入与被受控绑定重新
    /// 对齐的本地默认不置位；但这些 turn 的收尾 flush 若发布了早先失败
    /// turn 保留的帧，仍按已提交帧差置位。焦点/失焦/遍历命令同样只看提交
    /// 后的呈现：重复聚焦当前控件本身不移动焦点，收尾提交的保留帧仍会
    /// 置位，提交帧相同的等值对齐保持静默。
    ///
    /// 收尾在提交 revision **之后**才返回错误（失败的 Show/For 工厂或绑定
    /// 读写）时，新帧已经进入呈现，仍然按提交的帧差置位；已提交帧与 turn
    /// 开始相同（等值对齐）且没有写入证据时保持静默。刷新之前失败的收尾
    /// （settle/fault/写错误）没有运行值阶段，也没有新帧，不置位。
    ///
    /// 比较基线是宿主看到的上一次提交，而不是派发前的本地帧。刷新之前
    /// 失败的 turn 会保留未发布的组合移除、文本编辑或复选切换，值阶段的
    /// 模型写入也可能等到之后的收尾才发布；真正提交这些帧的 turn 按提交
    /// 置位，即使变化在被处理或编辑的元素之外（包括另一个窗口的树）。
    /// `reveal` 也只来自同一份已提交影子：普通 turn 与焦点命令都不再用
    /// 派发前后的本地探针补充或覆盖位置标志。
    ///
    /// 处理器写入只按真实传播到已挂载绑定的值失效（直接消费者，或 memo 链
    /// 每一跳重算出不同值并命中绑定）与本 runtime 观察到的 Store 非空提交
    /// 记账；memo 链的后续跳在收尾 flush 里结算，证据窗口覆盖到 flush 之后。
    /// 观察者由 `For` 行集的 attach 与 `Field` 句柄安装：从未被本 runtime
    /// 观察的 Store 的提交不进入证据。撤销/重做的 handler 返回 `Err` 或
    /// panic 时，失败前写下的绑定值若随收尾提交仍置位，即使本地派发已经
    /// 恢复。
    ///
    /// 文本编辑的 handler panic 会放弃尚未结算的本地编辑：受控输入由 `value`
    /// 绑定还原，帧不变则不置位；没有 `value` 绑定的输入在收尾提交时保留并
    /// 发布已输入的文本，按已提交帧差异置位。收尾在刷新之前失败（未提交）
    /// 时，两类输入都恢复到 turn 前帧。`input()` 的外部替换在 panic 时不会被撤销，
    /// 绑定丢弃或对齐回已提交帧的替换/编辑按已提交影子判定，帧相同则保持
    /// 静默。`value={once(...)}` 同样是文本值绑定：panic 回滚恢复 turn 前帧，
    /// 随后的收尾把编辑器对齐到字面值，已输入但未提交的文本因此被替换。
    ///
    /// 这是“提交了一个不同帧”的信号，不是逐像素的呈现 diff：处理器写入后
    /// 又提交一帧等值呈现仍算变化。需要精确内容比较的宿主要读取已提交的
    /// 快照。普通 turn（复选 `change`、文本编辑与 `input()`、撤销/重做、
    /// 组合、click/press/submit、直接与路由 keydown、文件拖放与窗口/应用
    /// 命令）都按整棵树的已提交呈现比较：值阶段在这些收尾里发布的文本帧
    /// 模型写入（被处理元素之外也算）、被处理输入的 caret 默认、已提交的
    /// 复选/文本帧变化、纯文本节点文本与属性/样式值的变化与提交的挂载
    /// 结构都会置位，即使焦点在别的节点上。拖放与命令没有单一目标树，
    /// 比较与显露标志覆盖所有树。比较覆盖仍挂载的文本输入帧、复选值、
    /// 焦点、挂载结构，以及
    /// 快照在它们之外渲染的已提交内容（文本节点文本、属性值与样式值，含
    /// 文本输入的 `value` 与复选框的 `checked` 本地覆盖）；快照不渲染的
    /// 状态不参与。焦点/失焦/遍历命令不采样写入证据，只按已提交呈现差异
    /// 报告；随它们的收尾一并发布的 handler 写入同样按快照可见的内容变化
    /// 置位。
    /// 直接 caret/selection 原语（`set_caret_node`/
    /// `set_selection_node`/`select_all_node`）同样按提交判定：编辑位置真的
    /// 变化并推进了树 revision 时置位——已提交的文本帧包含未聚焦输入的
    /// caret/anchor/selection，因此不持焦点的输入也按同一提交规则报告；
    /// 等位重复写入、夹取到当前位置与空输入的 select_all 不提交也不置位。
    /// 这些直接原语的 `reveal` 仍只来自焦点元素的本地探针；拖放与命令的
    /// `reveal` 与普通 turn 一样来自已提交影子。
    pub const fn changed(&self) -> bool {
        self.changed
    }

    fn set_reveal(&mut self, reveal: RevealFlags) {
        self.reveal = reveal;
    }

    /// 并入已提交影子给出的显露标志；与报告里已有的标志取并集。
    fn merge_reveal(&mut self, reveal: RevealFlags) {
        self.reveal.merge(reveal);
    }

    fn push_error(&mut self, error: TurnError) {
        self.errors.push(error);
    }

    fn set_outcome(&mut self, consumed: bool, prevent_default: bool) {
        self.outcome = TurnOutcome {
            consumed,
            prevent_default,
        };
    }

    /// 合并内层默认动作（submit/checkbox）已经写入的 flow。
    fn extend_outcome(&mut self, consumed: bool, prevent_default: bool) {
        self.outcome.consumed |= consumed;
        self.outcome.prevent_default |= prevent_default;
    }

    fn mark_changed(&mut self) {
        self.changed = true;
    }

    /// 合并一个嵌套默认动作的报告：错误、flow、显露标志与 changed 都要回到外层 turn。
    fn absorb(&mut self, other: Self) {
        self.errors.extend(other.errors);
        self.changed |= other.changed;
        self.reveal.merge(other.reveal);
        self.outcome.consumed |= other.outcome.consumed;
        self.outcome.prevent_default |= other.outcome.prevent_default;
    }

    /// 取走错误列表；Delivery 批次把嵌套 Intent turn 的 typed 错误转换成
    /// 批次通道的 [`MountError`]。
    pub(crate) fn into_errors(self) -> Vec<TurnError> {
        self.errors
    }
}

/// 一次收尾的提交结果。
///
/// `committed` 表示这次收尾是否推进了任一树的 revision。刷新可能在提交
/// revision **之后**才报错：失败的 Show/For 工厂、绑定读写失败与焦点结算
/// 错误都不会撤销已经提交的帧。`changed` 必须按这份提交判定，而不能把
/// “收尾返回 `Err`”当成“没有发布新帧”。刷新之前失败的收尾（settle、fault、
/// 写错误）没有运行值阶段，`committed` 为假。
struct FinishOutcome {
    error: Option<MountError>,
    committed: bool,
}

impl FinishOutcome {
    /// 把收尾错误并入报告，返回是否提交了新 revision。
    fn into_committed(self, report: &mut TurnReport) -> bool {
        if let Some(error) = self.error {
            report.push_error(turn_error_from_mount(error));
        }
        self.committed
    }
}

/// 用户处理器在本次 turn 中写下应用状态的证据。
///
/// 受控控件的本地默认（`update_local`）无条件标脏元素，即使随后的值阶段
/// 又把本地值对齐回绑定值也一样；因此“revision 推进了”不能区分“处理器
/// 写了状态”和“本地默认被受控绑定重新对齐”。这里只统计真实传播到已挂载
/// 消费者的值失效与本 runtime 观察到的非空 Store 提交：Signal/字段写入在
/// 命中直接消费者时记账，memo 链在每一跳重算出不同值并命中挂载绑定时
/// 记账；等值写入、相等重算、没有绑定读取的写入、本地默认与回滚的临时
/// 标脏都不进入。Store 观察者由 `For` 行集的 attach 与 `Field` 句柄安装；
/// 从未被本 runtime 观察的 Store 提交不计入。
///
/// 快照在派发前取、在 turn 的收尾 flush **之后**比较：memo 链的后续跳与
/// Store 提交的值阶段都在收尾里结算，只在 handler 窗口内取样会漏掉它们。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WriteWitness {
    visible_writes: u64,
    net_commits: u64,
}

const HIDDEN_TARGET: &str = "target window is hidden";
const SUSPENDED_TARGET: &str = "target window input is suspended";
const REENTRANT_TURN: &str = "a direct primitive cannot run inside an active turn";

pub(crate) enum Resource {
    Signal(u32, u32),
    Memo(u32, u32),
    Event(usize),
    /// 随 owner 释放的 arena 节点；保证文本/Show/For 等没有元素槽的节点也能回收。
    Node(NodeRef),
}

/// 窗口根 keydown 处理器；调用时从 state 克隆 Rc，避免持有 State 借用。
type WindowKeyDownHandler = Rc<RefCell<Box<dyn FnMut(&mut KeyEvent) -> HandlerOutcome>>>;

pub(crate) type Cleanup = Box<dyn FnOnce()>;

/// 已从 owner 摘除、等待在 State 借用之外释放的一批资源与 cleanup。
///
/// cleanup 是用户代码，必须在没有借用 `RefCell<State>` 时执行；资源释放
/// 推迟到同一批次，保证 cleanup 仍能读取本 owner 的 Signal/Memo。
pub(crate) struct Disposal {
    cleanups: Vec<Cleanup>,
    resources: Vec<Resource>,
}

/// 通用行 Store 的类型擦除读取入口；按 `StoreId` 注册到 runtime。
///
/// `Field<T>` 只保存 `StoreId + RowId + FieldId`，读取都经这里分派回
/// typed Store，避免运行时依赖具体的 `R`。
#[derive(Clone)]
pub(crate) struct StoreReader {
    read: ErasedFieldRead,
    alive: Rc<dyn Fn() -> bool>,
    pub(crate) field_ids: Rc<[FieldId]>,
}

type ErasedFieldRead = Rc<dyn Fn(RowId, FieldId) -> Option<Box<dyn std::any::Any>>>;

impl StoreReader {
    pub(crate) fn of<R: Row>(store: zenui_core::model::Store<R>) -> Self {
        Self {
            read: Rc::from(store.weak_reader()),
            alive: Rc::from(store.weak_liveness()),
            field_ids: store.field_ids().into(),
        }
    }

    /// Store 的最后一个句柄是否仍存活；释放后读取器条目可以回收。
    pub(crate) fn is_live(&self) -> bool {
        (self.alive)()
    }

    /// 读取器的诊断字节估算：两个类型擦除闭包 + schema 字段表。
    fn memory_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.field_ids.len() * std::mem::size_of::<FieldId>()
            + 4 * std::mem::size_of::<usize>()
    }
}

/// 一次字段读取的 typed 结果；区分已删除行与未注册字段。
pub(crate) enum ModelFieldRead {
    Value(Box<dyn std::any::Any>),
    MissingRow,
    UnknownField,
}

pub(crate) struct OwnerRecord {
    parent: Option<u32>,
    children: Vec<u32>,
    resources: Vec<Resource>,
    /// 本 owner 直接创建的挂载元素槽位；析构时清空并归还。
    elements: Vec<usize>,
    /// 本 owner 直接创建的组件槽位；析构时清空并归还。
    components: Vec<usize>,
    /// `on_cleanup` 登记的回调；释放时按注册逆序执行。
    cleanups: Vec<Cleanup>,
    disposed: bool,
}

/// 统一 UI 节点 arena：节点身份、元素 payload、tag 注册表与辅助列表。
pub(crate) struct NodeArena {
    slots: SlotArena,
    next_tree: u32,
    tags: Vec<&'static str>,
    tag_ids: BTreeMap<&'static str, TagId>,
    /// 与元素槽位一一对应；NodeSlot.payload 就是这里的下标。
    elements: Vec<Option<ElementData>>,
    texts: Pool<TextData>,
    shows: Pool<ShowData>,
    forces: Pool<ForData>,
    aux: AuxArenas,
    /// 每棵树一份绑定槽表；树关闭后随最后一个节点释放而丢弃。
    binding_tables: BTreeMap<TreeKey, BindingTable>,
}

impl NodeArena {
    fn new() -> Self {
        Self {
            slots: SlotArena::new(),
            next_tree: 1,
            tags: Vec::new(),
            tag_ids: BTreeMap::new(),
            elements: Vec::new(),
            texts: Pool::new(),
            shows: Pool::new(),
            forces: Pool::new(),
            aux: AuxArenas::new(),
            binding_tables: BTreeMap::new(),
        }
    }

    fn binding_table(&self, tree: TreeKey) -> Option<&BindingTable> {
        self.binding_tables.get(&tree)
    }

    fn binding_table_mut(&mut self, tree: TreeKey) -> &mut BindingTable {
        self.binding_tables
            .entry(tree)
            .or_insert_with(BindingTable::new)
    }

    /// 树的全部节点释放后丢弃绑定表；重新打开同一个树槽位会建立空表。
    fn drop_binding_table(&mut self, tree: TreeKey) {
        if let Some(table) = self.binding_tables.remove(&tree) {
            debug_assert_eq!(
                table.live(),
                0,
                "a retired tree releases every binding slot"
            );
        }
    }

    fn tree_of(&self, node: NodeRef) -> Option<TreeKey> {
        self.slots.get(node).ok().map(|slot| slot.tree)
    }

    fn binding_list_mut(&mut self, id: BindingListId) -> &mut BindingList {
        self.aux
            .binding_lists
            .get_mut(id.raw())
            .expect("element binding-list handles stay live until the element is retired")
    }

    /// 释放一个直接引用；绑定表已随树丢弃时是静默无操作。
    fn release_binding(&mut self, tree: TreeKey, reference: BindingRef) {
        if let Some(table) = self.binding_tables.get_mut(&tree) {
            let released = table.release(reference);
            debug_assert!(released, "a mounted binding slot is live");
        }
    }

    /// 释放元素的整张绑定列表和其中每个槽，列表本身由 `AuxArenas` 归还。
    fn release_binding_list(&mut self, tree: TreeKey, id: BindingListId) {
        let Some(list) = self.aux.binding_lists.get(id.raw()) else {
            return;
        };
        if let Some(table) = self.binding_tables.get_mut(&tree) {
            for (_, reference) in list.iter() {
                let released = table.release(reference);
                debug_assert!(released, "a mounted element binding slot is live");
            }
        }
    }

    /// 分配一棵树的稳定键；耗尽时是 fatal 开发期错误。
    fn allocate_tree(&mut self) -> TreeKey {
        let key = TreeKey::from_raw(self.next_tree);
        self.next_tree = self
            .next_tree
            .checked_add(1)
            .expect("tree key space exhausted");
        key
    }

    fn insert(
        &mut self,
        kind: NodeKindTag,
        payload: u32,
        tree: TreeKey,
        parent: Option<NodeRef>,
    ) -> Result<NodeRef, crate::node::NodeError> {
        self.slots.insert(kind, payload, tree, parent)
    }

    fn get(&self, node: NodeRef) -> Result<&crate::node::NodeSlot, crate::node::NodeError> {
        self.slots.get(node)
    }

    fn require_kind(
        &self,
        node: NodeRef,
        kind: NodeKindTag,
    ) -> Result<&crate::node::NodeSlot, crate::node::NodeError> {
        self.slots.require_kind(node, kind)
    }

    fn set_payload(&mut self, node: NodeRef, payload: u32) -> Result<(), crate::node::NodeError> {
        self.slots.set_payload(node, payload)
    }

    /// 释放节点身份、它的 payload、绑定槽与辅助列表；重复释放无操作。
    ///
    /// 返回随 payload 一起摘除、需要调用方在 State 借用之外析构的用户值
    /// （Show/For 的 factory 与行驱动）。文本与元素 payload 只含绑定句柄与
    /// 静态数据，直接在这里释放。
    fn release(&mut self, node: NodeRef) -> Vec<Box<dyn Any>> {
        let mut deferred: Vec<Box<dyn Any>> = Vec::new();
        if let Ok(slot) = self.slots.get(node) {
            let kind = slot.kind;
            let payload = slot.payload;
            let tree = slot.tree;
            match kind {
                Some(NodeKindTag::Element) => {
                    if let Some(data) = self
                        .elements
                        .get_mut(payload as usize)
                        .and_then(Option::take)
                    {
                        self.release_binding_list(tree, data.aux.bindings);
                        self.aux.release(data.aux);
                    }
                }
                Some(NodeKindTag::Text) => {
                    if let Some(data) = self.texts.release(payload) {
                        self.release_binding(data.tree, data.binding);
                    }
                }
                Some(NodeKindTag::Show) => {
                    if let Some(data) = self.shows.release(payload) {
                        self.release_binding(tree, data.when);
                        deferred.push(Box::new(data));
                    }
                }
                Some(NodeKindTag::For) => {
                    if let Some(data) = self.forces.release(payload) {
                        if let MountedForRows::Read(binding) = &data.rows {
                            self.release_binding(tree, *binding);
                        }
                        deferred.push(Box::new(data));
                    }
                }
                _ => {}
            }
        }
        self.slots.release(node);
        deferred
    }

    fn reserve_text(&mut self, data: TextData) -> u32 {
        self.texts.reserve(data)
    }

    fn text(&self, payload: u32) -> &TextData {
        self.texts
            .get(payload)
            .expect("a live text node has a text payload")
    }

    fn reserve_show(&mut self, data: ShowData) -> u32 {
        self.shows.reserve(data)
    }

    fn show(&self, payload: u32) -> &ShowData {
        self.shows
            .get(payload)
            .expect("a live Show node has a Show payload")
    }

    fn take_show(&mut self, payload: u32) -> ShowData {
        self.shows
            .take(payload)
            .expect("a live Show node has a Show payload")
    }

    fn put_show(&mut self, payload: u32, data: ShowData) {
        self.shows.put(payload, data);
    }

    fn reserve_for(&mut self, data: ForData) -> u32 {
        self.forces.reserve(data)
    }

    fn for_node(&self, payload: u32) -> &ForData {
        self.forces
            .get(payload)
            .expect("a live For node has a For payload")
    }

    fn take_for(&mut self, payload: u32) -> ForData {
        self.forces
            .take(payload)
            .expect("a live For node has a For payload")
    }

    fn put_for(&mut self, payload: u32, data: ForData) {
        self.forces.put(payload, data);
    }

    fn slot_exists(&self, node: NodeRef) -> bool {
        self.slots.slot_exists(node)
    }

    fn live(&self) -> usize {
        self.slots.live()
    }

    fn storage_len(&self) -> usize {
        self.slots.storage_len()
    }

    fn intern_tag(&mut self, tag: &'static str) -> TagId {
        if let Some(id) = self.tag_ids.get(tag) {
            return *id;
        }
        let id = TagId::from_index(self.tags.len());
        self.tags.push(tag);
        self.tag_ids.insert(tag, id);
        id
    }

    fn tag(&self, id: TagId) -> &'static str {
        self.tags
            .get(id.raw() as usize)
            .copied()
            .expect("tag ids come from this registry")
    }

    fn place_element_data(&mut self, slot: usize, data: ElementData) {
        if slot == self.elements.len() {
            self.elements.push(Some(data));
        } else {
            debug_assert!(slot < self.elements.len(), "element slots are pinned");
            self.elements[slot] = Some(data);
        }
    }

    fn element_data(&self, slot: usize) -> Option<&ElementData> {
        self.elements.get(slot).and_then(Option::as_ref)
    }

    fn reserve_element_aux(&mut self, seed: AuxSeed) -> AuxHandles {
        self.aux.reserve(seed)
    }

    fn attrs(&self, id: AttrListId) -> &[MountedAttr] {
        self.aux.attrs.get(id.raw()).map_or(&[], Vec::as_slice)
    }

    fn attrs_mut(&mut self, id: AttrListId) -> &mut Vec<MountedAttr> {
        self.aux
            .attrs
            .get_mut(id.raw())
            .expect("element attr handles stay live until the element is retired")
    }

    fn class_styles(&self, id: StyleListId) -> &'static [zenui_style::StyleDeclaration] {
        self.aux.class_styles.get(id.raw()).copied().unwrap_or(&[])
    }

    fn inline_styles(&self, id: StyleListId) -> &[MountedInlineStyle] {
        self.aux
            .inline_styles
            .get(id.raw())
            .map_or(&[], Vec::as_slice)
    }

    fn inline_styles_mut(&mut self, id: StyleListId) -> &mut Vec<MountedInlineStyle> {
        self.aux
            .inline_styles
            .get_mut(id.raw())
            .expect("element inline-style handles stay live until the element is retired")
    }

    fn events(&self, id: EventListId) -> &[usize] {
        self.aux.events.get(id.raw()).map_or(&[], Vec::as_slice)
    }

    fn edit(&self, id: EditStateId) -> &LocalState {
        self.aux
            .edits
            .get(id.raw())
            .expect("element edit handles stay live")
    }

    fn edit_mut(&mut self, id: EditStateId) -> &mut LocalState {
        self.aux
            .edits
            .get_mut(id.raw())
            .expect("element edit handles stay live")
    }

    fn semantics(&self, id: SemanticsId) -> SnapshotSemantics {
        self.aux
            .semantics
            .get(id.raw())
            .copied()
            .unwrap_or_default()
    }

    /// 当前存活的辅助句柄总数；测试用它验证元素卸载时的释放。
    #[cfg(test)]
    fn aux_live(&self) -> usize {
        self.aux.live()
    }
}

/// 文本节点的 payload：绑定槽引用；已提交文本只在 `BindingSlot.current`。
struct TextData {
    binding: BindingRef,
    /// 所属树；绑定表按树索引。
    tree: TreeKey,
    /// 节点身份；补丁按 `(tree, node, part)` 去重。
    node: NodeRef,
}

/// 元素挂载时一次性写入辅助 arena 的初始列表。
struct AuxSeed {
    attrs: Vec<MountedAttr>,
    class_styles: &'static [zenui_style::StyleDeclaration],
    inline_styles: Vec<MountedInlineStyle>,
    events: Vec<usize>,
    edit: LocalState,
    semantics: SnapshotSemantics,
}

struct AuxArenas {
    attrs: Pool<Vec<MountedAttr>>,
    class_styles: Pool<&'static [zenui_style::StyleDeclaration]>,
    inline_styles: Pool<Vec<MountedInlineStyle>>,
    events: Pool<Vec<usize>>,
    edits: Pool<LocalState>,
    binding_lists: Pool<BindingList>,
    semantics: Pool<SnapshotSemantics>,
}

impl AuxArenas {
    const fn new() -> Self {
        Self {
            attrs: Pool::new(),
            class_styles: Pool::new(),
            inline_styles: Pool::new(),
            events: Pool::new(),
            edits: Pool::new(),
            binding_lists: Pool::new(),
            semantics: Pool::new(),
        }
    }

    fn reserve(&mut self, seed: AuxSeed) -> AuxHandles {
        AuxHandles {
            attrs: AttrListId::from_raw(self.attrs.reserve(seed.attrs)),
            class_styles: StyleListId::from_raw(self.class_styles.reserve(seed.class_styles)),
            inline_styles: StyleListId::from_raw(self.inline_styles.reserve(seed.inline_styles)),
            events: EventListId::from_raw(self.events.reserve(seed.events)),
            edit: EditStateId::from_raw(self.edits.reserve(seed.edit)),
            bindings: BindingListId::from_raw(self.binding_lists.reserve(BindingList::default())),
            semantics: SemanticsId::from_raw(self.semantics.reserve(seed.semantics)),
        }
    }

    fn release(&mut self, handles: AuxHandles) {
        self.attrs.release(handles.attrs.raw());
        self.class_styles.release(handles.class_styles.raw());
        self.inline_styles.release(handles.inline_styles.raw());
        self.events.release(handles.events.raw());
        self.edits.release(handles.edit.raw());
        self.binding_lists.release(handles.bindings.raw());
        self.semantics.release(handles.semantics.raw());
    }

    fn live(&self) -> usize {
        self.attrs.live()
            + self.class_styles.live()
            + self.inline_styles.live()
            + self.events.live()
            + self.edits.live()
            + self.binding_lists.live()
            + self.semantics.live()
    }

    /// live 辅助列表的堆字节；class 样式切片是进程级静态数据，只计句柄。
    fn memory_bytes(&self) -> usize {
        let attrs: usize = self
            .attrs
            .live_values()
            .map(|list| {
                std::mem::size_of::<Vec<MountedAttr>>()
                    + list.capacity() * std::mem::size_of::<MountedAttr>()
            })
            .sum();
        let class_styles = self.class_styles.live()
            * std::mem::size_of::<&'static [zenui_style::StyleDeclaration]>();
        let inline_styles: usize = self
            .inline_styles
            .live_values()
            .map(|list| {
                std::mem::size_of::<Vec<MountedInlineStyle>>()
                    + list.capacity() * std::mem::size_of::<MountedInlineStyle>()
            })
            .sum();
        let events: usize = self
            .events
            .live_values()
            .map(|list| {
                std::mem::size_of::<Vec<usize>>() + list.capacity() * std::mem::size_of::<usize>()
            })
            .sum();
        let edits: usize = self
            .edits
            .live_values()
            .map(|local| {
                std::mem::size_of::<LocalState>()
                    + match local {
                        LocalState::TextInput(editor) => {
                            editor.value.capacity()
                                + editor.history.undo_bytes
                                + editor.history.redo_bytes
                        }
                        LocalState::None | LocalState::Checkbox { .. } => 0,
                    }
            })
            .sum();
        let binding_lists: usize = self
            .binding_lists
            .live_values()
            .map(crate::node::BindingList::heap_bytes)
            .sum();
        let semantics = self.semantics.live() * std::mem::size_of::<SnapshotSemantics>();
        attrs + class_styles + inline_styles + events + edits + binding_lists + semantics
    }

    fn storage_slots(&self) -> usize {
        self.attrs.storage_len()
            + self.class_styles.storage_len()
            + self.inline_styles.storage_len()
            + self.events.storage_len()
            + self.edits.storage_len()
            + self.binding_lists.storage_len()
            + self.semantics.storage_len()
    }
}

impl fmt::Debug for NodeArena {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeArena")
            .field("live", &self.live())
            .field("storage", &self.storage_len())
            .field("aux_live", &self.aux.live())
            .finish()
    }
}

static NEXT_RUNTIME: AtomicU32 = AtomicU32::new(1);

/// 一棵已提交树的身份：headless 根，或目录中的窗口键。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum TreeSlot {
    Root,
    Window(&'static str),
}

/// 一棵已提交界面，以及它拥有的 Owner、焦点与结算前序。
struct MountedTree {
    nodes: Vec<MountedNode>,
    owner: u32,
    focused: Option<usize>,
    /// 记录焦点时的元素身份；槽位复用后 `focused` 不再代表原节点。
    focused_id: Option<NodeId>,
    /// 焦点元素的 tag；元素卸载后仍用于同 tag 焦点接任。
    focused_tag: Option<&'static str>,
    /// 刷新前的全部元素顺序及其身份；接任只从这些旧身份里选。
    settle_before: Option<Vec<(usize, NodeId)>>,
    /// 只在这棵树出现有效呈现变化时取新值；不同树互不影响。
    revision: u64,
    /// 最近一次构建的呈现快照；revision 仍匹配时重复读取共享同一个 `Arc`
    /// 根。隐藏树在 flush 推进 revision 后保留旧根，快照构建延迟到第一次
    /// 读取（show 或任何呈现读取入口）。
    snapshot: RefCell<Option<PresentationSnapshot>>,
    /// 上次成功发布的快照；`presentation_update` 据此计算累计 delta。
    /// 隐藏窗口在 hide 时清空，重新显示后的首次发布因此是完整根。
    published: RefCell<Option<PresentationSnapshot>>,
    /// 最近一次提交时的已发布帧；每次 revision 推进时重建。
    /// turn 报告与它比较，未发布的本地帧不会污染基线。
    committed: Option<Rc<CommittedPresentation>>,
}

/// 一个窗口化 `For` 的挂载窗口：从 `first` 行开始挂载 `count` 行。
///
/// 请求按行带身份保存；运行时把区间夹到当前行数，并允许聚焦行在窗口外
/// 一行以内时把窗口扩大一行。`count` 为零表示该行带当前不挂载任何行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowWindow {
    first: usize,
    count: usize,
}

impl RowWindow {
    /// 从 `first` 行开始挂载 `count` 行。
    pub const fn new(first: usize, count: usize) -> Self {
        Self { first, count }
    }

    /// 请求的起始行。
    pub const fn first(self) -> usize {
        self.first
    }

    /// 请求挂载的行数。
    pub const fn count(self) -> usize {
        self.count
    }
}

/// 一次批量行窗口结构 turn 的请求与提交记录。
#[derive(Default)]
struct RowWindowBatch {
    /// 本批改变了请求的行带。
    bands: BTreeSet<u64>,
    /// 已经被对应 `For` 消费并提交的行带；失败时这些行带需要一次修复
    /// 刷新才能把已提交的行搬回旧窗口。
    applied: BTreeSet<u64>,
}

/// 没有宿主窗口时的默认挂载行数；ADR-0011 要求它远大于常见视口行数。
const DEFAULT_WINDOW_ROWS: usize = 32;

/// 未声明 `row-height` 的 For 超过该行数时给出一次诊断；全量挂载仍发生。
pub const NON_WINDOWED_FOR_WARN_ROWS: usize = 1_000;

/// 一个 Runtime 的应用会话状态。
#[derive(Default)]
struct SessionState {
    /// 未声明时使用 `QuitOnLastClose`。
    policy: SessionPolicy,
    declared: bool,
    /// 显式退出已开始；之后的窗口打开与会话动作被拒绝。
    quitting: bool,
    /// UI 处理期排队、在窗口请求之后结算的会话动作。
    requests: Vec<SessionAction>,
}

/// 自上次 flush 以来所有 Store 提交的累计净变化与更新行。
///
/// 以日志形式保存每次提交：flush 开始时记下长度，成功结束后只丢弃本次
/// flush 已经消费的前缀。结构/工厂执行中产生的新提交留给下一次 flush 的
/// step 0（与重新执行结构遍历相比，这是不丢删除行的最小正确行为）。
///
/// `updated` 记录事务对开始前已存活的行发起过的 `update`，包含相等写入——
/// 它们不产生净变化，但文本输入的 `value` 绑定需要据此结算本地编辑。同一
/// 事务内先插入后更新的行由 `changes.inserted` 表达，不在 `updated` 中。
///
/// 写尝试分为两类：
///
/// - 真实值变化（`changes.fields`）不受 turn 归属限制：它总是推进对应字段
///   的尝试代数，让已挂载编辑器重新观察并结算到已提交值。否则一条过期或
///   flush 内产生的真实写入只会更新普通绑定，编辑器保留过期本地文本，
///   用户的下一次编辑会以旧值覆盖它。
/// - 相等写入（`updated` 中没有字段差异的行）是“处理器处理过这次编辑”的
///   信号，只在记录它的 turn 的 flush 里推进，且记录时不在 flush 中：在
///   turn 开始前记录、但该 turn 没有走到 step 0（例如处理器收尾在刷新前
///   返回 fault）的尝试，会在下一个 turn 的 step 0 被丢弃；flush 内部由
///   memo/工厂发起、或从更早一次同 turn flush 遗留下来的等值尝试，也不能
///   越过后续编辑的派发快照。记录被消费一次后同样清空 `updated`，失败的
///   flush 重试不会重放它。
struct PendingEntry {
    store: StoreId,
    changes: ChangeSet,
    updated: Vec<RowId>,
    /// 记录这条提交时 [`PendingChanges::turn`] 的值。
    turn: u64,
    /// 记录这条提交时是否有 flush 正在进行。
    in_flush: bool,
}

#[derive(Default)]
struct PendingChanges {
    log: Vec<PendingEntry>,
    /// 当前 turn 序号；每个 turn 开始时推进。观察者在 turn 之外收到提交时
    /// 记录最近一次 turn 的序号，因此这类尝试不会被下一个 turn 误用。
    turn: u64,
    /// 正在执行的 flush 深度；观察者回调只借用 `PendingChanges`，不能读
    /// `State::phase`，因此用这个计数判断提交是否由 flush 内的值阶段发起。
    /// 独立 `Cell` 让 guard 的 Drop 不依赖 `PendingChanges` 是否被借用。
    flushing: Rc<Cell<u32>>,
    /// 净变化非空的提交总数（单调）。等值写入只有 `updated` 行，不计数；
    /// change turn 用它区分处理器的真实 Store 写入与本地默认。
    net_commits: u64,
}

/// flush 期间的提交归属：memo/工厂在刷新内发起的写入不是处理器对某次
/// 编辑的响应。guard 在提前返回与 panic 展开时都会退避。
struct FlushScope {
    flushing: Rc<Cell<u32>>,
}

impl FlushScope {
    fn enter(pending: &Rc<RefCell<PendingChanges>>) -> Self {
        let flushing = Rc::clone(&pending.borrow().flushing);
        flushing.set(flushing.get().saturating_add(1));
        Self { flushing }
    }
}

impl Drop for FlushScope {
    fn drop(&mut self) {
        self.flushing.set(self.flushing.get().saturating_sub(1));
    }
}

impl PendingChanges {
    fn record(&mut self, store: StoreId, changes: &ChangeSet, updated: &[RowId]) {
        if changes.is_empty() && updated.is_empty() {
            return;
        }
        if !changes.is_empty() {
            self.net_commits = self.net_commits.wrapping_add(1);
        }
        self.log.push(PendingEntry {
            store,
            changes: changes.clone(),
            updated: updated.to_vec(),
            turn: self.turn,
            in_flush: self.flushing.get() > 0,
        });
    }

    /// 净变化非空的提交总数；与日志长度不同，等值写入不计入。
    fn net_commits(&self) -> u64 {
        self.net_commits
    }

    /// 新 turn 开始：之后记录的提交归属这个 turn。
    ///
    /// 之前仍留在日志里的提交的等值尝试不会在新 turn 的 step 0 推进写尝试
    /// 代数，真实值变化仍会送达编辑器；它们记录的净变化与删除行照常结算。
    fn begin_turn(&mut self) {
        self.turn = self.turn.wrapping_add(1);
    }

    fn removed(&self) -> impl Iterator<Item = RowId> + '_ {
        self.log
            .iter()
            .flat_map(|entry| entry.changes.removed.iter().copied())
    }

    /// 成员真正迁移过的 Store。
    fn changed_stores(&self) -> impl Iterator<Item = StoreId> + '_ {
        self.log
            .iter()
            .filter(|entry| !entry.changes.membership.is_empty())
            .map(|entry| entry.store)
    }

    /// 净变化非空的提交所属 Store；通用投影 `For` 据此保守重跑。
    ///
    /// 只有相等写入的提交不改变成员、顺序或行数据，不重跑结构触发。
    fn stores(&self) -> impl Iterator<Item = StoreId> + '_ {
        self.log
            .iter()
            .filter(|entry| !entry.changes.is_empty())
            .map(|entry| entry.store)
    }

    /// 每次提交的 Store 归属、净变化、更新行、记录时的 turn 与 flush 归属；
    /// 字段失效按精确 `(row, field)` 应用，更新行按写尝试推进编辑器代数。
    ///
    /// 调用方应用完更新行后必须清空该切片。flush 因值阶段失败而保留整条
    /// 日志供重试时，`updated` 中的等值尝试不能重放（重试只会看到空切片），
    /// 否则过期尝试会越过后续 turn 的派发快照；`changes.fields` 与
    /// `removed` 则不在此限：重试会再次推进它们的字段/行尝试代数，这只让
    /// 已送达的真实变化重新结算，不会把等值写入冒充成新的处理器处理。
    /// 只有真正代表本 turn 处理器写入的等值尝试会推进代数，其余只清空。
    fn entries_mut(
        &mut self,
    ) -> impl Iterator<Item = (StoreId, &ChangeSet, &mut Vec<RowId>, u64, bool)> + '_ {
        self.log.iter_mut().map(|entry| {
            let PendingEntry {
                store,
                changes,
                updated,
                turn,
                in_flush,
            } = entry;
            (*store, &*changes, updated, *turn, *in_flush)
        })
    }

    fn mark(&self) -> usize {
        self.log.len()
    }

    /// 丢弃本次 flush 开始时已经存在的提交；之后追加的提交保留。
    fn drain_consumed(&mut self, mark: usize) {
        self.log.drain(..mark.min(self.log.len()));
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.log.len()
    }

    #[cfg(test)]
    fn is_empty(&self) -> bool {
        self.log.is_empty()
    }
}

/// 把 Store 的提交累计到当前 runtime 的 `PendingChanges`。
///
/// 在 `For` 计划挂载时安装（`ForPlan::attach`）。观察者按 runtime 身份
/// 注册，多个 runtime 可以同时观察同一个 Store；观察者只持弱引用，runtime
/// 释放后返回 `false`，Store 会把它移除。
pub(crate) fn observe_store_commits<R: Row>(store: &zenui_core::model::Store<R>) {
    let Some(state) = context::current_state() else {
        return;
    };
    let key = state.borrow().id;
    let pending = Rc::downgrade(&state.borrow().pending);
    store.set_commit_observer(
        key,
        Some(Rc::new(move |store, changes, updated| {
            let Some(pending) = pending.upgrade() else {
                return false;
            };
            pending.borrow_mut().record(store, changes, updated);
            true
        })),
    );
}

/// 在 State 借用之外执行已摘除 owner 的 cleanup、资源释放与用户值析构。
///
/// `with_state`/`with_state_of` 在闭包返回、释放借用后调用；cleanup 因此
/// 可以安全地通过公开句柄读取仍存活的 Signal/Memo。批次内先按后序执行
/// 全部 cleanup，再释放资源，保证父/子 cleanup 都能看到本批次的存活状态。
///
/// 资源释放只把 Signal/Memo 值、memo 计算闭包、事件处理器与 Show/For
/// factory 从槽位取出并放进 [`State::pending_value_drops`]；被拒绝的 API
/// 参数（创建值、memo 计算闭包、写入值、窗口处理器与 cleanup）同样在那里
/// 排队。真正的用户 `Drop` 在同一个借用之外逐个执行。单条 panic 收敛为
/// [`RuntimeDiagnostic::CleanupPanicked`]，同批次其余值继续析构，槽位已经
/// 回到 free list。
pub(crate) fn drain_disposals(state: &Rc<RefCell<State>>) {
    loop {
        let mut batch = {
            let mut borrowed = state.borrow_mut();
            if borrowed.pending_disposals.is_empty() {
                break;
            }
            std::mem::take(&mut borrowed.pending_disposals)
        };
        state.borrow_mut().disposing += 1;
        for disposal in &mut batch {
            // 同层 cleanup 按注册逆序执行；每条独立捕获 panic。
            for cleanup in disposal.cleanups.drain(..).rev() {
                if let Err(panic) = catch_panic(cleanup) {
                    state.borrow_mut().record_cleanup_panic(panic);
                }
            }
        }
        {
            let mut borrowed = state.borrow_mut();
            for disposal in &mut batch {
                borrowed.release_resources(std::mem::take(&mut disposal.resources));
            }
        }
        drop_pending_values(state);
        state.borrow_mut().disposing -= 1;
    }
    // 防御性收尾：析构登记不依赖释放批次的存在；登记后即使批次已经被
    // 内层 drain 取走，也要在借用之外执行。
    drop_pending_values(state);
}

/// 在 State 借用之外析构释放批次取出的用户值。
///
/// 每条 `Drop` 独立捕获 panic；panic 记为 `CleanupPanicked` 后继续析构
/// 同批次其余值。`Drop` 里重新进入 runtime（读取存活 Signal、cleanup）
/// 时借用已经释放，不会再触发 `RefCell` borrow panic。
fn drop_pending_values(state: &Rc<RefCell<State>>) {
    loop {
        let values = std::mem::take(&mut state.borrow_mut().pending_value_drops);
        if values.is_empty() {
            return;
        }
        for value in values {
            if let Err(panic) = catch_panic(move || drop(value)) {
                state.borrow_mut().record_cleanup_panic(panic);
            }
        }
    }
}

pub(crate) struct State {
    pub(crate) id: u32,
    pub(crate) read_only: u32,
    /// 正在执行 owner cleanup；期间拒绝创建资源与写入。
    pub(crate) disposing: u32,
    /// 等待在 State 借用之外执行的 owner 释放批次（cleanup 是用户代码）。
    pub(crate) pending_disposals: Vec<Disposal>,
    /// 在 State 借用之外析构的用户值：释放批次从槽位取出的 Signal/Memo
    /// 值、memo 计算闭包、事件处理器与 Show/For factory，以及被拒绝的 API
    /// 参数（创建值、写入值、窗口处理器、cleanup）。它们在 State 借用之外
    /// 逐个析构；单条 `Drop` panic 记为 `CleanupPanicked`，同批次其余值继续
    /// 析构。
    pending_value_drops: Vec<Box<dyn Any>>,
    /// 正在挂载或刷新的树；元素挂载时记录自己的树，查找为 O(1)。
    building_tree: Option<TreeSlot>,
    /// 统一 UI 节点身份；旧 payload 存储仍由 elements/components/trees 承担。
    nodes: NodeArena,
    /// runtime 树槽位到 arena 树键的映射。
    arena_trees: BTreeMap<TreeSlot, TreeKey>,
    /// 反向映射：从节点槽位的 TreeKey 解析回 runtime 树槽位。
    arena_tree_slots: BTreeMap<TreeKey, TreeSlot>,
    /// 树 revision 的唯一分配器；每个树只在自身变化时取新值。
    next_tree_revision: u64,
    /// 自上次刷新以来出现可见变化的树；树在刷新期间被临时取出，
    /// 因此不能把标记存放在 `MountedTree` 内。
    dirty_trees: BTreeSet<TreeSlot>,
    /// 自上次公开 `Runtime::refresh` 报告以来 revision 推进的树。
    changed_trees: BTreeSet<TreeSlot>,
    /// 本次刷新观察到的读取失败；绑定保留最后值，诊断按值去重。
    pub(crate) read_faults: Vec<ReadFault>,
    /// 本 turn 已提交的绑定补丁；按 `(tree, node, part)` 去重。
    binding_patches: BindingPatchLog,
    /// 自上次 flush 以来的 Store 提交；观察者持弱引用，避免在写事务内
    /// 再次借用 State。
    pending: Rc<RefCell<PendingChanges>>,
    /// 刷新轮次；同一 binding 每轮最多求值一次，焦点结算会开启新一轮。
    refresh_round: u64,
    /// 脏依赖代数；值绑定不直接读它，相等写入不推进。
    pub(crate) write_epochs: BTreeMap<DepKey, u64>,
    /// 命中已挂载消费者的真实值失效总数（单调）。change 与文本 panic 的
    /// 收尾据此区分“处理器写了可见状态”和控件本地默认/回滚的临时脏标记；
    /// 等值写入不推进。
    pub(crate) visible_writes: u64,
    /// 字段写入尝试代数；相等写入同样推进，文本编辑器据此判断处理器
    /// 是否处理过这次编辑。
    pub(crate) field_writes: BTreeMap<crate::node::FieldKey, u64>,
    /// 删除提交留下的行；值阶段仍能读到本帧的失效代数，值阶段完成后才
    /// 丢弃它们的写入历史，避免事务历史随删除行数增长。
    pub(crate) pending_row_purges: BTreeSet<RowId>,
    /// 本次 flush 的值阶段是否因失败或 panic 没有完整执行。
    ///
    /// 删除清理与已消费提交的丢弃只依赖值阶段，而不是整次刷新是否成功：
    /// 值阶段完整执行后，结构错误的失败刷新若保留提交日志，下一次重试会
    /// 按 `removed × fields` 重放失效与尝试。值阶段不完整时必须保留日志与
    /// 待清理行，否则尚未读到删除帧的绑定会按回落的代数误判“没有变化”。
    pub(crate) value_stage_incomplete: bool,
    /// 已丢弃提交日志但结构尚未结算的删除行与成员迁移 Store。
    ///
    /// step 0 消费提交后把它们记在这里；结构错误的重试期间仍要跳过这些
    /// 行上的 memo，否则已删除行的 memo 会在卸载前重算。结构结算成功
    /// （或没有已提交界面）后清空，不作为长期历史保留。
    pub(crate) pending_quarantine_rows: BTreeSet<RowId>,
    pub(crate) pending_quarantine_stores: BTreeSet<StoreId>,
    pub(crate) write_error: Option<WriteError>,
    /// 不属于任何拟议结构作用域（`Phase::Binding` 的普通求值）的 staging
    /// 写入；第一个被拒绝的操作。拟议结构在发布前据此整批失败。
    pub(crate) structure_write: Option<&'static str>,
    /// 拟议结构作用域的写入标记栈。
    ///
    /// 每一层 Show 分支、For 求值与组件 setup 在开始时压入自己的槽；写入
    /// 拒绝记录到最内层槽。作用域退出时把未消费的标记并入父槽（或上面的
    /// `structure_write`），由外层发布前检查或 turn 收尾报告。嵌套作用域
    /// 因此只消费自己求值期间记录的标记，不能偷走外层作用域先前的拒绝。
    pub(crate) structure_write_scopes: Vec<Option<&'static str>>,
    /// 显式结构 staging 作用域深度。
    ///
    /// Show/For 的拟议结构不只包含 factory 调用本身：factory 返回的
    /// [`MountPlan`] 里的 `Children`/`Factory` 节点在 `mount_plan` 中执行，
    /// 嵌套组件在 `Phase::Setup` 中运行用户代码，Show 分支还会先预刷新。
    /// 这些用户代码都不在 `Phase::Binding` 的检查点之后；用作用域而不是
    /// 单个 phase 标记，写入拒绝才能覆盖整个拟议结构并在发布前检查。
    pub(crate) structure_staging: u32,
    /// 非 turn 的公开刷新收集的额外失败树；由 `RefreshReport::errors` 交付。
    ///
    /// turn 内的多树失败进入该 turn 的报告（`TurnReport::errors`），不走
    /// 这里。每次非 turn 刷新开始时清空，避免旧的旁路错误留给下一次刷新。
    refresh_errors: Vec<MountError>,
    /// Todo 是通用行模型的第一个实例化；行身份与业务键都由它维护。
    pub(crate) todo_store: zenui_core::model::Store<TodoRow>,
    /// 按 `StoreId` 注册的通用行读取器；`Field<T>` 读取与删除行失效都经它。
    pub(crate) store_readers: BTreeMap<StoreId, StoreReader>,
    /// 业务键种子；只在事务成功提交后推进，失败的事务不消耗键。
    pub(crate) next_todo_key: u64,
    /// 旧 `RowSet` 投影缓存，按 membership/order revision 失效。
    pub(crate) rowset_cache: [Option<CachedRowSet>; 3],
    pub(crate) store_counters: Counters,
    /// 动态绑定槽求值次数；与 `store_counters` 的 Store 指标分开。
    ///
    /// 性能门禁按 turn 读取差值；静态/once 槽在挂载时提交，不计入。
    pub(crate) binding_evaluations: u64,
    /// 成功完成的 memo compute 次数；只统计生产 memo 路径。
    pub(crate) memo_recomputes: u64,
    /// 开发诊断及其窗口归属；由下一次公开刷新报告或显式排空取走。
    pub(crate) diagnostics: Vec<DiagnosticEntry>,
    /// 当前生命周期动作的窗口归属；诊断在产生时记录它。
    pub(crate) diagnostic_window: Option<&'static str>,
    pub(crate) phase: Phase,
    pub(crate) fault: Option<ContextFault>,
    /// 本批工作里第一起被拒绝的隐式 Signal/Memo 创建；由 turn/flush 边界取走。
    pub(crate) creation_error: Option<crate::owner::CreationError>,
    /// 当前 turn 的预算计数与暂存错误；Idle → turn 时清零。
    turn: TurnState,
    /// 下一个 turn 的单调身份；0 保留给“不在任何 turn 内”的记录。
    next_turn_epoch: u64,
    pub(crate) appearance: Appearance,
    pub(crate) signals: Vec<SignalCell>,
    pub(crate) memos: Vec<MemoCell>,
    /// 已释放的 Signal/Memo 槽位；复用时递增代际。
    pub(crate) free_signals: Vec<u32>,
    pub(crate) free_memos: Vec<u32>,
    pub(crate) reverse: BTreeMap<DepKey, BTreeSet<u32>>,
    /// 绑定消费者索引：来源 → 依赖它的挂载节点；`by_node` 是释放时的反向表。
    ///
    /// 与 `reverse`（memo 之间的依赖边）分开：这里只登记绑定/结构触发。
    pub(crate) consumer_edges: BTreeMap<DepKey, Vec<crate::node::ConsumerRef>>,
    consumer_nodes: BTreeMap<(TreeKey, NodeRef), Vec<DepKey>>,
    /// 待求值的值绑定节点与结构触发节点；来源写入/挂载时标脏。
    dirty_value_nodes: BTreeSet<(TreeKey, NodeRef)>,
    dirty_structure_nodes: BTreeSet<(TreeKey, NodeRef)>,
    /// `memo_deps_unsettled` 的复用工作区；避免每次绑定检查都分配集合。
    pub(crate) memo_walk_stack: RefCell<Vec<u32>>,
    pub(crate) memo_walk_seen: RefCell<Vec<u32>>,
    pub(crate) memo_walk_stamp: Cell<u32>,
    pub(crate) computing: Vec<(u32, Vec<DepKey>)>,
    pub(crate) once_reads: u64,
    owners: BTreeMap<u32, OwnerRecord>,
    next_owner: u32,
    pub(crate) current_owner: Option<u32>,
    events: Vec<Option<Event>>,
    elements: Vec<MountedElement>,
    components: Vec<MountedComponent>,
    /// 卸载后保留 NodeId tombstone 的槽位；新挂载复用并换新 generation。
    free_elements: Vec<usize>,
    free_components: Vec<usize>,
    free_events: Vec<usize>,
    trees: BTreeMap<TreeSlot, MountedTree>,
    app_setup: bool,
    window_factory_ran: bool,
    catalog: BTreeMap<&'static str, CatalogEntry>,
    primary: Option<&'static str>,
    catalog_declared: bool,
    focused_window: Option<&'static str>,
    windows: BTreeMap<&'static str, WindowRecord>,
    /// runtime 全局窗口槽分配器；槽位单调递增、不复用。
    next_activation_slot: u32,
    /// UI 处理期排队、在事件/交付结算后执行的窗口生命周期请求。
    window_requests: Vec<WindowRequest>,
    /// 每个 activation 在 factory 中注册的关闭处理器，随窗口关闭释放。
    close_handlers: BTreeMap<&'static str, CloseHandler>,
    /// 每个 activation 在 factory 中注册的文件拖放处理器，随窗口关闭释放。
    drop_handlers: BTreeMap<&'static str, DropHandler>,
    /// 每个 activation 的窗口根 keydown fallback。
    keydown_handlers: BTreeMap<&'static str, WindowKeyDownHandler>,
    /// 命令 handler 内排队关闭请求时继承的关闭来源。
    active_close_source: Option<CloseSource>,
    /// 每个 activation 在 factory 中注册的命令处理器，随窗口关闭释放。
    command_handlers: BTreeMap<&'static str, BTreeMap<&'static str, CommandHandler>>,
    /// 应用级命令处理器；不随窗口关闭释放，运行时启动后拒绝注册。
    app_command_handlers: BTreeMap<&'static str, CommandHandler>,
    /// 应用级托盘声明；由宿主在启动时读取。
    tray: Option<TraySpec>,
    /// 应用会话的最后窗口策略与显式退出状态。
    session: SessionState,
    /// 每个 activation 的只读菜单状态回调，随窗口关闭释放。
    menu_state_handlers: BTreeMap<&'static str, MenuStateHandler>,
    /// 按父窗口键索引的待决关闭 epoch；存在即表示父窗口输入被挂起。
    close_epochs: BTreeMap<&'static str, CloseEpoch>,
    /// UI 处理期排队的 Allow/Deny 回复，在事件/交付结算后执行。
    close_replies: Vec<CloseReplyRequest>,
    next_close_epoch: u64,
    /// 窗口打开/关闭/隐藏/显示时递增；原生宿主据此跳过无变化的扫描。
    window_revision: u64,
    /// 已构建的 presentation snapshot 次数；宿主与基准用它验证滚动不重建快照。
    presentation_builds: Cell<u64>,
    /// 宿主为窗口化 For 声明的行窗口，按行带键索引。
    row_windows: BTreeMap<u64, RowWindow>,
    /// 每个 For owner 拥有的行带键；owner 释放时一并丢弃请求。
    owner_bands: BTreeMap<u32, Vec<u64>>,
    next_row_band: u64,
    /// 正在刷新的树在刷新前的焦点元素，供窗口化 For 的行 grace 使用。
    refresh_focus: Option<usize>,
    /// 与 `refresh_focus` 同时捕获的节点身份；槽位复用后原行不再可信。
    refresh_focus_id: Option<NodeId>,
    /// 本帧窗口化 For 卸载了焦点所在行；刷新后按身份清除焦点而不是结算到邻居。
    window_focus_dropped: Option<NodeId>,
    /// 正在进行的批量行窗口结构 turn；只有该 turn 内的刷新会记录哪些
    /// 行带已经消费并提交了请求。
    row_window_batch: Option<RowWindowBatch>,
    pub(crate) tasks: BTreeMap<u32, TaskRecord>,
    pub(crate) next_task: u32,
    /// 已排队、等待宿主弹出的文件选择请求；任务本身在 `tasks` 中。
    pub(crate) pending_file_dialogs: Vec<crate::file_dialog::PendingFileDialog>,
    pub(crate) wake_callback: Arc<RwLock<Option<WakeCallback>>>,
    setup_counts: BTreeMap<&'static str, u64>,
    next_instance: u64,
    unmounts: u64,
    /// 文本编辑谱系归约的有界记录；测试据此刻画分类顺序，不是公开 API。
    text_trace: VecDeque<TextTrace>,
}

/// 拟议结构的回滚标记：补丁日志位置 + 当前树的 dirty 标记。
///
/// 被拒绝的 Show 分支或 For 行不可见，因此它们产生的补丁和“树已变化”
/// 标记都必须回到拟议之前的状态，revision 不能因未提交的结构推进。
#[derive(Clone, Copy)]
struct SpeculationMark {
    patches: BindingPatchMark,
    tree: Option<TreeSlot>,
    was_dirty: bool,
}

/// 旧焦点离开可见集合后的一次结算：旧目标（可选 blur）与接任目标。
struct FocusSettlement {
    old: usize,
    /// 旧目标仍在挂载树中（例如刚被禁用）时，需要向它派发一次 blur。
    blur_old: bool,
    target: Option<usize>,
}

/// 一次待决的 Confirm 关闭；`reply` 保证同一 epoch 只有一个有效回复。
struct CloseEpoch {
    id: u64,
    parent: WindowCtx,
    confirmation: &'static str,
    /// 挂起前父窗口的焦点；Deny 时尝试恢复，节点已消失则走正常结算。
    focus: Option<NodeId>,
    reply: Option<CloseReply>,
}

/// 已排队、尚未执行的关闭回复。
struct CloseReplyRequest {
    request: CloseRequest,
    reply: CloseReply,
}

/// 关闭协议结算失败：错误连同故障位置一起返回。
///
/// 关闭组可能因为组内另一扇窗口的 cleanup 失败（确认窗口先释放，父窗口
/// 随后释放）；入口按这个键记录 `WindowRequestFailed`，而不是一概记到
/// 发起请求或回复的窗口。`Stale` 等目标级拒绝没有单一故障窗口，键只用于
/// 记录路径，记录函数会忽略不可由诊断承载的变体。
struct CloseFailure {
    window: &'static str,
    error: WindowError,
}

impl CloseFailure {
    fn at(window: &'static str, error: WindowError) -> Self {
        Self { window, error }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemInfo {
    /// 行数据来源 Store。
    pub store: StoreId,
    /// 行身份；业务键用应用自己的 Store 按它解析。
    pub row: RowId,
    pub instance: u64,
    pub owner: u32,
}

/// 当前焦点目标的公开身份；`label` 为空表示只有遍历顺序和标签名可用。
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FocusInfo {
    pub tag: &'static str,
    pub label: Option<String>,
}

/// Runtime 开发诊断；由下一次公开刷新报告或显式排空交付。
///
/// 非穷尽：诊断随运行时检查项增加；下游匹配必须保留通配分支。`Display`
/// 给出自包含的英文开发者消息，`MemoValueBinding` 的修复建议附在消息末尾，
/// 内容与 [`RuntimeDiagnostic::suggestion`] 共用同一来源。
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeDiagnostic {
    /// 未声明 `row-height` 的 `For` 超过 [`NON_WINDOWED_FOR_WARN_ROWS`]；
    /// 仍会全量挂载，诊断只提示 O(总行数) 的挂载成本。
    NonWindowedFor { total_rows: usize },
    /// 旧代际的 Signal/Memo 句柄读取了已经复用的槽位；读取已拒绝。
    StaleSource { slot: u32 },
    /// owner cleanup 回调或释放批次中的用户值析构 panic；释放链继续，
    /// panic 被收敛。
    CleanupPanicked(PanicInfo),
    /// 排队窗口请求、会话 `Show`、hide、关闭协议或应用级 `Quit` 的应用
    /// 契约失败：factory/首帧刷新、hide 或关闭协议被拒绝。请求已经结算，
    /// 宿主继续消息循环。失败发生在关闭之前时窗口保持失败前状态；关闭或
    /// quit 的 cleanup 失败是在窗口已经关闭（quit 时还会话已经结束）之后
    /// 报告的，不保证窗口仍存活。目标或来源窗口见
    /// `take_diagnostics_with_windows` 的归属。
    WindowRequestFailed(WindowError),
    /// `Confirm` 关闭处理器返回 `Pending`，但声明的确认窗口在关闭 turn
    /// 结束后仍不可见；父窗口按 `Deny` 失败关闭（fail closed），保持打开
    /// 并恢复输入。运行时在关闭请求结算时直接记录这条诊断，宿主据此继续
    /// 消息循环；它不经过 [`TurnReport`]。
    CloseConfirmationNotShown {
        /// 父窗口 activation。
        window: ActivationId,
        /// 父窗口目录键。
        key: String,
    },
    /// `text-input` 的 `value` 绑定来自 `Memo`（显式 `memo(...)` 或无参数
    /// 闭包降级的隐式 memo），同时声明了 `on:input`。
    ///
    /// `value` 直接绑定 `Signal<String>` 时，写入尝试代数让编辑器能结算一次
    /// 相等写回；memo 没有写入尝试代数，相等重算不推进值变化代数，编辑器
    /// 因此无法确认这次编辑已被处理。把 `value` 换成 `Signal<String>` 才能
    /// 观察相等写入；推荐写法见 [`RuntimeDiagnostic::suggestion`]。
    ///
    /// 每个绑定节点在挂载时只报告一次；同一窗口里的不同编辑器各自一条。
    MemoValueBinding { node: NodeId },
}

impl RuntimeDiagnostic {
    /// 面向开发者的可执行建议；没有固定修复写法时返回 `None`。
    ///
    /// [`RuntimeDiagnostic::MemoValueBinding`] 返回推荐的 Signal 绑定形式，
    /// 宿主可以直接展示；`value` 直接绑定 `Signal<String>` 才能让相等写入
    /// 也结算文本编辑。
    pub const fn suggestion(&self) -> Option<&'static str> {
        match self {
            Self::MemoValueBinding { .. } => Some(
                "bind `value` to a Signal<String> instead: `value={draft}` with \
                 `on:input={move |value: String| draft.set(value)}`",
            ),
            Self::NonWindowedFor { .. }
            | Self::StaleSource { .. }
            | Self::CleanupPanicked(_)
            | Self::WindowRequestFailed(_)
            | Self::CloseConfirmationNotShown { .. } => None,
        }
    }
}

impl fmt::Display for RuntimeDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NonWindowedFor { total_rows } => write!(
                f,
                "For mounted {total_rows} rows without a declared row-height; every row is mounted \
                 eagerly (the warning threshold is {NON_WINDOWED_FOR_WARN_ROWS})"
            ),
            Self::StaleSource { slot } => write!(
                f,
                "a stale Signal/Memo handle read reused slot {slot}; the read was rejected"
            ),
            Self::CleanupPanicked(panic) => write!(f, "cleanup panicked: {panic}"),
            Self::WindowRequestFailed(error) => write!(f, "window request failed: {error}"),
            Self::CloseConfirmationNotShown { window, key } => write!(
                f,
                "window {key} kept close request {window:?} without a visible confirmation window"
            ),
            Self::MemoValueBinding { node } => write!(
                f,
                "text-input `value` binding for {node:?} is a Memo while the element also declares \
                 `on:input`"
            ),
        }?;
        // 建议只有一份来源：Display 附加 suggestion() 的文本，不另写一份。
        if let Some(suggestion) = self.suggestion() {
            write!(f, "; {suggestion}")?;
        }
        Ok(())
    }
}

/// 一条待交付的开发诊断及其产生时的窗口归属。
///
/// 归属在诊断产生时由当前生命周期动作决定，宿主排空时不需要再按 turn
/// 猜测窗口；同一队列仍由 `Runtime::take_diagnostics`、
/// `Runtime::take_diagnostics_with_windows` 与 `RefreshReport::diagnostics`
/// 共享，每条诊断只交付一次。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DiagnosticEntry {
    pub(crate) window: Option<&'static str>,
    pub(crate) diagnostic: RuntimeDiagnostic,
}

/// 自上次公开 [`Runtime::refresh`] 报告以来的有效呈现变化。
///
/// 只统计会改变 presentation snapshot 的变化；空 click、相等写入与纯
/// runtime 计数器变化都不在这里出现。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RefreshReport {
    /// 任一树推进了 revision。
    pub changed: bool,
    /// headless 根树推进了 revision。
    pub root_changed: bool,
    /// revision 推进的窗口键，按字典序排列。
    pub changed_windows: Vec<&'static str>,
    /// 本次刷新遇到的 typed 读取失败；值绑定保留最后已提交值。
    faults: Vec<ReadFault>,
    /// 本次刷新遇到的失败树，按树顺序。
    ///
    /// 每一棵失败的树都在这里，不只第一棵。树内被拒绝的拟议结构不发布，
    /// 该结构保持 turn/刷新前的已提交状态；同一棵树里已经成功的结构提交
    /// 与值绑定仍会呈现，其它树照常刷新。前置条件错误（没有已提交界面）
    /// 仍由 [`Runtime::refresh`] 的 `Err` 表达。
    errors: Vec<MountError>,
    /// 自上次刷新报告或显式排空以来累积的开发诊断。
    ///
    /// 报告与 [`Runtime::take_diagnostics`] 等入口共享同一队列，因此这里
    /// 也可能包含报告之前几次 turn 产生、尚未被取走的诊断。
    diagnostics: Vec<RuntimeDiagnostic>,
}

impl RefreshReport {
    /// 是否有任何有效呈现变化。
    pub const fn changed(&self) -> bool {
        self.changed
    }

    /// revision 推进的窗口键。
    pub fn changed_windows(&self) -> &[&'static str] {
        &self.changed_windows
    }

    /// 本次刷新遇到的 typed 读取失败，按值去重。
    ///
    /// 去重是 flush 级契约：`ReadFault` 不携带树身份，两个窗口读到相同
    /// fault 时只报告一份。
    pub fn faults(&self) -> &[ReadFault] {
        &self.faults
    }

    /// 本次刷新失败的树，按树顺序；每一棵都在这里，不只第一棵。
    ///
    /// 失败树里被拒绝的拟议结构不发布、保持其已提交状态；同一棵树中先
    /// 完成的结构提交与值绑定仍然有效，其它树照常刷新。绑定读取失败单独
    /// 由 [`RefreshReport::faults`] 报告。
    pub fn errors(&self) -> &[MountError] {
        &self.errors
    }

    /// 本次刷新是否没有失败树。
    pub fn is_ok(&self) -> bool {
        self.errors.is_empty()
    }

    /// 自上次刷新报告或显式排空以来累积的开发诊断。
    pub fn diagnostics(&self) -> &[RuntimeDiagnostic] {
        &self.diagnostics
    }
}

/// 记录一个绑定来源的 memo 槽位；其他来源与惰性哨兵没有 memo 依赖。
fn collect_slot_memo(slot: Option<ReadSlot>, live: &mut BTreeSet<u32>) {
    if let Some(ReadSlot::Memo(source)) = slot
        && source.id != crate::signal::REJECTED_SOURCE
    {
        live.insert(source.id);
    }
}

/// 原生控件与显式 focus/blur 处理器决定元素的固有可聚焦性。
fn inherent_focusable(state: &State, tag: &str, events: &[usize]) -> bool {
    matches!(tag, "button" | "text-input" | "checkbox")
        || events.iter().any(|id| {
            state
                .events
                .get(*id)
                .and_then(Option::as_ref)
                .is_some_and(|event| {
                    matches!(event_kind(event), EventKind::Focus | EventKind::Blur)
                })
        })
}

/// 已挂载的用户动作集合；焦点/组合等运行时事件不在此投影里。
fn actions_for_events(state: &State, events: &[usize]) -> SnapshotActions {
    let mut actions = SnapshotActions::default();
    for id in events {
        let Some(event) = state.events.get(*id).and_then(Option::as_ref) else {
            continue;
        };
        match event_kind(event) {
            EventKind::Click => actions.insert(SnapshotAction::Click),
            EventKind::Change => actions.insert(SnapshotAction::Change),
            EventKind::Input => actions.insert(SnapshotAction::Input),
            _ => {}
        }
    }
    actions
}

impl State {
    /// 结构结算完成后释放 quarantine 保留集。
    ///
    /// 删除行与成员迁移只需隔离到结构提交确认；成功一帧后放回正常
    /// memo liveness，避免保留集会随失败历史增长。
    pub(crate) fn clear_quarantine(&mut self) {
        self.pending_quarantine_rows.clear();
        self.pending_quarantine_stores.clear();
    }

    /// 已挂载绑定与结构触发直接引用的 memo，加上它们的 memo 依赖闭包。
    ///
    /// liveness 从每棵树的绑定槽出发；被卸载分支的槽已经归还绑定表，因此不会
    /// 把只被处理器或废弃节点读取的派生值提前结算。`quarantined` 行上的绑定
    /// 在本轮视为 non-live：它们的子树不再作为种子，只服务这些行的 memo
    /// （包括上游依赖）因此不会进入 worklist，边与订阅保留到结构提交。
    pub(crate) fn live_memo_set(&self, quarantined: &BTreeSet<RowId>) -> BTreeSet<u32> {
        let mut live = BTreeSet::new();
        for (slot, tree) in &self.trees {
            if let Some(tree_key) = self.arena_trees.get(slot) {
                self.collect_node_memos(*tree_key, &tree.nodes, quarantined, &mut live);
            }
        }
        let mut stack: Vec<u32> = live.iter().copied().collect();
        while let Some(memo) = stack.pop() {
            let Some(cell) = self.memos.get(memo as usize) else {
                // 绑定槽可能保留已释放或被拒绝的来源；它没有可结算的依赖。
                live.remove(&memo);
                continue;
            };
            for key in &cell.deps {
                if let DepKey::Memo(dep) = key
                    && live.insert(*dep)
                {
                    stack.push(*dep);
                }
            }
        }
        live
    }

    /// 当前 live 数据的内存报告；诊断与内存门禁使用。
    pub(crate) fn memory_report(&self) -> MemoryReport {
        use std::mem::size_of;

        let mut projections: Vec<&RowSet> = self
            .rowset_cache
            .iter()
            .flatten()
            .map(|cached| &cached.set)
            .collect();
        for for_node in self.nodes.forces.live_values() {
            if let Some(rows) = &for_node.committed_rows {
                projections.push(rows);
            }
        }
        let mut unique: Vec<&RowSet> = Vec::new();
        let mut rowset_bytes = 0;
        let mut rowset_shared_count = 0;
        for set in projections {
            if unique.iter().any(|seen| seen.shares_with(set)) {
                continue;
            }
            rowset_bytes += set.heap_bytes();
            rowset_shared_count += set.shared_count();
            unique.push(set);
        }

        let mounted_node_bytes = self.nodes.slots.live() * size_of::<crate::node::NodeSlot>()
            + self.nodes.texts.live() * size_of::<TextData>()
            + self.nodes.elements.iter().flatten().count() * size_of::<crate::node::ElementData>()
            + self.nodes.shows.live() * size_of::<ShowData>()
            + self
                .components
                .len()
                .saturating_sub(self.free_components.len())
                * size_of::<MountedComponent>()
            + self.nodes.aux.memory_bytes()
            + self
                .nodes
                .binding_tables
                .values()
                .map(crate::node::BindingTable::memory_bytes)
                .sum::<usize>();
        let for_bookkeeping_bytes = self
            .nodes
            .forces
            .live_values()
            .map(ForData::bookkeeping_bytes)
            .sum();
        let signal_memo_bytes = self
            .signals
            .iter()
            .filter(|signal| !signal.disposed)
            .map(|signal| size_of::<crate::signal::SignalCell>() + signal.value_bytes)
            .sum::<usize>()
            + self
                .memos
                .iter()
                .filter(|memo| !memo.disposed)
                .map(|memo| {
                    size_of::<crate::signal::MemoCell>()
                        + memo.value_bytes
                        + memo.deps.capacity() * size_of::<crate::context::DepKey>()
                })
                .sum::<usize>();
        let owner_bytes = self
            .owners
            .values()
            .map(|owner| {
                size_of::<OwnerRecord>()
                    + owner.resources.capacity() * size_of::<Resource>()
                    + owner.elements.capacity() * size_of::<usize>()
                    + owner.components.capacity() * size_of::<usize>()
                    + owner.children.capacity() * size_of::<usize>()
            })
            .sum::<usize>();
        let live_store_readers = self
            .store_readers
            .values()
            .filter(|reader| reader.is_live())
            .count();
        let store_reader_bytes = self
            .store_readers
            .values()
            .filter(|reader| reader.is_live())
            .map(StoreReader::memory_bytes)
            .sum::<usize>();

        MemoryReport {
            mounted_node_bytes,
            for_bookkeeping_bytes,
            signal_memo_bytes,
            owner_bytes,
            store_reader_bytes,
            rowset_bytes,
            rowset_shared_count,
            rowset_count: unique.len(),
            live_nodes: self.nodes.slots.live(),
            live_memos: self.memos.iter().filter(|memo| !memo.disposed).count(),
            live_signals: self
                .signals
                .iter()
                .filter(|signal| !signal.disposed)
                .count(),
            live_store_readers,
        }
    }

    /// arena 存储长度与依赖图规模；用于 churn 后的高水位比较。
    pub(crate) fn storage_report(&self) -> StorageReport {
        StorageReport {
            node_slots: self.nodes.slots.storage_len(),
            element_payloads: self.nodes.elements.len(),
            text_payloads: self.nodes.texts.storage_len(),
            show_payloads: self.nodes.shows.storage_len(),
            for_payloads: self.nodes.forces.storage_len(),
            aux_slots: self.nodes.aux.storage_slots(),
            binding_slots: self
                .nodes
                .binding_tables
                .values()
                .map(crate::node::BindingTable::storage_len)
                .sum(),
            signal_slots: self.signals.len(),
            memo_slots: self.memos.len(),
            free_signal_slots: self.free_signals.len(),
            free_memo_slots: self.free_memos.len(),
            owner_records: self.owners.len(),
            memo_deps_live: self.memos.iter().map(|memo| memo.deps.len()).sum(),
            memo_deps_storage: self.memos.iter().map(|memo| memo.deps.capacity()).sum(),
            memo_storage_bytes: self.memos.capacity()
                * std::mem::size_of::<crate::signal::MemoCell>(),
            memo_deps_storage_bytes: self
                .memos
                .iter()
                .map(|memo| memo.deps.capacity())
                .sum::<usize>()
                * std::mem::size_of::<crate::context::DepKey>(),
            dep_entries: self.reverse.len(),
            consumer_edges: self.reverse.values().map(BTreeSet::len).sum(),
            binding_consumer_edges: self.consumer_edges.values().map(Vec::len).sum(),
            binding_consumer_nodes: self.consumer_nodes.len(),
            field_write_entries: self.field_writes.len(),
            write_epoch_entries: self.write_epochs.len(),
            pending_row_purges: self.pending_row_purges.len(),
            cached_row_sets: self.rowset_cache.iter().flatten().count(),
            store_readers: self
                .store_readers
                .values()
                .filter(|reader| reader.is_live())
                .count(),
            store_reader_entries: self.store_readers.len(),
        }
    }

    /// 测试/差分 oracle：全部已挂载树。
    #[cfg(test)]
    pub(crate) fn oracle_trees(&self) -> Vec<TreeKey> {
        self.arena_trees.values().copied().collect()
    }

    /// 测试/差分 oracle：读取一棵树的绑定表。
    #[cfg(test)]
    pub(crate) fn oracle_binding_table(&self, tree: TreeKey) -> Option<&BindingTable> {
        self.nodes.binding_table(tree)
    }

    /// 测试/差分 oracle：在测试里篡改绑定槽以验证 oracle 的检测能力。
    #[cfg(test)]
    pub(crate) fn oracle_binding_table_mut(&mut self, tree: TreeKey) -> Option<&mut BindingTable> {
        Some(self.nodes.binding_table_mut(tree))
    }

    /// 测试/差分 oracle：每棵已挂载树的可见性与已提交快照（包括隐藏窗口）。
    ///
    /// 隐藏窗口拒绝公开的 `presentation_of`，但它的树仍在结算后被推进；
    /// oracle 必须比较这些树，才能覆盖“隐藏期间共享写入仍同步刷新”的路径。
    #[cfg(test)]
    pub(crate) fn oracle_tree_snapshots(&self) -> Vec<(TreeSlot, bool, PresentationSnapshot)> {
        let mut slots: Vec<TreeSlot> = self.trees.keys().copied().collect();
        slots.sort();
        slots
            .into_iter()
            .filter_map(|slot| {
                let snapshot = self.snapshot(slot)?;
                Some((slot, self.tree_is_visible(slot), snapshot))
            })
            .collect()
    }

    /// flush step 0：本帧需要 quarantine 的行。
    ///
    /// 已删除行来自累计的 `ChangeSet.removed`；成员迁移只带 filter 身份，
    /// 因此对成员变化的 Store 上的所有已挂载行做保守隔离，结构提交确认后
    /// 保留的行自然恢复（它们的 memo 在值阶段按需求值）。提交日志在值阶段
    /// 完成后就会丢弃，结构错误的重试期间由 `pending_quarantine_*` 继续
    /// 提供同一组隔离行。
    fn quarantined_rows(&self) -> BTreeSet<RowId> {
        let pending = self.pending.borrow();
        let mut rows: BTreeSet<RowId> = pending.removed().collect();
        let mut changed_stores: BTreeSet<StoreId> = pending.changed_stores().collect();
        drop(pending);
        rows.extend(self.pending_quarantine_rows.iter().copied());
        changed_stores.extend(self.pending_quarantine_stores.iter().copied());
        if changed_stores.is_empty() {
            return rows;
        }
        for tree in self.trees.values() {
            self.walk_for_rows(&tree.nodes, &mut |store, row| {
                if changed_stores.contains(&store) {
                    rows.insert(row);
                }
            });
        }
        rows
    }

    /// 遍历所有已挂载的 For 行：`(行 Store, RowId)`；嵌套 For 一并遍历。
    fn walk_for_rows(&self, nodes: &[MountedNode], visit: &mut impl FnMut(StoreId, RowId)) {
        for node in nodes {
            match node {
                MountedNode::Text(_) => {}
                MountedNode::Element(id) => {
                    self.walk_for_rows(&self.elements[*id].children, visit);
                }
                MountedNode::Component(id) => {
                    self.walk_for_rows(&self.components[*id].children, visit);
                }
                MountedNode::Show(payload) => {
                    if let Some(branch) = &self.nodes.show(*payload).active {
                        self.walk_for_rows(&branch.children, visit);
                    }
                }
                MountedNode::For(payload) => {
                    let data = self.nodes.for_node(*payload);
                    for (row, item) in &data.items {
                        visit(data.store, *row);
                        self.walk_for_rows(&item.children, visit);
                    }
                }
            }
        }
    }

    fn collect_node_memos(
        &self,
        tree: TreeKey,
        nodes: &[MountedNode],
        quarantined: &BTreeSet<RowId>,
        live: &mut BTreeSet<u32>,
    ) {
        let table = self.nodes.binding_table(tree);
        for node in nodes {
            match node {
                MountedNode::Text(payload) => {
                    let data = self.nodes.text(*payload);
                    collect_slot_memo(table.and_then(|table| table.read_slot(data.binding)), live);
                }
                MountedNode::Element(id) => {
                    if let Some(table) = table {
                        for attr in self.element_attrs(*id) {
                            collect_slot_memo(table.read_slot(attr.binding), live);
                        }
                        for style in self.element_inline_styles(*id) {
                            collect_slot_memo(table.read_slot(style.binding), live);
                        }
                    }
                    self.collect_node_memos(tree, &self.elements[*id].children, quarantined, live);
                }
                MountedNode::Component(id) => {
                    self.collect_node_memos(
                        tree,
                        &self.components[*id].children,
                        quarantined,
                        live,
                    );
                }
                MountedNode::Show(payload) => {
                    let show = self.nodes.show(*payload);
                    collect_slot_memo(table.and_then(|table| table.read_slot(show.when)), live);
                    if let Some(branch) = &show.active {
                        self.collect_node_memos(tree, &branch.children, quarantined, live);
                    }
                }
                MountedNode::For(payload) => {
                    let data = self.nodes.for_node(*payload);
                    if let MountedForRows::Read(binding) = data.rows {
                        collect_slot_memo(table.and_then(|table| table.read_slot(binding)), live);
                    }
                    // quarantined 行上的绑定本轮视为 non-live：整棵行子树都不
                    // 作为 liveness 种子，只有外部消费者能把这些 memo 拉回。
                    for (row, item) in &data.items {
                        if quarantined.contains(row) {
                            continue;
                        }
                        self.collect_node_memos(tree, &item.children, quarantined, live);
                    }
                }
            }
        }
    }

    fn new() -> Self {
        let todo_store = zenui_core::model::Store::new(crate::store::todo_schema());
        let mut store_readers = BTreeMap::new();
        store_readers.insert(todo_store.id(), StoreReader::of(todo_store.clone()));
        let mut owners = BTreeMap::new();
        owners.insert(
            0,
            OwnerRecord {
                parent: None,
                children: Vec::new(),
                resources: Vec::new(),
                elements: Vec::new(),
                components: Vec::new(),
                cleanups: Vec::new(),
                disposed: false,
            },
        );
        Self {
            id: NEXT_RUNTIME.fetch_add(1, Ordering::Relaxed),
            read_only: 0,
            disposing: 0,
            pending_disposals: Vec::new(),
            pending_value_drops: Vec::new(),
            building_tree: None,
            nodes: NodeArena::new(),
            arena_trees: BTreeMap::new(),
            arena_tree_slots: BTreeMap::new(),
            next_tree_revision: 1,
            dirty_trees: BTreeSet::new(),
            changed_trees: BTreeSet::new(),
            read_faults: Vec::new(),
            binding_patches: BindingPatchLog::default(),
            pending: Rc::new(RefCell::new(PendingChanges::default())),
            refresh_round: 0,
            write_epochs: BTreeMap::new(),
            visible_writes: 0,
            field_writes: BTreeMap::new(),
            pending_row_purges: BTreeSet::new(),
            value_stage_incomplete: false,
            pending_quarantine_rows: BTreeSet::new(),
            pending_quarantine_stores: BTreeSet::new(),
            write_error: None,
            structure_write: None,
            structure_write_scopes: Vec::new(),
            structure_staging: 0,
            refresh_errors: Vec::new(),
            todo_store: todo_store.clone(),
            store_readers,
            next_todo_key: 1,
            rowset_cache: [None, None, None],
            store_counters: Counters::default(),
            binding_evaluations: 0,
            memo_recomputes: 0,
            diagnostics: Vec::new(),
            diagnostic_window: None,
            phase: Phase::Idle,
            fault: None,
            creation_error: None,
            turn: TurnState::default(),
            next_turn_epoch: 1,
            appearance: Appearance::Light,
            signals: Vec::new(),
            memos: Vec::new(),
            free_signals: Vec::new(),
            free_memos: Vec::new(),
            reverse: BTreeMap::new(),
            consumer_edges: BTreeMap::new(),
            consumer_nodes: BTreeMap::new(),
            dirty_value_nodes: BTreeSet::new(),
            dirty_structure_nodes: BTreeSet::new(),
            memo_walk_stack: RefCell::new(Vec::new()),
            memo_walk_seen: RefCell::new(Vec::new()),
            memo_walk_stamp: Cell::new(0),
            computing: Vec::new(),
            once_reads: 0,
            owners,
            next_owner: 1,
            current_owner: None,
            events: Vec::new(),
            elements: Vec::new(),
            components: Vec::new(),
            free_elements: Vec::new(),
            free_components: Vec::new(),
            free_events: Vec::new(),
            trees: BTreeMap::new(),
            app_setup: false,
            window_factory_ran: false,
            catalog: BTreeMap::new(),
            primary: None,
            catalog_declared: false,
            focused_window: None,
            windows: BTreeMap::new(),
            next_activation_slot: 1,
            window_requests: Vec::new(),
            close_handlers: BTreeMap::new(),
            drop_handlers: BTreeMap::new(),
            keydown_handlers: BTreeMap::new(),
            active_close_source: None,
            command_handlers: BTreeMap::new(),
            app_command_handlers: BTreeMap::new(),
            tray: None,
            session: SessionState::default(),
            menu_state_handlers: BTreeMap::new(),
            close_epochs: BTreeMap::new(),
            close_replies: Vec::new(),
            next_close_epoch: 1,
            window_revision: 0,
            presentation_builds: Cell::new(0),
            row_windows: BTreeMap::new(),
            owner_bands: BTreeMap::new(),
            next_row_band: 1,
            refresh_focus: None,
            refresh_focus_id: None,
            window_focus_dropped: None,
            row_window_batch: None,
            tasks: BTreeMap::new(),
            next_task: 1,
            pending_file_dialogs: Vec::new(),
            wake_callback: Arc::new(RwLock::new(None)),
            setup_counts: BTreeMap::new(),
            next_instance: 1,
            unmounts: 0,
            text_trace: VecDeque::new(),
        }
    }

    /// 追加一条文本编辑谱系事件；超出测试序列所需的长度后丢弃最旧记录。
    fn push_text_trace(&mut self, event: TextTrace) {
        self.text_trace.push_back(event);
        while self.text_trace.len() > TEXT_TRACE_EVENTS {
            self.text_trace.pop_front();
        }
    }

    /// 把编辑器文本推进到派发值并记录这次本地编辑。
    ///
    /// 派发快照在这里取：先落实本 turn 尚未应用的处理器写尝试，再读
    /// `value` 绑定的写入代数。Signal 在处理器内同步推进写入代数；通用行
    /// 的提交原本要等 flush 的 step 0，`on:keydown` 处理器先更新同一行时，
    /// 尝试会落在快照之后，Backspace/Delete 默认编辑会被误判为“处理器
    /// 写过”而结算回已提交值。
    fn dispatch_text_edit(&mut self, element: usize, value: &str) {
        self.apply_dispatch_attempts();
        let epoch = self.element_value_epoch(element);
        let turn = self.current_turn_epoch();
        let trace = {
            let LocalState::TextInput(editor) = self.element_local_mut(element) else {
                unreachable!("dispatch requires a mounted text input");
            };
            editor.dispatch(value, epoch, turn)
        };
        self.push_text_trace(trace);
        self.mark_element_changed(element);
        self.mark_element_value_dirty(element);
    }

    /// 在文本编辑派发之前落实本 turn 的处理器写尝试。
    ///
    /// Signal 的写入代数在处理器内同步推进，派发快照因此天然包含处理器
    /// 已经完成的写入；通用行 Store 的提交先进入 [`PendingChanges`]，原本
    /// 只在 flush 的 step 0 推进尝试代数。派发前按 step 0 的相同规则落实
    /// 同一 turn、非 flush 产生的尝试，快照因此包含编辑之前完成的写入；
    /// `on:input` 等派发之后的写入仍由 step 0 推进，继续结算这次编辑。
    ///
    /// 每份 `Commit::updated` 等值尝试只落实一次：切片立即清空，同一 turn
    /// 后续的派发、同一次 flush 的 step 0 与失败 flush 的重试都不会再应用
    /// 它。一个 turn 至多派发一次文本编辑：处理器内再次派发的编辑进入 FIFO
    /// 队列，由 `drain_queued_intents` 在开始的新 turn 中派发，因此“派发
    /// 之前落实”对每个 turn 只有一次。`!in_flush` 是防御：flush 内产生的
    /// 写入不是处理器对文本编辑的响应，但现有公开入口不会在 flush 内再次
    /// 派发编辑，测试无法单独固定。
    fn apply_dispatch_attempts(&mut self) {
        let pending = Rc::clone(&self.pending);
        let mut pending = pending.borrow_mut();
        let current_turn = pending.turn;
        let todo_store = self.todo_store.id();
        for (store, _changes, updated, entry_turn, in_flush) in pending.entries_mut() {
            if store == todo_store {
                // Todo 的别名尝试在 `finish_transaction` 中同步记录。
                updated.clear();
                continue;
            }
            if entry_turn == current_turn && !in_flush {
                self.note_row_write_attempts(store, updated);
            }
            updated.clear();
        }
    }

    /// 为元素槽位分配 arena 节点；槽位复用换 generation，旧 NodeId 解析失败。
    fn mint_element_node(&mut self, slot: usize, owner: u32, parent: Option<NodeRef>) -> NodeId {
        let node = self.register_node(NodeKindTag::Element, owner, parent);
        self.nodes
            .set_payload(node, u32::try_from(slot).expect("node identity exhausted"))
            .expect("the node was just inserted");
        NodeId::mint(self.id, node)
    }

    /// 预留一个元素槽位并登记到 owner；`place_element` 完成挂载。
    fn reserve_element(&mut self, owner: u32) -> usize {
        let slot = self.free_elements.pop().unwrap_or(self.elements.len());
        if let Some(record) = self.owners.get_mut(&owner) {
            record.elements.push(slot);
        }
        slot
    }

    fn place_element(&mut self, slot: usize, element: MountedElement) {
        if slot == self.elements.len() {
            self.elements.push(element);
        } else {
            debug_assert!(slot < self.elements.len(), "element slots are pinned");
            self.elements[slot] = element;
        }
    }

    /// 预留一个组件槽位并登记到 owner；组件 id 就是槽位。
    fn reserve_component(&mut self, owner: u32) -> usize {
        let slot = self.free_components.pop().unwrap_or(self.components.len());
        if let Some(record) = self.owners.get_mut(&owner) {
            record.components.push(slot);
        }
        slot
    }

    fn place_component(&mut self, slot: usize, component: MountedComponent) {
        if slot == self.components.len() {
            self.components.push(component);
        } else {
            debug_assert!(slot < self.components.len(), "component slots are pinned");
            self.components[slot] = component;
        }
    }

    fn reserve_event(&mut self, event: Event) -> usize {
        let slot = self.free_events.pop().unwrap_or(self.events.len());
        if slot == self.events.len() {
            self.events.push(Some(event));
        } else {
            self.events[slot] = Some(event);
        }
        slot
    }

    /// 卸载元素：只留 NodeId 供 stale 判定；payload 已随节点释放。
    fn retire_element(&mut self, slot: usize) {
        let Some(element) = self.elements.get_mut(slot) else {
            return;
        };
        let id = element.id;
        *element = MountedElement {
            id,
            children: Vec::new(),
        };
        self.free_elements.push(slot);
    }

    fn retire_component(&mut self, slot: usize) {
        let Some(component) = self.components.get_mut(slot) else {
            return;
        };
        component.owner = 0;
        component.children = Vec::new();
        self.free_components.push(slot);
    }

    fn tree(&self, key: TreeSlot) -> Option<&MountedTree> {
        self.trees.get(&key)
    }

    fn tree_mut(&mut self, key: TreeSlot) -> Option<&mut MountedTree> {
        self.trees.get_mut(&key)
    }

    /// 取走指定窗口的树供刷新使用。
    fn take_tree(&mut self, key: TreeSlot) -> Option<MountedTree> {
        self.trees.remove(&key)
    }

    fn put_tree(&mut self, key: TreeSlot, tree: MountedTree) {
        self.trees.insert(key, tree);
    }

    /// 当前接收输入的窗口；没有焦点窗口时退到目录中的第一个可见窗口或 headless 根。
    fn active_tree_key(&self) -> Option<TreeSlot> {
        if let Some(key) = self.focused_window
            && self.tree_is_visible(TreeSlot::Window(key))
        {
            return Some(TreeSlot::Window(key));
        }
        self.windows
            .keys()
            .copied()
            .find(|key| self.window_is_visible(key))
            .map(TreeSlot::Window)
            .or_else(|| {
                self.trees
                    .contains_key(&TreeSlot::Root)
                    .then_some(TreeSlot::Root)
            })
    }

    fn window_ctx(&self, key: &'static str) -> Option<WindowCtx> {
        let record = self.windows.get(key)?;
        let live = self.window_is_live(key, record.activation, record.owner)
            && self.trees.contains_key(&TreeSlot::Window(key));
        live.then(|| WindowCtx::new(self.id, key, record.activation, record.owner, record.id))
    }

    pub(crate) fn window_is_visible(&self, key: &'static str) -> bool {
        self.windows
            .get(key)
            .is_some_and(|record| record.open && record.visible)
            && self.trees.contains_key(&TreeSlot::Window(key))
    }

    fn tree_is_visible(&self, key: TreeSlot) -> bool {
        match key {
            TreeSlot::Root => self.trees.contains_key(&key),
            TreeSlot::Window(key) => self.window_is_visible(key),
        }
    }

    fn first_visible_window(&self) -> Option<&'static str> {
        self.windows
            .keys()
            .copied()
            .find(|key| self.window_is_visible(key))
    }

    fn hide_window(&mut self, key: &'static str) {
        let Some(record) = self.windows.get_mut(key) else {
            return;
        };
        if record.visible {
            record.visible = false;
            self.bump_window_revision();
            self.mark_tree_changed(TreeSlot::Window(key));
            self.commit_tree_revision(TreeSlot::Window(key));
            // 隐藏窗口不再发布呈现：清空发布基线，重新显示后的首次发布
            // 必须是完整根，不能用隐藏期间的旧 revision 猜 delta。
            if let Some(tree) = self.trees.get(&TreeSlot::Window(key)) {
                *tree.published.borrow_mut() = None;
            }
        }
    }

    fn show_window(&mut self, key: &'static str) {
        let Some(record) = self.windows.get_mut(key) else {
            return;
        };
        if !record.visible {
            record.visible = true;
            self.bump_window_revision();
            self.mark_tree_changed(TreeSlot::Window(key));
            self.commit_tree_revision(TreeSlot::Window(key));
        }
    }

    fn bump_window_revision(&mut self) {
        self.window_revision = self.window_revision.wrapping_add(1);
    }

    /// 标记一棵树的已提交呈现需要推进 revision。
    ///
    /// 刷新期间树暂时不在 `trees` 中，标记仍必须生效，因此使用独立集合。
    fn mark_tree_changed(&mut self, key: TreeSlot) {
        self.dirty_trees.insert(key);
    }

    /// 标记元素所属的树；元素已释放或尚未挂载时是静默无操作。
    fn mark_element_changed(&mut self, element: usize) {
        if let Some(key) = self.tree_for_element(element) {
            self.mark_tree_changed(key);
        }
    }

    /// 本地编辑改变了编辑器文本：值阶段必须重新观察模型值，即使在 handler
    /// panic、没有任何 Signal/Store 写入的情况下也要回滚未结算的本地文本。
    fn mark_element_value_dirty(&mut self, element: usize) {
        let Some(tree) = self
            .tree_for_element(element)
            .and_then(|slot| self.arena_trees.get(&slot).copied())
        else {
            return;
        };
        let Some(element) = self.elements.get(element) else {
            return;
        };
        self.mark_value_node_dirty(tree, element.id.node());
    }

    /// 标记当前正在挂载/刷新的树；没有树上下文时无操作。
    fn mark_building_tree_changed(&mut self) {
        if let Some(key) = self.building_tree {
            self.mark_tree_changed(key);
        }
    }

    /// 开启一个新的刷新轮次；同一 binding 每轮最多求值一次。
    fn bump_refresh_round(&mut self) {
        self.refresh_round = self.refresh_round.wrapping_add(1);
    }

    /// 记录拟议结构的起点；被拒绝时用 [`State::rollback_speculation`] 还原。
    fn mark_speculation(&self) -> SpeculationMark {
        let tree = self.building_tree;
        SpeculationMark {
            patches: self.binding_patches.mark(),
            tree,
            was_dirty: tree.is_some_and(|key| self.dirty_trees.contains(&key)),
        }
    }

    /// 丢弃拟议结构记录的补丁；没有其他变化时同时撤销它的 dirty 标记。
    fn rollback_speculation(&mut self, mark: SpeculationMark) {
        self.binding_patches.rollback(mark.patches);
        if let Some(tree) = mark.tree
            && !mark.was_dirty
        {
            self.dirty_trees.remove(&tree);
        }
    }

    /// 释放节点并丢弃它在本 turn 的补丁；日志只保留仍挂载的节点。
    ///
    /// Show/For payload 持有用户 factory；它们随 payload 一起登记到
    /// `pending_value_drops`，在 State 借用之外析构。
    fn retire_node(&mut self, node: NodeRef) {
        if let Some(tree) = self.nodes.tree_of(node) {
            self.binding_patches.remove_node(tree, node);
            self.unregister_node_consumers(tree, node);
        }
        let deferred = self.nodes.release(node);
        self.pending_value_drops.extend(deferred);
    }

    /// 应用级变化（例如 appearance）影响所有已提交树。
    fn mark_all_trees_changed(&mut self) {
        let keys: Vec<TreeSlot> = self.trees.keys().copied().collect();
        for key in keys {
            self.mark_tree_changed(key);
        }
    }

    /// 分配一个全局唯一的树 revision；只用于让不同树/重新打开的窗口不撞号。
    fn allocate_tree_revision(&mut self) -> u64 {
        let revision = self.next_tree_revision;
        self.next_tree_revision = self.next_tree_revision.wrapping_add(1).max(1);
        revision
    }

    /// 在刷新末提交本树的有效变化；返回是否推进了 revision。
    fn commit_tree_revision(&mut self, key: TreeSlot) -> bool {
        if !self.dirty_trees.remove(&key) {
            return false;
        }
        if !self.trees.contains_key(&key) {
            return false;
        }
        let revision = self.allocate_tree_revision();
        if let Some(tree) = self.trees.get_mut(&key) {
            tree.revision = revision;
        }
        self.changed_trees.insert(key);
        // 提交之后本地帧就是宿主看到的帧：重建已发布影子，下一次 turn 的
        // 基线不会读到失败的 turn 留下的未发布本地状态。
        self.refresh_committed_presentation(key);
        true
    }

    /// 按仍挂载的元素重建一棵树最近提交时的已发布帧。
    fn refresh_committed_presentation(&mut self, key: TreeSlot) {
        // 与快照使用同一焦点判定：`presented_focus_in` 还会过滤已失去
        // 可聚焦性的元素，影子才不会记录宿主从未看到的焦点。身份用于比较
        // 焦点是否换了元素，槽位用于查找焦点元素自己的帧。
        let focused_element = self.presented_focus_in(key);
        let focused = focused_element.map(|element| self.elements[element].id);
        let Some(tree) = self.trees.get(&key) else {
            return;
        };
        let mut presentation = CommittedPresentation {
            focused,
            focused_element,
            ..CommittedPresentation::default()
        };
        let mut structure = DefaultHasher::new();
        let mut content = DefaultHasher::new();
        collect_committed_presentation(
            self,
            &tree.nodes,
            &mut presentation,
            &mut structure,
            &mut content,
        );
        presentation.structure = structure.finish();
        presentation.content = content.finish();
        if let Some(tree) = self.trees.get_mut(&key) {
            tree.committed = Some(Rc::new(presentation));
        }
    }

    fn tree_for_element(&self, element: usize) -> Option<TreeSlot> {
        let node = self.elements.get(element)?.id.node();
        let slot = self.nodes.get(node).ok()?;
        self.arena_tree_slots.get(&slot.tree).copied()
    }

    fn element_data(&self, element: usize) -> &ElementData {
        let payload = self
            .element_payload(element)
            .expect("a mounted element has a live arena payload");
        self.nodes
            .element_data(payload)
            .expect("a mounted element has live element data")
    }

    fn element_payload(&self, element: usize) -> Option<usize> {
        let node = self.elements.get(element)?.id.node();
        let slot = self.nodes.get(node).ok()?;
        Some(slot.payload as usize)
    }

    fn element_tag(&self, element: usize) -> &'static str {
        self.element_tag_opt(element)
            .expect("a mounted element has a tag")
    }

    fn element_tag_opt(&self, element: usize) -> Option<&'static str> {
        let payload = self.element_payload(element)?;
        self.nodes
            .element_data(payload)
            .map(|data| self.nodes.tag(data.tag))
    }

    fn element_owner(&self, element: usize) -> u32 {
        self.element_data(element).owner
    }

    fn element_aux(&self, element: usize) -> AuxHandles {
        self.element_data(element).aux
    }

    fn element_aux_opt(&self, element: usize) -> Option<AuxHandles> {
        let node = self.elements.get(element)?.id.node();
        let slot = self.nodes.get(node).ok()?;
        self.nodes
            .element_data(slot.payload as usize)
            .map(|data| data.aux)
    }

    fn element_attrs(&self, element: usize) -> &[MountedAttr] {
        self.nodes.attrs(self.element_aux(element).attrs)
    }

    fn element_attrs_mut(&mut self, element: usize) -> &mut Vec<MountedAttr> {
        let aux = self.element_aux(element);
        self.nodes.attrs_mut(aux.attrs)
    }

    fn element_class_styles(&self, element: usize) -> &'static [zenui_style::StyleDeclaration] {
        self.nodes
            .class_styles(self.element_aux(element).class_styles)
    }

    fn element_inline_styles(&self, element: usize) -> &[MountedInlineStyle] {
        self.nodes
            .inline_styles(self.element_aux(element).inline_styles)
    }

    fn element_inline_styles_mut(&mut self, element: usize) -> &mut Vec<MountedInlineStyle> {
        let aux = self.element_aux(element);
        self.nodes.inline_styles_mut(aux.inline_styles)
    }

    fn element_events(&self, element: usize) -> &[usize] {
        self.nodes.events(self.element_aux(element).events)
    }

    fn element_local(&self, element: usize) -> &LocalState {
        self.nodes.edit(self.element_aux(element).edit)
    }

    fn element_local_mut(&mut self, element: usize) -> &mut LocalState {
        let aux = self.element_aux(element);
        self.nodes.edit_mut(aux.edit)
    }

    fn element_semantics(&self, element: usize) -> SnapshotSemantics {
        self.nodes.semantics(self.element_aux(element).semantics)
    }

    fn element_label_text(&self, element: usize) -> Option<&str> {
        self.element_attr_text(element, "aria:label")
    }

    /// 已提交的文本属性；`type` 等标记只读取当前值。
    fn element_attr_text(&self, element: usize, name: &str) -> Option<&str> {
        let attr = self
            .element_attrs(element)
            .iter()
            .find(|attr| attr.name == name)?;
        self.element_binding_table(element)?
            .text_current(attr.binding)
    }

    /// 元素所属树的绑定表；元素已释放时返回 `None`。
    fn element_binding_table(&self, element: usize) -> Option<&BindingTable> {
        let node = self.elements.get(element)?.id.node();
        self.nodes.binding_table(self.nodes.tree_of(node)?)
    }

    /// 元素所属的 arena 树键。
    fn element_tree(&self, element: usize) -> Option<TreeKey> {
        let node = self.elements.get(element)?.id.node();
        self.nodes.tree_of(node)
    }

    /// 已提交文本；首次求值失败、没有最后值时呈现为空串。
    fn text_value(&self, payload: u32) -> String {
        let data = self.nodes.text(payload);
        self.nodes
            .binding_table(data.tree)
            .and_then(|table| table.slot::<String>(data.binding))
            .and_then(|slot| slot.current.clone())
            .unwrap_or_default()
    }

    /// 当前挂载/刷新树的绑定表键；没有树上下文时使用根树。
    fn building_tree_key(&mut self) -> TreeKey {
        let slot = self.building_tree.unwrap_or(TreeSlot::Root);
        self.arena_tree(slot)
    }

    /// 记录一次已提交的绑定变化；补丁按 `(tree, node, part)` 去重。
    fn record_binding_patch<T: BindingValue>(
        &mut self,
        tree: TreeKey,
        node: NodeRef,
        part: BindingPart,
        old: Option<T>,
        new: Option<T>,
        fault: Option<ReadFault>,
    ) {
        self.binding_patches
            .record(tree, node, part, old, new, fault);
    }

    fn has_event(&self, element: usize, kind: EventKind) -> bool {
        self.element_events(element).iter().any(|id| {
            self.events
                .get(*id)
                .and_then(Option::as_ref)
                .is_some_and(|event| event_kind(event) == kind)
        })
    }

    /// `type="submit"` 的按钮由 click/Enter 默认提交最近 form。
    fn is_submit_button(&self, element: usize) -> bool {
        self.element_tag(element) == "button"
            && self.element_attr_text(element, "type") == Some("submit")
    }

    /// 元素自己是否挂载了普通 click handler。
    fn has_click_handler(&self, element: usize) -> bool {
        self.element_events(element).iter().any(|id| {
            self.events
                .get(*id)
                .and_then(Option::as_ref)
                .is_some_and(|event| event_kind(event) == EventKind::Click)
        })
    }

    /// 原生交互控件即使没有 handler 也阻断 closest-wins 的祖先穿透。
    fn is_interactive_control(&self, element: usize) -> bool {
        matches!(
            self.element_tag(element),
            "button" | "checkbox" | "text-input"
        )
    }

    /// 从命中元素沿父链找最近的可处理 click；交互控件无 handler 时停止。
    ///
    /// 自身或祖先 `disabled` 让整个派发成为空操作；按钮与复选框即使没有
    /// `on:click` 也是激活目标，因为它们有内建默认动作。
    fn closest_click_target(&self, hit: NodeId) -> Result<Option<usize>, DispatchError> {
        let element = self.element_for_node(hit)?;
        let path = self.element_path(element);
        if path.iter().any(|slot| self.element_is_disabled(*slot)) {
            return Ok(None);
        }
        for payload in path.into_iter().rev() {
            if self.has_click_handler(payload)
                || self.is_submit_button(payload)
                || self.is_activation_control(payload)
            {
                return Ok(Some(payload));
            }
            if self.is_interactive_control(payload) {
                return Ok(None);
            }
        }
        Ok(None)
    }

    /// 从命中元素沿父链找最近的 dblclick handler；交互控件无 handler 时停止。
    ///
    /// 与 click 的 closest-wins 相同：嵌套按钮或文本输入即使没有双击处理器
    /// 也阻断外层行，避免一次双击同时触发控件与行两个动作。
    fn closest_dblclick_target(&self, element: usize) -> Option<usize> {
        for payload in self.element_path(element).into_iter().rev() {
            if self.has_event(payload, EventKind::DblClick) {
                return Some(payload);
            }
            if self.is_interactive_control(payload) {
                return None;
            }
        }
        None
    }

    /// 内建可激活控件；没有 handler 时仍有默认动作。
    fn is_activation_control(&self, element: usize) -> bool {
        matches!(self.element_tag(element), "button" | "checkbox")
    }

    /// 从根到命中元素的元素路径；结构节点透明。
    fn element_path(&self, hit: usize) -> Vec<usize> {
        let mut path = Vec::new();
        let mut node = self.elements[hit].id.node();
        while let Ok(slot) = self.nodes.get(node) {
            if slot.kind == Some(NodeKindTag::Element) {
                let payload = slot.payload as usize;
                if self
                    .elements
                    .get(payload)
                    .is_some_and(|element| element.id.node() == node)
                {
                    path.push(payload);
                }
            }
            let Some(parent) = slot.parent else {
                break;
            };
            node = parent;
        }
        path.reverse();
        path
    }

    fn ancestor_form(&self, element: usize) -> Option<usize> {
        let mut node = self.elements.get(element)?.id.node();
        loop {
            let slot = self.nodes.get(node).ok()?;
            if slot.kind == Some(NodeKindTag::Element) {
                let payload = slot.payload as usize;
                if self.elements.get(payload).is_some_and(|element| {
                    element.id.node() == node && self.element_tag(payload) == "form"
                }) {
                    return Some(payload);
                }
            }
            node = slot.parent?;
        }
    }

    /// 文本输入的 L4 caret/selection 默认；返回是否改变本地编辑状态。
    fn move_text_caret(&mut self, element: usize, key: Key, shift: bool) -> bool {
        let LocalState::TextInput(editor) = self.element_local_mut(element) else {
            return false;
        };
        let length = editor.value.chars().count();
        let caret = editor.caret.min(length);
        let anchor = editor.anchor.min(length);
        let selection = editor
            .selection
            .filter(|(start, end)| start != end)
            .map(|(start, end)| (start.min(length), end.min(length)));
        let (caret, anchor, selection) = match key {
            Key::ArrowLeft => match (shift, selection) {
                (false, Some((start, _))) => (start, start, None),
                _ => {
                    let next = caret.saturating_sub(1);
                    if shift {
                        (next, anchor, Some((anchor.min(next), anchor.max(next))))
                    } else {
                        (next, next, None)
                    }
                }
            },
            Key::ArrowRight => match (shift, selection) {
                (false, Some((_, end))) => (end, end, None),
                _ => {
                    let next = (caret + 1).min(length);
                    if shift {
                        (next, anchor, Some((anchor.min(next), anchor.max(next))))
                    } else {
                        (next, next, None)
                    }
                }
            },
            Key::Home => {
                if shift {
                    (0, anchor, Some((0, anchor)))
                } else {
                    (0, 0, None)
                }
            }
            Key::End => {
                if shift {
                    (length, anchor, Some((anchor.min(length), length)))
                } else {
                    (length, length, None)
                }
            }
            _ => return false,
        };
        let changed =
            editor.caret != caret || editor.anchor != anchor || editor.selection != selection;
        editor.caret = caret;
        editor.anchor = anchor;
        editor.selection = selection;
        changed
    }

    /// 窗口/activation 目标仍可接收输入；不做 nearest-target 回退。
    fn intent_window_usable(&self, window: WindowCtx) -> bool {
        window.runtime == self.id
            && self.window_live_in_tree(window)
            && self.window_is_visible(window.key)
            && !self.close_epochs.contains_key(window.key)
    }

    fn element_is_disabled(&self, element: usize) -> bool {
        let Some(attr) = self
            .element_attrs(element)
            .iter()
            .find(|attr| attr.name == "disabled")
        else {
            return false;
        };
        self.element_binding_table(element)
            .is_some_and(|table| table.bool_current(attr.binding) == Some(true))
    }

    /// 自身或任一祖先禁用；整个子树不参与输入、焦点与事件派发。
    ///
    /// 目标解析必须先看完整路径，不能只看命中元素自己的 `disabled`。
    fn element_effectively_disabled(&self, element: usize) -> bool {
        let mut node = self.elements[element].id.node();
        loop {
            let Ok(slot) = self.nodes.get(node) else {
                // 路径已失效时按禁用处理，避免把旧节点重新变成可激活目标。
                return true;
            };
            if slot.kind == Some(NodeKindTag::Element) {
                let payload = slot.payload as usize;
                if self
                    .elements
                    .get(payload)
                    .is_some_and(|held| held.id.node() == node)
                    && self.element_is_disabled(payload)
                {
                    return true;
                }
            }
            let Some(parent) = slot.parent else {
                return false;
            };
            node = parent;
        }
    }

    /// `value` 绑定的写入代数；静态值与缺失绑定返回 `None`。
    fn element_value_epoch(&self, element: usize) -> Option<u64> {
        let attr = self
            .element_attrs(element)
            .iter()
            .find(|attr| attr.name == "value")?;
        let table = self.element_binding_table(element)?;
        if !table.is_text(attr.binding) {
            return None;
        }
        let source = table.read_slot(attr.binding)?;
        source.epoch(self)
    }

    /// 取得或分配一棵树的 arena 键；同一个 runtime 树槽位在存续期间保持稳定。
    fn arena_tree(&mut self, slot: TreeSlot) -> TreeKey {
        if let Some(key) = self.arena_trees.get(&slot) {
            return *key;
        }
        let key = self.nodes.allocate_tree();
        self.arena_trees.insert(slot, key);
        self.arena_tree_slots.insert(key, slot);
        key
    }

    /// 在 arena 中登记一个已挂载节点，并把回收责任交给指定 owner。
    fn register_node(&mut self, kind: NodeKindTag, owner: u32, parent: Option<NodeRef>) -> NodeRef {
        let tree_key = self.arena_tree(self.building_tree.unwrap_or(TreeSlot::Root));
        let node = self
            .nodes
            .insert(kind, NO_PAYLOAD, tree_key, parent)
            .expect("a mounted parent node is live");
        if let Some(record) = self.owners.get_mut(&owner) {
            record.resources.push(Resource::Node(node));
        }
        node
    }

    /// 指定树里是否还有这个行带的行窗口化 For；过期行带由宿主忽略。
    fn tree_has_band(&self, key: TreeSlot, band: u64) -> bool {
        self.tree(key)
            .is_some_and(|tree| contains_band(self, &tree.nodes, band))
    }

    /// 一棵树里全部可寻址窗口的行带键；一次遍历服务整批校验。
    fn tree_band_keys(&self, key: TreeSlot) -> BTreeSet<u64> {
        let mut bands = BTreeSet::new();
        if let Some(tree) = self.tree(key) {
            collect_band_keys(self, &tree.nodes, &mut bands);
        }
        bands
    }

    /// 行带所属的 `For` payload；行带已随 owner 释放时返回 `None`。
    fn for_payload_for_band(&self, key: TreeSlot, band: u64) -> Option<u32> {
        self.tree(key)
            .and_then(|tree| find_for_payload(self, &tree.nodes, band))
    }

    fn element_is_visible(&self, element: usize) -> bool {
        self.tree_for_element(element)
            .is_some_and(|key| self.tree_is_visible(key))
    }

    /// 窗口仍存活且其树属于同一 Owner。
    /// 第一个窗口 factory 或根树已经启动；应用级命令注册在此之前关闭。
    pub(crate) fn runtime_started(&self) -> bool {
        self.window_factory_ran || !self.trees.is_empty()
    }

    fn window_live_in_tree(&self, window: WindowCtx) -> bool {
        self.trees
            .get(&TreeSlot::Window(window.key))
            .is_some_and(|tree| {
                tree.owner == window.owner
                    && self.window_is_live(window.key, window.activation, window.owner)
            })
    }

    /// 当前焦点目标；焦点属于树，而不是整个应用。
    fn focused_in(&self, key: TreeSlot) -> Option<usize> {
        let tree = self.tree(key)?;
        let slot = tree.focused?;
        let id = tree.focused_id?;
        self.element_is_current(slot, id).then_some(slot)
    }

    /// 原始焦点记录，不检查槽位是否已被复用；结算需要看到旧身份。
    fn focused_record(&self, key: TreeSlot) -> Option<(usize, NodeId)> {
        let tree = self.tree(key)?;
        Some((tree.focused?, tree.focused_id?))
    }

    /// 树在显露相关状态上的指纹：焦点节点与聚焦输入的 caret/selection/preedit。
    fn reveal_probe(&self, key: TreeSlot) -> RevealProbe {
        let focused = self.focused_in(key);
        let node = focused.map(|element| self.elements[element].id);
        let Some(editor) = focused.and_then(|element| match self.element_local(element) {
            LocalState::TextInput(editor) => Some(editor),
            LocalState::None | LocalState::Checkbox { .. } => None,
        }) else {
            return RevealProbe {
                focused: node,
                caret: 0,
                anchor: 0,
                preedit: None,
            };
        };
        RevealProbe {
            focused: node,
            caret: editor.caret,
            anchor: editor.anchor,
            preedit: editor
                .composition
                .as_ref()
                .map(|composition| composition.preedit.clone()),
        }
    }

    fn set_focused_in(&mut self, key: TreeSlot, focused: Option<usize>) {
        let id = focused.and_then(|element| self.elements.get(element).map(|held| held.id));
        let tag = focused.and_then(|element| self.element_tag_opt(element));
        let changed = self.tree_mut(key).is_some_and(|tree| {
            if tree.focused == focused && tree.focused_id == id {
                return false;
            }
            tree.focused = focused;
            tree.focused_id = id;
            tree.focused_tag = tag;
            true
        });
        if !changed {
            return;
        }
        self.mark_tree_changed(key);
        // 焦点变化结束所有输入的连续输入 run。
        for element in 0..self.elements.len() {
            if self.element_aux_opt(element).is_some()
                && let LocalState::TextInput(editor) = self.element_local_mut(element)
            {
                editor.history.break_run();
            }
        }
    }

    /// 焦点窗口中的呈现焦点：仍在已提交树中且可聚焦。
    fn presented_focus(&self) -> Option<usize> {
        self.active_tree_key()
            .and_then(|key| self.presented_focus_in(key))
    }

    fn presented_focus_in(&self, key: TreeSlot) -> Option<usize> {
        self.focused_in(key)
            .filter(|element| self.element_is_mounted(*element) && self.is_focusable(*element))
    }

    fn snapshot(&self, key: TreeSlot) -> Option<PresentationSnapshot> {
        let tree = self.tree(key)?;
        // revision 未推进时已构建的根仍然精确；重复读取只克隆 `Arc`。
        if let Some(cached) = tree.snapshot.borrow().as_ref()
            && cached.revision() == tree.revision
        {
            return Some(cached.clone());
        }
        self.presentation_builds
            .set(self.presentation_builds.get().wrapping_add(1));
        let mut roots = Vec::new();
        collect_snapshot(self, &tree.nodes, &mut roots);
        let mut row_bands = Vec::new();
        collect_row_bands(self, &tree.nodes, &mut row_bands);
        let focus = self
            .presented_focus_in(key)
            .map(|element| self.elements[element].id);
        let snapshot =
            PresentationSnapshot::new(roots, focus, self.appearance, row_bands, tree.revision);
        *tree.snapshot.borrow_mut() = Some(snapshot.clone());
        Some(snapshot)
    }

    /// 发布当前快照及相对上次成功发布的累计 delta。
    ///
    /// 发布基线按树保存；隐藏窗口在 hide 时清空，重新显示后的首次发布是
    /// 完整根（`delta == None`）。读取快照本身不发布，也不推进基线。
    fn presentation_update(&self, key: TreeSlot) -> Option<PresentationUpdate> {
        let tree = self.tree(key)?;
        let snapshot = self.snapshot(key)?;
        let previous = tree.published.borrow().clone();
        let delta = previous
            .as_ref()
            .and_then(|previous| PresentationDelta::between(previous, &snapshot));
        *tree.published.borrow_mut() = Some(snapshot.clone());
        Some(PresentationUpdate::new(snapshot, delta))
    }

    /// owner 槽位是否仍存活；显式 `Owner` 的存活校验入口。
    pub(crate) fn owner_is_live(&self, owner: u32) -> bool {
        self.owners
            .get(&owner)
            .is_some_and(|record| !record.disposed)
    }

    /// 把资源登记到指定 owner；显式 owner 创建路径使用它。
    pub(crate) fn attach_to_owner_id(&mut self, owner: u32, resource: Resource) {
        if let Some(record) = self.owners.get_mut(&owner)
            && !record.disposed
        {
            record.resources.push(resource);
        }
    }

    /// 在显式 owner 上登记 cleanup；校验 runtime、存活与 disposing。
    ///
    /// 被拒绝的 `cleanup` 不在借用内析构：它登记到
    /// [`State::pending_value_drops`]，由公开入口在借用之外析构。cleanup
    /// 闭包捕获的用户 `Drop` 可能重入 runtime，单条 panic 收敛为
    /// `CleanupPanicked` 而不是穿过登记入口。
    pub(crate) fn push_cleanup_in(
        &mut self,
        owner: crate::owner::Owner,
        cleanup: Cleanup,
    ) -> Result<(), crate::owner::CreationError> {
        if let Err(error) = self.validate_owner(owner) {
            self.defer_value_drop(Some(cleanup));
            return Err(error);
        }
        if let Some(record) = self.owners.get_mut(&owner.slot()) {
            record.cleanups.push(cleanup);
        }
        Ok(())
    }

    /// 登记当前 owner 的 cleanup 回调；必须在挂载/结构阶段调用。
    pub(crate) fn push_cleanup(&mut self, cleanup: Cleanup) {
        assert_eq!(
            self.disposing, 0,
            "on_cleanup() cannot run during owner cleanup"
        );
        let Some(owner) = self.current_owner else {
            panic!(
                "on_cleanup() must run under an owner (phase {:?})",
                self.phase
            );
        };
        if let Some(record) = self.owners.get_mut(&owner) {
            record.cleanups.push(cleanup);
        }
    }

    /// 记录一次绑定读取失败；同一刷新内相同 fault 只报告一次。
    ///
    /// turn 活动期间同时归入该 turn 的 [`TurnError::FieldFault`]；公开
    /// [`Runtime::refresh`] 的 `RefreshReport::faults` 仍由 `read_faults`
    /// 提供，两条通道互不替代。
    ///
    /// 去重按值而不是按树：`ReadFault` 不携带树/窗口身份，两个窗口读到
    /// 相同 fault 时报告一份。这是 flush 级契约，不是遗漏；需要窗口身份
    /// 的调用方从 `RefreshReport::changed_windows` 与各自的 snapshot 判断。
    ///
    /// 每个 flush 必须在开始时清空去重集合、结束时取走它。结构 turn
    /// （`set_row_windows`）也自己承担这个括号：宿主每个滚动帧都调用它，
    /// 若沿用上一个 turn 的集合，连续两帧读到同一个 fault 时第二帧会
    /// 被当成重复而静默丢失。
    pub(crate) fn record_read_fault(&mut self, fault: ReadFault) {
        if !self.read_faults.contains(&fault) {
            self.read_faults.push(fault.clone());
            if self.turn.active && !self.turn.field_faults.contains(&fault) {
                self.turn.field_faults.push(fault);
            }
        }
    }

    /// 标记一次被写入门拒绝的写入；返回是否归类为结构写入。
    ///
    /// 结构 staging 作用域内（Show/For 的 factory、`mount_plan` 与分支预
    /// 刷新）以及刷新期 `Phase::Binding` 中的写入属于结构写入。staging
    /// 期间只读作用域里的写入同样让拟议结构失败：`Signal::with` 只限制
    /// 写入时机，不能把拒绝降级成事后 `Reactive(Context)`/`Write(Context)`
    /// 错误并放过已经构造好的结构。staging 之外，只读作用域仍只是普通的
    /// context fault；cleanup 的拒绝在任何情况下都不是结构写入。
    ///
    /// 结构写入只记录这里，不再同时写 `fault`/`write_error`：调用方会把
    /// 它转成 [`TurnError::StructureWriteRejected`]，同一写入无需再以
    /// Context 错误重复报告。
    ///
    /// 标记写进当前最内层的拟议结构作用域；没有作用域时写进 turn 级的
    /// `structure_write`。作用域归属让嵌套拒绝只消费自己求值期间的标记。
    pub(crate) fn note_rejected_write(&mut self, operation: &'static str) -> bool {
        if self.disposing > 0 {
            return false;
        }
        if self.structure_staging > 0 {
            self.record_structure_write(operation);
            return true;
        }
        if self.read_only > 0 {
            return false;
        }
        if self.phase == Phase::Binding {
            self.record_structure_write(operation);
            return true;
        }
        false
    }

    fn record_structure_write(&mut self, operation: &'static str) {
        match self.structure_write_scopes.last_mut() {
            Some(frame) => {
                frame.get_or_insert(operation);
            }
            None => {
                self.structure_write.get_or_insert(operation);
            }
        }
    }

    /// 取走 turn 级的结构写入标记（不在任何拟议结构作用域内）。
    ///
    /// 标记由写入门单独维护；其它操作留下的 `fault`/`write_error` 保持
    /// 原样，避免把同一 staging 作用域里的另一个 typed 错误一并吞掉。
    fn take_structure_write(&mut self) -> Option<MountError> {
        let operation = self.structure_write.take()?;
        Some(MountError::StructureWriteRejected { operation })
    }

    /// 取走 Delivery 批次收尾仍未消费的 flush 错误。
    ///
    /// 多树 flush 的第一棵经返回值传播，其余在 `turn.extra_flush_errors`；
    /// 批次报告在结束 turn 归属前把它们全部收走，不能静默清空。批次末
    /// 处理器错误、预算超限、`FieldFault`/`CleanupPanicked` 与尚未消费的
    /// 其余失败由 [`State::finish_delivery_turn`] 一并收走；批次内排队的
    /// Intent 由 [`Runtime::drive_tasks`] 在同一批次内 drain。
    pub(crate) fn take_turn_extras(&mut self) -> Vec<MountError> {
        let mut extras = std::mem::take(&mut self.turn.extra_flush_errors);
        if let Some(error) = self.take_structure_write() {
            extras.push(error);
        }
        extras
    }

    /// 结束一个没有收尾报告的直接原语 turn（提前返回、`set_row_windows`
    /// 失败批次）。
    ///
    /// 这些路径没有 [`TurnReport`] 可写；本 turn 暂存的 handler 错误与排队
    /// Intent 属于这个被放弃的 turn，不能让它们在同一次公开刷新里复活，也
    /// 不能留给下一次无关 turn 执行。更早 turn 的记录不受影响：被中断的
    /// Delivery 批次留下的 Intent，以及非 turn 刷新暂存、等待下一次普通
    /// turn 的 handler 错误都必须保留。cleanup panic 仍保留在开发诊断里。
    /// Delivery 批次不能用这个入口：它有自己的 `DeliveryReport` 通道，
    /// 由 [`State::finish_delivery_turn`] 收走可报告的错误，并由
    /// [`Runtime::drain_delivery_intents`] 在同批次内 drain 排队 Intent。
    pub(crate) fn end_turn_scope(&mut self) {
        let abandoned = self.turn.active.then_some(self.turn.epoch);
        self.turn.active = false;
        if let Some(epoch) = abandoned {
            self.turn
                .pending_errors
                .retain(|error| error.epoch != epoch);
            self.turn
                .queued_intents
                .retain(|queued| queued.epoch != epoch);
        }
        self.turn.field_faults.clear();
        self.turn.cleanup_panics.clear();
        self.turn.extra_flush_errors.clear();
        self.turn.budget_exceeded = false;
        self.turn.flush_failed = false;
        // 没有被任一 staging 检查或批次报告消费的标记不能留给下一个 turn。
        self.structure_write = None;
        self.structure_write_scopes.clear();
    }

    /// 结束一个 Delivery 批次，返回可并入 `DeliveryReport` 的错误。
    ///
    /// 批次末 flush 会运行焦点/blur 处理器，并可能记录创建拒绝、并发
    /// Context/Write 错误、绑定 fault 与 cleanup panic；它们的 `Err`/panic
    /// 与预算超限没有独立 [`TurnReport`] 可写，但批次报告是这些错误的
    /// 通道，不能像直接原语的提前返回那样静默清空。只收走本批次 epoch 的
    /// pending 记录（flush 暂存项在记录时带上当前 epoch）：非 turn 刷新
    /// 暂存的错误等待下一次普通 turn，不能冒充批次错误。turn 级集合
    /// （field fault、cleanup panic、多树其余失败与结构写入标记）属于本
    /// 批次，一并转成批次通道的错误。
    pub(crate) fn finish_delivery_turn(&mut self) -> Vec<MountError> {
        let epoch = self.turn.epoch;
        let mut errors = Vec::new();
        let mut retained = Vec::new();
        for error in self.turn.pending_errors.drain(..) {
            if error.epoch == epoch {
                errors.push(error.into_mount_error());
            } else {
                retained.push(error);
            }
        }
        self.turn.pending_errors = retained;
        if std::mem::take(&mut self.turn.budget_exceeded) {
            errors.push(MountError::BudgetExceeded);
        }
        errors.extend(
            std::mem::take(&mut self.turn.field_faults)
                .into_iter()
                .map(MountError::Read),
        );
        errors.extend(
            std::mem::take(&mut self.turn.cleanup_panics)
                .into_iter()
                .map(MountError::CleanupPanicked),
        );
        // `drive_tasks` 通常在批次 flush 后已经用 `take_turn_extras` 取走
        // 多树其余失败与结构写入标记；这里收走尚未消费的项，避免静默清空。
        errors.append(&mut std::mem::take(&mut self.turn.extra_flush_errors));
        if let Some(error) = self.take_structure_write() {
            errors.push(error);
        }
        self.turn.active = false;
        self.structure_write_scopes.clear();
        errors
    }

    /// 记录一个被捕获的 cleanup 或释放批次析构 panic；同一消息在同一窗口
    /// 下只上报一次。
    ///
    /// 清理链在 turn 结算内运行时，panic 同时归入该 turn 的
    /// [`TurnError::CleanupPanicked`]；`RefreshReport` 的开发诊断保留不变。
    pub(crate) fn record_cleanup_panic(&mut self, panic: PanicInfo) {
        let diagnostic = RuntimeDiagnostic::CleanupPanicked(panic.clone());
        self.push_diagnostic(diagnostic);
        if self.turn.active && !self.turn.cleanup_panics.contains(&panic) {
            self.turn.cleanup_panics.push(panic);
        }
    }

    /// 记录一条开发诊断，归属当前生命周期动作的窗口。
    ///
    /// `CleanupPanicked` 与 `StaleSource` 按值与记录时的窗口键去重：同一
    /// 窗口键下，同一条诊断在一次排空前只上报第一次；不同窗口键下即使消息
    /// 或槽位相同也各保留一条。`MemoValueBinding` 只在挂载时记录，每次挂载
    /// 都分配新的节点身份，因此它的按值去重只是防御性措施，正常路径上不会
    /// 合并任何一次挂载；刷新从不重新记录这条诊断。没有窗口键的诊断共享
    /// `None` 桶，同一桶内同值只保留一条。
    ///
    /// `NonWindowedFor` 不去重，因为每个 `For` 节点自己的
    /// `non_windowed_warned` 已经保证只上报一次；值去重会把总行数相同的
    /// 不同 `For`（可能属于不同窗口）合并成一条，让后者的归属丢失。
    ///
    /// 这个运行时队列**没有**条数上限，`WindowRequestFailed` 与
    /// `CloseConfirmationNotShown` 也不在上面按值去重的范围内。反复触发
    /// 失败却不排空的 headless 调用方会让队列持续增长；这类调用方应在
    /// 重试之间通过 [`Runtime::take_diagnostics`]、
    /// [`Runtime::take_diagnostics_with_windows`] 或 [`Runtime::refresh`]
    /// 排空诊断。
    pub(crate) fn push_diagnostic(&mut self, diagnostic: RuntimeDiagnostic) {
        let dedupe = matches!(
            &diagnostic,
            RuntimeDiagnostic::CleanupPanicked(_)
                | RuntimeDiagnostic::StaleSource { .. }
                | RuntimeDiagnostic::MemoValueBinding { .. }
        );
        if dedupe
            && self.diagnostics.iter().any(|entry| {
                entry.window == self.diagnostic_window && entry.diagnostic == diagnostic
            })
        {
            return;
        }
        self.diagnostics.push(DiagnosticEntry {
            window: self.diagnostic_window,
            diagnostic,
        });
    }

    /// 登记一个绑定来源的消费者，并把节点标脏以完成首次求值。
    pub(crate) fn register_consumer(
        &mut self,
        tree: TreeKey,
        node: NodeRef,
        part: u16,
        source: crate::node::ReadSlot,
        kind: crate::node::ConsumerKind,
    ) {
        let Some(key) = source.dep_key() else {
            return;
        };
        self.register_source_key(tree, node, part, key, kind);
    }

    /// `For` 直接投影某个 Store 时，任一提交都保守地标脏它的结构触发。
    ///
    /// 通用 Store 的 filter 不共享 Todo 的三个 `Rows` 槽；按 StoreId 登记
    /// 避免不同 Store 的同名 filter 槽互相触发，也不需要逐字段反向索引。
    pub(crate) fn register_rows_consumer(&mut self, tree: TreeKey, node: NodeRef, store: StoreId) {
        self.register_source_key(
            tree,
            node,
            0,
            DepKey::Projection(store),
            crate::node::ConsumerKind::Structural,
        );
    }

    fn register_source_key(
        &mut self,
        tree: TreeKey,
        node: NodeRef,
        part: u16,
        key: DepKey,
        kind: crate::node::ConsumerKind,
    ) {
        let consumer = crate::node::ConsumerRef::new(node, part, kind);
        let edges = self.consumer_edges.entry(key).or_default();
        if !edges.contains(&consumer) {
            edges.push(consumer);
        }
        let deps = self.consumer_nodes.entry((tree, node)).or_default();
        if !deps.contains(&key) {
            deps.push(key);
        }
        self.mark_node_dirty(tree, node, kind);
    }

    /// 节点卸载时移除它登记的全部消费者边与脏标记。
    ///
    /// 最后一条编辑器边随节点一起离开时，该字段的写尝试不再有读者，立即
    /// 回收；Store 可能在卸载后继续存活，不能只依赖行删除清理。
    pub(crate) fn unregister_node_consumers(&mut self, tree: TreeKey, node: NodeRef) {
        if let Some(keys) = self.consumer_nodes.remove(&(tree, node)) {
            for key in keys {
                if let Some(edges) = self.consumer_edges.get_mut(&key) {
                    edges.retain(|consumer| consumer.node() != node);
                    if edges.is_empty() {
                        self.consumer_edges.remove(&key);
                    }
                }
                self.release_unobserved_field_history(key);
            }
        }
        self.dirty_value_nodes.remove(&(tree, node));
        self.dirty_structure_nodes.remove(&(tree, node));
    }

    /// 来源释放时移除它的消费者边，并让这些绑定重新求值以读到 `Disposed`。
    pub(crate) fn detach_source_consumers(&mut self, key: DepKey) {
        let Some(edges) = self.consumer_edges.remove(&key) else {
            return;
        };
        for consumer in edges {
            let node = consumer.node();
            let Some(tree) = self.nodes.tree_of(node) else {
                continue;
            };
            if let Some(keys) = self.consumer_nodes.get_mut(&(tree, node)) {
                keys.retain(|dep| *dep != key);
                if keys.is_empty() {
                    self.consumer_nodes.remove(&(tree, node));
                }
            }
            self.mark_node_dirty(tree, node, consumer.kind());
        }
    }

    /// 来源写入后标脏依赖它的节点；树遍历只求值这些节点。
    ///
    /// 返回是否有仍挂载的消费者边被标脏：写入证据只统计会进入呈现的失效，
    /// 已卸载节点残留的边只影响遍历集合，不代表任何可见变化。
    pub(crate) fn mark_consumers_dirty(&mut self, key: DepKey) -> bool {
        let Some(edges) = self.consumer_edges.get(&key) else {
            return false;
        };
        let mut hit = false;
        for consumer in edges {
            let node = consumer.node();
            if let Some(tree) = self.nodes.tree_of(node) {
                hit = true;
                match consumer.kind() {
                    crate::node::ConsumerKind::Binding | crate::node::ConsumerKind::Editor => {
                        self.dirty_value_nodes.insert((tree, node));
                    }
                    crate::node::ConsumerKind::Structural => {
                        self.dirty_structure_nodes.insert((tree, node));
                    }
                }
            }
        }
        hit
    }

    /// 相等写入：只有文本输入的 `value` 绑定需要重新观察以结算本地编辑。
    ///
    /// 普通值绑定按值变化代数跳过，不必为一次相等写入标脏整张共享绑定表。
    pub(crate) fn mark_editor_consumers_dirty(&mut self, key: DepKey) {
        let Some(edges) = self.consumer_edges.get(&key) else {
            return;
        };
        for consumer in edges {
            if consumer.kind() != crate::node::ConsumerKind::Editor {
                continue;
            }
            let node = consumer.node();
            if let Some(tree) = self.nodes.tree_of(node) {
                self.dirty_value_nodes.insert((tree, node));
            }
        }
    }

    fn mark_node_dirty(&mut self, tree: TreeKey, node: NodeRef, kind: crate::node::ConsumerKind) {
        match kind {
            crate::node::ConsumerKind::Binding | crate::node::ConsumerKind::Editor => {
                self.dirty_value_nodes.insert((tree, node));
            }
            crate::node::ConsumerKind::Structural => {
                self.dirty_structure_nodes.insert((tree, node));
            }
        }
    }

    /// 处理器写入证据；在派发前取一次、在 turn 的收尾 flush 之后比较。
    ///
    /// 真实值失效在传播到已挂载绑定的一刻记入 `visible_writes`（直接消
    /// 费者，或 memo 链重算出不同值的那一跳）；被本 runtime 观察的 Store
    /// 的非空提交进入 `PendingChanges` 并计入 `net_commits`。本地默认只标
    /// 元素，不改变这两项；等值写入与相等重算同样不计入。收尾 flush 会继续
    /// 传播 memo 链，所以证据窗口必须覆盖到 flush 之后，不能只看 handler
    /// 返回的时刻。
    fn write_witness(&mut self) -> WriteWitness {
        WriteWitness {
            visible_writes: self.visible_writes,
            net_commits: self.pending.borrow().net_commits(),
        }
    }

    /// 登记一个通用行 Store 的类型擦除读取器；同一 Store 重复登记覆盖。
    pub(crate) fn register_store_reader(&mut self, store: StoreId, reader: StoreReader) {
        self.store_readers.insert(store, reader);
    }

    /// 回收已释放 Store 的读取器条目。
    ///
    /// `Field` 句柄按 `StoreId` 读取；Store 的最后一个句柄释放后，条目不再
    /// 命中任何行，保留它只会让映射随 Store churn 增长。读取器只持弱引用，
    /// 这里按存活探测剔除。
    ///
    /// 回收会改变已释放 Store 的读取分类：条目存在时未知字段返回
    /// [`ModelFieldRead::UnknownField`]，回收后同一句柄返回
    /// [`ModelFieldRead::MissingRow`]。两者都是“读不到值”的 typed fault；
    /// 已释放 Store 的句柄不具备可观察的 schema，因此不承诺区分。
    pub(crate) fn prune_store_readers(&mut self) {
        self.store_readers.retain(|_, reader| reader.is_live());
    }

    /// 暂存一个已经取走 `fault`/`write_error`/`creation_error` 的 typed 失败。
    ///
    /// 记录带上当前 turn 的 epoch：活动 turn 收尾（普通 turn 的
    /// [`Runtime::drain_turn_state`] 或 Delivery 批次的
    /// [`State::finish_delivery_turn`]）消费属于自己的记录；不在 turn 内
    /// （公开刷新）的记录 epoch 为 0，留给下一次普通 turn。错误已经
    /// 从全局旁路取走，不能因为某条通道不收就留在 `fault`/`write_error`
    /// 里，让之后无关的操作误领。
    pub(crate) fn record_pending_mount_error(&mut self, error: MountError) {
        let epoch = self.current_turn_epoch();
        self.turn.pending_errors.push(PendingError {
            epoch,
            result: PendingResult::Mount(error),
        });
    }

    /// 暂存一个不属于当前 turn 的 typed 失败（epoch 0）。
    ///
    /// 用于没有报告通道、且即将结束 turn 归属的恢复步骤：记录必须留给
    /// 下一次普通 turn，不能被 [`State::end_turn_scope`] 按 epoch
    /// 一并丢弃。`record_pending_mount_error` 会带上当前 epoch，因此不适用。
    pub(crate) fn record_detached_mount_error(&mut self, error: MountError) {
        self.turn.pending_errors.push(PendingError {
            epoch: 0,
            result: PendingResult::Mount(error),
        });
    }

    /// 把本 turn 暂存的创建拒绝改成 detached 记录（epoch 0）。
    ///
    /// 失败的行窗口批次没有 `TurnReport` 通道：首错经
    /// [`WindowError::Mount`] 返回，其余本 turn 记录随
    /// [`State::end_turn_scope`] 结束归属。创建拒绝是应用契约违反，不能
    /// 随恢复步骤丢弃；它留给下一次普通 turn。同一批次的其它本 turn
    /// 记录（handler 错误、Context/Write 失败、排队 Intent）仍按被放弃
    /// turn 的规则结束，不在这里改写。
    pub(crate) fn detach_pending_creations(&mut self) {
        if !self.turn.active {
            return;
        }
        let epoch = self.turn.epoch;
        for pending in &mut self.turn.pending_errors {
            if pending.epoch == epoch
                && matches!(
                    pending.result,
                    PendingResult::Mount(MountError::Creation(_))
                )
            {
                pending.epoch = 0;
            }
        }
    }

    /// 按 StoreId 读取字段；未登记 Store 视为行不存在，未注册字段单独报告。
    pub(crate) fn read_model_field(
        &self,
        store: StoreId,
        row: RowId,
        field: FieldId,
    ) -> ModelFieldRead {
        let Some(reader) = self.store_readers.get(&store) else {
            return ModelFieldRead::MissingRow;
        };
        if !reader.field_ids.contains(&field) {
            return ModelFieldRead::UnknownField;
        }
        match (reader.read)(row, field) {
            Some(value) => ModelFieldRead::Value(value),
            None => ModelFieldRead::MissingRow,
        }
    }

    /// 该 Store 的 schema 字段；删除行时用来失效全部字段绑定。
    pub(crate) fn store_field_ids(&self, store: StoreId) -> Option<Rc<[FieldId]>> {
        self.store_readers
            .get(&store)
            .map(|reader| Rc::clone(&reader.field_ids))
    }

    /// 取走一个值节点的脏标记；求值失败时调用方会重新标脏。
    pub(crate) fn take_value_dirty(&mut self, tree: TreeKey, node: NodeRef) -> bool {
        self.dirty_value_nodes.remove(&(tree, node))
    }

    pub(crate) fn mark_value_node_dirty(&mut self, tree: TreeKey, node: NodeRef) {
        self.dirty_value_nodes.insert((tree, node));
    }

    /// 取走一个结构触发节点的脏标记。
    pub(crate) fn take_structure_dirty(&mut self, tree: TreeKey, node: NodeRef) -> bool {
        self.dirty_structure_nodes.remove(&(tree, node))
    }

    pub(crate) fn mark_structure_node_dirty(&mut self, tree: TreeKey, node: NodeRef) {
        self.dirty_structure_nodes.insert((tree, node));
    }

    pub(crate) fn create_owner(&mut self, parent: Option<u32>) -> u32 {
        let id = self.next_owner;
        self.next_owner += 1;
        self.owners.insert(
            id,
            OwnerRecord {
                parent,
                children: Vec::new(),
                resources: Vec::new(),
                elements: Vec::new(),
                components: Vec::new(),
                cleanups: Vec::new(),
                disposed: false,
            },
        );
        if let Some(parent) = parent
            && let Some(record) = self.owners.get_mut(&parent)
        {
            record.children.push(id);
        }
        id
    }

    /// 从树上摘除一个 owner 子树，把资源释放与 cleanup 交给
    /// [`drain_disposals`] 在 State 借用之外执行。
    ///
    /// 子 owner 先入队，批次按后序执行：子 cleanup 先于父 cleanup，且全部
    /// cleanup 都在本批次资源释放之前运行，因此仍可读取存活状态。这样
    /// 已卸载分支的旧回调不会命中新一代界面，用户代码也不会在
    /// `RefCell<State>` 被借用时重入 runtime。
    pub(crate) fn dispose_owner(&mut self, id: u32) {
        let Some(record) = self.owners.get_mut(&id) else {
            return;
        };
        if record.disposed {
            return;
        }
        record.disposed = true;
        let children = std::mem::take(&mut record.children);
        let resources = std::mem::take(&mut record.resources);
        let elements = std::mem::take(&mut record.elements);
        let components = std::mem::take(&mut record.components);
        let cleanups = std::mem::take(&mut record.cleanups);
        let parent = record.parent;

        // 随 owner 释放的行带请求不会再有宿主读取；同时丢弃，避免窗口化
        // For 反复挂载/卸载时累积失效请求。
        if let Some(bands) = self.owner_bands.remove(&id) {
            for band in bands {
                self.row_windows.remove(&band);
            }
        }
        for child in children {
            self.dispose_owner(child);
        }
        // 槽位只保留 NodeId tombstone：旧 NodeId 仍是 Stale，新挂载换
        // generation 后复用槽位，挂载次数不再决定常驻内存。
        for slot in elements {
            self.retire_element(slot);
        }
        for slot in components {
            self.retire_component(slot);
        }
        if id != 0 {
            if let Some(parent) = parent
                && let Some(record) = self.owners.get_mut(&parent)
            {
                record.children.retain(|child| *child != id);
            }
            self.owners.remove(&id);
        }
        self.pending_disposals.push(Disposal {
            cleanups,
            resources,
        });
    }

    /// 释放 owner 直接持有的资源。
    ///
    /// Signal/Memo 槽位回收复用：释放时先与所有消费方互相解绑（消费方的
    /// `deps` 与反向边两向清理），再把槽位放回 free list。这样复用槽位不会
    /// 让新值的写入沿旧订阅边失效无关 memo，旧绑定也不会读到新代际的值；
    /// 代际校验兜住残留句柄。
    ///
    /// 用户值不在这里析构：Signal/Memo 值、memo 计算闭包、事件处理器与
    /// Show/For factory 只是从槽位取出并登记到
    /// [`State::pending_value_drops`]，由 [`drop_pending_values`] 在 State
    /// 借用之外执行。`Drop` 里的重入读取因此不会命中 `RefCell` borrow
    /// panic；单条析构 panic 也不会中止同批次的槽位回收。
    fn release_resources(&mut self, resources: Vec<Resource>) {
        for resource in resources {
            match resource {
                Resource::Signal(signal, generation) => {
                    let Some(cell) = self.signals.get_mut(signal as usize) else {
                        continue;
                    };
                    if cell.generation != generation {
                        continue;
                    }
                    cell.disposed = true;
                    // 释放值的堆分配；disposed 保证任何旧句柄都不能读它。
                    let value = std::mem::replace(
                        &mut cell.value,
                        std::rc::Rc::new(()) as std::rc::Rc<dyn Any>,
                    );
                    cell.value_bytes = 0;
                    // generation 用尽的槽位 retire，不回绕复用；旧句柄永远失效。
                    let retired = cell.generation == u32::MAX;
                    self.pending_value_drops.push(Box::new(value));
                    let key = DepKey::Signal(signal);
                    self.unlink_consumers(key);
                    self.detach_source_consumers(key);
                    self.write_epochs.remove(&key);
                    if !retired {
                        self.free_signals.push(signal);
                    }
                }
                Resource::Memo(memo, generation) => {
                    let Some(cell) = self.memos.get_mut(memo as usize) else {
                        continue;
                    };
                    if cell.generation != generation {
                        continue;
                    }
                    cell.disposed = true;
                    let compute = cell.compute.take();
                    let value = cell.value.take();
                    cell.value_bytes = 0;
                    cell.dirty = true;
                    cell.poisoned = None;
                    cell.cycle = false;
                    // generation 用尽的槽位同样 retire，不回绕复用。
                    let retired = cell.generation == u32::MAX;
                    let deps = std::mem::take(&mut cell.deps);
                    if let Some(compute) = compute {
                        self.pending_value_drops.push(Box::new(compute));
                    }
                    if let Some(value) = value {
                        self.pending_value_drops.push(Box::new(value));
                    }
                    for dep in deps {
                        let empty = self.reverse.get_mut(&dep).is_some_and(|consumers| {
                            consumers.remove(&memo);
                            consumers.is_empty()
                        });
                        if empty {
                            self.reverse.remove(&dep);
                        }
                    }
                    let key = DepKey::Memo(memo);
                    self.unlink_consumers(key);
                    self.detach_source_consumers(key);
                    self.write_epochs.remove(&key);
                    if !retired {
                        self.free_memos.push(memo);
                    }
                }
                Resource::Event(event) => {
                    if let Some(cell) = self.events.get_mut(event) {
                        let handler = cell.take();
                        self.free_events.push(event);
                        if let Some(handler) = handler {
                            self.pending_value_drops.push(Box::new(handler));
                        }
                    }
                }
                Resource::Node(node) => self.retire_node(node),
            }
        }
    }

    /// 移除一个来源的反向边，并从每个消费方 memo 的依赖表中删掉该来源。
    fn unlink_consumers(&mut self, key: DepKey) {
        let Some(consumers) = self.reverse.remove(&key) else {
            return;
        };
        for consumer in consumers {
            if let Some(cell) = self.memos.get_mut(consumer as usize) {
                cell.deps.retain(|dep| *dep != key);
            }
        }
    }

    /// 应用 owner 当前登记的资源数；失败的 setup/挂载用它做回滚检查点。
    pub(crate) fn owner_resource_mark(&self, owner: u32) -> usize {
        self.owners
            .get(&owner)
            .map_or(0, |record| record.resources.len())
    }

    /// 该 owner 当前登记的 cleanup 数；失败尝试只回滚此后新增的回调。
    pub(crate) fn owner_cleanup_mark(&self, owner: u32) -> usize {
        self.owners
            .get(&owner)
            .map_or(0, |record| record.cleanups.len())
    }

    /// 把应用 owner 回滚到检查点。
    ///
    /// 只释放本次失败的 setup/挂载**新登记**到 owner 0 的资源；attempt 之前
    /// 由应用显式创建（`Runtime::signal_in(app_owner(), …)`）的资源保留并
    /// 继续可读，因为失败的是挂载尝试，不是应用 owner 本身。本次尝试登记的
    /// cleanup 与资源一起进入释放批次：cleanup 先在 State 借用之外按逆序
    /// 运行，之后才释放本次尝试的资源。失败的根挂载把未提交的绑定表一并
    /// 丢弃；已提交的根树保留自己的表。已释放 Store 的类型擦除读取器也
    /// 在这里回收，反复失败的重试不会让原始映射增长。
    fn release_root_resources_since(&mut self, mark: usize, cleanup_mark: usize) {
        let (resources, cleanups) = self
            .owners
            .get_mut(&0)
            .map(|record| {
                let mark = mark.min(record.resources.len());
                let cleanup_mark = cleanup_mark.min(record.cleanups.len());
                (
                    record.resources.split_off(mark),
                    record.cleanups.split_off(cleanup_mark),
                )
            })
            .unwrap_or_default();
        // 失败尝试登记的 cleanup 属于这次回滚：与资源一起进入释放批次，
        // 在 State 借用之外按注册逆序运行，然后才释放本次尝试的资源。
        // cleanup 因此仍能读取失败前创建、尚未释放的 Signal/Memo；应用
        // owner 本身保持存活，后续 retry 不受影响。
        if !resources.is_empty() || !cleanups.is_empty() {
            self.pending_disposals.push(Disposal {
                cleanups,
                resources,
            });
        }
        if !self.trees.contains_key(&TreeSlot::Root)
            && let Some(tree) = self.arena_trees.get(&TreeSlot::Root).copied()
        {
            self.nodes.drop_binding_table(tree);
        }
        self.prune_store_readers();
    }

    /// 树的所有节点释放后丢弃它的绑定表；重新打开窗口会建立新表。
    fn drop_tree_binding_table(&mut self, slot: TreeSlot) {
        if let Some(tree) = self.arena_trees.get(&slot).copied() {
            self.nodes.drop_binding_table(tree);
        }
    }

    /// 读取外观；memo 计算期间记为依赖。
    pub(crate) fn read_appearance(&mut self) -> Appearance {
        if self.phase == Phase::Memo {
            self.note_dep(DepKey::Appearance);
        }
        self.appearance
    }

    /// 更新外观；变化时只失效依赖外观的 memo。
    pub(crate) fn set_appearance(&mut self, appearance: Appearance) {
        if self.appearance == appearance {
            return;
        }
        self.appearance = appearance;
        self.mark_all_trees_changed();
        self.bump(DepKey::Appearance);
    }

    pub(crate) fn window_is_live(&self, key: &'static str, activation: u32, owner: u32) -> bool {
        let open = self.windows.get(key).is_some_and(|record| {
            record.open && record.activation == activation && record.owner == owner
        });
        open && self
            .owners
            .get(&owner)
            .is_some_and(|record| !record.disposed)
    }

    pub(crate) fn owner_is_within(&self, owner: u32, ancestor: u32) -> bool {
        let mut current = Some(owner);
        while let Some(id) = current {
            if id == ancestor {
                return true;
            }
            current = self.owners.get(&id).and_then(|record| record.parent);
        }
        false
    }

    /// 把一个已经从槽位或任务记录摘除的用户值登记到延迟析构队列。
    ///
    /// 窗口处理器闭包、任务的 continuation 与完成值都可能捕获带 `Drop`
    /// 的用户值；被拒绝的窗口处理器、cleanup 与 Signal 写入值同样经由这里
    /// 入队。取消任务、注册处理器与公开 API 的拒绝都发生在 `State` 借用内，
    /// 不能就地析构：析构放在同一借用之外，与 owner 资源释放使用同一条
    /// panic 收敛路径（单条 panic 记为 `CleanupPanicked`，其余值继续析构）。
    pub(crate) fn defer_value_drop<T: 'static>(&mut self, value: Option<T>) {
        if let Some(value) = value {
            self.pending_value_drops.push(Box::new(value));
        }
    }

    /// 登记一个在 State 借用内被拒绝的、已类型擦除的调用参数。
    ///
    /// 创建入口的 `Box<dyn Any>` 参数不能在被拒绝时就地析构：用户 `Drop`
    /// 可能重入 runtime（读取仍存活的 Signal/Memo），在借用内会得到
    /// `BorrowMutError`。这里只入队，[`drop_pending_values`] 在同一借用之外
    /// 析构并收敛单条 panic。
    pub(crate) fn defer_rejected_value(&mut self, value: Box<dyn Any>) {
        self.pending_value_drops.push(value);
    }

    pub(crate) fn begin_window(&mut self, key: &'static str) -> (ActivationId, u32) {
        self.window_factory_ran = true;
        // 旧 activation 的处理器不能进入新 factory；正常关闭已经清理过。
        let drop_handler = self.drop_handlers.remove(key);
        self.defer_value_drop(drop_handler);
        let keydown = self.keydown_handlers.remove(key);
        self.defer_value_drop(keydown);
        let commands = self.command_handlers.remove(key);
        self.defer_value_drop(commands);
        let menu_state = self.menu_state_handlers.remove(key);
        self.defer_value_drop(menu_state);
        let generation = self
            .windows
            .get(key)
            .map_or(1, |record| record.activation + 1);
        // 槽位是 runtime 全局的：同一次目录打开得到不同令牌，重新打开换新槽。
        let slot = self.next_activation_slot;
        self.next_activation_slot = self.next_activation_slot.saturating_add(1).max(1);
        let id = ActivationId::new(slot, generation);
        let owner = self.create_owner(Some(0));
        self.windows.insert(
            key,
            WindowRecord {
                activation: generation,
                id,
                owner,
                open: true,
                visible: true,
            },
        );
        self.bump_window_revision();
        (id, owner)
    }

    pub(crate) fn mark_window_closed(&mut self, key: &'static str) {
        // 处理器闭包是用户代码；摘除后在 State 借用之外析构，单条 panic
        // 不能穿过 close_window/quit。
        let close = self.close_handlers.remove(key);
        self.defer_value_drop(close);
        let drop_handler = self.drop_handlers.remove(key);
        self.defer_value_drop(drop_handler);
        let keydown = self.keydown_handlers.remove(key);
        self.defer_value_drop(keydown);
        let commands = self.command_handlers.remove(key);
        self.defer_value_drop(commands);
        let menu_state = self.menu_state_handlers.remove(key);
        self.defer_value_drop(menu_state);
        let Some(record) = self.windows.get_mut(key) else {
            return;
        };
        if record.open || record.visible {
            record.open = false;
            record.visible = false;
            self.bump_window_revision();
        }
    }

    /// 记录 UI 处理期的窗口请求；只允许来自仍存活窗口的 Event/Delivery 处理器。
    /// 当前命令 handler 内发起的关闭来源；普通 UI 回调是程序化关闭。
    pub(crate) fn close_request_source(&self) -> Option<CloseSource> {
        self.active_close_source
    }

    /// 从 Idle 状态开始一个新 turn 的预算计数；暂存错误保留给收尾报告。
    ///
    /// 每个 turn 取新的单调 epoch；处理器错误与排队 Intent 据此只归属于
    /// 记录它们的 turn，收尾不会误领更早的记录。同时推进提交日志的 turn
    /// 序号：上一次 turn 没有走到 step 0 就结束时，它留下的写尝试不能在
    /// 本次 turn 的 flush 里推进编辑器代数。
    pub(crate) fn begin_turn(&mut self) {
        self.turn.active = true;
        self.turn.epoch = self.next_turn_epoch;
        self.next_turn_epoch = self.next_turn_epoch.saturating_add(1);
        self.turn.handlers = 0;
        self.turn.window_requests = 0;
        self.turn.structure_rounds = 0;
        self.turn.budget_exceeded = false;
        // 上一次 turn 若在收尾前失败，这些批次内的错误已随它的报告结束；
        // 不能把它们算到下一个无关 turn。
        self.turn.field_faults.clear();
        self.turn.cleanup_panics.clear();
        self.turn.extra_flush_errors.clear();
        // 未被消费的 staging 写入标记同上：它属于上一个 turn 的 flush，
        // 不能让下一次无关 turn 在开头把旧标记当成新错误。作用域栈正常
        // 情况下已经为空；防御性清空只针对 unwind 穿过带借用析构的路径。
        self.structure_write = None;
        self.structure_write_scopes.clear();
        // 上一个 turn 未被消费的创建拒绝不带入新 turn。
        self.creation_error = None;
        // 已释放 Store 的读取器不参与新 turn 的读取与计费。
        self.prune_store_readers();
        // 上一次 turn 的 drain 若因内部 panic 中断，下一 turn 仍必须能继续。
        self.turn.draining_intents = false;
        // 独立的公开 turn 从干净的刷新记录开始；同一入口内的嵌套 turn 由
        // drain 在 `begin_turn` 之后恢复这个标记。
        self.turn.flush_failed = false;
        self.pending.borrow_mut().begin_turn();
    }

    /// 记录处理器错误或排队 Intent 时使用的 turn 归属；不在 turn 内为 0。
    fn current_turn_epoch(&self) -> u64 {
        if self.turn.active { self.turn.epoch } else { 0 }
    }

    pub(crate) fn queue_window_request(
        &mut self,
        request: WindowRequest,
    ) -> Result<(), WindowError> {
        if !matches!(self.phase, Phase::Event | Phase::Delivery) {
            return Err(WindowError::State(
                "window requests are only available during event or delivery handlers",
            ));
        }
        if !self.window_live_in_tree(request.from) {
            return Err(WindowError::Stale);
        }
        if let WindowAction::Show(key) = request.action
            && !self.catalog.contains_key(key)
        {
            return Err(WindowError::UnknownWindow(key));
        }
        if self.turn.window_requests >= TurnBudget::DEFAULT.window_requests {
            self.turn.budget_exceeded = true;
            return Err(WindowError::BudgetExceeded);
        }
        self.turn.window_requests += 1;
        self.window_requests.push(request);
        Ok(())
    }

    /// 会话动作与窗口请求共用 Event/Delivery 阶段门，但只按目录键打开窗口。
    pub(crate) fn queue_session_request(
        &mut self,
        action: SessionAction,
    ) -> Result<(), SessionError> {
        if !matches!(self.phase, Phase::Event | Phase::Delivery) {
            return Err(SessionError::State(
                "session requests are only available during event or delivery handlers",
            ));
        }
        if self.session.quitting {
            return Err(SessionError::Ended);
        }
        if let SessionAction::Show(key) = action
            && !self.catalog.contains_key(key)
        {
            return Err(SessionError::UnknownWindow(key));
        }
        if self.turn.window_requests >= TurnBudget::DEFAULT.window_requests {
            self.turn.budget_exceeded = true;
            return Err(SessionError::BudgetExceeded);
        }
        self.turn.window_requests += 1;
        self.session.requests.push(action);
        Ok(())
    }

    /// factory 注册入口共用的阶段、owner 与 activation 校验。
    fn ensure_factory_registration(
        &self,
        window: WindowCtx,
        message: &'static str,
    ) -> Result<(), WindowError> {
        if self.phase != Phase::Setup || self.current_owner != Some(window.owner) {
            return Err(WindowError::State(message));
        }
        if !self.window_is_live(window.key, window.activation, window.owner) {
            return Err(WindowError::Stale);
        }
        Ok(())
    }

    /// 在窗口 factory 中登记关闭处理器；必须是该 activation 自己的 Setup。
    ///
    /// 被拒绝的 `handler` 登记到 [`State::pending_value_drops`]，由公开入口
    /// `WindowCtx::on_close` 在借用之外析构；处理器闭包捕获的用户 `Drop`
    /// 因此不会在 State 借用内重入 runtime。
    pub(crate) fn register_close_handler(
        &mut self,
        window: WindowCtx,
        handler: CloseHandler,
    ) -> Result<(), WindowError> {
        if let Err(error) = self.ensure_factory_registration(
            window,
            "close handlers must be registered during the window factory",
        ) {
            self.defer_value_drop(Some(handler));
            return Err(error);
        }
        if self.close_handlers.contains_key(window.key) {
            self.defer_value_drop(Some(handler));
            return Err(WindowError::State(
                "a close handler is already registered for this activation",
            ));
        }
        self.close_handlers.insert(window.key, handler);
        Ok(())
    }

    /// 在窗口 factory 中登记文件拖放处理器；必须是该 activation 自己的 Setup。
    ///
    /// 拒绝路径的处理器析构规则同 [`State::register_close_handler`]。
    pub(crate) fn register_drop_handler(
        &mut self,
        window: WindowCtx,
        handler: DropHandler,
    ) -> Result<(), WindowError> {
        if let Err(error) = self.ensure_factory_registration(
            window,
            "drop handlers must be registered during the window factory",
        ) {
            self.defer_value_drop(Some(handler));
            return Err(error);
        }
        if self.drop_handlers.contains_key(window.key) {
            self.defer_value_drop(Some(handler));
            return Err(WindowError::State(
                "a drop handler is already registered for this activation",
            ));
        }
        self.drop_handlers.insert(window.key, handler);
        Ok(())
    }

    /// 在窗口 factory 中登记窗口根 keydown fallback；每个 activation 一次。
    ///
    /// 拒绝路径的处理器析构规则同 [`State::register_close_handler`]。
    pub(crate) fn register_keydown_handler(
        &mut self,
        window: WindowCtx,
        handler: WindowKeyDownHandler,
    ) -> Result<(), WindowError> {
        if let Err(error) = self.ensure_factory_registration(
            window,
            "keydown handlers must be registered during the window factory",
        ) {
            self.defer_value_drop(Some(handler));
            return Err(error);
        }
        if self.keydown_handlers.contains_key(window.key) {
            self.defer_value_drop(Some(handler));
            return Err(WindowError::State(
                "a keydown handler is already registered for this activation",
            ));
        }
        self.keydown_handlers.insert(window.key, handler);
        Ok(())
    }

    /// 在窗口 factory 中登记命令处理器；只接受该 activation 自己的 Setup。
    ///
    /// 拒绝路径的处理器析构规则同 [`State::register_close_handler`]。
    pub(crate) fn register_command_handler(
        &mut self,
        window: WindowCtx,
        id: &'static str,
        handler: CommandHandler,
    ) -> Result<(), WindowError> {
        if let Err(error) = self.ensure_factory_registration(
            window,
            "command handlers must be registered during the window factory",
        ) {
            self.defer_value_drop(Some(handler));
            return Err(error);
        }
        if !self.menu_declares(window.key, id) {
            self.defer_value_drop(Some(handler));
            return Err(WindowError::Command(CommandError::UnknownCommand(id)));
        }
        let handlers = self.command_handlers.entry(window.key).or_default();
        if handlers.contains_key(id) {
            self.defer_value_drop(Some(handler));
            return Err(WindowError::Command(CommandError::AlreadyRegistered(id)));
        }
        handlers.insert(id, handler);
        Ok(())
    }

    /// 在窗口 factory 中登记只读菜单状态回调；每个 activation 一次。
    ///
    /// 拒绝路径的处理器析构规则同 [`State::register_close_handler`]。
    pub(crate) fn register_menu_state_handler(
        &mut self,
        window: WindowCtx,
        handler: MenuStateHandler,
    ) -> Result<(), WindowError> {
        if let Err(error) = self.ensure_factory_registration(
            window,
            "menu state handlers must be registered during the window factory",
        ) {
            self.defer_value_drop(Some(handler));
            return Err(error);
        }
        if self.menu_state_handlers.contains_key(window.key) {
            self.defer_value_drop(Some(handler));
            return Err(WindowError::State(
                "a menu state handler is already registered for this activation",
            ));
        }
        self.menu_state_handlers.insert(window.key, handler);
        Ok(())
    }

    /// 菜单声明但既没有窗口处理器也没有应用级处理器的第一个命令 id。
    ///
    /// 打开窗口前必须为空。应用级处理器可以被多个窗口的菜单共享，因此声明
    /// 项不要求在 factory 里重复注册。
    pub(crate) fn missing_command_handler(&self, key: &'static str) -> Option<&'static str> {
        let entry = self.catalog.get(key)?;
        let handlers = self.command_handlers.get(key);
        entry
            .menu
            .iter()
            .chain(entry.context_menu.iter())
            .flat_map(MenuSpec::command_ids)
            .find(|id| {
                !self.app_command_handlers.contains_key(id)
                    && handlers.is_none_or(|handlers| !handlers.contains_key(id))
            })
    }

    /// 窗口的菜单栏或上下文菜单是否声明了这个命令 id。
    pub(crate) fn menu_declares(&self, key: &'static str, id: &str) -> bool {
        self.catalog.get(key).is_some_and(|entry| {
            entry
                .menu
                .iter()
                .chain(entry.context_menu.iter())
                .any(|menu| menu.contains_command(id))
        })
    }

    /// 当前 activation 注册的命令处理器。
    pub(crate) fn command_handler(&self, key: &'static str, id: &str) -> Option<CommandHandler> {
        self.command_handlers
            .get(key)
            .and_then(|handlers| handlers.get(id))
            .cloned()
    }

    /// 应用级命令处理器；窗口关闭不影响它。
    pub(crate) fn app_command_handler(&self, id: &str) -> Option<CommandHandler> {
        self.app_command_handlers.get(id).cloned()
    }

    /// 确认窗口读取父窗口当前 epoch 的请求；普通窗口或没有待决请求时为 `None`。
    pub(crate) fn close_request_for(
        &self,
        window: WindowCtx,
    ) -> Result<Option<CloseRequest>, WindowError> {
        if !self.window_is_live(window.key, window.activation, window.owner) {
            return Err(WindowError::Stale);
        }
        let Some(entry) = self.catalog.get(window.key) else {
            return Err(WindowError::UnknownWindow(window.key));
        };
        let WindowRole::CloseConfirmation { parent } = entry.spec.role() else {
            return Ok(None);
        };
        let Some(epoch) = self.close_epochs.get(parent) else {
            return Ok(None);
        };
        if epoch.confirmation != window.key
            || !self.window_is_live(
                epoch.parent.key,
                epoch.parent.activation,
                epoch.parent.owner,
            )
        {
            return Ok(None);
        }
        Ok(Some(CloseRequest::new(self.id, epoch.parent, epoch.id)))
    }

    /// 记录一次回复；第一个有效回复赢得 epoch，其余返回 `Stale`。
    pub(crate) fn queue_close_reply(
        &mut self,
        request: CloseRequest,
        reply: CloseReply,
    ) -> Result<(), WindowError> {
        if !matches!(self.phase, Phase::Event | Phase::Delivery) {
            return Err(WindowError::State(
                "close replies are only available during event or delivery handlers",
            ));
        }
        let epoch = self.close_epochs.get(request.parent.key);
        let valid = epoch.is_some_and(|epoch| {
            epoch.id == request.epoch
                && epoch.parent == request.parent
                && epoch.reply.is_none()
                && self.window_is_live(
                    request.parent.key,
                    request.parent.activation,
                    request.parent.owner,
                )
        });
        if !valid {
            return Err(WindowError::Stale);
        }
        let Some(epoch) = self.close_epochs.get_mut(request.parent.key) else {
            return Err(WindowError::Stale);
        };
        epoch.reply = Some(reply);
        self.close_replies
            .push(CloseReplyRequest { request, reply });
        Ok(())
    }

    /// 目录中绑定到 `parent` 的确认窗口；目录校验保证至多一个。
    pub(crate) fn confirmation_window(&self, parent: &'static str) -> Option<&'static str> {
        self.catalog.iter().find_map(|(key, entry)| {
            (entry.spec.confirmation_parent() == Some(parent)).then_some(*key)
        })
    }

    /// 作为某个待决 epoch 确认窗口的父窗口 identity。
    pub(crate) fn pending_parent_for_confirmation(&self, key: &'static str) -> Option<WindowCtx> {
        self.close_epochs
            .values()
            .find(|epoch| epoch.confirmation == key)
            .map(|epoch| epoch.parent)
    }

    /// 可见且没有待决关闭的窗口才接收输入。
    pub(crate) fn window_accepts_input(&self, key: &'static str) -> bool {
        self.window_is_visible(key) && !self.close_epochs.contains_key(key)
    }

    /// 该 activation 是否有待决关闭；待决期间窗口所有权交付延迟到 epoch 解除。
    ///
    /// 只匹配同一 activation：旧 epoch 不会拦住重开后的新窗口。
    pub(crate) fn window_close_pending(&self, window: WindowCtx) -> bool {
        self.close_epochs
            .get(window.key)
            .is_some_and(|epoch| epoch.parent == window)
    }

    fn element_accepts_input(&self, element: usize) -> bool {
        self.tree_for_element(element).is_some_and(|key| match key {
            TreeSlot::Root => true,
            TreeSlot::Window(key) => self.window_accepts_input(key),
        })
    }

    /// 正常关闭只取消窗口所有权交付；app 所有权任务按声明继续存活。
    pub(crate) fn cancel_window(&mut self, key: &'static str, activation: u32) {
        self.cancel_window_tasks(key, activation);
        self.mark_window_closed(key);
    }

    /// 失败的挂载还取消在该 setup 子树中启动的任务，包括 app 所有权任务。
    pub(crate) fn abort_window(&mut self, key: &'static str, activation: u32, owner: u32) {
        self.cancel_window_tasks(key, activation);
        self.cancel_tasks_started_under(owner);
        self.mark_window_closed(key);
    }

    pub(crate) fn has_tree(&mut self) -> bool {
        !self.trees.is_empty()
    }

    fn context_error(fault: ContextFault) -> MountError {
        MountError::Context {
            operation: fault.operation,
            phase: fault.phase,
        }
    }

    fn find_element(&self, target: &FindTarget) -> Option<usize> {
        let active = self.active_tree_key();
        if let Some(tree) = active.and_then(|key| self.trees.get(&key))
            && let Some(element) = find_element(self, &tree.nodes, target)
        {
            return Some(element);
        }
        self.trees
            .iter()
            .filter(|(key, _)| Some(**key) != active)
            .find_map(|(_, tree)| find_element(self, &tree.nodes, target))
    }

    fn put_event(&mut self, id: usize, event: Event) {
        // 派发期间元素可能已被卸载并复用槽位；只有槽位仍为空时才放回，
        // 否则交给新挂载的处理器。
        if self.events.get(id).is_some_and(Option::is_none) {
            self.events[id] = Some(event);
        }
    }

    fn update_local(&mut self, element: usize, value: LocalUpdate) {
        match (self.element_local_mut(element), value) {
            (LocalState::TextInput(editor), LocalUpdate::Input(value)) => {
                let length = value.chars().count();
                editor.value = value;
                editor.caret = length;
                editor.anchor = length;
                editor.selection = None;
                // 整体替换是外部编辑：丢弃在途派发，等待绑定确认新值。
                editor.lineage.discard_pending();
            }
            (LocalState::Checkbox { checked }, LocalUpdate::Change(value)) => {
                *checked = value;
            }
            _ => return,
        }
        self.mark_element_changed(element);
        // 受控控件的本地值必须与绑定值对账；处理器没有写入时也要回滚。
        self.mark_element_value_dirty(element);
    }

    fn text_input(&self, target: &FindTarget) -> Option<usize> {
        let element = self.find_element(target)?;
        match self.element_local(element) {
            LocalState::TextInput(editor) => Some(editor.caret),
            _ => None,
        }
    }

    /// 只校验控件类型：组合中的取消必须对已禁用的输入仍然可用。
    fn require_text_input(
        &self,
        node: NodeId,
        element: usize,
        operation: NodeOperation,
    ) -> Result<(), DispatchError> {
        if matches!(self.element_local(element), LocalState::TextInput(_)) {
            Ok(())
        } else {
            Err(DispatchError::WrongKind { node, operation })
        }
    }

    /// 文本输入且未禁用；不检查组合状态。
    fn require_enabled_text_input(
        &self,
        node: NodeId,
        element: usize,
        operation: NodeOperation,
    ) -> Result<(), DispatchError> {
        self.require_text_input(node, element, operation)?;
        if self.element_effectively_disabled(element) {
            return Err(DispatchError::Rejected {
                node,
                operation,
                reason: "text input is disabled",
            });
        }
        Ok(())
    }

    /// 可编辑的文本输入：文本输入、未禁用、未在组合中。
    fn require_editable_text_input(
        &self,
        node: NodeId,
        element: usize,
        operation: NodeOperation,
    ) -> Result<(), DispatchError> {
        self.require_enabled_text_input(node, element, operation)?;
        if self.element_local(element).is_composing() {
            return Err(DispatchError::Rejected {
                node,
                operation,
                reason: "text input is composing",
            });
        }
        Ok(())
    }

    /// 组合中的文本输入；操作必须是组合终态或更新。
    fn require_composing_text_input(
        &self,
        node: NodeId,
        element: usize,
        operation: NodeOperation,
    ) -> Result<(), DispatchError> {
        if self.element_local(element).is_composing() {
            Ok(())
        } else {
            Err(DispatchError::Rejected {
                node,
                operation,
                reason: "text input is not composing",
            })
        }
    }

    /// 把一个已分配过的 Node ID 解析回旧的元素存储槽位；不检查可见性。
    ///
    /// `NodeId` 的 arena 槽位与元素存储下标是两套空间，任何需要元素数据的
    /// 路径都必须经过这里，不能把 `slot()` 当下标使用。
    fn element_slot(&self, node: NodeId) -> Option<usize> {
        if node.runtime_id() != self.id {
            return None;
        }
        let slot = self
            .nodes
            .require_kind(node.node(), NodeKindTag::Element)
            .ok()?;
        let element = slot.payload as usize;
        self.elements
            .get(element)
            .is_some_and(|element| element.id == node)
            .then_some(element)
    }

    /// 判定一个 Node ID 相对已提交界面的状态。
    fn node_status(&self, node: NodeId) -> NodeStatus {
        if node.runtime_id() != self.id || !self.nodes.slot_exists(node.node()) {
            return NodeStatus::Unknown;
        }
        let Some(element) = self.element_slot(node) else {
            return NodeStatus::Stale;
        };
        if self.element_is_mounted(element) {
            NodeStatus::Live
        } else {
            NodeStatus::Stale
        }
    }

    /// 解析一个存活的 Node ID；未知、已卸载与隐藏窗口分别报错，绝不猜测替代目标。
    fn element_for_node(&self, node: NodeId) -> Result<usize, DispatchError> {
        self.element_for_node_with(node, false)
    }

    /// 与 [`State::element_for_node`] 相同；`allow_suspended` 仅供取消 IME 组合使用，
    /// 否则用户无法从模态关闭提示中取消父窗口里已经开始的组合。
    fn element_for_node_with(
        &self,
        node: NodeId,
        allow_suspended: bool,
    ) -> Result<usize, DispatchError> {
        if node.runtime_id() != self.id {
            return Err(DispatchError::UnknownNode(node));
        }
        if !self.nodes.slot_exists(node.node()) {
            return Err(DispatchError::UnknownNode(node));
        }
        let Some(element) = self.element_slot(node) else {
            return Err(DispatchError::StaleNode(node));
        };
        match self.tree_for_element(element) {
            Some(key) if self.tree_is_visible(key) => {
                if allow_suspended || self.element_accepts_input(element) {
                    Ok(element)
                } else {
                    Err(DispatchError::Suspended(node))
                }
            }
            Some(_) => Err(DispatchError::Hidden(node)),
            None => Err(DispatchError::StaleNode(node)),
        }
    }

    fn set_text_input_caret(&mut self, target: &FindTarget, offset: usize) -> bool {
        let Some(element) = self.find_element(target) else {
            return false;
        };
        if !self.element_accepts_input(element) {
            return false;
        }
        let LocalState::TextInput(editor) = self.element_local_mut(element) else {
            return false;
        };
        if editor.is_composing() {
            return false;
        }
        let changed = editor.caret != offset
            || editor.anchor != offset
            || editor.selection != Some((offset, offset));
        editor.caret = offset;
        editor.anchor = offset;
        editor.selection = Some((offset, offset));
        if changed {
            self.mark_element_changed(element);
            if let Some(key) = self.tree_for_element(element) {
                self.commit_tree_revision(key);
            }
        }
        true
    }

    /// 原生控件与显式挂接 focus/blur 的元素参与遍历；禁用元素不参与接任或 Tab 顺序。
    fn is_focusable(&self, element: usize) -> bool {
        !self.element_effectively_disabled(element) && self.element_is_inherently_focusable(element)
    }

    /// 元素本身的键盘可聚焦语义；`disabled` 与可见性由调用方另行组合。
    fn element_is_inherently_focusable(&self, element: usize) -> bool {
        inherent_focusable(
            self,
            self.element_tag(element),
            self.element_events(element),
        )
    }

    /// Tab/方向键共用的确定性前序：控件先于自己的子树，Show 只看活动分支，For 按业务顺序。
    fn focus_order(&self, key: TreeSlot) -> Vec<usize> {
        let mut order = Vec::new();
        if let Some(tree) = self.tree(key) {
            collect_focusable(self, &tree.nodes, &mut order);
        }
        order
    }

    /// 结算快照包含旧一代的全部挂载元素；某个控件当时禁用、本帧重新启用时仍可接任。
    fn element_order(&self, key: TreeSlot) -> Vec<usize> {
        let mut order = Vec::new();
        if let Some(tree) = self.tree(key) {
            collect_elements(self, &tree.nodes, &mut order);
        }
        order
    }

    fn element_is_mounted(&self, element: usize) -> bool {
        self.tree_for_element(element).is_some()
    }

    /// 元素索引是否仍代表同一个已挂载的 NodeId。
    ///
    /// 结算可能卸载触发事件的元素并在同一轮刷新中复用它的槽位；只检查
    /// “仍挂载”会把旧元素的本地状态读到新占用者身上。
    fn element_is_current(&self, element: usize, node: NodeId) -> bool {
        self.elements
            .get(element)
            .is_some_and(|held| held.id == node)
            && self.element_is_mounted(element)
    }

    /// 旧焦点不在新的可聚焦集合时，下一次结算才产生接任目标。
    ///
    /// 只在旧一代的挂载顺序里选：同 tag 的下一控件、同 tag 的上一控件，
    /// 再退到任意下一控件、任意上一控件；本帧新挂载的控件不会因返场抢焦点，
    /// 当时禁用、本帧重新启用的旧控件仍然可以接任。
    fn focus_settlement(&mut self, key: TreeSlot) -> Option<FocusSettlement> {
        let (old, old_id) = self.focused_record(key)?;
        let after = self.focus_order(key);
        // 同一个身份仍在新的可聚焦集合里才是有效焦点；槽位复用不算。
        if after.contains(&old) && self.element_is_current(old, old_id) {
            return None;
        }
        let (before, tag) = {
            let tree = self.tree_mut(key)?;
            (
                tree.settle_before.take().unwrap_or_default(),
                tree.focused_tag,
            )
        };
        let target = focus_replacement(self, &before, &after, old, old_id, tag);
        Some(FocusSettlement {
            old,
            // 只有仍在同一槽位上的原身份才接收 blur；复用槽位不是旧控件。
            blur_old: self.element_is_current(old, old_id),
            target,
        })
    }

    fn take_element_event(&mut self, element: usize, kind: EventKind) -> Option<(usize, Event)> {
        let event = self.element_events(element).iter().copied().find(|id| {
            self.events
                .get(*id)
                .and_then(Option::as_ref)
                .is_some_and(|event| event_kind(event) == kind)
        })?;
        Some((event, self.events.get_mut(event)?.take()?))
    }
}

pub enum MountedNode {
    Text(u32),
    Element(usize),
    Component(usize),
    Show(u32),
    For(u32),
}

pub struct MountedElement {
    id: NodeId,
    children: Vec<MountedNode>,
}

struct MountedInlineStyle {
    property: zenui_style::Property,
    binding: BindingRef,
}

pub struct MountedAttr {
    name: &'static str,
    binding: BindingRef,
}

/// 已提交属性值的比较用投影；值本身只在 `BindingSlot.current`。
#[derive(Clone, PartialEq, Eq)]
enum AttrCurrent {
    Text(String),
    Bool(bool),
}

/// 一个属性绑定的求值计划；已提交值只用于比较，写回仍以槽位为唯一权威。
struct AttrPlan {
    name: &'static str,
    binding: BindingRef,
    source: ReadSlot,
    value_type: BindingType,
    committed: Option<AttrCurrent>,
}

impl AttrPlan {
    fn describe(table: &BindingTable, name: &'static str, binding: BindingRef) -> Self {
        let source = table
            .read_slot(binding)
            .expect("a mounted attribute binding is live");
        let value_type = table
            .kind(binding)
            .expect("a mounted attribute binding has a value type");
        let committed = match value_type {
            BindingType::Text => table
                .text_current(binding)
                .map(|value| AttrCurrent::Text(value.to_owned())),
            BindingType::Bool => table.bool_current(binding).map(AttrCurrent::Bool),
            _ => unreachable!("an attribute binding is text or bool"),
        };
        Self {
            name,
            binding,
            source,
            value_type,
            committed,
        }
    }

    /// 静态/once 槽返回 `None`：值已在挂载时提交，永不重算。
    fn evaluate(&self) -> Option<ReadValue<AttrCurrent>> {
        if self.source.is_static() {
            return None;
        }
        Some(match self.value_type {
            BindingType::Text => match self.source.evaluate::<String>() {
                ReadValue::Value(value) => ReadValue::Value(AttrCurrent::Text(value)),
                ReadValue::Fault(fault) => ReadValue::Fault(fault),
            },
            BindingType::Bool => match self.source.evaluate::<bool>() {
                ReadValue::Value(value) => ReadValue::Value(AttrCurrent::Bool(value)),
                ReadValue::Fault(fault) => ReadValue::Fault(fault),
            },
            _ => unreachable!("an attribute binding is text or bool"),
        })
    }

    fn mark_fault(&self, state: &mut State, tree: TreeKey, fault: ReadFault) {
        match self.value_type {
            BindingType::Text => {
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<String>(self.binding)
                {
                    slot.fault = Some(fault);
                }
            }
            BindingType::Bool => {
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<bool>(self.binding)
                {
                    slot.fault = Some(fault);
                }
            }
            _ => unreachable!("an attribute binding is text or bool"),
        }
    }

    /// 写回求值结果；返回可见值是否变化。失败从不走到这里。
    fn commit_value(
        &self,
        state: &mut State,
        tree: TreeKey,
        node: NodeRef,
        next: AttrCurrent,
    ) -> bool {
        let part = BindingPart::Attr(self.name);
        match (self.committed.clone(), next) {
            (Some(AttrCurrent::Text(old)), AttrCurrent::Text(value)) => {
                let changed = old != value;
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<String>(self.binding)
                {
                    slot.fault = None;
                    if changed {
                        slot.current = Some(value.clone());
                    }
                }
                if changed {
                    state.record_binding_patch(tree, node, part, Some(old), Some(value), None);
                }
                changed
            }
            (None, AttrCurrent::Text(value)) => {
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<String>(self.binding)
                {
                    slot.fault = None;
                    slot.current = Some(value.clone());
                }
                state.record_binding_patch::<String>(tree, node, part, None, Some(value), None);
                true
            }
            (Some(AttrCurrent::Bool(old)), AttrCurrent::Bool(value)) => {
                let changed = old != value;
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<bool>(self.binding)
                {
                    slot.fault = None;
                    if changed {
                        slot.current = Some(value);
                    }
                }
                if changed {
                    state.record_binding_patch(tree, node, part, Some(old), Some(value), None);
                }
                changed
            }
            (None, AttrCurrent::Bool(value)) => {
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<bool>(self.binding)
                {
                    slot.fault = None;
                    slot.current = Some(value);
                }
                state.record_binding_patch::<bool>(tree, node, part, None, Some(value), None);
                true
            }
            _ => unreachable!("an attribute binding keeps one value type"),
        }
    }
}

/// 一条 inline style 绑定的求值计划。
struct StylePlan {
    property: Property,
    binding: BindingRef,
    source: ReadSlot,
    value_type: BindingType,
    committed: Option<StyleValue>,
}

impl StylePlan {
    fn describe(table: &BindingTable, property: Property, binding: BindingRef) -> Self {
        let source = table
            .read_slot(binding)
            .expect("a mounted style binding is live");
        let value_type = table
            .kind(binding)
            .expect("a mounted style binding has a value type");
        let committed = table.inline_style(binding);
        Self {
            property,
            binding,
            source,
            value_type,
            committed,
        }
    }

    fn evaluate(&self) -> Option<ReadValue<StyleValue>> {
        if self.source.is_static() {
            return None;
        }
        Some(match self.value_type {
            BindingType::Color => match self.source.evaluate::<Color>() {
                ReadValue::Value(value) => ReadValue::Value(StyleValue::Color(value)),
                ReadValue::Fault(fault) => ReadValue::Fault(fault),
            },
            BindingType::Length => match self.source.evaluate::<Length>() {
                ReadValue::Value(value) => ReadValue::Value(StyleValue::Length(value)),
                ReadValue::Fault(fault) => ReadValue::Fault(fault),
            },
            BindingType::Opacity => match self.source.evaluate::<Opacity>() {
                ReadValue::Value(value) => ReadValue::Value(StyleValue::Opacity(value.value())),
                ReadValue::Fault(fault) => ReadValue::Fault(fault),
            },
            _ => unreachable!("a style binding is color, length or opacity"),
        })
    }

    fn mark_fault(&self, state: &mut State, tree: TreeKey, fault: ReadFault) {
        match self.value_type {
            BindingType::Color => {
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<Color>(self.binding)
                {
                    slot.fault = Some(fault);
                }
            }
            BindingType::Length => {
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<Length>(self.binding)
                {
                    slot.fault = Some(fault);
                }
            }
            BindingType::Opacity => {
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<Opacity>(self.binding)
                {
                    slot.fault = Some(fault);
                }
            }
            _ => unreachable!("a style binding is color, length or opacity"),
        }
    }

    /// 写回求值结果；返回可见样式是否变化。
    fn commit_value(
        &self,
        state: &mut State,
        tree: TreeKey,
        node: NodeRef,
        next: StyleValue,
    ) -> bool {
        let part = BindingPart::Style(self.property);
        match next {
            StyleValue::Color(value) => {
                let old = match self.committed {
                    Some(StyleValue::Color(old)) => Some(old),
                    _ => None,
                };
                let changed = old != Some(value);
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<Color>(self.binding)
                {
                    slot.fault = None;
                    slot.current = Some(value);
                }
                if changed {
                    state.record_binding_patch(tree, node, part, old, Some(value), None);
                }
                changed
            }
            StyleValue::Length(value) => {
                let old = match self.committed {
                    Some(StyleValue::Length(old)) => Some(old),
                    _ => None,
                };
                let changed = old != Some(value);
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<Length>(self.binding)
                {
                    slot.fault = None;
                    slot.current = Some(value);
                }
                if changed {
                    state.record_binding_patch(tree, node, part, old, Some(value), None);
                }
                changed
            }
            StyleValue::Opacity(value) => {
                let old = match self.committed {
                    Some(StyleValue::Opacity(old)) => Some(old),
                    _ => None,
                };
                let changed = old != Some(value);
                if let Some(slot) = state
                    .nodes
                    .binding_table_mut(tree)
                    .slot_mut::<Opacity>(self.binding)
                {
                    slot.fault = None;
                    slot.current = Some(Opacity::percent(value));
                }
                if changed {
                    state.record_binding_patch(
                        tree,
                        node,
                        part,
                        old.map(Opacity::percent),
                        Some(Opacity::percent(value)),
                        None,
                    );
                }
                changed
            }
            _ => unreachable!("a style binding keeps one value type"),
        }
    }
}

enum LocalState {
    None,
    /// Box 让每个元素槽位保持小尺寸，只有文本输入承担编辑器状态的分配。
    TextInput(Box<TextEditing>),
    Checkbox {
        checked: bool,
    },
}

impl LocalState {
    fn is_composing(&self) -> bool {
        matches!(self, Self::TextInput(editor) if editor.is_composing())
    }
}

/// 一个已挂载文本输入的本地编辑状态。
///
/// `value` 是编辑器当前文本：本地编辑先写这里，模型结算或外部替换再更新它。
/// 渲染与辅助功能读取的是这个值，因此模型滞后时不会把刚输入的文字回滚。
struct TextEditing {
    value: String,
    caret: usize,
    /// 选择的活动端（焦点）；`caret` 与它相同表示折叠。
    anchor: usize,
    selection: Option<(usize, usize)>,
    composition: Option<Composition>,
    /// 这个输入自己的撤销/重做历史；随元素卸载释放。
    history: TextHistory,
    lineage: EditLineage,
}

impl TextEditing {
    fn new(origin: u64) -> Self {
        Self {
            value: String::new(),
            caret: 0,
            anchor: 0,
            selection: None,
            composition: None,
            history: TextHistory::default(),
            lineage: EditLineage::new(origin),
        }
    }

    fn is_composing(&self) -> bool {
        self.composition.is_some()
    }

    /// 记一次本地派发并把编辑器文本推进到派发值；处理器随后运行。
    ///
    /// `attempt` 是派发快照里的值绑定写入代数，`turn` 是派发所在 turn 的
    /// epoch。两者一起界定结算窗口：只有同一 turn 的值阶段可以把代数差异
    /// 当作处理器写入。
    fn dispatch(&mut self, value: &str, attempt: Option<u64>, turn: u64) -> TextTrace {
        self.adopt(value);
        let lineage = &mut self.lineage;
        lineage.revision = lineage.revision.wrapping_add(1);
        lineage.in_flight.push_back(DispatchedEdit {
            revision: lineage.revision,
            digest: text_digest(value),
        });
        while lineage.in_flight.len() > TEXT_IN_FLIGHT {
            lineage.in_flight.pop_front();
        }
        lineage.pending_turn = Some(PendingTurn { turn, attempt });
        TextTrace::LocalEdit {
            origin: lineage.origin,
            revision: lineage.revision,
        }
    }

    /// 归约刷新看到的已提交值；返回需要写入 trace 的分类事件。
    ///
    /// 模型是值的权威，但模型可能滞后于本地编辑。分类依据是编辑谱系而不是
    /// 单纯的“值变了”：同一 turn 内处理器写过的绑定按结算处理（包括归一化、
    /// 截断或写回原值）；晚到的旧 revision 结算被忽略；其余变化是外部替换。
    /// 命令失败后保留的 turn 身份不能跨 turn 结算：之后 turn 的删除是投递
    /// 滞后，本地文本保留到卸载。
    fn observe(&mut self, committed: &str, epoch: Option<u64>, turn: u64) -> Option<TextTrace> {
        let origin = self.lineage.origin;
        if self.lineage.observed.is_none() {
            // 挂载后的第一次刷新：以绑定值初始化编辑器，没有可分类的编辑。
            self.adopt(committed);
            self.lineage.observed = Some(committed.to_owned());
            return None;
        }
        let observed_changed = self.lineage.observed.as_deref() != Some(committed);
        // 只有派发所在 turn 的值阶段消费 turn 身份；其它 turn 的刷新保留它，
        // 因而代数差异不会把之后 turn 的删除误判成同一命令内的处理器写入。
        let same_turn = self
            .lineage
            .pending_turn
            .filter(|pending| pending.turn == turn);
        if same_turn.is_some() {
            self.lineage.pending_turn = None;
        }
        // 只有高于结算水位的派发才是当前编辑；更早的记录只用于辨认晚到值。
        let pending = self
            .lineage
            .in_flight
            .back()
            .filter(|edit| edit.revision > self.lineage.settled)
            .map(|edit| edit.revision);
        let digest = text_digest(committed);
        let stale = self
            .lineage
            .in_flight
            .iter()
            .rev()
            .find(|edit| Some(edit.revision) != pending && edit.digest == digest)
            .map(|edit| edit.revision);
        let event = match pending {
            None => {
                if self.value == committed {
                    None
                } else if let Some(stale) = stale {
                    // 已结算 revision 的晚到或重复值：本地文本与历史保持不变。
                    Some(TextTrace::StaleSettlement {
                        origin,
                        current: self.lineage.revision,
                        stale,
                    })
                } else {
                    Some(self.external_reset(committed))
                }
            }
            Some(revision) => {
                let matched = self
                    .lineage
                    .in_flight
                    .back()
                    .is_some_and(|edit| edit.revision == revision && edit.digest == digest);
                if matched {
                    let normalized = self.settle_committed(committed, revision);
                    Some(TextTrace::Settlement {
                        origin,
                        revision,
                        normalized,
                    })
                } else if let Some(stale) = stale {
                    // 旧 revision 的结算晚到：保留最新本地文本与历史。
                    Some(TextTrace::StaleSettlement {
                        origin,
                        current: revision,
                        stale,
                    })
                } else if let Some(pending) = same_turn {
                    let written = match (pending.attempt, epoch) {
                        (None, _) | (Some(_), None) => true,
                        (Some(base), Some(current)) => base != current,
                    };
                    // 同一 turn 的刷新：处理器已经处理过这次编辑，写入值
                    // 即使等于旧值或被归一化，也仍是这次编辑的结算。
                    if written || observed_changed {
                        let normalized = self.settle_committed(committed, revision);
                        Some(TextTrace::Settlement {
                            origin,
                            revision,
                            normalized,
                        })
                    } else {
                        None
                    }
                } else if !observed_changed {
                    // 模型仍停在编辑前的值：处理器把写入推迟到了之后的命令。
                    None
                } else {
                    Some(self.external_reset(committed))
                }
            }
        };
        self.note_observed(committed);
        event
    }

    /// 结算当前派发：采用提交值、夹取偏移并推进结算水位。
    fn settle_committed(&mut self, committed: &str, revision: u64) -> bool {
        let normalized = self.value != committed;
        self.settle_value(committed);
        self.lineage.settled = self.lineage.settled.max(revision);
        self.lineage.in_flight.pop_back();
        self.lineage.pending_turn = None;
        normalized
    }

    /// 外部替换：丢弃在途派发、清空历史、采用模型值并确定 selection 结果。
    ///
    /// 组合中到达的替换取消组合：preedit 被丢弃且不派发 `on:input`，caret
    /// 落到新值末尾。非组合替换按下述规则夹取：空值归零并清空选择；非空值
    /// 夹取 caret/anchor，完整落在新值内的 selection 保留，越界的收拢到末尾。
    fn external_reset(&mut self, committed: &str) -> TextTrace {
        let origin = self.lineage.origin;
        let revision = self.lineage.revision;
        self.history.clear();
        self.lineage.in_flight.clear();
        self.lineage.pending_turn = None;
        self.lineage.settled = self.lineage.revision;
        self.adopt(committed);
        let length = self.value.chars().count();
        if self.composition.take().is_some() {
            self.caret = length;
            self.anchor = length;
            self.selection = None;
            return TextTrace::CompositionCancelledByReset { origin, revision };
        }
        if length == 0 {
            self.caret = 0;
            self.anchor = 0;
            self.selection = None;
        } else if self.selection.is_some_and(|(_, end)| end > length) {
            self.caret = length;
            self.anchor = length;
            self.selection = None;
        } else {
            self.caret = self.caret.min(length);
            self.anchor = self.anchor.min(length);
        }
        TextTrace::ExternalReset { origin, revision }
    }

    /// handler 拒绝一次 undo/redo 后恢复派发前的本地快照。
    ///
    /// 不能只丢弃谱系记录：本地文本若停在拒绝的目标值，flush 会把它当成
    /// 外部替换并清空历史；恢复后模型值与本地值一致，历史与 caret 保留。
    fn restore_dispatch(&mut self, snapshot: &TextSnapshot) {
        self.adopt(&snapshot.value);
        self.caret = snapshot.caret;
        self.anchor = snapshot.anchor;
        self.selection = snapshot.selection;
        self.clamp_offsets();
    }

    /// 采用模型值并把 caret/anchor/selection 夹回文本范围。
    fn settle_value(&mut self, value: &str) {
        self.adopt(value);
        self.clamp_offsets();
    }

    fn adopt(&mut self, value: &str) {
        if self.value != value {
            self.value.clear();
            self.value.push_str(value);
        }
    }

    fn note_observed(&mut self, committed: &str) {
        if self.lineage.observed.as_deref() != Some(committed) {
            self.lineage.observed = Some(committed.to_owned());
        }
    }

    fn clamp_offsets(&mut self) {
        let length = self.value.chars().count();
        self.caret = self.caret.min(length);
        self.anchor = self.anchor.min(length);
        if let Some((start, end)) = self.selection {
            self.selection = Some(text_edit::normalized_range(start, end, length));
        }
    }

    /// 元素卸载时释放编辑器文本、历史与谱系观察值。
    fn reset(&mut self) {
        self.value = String::new();
        self.history.clear();
        self.lineage.discard_pending();
        self.lineage.observed = None;
    }
}

/// 一个文本输入的编辑谱系。
///
/// `origin` 取本次挂载的 Node ID generation：重挂载必然得到新的 origin，
/// 旧挂载的派发也只可能落在旧 Node ID 上。`revision` 只随本地编辑推进，
/// `in_flight` 保留尚未结算的派发摘要，使模型滞后时刷新不会回滚本地文本。
struct EditLineage {
    origin: u64,
    revision: u64,
    /// 已结算的最高 revision。更早的派发即使仍在 `in_flight` 里保留摘要供
    /// 晚到结算匹配，也不再是“当前编辑”，不能被当作待结算的目标。
    settled: u64,
    /// 按 revision 递增的未结算派发；容量有界，更早的记录用于识别晚到的结算。
    in_flight: VecDeque<DispatchedEdit>,
    /// 最近一次刷新看到的已提交值；`None` 表示还未绑定初值。
    observed: Option<String>,
    /// 待结算派发所属的 turn 与派发快照里的值绑定写入代数；派发被结算、
    /// 放弃或整体替换时清空。命令失败本身不清空它，之后 turn 的删除因此
    /// 按投递滞后处理，而不是结算掉本地文本。
    pending_turn: Option<PendingTurn>,
}

/// 一次待结算派发的结算窗口：turn 身份与派发时的值绑定写入代数。
///
/// `attempt` 为 `None` 表示值绑定不可写（静态值或缺失），此时任何提交值
/// 都按已结算处理。只有派发所在 turn 的值阶段能消费这个窗口：跨 turn 的
/// 代数差异不是处理器对这次编辑的写入。
#[derive(Clone, Copy)]
struct PendingTurn {
    turn: u64,
    attempt: Option<u64>,
}

impl EditLineage {
    fn new(origin: u64) -> Self {
        Self {
            origin,
            revision: 0,
            settled: 0,
            in_flight: VecDeque::new(),
            observed: None,
            pending_turn: None,
        }
    }

    /// 丢弃在途派发与结算窗口；外部整体替换或卸载使用。
    fn discard_pending(&mut self) {
        self.in_flight.clear();
        self.pending_turn = None;
    }

    /// 处理器 panic：这次编辑不再等待结算。
    ///
    /// 命令错误不放弃派发；只有本地帧已经回滚的入口（组合提交在发布之前
    /// 失败）在回滚时一并放弃。
    fn abort_dispatch(&mut self) {
        self.pending_turn = None;
        self.in_flight.pop_back();
    }
}

/// 一次已派发、尚未被模型结算的本地编辑。
struct DispatchedEdit {
    revision: u64,
    /// 派发值的摘要。保留摘要而不是整段文本，让证据窗口覆盖更多编辑；
    /// 模型值是普通 `String`，识别晚到结算只需要相等性。
    digest: u64,
}

/// 编辑值的稳定摘要；同一进程内的相等比较足够，不用于持久化或跨进程。
fn text_digest(value: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// 文本编辑谱系归约的有界内部记录；测试据此刻画分类顺序，不属于公开 API。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextTrace {
    /// 一次本地编辑派发。
    LocalEdit { origin: u64, revision: u64 },
    /// 当前编辑被模型结算；`normalized` 表示提交值不同于派发值。
    Settlement {
        origin: u64,
        revision: u64,
        normalized: bool,
    },
    /// 旧编辑的结算晚到，被忽略。
    StaleSettlement {
        origin: u64,
        current: u64,
        stale: u64,
    },
    /// 非本地编辑产生的值；编辑器采用它并清空历史。
    ExternalReset { origin: u64, revision: u64 },
    /// 外部替换在组合中到达：preedit 被丢弃，编辑器采用新值。
    CompositionCancelledByReset { origin: u64, revision: u64 },
    /// 文本输入挂载建立新的编辑 origin；初次挂载同样计入。
    Remount { origin: u64 },
}

/// preedit 只存在于编辑器本地；`base_*` 记录组合开始时的已提交状态，取消时恢复。
#[derive(Clone)]
struct Composition {
    base_caret: usize,
    base_anchor: usize,
    base_selection: Option<(usize, usize)>,
    preedit: String,
}

impl Composition {
    /// 组合替换的字符区间；没有范围选择时折叠在组合开始的 caret。
    fn base_range(&self) -> (usize, usize) {
        match self.base_selection {
            Some((start, end)) => (start.min(end), start.max(end)),
            None => (self.base_caret, self.base_caret),
        }
    }
}

/// 一次可撤销编辑前后的完整本地状态；`value` 是编辑器当时的文本，
/// 在模型滞后时可能还未被结算。
#[derive(Clone, PartialEq, Eq, Debug)]
struct TextSnapshot {
    value: String,
    caret: usize,
    anchor: usize,
    selection: Option<(usize, usize)>,
}

/// 文本输入在某一刻的完整帧：值、caret/anchor/selection 与 preedit。
///
/// `TextSnapshot` 描述可撤销编辑并只保存折叠后的选择；这里直接读取编辑器
/// 的组合状态，用来比较 turn 前后已提交的呈现是否真的不同。整体替换会把
/// caret 移到末尾，等值替换也可能移动 caret，只比较文本会漏掉这些提交。
#[derive(Clone, PartialEq, Eq, Debug)]
struct TextFrame {
    value: String,
    caret: usize,
    anchor: usize,
    selection: Option<(usize, usize)>,
    preedit: Option<String>,
}

impl TextFrame {
    fn of(editor: &TextEditing) -> Self {
        Self {
            value: editor.value.clone(),
            caret: editor.caret,
            anchor: editor.anchor,
            // 折叠选择的 `None` 与 `Some((c, c))` 是同一位置；比较前统一。
            selection: editor.selection.filter(|(start, end)| start != end),
            preedit: editor
                .composition
                .as_ref()
                .map(|composition| composition.preedit.clone()),
        }
    }
}

/// 当前仍挂载的输入帧；槽位已卸载或复用时不读取旧本地状态。
fn text_frame(state: &State, node: NodeId, element: usize) -> Option<TextFrame> {
    if !state.element_is_current(element, node) {
        return None;
    }
    match state.element_local(element) {
        LocalState::TextInput(editor) => Some(TextFrame::of(editor)),
        LocalState::Checkbox { .. } | LocalState::None => None,
    }
}

/// 一次本地改动之前的树级脏标记；与本地帧一起回滚。
///
/// 恢复本地帧（焦点、caret、文本、组合）表示这次改动从未发布：留下的脏
/// 标记会让下一次 `finish_turn` 提交一棵与 turn 前相同的树。已提交影子
/// 相同使这次提交不再谎报 `changed`，但 revision 仍会推进、影子仍会重建，
/// 宿主会被要求做一次多余的场景构建；等值提交同样必须避免。只记录树级
/// 标记；`dispatch_text_edit` 同时标脏的值节点保留——同一 turn 的 handler
/// 写入也落在那里，必须留给值阶段对账，而等值对账本身不会提交。
#[derive(Clone, Copy)]
struct TreeDirtyBaseline {
    tree: Option<TreeSlot>,
    was_dirty: bool,
}

impl State {
    /// 记录元素所属树当前的脏标记；元素没有树时为空基线。
    fn tree_dirty_baseline(&self, element: usize) -> TreeDirtyBaseline {
        let tree = self.tree_for_element(element);
        TreeDirtyBaseline {
            tree,
            was_dirty: tree.is_some_and(|tree| self.dirty_trees.contains(&tree)),
        }
    }

    /// 按树槽位记录脏标记；焦点移动的基线在 set_focused_in 之前取。
    fn tree_dirty_baseline_for(&self, tree: TreeSlot) -> TreeDirtyBaseline {
        TreeDirtyBaseline {
            tree: Some(tree),
            was_dirty: self.dirty_trees.contains(&tree),
        }
    }

    /// 把树级脏标记恢复到本地改动之前；调用方必须已经恢复了本地帧。
    fn restore_tree_dirty(&mut self, baseline: TreeDirtyBaseline) {
        let Some(tree) = baseline.tree else {
            return;
        };
        if baseline.was_dirty {
            self.dirty_trees.insert(tree);
        } else {
            self.dirty_trees.remove(&tree);
        }
    }
}

/// 组合终态派发前的本地帧：值、caret/anchor/selection 与整个组合状态。
///
/// `TextFrame` 只保存 preedit 文本；恢复未发布的组合还需要 `base_*`，取消
/// 或下一次提交才能回到同一个组合区间。
struct CompositionBaseline {
    value: String,
    caret: usize,
    anchor: usize,
    selection: Option<(usize, usize)>,
    composition: Composition,
    dirty: TreeDirtyBaseline,
}

/// 读取仍挂载输入的组合帧；目标已卸载或没有组合时返回 `None`。
fn composition_baseline(
    state: &State,
    node: NodeId,
    element: usize,
) -> Option<CompositionBaseline> {
    if !state.element_is_current(element, node) {
        return None;
    }
    let LocalState::TextInput(editor) = state.element_local(element) else {
        return None;
    };
    Some(CompositionBaseline {
        value: editor.value.clone(),
        caret: editor.caret,
        anchor: editor.anchor,
        selection: editor.selection,
        composition: editor.composition.clone()?,
        // 基线在 commit_composition 派发任何编辑之前取：恢复时把
        // `dispatch_text_edit` 标脏的树一起还原。
        dirty: state.tree_dirty_baseline(element),
    })
}

/// 收尾没有提交时把未发布的组合终态恢复到 turn 前。
///
/// `commit_composition` 在派发处理器之前就取走了 preedit；刷新之前失败的
/// 收尾不会运行值阶段，保留移除后的本地帧会让下一次 turn 的基线（preedit
/// 与 caret）说谎。只作用于同一个仍挂载的输入。
fn restore_composition_baseline(
    state: &mut State,
    node: NodeId,
    element: usize,
    baseline: &CompositionBaseline,
) {
    if !state.element_is_current(element, node) {
        return;
    }
    if let LocalState::TextInput(editor) = state.element_local_mut(element) {
        editor.restore_dispatch(&TextSnapshot {
            value: baseline.value.clone(),
            caret: baseline.caret,
            anchor: baseline.anchor,
            selection: baseline.selection,
        });
        editor.composition = Some(baseline.composition.clone());
    }
    state.restore_tree_dirty(baseline.dirty);
}

/// 收尾没有提交时，把未发布的本地编辑恢复到 turn 前的帧。
///
/// 失败的刷新没有运行值阶段，受控绑定也不会重新对齐；保留未结算的本地
/// 值会让下一次 turn 的基线（值、caret）说谎。只作用于同一个仍挂载的输入。
/// 本地帧恢复后树与 turn 前相同，`dirty` 一并回滚，下一次 `finish_turn`
/// 不会提交这棵等值的树。
fn restore_text_frame(
    state: &mut State,
    node: NodeId,
    element: usize,
    snapshot: &TextSnapshot,
    dirty: TreeDirtyBaseline,
) {
    if !state.element_is_current(element, node) {
        return;
    }
    if let LocalState::TextInput(editor) = state.element_local_mut(element) {
        editor.restore_dispatch(snapshot);
    }
    state.restore_tree_dirty(dirty);
}

/// caret/selection 默认之前的本地位置。
#[derive(Clone, Copy)]
struct CaretBaseline {
    node: NodeId,
    element: usize,
    caret: usize,
    anchor: usize,
    selection: Option<(usize, usize)>,
    dirty: TreeDirtyBaseline,
}

/// 收尾没有提交时把 caret 默认的本地移动恢复到默认之前。
///
/// 未发布的 caret 移动只存在于本地状态；留在那里会让下一次 turn 的
/// 基线说谎，回到已提交位置的往返会被当成一次新的呈现变化与显露。
/// 与文本/组合恢复一样先按 NodeId 校验槽位仍属于原元素，再把默认动作
/// 标脏的树恢复到默认之前。
fn restore_caret_frame(state: &mut State, baseline: &CaretBaseline) {
    if !state.element_is_current(baseline.element, baseline.node) {
        return;
    }
    if let LocalState::TextInput(editor) = state.element_local_mut(baseline.element) {
        editor.caret = baseline.caret;
        editor.anchor = baseline.anchor;
        editor.selection = baseline.selection;
        editor.clamp_offsets();
    }
    state.restore_tree_dirty(baseline.dirty);
}

/// 文本输入是否有只读的 `value` 绑定。
///
/// panic 回滚时受控输入由绑定还原（本地临时文本随收尾丢弃），未绑定输入
/// 没有模型可回滚，已提交的输入文本必须保留。`value={once(...)}` 也在
/// 文本绑定表里，算这里的有值绑定：panic 回滚恢复 turn 前帧，随后的收尾
/// 把编辑器对齐到 `once` 的字面值，已输入但未提交的文本会被替换成字面值。
fn text_input_has_value_binding(state: &State, element: usize) -> bool {
    let Some(table) = state.element_binding_table(element) else {
        return false;
    };
    state
        .element_attrs(element)
        .iter()
        .any(|attr| attr.name == "value" && table.is_text(attr.binding))
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct TextEntry {
    before: TextSnapshot,
    after: TextSnapshot,
}

impl TextEntry {
    fn bytes(&self) -> usize {
        self.before.value.len() + self.after.value.len()
    }
}

/// 一次已提交编辑是否属于可合并的连续输入。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum EditKind {
    /// 单字符插入；相邻同类插入可以合并为一个撤销步。
    Typing(char),
    /// 多字符插入、整体替换、删除或组合提交；结束当前输入 run。
    Boundary,
}

/// 当前打开的连续输入 run；空白附在前一个词上，下一个非空白字符开启新步。
#[derive(Clone, Copy, Debug)]
struct InsertRun {
    scalars: usize,
    last: char,
}

const HISTORY_ENTRIES: usize = 100;
const HISTORY_BYTES: usize = 256 * 1024;

/// 每个文本输入保留的未结算派发摘要数；更早的晚到结算按外部替换处理。
const TEXT_IN_FLIGHT: usize = 256;

/// 编辑谱系 trace 的事件上限；测试只依赖最近一次序列。
const TEXT_TRACE_EVENTS: usize = 64;
/// 一个连续输入 run 最多合并的单字符数；到界后下一次插入开启新步。
const INSERT_RUN_SCALARS: usize = 64;

/// 每个文本输入自己的有界编辑历史。
///
/// 历史只保存已提交值的快照；撤销和重做都通过一次 `on:input` 写回模型，因此
/// 应用始终是值的权威。结算与外部替换的区分在 [`EditLineage`]；这里只保存
/// 撤销/重做栈和连续输入 run。
#[derive(Default)]
struct TextHistory {
    undo: VecDeque<TextEntry>,
    redo: VecDeque<TextEntry>,
    undo_bytes: usize,
    redo_bytes: usize,
    run: Option<InsertRun>,
}

impl TextHistory {
    fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.undo_bytes = 0;
        self.redo_bytes = 0;
        self.run = None;
    }

    /// 结束当前连续输入；下一次单字符插入开启新的撤销步。
    fn break_run(&mut self) {
        self.run = None;
    }

    /// 记录一次已提交编辑；提交前后值相同则不记录，也不清空 redo。
    ///
    /// 相邻单字符插入在同一个 run 内合并：保留最早的 `before`，只推进
    /// `after`。空白并入前一个 run，下一个非空白字符、其它编辑种类、
    /// 移动、焦点变化或撤销/重做都会结束 run。
    fn record(&mut self, before: TextSnapshot, after: TextSnapshot, kind: EditKind) {
        if before.value == after.value {
            return;
        }
        self.redo.clear();
        self.redo_bytes = 0;
        let EditKind::Typing(scalar) = kind else {
            self.run = None;
            self.push_undo(TextEntry { before, after });
            return;
        };
        if self.can_extend_run(scalar, &before) {
            let entry = self.undo.back_mut().expect("an open run has an entry");
            self.undo_bytes = self.undo_bytes.saturating_sub(entry.bytes());
            entry.after = after;
            self.undo_bytes += entry.bytes();
            let run = self.run.as_mut().expect("an open run has state");
            run.scalars += 1;
            run.last = scalar;
            trim_history(&mut self.undo, &mut self.undo_bytes);
            if self.undo.is_empty() {
                self.run = None;
            }
            return;
        }
        self.run = Some(InsertRun {
            scalars: 1,
            last: scalar,
        });
        self.push_undo(TextEntry { before, after });
    }

    fn can_extend_run(&self, scalar: char, before: &TextSnapshot) -> bool {
        let Some(run) = self.run else {
            return false;
        };
        if run.scalars >= INSERT_RUN_SCALARS {
            return false;
        }
        // 空白附在前一个词上；下一个词的首字符开启新步。
        if run.last.is_whitespace() && !scalar.is_whitespace() {
            return false;
        }
        // run 必须仍指向栈顶，且这次插入紧接在它记录的状态之后。
        self.undo.back().is_some_and(|entry| entry.after == *before)
    }

    fn push_undo(&mut self, entry: TextEntry) {
        self.undo_bytes += entry.bytes();
        self.undo.push_back(entry);
        trim_history(&mut self.undo, &mut self.undo_bytes);
    }

    fn push_redo(&mut self, entry: TextEntry) {
        self.redo_bytes += entry.bytes();
        self.redo.push_back(entry);
        trim_history(&mut self.redo, &mut self.redo_bytes);
    }

    /// 取走 undo 栈顶，并同步扣减它占用的字节预算。
    fn pop_undo(&mut self) -> Option<TextEntry> {
        let entry = self.undo.pop_back()?;
        self.undo_bytes = self.undo_bytes.saturating_sub(entry.bytes());
        if self.undo.is_empty() {
            self.undo_bytes = 0;
        }
        Some(entry)
    }

    /// 取走 redo 栈顶，并同步扣减它占用的字节预算。
    fn pop_redo(&mut self) -> Option<TextEntry> {
        let entry = self.redo.pop_back()?;
        self.redo_bytes = self.redo_bytes.saturating_sub(entry.bytes());
        if self.redo.is_empty() {
            self.redo_bytes = 0;
        }
        Some(entry)
    }
}

/// 淘汰最旧条目，直到条目数与快照文本字节数都回到上限内。
fn trim_history(stack: &mut VecDeque<TextEntry>, bytes: &mut usize) {
    while stack.len() > HISTORY_ENTRIES || (*bytes > HISTORY_BYTES && !stack.is_empty()) {
        if let Some(entry) = stack.pop_front() {
            *bytes -= entry.bytes();
        }
    }
}

fn text_snapshot(local: &LocalState) -> Option<TextSnapshot> {
    let LocalState::TextInput(editor) = local else {
        return None;
    };
    Some(TextSnapshot {
        value: editor.value.clone(),
        caret: editor.caret,
        anchor: editor.anchor,
        selection: editor.selection,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HistoryDirection {
    Undo,
    Redo,
}

enum LocalUpdate {
    Input(String),
    Change(bool),
}

pub struct MountedComponent {
    owner: u32,
    children: Vec<MountedNode>,
}

struct ShowData {
    owner: u32,
    node: NodeRef,
    when: BindingRef,
    then: ChildrenFactory,
    fallback: Option<ChildrenFactory>,
    active: Option<MountedBranch>,
    /// 最近一次求值 `when` 的刷新轮次；同一轮不重复求值。
    structure_round: u64,
    /// 活动分支的值最近被预刷新的轮次；同一轮不再做一次值遍历。
    values_round: u64,
}

pub struct MountedBranch {
    which: bool,
    owner: u32,
    children: Vec<MountedNode>,
}

/// 已挂载 For 的行集来源：绑定槽，或跟随 Store 投影。
pub(crate) enum MountedForRows {
    Read(BindingRef),
    Projection(FilterId),
}

struct ForData {
    owner: u32,
    node: NodeRef,
    /// 行数据来源 Store；用于行集归属校验。
    store: StoreId,
    rows: MountedForRows,
    /// 唯一持有 `R`/`K` 的驱动；键映射、快照与行 factory 都经它。
    driver: Rc<dyn ForDriver>,
    /// 窗口化 For 的统一行高；`None` 挂载全部行（ADR-0010）。
    row_height: Option<Length>,
    /// 未窗口化行数超过阈值时只报告一次。
    non_windowed_warned: bool,
    /// 跨快照稳定的行带键；宿主按它声明行窗口。
    band: u64,
    total_rows: usize,
    first_row: usize,
    /// 最近一次提交的有效行窗口跨度；静态行集的已删除行不在 `order`
    /// 里，因此不能用 `order.len()` 还原宿主请求的窗口。
    window_count: usize,
    /// 窗口化 For 的上下 spacer 元素槽位；保持内容总高度不变。
    spacers: Option<(usize, usize)>,
    /// 最近一次提交的完整投影；完整行顺序的唯一来源。
    committed_rows: Option<RowSet>,
    items: BTreeMap<RowId, MountedItem>,
    /// 当前已挂载窗口的行身份，按呈现顺序；窗口外的行不在其中。
    order: Vec<RowId>,
    /// 最近一次求值 `each` 的刷新轮次；同一轮不重复求值。
    structure_round: u64,
}

pub struct MountedItem {
    owner: u32,
    /// 已提交投影中的下标；焦点 grace 在投影未变时 O(1) 取用。
    row_index: usize,
    instance: u64,
    children: Vec<MountedNode>,
}

impl ForData {
    /// 宿主可见行带的几何参数：声明的行高与顶部 spacer 元素槽位。
    ///
    /// 只有窗口化 For 才发布行带（[`SnapshotRowBand`]）：行高与 spacer
    /// 同时存在时，快照才携带 `first_row`/`total_rows`，这两个字段也才
    /// 是已提交呈现的一部分。未窗口化 For 的 `total_rows` 会随静态行集
    /// 里从未挂载的已删除行变化，宿主看不到，不构成呈现变化。
    fn host_row_band(&self) -> Option<(Length, usize)> {
        let row_height = self.row_height?;
        let (top, _) = self.spacers?;
        Some((row_height, top))
    }

    /// For 持久簿记：驱动、已挂载行身份与窗口元数据。
    ///
    /// 行元素本身按挂载节点计；`committed_rows` 只持有共享投影的句柄，
    /// `RowSet` 数据在内存报告里单列。
    fn bookkeeping_bytes(&self) -> usize {
        let per_item = std::mem::size_of::<RowId>()
            + std::mem::size_of::<MountedItem>()
            + std::mem::size_of::<Vec<MountedNode>>();
        std::mem::size_of::<Self>()
            + self.items.len() * per_item
            + self.order.capacity() * std::mem::size_of::<RowId>()
            + std::mem::size_of::<Option<RowSet>>()
    }
}

/// `row_height × rows` 保持单位不变；定点乘法饱和，极端行数不会回绕。
fn rows_height(row_height: Length, rows: usize) -> Length {
    let factor = i64::try_from(rows).unwrap_or(i64::MAX);
    let fixed = i64::from(row_height.fixed())
        .saturating_mul(factor)
        .clamp(i64::from(i32::MIN), i64::from(i32::MAX));
    Length::from_fixed(fixed as i32, row_height.unit())
}

/// 为窗口化 For 创建上下两个零高 spacer；高度由每次刷新按窗口更新。
///
/// spacer 是运行时自有的合成绑定：挂载时写入静态 `role` 与高度，之后高度由
/// [`set_spacer_height`] 作为结构几何更新直接写回槽位。
fn ensure_spacers(state: &mut State, owner: u32, parent: Option<NodeRef>) -> (usize, usize) {
    let tree = state.building_tree_key();
    let mut make = || {
        let slot = state.reserve_element(owner);
        let id = state.mint_element_node(slot, owner, parent);
        let (role_part, role, height_part, height) = {
            let table = state.nodes.binding_table_mut(tree);
            (
                table.part_id(BindingPart::Attr("role")),
                table.insert::<String>(ReadSlot::Static, Some(String::from("spacer")), None),
                table.part_id(BindingPart::Style(Property::Height)),
                table.insert::<Length>(ReadSlot::Static, Some(Length::px(0.0)), None),
            )
        };
        let aux = state.nodes.reserve_element_aux(AuxSeed {
            attrs: vec![MountedAttr {
                name: "role",
                binding: role,
            }],
            class_styles: &[],
            inline_styles: vec![MountedInlineStyle {
                property: Property::Height,
                binding: height,
            }],
            events: Vec::new(),
            edit: LocalState::None,
            semantics: SnapshotSemantics::new(false, SnapshotActions::default()),
        });
        {
            let list = state.nodes.binding_list_mut(aux.bindings);
            debug_assert!(list.insert(role_part, role).is_none());
            debug_assert!(list.insert(height_part, height).is_none());
        }
        let tag = state.nodes.intern_tag("view");
        state.nodes.place_element_data(
            slot,
            ElementData {
                tag,
                flags: ElementFlags::NONE,
                owner,
                aux,
            },
        );
        state.place_element(
            slot,
            MountedElement {
                id,
                children: Vec::new(),
            },
        );
        slot
    };
    (make(), make())
}

/// 更新 spacer 的已提交高度；数量和单位一起保留，em 在场景里按最终字号解析。
fn set_spacer_height(state: &mut State, spacer: usize, rows: usize, row_height: Length) {
    let height = rows_height(row_height, rows);
    let Some(binding) = state
        .element_inline_styles(spacer)
        .iter()
        .find(|style| style.property == Property::Height)
        .map(|style| style.binding)
    else {
        return;
    };
    let Some(tree) = state.element_tree(spacer) else {
        return;
    };
    let (changed, old) = {
        let Some(slot) = state
            .nodes
            .binding_table_mut(tree)
            .slot_mut::<Length>(binding)
        else {
            return;
        };
        let changed = slot.current != Some(height);
        let old = slot.current;
        slot.current = Some(height);
        slot.fault = None;
        (changed, old)
    };
    if changed {
        let node = state.elements[spacer].id.node();
        state.record_binding_patch(
            tree,
            node,
            BindingPart::Style(Property::Height),
            old,
            Some(height),
            None,
        );
        state.mark_element_changed(spacer);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EventKind {
    Click,
    ClickCapture,
    ClickBubble,
    DblClick,
    Input,
    Change,
    Submit,
    KeyDown,
    KeyDownCapture,
    KeyDownBubble,
    Focus,
    Blur,
    CompositionStart,
    CompositionUpdate,
    CompositionEnd,
    CompositionCancel,
}

fn event_kind(event: &Event) -> EventKind {
    match event {
        Event::Click(_) => EventKind::Click,
        Event::ClickCapture(_) => EventKind::ClickCapture,
        Event::ClickBubble(_) => EventKind::ClickBubble,
        Event::DblClick(_) => EventKind::DblClick,
        Event::Input(_) => EventKind::Input,
        Event::Change(_) => EventKind::Change,
        Event::Submit(_) => EventKind::Submit,
        Event::KeyDown(_) => EventKind::KeyDown,
        Event::KeyDownCapture(_) => EventKind::KeyDownCapture,
        Event::KeyDownBubble(_) => EventKind::KeyDownBubble,
        Event::Focus(_) => EventKind::Focus,
        Event::Blur(_) => EventKind::Blur,
        Event::CompositionStart(_) => EventKind::CompositionStart,
        Event::CompositionUpdate(_) => EventKind::CompositionUpdate,
        Event::CompositionEnd(_) => EventKind::CompositionEnd,
        Event::CompositionCancel(_) => EventKind::CompositionCancel,
    }
}

fn event_kind_name(kind: EventKind) -> &'static str {
    match kind {
        EventKind::Click => "click",
        EventKind::ClickCapture => "click_capture",
        EventKind::ClickBubble => "click_bubble",
        EventKind::DblClick => "dblclick",
        EventKind::Input => "input",
        EventKind::Change => "change",
        EventKind::Submit => "submit",
        EventKind::KeyDown => "keydown",
        EventKind::KeyDownCapture => "keydown_capture",
        EventKind::KeyDownBubble => "keydown_bubble",
        EventKind::Focus => "focus",
        EventKind::Blur => "blur",
        EventKind::CompositionStart => "compositionstart",
        EventKind::CompositionUpdate => "compositionupdate",
        EventKind::CompositionEnd => "compositionend",
        EventKind::CompositionCancel => "compositioncancel",
    }
}

enum FindTarget {
    Label(String),
    Text(String),
}

/// factory 在挂载期间创建的资源归 slot/分支自己的 Owner，而不是上一个组件。
///
/// 恢复通过 RAII guard 完成：factory panic 时 `current_owner` 也回到调用前的值。
fn with_owner<R>(owner: u32, f: impl FnOnce() -> R) -> R {
    let _guard = OwnerGuard::enter(owner);
    f()
}

struct OwnerGuard {
    previous: Option<u32>,
}

impl OwnerGuard {
    fn enter(owner: u32) -> Self {
        let previous = with_state(|state| {
            let previous = state.current_owner;
            state.current_owner = Some(owner);
            previous
        });
        Self { previous }
    }
}

impl Drop for OwnerGuard {
    fn drop(&mut self) {
        with_state(|state| state.current_owner = self.previous);
    }
}

/// 进入一个阶段并在退出（包括 unwind）时恢复之前的阶段。
struct PhaseGuard {
    previous: Phase,
}

impl PhaseGuard {
    fn enter(phase: Phase) -> Self {
        let previous = with_state(|state| {
            let previous = state.phase;
            state.phase = phase;
            previous
        });
        Self { previous }
    }
}

impl Drop for PhaseGuard {
    fn drop(&mut self) {
        with_state(|state| state.phase = self.previous);
    }
}

/// 显式结构 staging 作用域：覆盖 Show/For 的 factory、完整的
/// `mount_plan` 展开与分支预刷新。
///
/// 仅靠 `Phase::Binding` 不够：factory 返回的 `PlanNode::Children`/
/// `PlanNode::Factory` 在 `mount_plan` 中执行，嵌套组件在 `Phase::Setup`
/// 中运行用户代码，Show 分支的预刷新也可能再次执行 factory。这些用户
/// 代码都在“factory 返回后”才运行，写入被拒绝时必须由同一作用域记录，
/// 并在拟议结构发布前检查。嵌套 staging 累加深度，退出（含 unwind）
/// 恢复。
struct StructureStagingGuard;

impl StructureStagingGuard {
    fn enter() -> Self {
        with_state(|state| state.structure_staging = state.structure_staging.saturating_add(1));
        Self
    }
}

/// 公开入口的 turn 作用域；提前返回或 unwind 时结束 turn 的错误归属。
///
/// 正常路径经 `finish_turn*`/`drain_turn_state` 把错误并入返回的报告，
/// 但目标被禁用、`WrongKind`、目标在排队后失效等提前返回没有报告可写；
/// 拖放与命令入口的处理器调用也可能在收尾之前 unwind。若让 `turn.active`
/// 留着，下一次公开 [`Runtime::refresh`] 会把多树 flush 的其余失败停进
/// `turn.extra_flush_errors`，而 `RefreshReport` 不读那个缓冲，第二棵及
/// 之后的失败就此丢失。这里以 RAII 保证每个入口都结束自己的 turn 归属，
/// 不依赖每条出口都记得收尾。
struct TurnScopeGuard {
    state: Rc<RefCell<State>>,
}

impl TurnScopeGuard {
    /// 接管一个已经 [`State::begin_turn`] 的 turn。
    fn adopt(state: Rc<RefCell<State>>) -> Self {
        Self { state }
    }
}

impl Drop for TurnScopeGuard {
    fn drop(&mut self) {
        // 正常收尾（`drain_turn_state`）已经把 `active` 置为 false；只有
        // 没走到收尾的出口会命中这里。若此刻状态仍被借用（异常路径），
        // 放弃清理好过在析构里再次 panic。
        let Ok(mut state) = self.state.try_borrow_mut() else {
            return;
        };
        if state.turn.active {
            state.end_turn_scope();
        }
    }
}

/// 命令 handler 的关闭来源作用域；退出（包括 unwind）时恢复进入前的来源。
///
/// 正常路径在收尾 drain 之前显式 [`CloseSourceGuard::restore`]：排队的
/// Intent 在独立 turn 里运行，不能继承命令 handler 的关闭来源。`Drop`
/// 只兜住 unwind；显式恢复之后它不再覆盖收尾期间设置的来源。
struct CloseSourceGuard {
    previous: Option<CloseSource>,
    restored: bool,
}

impl CloseSourceGuard {
    fn enter(source: CloseSource) -> Self {
        let previous = with_state(|state| {
            let previous = state.active_close_source;
            state.active_close_source = Some(source);
            previous
        });
        Self {
            previous,
            restored: false,
        }
    }

    fn restore(&mut self) {
        if !self.restored {
            with_state(|state| state.active_close_source = self.previous);
            self.restored = true;
        }
    }
}

impl Drop for CloseSourceGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

/// 焦点移动收尾 flush 的失败阶段。
///
/// 这个区分决定调用方是否还能再跑一次收尾：刷新之前的 fault/write 还没有
/// 刷新任何树，必须补一次普通收尾；刷新本身失败时拟议结构仍带 dirty 标记，
/// 再次 flush 会重跑用户 factory 并把同一个错误重复记入报告。
enum FocusFlushError {
    /// `finish_command_without_ui` 失败：刷新没有运行。
    Stalled(MountError),
    /// 刷新已经运行并失败；失败的结构会留到下一次无关的 flush 重试。
    Refreshed(MountError),
}

impl FocusFlushError {
    /// 不区分阶段，仅取原始错误；供没有 `TurnReport` 通道的生命周期路径使用。
    fn into_mount_error(self) -> MountError {
        match self {
            Self::Stalled(error) | Self::Refreshed(error) => error,
        }
    }
}

/// 一次焦点移动前的本地焦点基线。
///
/// 收尾没有为这棵树提交新 revision 时，焦点移动从未发布；基线与
/// [`Runtime::restore_unpublished_focus`] 配对，把本地焦点恢复回去。
#[derive(Clone, Copy)]
struct FocusBaseline {
    tree: TreeSlot,
    focused: Option<usize>,
    window: Option<&'static str>,
    revision: u64,
    /// 这次移动是否真的改变了树内焦点。未改变时命令只切换活动窗口（不提交
    /// revision），不能因为“没有新帧”而回滚窗口激活。
    moved: bool,
    /// 移动前的树级脏标记；恢复焦点时一并回滚，回调产生的 handler 写入
    /// 只标脏值节点，不受影响。
    dirty: TreeDirtyBaseline,
}

/// 在窗口生命周期动作期间记录开发诊断的窗口归属；Drop 恢复调用前的键。
///
/// 不能借助 `with_state`：生命周期入口在安装运行时上下文之前就进入这里，
/// 而 unwind（例如用户值的析构 panic）时也必须能恢复归属。恢复失败会把
/// 窗口键永久留在状态里，后续没有窗口归属的诊断都会被错误地挂到这个窗口。
struct DiagnosticWindowGuard {
    state: Rc<RefCell<State>>,
    previous: Option<&'static str>,
}

impl DiagnosticWindowGuard {
    fn enter(state: &Rc<RefCell<State>>, window: &'static str) -> Self {
        let previous = state.borrow_mut().diagnostic_window.replace(window);
        Self {
            state: Rc::clone(state),
            previous,
        }
    }
}

impl Drop for DiagnosticWindowGuard {
    fn drop(&mut self) {
        self.state.borrow_mut().diagnostic_window = self.previous;
    }
}

/// 排队窗口/会话请求中可由诊断承载的应用契约失败。
///
/// 创建守卫、挂载/首帧刷新与关闭协议失败都只描述应用代码违反契约；失败
/// 发生在关闭之前时窗口保持失败前状态，关闭/quit 的 cleanup 失败则在窗口
/// 已经关闭之后报告。目标级拒绝（`Stale`、`WrongRuntime`、`State` 等）仍由
/// 入口错误表达。宿主用同一分类决定是否继续消息循环。
///
/// 与宿主 `zenui-windows` 的同名分类器必须保持同步：新增或移除受
/// containment 的变体时两边一起改。
fn contained_request_error(error: &WindowError) -> bool {
    matches!(
        error,
        WindowError::Creation(_) | WindowError::Mount(_) | WindowError::Close(_)
    )
}

/// 一次排队窗口请求结算的结果。
///
/// `Close` 请求的失败由 [`Runtime::request_close_from`] 在自己的入口记录到
/// 实际关闭失败的窗口。结算侧因此必须按动作区分：关闭动作的失败不再记录，
/// 非关闭动作的失败才归结算调用方。只按错误变体判断会把确认窗口的挂载
/// 失败（`Mount`）记两遍，也会让父窗口把嵌套关闭的失败认成自己的。
struct SettledWindowRequests {
    applied: usize,
    /// 队列中的第一个失败；调用方用它返回 typed 错误。
    first_error: Option<WindowError>,
    /// 第一个非 `Close` 动作的失败。
    ///
    /// `Pending` 关闭分支用它区分父窗口自己的结算失败与已由嵌套关闭入口
    /// 记录的失败；后者不能解释父窗口失败关闭。
    first_non_close_error: Option<WindowError>,
}

impl Drop for StructureStagingGuard {
    fn drop(&mut self) {
        with_state(|state| {
            state.structure_staging = state.structure_staging.saturating_sub(1);
        });
    }
}

/// 一层拟议结构的写入标记作用域。
///
/// Show 分支、For 求值与组件 setup 在运行用户代码前 `enter()`，在发布或
/// 失败检查点用 `take()` 只取自己这层记录的标记。退出（含 unwind）时把
/// 未消费的标记并入父作用域或 turn 级标记；因此嵌套作用域不会把外层先前
/// 的拒绝当成自己的，也不会让外层丢掉该拒绝。
struct StructureWriteScope {
    /// 压入本层之后的作用域栈深度，用于校验 LIFO 消费。
    depth: usize,
}

impl StructureWriteScope {
    fn enter() -> Self {
        let depth = with_state(|state| {
            state.structure_write_scopes.push(None);
            state.structure_write_scopes.len()
        });
        Self { depth }
    }

    /// 取走本作用域记录的第一个写入拒绝；没有标记时返回 `None`。
    fn take(&self) -> Option<MountError> {
        with_state(|state| {
            debug_assert_eq!(
                state.structure_write_scopes.len(),
                self.depth,
                "structure-write scopes must be consumed in LIFO order"
            );
            let operation = state.structure_write_scopes.last_mut()?.take()?;
            Some(MountError::StructureWriteRejected { operation })
        })
    }

    /// 放弃本作用域的标记（例如行集投影失败已经拒绝了拟议行集）。
    fn discard(&self) {
        let _ = self.take();
    }
}

impl Drop for StructureWriteScope {
    fn drop(&mut self) {
        with_state(|state| {
            // 作用域栈被 turn 边界防御性清空后，析构不能再误弹别人的槽。
            if state.structure_write_scopes.len() != self.depth {
                return;
            }
            let Some(marker) = state.structure_write_scopes.pop().flatten() else {
                return;
            };
            match state.structure_write_scopes.last_mut() {
                Some(parent) => {
                    parent.get_or_insert(marker);
                }
                None => {
                    state.structure_write.get_or_insert(marker);
                }
            }
        });
    }
}

/// 挂载/刷新期间指定元素归属的树；Drop 恢复调用前的上下文。
struct TreeContextGuard {
    previous: Option<TreeSlot>,
}

impl TreeContextGuard {
    fn enter(key: TreeSlot) -> Self {
        let previous = with_state(|state| {
            let previous = state.building_tree;
            state.building_tree = Some(key);
            previous
        });
        Self { previous }
    }
}

impl Drop for TreeContextGuard {
    fn drop(&mut self) {
        with_state(|state| state.building_tree = self.previous);
    }
}

fn with_tree_context<R>(key: TreeSlot, f: impl FnOnce() -> R) -> R {
    let _guard = TreeContextGuard::enter(key);
    f()
}

/// 刷新期间临时借出一棵树；无论正常返回还是 unwind 都把树放回。
struct TreeRefreshGuard {
    key: TreeSlot,
    tree: Option<MountedTree>,
    previous_phase: Phase,
    previous_tree: Option<TreeSlot>,
}

impl TreeRefreshGuard {
    fn new(
        key: TreeSlot,
        tree: MountedTree,
        previous_phase: Phase,
        previous_tree: Option<TreeSlot>,
    ) -> Self {
        Self {
            key,
            tree: Some(tree),
            previous_phase,
            previous_tree,
        }
    }

    fn nodes(&mut self) -> &mut Vec<MountedNode> {
        &mut self
            .tree
            .as_mut()
            .expect("tree refresh guard owns the tree")
            .nodes
    }

    fn restore(mut self) {
        if let Some(tree) = self.tree.take() {
            with_state(|state| {
                state.put_tree(self.key, tree);
                state.building_tree = self.previous_tree;
            });
        }
    }
}

impl Drop for TreeRefreshGuard {
    fn drop(&mut self) {
        if let Some(tree) = self.tree.take() {
            with_state(|state| {
                state.put_tree(self.key, tree);
                state.building_tree = self.previous_tree;
                state.refresh_focus = None;
                state.refresh_focus_id = None;
                state.window_focus_dropped = None;
                state.phase = self.previous_phase;
            });
        }
    }
}

/// 求值元素属性期间临时借出 attrs 与 inline styles；unwind 时原样放回。
struct ElementScratchGuard {
    id: usize,
    aux: AuxHandles,
    attrs: Option<Vec<MountedAttr>>,
    styles: Option<Vec<MountedInlineStyle>>,
}

impl ElementScratchGuard {
    fn take(id: usize) -> Self {
        let (aux, attrs, styles) = with_state(|state| {
            let aux = state.element_aux(id);
            let attrs = std::mem::take(state.nodes.attrs_mut(aux.attrs));
            let styles = std::mem::take(state.nodes.inline_styles_mut(aux.inline_styles));
            (aux, attrs, styles)
        });
        Self {
            id,
            aux,
            attrs: Some(attrs),
            styles: Some(styles),
        }
    }

    fn attrs(&self) -> &[MountedAttr] {
        self.attrs.as_deref().expect("element attrs are taken")
    }

    fn styles(&self) -> &[MountedInlineStyle] {
        self.styles.as_deref().expect("element styles are taken")
    }

    fn take_attrs(&mut self) -> Vec<MountedAttr> {
        self.attrs.take().expect("element attrs are taken")
    }

    fn take_styles(&mut self) -> Vec<MountedInlineStyle> {
        self.styles.take().expect("element styles are taken")
    }
}

impl Drop for ElementScratchGuard {
    fn drop(&mut self) {
        if self.attrs.is_none() && self.styles.is_none() {
            return;
        }
        with_state(|state| {
            if state.element_aux_opt(self.id) != Some(self.aux) {
                return;
            }
            if let Some(attrs) = self.attrs.take() {
                *state.nodes.attrs_mut(self.aux.attrs) = attrs;
            }
            if let Some(styles) = self.styles.take() {
                *state.nodes.inline_styles_mut(self.aux.inline_styles) = styles;
            }
        });
    }
}

/// 刷新期间临时借出 Show payload；返回或 unwind 时放回同一个槽位。
struct ShowPayloadGuard {
    payload: u32,
    data: Option<ShowData>,
}

impl ShowPayloadGuard {
    fn data_mut(&mut self) -> &mut ShowData {
        self.data.as_mut().expect("the Show payload is taken")
    }
}

impl Drop for ShowPayloadGuard {
    fn drop(&mut self) {
        if let Some(data) = self.data.take() {
            with_state(|state| state.nodes.put_show(self.payload, data));
        }
    }
}

/// 刷新期间临时借出 For payload；返回或 unwind 时放回同一个槽位。
struct ForPayloadGuard {
    payload: u32,
    data: Option<ForData>,
}

impl ForPayloadGuard {
    fn data_mut(&mut self) -> &mut ForData {
        self.data.as_mut().expect("the For payload is taken")
    }
}

impl Drop for ForPayloadGuard {
    fn drop(&mut self) {
        if let Some(data) = self.data.take() {
            with_state(|state| state.nodes.put_for(self.payload, data));
        }
    }
}

#[derive(Clone, Copy)]
enum ChildrenOwner {
    Element(usize),
    Component(usize),
}

/// 刷新子节点期间临时借出 children；unwind 时放回，旧结构不会丢。
struct ChildrenGuard {
    owner: ChildrenOwner,
    children: Option<Vec<MountedNode>>,
}

impl ChildrenGuard {
    fn take(owner: ChildrenOwner) -> Self {
        let children = with_state(|state| match owner {
            ChildrenOwner::Element(id) => std::mem::take(&mut state.elements[id].children),
            ChildrenOwner::Component(id) => std::mem::take(&mut state.components[id].children),
        });
        Self {
            owner,
            children: Some(children),
        }
    }

    fn children_mut(&mut self) -> &mut Vec<MountedNode> {
        self.children.as_mut().expect("children are taken")
    }

    fn restore(mut self) {
        if let Some(children) = self.children.take() {
            with_state(|state| match self.owner {
                ChildrenOwner::Element(id) => state.elements[id].children = children,
                ChildrenOwner::Component(id) => state.components[id].children = children,
            });
        }
    }
}

impl Drop for ChildrenGuard {
    fn drop(&mut self) {
        if let Some(children) = self.children.take() {
            with_state(|state| match self.owner {
                ChildrenOwner::Element(id) => {
                    if let Some(element) = state.elements.get_mut(id) {
                        element.children = children;
                    }
                }
                ChildrenOwner::Component(id) => {
                    if let Some(component) = state.components.get_mut(id) {
                        component.children = children;
                    }
                }
            });
        }
    }
}

/// 事件槽的 `take → catch → put`：handler panic 时槽位也必须回到运行时。
///
/// 事件槽是所有元素事件处理器的统一入口，handler 预算在这里计数；超限后
/// 不再运行用户代码，turn 收尾报告 `BudgetExceeded`。
fn invoke_event(
    event_id: usize,
    mut event: Event,
    invoke: impl FnOnce(&mut Event) -> HandlerOutcome,
) -> Result<HandlerOutcome, PanicInfo> {
    if charge_handler_slot() {
        with_state(|state| state.put_event(event_id, event));
        return Ok(HandlerOutcome::Ok);
    }
    let outcome = catch_panic(|| invoke(&mut event));
    with_state(|state| state.put_event(event_id, event));
    outcome
}

/// 为一次事件槽调用计数；超过 `TurnBudget::DEFAULT.handlers` 时返回 true。
fn charge_handler_slot() -> bool {
    with_state(|state| {
        if state.turn.handlers >= TurnBudget::DEFAULT.handlers {
            state.turn.budget_exceeded = true;
            return true;
        }
        state.turn.handlers += 1;
        false
    })
}

/// click 家族槽返回 `HandlerOutcome`；event 槽在 panic 后也必须放回。
fn invoke_click_event(
    event_id: usize,
    event: Event,
    click: &mut ClickEvent,
) -> Result<HandlerOutcome, PanicInfo> {
    invoke_event(event_id, event, |event| match event {
        Event::Click(handler)
        | Event::ClickCapture(handler)
        | Event::ClickBubble(handler)
        | Event::DblClick(handler) => handler(click),
        _ => HandlerOutcome::Ok,
    })
}

fn invoke_input_event(
    event_id: usize,
    event: Event,
    input: &mut InputEvent,
) -> Result<HandlerOutcome, PanicInfo> {
    invoke_event(event_id, event, |event| match event {
        Event::Input(handler) => handler(input),
        _ => HandlerOutcome::Ok,
    })
}

fn invoke_change_event(
    event_id: usize,
    event: Event,
    change: &mut ChangeEvent,
) -> Result<HandlerOutcome, PanicInfo> {
    invoke_event(event_id, event, |event| match event {
        Event::Change(handler) => handler(change),
        _ => HandlerOutcome::Ok,
    })
}

/// 拟议结构失败时的报告优先级。
///
/// 结构 staging 记下的写入拒绝优先于同一作用域里随后发现的 factory/挂载
/// 错误（方案 §16.2 的“拒绝优先”）：拒绝本身就是拟议结构失败的原因，不能
/// 因为 `mount_plan` 或预刷新后来的错误把它静默降级。用户 panic 仍按 panic
/// 报告，标记只被消费——把 panic 换成写入拒绝会掩盖开发期错误。
fn structure_failure(error: MountError, structure_write: Option<MountError>) -> MountError {
    match error {
        MountError::Panic(_) | MountError::FactoryPanicked(_) => error,
        _ => structure_write.unwrap_or(error),
    }
}

fn turn_error_from_mount(error: MountError) -> TurnError {
    match error {
        MountError::FactoryFailed(error) => TurnError::FactoryFailed(*error),
        MountError::FactoryPanicked(panic) | MountError::Panic(panic) => {
            TurnError::FactoryPanicked(panic)
        }
        MountError::StructureWriteRejected { .. } => TurnError::StructureWriteRejected,
        MountError::Context { operation, phase } => {
            TurnError::Reactive(ReactiveError::Context { operation, phase })
        }
        MountError::Write(error) => TurnError::Reactive(ReactiveError::Write(error)),
        MountError::Read(fault) => TurnError::FieldFault(fault),
        MountError::Field(error) => TurnError::FieldFault(ReadFault::FieldMissing(error)),
        MountError::Store(error) => TurnError::Reactive(ReactiveError::Store(error)),
        MountError::WrongStore { expected, found } => {
            TurnError::Reactive(ReactiveError::WrongStore { expected, found })
        }
        MountError::DuplicateKey => TurnError::Reactive(ReactiveError::DuplicateKey),
        // 创建拒绝保留 typed 原因；它在 flush 里与 Context/Write 同时出现时
        // 由 `take_flush_faults` 的主错误优先级决定谁经入口返回。
        MountError::Creation(error) => TurnError::Creation(error),
        // 批次报告的错误变体只用于 `DeliveryReport`；若它们出现在 turn
        // 通道，保留 handler/budget 的 typed 语义。
        MountError::HandlerFailed(error) => TurnError::HandlerFailed(error),
        MountError::HandlerPanicked(panic) => TurnError::HandlerPanicked(panic),
        MountError::BudgetExceeded => TurnError::BudgetExceeded(TurnBudget::DEFAULT),
        MountError::CleanupPanicked(panic) => TurnError::CleanupPanicked(panic),
        // 其余 typed 失败都来自拟议结构（Show/For 分支或行）的挂载；turn
        // 边界按文档的 factory 契约归为 FactoryFailed，并保留内层错误。
        error @ (MountError::MissingProp(_)
        | MountError::DuplicateHandler(_)
        | MountError::Component(_)
        | MountError::Setup(_)
        | MountError::Delivery(_)) => TurnError::FactoryFailed(error),
    }
}

/// 记录 handler 结果；返回是否停止本事件后续阶段与默认动作。
fn record_handler_stop(
    outcome: Result<HandlerOutcome, PanicInfo>,
    report: &mut TurnReport,
) -> bool {
    match outcome {
        Ok(HandlerOutcome::Ok) => false,
        Ok(HandlerOutcome::Err(error)) => {
            report.push_error(TurnError::HandlerFailed(error));
            true
        }
        Err(panic) => {
            report.push_error(TurnError::HandlerPanicked(panic));
            true
        }
    }
}

/// 把一次 handler 结果记入 turn 报告；返回是否发生了 panic。
fn record_handler_outcome(
    outcome: Result<HandlerOutcome, PanicInfo>,
    report: &mut TurnReport,
) -> bool {
    match outcome {
        Ok(HandlerOutcome::Ok) => false,
        Ok(HandlerOutcome::Err(error)) => {
            report.push_error(TurnError::HandlerFailed(error));
            false
        }
        Err(panic) => {
            report.push_error(TurnError::HandlerPanicked(panic));
            true
        }
    }
}

fn find_element(state: &State, nodes: &[MountedNode], target: &FindTarget) -> Option<usize> {
    for node in nodes {
        match node {
            MountedNode::Text(_) => {}
            MountedNode::Element(id) => {
                let element = &state.elements[*id];
                let matches = match target {
                    FindTarget::Label(label) => state
                        .element_label_text(*id)
                        .is_some_and(|value| value == label),
                    FindTarget::Text(text) => element.children.iter().any(|child| {
                        matches!(
                            child,
                            MountedNode::Text(node)
                                if state.text_value(*node) == *text
                        )
                    }),
                };
                if matches {
                    return Some(*id);
                }
                if let Some(found) = find_element(state, &element.children, target) {
                    return Some(found);
                }
            }
            MountedNode::Component(id) => {
                if let Some(found) = find_element(state, &state.components[*id].children, target) {
                    return Some(found);
                }
            }
            MountedNode::Show(payload) => {
                let show = state.nodes.show(*payload);
                if let Some(branch) = &show.active
                    && let Some(found) = find_element(state, &branch.children, target)
                {
                    return Some(found);
                }
            }
            MountedNode::For(payload) => {
                let for_node = state.nodes.for_node(*payload);
                for key in &for_node.order {
                    if let Some(item) = for_node.items.get(key)
                        && let Some(found) = find_element(state, &item.children, target)
                    {
                        return Some(found);
                    }
                }
            }
        }
    }
    None
}

/// 运行时内存报告（诊断）。
///
/// UI/For 持久内存与共享 `RowSet` 投影分开计：已挂载节点的槽位、payload、
/// 辅助列表和绑定槽字符串计入 `mounted_node_bytes`；For 的行身份与窗口
/// 簿记计入 `for_bookkeeping_bytes`；共享投影按分配去重后单列为
/// `rowset_bytes`/`rowset_shared_count`。快照、布局、场景和字体缓存不属于
/// 本报告。数字用于门禁与趋势，不是产品内存承诺。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryReport {
    /// 已挂载节点的槽位、payload、辅助列表与绑定槽堆字节。
    pub mounted_node_bytes: usize,
    /// 已挂载 `For` 的驱动、行身份与窗口簿记。
    pub for_bookkeeping_bytes: usize,
    /// 未释放 Signal/Memo 的槽头、值估算与 memo 依赖表容量。
    ///
    /// 值的堆字节是诊断估算：`String` 按容量、其他类型按 inline 大小；
    /// 共享 `RowSet` 缓冲只计入 [`MemoryReport::rowset_bytes`]。
    pub signal_memo_bytes: usize,
    /// owner 记录与它们登记的资源/元素/子 owner 列表容量。
    pub owner_bytes: usize,
    /// 类型擦除 Store 读取器的闭包与字段表估算字节。
    ///
    /// 读取器只持 Store 的弱引用；Store 释放后条目在下一次 turn 开始或
    /// flush 结束时回收，报告本身不回收。
    pub store_reader_bytes: usize,
    /// 共享 `RowSet` 投影的堆字节；同一份投影只计一次。
    pub rowset_bytes: usize,
    /// 这些共享投影上的活跃句柄数（`Arc` strong count 之和）。
    pub rowset_shared_count: usize,
    /// 去重的共享投影数量。
    pub rowset_count: usize,
    /// 已挂载节点槽位数。
    pub live_nodes: usize,
    /// 未释放的 memo 数。
    pub live_memos: usize,
    /// 未释放的 signal 数。
    pub live_signals: usize,
    /// 仍然存活的类型擦除 Store 读取器数；释放的 Store 不计数。
    pub live_store_readers: usize,
}

/// 运行时 arena 存储报告（诊断）。
///
/// 存储长度是复用后的容量，不是 live 数据量；内存门禁用它与高水位比较，
/// 证明反复 churn 不会按历史累积。
///
/// # 源码兼容
///
/// 这是一个公开的字段集合：新增字段（例如 #398 的
/// [`StorageReport::pending_row_purges`]）对按字段穷举构造或解构
/// `StorageReport` 的下游代码是源码级破坏；使用结构体更新语法
/// （`..Default::default()`）或按字段读取的代码不受影响。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StorageReport {
    pub node_slots: usize,
    pub element_payloads: usize,
    pub text_payloads: usize,
    pub show_payloads: usize,
    pub for_payloads: usize,
    pub aux_slots: usize,
    pub binding_slots: usize,
    pub signal_slots: usize,
    pub memo_slots: usize,
    /// free list 中可复用的 Signal/Memo 槽位；与 storage 长度一起说明回收率。
    pub free_signal_slots: usize,
    pub free_memo_slots: usize,
    /// owner 记录数；普通元素不单独创建 owner，只有组件/Show/For/窗口/应用。
    pub owner_records: usize,
    /// 已挂载 memo 的依赖条目总数。
    pub memo_deps_live: usize,
    /// memo 依赖列表的容量总和（条目数）；soak 用它确认不按 churn 历史增长。
    pub memo_deps_storage: usize,
    /// memo 槽数组容量对应的字节数。
    pub memo_storage_bytes: usize,
    /// memo 依赖列表容量对应的字节数。
    pub memo_deps_storage_bytes: usize,
    pub dep_entries: usize,
    /// memo 之间的依赖边（`State::reverse`）。
    pub consumer_edges: usize,
    /// 绑定/结构触发消费者边与节点数；来源写入只沿这些边标脏。
    pub binding_consumer_edges: usize,
    pub binding_consumer_nodes: usize,
    /// 字段写入尝试与失效代数条目；删除行后必须释放。
    pub field_write_entries: usize,
    pub write_epoch_entries: usize,
    /// 等待值阶段结束后清理的删除行；没有已提交界面时在 turn 收尾结算。
    pub pending_row_purges: usize,
    pub cached_row_sets: usize,
    /// 仍然存活的类型擦除 Store 读取器数；Store 释放后回收，不随 churn 增长。
    pub store_readers: usize,
    /// 读取器映射的原始条目数（**不过滤存活**）。
    ///
    /// 与 [`StorageReport::store_readers`] 的差就是已释放 Store 尚未被回收的
    /// 条目。回收发生在 turn 开始与 flush 结束；报告本身只观察，不回收，
    /// 因此这个计数能暴露回收回归。
    pub store_reader_entries: usize,
}

/// 应用运行时：声明窗口目录、挂载界面、驱动任务并生成呈现快照。
///
/// 一个应用通常创建一个 `Runtime`，交给 Windows 宿主或 headless 测试使用。
/// Signal、Memo 与 Store 句柄归属于应用 owner；窗口关闭不会释放它们。
pub struct Runtime {
    pub(crate) state: Rc<RefCell<State>>,
}

impl Runtime {
    /// 创建一个没有窗口、没有已挂载界面的运行时。
    pub fn new() -> Self {
        Self {
            state: Rc::new(RefCell::new(State::new())),
        }
    }

    /// 应用 owner：`Runtime::setup` 创建的 Signal、Memo 与 Store 归属它，
    /// 窗口关闭后仍存活；`Runtime::quit` 结束时释放它并运行它的 cleanup。
    pub fn app_owner(&self) -> Owner {
        Owner::new(self.state.borrow().id, 0)
    }

    /// 以显式 owner 创建 Signal。
    ///
    /// 用于事件处理器、任务 continuation 与 memo 计算等不以隐式 `signal()`
    /// 创建资源的阶段；owner 必须属于本 runtime 且尚未释放，cleanup 期间
    /// 一律拒绝。资源随该 owner 释放。
    pub fn signal_in<T: crate::signal::ReactiveValue>(
        &self,
        owner: Owner,
        value: T,
    ) -> Result<crate::signal::Signal<T>, CreationError> {
        let state = self.state.clone();
        context::install(&state, || crate::signal::signal_in(owner, value))
    }

    /// 以显式 owner 创建 Memo；规则同 [`Runtime::signal_in`]。
    pub fn memo_in<T: crate::signal::ReactiveValue>(
        &self,
        owner: Owner,
        compute: impl Fn() -> T + 'static,
    ) -> Result<crate::signal::Memo<T>, CreationError> {
        let state = self.state.clone();
        context::install(&state, || crate::signal::memo_in(owner, compute))
    }

    /// 当前挂载上下文：组件 setup、窗口 factory 与结构 factory 期间
    /// （`Phase::Setup`/`Phase::Binding`）可用。
    ///
    /// 把 `cx.owner()` 交给之后的事件处理器或任务 continuation，再用
    /// [`Runtime::signal_in`]/[`Runtime::memo_in`] 显式创建资源。没有当前
    /// owner（例如事件与空闲阶段）返回 [`CreationError::NoOwner`]；有 owner
    /// 但阶段禁止（memo、任务交付）返回 [`CreationError::ForbiddenPhase`]；
    /// cleanup 期间返回 [`CreationError::Cleanup`]。显式创建能力必须从挂载期
    /// 传出去，不能在 memo/事件阶段现场取得。
    pub fn mount_cx(&self) -> Result<MountCx<'_>, CreationError> {
        let state = self.state.borrow();
        if state.disposing > 0 {
            return Err(CreationError::Cleanup);
        }
        let Some(slot) = state.current_owner else {
            return Err(CreationError::NoOwner { phase: state.phase });
        };
        if !matches!(state.phase, Phase::Setup | Phase::Binding) {
            return Err(CreationError::ForbiddenPhase { phase: state.phase });
        }
        Ok(MountCx::new(Owner::new(state.id, slot)))
    }

    /// 在任何窗口 factory 运行前运行一次应用级 setup，返回值由窗口 factory 捕获。
    ///
    /// setup 中的 Signal、Memo 与 Store 归属于应用 owner；窗口关闭不会释放它们。
    /// setup 在 `Phase::Setup` 中运行，不是事件/交付写入阶段：`Transaction::finish`
    /// 这类 Store 事务会以 `Write(Context { phase: Setup })` 拒绝（即使忽略
    /// 返回值也会让 setup 失败）。需要写入模型时把工作放到事件处理器或任务
    /// continuation 里。setup 只成功运行一次；失败时只回滚**本次 setup 新登记**
    /// 到应用 owner 的资源与 cleanup，可以重试。调用方在 setup 之前经
    /// `signal_in(app_owner(), …)`/`memo_in` 创建的应用级资源不属于这次尝试，
    /// 失败后仍然存活且可读（见 [`Runtime::app_owner`]）。
    /// 失败的回滚 cleanup 若违反契约，不替换本次失败的错误：契约违反随失败
    /// 一起被消费，不留给之后的 turn/quit；cleanup 自身的 panic 仍记为开发
    /// 诊断。应用级 setup 之后不能再调用 [`Runtime::mount`]。
    pub fn setup<R>(&mut self, setup: impl FnOnce() -> R) -> Result<R, MountError> {
        {
            let state = self.state.borrow();
            if state.app_setup {
                return Err(MountError::Setup("application setup already ran"));
            }
            if state.runtime_started() {
                return Err(MountError::Setup(
                    "application setup must run before any window factory",
                ));
            }
        }
        // 失败的 setup 只撤销本次操作追加的暂存记录；更早的记录不能因为
        // 一次失败被静默丢弃（与 mount/abort_open 的收尾一致）。
        let pending_mark = self.state.borrow().turn.pending_errors.len();
        let state = self.state.clone();
        let result = context::install(&state, || {
            with_state(|state| {
                state.fault = None;
                state.write_error = None;
                state.creation_error = None;
            });
            // 只回滚本次 setup 新登记到应用 owner 的资源；调用方在 setup 之前
            // 经 `signal_in(app_owner(), …)` 创建的应用级资源不属于这次尝试。
            let resource_mark = with_state(|state| state.owner_resource_mark(0));
            let cleanup_mark = with_state(|state| state.owner_cleanup_mark(0));
            let outcome = with_owner(0, || {
                let _phase = PhaseGuard::enter(Phase::Setup);
                catch_panic(setup)
            });
            let value = match outcome {
                Ok(value) => value,
                Err(panic) => {
                    with_state(|state| {
                        state.release_root_resources_since(resource_mark, cleanup_mark);
                        // setup 的 panic 没有报告可以交付并发错误；取走并清掉，
                        // 不能把它们留给之后无关的 turn/flush。
                        state.fault = None;
                        state.write_error = None;
                        state.creation_error = None;
                    });
                    return Err(MountError::Panic(panic));
                }
            };
            if let Some(fault) = with_state(|state| state.fault.take()) {
                with_state(|state| state.release_root_resources_since(resource_mark, cleanup_mark));
                return Err(State::context_error(fault));
            }
            // setup 中首次读取的 memo 仍在 Memo 阶段计算；隐式创建被拒绝时
            // 不能静默返回死哨兵：按挂载失败撤销本次 setup 的应用资源。
            if let Some(error) = with_state(|state| state.creation_error.take()) {
                with_state(|state| state.release_root_resources_since(resource_mark, cleanup_mark));
                return Err(MountError::Creation(error));
            }
            if let Some(error) = with_state(|state| state.write_error.take()) {
                with_state(|state| state.release_root_resources_since(resource_mark, cleanup_mark));
                return Err(MountError::Write(error));
            }
            with_state(|state| state.app_setup = true);
            Ok(value)
        });
        if result.is_err() {
            // 失败的 setup 没有 turn 报告可以交付旁路错误。回滚 cleanup 在
            // `with_state` 结尾的释放批次里运行，可能新记下契约违反；这些
            // 记录必须在这里、drain 之后取走，不能冒充之后某个干净
            // turn/quit 的 cleanup 失败。失败操作自己的错误优先——回滚是它的
            // 内部副作用，契约违反不在 setup 调用点额外上浮（与 mount 和
            // abort_open 的收尾规则一致），panic 仍以开发诊断保留。
            let mut state = self.state.borrow_mut();
            state.fault = None;
            state.write_error = None;
            state.creation_error = None;
            state.structure_write = None;
            state.structure_write_scopes.clear();
            state.refresh_errors.clear();
            state.turn.pending_errors.truncate(pending_mark);
        }
        result
    }

    /// 挂载无窗口的根界面；factory 与组件 setup 在 `Phase::Setup` 中运行。
    ///
    /// 根 factory 中隐式创建的 Signal/Memo 归属于应用 owner（slot 0）。失败
    /// 的挂载只回滚**本次尝试**新登记的资源：调用方此前经
    /// `signal_in(app_owner(), …)` 创建的应用级资源保留并仍可读，owner 保持
    /// 存活，可以修正 factory 后重试。失败的根挂载还会丢弃未提交的绑定表和
    /// 已释放 Store 的读取器条目。
    pub fn mount(
        &mut self,
        root: impl FnOnce() -> MountResult<MountPlan> + 'static,
    ) -> Result<(), MountError> {
        if self.state.borrow().app_setup {
            return Err(MountError::Setup(
                "cannot mount a headless root after application setup",
            ));
        }
        if !self.state.borrow().trees.is_empty() {
            return Err(MountError::Component("root is already mounted"));
        }
        // 失败只丢弃本操作新建的暂存记录；更早的非 turn 刷新暂存项必须保留。
        let pending_mark = self.state.borrow().turn.pending_errors.len();
        let state = self.state.clone();
        let result = context::install(&state, || {
            // 失败的挂载把本 turn 已经记录的结构/值补丁一并回滚，不能把
            // 已释放节点的补丁留给后续消费者。
            let patch_mark = with_state(|state| state.binding_patches.mark());
            with_state(|state| {
                state.fault = None;
                state.write_error = None;
                state.creation_error = None;
            });
            // 只回滚这次挂载新登记到 owner 0 的资源；调用方此前经
            // `signal_in(app_owner(), …)` 创建的应用级资源必须保留。
            let resource_mark = with_state(|state| state.owner_resource_mark(0));
            let cleanup_mark = with_state(|state| state.owner_cleanup_mark(0));
            let plan = match with_owner(0, || {
                // 根挂载与组件 setup 一样是挂载期；隐式创建只在这里与结构刷新中合法。
                let _phase = PhaseGuard::enter(Phase::Setup);
                catch_panic(root)
            }) {
                Ok(Ok(plan)) => plan,
                Ok(Err(error)) => {
                    with_state(|state| {
                        state.binding_patches.rollback(patch_mark);
                        state.release_root_resources_since(resource_mark, cleanup_mark);
                    });
                    return Err(error);
                }
                Err(panic) => {
                    with_state(|state| {
                        state.binding_patches.rollback(patch_mark);
                        state.release_root_resources_since(resource_mark, cleanup_mark);
                        state.fault = None;
                        state.write_error = None;
                        state.creation_error = None;
                    });
                    return Err(MountError::Panic(panic));
                }
            };
            let mut tree =
                match with_tree_context(TreeSlot::Root, || self.mount_plan(plan, 0, None)) {
                    Ok(tree) => tree,
                    Err(error) => {
                        with_state(|state| {
                            state.binding_patches.rollback(patch_mark);
                            state.release_root_resources_since(resource_mark, cleanup_mark);
                        });
                        return Err(error);
                    }
                };
            if let Some(fault) = with_state(|state| state.fault.take()) {
                self.release_nodes(&mut tree);
                with_state(|state| {
                    state.binding_patches.rollback(patch_mark);
                    // 根 factory 的 signal/memo 挂在 owner 0 上；失败的挂载
                    // 只释放本次尝试创建的部分，同时丢弃未提交的根绑定表。
                    state.release_root_resources_since(resource_mark, cleanup_mark);
                });
                return Err(State::context_error(fault));
            }
            with_state(|state| {
                state.put_tree(
                    TreeSlot::Root,
                    MountedTree {
                        nodes: tree,
                        owner: 0,
                        focused: None,
                        focused_id: None,
                        focused_tag: None,
                        settle_before: None,
                        revision: 0,
                        snapshot: RefCell::new(None),
                        published: RefCell::new(None),
                        committed: None,
                    },
                );
                state.mark_tree_changed(TreeSlot::Root);
                state.phase = Phase::Idle;
            });
            if let Err(error) = self.refresh_internal() {
                // 首次刷新失败：根界面并未成功挂载，撤销这次提交，释放
                // 它的节点、绑定表和 owner 0 资源，允许调用方重新 mount。
                let nodes =
                    with_state(|state| state.trees.remove(&TreeSlot::Root).map(|tree| tree.nodes));
                if let Some(mut nodes) = nodes {
                    self.release_nodes(&mut nodes);
                }
                with_state(|state| {
                    state.binding_patches.rollback(patch_mark);
                    state.release_root_resources_since(resource_mark, cleanup_mark);
                    state.dirty_trees.remove(&TreeSlot::Root);
                    state.changed_trees.remove(&TreeSlot::Root);
                    state.phase = Phase::Idle;
                });
                return Err(error);
            }
            Ok(())
        });
        if result.is_err() {
            // 失败的挂载不能把工厂/结算记录的旁路错误留给下一个 turn。
            let mut state = self.state.borrow_mut();
            state.fault = None;
            state.write_error = None;
            state.creation_error = None;
            state.structure_write = None;
            state.structure_write_scopes.clear();
            state.refresh_errors.clear();
            // 只撤销本次失败挂载记录的暂存错误；更早的非 turn 刷新暂存项
            // 属于另一次操作，不能因为这次挂载失败被静默丢弃。
            state.turn.pending_errors.truncate(pending_mark);
        }
        result
    }

    /// 失败的计划先撤销交付，再释放已创建的界面与 Owner。
    ///
    /// `pending_mark` 是打开操作开始时的暂存队列长度：收尾只撤销本次打开
    /// 追加的记录。更早的公开刷新暂存项属于另一个操作，必须保留给下一次
    /// 普通 turn，不能被一次失败的打开静默清空。
    fn abort_open(
        &mut self,
        key: &'static str,
        activation: u32,
        owner: u32,
        tree: Option<Vec<MountedNode>>,
        pending_mark: usize,
    ) {
        with_state(|state| state.abort_window(key, activation, owner));
        if let Some(mut nodes) = tree {
            self.release_nodes(&mut nodes);
        }
        // `with_state` 在返回前 drain 释放批次，因此 dispose_owner 登记的
        // cleanup 已经运行完毕，包括它们新记录的错误。
        with_state(|state| {
            state.dispose_owner(owner);
            state.drop_tree_binding_table(TreeSlot::Window(key));
        });
        // 被放弃的 activation 不能把 factory/memo/cleanup 的错误旁路留给
        // 后续 turn：在收尾之后取走并清掉。失败的打开没有 turn 报告可以
        // 交付它们；已释放 Store 的读取器也在这里一并回收。
        with_state(|state| {
            state.fault = None;
            state.write_error = None;
            state.creation_error = None;
            state.structure_write = None;
            state.structure_write_scopes.clear();
            state.refresh_errors.clear();
            state.turn.pending_errors.truncate(pending_mark);
            state.prune_store_readers();
        });
        // 被放弃的挂载是最后一棵树时，之后没有绑定会再运行刷新 step 0 与
        // 值阶段：与其它无窗口入口一样立即结算延迟清理并丢弃已消费的提交
        // 日志。仍存活的树还要在下一步值阶段消费这份日志，不能提前丢弃。
        if with_state(|state| state.trees.is_empty()) {
            self.settle_windowless_cleanup();
        }
    }

    /// 声明静态窗口目录；声明本身不运行 factory，也不挂载界面。
    ///
    /// 目录必须先于任何窗口 factory，并且只声明一次。重复键在
    /// [`WindowCatalog::window`] 立即报错；缺失或多个 primary 在这里报错。
    pub fn declare_windows(
        &mut self,
        declare: impl FnOnce(&mut WindowCatalog) -> Result<(), CatalogError>,
    ) -> Result<(), CatalogError> {
        {
            let state = self.state.borrow();
            if state.catalog_declared {
                return Err(CatalogError::AlreadyDeclared);
            }
            if state.runtime_started() {
                return Err(CatalogError::DeclaredAfterWindow);
            }
        }
        let mut catalog = WindowCatalog::new();
        declare(&mut catalog)?;
        let (entries, primary) = catalog.finish()?;
        let mut state = self.state.borrow_mut();
        state.catalog = entries;
        state.primary = Some(primary);
        state.catalog_declared = true;
        Ok(())
    }

    /// 目录声明的 primary 键；尚未声明目录时为 `None`。
    pub fn primary_key(&self) -> Option<&'static str> {
        self.state.borrow().primary
    }

    /// 窗口打开、关闭、隐藏或显示时递增的修订号；无变化时宿主可跳过扫描。
    pub fn window_revision(&self) -> u64 {
        self.state.borrow().window_revision
    }

    /// 当前仍存活的窗口及目录描述，按目录键排序。
    ///
    /// 原生宿主用它增量同步 HWND；headless 调用方通常直接按键操作。
    pub fn windows(&self) -> Vec<WindowInfo> {
        let state = self.state.borrow();
        state
            .windows
            .keys()
            .filter_map(|key| {
                let window = state.window_ctx(key)?;
                let spec = state.catalog.get(key)?.spec;
                Some(WindowInfo {
                    window,
                    spec,
                    visible: state.window_is_visible(key),
                })
            })
            .collect()
    }

    /// 窗口目录声明的静态菜单；没有菜单、窗口已关闭或属于另一个 Runtime 时为 `None`。
    ///
    /// 原生宿主在创建 HWND 时读取这份声明；菜单命令仍经运行时命令路径派发。
    pub fn window_menu(&self, window: WindowCtx) -> Option<MenuSpec> {
        if !self.window_alive(window) {
            return None;
        }
        let state = self.state.borrow();
        state.catalog.get(window.key)?.menu.clone()
    }

    /// 窗口声明的窗口级上下文菜单；没有声明、窗口已关闭或属于另一个 Runtime
    /// 时为 `None`。菜单在打开时由宿主构建，命令仍经运行时命令路径派发。
    pub fn window_context_menu(&self, window: WindowCtx) -> Option<MenuSpec> {
        if !self.window_alive(window) {
            return None;
        }
        let state = self.state.borrow();
        state.catalog.get(window.key)?.context_menu.clone()
    }

    /// 在只读作用域内求值窗口的菜单状态回调。
    ///
    /// 没有注册回调时返回 `Ok(None)`，宿主使用命令的声明默认状态。回调内的
    /// Signal 写与 Store 事务被拒绝并作为 typed error 返回，模型保持已提交值；
    /// 回调 panic 被 contain。宿主在 `WM_INITMENU`/`WM_INITMENUPOPUP` 与命令
    /// 派发前调用。
    ///
    /// 回调可能同时记录创建拒绝、Context fault 与写入错误；本入口只有一个
    /// typed 错误通道，按 **Creation → Context → Write** 的优先级返回，其余
    /// 错误在本次调用内消费，不会留给之后无关的 turn/刷新。（flush 的入口
    /// 主错误优先级是 StructureWriteRejected → Context → Write → Creation，
    /// 并把其余错误以 typed 记录并入本轮报告；两者都不静默丢弃并发错误。）
    pub fn menu_state(
        &self,
        window: WindowCtx,
        command: &MenuCommand,
    ) -> Result<Option<MenuCommandState>, MenuStateError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(MenuStateError::WrongRuntime);
        }
        let handler = {
            let state = state.borrow();
            if !state.window_is_live(window.key, window.activation, window.owner) {
                return Err(MenuStateError::Stale);
            }
            state.menu_state_handlers.get(window.key).cloned()
        };
        let Some(handler) = handler else {
            return Ok(None);
        };
        context::install(&state, || {
            let previous_phase = with_state(|state| {
                state.fault = None;
                state.write_error = None;
                state.creation_error = None;
                state.read_only += 1;
                state.phase
            });
            let outcome = catch_panic(|| handler(command));
            with_state(|state| {
                state.phase = previous_phase;
                state.read_only = state.read_only.saturating_sub(1);
            });
            let value = match outcome {
                Ok(value) => value,
                Err(panic) => {
                    // 展开前记录的部分 fault 不属于任何调用方，丢弃后再报告 panic。
                    with_state(|state| {
                        state.fault = None;
                        state.write_error = None;
                        state.creation_error = None;
                    });
                    return Err(MenuStateError::HandlerPanicked(panic));
                }
            };
            // 回调可能同时记录创建拒绝、上下文 fault 与写入错误；一次
            // 回调只能返回一个 typed 错误，但三类都必须取走，不能把并发
            // 错误留给后续无关的 turn/刷新。Creation 优先，因为它说明回调
            // 违反了创建契约；其余错误已消费。
            let (creation, fault, write_error) = with_state(|state| {
                (
                    state.creation_error.take(),
                    state.fault.take(),
                    state.write_error.take(),
                )
            });
            if let Some(error) = creation {
                return Err(MenuStateError::Creation(error));
            }
            if let Some(fault) = fault {
                return Err(MenuStateError::Context {
                    operation: fault.operation,
                    phase: fault.phase,
                });
            }
            if let Some(error) = write_error {
                return Err(MenuStateError::Write(error));
            }
            Ok(Some(value))
        })
    }

    /// 在 `window` 的诊断归属下运行一个窗口生命周期动作。
    ///
    /// 期间记录的开发诊断（包括 `with_state` 末尾 disposals 里的 cleanup
    /// panic）带上该窗口键，宿主排空时不再按 turn 猜测归属。嵌套调用恢复
    /// 外层归属；guard 在 unwind 时同样恢复。处理器 panic 已在各自的边界
    /// 内收敛，但用户值的析构 panic 仍可能穿过生命周期入口。
    fn with_diagnostic_window<R>(
        &mut self,
        window: &'static str,
        action: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let _guard = DiagnosticWindowGuard::enter(&self.state, window);
        action(self)
    }

    /// 把一条已结算的请求失败记录为诊断，而不是留给宿主级错误通道。
    ///
    /// `window` 是请求的目标（`Show`）、来源（`Hide`）或实际发生故障的
    /// 窗口：关闭协议按故障位置归属，组内另一扇窗口的 cleanup 失败记到
    /// 那扇窗口，而不是发起关闭或回复的窗口。应用级 `Quit` 失败没有单一
    /// 窗口。`Pending` 关闭没有显示确认窗口时使用专用变体，保留父窗口
    /// activation 与目录键。
    ///
    /// 记录的变体不去重，运行时队列也没有条数上限（见
    /// [`State::push_diagnostic`]）；headless 调用方在重试之间应排空诊断，
    /// 否则每条失败都会留在队列里。
    fn record_request_failure(&mut self, window: Option<&'static str>, error: &WindowError) {
        if !contained_request_error(error) {
            return;
        }
        let state = self.state.clone();
        let diagnostic = match (error, window) {
            (WindowError::Close(CloseError::ConfirmationNotShown), Some(key)) => {
                let activation = state.borrow().window_ctx(key).map(WindowCtx::activation_id);
                match activation {
                    Some(window) => RuntimeDiagnostic::CloseConfirmationNotShown {
                        window,
                        key: key.to_owned(),
                    },
                    None => RuntimeDiagnostic::WindowRequestFailed(error.clone()),
                }
            }
            _ => RuntimeDiagnostic::WindowRequestFailed(error.clone()),
        };
        let _guard = window.map(|key| DiagnosticWindowGuard::enter(&state, key));
        state.borrow_mut().push_diagnostic(diagnostic);
    }

    /// 显示目录中的窗口：未打开时运行 factory 产生新 activation；已打开时只聚焦，
    /// 隐藏的窗口恢复可见且不重跑 factory。
    ///
    /// factory 失败仍消耗这一代 activation；下一次成功打开使用新一代。
    /// 挂载或首帧刷新失败会释放新窗口并让它保持关闭。
    /// primary 窗口由 Host 首次显示；headless 调用方按目录键选择。
    /// 显式退出之后返回 [`WindowError::State`]，不再打开窗口。
    /// 挂载与首帧刷新产生的开发诊断归到这个窗口；确认窗口由内部 `show`
    /// 覆盖为它自己的键。
    pub fn show(&mut self, key: &'static str) -> Result<WindowCtx, WindowError> {
        self.with_diagnostic_window(key, |runtime| runtime.show_inner(key))
    }

    fn show_inner(&mut self, key: &'static str) -> Result<WindowCtx, WindowError> {
        if self.state.borrow().session.quitting {
            return Err(WindowError::State("the application session has ended"));
        }
        let factory = {
            let state = self.state.borrow();
            let entry = state
                .catalog
                .get(key)
                .ok_or(WindowError::UnknownWindow(key))?;
            Rc::clone(&entry.factory)
        };
        if self.state.borrow().trees.contains_key(&TreeSlot::Root) {
            return Err(WindowError::State(
                "cannot show a window while a headless root is mounted",
            ));
        }
        let live = self.state.borrow().window_ctx(key);
        if let Some(window) = live {
            let mut state = self.state.borrow_mut();
            state.show_window(key);
            state.focused_window = Some(key);
            drop(state);
            return Ok(window);
        }
        self.open_window_at(key, move |window| factory(window))
    }

    /// 该 activation 是否在 factory 中注册了 `on_drop` 处理器。
    ///
    /// 原生宿主只在窗口可见且这里返回 `true` 时注册 OLE drop target；已关闭、
    /// 过期或外部 Runtime 的窗口返回 `false`。
    pub fn window_has_drop_handler(&self, window: WindowCtx) -> bool {
        let state = self.state.borrow();
        window.runtime == state.id
            && state.window_live_in_tree(window)
            && state.drop_handlers.contains_key(window.key)
    }

    /// 隐藏窗口：保留 activation、树、焦点与本地编辑状态，只停止输入与呈现。
    ///
    /// 参与待决关闭的窗口先按 Deny 结算：隐藏父窗口会恢复其输入与焦点后再隐藏；
    /// 隐藏确认窗口等于关闭确认窗口，父窗口回到可编辑状态。Deny 释放确认
    /// 窗口产生的诊断归到被释放的确认窗口，其余归到这个窗口。
    pub fn hide(&mut self, window: WindowCtx) -> Result<(), WindowError> {
        self.with_diagnostic_window(window.key(), |runtime| runtime.hide_inner(window))
    }

    fn hide_inner(&mut self, window: WindowCtx) -> Result<(), WindowError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(WindowError::WrongRuntime);
        }
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(WindowError::Stale);
            }
            // 隐藏任何参与待决关闭的窗口都先按 Deny 结算，绝不隐式丢弃编辑。
            // Deny 的 cleanup 错误不能阻止隐藏本身：错误在窗口已经按 Deny
            // 结算后返回给调用方，原生可见性仍与运行时状态同步。
            let mut first_error = None;
            if let Some(parent) =
                with_state(|state| state.pending_parent_for_confirmation(window.key))
                && let Err(failure) = self.deny_close(parent)
            {
                first_error.get_or_insert(failure.error);
            }
            if !with_state(|state| state.window_live_in_tree(window)) {
                return match first_error {
                    Some(error) => Err(error),
                    None => Ok(()),
                };
            }
            if with_state(|state| state.close_epochs.contains_key(window.key))
                && let Err(failure) = self.deny_close(window)
            {
                first_error.get_or_insert(failure.error);
            }
            if with_state(|state| state.window_live_in_tree(window)) {
                let mut state = state.borrow_mut();
                state.hide_window(window.key);
                if state.focused_window == Some(window.key) {
                    state.focused_window = state.first_visible_window();
                }
            }
            match first_error {
                Some(error) => Err(error),
                None => Ok(()),
            }
        })
    }

    /// 向窗口投递一次已接受的文件拖放。
    ///
    /// 路径按给定顺序交给该 activation 在 factory 中注册的 `on_drop` 处理器；
    /// 处理器在 `Phase::Event` 中运行一次，可以写 Store/Signal、排队窗口请求与
    /// 启动任务。重复路径与 Unicode 原样保留，不做去重或规范化。
    ///
    /// 外部 Runtime 的窗口、已关闭/过期的 activation、隐藏窗口、等待关闭确认的
    /// 窗口、空路径与没有处理器的窗口都在进入事件阶段前拒绝。处理器返回的
    /// `Err` 或 panic 不成为入口错误：它们和 flush 失败一起进入返回的
    /// [`TurnReport::errors`]，已提交写入保留。
    ///
    /// `changed` 与 `reveal` 按 turn 开始时的已提交影子与收尾之后比较全部树：
    /// 收尾 flush 发布早先失败 turn 保留的帧同样置位，等值提交与快照不可见
    /// 的状态不置位。拖放没有单一目标树，显露标志合并所有受影响的树。
    pub fn drop_files(
        &mut self,
        window: WindowCtx,
        paths: Vec<PathBuf>,
    ) -> Result<TurnReport, DropError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(DropError::WrongRuntime);
        }
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(DropError::Stale);
            }
            if paths.is_empty() {
                return Err(DropError::Empty);
            }
            if !with_state(|state| state.window_is_visible(window.key)) {
                return Err(DropError::Hidden);
            }
            if with_state(|state| {
                state.close_epochs.contains_key(window.key)
                    || state.pending_parent_for_confirmation(window.key).is_some()
            }) {
                return Err(DropError::Suspended);
            }
            let Some(handler) = with_state(|state| state.drop_handlers.get(window.key).cloned())
            else {
                return Err(DropError::NoHandler);
            };
            with_state(State::begin_turn);
            let _turn = TurnScopeGuard::adopt(Rc::clone(&state));
            let _phase = self.enter_event_phase();
            // 拖放没有单一目标树：收尾与排队 Intent 可能发布任一树的保留
            // 帧并结算焦点，changed 与 reveal 都按 turn 开始时的已提交影子
            // 比较全部树。
            let frames = CommittedFrameBaseline::capture();
            let writes_before = with_state(State::write_witness);
            let revision_before = with_state(|state| state.next_tree_revision);
            let outcome = if self.charge_handler() {
                Ok(HandlerOutcome::Ok)
            } else {
                let mut handler = handler.borrow_mut();
                catch_panic(|| handler(DropEvent::new(window, paths)))
            };
            // 回到 Idle 再收尾：本 turn 排队的 Intent 在收尾里按 FIFO
            // 执行，turn 内重入会被拒绝。guard 在出口恢复进入前的阶段。
            with_state(|state| state.phase = Phase::Idle);
            let mut report = TurnReport::default();
            record_handler_outcome(outcome, &mut report);
            self.finish_turn_committed(&mut report);
            let turn_committed = with_state(|state| state.next_tree_revision) != revision_before;
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since_all();
            if diff.moved || (turn_committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 打开一个 headless 窗口 activation；factory 每次打开都会重新执行。
    ///
    /// 这是 stage-one 的单窗口兼容入口，声明窗口目录后不再可用；
    /// 多窗口使用 [`Runtime::declare_windows`] 与 [`Runtime::show`]。
    /// factory 失败仍消耗 activation，下一次打开使用新一代。
    pub fn open_window(
        &mut self,
        key: &'static str,
        factory: impl Fn(WindowCtx) -> MountResult<MountPlan> + 'static,
    ) -> Result<WindowCtx, WindowError> {
        {
            let state = self.state.borrow();
            if state.session.quitting {
                return Err(WindowError::State("the application session has ended"));
            }
            if state.catalog_declared {
                return Err(WindowError::State(
                    "open_window cannot be used after a catalog is declared",
                ));
            }
            if !state.trees.is_empty() {
                return Err(WindowError::Unsupported(
                    "a second headless window while one is mounted",
                ));
            }
        }
        self.with_diagnostic_window(key, |runtime| runtime.open_window_at(key, factory))
    }

    fn open_window_at(
        &mut self,
        key: &'static str,
        factory: impl Fn(WindowCtx) -> MountResult<MountPlan> + 'static,
    ) -> Result<WindowCtx, WindowError> {
        let state = self.state.clone();
        context::install(&state, || {
            // 失败的窗口挂载回滚本次挂载记录的补丁，不把已释放节点的
            // 记录留给后续消费者。
            let patch_mark = with_state(|state| state.binding_patches.mark());
            // 失败的打开只撤销本次操作追加的暂存错误。
            let pending_mark = with_state(|state| state.turn.pending_errors.len());
            with_state(|state| {
                state.fault = None;
                state.write_error = None;
                state.creation_error = None;
            });
            let (activation_id, owner) = with_state(|state| state.begin_window(key));
            let activation = activation_id.generation();
            let window = WindowCtx::new(state.borrow().id, key, activation, owner, activation_id);
            let plan = with_owner(owner, || {
                let _phase = PhaseGuard::enter(Phase::Setup);
                catch_panic(|| factory(window))
            });
            let plan = match plan {
                Ok(Ok(plan)) => plan,
                Ok(Err(error)) => {
                    with_state(|state| state.binding_patches.rollback(patch_mark));
                    self.abort_open(key, activation, owner, None, pending_mark);
                    return Err(WindowError::Mount(error));
                }
                Err(panic) => {
                    with_state(|state| state.binding_patches.rollback(patch_mark));
                    self.abort_open(key, activation, owner, None, pending_mark);
                    return Err(WindowError::Mount(MountError::Panic(panic)));
                }
            };
            if let Some(id) = with_state(|state| state.missing_command_handler(key)) {
                with_state(|state| state.binding_patches.rollback(patch_mark));
                self.abort_open(key, activation, owner, None, pending_mark);
                return Err(WindowError::Command(CommandError::MissingHandler(id)));
            }
            let tree = match with_tree_context(TreeSlot::Window(key), || {
                self.mount_plan(plan, owner, None)
            }) {
                Ok(tree) => tree,
                Err(error) => {
                    with_state(|state| state.binding_patches.rollback(patch_mark));
                    self.abort_open(key, activation, owner, None, pending_mark);
                    return Err(WindowError::Mount(error));
                }
            };
            if let Some(fault) = with_state(|state| state.fault.take()) {
                with_state(|state| state.binding_patches.rollback(patch_mark));
                self.abort_open(key, activation, owner, Some(tree), pending_mark);
                return Err(WindowError::Mount(MountError::Context {
                    operation: fault.operation,
                    phase: fault.phase,
                }));
            }
            with_state(|state| {
                state.put_tree(
                    TreeSlot::Window(key),
                    MountedTree {
                        nodes: tree,
                        owner,
                        focused: None,
                        focused_id: None,
                        focused_tag: None,
                        settle_before: None,
                        revision: 0,
                        snapshot: RefCell::new(None),
                        published: RefCell::new(None),
                        committed: None,
                    },
                );
                state.mark_tree_changed(TreeSlot::Window(key));
                state.phase = Phase::Idle;
            });
            if let Err(error) = self.refresh_internal() {
                let nodes = with_state(|state| {
                    state
                        .trees
                        .remove(&TreeSlot::Window(key))
                        .map(|tree| tree.nodes)
                });
                self.abort_open(key, activation, owner, nodes, pending_mark);
                return Err(WindowError::Mount(error));
            }
            with_state(|state| state.focused_window = Some(key));
            Ok(window)
        })
    }

    /// 关闭 activation：释放窗口 UI、取消窗口所有权交付；应用级模型保留。
    ///
    /// 参数是待决关闭的确认窗口时按 Deny 结算；参数是有待决 epoch 的父窗口时，
    /// 确认窗口与父窗口作为一组释放，不留悬挂提示。释放 owner 的 cleanup
    /// panic 等诊断归到实际被释放的那个窗口。
    ///
    /// 这条入口绕过目录关闭策略，不调用 close handler。owner cleanup 中隐式
    /// 创建被拒绝时返回 [`WindowError::Creation`]——此时窗口**已经关闭**，
    /// 错误只描述 cleanup 契约违反；cleanup 里并发的 Context/Write 错误以
    /// [`WindowError::Mount`] 返回。三类错误同时出现时按 Creation →
    /// Context → Write 的优先级返回，其余已消费。调用方必须把窗口视为
    /// 已释放，不能重试。
    pub fn close_window(&mut self, window: WindowCtx) -> Result<(), WindowError> {
        self.with_diagnostic_window(window.key(), |runtime| runtime.close_window_inner(window))
    }

    fn close_window_inner(&mut self, window: WindowCtx) -> Result<(), WindowError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(WindowError::WrongRuntime);
        }
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(WindowError::Stale);
            }
            if let Some(parent) =
                with_state(|state| state.pending_parent_for_confirmation(window.key))
            {
                return self.deny_close(parent).map_err(|failure| failure.error);
            }
            if with_state(|state| state.close_epochs.contains_key(window.key)) {
                return self
                    .release_close_group(window.key)
                    .map_err(|failure| failure.error);
            }
            self.close_window_now(window)
        })
    }

    /// 走目录声明的关闭策略；程序化关闭的来源是 [`CloseSource::Programmatic`]。
    pub fn request_close(&mut self, window: WindowCtx) -> Result<(), WindowError> {
        self.request_close_from(window, CloseSource::Programmatic)
    }

    /// 走目录声明的关闭策略：Immediate 直接释放；Confirm 建立或复用 epoch。
    ///
    /// 隐藏的 Confirm 窗口先恢复可见，再走关闭协议，避免不可见的确认提示；
    /// 确认窗口在待决 epoch 中的关闭请求等价于 Deny。关闭 turn 产生的诊断
    /// 按故障位置归属：请求窗口自己的失败归到请求窗口，Deny/Allow 释放的
    /// 确认窗口 cleanup 失败归到确认窗口；挂载确认窗口的诊断归到确认窗口。
    ///
    /// close handler 中隐式创建被拒绝时返回 [`WindowError::Creation`]：epoch
    /// 被撤销，窗口**保持打开**且可继续交互，错误只描述处理器契约违反。
    /// 这与 [`Runtime::close_window`] 的 cleanup 拒绝相反——后者发生在窗口
    /// 已经关闭之后。处理器同时记录 Context/Write 错误时，本入口只返回一个
    /// typed 错误，优先级 Creation → Context → Write；其余错误已消费，不会
    /// 留给之后无关的刷新。处理器自身的创建拒绝走顶层
    /// [`WindowError::Creation`]；[`WindowError::Mount`] 仍可能因确认窗口
    /// 的 show/首帧刷新失败而携带内层 `MountError::Creation`（Pending 分支）。
    ///
    /// close handler panic 被 contain 为
    /// [`CloseError::HandlerPanicked`]：epoch 撤销、窗口保持打开，panic 前
    /// 已提交的写入仍在这个关闭 turn 内 flush。该错误携带的 [`TurnReport`]
    /// 首项是同一个 `HandlerPanicked`，其后按固定顺序是：处理器创建拒绝、
    /// 处理器 Context/Write、处理器预算、首个 flush 失败、收尾残留
    /// Context/Write、收尾暂存的焦点/blur 处理器结果与创建拒绝、结构写入
    /// 标记、绑定 fault、cleanup panic、多树其余失败与收尾预算。关闭入口
    /// 运行在既有 turn 内（内部路径）时，处理器创建拒绝与处理器预算留给
    /// 外层 turn，Context/Write 经收尾通道进入本报告。非 panic 的关闭结果
    /// 仍只走 `WindowError` 通道。
    ///
    /// 可由诊断承载的失败（`Creation`、`Mount`、`Close`）同时记录为
    /// [`RuntimeDiagnostic::WindowRequestFailed`]；`Pending` 关闭没有显示
    /// 确认窗口时改用 [`RuntimeDiagnostic::CloseConfirmationNotShown`]。
    /// Deny 的焦点恢复失败与确认窗口 cleanup 失败可以同时发生：确认窗口的
    /// 错误保持返回并记录的优先级，焦点失败在发生处记录为父窗口的诊断，
    /// 两条失败各自恰好记录一次。原生宿主据此继续消息循环，headless
    /// 调用方仍从返回值读取 typed 错误。
    pub fn request_close_from(
        &mut self,
        window: WindowCtx,
        source: CloseSource,
    ) -> Result<(), WindowError> {
        let result = self.with_diagnostic_window(window.key(), |runtime| {
            runtime.request_close_from_inner(window, source)
        });
        match result {
            Ok(()) => Ok(()),
            Err(failure) => {
                self.record_request_failure(Some(failure.window), &failure.error);
                Err(failure.error)
            }
        }
    }

    fn request_close_from_inner(
        &mut self,
        window: WindowCtx,
        source: CloseSource,
    ) -> Result<(), CloseFailure> {
        let state = self.state.clone();
        let at_source = |error| CloseFailure::at(window.key(), error);
        if window.runtime != state.borrow().id {
            return Err(at_source(WindowError::WrongRuntime));
        }
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(at_source(WindowError::Stale));
            }
            if let Some(parent) =
                with_state(|state| state.pending_parent_for_confirmation(window.key))
            {
                return self.deny_close(parent);
            }
            let Some(policy) = with_state(|state| {
                state
                    .catalog
                    .get(window.key)
                    .map(|entry| entry.spec.policy())
            }) else {
                return Err(at_source(WindowError::UnknownWindow(window.key)));
            };
            if policy == ClosePolicy::Confirm {
                if !with_state(|state| state.window_is_visible(window.key)) {
                    self.show(window.key).map_err(at_source)?;
                }
                if let Some(confirmation) = with_state(|state| {
                    state
                        .close_epochs
                        .get(window.key)
                        .map(|epoch| epoch.confirmation)
                }) {
                    // 确认窗口的 factory/首帧失败仍归到发起关闭的窗口：
                    // 它描述的是这次关闭请求，而不是确认窗口自己的 cleanup。
                    self.show(confirmation).map_err(at_source)?;
                    return Ok(());
                }
                return self.begin_confirm_close(window, source);
            }
            self.close_window_now(window).map_err(at_source)
        })
    }

    /// 确认窗口的工厂读取父窗口当前关闭请求。
    pub fn confirmation_request(
        &self,
        window: WindowCtx,
    ) -> Result<Option<CloseRequest>, WindowError> {
        let state = self.state.borrow();
        if window.runtime != state.id {
            return Err(WindowError::WrongRuntime);
        }
        state.close_request_for(window)
    }

    /// 窗口当前是否接收输入；待决关闭的父窗口在 Deny/Allow 前保持挂起。
    pub fn window_accepts_input(&self, window: WindowCtx) -> bool {
        let state = self.state.borrow();
        window.runtime == state.id
            && state.window_is_live(window.key, window.activation, window.owner)
            && state.window_accepts_input(window.key)
    }

    /// 注册应用级命令处理器；必须在运行时打开窗口或挂载根树之前调用。
    ///
    /// 应用级处理器不依赖 activation，窗口全部关闭后仍可派发。托盘与共享
    /// 动作使用 [`Runtime::dispatch_app_command`]；窗口目标派发只在窗口没有
    /// 注册同一 id 时回退到这里。返回 `()`、`Result<(), E>` 或
    /// [`HandlerOutcome`]；`Err` 与 panic 进入派发返回的 `TurnReport::errors`。
    /// 重复 id 与启动后注册都返回 typed error，不覆盖已有处理器。
    pub fn on_app_command<R>(
        &mut self,
        id: &'static str,
        mut handler: impl FnMut(&mut CommandEvent) -> R + 'static,
    ) -> Result<(), CommandError>
    where
        R: crate::view::IntoHandlerOutcome,
    {
        let mut state = self.state.borrow_mut();
        if state.runtime_started() {
            return Err(CommandError::RegistrationClosed);
        }
        if state.app_command_handlers.contains_key(id) {
            return Err(CommandError::AlreadyRegistered(id));
        }
        state.app_command_handlers.insert(
            id,
            Rc::new(std::cell::RefCell::new(Box::new(
                move |event: &mut CommandEvent| handler(event).into_handler_outcome(),
            ))),
        );
        Ok(())
    }

    /// 声明应用托盘；每个 Runtime 一次，必须在运行时启动前调用。
    ///
    /// 菜单命令由应用级处理器承接；宿主启动时用
    /// [`Runtime::missing_tray_handler`] 校验每个命令都有处理器。tooltip、
    /// 重复命令 id、快捷键与菜单上限在这里校验，失败不保留声明。
    pub fn declare_tray(&mut self, tray: TraySpec) -> Result<(), TrayError> {
        let mut state = self.state.borrow_mut();
        if state.tray.is_some() {
            return Err(TrayError::AlreadyDeclared);
        }
        if state.runtime_started() {
            return Err(TrayError::RegistrationClosed);
        }
        tray.validate()?;
        state.tray = Some(tray);
        Ok(())
    }

    /// 应用托盘声明；没有声明时为 `None`。宿主在启动时读取。
    pub fn tray(&self) -> Option<TraySpec> {
        self.state.borrow().tray.clone()
    }

    /// 托盘菜单声明但还没有应用级处理器的第一个命令 id。
    ///
    /// 宿主在创建图标前调用；没有托盘声明或全部命令都有处理器时返回
    /// `None`。
    pub fn missing_tray_handler(&self) -> Option<&'static str> {
        let state = self.state.borrow();
        state
            .tray
            .as_ref()?
            .first_missing_handler(|id| state.app_command_handler(id).is_some())
    }

    /// 声明最后一个窗口关闭后的会话策略；每个 Runtime 一次。
    ///
    /// 必须在首个窗口打开或根树挂载之前调用。未声明时使用
    /// [`SessionPolicy::QuitOnLastClose`]；`StayResident` 的原生宿主要求同时
    /// 声明托盘，否则 `zenui-windows` 的 `Host::open` 拒绝启动。
    pub fn declare_session(&mut self, policy: SessionPolicy) -> Result<(), SessionError> {
        let mut state = self.state.borrow_mut();
        if state.session.declared {
            return Err(SessionError::AlreadyDeclared);
        }
        if state.runtime_started() {
            return Err(SessionError::RegistrationClosed);
        }
        state.session.policy = policy;
        state.session.declared = true;
        Ok(())
    }

    /// 当前应用会话策略；未声明时为 [`SessionPolicy::QuitOnLastClose`]。
    pub fn session_policy(&self) -> SessionPolicy {
        self.state.borrow().session.policy
    }

    /// 应用会话的 Copy handle；可在命令处理器中捕获并排队 show/quit。
    pub fn session(&self) -> SessionCtx {
        SessionCtx::new(self.state.borrow().id)
    }

    /// 应用会话是否仍在运行；显式退出后为 `false`。
    ///
    /// 关闭最后一个窗口是否结束宿主会话由 [`Runtime::session_policy`] 决定；
    /// Runtime 本身仍可由嵌入方重新打开窗口，除非已经显式退出。
    pub fn session_alive(&self) -> bool {
        !self.state.borrow().session.quitting
    }

    /// 通过窗口的静态菜单派发一个命令。
    ///
    /// 菜单栏、快捷键、上下文菜单与辅助技术共用这条路径。处理器在
    /// `Phase::Event` 中恰好运行一次，可以写 Store/Signals 并排队窗口请求；
    /// 窗口已关闭、隐藏、等待关闭确认或属于另一个 Runtime 时返回 typed
    /// error。处理器返回的 `Err` 与 panic 不成为入口错误：它们和 flush 失败
    /// 一起进入返回的 [`TurnReport::errors`]，已提交写入保留。
    ///
    /// 窗口没有为 `id` 注册处理器时回退到应用级处理器，事件暴露目标窗口。
    /// `CommandSource::Tray` 从不运行窗口处理器，只查找应用级处理器。
    ///
    /// `changed` 与 `reveal` 按 turn 开始时的已提交影子与收尾之后比较全部树：
    /// 收尾或排队 Intent 发布早先失败 turn 保留的帧同样置位，等值提交与快照
    /// 不可见的状态不置位。命令没有单一目标树，显露标志合并所有受影响的树。
    pub fn dispatch_command(
        &mut self,
        window: WindowCtx,
        id: &'static str,
        source: CommandSource,
    ) -> Result<TurnReport, CommandError> {
        self.dispatch_command_on(window, id, source, None)
    }

    /// 与 [`Runtime::dispatch_command`] 相同，并携带可选的上下文目标节点。
    ///
    /// `target` 必须是这个窗口里仍然存活的 Node ID；菜单栏与快捷键通常不传
    /// 目标，上下文菜单与辅助动作用它表达被操作的元素。
    pub fn dispatch_command_on(
        &mut self,
        window: WindowCtx,
        id: &'static str,
        source: CommandSource,
        target: Option<NodeId>,
    ) -> Result<TurnReport, CommandError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(CommandError::WrongRuntime);
        }
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(CommandError::Stale);
            }
            let window_handler = with_state(|state| state.command_handler(window.key, id));
            let app_handler = with_state(|state| state.app_command_handler(id));
            // 托盘动作不归任何 activation 所有；窗口来源先用自己的 activation
            // 处理器，只有它没有注册同一 id 时才回退到应用级表。
            let (handler, from_app) = if source == CommandSource::Tray {
                (app_handler.ok_or(CommandError::MissingHandler(id))?, true)
            } else if let Some(handler) = window_handler {
                (handler, false)
            } else if let Some(handler) = app_handler {
                (handler, true)
            } else if with_state(|state| state.menu_declares(window.key, id)) {
                return Err(CommandError::MissingHandler(id));
            } else {
                return Err(CommandError::UnknownCommand(id));
            };
            if source != CommandSource::Tray {
                if !with_state(|state| state.window_is_visible(window.key)) {
                    return Err(CommandError::Hidden);
                }
                if with_state(|state| state.close_epochs.contains_key(window.key)) {
                    return Err(CommandError::Suspended);
                }
            }
            if let Some(target) = target {
                let valid = with_state(|state| {
                    state.node_status(target) == NodeStatus::Live
                        && state
                            .element_slot(target)
                            .and_then(|element| state.tree_for_element(element))
                            == Some(TreeSlot::Window(window.key))
                });
                if !valid {
                    return Err(CommandError::InvalidTarget(target));
                }
            }

            let event = if from_app {
                CommandEvent::new(source, target).with_window(window)
            } else {
                CommandEvent::new(source, target)
            };
            self.run_command_handler(handler, event)
        })
    }

    /// 派发应用级命令；没有窗口时也能运行。
    ///
    /// 只查找应用级处理器，从不回退到窗口处理器。`target` 必须是存活的
    /// activation：另一个 Runtime 返回 [`CommandError::WrongRuntime`]，关闭或
    /// 被新一代替换的 activation 返回 [`CommandError::Stale`]，不运行处理器。
    /// 隐藏与等待关闭确认的窗口仍是合法目标，托盘可借此恢复或关闭窗口。
    ///
    /// 目标窗口通过 [`CommandEvent::window`] 暴露；处理器可以排队
    /// show/hide/close 请求，由 [`Runtime::apply_window_requests`] 结算。
    ///
    /// `changed` 与 `reveal` 与 [`Runtime::dispatch_command`] 相同，按已提交
    /// 影子比较全部树；没有挂载界面时的写入不产生帧，报告保持未改变。
    pub fn dispatch_app_command(
        &mut self,
        id: &'static str,
        source: CommandSource,
        target: Option<WindowCtx>,
    ) -> Result<TurnReport, CommandError> {
        let state = self.state.clone();
        if target.is_some_and(|target| target.runtime != state.borrow().id) {
            return Err(CommandError::WrongRuntime);
        }
        context::install(&state, || {
            if let Some(target) = target
                && !with_state(|state| {
                    state.window_is_live(target.key, target.activation, target.owner)
                })
            {
                return Err(CommandError::Stale);
            }
            let handler = with_state(|state| state.app_command_handler(id))
                .ok_or(CommandError::MissingHandler(id))?;
            self.run_command_handler(handler, CommandEvent::for_app(source, target))
        })
    }

    /// 在 Event 阶段运行一个处理器并提交结果；`Err` 与 panic 进入 turn 报告。
    fn run_command_handler(
        &mut self,
        handler: CommandHandler,
        mut event: CommandEvent,
    ) -> Result<TurnReport, CommandError> {
        with_state(State::begin_turn);
        let _turn = TurnScopeGuard::adopt(Rc::clone(&self.state));
        let mut close_source = CloseSourceGuard::enter(CloseSource::Command);
        let _phase = self.enter_event_phase();
        // 窗口命令没有单一目标树：收尾与排队 Intent 可能发布任一树的保留
        // 帧并结算焦点，changed 与 reveal 都按 turn 开始时的已提交影子比较
        // 全部树。
        let frames = CommittedFrameBaseline::capture();
        let writes_before = with_state(State::write_witness);
        let revision_before = with_state(|state| state.next_tree_revision);
        let outcome = if self.charge_handler() {
            Ok(HandlerOutcome::Ok)
        } else {
            let mut handler = handler.borrow_mut();
            catch_panic(|| handler(&mut event))
        };
        // 收尾 drain 的排队 Intent 是独立 turn：关闭来源与阶段一样先恢复，
        // 不能把命令 handler 的来源继承给嵌套关闭请求。guard 在出口兜住
        // unwind；显式恢复后它不再覆盖收尾期间的设置。
        close_source.restore();
        // 回到 Idle 再收尾：本 turn 排队的 Intent 在收尾里按 FIFO 执行，
        // turn 内重入会被拒绝。
        with_state(|state| state.phase = Phase::Idle);
        let mut report = TurnReport::default();
        record_handler_outcome(outcome, &mut report);
        if self.tree_keys().is_empty() {
            if let Err(error) = self.finish_command_without_ui() {
                report.push_error(turn_error_from_mount(error));
            }
            self.drain_turn_state(&mut report);
            // 没有树时处理器同样可能排队 Intent（例如测试或宿主注入）；
            // 公开命令入口结束前按 FIFO 执行，目标失效按正常竞态忽略。
            self.drain_queued_intents(&mut report);
        } else {
            self.finish_turn_committed(&mut report);
        }
        let turn_committed = with_state(|state| state.next_tree_revision) != revision_before;
        let handler_wrote = with_state(State::write_witness) != writes_before;
        let diff = frames.diff_since_all();
        if diff.moved || (turn_committed && handler_wrote) {
            report.mark_changed();
        }
        report.merge_reveal(diff.reveal);
        Ok(report)
    }

    /// 结算 UI 处理器排队的窗口请求与关闭回复，返回已应用的数量。
    ///
    /// 原生宿主在每条输入消息与每次任务交付后自动调用；headless 驱动在
    /// 派发事件后调用。来源窗口在结算前关闭时请求被静默丢弃；其余错误
    /// 继续应用后续动作，再返回第一个错误。可由诊断承载的契约失败同时写入
    /// [`RuntimeDiagnostic::WindowRequestFailed`]（确认窗口缺失时为
    /// [`RuntimeDiagnostic::CloseConfirmationNotShown`]）；关闭回复按实际
    /// 发生故障的窗口归属，组内确认窗口的 cleanup 失败记到确认窗口，
    /// Deny 回复的焦点恢复失败记到父窗口（两条同时失败时各自记录一次）。
    /// 宿主据此继续消息循环而不是结束会话。关闭处理器可能在结算中要求
    /// 显示确认窗口，因此 Confirm 的 request_close 内部也会结算这些 show
    /// 请求。
    pub fn apply_window_requests(&mut self) -> Result<usize, WindowError> {
        let replies = std::mem::take(&mut self.state.borrow_mut().close_replies);
        let mut applied = 0;
        let mut first_error = None;
        for reply in replies {
            match self.apply_close_reply(reply) {
                Ok(()) => applied += 1,
                Err(failure) => {
                    if matches!(failure.error, WindowError::Stale) {
                        continue;
                    }
                    self.record_request_failure(Some(failure.window), &failure.error);
                    first_error.get_or_insert(failure.error);
                }
            }
        }
        let settled = self.settle_show_requests(true);
        applied += settled.applied;
        if let Some(error) = settled.first_error {
            first_error.get_or_insert(error);
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(applied),
        }
    }

    /// 结算 UI 处理器排队的会话动作，返回已应用的数量。
    ///
    /// 原生宿主在窗口请求之后调用；headless 驱动在同一 turn 的
    /// [`Runtime::apply_window_requests`] 之后调用。`Show` 按目录键重新打开
    /// 已关闭窗口；`Quit` 关闭全部 activation 并拒绝之后的窗口打开，排在同
    /// 一批次 `Quit` 之后的动作随之丢弃。显式退出不运行逐窗口的关闭确认。
    ///
    /// `Quit` 之前的动作按排队顺序应用；单个动作失败时继续应用后续动作，
    /// 再返回第一个错误。窗口契约失败同时记录为诊断，宿主继续消息循环；
    /// `Quit` 仍按其显式语义结束会话。
    pub fn apply_session_requests(&mut self) -> Result<usize, SessionError> {
        let requests = std::mem::take(&mut self.state.borrow_mut().session.requests);
        let mut applied = 0;
        let mut first_error = None;
        for action in requests {
            if !self.session_alive() {
                // quit 已在应用过程中结束会话；同一批次的后续动作不再有目标。
                break;
            }
            match action {
                SessionAction::Show(key) => {
                    if let Err(error) = self.show(key) {
                        self.record_request_failure(Some(key), &error);
                        first_error.get_or_insert(SessionError::Window(error));
                    } else {
                        applied += 1;
                    }
                }
                SessionAction::Quit => {
                    match self.quit() {
                        Ok(()) => applied += 1,
                        Err(error) => {
                            if let SessionError::Window(error) = &error {
                                self.record_request_failure(None, error);
                            }
                            first_error.get_or_insert(error);
                        }
                    }
                    break;
                }
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(applied),
        }
    }

    /// 显式结束应用会话：关闭全部窗口并拒绝之后的窗口打开。
    ///
    /// 这是不可撤销的会话动作；应用需要确认时应在调用前完成。待决关闭 epoch
    /// 与关闭确认窗口随所属窗口一起释放，不调用新的关闭处理器。窗口请求与
    /// 尚未结算的会话动作被丢弃，模型与外观保留在 Runtime 中。
    ///
    /// 窗口释放后应用 owner（slot 0）也随会话释放：`Runtime::setup`、根
    /// factory 与 `app_owner()` 上登记的 cleanup 在这里恰好运行一次，随后
    /// 释放应用级 Signal/Memo。窗口关闭不会释放应用 owner；只有 quit 会。
    pub fn quit(&mut self) -> Result<(), SessionError> {
        let state = self.state.clone();
        context::install(&state, || {
            if with_state(|state| state.session.quitting) {
                return Ok(());
            }
            with_state(|state| state.session.quitting = true);
            {
                let mut state = self.state.borrow_mut();
                state.window_requests.clear();
                state.session.requests.clear();
            }
            // 目录窗口与 stage-one 的 open_window 都登记在同一个激活表里；
            // quit 不能只关闭目录条目，否则未声明的 activation 会在退出后保留。
            let contexts: Vec<WindowCtx> = {
                let state = self.state.borrow();
                state
                    .windows
                    .keys()
                    .filter_map(|key| state.window_ctx(key))
                    .collect()
            };
            let mut first_error = None;
            for window in contexts {
                match self.close_window(window) {
                    Ok(()) | Err(WindowError::Stale) => {}
                    Err(error) => {
                        first_error.get_or_insert(SessionError::Window(error));
                    }
                }
            }
            // 无窗口根挂载没有逐窗口 close 路径；会话结束时它同样随应用
            // owner 释放。先释放节点，再释放 owner，保持与窗口关闭相同的
            // 子 owner 先于父 owner 的顺序。
            let root = with_state(|state| state.trees.remove(&TreeSlot::Root));
            if let Some(MountedTree { mut nodes, .. }) = root {
                self.release_nodes(&mut nodes);
                with_state(|state| state.drop_tree_binding_table(TreeSlot::Root));
            }
            // 应用 owner 随会话结束释放：`Runtime::setup`、根 factory 与
            // `app_owner()` 上登记的 cleanup 在这里恰好运行一次（quit
            // 幂等），并在 Signal/Memo 释放之前读取它们。
            with_state(|state| state.dispose_owner(0));
            // 应用 owner cleanup 的契约违反走会话通道；窗口错误优先。
            // cleanup 回调自身的 panic 已被释放批次收敛为诊断。
            let (creation, fault, write_error) = with_state(|state| {
                (
                    state.creation_error.take(),
                    state.fault.take(),
                    state.write_error.take(),
                )
            });
            let cleanup_error = creation
                .map(WindowError::Creation)
                .or_else(|| fault.map(|fault| WindowError::Mount(State::context_error(fault))))
                .or_else(|| write_error.map(|error| WindowError::Mount(MountError::Write(error))));
            if let Some(error) = cleanup_error {
                first_error.get_or_insert(SessionError::Window(error));
            }
            match first_error {
                Some(error) => Err(error),
                None => Ok(()),
            }
        })
    }

    fn apply_close_reply(&mut self, reply: CloseReplyRequest) -> Result<(), CloseFailure> {
        let parent = reply.request.parent.key();
        let valid = {
            let state = self.state.borrow();
            state
                .close_epochs
                .get(reply.request.parent.key)
                .is_some_and(|epoch| {
                    epoch.id == reply.request.epoch
                        && epoch.parent == reply.request.parent
                        && epoch.reply == Some(reply.reply)
                })
        };
        if !valid {
            return Err(CloseFailure::at(parent, WindowError::Stale));
        }
        match reply.reply {
            CloseReply::Allow => self.release_close_group(parent),
            CloseReply::Deny => self.deny_close(reply.request.parent),
        }
    }

    /// 结算排队窗口请求；`record_failures` 为假时，非 `Close` 失败由调用方的
    /// 关闭入口统一记录。
    ///
    /// `Close` 动作的失败一律不在这里记录：`request_close_from` 已经把它记到
    /// 实际关闭失败的窗口（可能是关闭处理器里嵌套的另一扇窗口）。判断依据
    /// 是动作而不是错误变体——确认窗口的挂载失败是 `Mount`，但仍是那次关闭
    /// 请求的失败。
    fn settle_show_requests(&mut self, record_failures: bool) -> SettledWindowRequests {
        let requests = std::mem::take(&mut self.state.borrow_mut().window_requests);
        let mut applied = 0;
        let mut first_error = None;
        let mut first_non_close_error = None;
        for request in requests {
            let action = request.action;
            let window = match action {
                WindowAction::Show(key) => key,
                WindowAction::Hide | WindowAction::Close => request.from.key(),
            };
            match self.apply_window_request(request) {
                Ok(()) => applied += 1,
                Err(WindowError::Stale) => {}
                Err(error) => {
                    // 关闭协议的失败由 `request_close_from` 的入口统一记录；
                    // 在这里再记一次会让同一次失败出现两条诊断。
                    if !matches!(action, WindowAction::Close) {
                        first_non_close_error.get_or_insert_with(|| error.clone());
                        if record_failures {
                            self.record_request_failure(Some(window), &error);
                        }
                    }
                    first_error.get_or_insert(error);
                }
            }
        }
        SettledWindowRequests {
            applied,
            first_error,
            first_non_close_error,
        }
    }

    fn apply_window_request(&mut self, request: WindowRequest) -> Result<(), WindowError> {
        let source_live = self.state.borrow().window_live_in_tree(request.from);
        if !source_live {
            return Err(WindowError::Stale);
        }
        match request.action {
            WindowAction::Show(key) => self.show(key).map(|_| ()),
            WindowAction::Hide => self.hide(request.from),
            WindowAction::Close => self.request_close_from(
                request.from,
                request.close_source.unwrap_or(CloseSource::Programmatic),
            ),
        }
    }

    /// 创建 pending epoch、挂起父窗口输入并调用注册的 close handler。
    ///
    /// handler 通过 `request_show` 显示目录声明的确认窗口；这里立即结算这些
    /// show 请求并验证确认窗口可见，失败时绝不回退为 Allow。
    fn begin_confirm_close(
        &mut self,
        window: WindowCtx,
        source: CloseSource,
    ) -> Result<(), CloseFailure> {
        let state = self.state.clone();
        let at_window = |error| CloseFailure::at(window.key(), error);
        context::install(&state, || {
            // 关闭入口只报告本次调用产生的错误。其它操作（例如失败的结构
            // 刷新）留下的 fault/write/creation 旁路必须先清掉，否则一次
            // 干净的关闭会被陈旧拒绝误判为失败，确认窗口永远不出现。
            with_state(|state| {
                state.fault = None;
                state.write_error = None;
                state.creation_error = None;
            });
            let handler = self
                .state
                .borrow()
                .close_handlers
                .get(window.key)
                .cloned()
                .ok_or_else(|| at_window(WindowError::Close(CloseError::MissingHandler)))?;
            let confirmation = self
                .state
                .borrow()
                .confirmation_window(window.key)
                .ok_or_else(|| {
                    at_window(WindowError::Close(CloseError::ConfirmationNotDeclared))
                })?;
            let stale = self.state.borrow().window_ctx(confirmation);
            if let Some(stale) = stale {
                // 陈旧确认窗口的 cleanup 故障属于那扇窗口；其余关闭协议
                // 失败描述的是这次关闭请求，归到发起关闭的窗口。
                self.close_window(stale)
                    .map_err(|error| CloseFailure::at(confirmation, error))?;
            }

            let request = {
                let mut state = self.state.borrow_mut();
                let epoch = state.next_close_epoch;
                state.next_close_epoch += 1;
                let focus = state
                    .focused_in(TreeSlot::Window(window.key))
                    .map(|element| state.elements[element].id);
                state.close_epochs.insert(
                    window.key,
                    CloseEpoch {
                        id: epoch,
                        parent: window,
                        confirmation,
                        focus,
                        reply: None,
                    },
                );
                CloseRequest::new(state.id, window, epoch)
            };
            let queued_before = self.state.borrow().window_requests.len();
            let outcome = self.invoke_close_handler(
                window,
                &handler,
                CloseEvent::new(request, source),
                queued_before,
            );
            // 关闭处理器里的隐式创建被拒绝：窗口保持打开，错误由关闭调用方读取。
            // 同时取走并发的 Context/Write 错误：关闭入口只有单一 typed 错误
            // 通道，不能把其余错误留给之后无关的刷新。无论处理器正常返回还是
            // panic，都先取走三类旁路：panic 分支同样不能把它们留在 State。
            let (creation, fault, write_error) = with_state(|state| {
                (
                    state.creation_error.take(),
                    state.fault.take(),
                    state.write_error.take(),
                )
            });
            let outcome = match outcome {
                Ok(outcome) => outcome,
                Err(error) => {
                    // 关闭 turn 已把处理器的创建拒绝与 Context/Write 旁路
                    // 并入 `HandlerPanicked.report`（panic 分支连收尾残留也
                    // 会折叠），这里在现有路径上必然为空。防御性地逐条暂存
                    // 而不是丢弃：关闭入口运行在既有 turn 内（owned=false）
                    // 时记录会带外层 turn 的 epoch；关闭 turn 已结束时记录为
                    // epoch 0，由下一次普通 turn 报告。两种结果都比一次关闭
                    // 错误静默吞掉同轮 typed 失败更可诊断。
                    if let Some(creation) = creation {
                        with_state(|state| {
                            state.record_pending_mount_error(MountError::Creation(creation));
                        });
                    }
                    if let Some(fault) = fault {
                        with_state(|state| {
                            state.record_pending_mount_error(State::context_error(fault));
                        });
                    }
                    if let Some(error) = write_error {
                        with_state(|state| {
                            state.record_pending_mount_error(MountError::Write(error));
                        });
                    }
                    return Err(at_window(error));
                }
            };
            if let Some(error) = creation {
                let error = self.reject_close_handler(
                    window.key,
                    queued_before,
                    WindowError::Creation(error),
                );
                return Err(at_window(error));
            }
            if let Some(fault) = fault {
                let error = self.reject_close_handler(
                    window.key,
                    queued_before,
                    WindowError::Mount(State::context_error(fault)),
                );
                return Err(at_window(error));
            }
            if let Some(error) = write_error {
                let error = self.reject_close_handler(
                    window.key,
                    queued_before,
                    WindowError::Mount(MountError::Write(error)),
                );
                return Err(at_window(error));
            }

            // 显式 `request.allow()/deny()` 优先于返回值；关闭 turn 内排队的
            // 确认窗口 show 随决定一起失效。
            if let Some(reply) = self.take_handler_reply(window, request, confirmation) {
                return match reply {
                    CloseReply::Allow => self.release_close_group(window.key),
                    CloseReply::Deny => self.deny_close(window),
                };
            }

            match outcome {
                CloseOutcome::Allow => {
                    self.discard_confirmation_requests(confirmation);
                    self.release_close_group(window.key)
                }
                CloseOutcome::Deny => {
                    self.discard_confirmation_requests(confirmation);
                    self.deny_close(window)
                }
                CloseOutcome::Pending => {
                    // 结算关闭 turn 内排队的请求。`Close` 动作的失败已经由
                    // 自己的 `request_close_from` 入口记录；只有非关闭动作的
                    // 失败还需要父窗口承担，并由外层入口再记录一次。
                    let settled = self.settle_show_requests(false);
                    let shown = with_state(|state| state.window_is_visible(confirmation));
                    if let Some(error) = settled.first_non_close_error {
                        self.abort_close_epoch(window.key, queued_before);
                        self.close_visible_confirmation(confirmation);
                        return Err(at_window(error));
                    }
                    if !shown {
                        // Pending 但没有可见确认窗口：fail closed，按 Deny 结算。
                        // 嵌套关闭的失败不能解释父窗口为什么失败关闭；父窗口
                        // 自己的失败是声明的确认窗口没有出现。
                        self.deny_close(window)?;
                        return Err(at_window(WindowError::Close(
                            CloseError::ConfirmationNotShown,
                        )));
                    }
                    Ok(())
                }
            }
        })
    }

    /// 处理器契约错误拒绝关闭时撤销 epoch，并 flush 已提交的写入。
    ///
    /// 关闭协议错误不改变已提交模型：处理器在拒绝前完成的 Store/Signal 写入
    /// 仍要在同一个关闭 turn 内结算，不能因为返回值是 `Err` 就留到下一次
    /// 无关刷新。flush 自身的失败不覆盖关闭协议的主错误，并且**故意不再
    /// 上报**：关闭入口只有单一 typed 错误通道，调用方已经拿到 handler 的
    /// 拒绝；被丢弃的 flush 错误不写回全局通道，也不污染下一次刷新。
    fn reject_close_handler(
        &mut self,
        key: &'static str,
        queued_before: usize,
        error: WindowError,
    ) -> WindowError {
        self.abort_close_epoch(key, queued_before);
        let _ = self.finish_command();
        error
    }

    /// 丢弃 handler 为确认窗口排队的 show；已经显式回复时不再打开它。
    fn discard_confirmation_requests(&mut self, confirmation: &'static str) {
        with_state(|state| {
            state.window_requests.retain(
                |queued| !matches!(queued.action, WindowAction::Show(key) if key == confirmation),
            );
        });
    }

    /// 在 Event 阶段调用 close handler；panic 时撤销 epoch 并报告失败。
    ///
    /// panic 前的已提交写入仍在这个关闭 turn 内 flush。关闭处理器没有
    /// `HandlerOutcome` 通道，panic 仍以 [`CloseError::HandlerPanicked`]
    /// 作为入口错误；该错误的 `report` 携带同一个 panic 与本次收尾的
    /// typed 错误，顺序固定为：panic → 处理器创建拒绝 → 处理器 Context →
    /// 处理器 Write → 处理器预算 → 首个 flush 失败 → 收尾残留 Context →
    /// 收尾残留 Write → 收尾暂存的焦点/blur 处理器结果与创建拒绝 →
    /// 结构写入标记 → 绑定 fault → cleanup panic → 多树其余失败 → 收尾
    /// 预算。`changed` 与普通 turn 一样按已提交帧与处理器写入证据判定。
    /// 关闭入口运行在既有 turn 内时，处理器创建拒绝与处理器预算留给外层
    /// turn，Context/Write 经收尾通道进入本报告。
    fn invoke_close_handler(
        &mut self,
        window: WindowCtx,
        handler: &CloseHandler,
        event: CloseEvent,
        queued_before: usize,
    ) -> Result<CloseOutcome, WindowError> {
        let frames = CommittedFrameBaseline::capture();
        let writes_before = with_state(State::write_witness);
        let budget_before = with_state(|state| state.turn.budget_exceeded);
        // 关闭处理器运行在 Event 阶段；guard 在 panic 展开时也恢复进入前的
        // 阶段。这里不经过 `enter_event_phase`：那个入口还会清掉已记录的
        // fault/write 旁路，而本入口要保留处理器之前可能已经写入的通道。
        let outcome = {
            let _phase = PhaseGuard::enter(Phase::Event);
            catch_panic(|| handler(event))
        };
        match outcome {
            Ok(outcome) => Ok(outcome),
            Err(panic) => {
                self.abort_close_epoch(window.key, queued_before);
                // 处理器在 turn 作用域之外运行：`begin_turn` 会清空
                // `creation_error` 与预算标记，必须先取走处理器产生的
                // typed 旁路，否则隐式创建拒绝会被静默丢弃。fault/write
                // 先取走也能让收尾 flush 不被 `finish_command_without_ui`
                // 提前短路，保证 panic 前的写入照常提交。
                let owned = with_state(|state| !state.turn.active);
                let (creation, fault, write_error, exceeded) = if owned {
                    with_state(|state| {
                        (
                            state.creation_error.take(),
                            state.fault.take(),
                            state.write_error.take(),
                            // `begin_turn` 会清零预算标记，必须在这里取走；
                            // 只认本次处理器新设置的溢出。
                            !budget_before && std::mem::take(&mut state.turn.budget_exceeded),
                        )
                    })
                } else {
                    (None, None, None, false)
                };
                if owned {
                    with_state(State::begin_turn);
                }
                let mut report = TurnReport::default();
                report.push_error(TurnError::HandlerPanicked(panic.clone()));
                if owned {
                    if let Some(error) = creation {
                        report.push_error(TurnError::Creation(error));
                    }
                    if let Some(fault) = fault {
                        report.push_error(turn_error_from_mount(State::context_error(fault)));
                    }
                    if let Some(error) = write_error {
                        report.push_error(turn_error_from_mount(MountError::Write(error)));
                    }
                    if exceeded {
                        report.push_error(TurnError::BudgetExceeded(TurnBudget::DEFAULT));
                    }
                }
                let finish = self.finish_command_changed();
                let committed = finish.committed;
                if let Some(error) = finish.error {
                    report.push_error(turn_error_from_mount(error));
                    // 收尾的入口错误只取走 fault/write 中的一条（Context 优先），
                    // 失败的树刷新还会把次要 fault/write 写回 State。与普通焦点
                    // turn 相同，在同一报告里、且在 drain 组之前结算残留通道；
                    // 留给后续入口只会把同轮 typed 失败归到无关刷新/下一 turn。
                    self.report_residual_flush_errors(&mut report);
                }
                if owned {
                    // 只收走这个关闭 turn 的记录；公开刷新为下一次普通
                    // turn 暂存的 handler 错误不能被关闭错误认领。
                    let epoch = with_state(|state| state.turn.epoch);
                    self.drain_turn_state_for_epoch(&mut report, epoch);
                }
                let handler_wrote = with_state(State::write_witness) != writes_before;
                let diff = frames.diff_since(None);
                if diff.moved || (committed && handler_wrote) {
                    report.mark_changed();
                }
                Err(WindowError::Close(CloseError::HandlerPanicked {
                    window: window.key(),
                    panic,
                    report,
                }))
            }
        }
    }

    /// 取走处理器在调用期间排队的立即回复，并丢弃它要求显示的陈旧确认窗口。
    fn take_handler_reply(
        &mut self,
        window: WindowCtx,
        request: CloseRequest,
        confirmation: &'static str,
    ) -> Option<CloseReply> {
        let reply = with_state(|state| {
            state
                .close_epochs
                .get(window.key)
                .and_then(|epoch| epoch.reply)
        })?;
        with_state(|state| {
            state.close_replies.retain(|queued| {
                queued.request.epoch != request.epoch || queued.request.parent != window
            });
            state.window_requests.retain(|queued| {
                !matches!(
                    queued.action,
                    WindowAction::Show(key) if key == confirmation
                )
            });
        });
        Some(reply)
    }

    fn abort_close_epoch(&mut self, parent: &'static str, queued_before: usize) {
        with_state(|state| {
            state.close_epochs.remove(parent);
            state.window_requests.truncate(queued_before);
        });
    }

    fn close_visible_confirmation(&mut self, confirmation: &'static str) {
        let ctx = self.state.borrow().window_ctx(confirmation);
        if let Some(ctx) = ctx {
            let _ = self.close_window_now(ctx);
        }
    }

    /// Allow：确认窗口与父窗口作为一组释放。
    ///
    /// 两个窗口依次释放，cleanup panic 分别归到实际被释放的窗口；返回的
    /// 错误携带发生故障的窗口键，供入口按故障位置记录诊断。
    fn release_close_group(&mut self, parent: &'static str) -> Result<(), CloseFailure> {
        self.with_diagnostic_window(parent, |runtime| runtime.release_close_group_inner(parent))
    }

    fn release_close_group_inner(&mut self, parent: &'static str) -> Result<(), CloseFailure> {
        let state = self.state.clone();
        context::install(&state, || {
            let epoch = { self.state.borrow_mut().close_epochs.remove(parent) };
            let Some(epoch) = epoch else {
                return Err(CloseFailure::at(parent, WindowError::Stale));
            };
            let mut first_error = None;
            let confirmation = self.state.borrow().window_ctx(epoch.confirmation);
            if let Some(confirmation) = confirmation
                && let Err(error) = self.close_window_now(confirmation)
                && error != WindowError::Stale
            {
                first_error = Some(CloseFailure::at(epoch.confirmation, error));
            }
            let parent_ctx = self.state.borrow().window_ctx(parent);
            let parent_error = parent_ctx
                .and_then(|parent_ctx| self.close_window_now(parent_ctx).err())
                .map(|error| CloseFailure::at(parent, error));
            // 组合释放有两条错误通道但只有一个返回值：确认窗口的错误先发生，
            // 父窗口随后释放（不能因为确认错误跳过）。父窗口错误只在确认
            // 窗口干净时返回；两条都失败时不能把先发生的确认错误丢掉。
            match first_error.or(parent_error) {
                Some(failure) => Err(failure),
                None => Ok(()),
            }
        })
    }

    /// Deny：释放确认窗口、恢复父窗口输入，并尽量恢复挂起前的焦点。
    ///
    /// 释放确认窗口的诊断仍归确认窗口；其余诊断归到父窗口。返回的错误
    /// 携带发生故障的窗口键：确认窗口 cleanup 失败记到确认窗口，焦点恢复
    /// 失败记到父窗口。
    ///
    /// 两类故障可以同时发生：确认窗口的错误保持返回优先级，焦点恢复失败
    /// 不能因此消失——它在发生处直接记录为父窗口的诊断（入口只记录返回值
    /// 的故障窗口，不会重复记录）。
    fn deny_close(&mut self, parent: WindowCtx) -> Result<(), CloseFailure> {
        self.with_diagnostic_window(parent.key(), |runtime| runtime.deny_close_inner(parent))
    }

    fn deny_close_inner(&mut self, parent: WindowCtx) -> Result<(), CloseFailure> {
        let state = self.state.clone();
        context::install(&state, || {
            let epoch = { self.state.borrow_mut().close_epochs.remove(parent.key) };
            let Some(epoch) = epoch else {
                return Err(CloseFailure::at(parent.key(), WindowError::Stale));
            };
            let mut first_error = None;
            let confirmation = self.state.borrow().window_ctx(epoch.confirmation);
            if let Some(confirmation) = confirmation
                && let Err(error) = self.close_window_now(confirmation)
                && error != WindowError::Stale
            {
                first_error = Some(CloseFailure::at(epoch.confirmation, error));
            }
            let still_live = self.state.borrow().window_ctx(parent.key).is_some();
            if still_live {
                with_state(|state| state.focused_window = Some(parent.key));
                if let Some(focus) = epoch.focus {
                    let target = with_state(|state| {
                        let element = state.element_slot(focus)?;
                        (state.element_is_mounted(element) && state.is_focusable(element))
                            .then_some(element)
                    });
                    if let Some(target) = target {
                        let tree = TreeSlot::Window(parent.key);
                        // 与 focus/blur/遍历入口相同的基线：恢复焦点同样会
                        // 派发 handler，刷新之前的失败不能把未发布的焦点留
                        // 在本地。
                        let baseline = self.focus_baseline(tree, Some(target));
                        if let Err(error) = self.move_focus(tree, Some(target)) {
                            // 焦点恢复失败不覆盖已发生的确认窗口关闭错误；确认
                            // 窗口错误优先返回时，焦点失败在这里直接记录为父
                            // 窗口诊断，不随被覆盖的返回值丢弃。入口只记录返回
                            // 值的故障窗口，两条失败各自恰好记录一次。
                            let failure = CloseFailure::at(
                                parent.key(),
                                WindowError::Mount(error.into_mount_error()),
                            );
                            if first_error.is_some() {
                                self.record_request_failure(Some(failure.window), &failure.error);
                            } else {
                                first_error = Some(failure);
                            }
                            self.restore_unpublished_focus(baseline);
                        }
                    }
                }
            }
            match first_error {
                Some(failure) => Err(failure),
                None => Ok(()),
            }
        })
    }

    /// 无条件释放一个 activation；调用方负责先结算 close epoch。
    ///
    /// 释放树与 owner 产生的 cleanup panic 归到这个窗口。
    fn close_window_now(&mut self, window: WindowCtx) -> Result<(), WindowError> {
        self.with_diagnostic_window(window.key(), |runtime| {
            runtime.close_window_now_inner(window)
        })
    }

    fn close_window_now_inner(&mut self, window: WindowCtx) -> Result<(), WindowError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(WindowError::WrongRuntime);
        }
        context::install(&state, || {
            // cleanup 是本次关闭唯一合法的错误来源；先清掉无关操作留下的
            // 旁路，避免陈旧拒绝冒充 cleanup 失败（与 begin_confirm_close
            // 及 menu_state 的清场规则一致）。
            with_state(|state| {
                state.fault = None;
                state.write_error = None;
                state.creation_error = None;
            });
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(WindowError::Stale);
            }
            let tree = with_state(|state| state.trees.remove(&TreeSlot::Window(window.key)));
            let Some(MountedTree { mut nodes, .. }) = tree else {
                return Err(WindowError::Stale);
            };
            with_state(|state| {
                state.cancel_window(window.key, window.activation);
            });
            self.release_nodes(&mut nodes);
            let last_tree = with_state(|state| {
                state.dispose_owner(window.owner);
                state.drop_tree_binding_table(TreeSlot::Window(window.key));
                if state.focused_window == Some(window.key) {
                    state.focused_window = state.first_visible_window();
                }
                state.trees.is_empty()
            });
            if last_tree {
                // 最后一棵树已释放；关闭本身不是 flush，但之后没有绑定会
                // 再读删除帧。这里与无窗口入口一样结算延迟清理并丢弃已
                // 消费的提交日志，否则行历史会留到下一次挂载或 runtime 结束。
                self.settle_windowless_cleanup();
            }
            // cleanup 已随 owner 释放运行；其中被拒绝的创建回到关闭调用方。
            // 窗口此时已经关闭：并发的 Context/Write 错误也一并取走并返回，
            // 不能把它们留给之后无关的刷新。
            let (creation, fault, write_error) = with_state(|state| {
                (
                    state.creation_error.take(),
                    state.fault.take(),
                    state.write_error.take(),
                )
            });
            if let Some(error) = creation {
                return Err(WindowError::Creation(error));
            }
            if let Some(fault) = fault {
                return Err(WindowError::Mount(State::context_error(fault)));
            }
            if let Some(error) = write_error {
                return Err(WindowError::Mount(MountError::Write(error)));
            }
            Ok(())
        })
    }

    pub fn window_alive(&self, window: WindowCtx) -> bool {
        let state = self.state.borrow();
        window.runtime == state.id
            && state.window_is_live(window.key, window.activation, window.owner)
    }

    /// 窗口仍然存活且处于可见状态。
    pub fn window_visible(&self, window: WindowCtx) -> bool {
        let state = self.state.borrow();
        window.runtime == state.id
            && state.window_is_live(window.key, window.activation, window.owner)
            && state.window_is_visible(window.key)
    }

    /// 批量声明窗口化 `For` 的挂载窗口，一个原子结构 turn。
    ///
    /// `bands` 的每个键来自快照的 [`SnapshotRowBand::key`]，窗口目标由宿主从
    /// 行带几何和滚动偏移换算。批量先整体校验：任一行带不属于该窗口的已
    /// 提交树、不是声明了 `row-height` 的行带（[`WindowError::Stale`]），或
    /// 同一个行带出现两次（[`WindowError::DuplicateRowBand`]）时，整批请求
    /// 都不应用。
    ///
    /// 返回报告的 [`TurnReport::changed`] 为真当且仅当本 turn 推进了窗口树
    /// 的呈现版本：有行挂载/卸载、spacer 高度变化、焦点被清除或值绑定变化。
    /// 空批次和与当前请求完全相同的批次不刷新，返回 `changed == false`。
    ///
    /// 结构 turn 里任一行工厂失败时，本批改变过的请求全部回滚到调用前的
    /// 窗口；已经提交过窗口的行带逐个再刷新一次，把行搬回旧窗口。旧行本身
    /// 也挂不回去（同一个工厂故障持续）时，该行带的请求改为描述实际提交的
    /// 窗口，下一次普通刷新不会把行搬到宿主没有请求过的地方。错误以
    /// [`WindowError::Mount`] 返回，树保持最后一次可提交的结构，宿主可以
    /// 重试同一个批次。
    pub fn set_row_windows(
        &mut self,
        window: WindowCtx,
        bands: &[(u64, RowWindow)],
    ) -> Result<TurnReport, WindowError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(WindowError::WrongRuntime);
        }
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(WindowError::Stale);
            }
            // 隐藏窗口与关闭挂起窗口不接受结构输入：隐藏/挂起期间卸载焦点
            // 行会销毁必须保留的本地编辑状态。
            if !with_state(|state| state.window_is_visible(window.key)) {
                return Err(WindowError::Hidden);
            }
            if with_state(|state| state.close_epochs.contains_key(window.key)) {
                return Err(WindowError::Suspended);
            }
            let key = TreeSlot::Window(window.key);
            // 1) 预校验全部行带：任何一条失败都不应用任何请求。活行带集合
            // 每次 turn 只遍历树一次，批量大小不影响校验成本。
            let live = with_state(|state| state.tree_band_keys(key));
            let mut seen = BTreeSet::new();
            for (band, _) in bands {
                if !seen.insert(*band) {
                    return Err(WindowError::DuplicateRowBand);
                }
                if !live.contains(band) {
                    return Err(WindowError::Stale);
                }
            }
            // 2) 只记录与当前请求不同的行带；请求本身不改 revision，只有
            // 刷新真的改变了呈现（行挂载/卸载、spacer 高度、值绑定）才由
            // 刷新路径标记 dirty。
            let mut changed_bands = BTreeSet::new();
            let mut previous = Vec::new();
            for (band, request) in bands {
                let current = with_state(|state| state.row_windows.get(band).copied());
                if current == Some(*request) {
                    continue;
                }
                changed_bands.insert(*band);
                previous.push((*band, current));
                with_state(|state| {
                    state.row_windows.insert(*band, *request);
                });
            }
            if changed_bands.is_empty() {
                return Ok(TurnReport::default());
            }
            // 3) 一个求值轮次消费整批请求。批标记只在这段调用内存活：
            // refresh_for 据此记录哪些行带已经提交，调用结束即清零。
            // 行窗口请求没有响应式来源；显式标脏对应的 For 触发。
            for band in &changed_bands {
                let payload = with_state(|state| state.for_payload_for_band(key, *band));
                if let Some(payload) = payload {
                    let node = with_state(|state| state.nodes.for_node(payload).node);
                    if let Some(tree_key) = with_state(|state| state.nodes.tree_of(node)) {
                        with_state(|state| state.mark_structure_node_dirty(tree_key, node));
                    }
                }
            }
            with_state(|state| {
                state.bump_refresh_round();
                state.row_window_batch = Some(RowWindowBatch {
                    bands: changed_bands,
                    applied: BTreeSet::new(),
                });
            });
            // 结构 turn 也需要 turn 作用域：绑定读取失败、cleanup panic 与
            // 多树 flush 的其余失败属于返回的报告，而不是留到下一次公开
            // 刷新才出现。
            //
            // 它同时是一个独立的 flush：fault 去重集合从空开始，并在本
            // turn 结算后取走。宿主滚动时每个帧都调用这里，沿用上一帧的
            // 集合会让同一 fault 在第二帧被当成重复而静默丢失。
            //
            // 本轮直接调用刷新路径而不是 `refresh_internal`，必须自己进入
            // `FlushScope`：工厂/memo 在结构阶段发起的 Store 写入不是处理器
            // 对文本编辑的响应。否则它们按 `in_flush = false` 记录，下一个
            // `begin_turn` 之前（同一 turn）的 `Runtime::refresh()` 会把它
            // 当成处理器写入推进编辑器尝试代数。
            let flush_pending = Rc::clone(&state.borrow().pending);
            let _flush_scope = FlushScope::enter(&flush_pending);
            with_state(|state| {
                state.read_faults.clear();
                state.begin_turn();
            });
            let result = self.refresh_tree_once(key);
            let batch = with_state(|state| state.row_window_batch.take());
            let batch = batch.unwrap_or_default();
            match result {
                Ok(changed) => {
                    let mut report = TurnReport {
                        changed,
                        ..TurnReport::default()
                    };
                    self.drain_turn_state(&mut report);
                    self.drain_structure_turn_faults(&mut report);
                    Ok(report)
                }
                Err(error) => {
                    // 失败批次没有 TurnReport 通道（第一棵树的错误经
                    // WindowError::Mount 返回）。树刷新已经取走并暂存的创建
                    // 拒绝是应用契约违反，不能随被放弃的 turn 丢弃；先把它
                    // 转成 detached 记录，交给下一次普通 turn。修复步骤
                    // 自己产生的次要创建拒绝由 `refresh_values_once` 直接按
                    // detached 记录，不会落进这次改写。
                    with_state(State::detach_pending_creations);
                    // 原子回滚：恢复本批改变过的全部请求。行带已随 owner
                    // 释放时请求一并丢弃（它的 For 已不在树里），不能把
                    // 请求复活成没有归属的映射。
                    with_state(|state| {
                        for (band, previous) in previous {
                            if !state.tree_has_band(key, band) {
                                state.row_windows.remove(&band);
                                continue;
                            }
                            match previous {
                                Some(request) => {
                                    state.row_windows.insert(band, request);
                                }
                                None => {
                                    state.row_windows.remove(&band);
                                }
                            }
                        }
                    });
                    if !batch.applied.is_empty() {
                        // 失败前已有行带提交了新窗口：逐个把已提交的行带
                        // 刷回恢复后的旧请求。只刷新这些 For，不重跑整棵树，
                        // 避免再次撞上失败行或无关兄弟节点的错误。修复仍是
                        // 结构阶段：新行必须挂到本窗口的树，而不是根树。
                        let (previous_phase, previous_tree) = with_state(|state| {
                            let previous = (state.phase, state.building_tree);
                            // 修复刷新必须和完整刷新一样带上焦点身份：旧请求
                            // 可能只靠一行 grace 保留焦点行，去掉 grace 会把
                            // 它在回滚时卸载。
                            let focused = state.tree(key).and_then(|tree| tree.focused);
                            let focused_id = state.tree(key).and_then(|tree| tree.focused_id);
                            state.refresh_focus = focused;
                            state.refresh_focus_id = focused.zip(focused_id).map(|(_, id)| id);
                            state.phase = Phase::Binding;
                            state.building_tree = Some(key);
                            previous
                        });
                        for band in batch.applied {
                            // 每个行带一个新求值轮次：另一个行带的修复刷新
                            // 可能已经通过嵌套结构消费过这个 For，并把它的
                            // `structure_round` 记成当前轮；不换轮次会让本轮
                            // 自己的修复被跳过，请求与已提交窗口就此分叉。
                            with_state(State::bump_refresh_round);
                            let Some(payload) =
                                with_state(|state| state.for_payload_for_band(key, band))
                            else {
                                continue;
                            };
                            // 修复会求值用户结构（Show/嵌套 For 的触发）；
                            // 与完整刷新一样包在 panic 边界里，毒化 memo 等
                            // 用户代码不能穿过公开入口。修复失败按“旧结构
                            // 不可表示”处理。
                            let repaired = catch_panic(std::panic::AssertUnwindSafe(|| {
                                self.refresh_for(payload)
                            }));
                            if matches!(repaired, Ok(Ok(()))) {
                                continue;
                            }
                            // 旧行也挂不回去时，旧结构已经不可表示。让请求
                            // 映射描述实际提交的窗口，避免下一次普通刷新把
                            // 行悄悄搬到宿主没请求过的地方；原始错误仍然
                            // 返回给调用方。窗口跨度取最近提交的有效 count，
                            // 不能取 `order.len()`：静态行集里已删除的行不
                            // 挂载，但仍在窗口跨度内。
                            let committed = with_state(|state| {
                                let payload = state.for_payload_for_band(key, band)?;
                                let for_node = state.nodes.for_node(payload);
                                Some((for_node.first_row, for_node.window_count))
                            });
                            if let Some((first, count)) = committed {
                                with_state(|state| {
                                    state.row_windows.insert(band, RowWindow::new(first, count));
                                });
                            }
                        }
                        // 修复重挂的行没有已提交的绑定值；补一次值阶段，
                        // 动态文本与属性不会在失败帧后呈现为空。修复是失败
                        // 批次的恢复步骤，读失败不重复报告；但隐式创建拒绝
                        // 是应用契约违反，不能随恢复步骤丢弃——主错误是
                        // Creation 时在这里转成 detached；作为次要错误被
                        // `refresh_values_once` 暂存的 Creation 由它自己按
                        // detached 记录（同样留给下一次普通 turn）。
                        if let Err(MountError::Creation(error)) = self.refresh_values_once(key) {
                            with_state(|state| {
                                state.record_detached_mount_error(MountError::Creation(error));
                            });
                        }
                        with_state(|state| {
                            state.commit_tree_revision(key);
                            state.phase = previous_phase;
                            state.building_tree = previous_tree;
                            // 修复是失败 turn 的恢复步骤；它产生的读失败与
                            // 焦点丢弃不留给下一次普通刷新重复报告。
                            state.fault = None;
                            state.refresh_focus = None;
                            state.refresh_focus_id = None;
                            state.window_focus_dropped = None;
                        });
                    }
                    // 失败批次没有 TurnReport 通道（第一棵树的错误经
                    // WindowError::Mount 返回）；结束 turn 归属，不能把本批
                    // 的读失败/cleanup panic 留给下一次无关刷新。fault 集合
                    // 同样取走：这个 flush 已经结束，下一次刷新重新收集。
                    with_state(State::end_turn_scope);
                    with_state(|state| state.read_faults.clear());
                    Err(WindowError::Mount(error))
                }
            }
        })
    }

    /// [`Runtime::set_row_windows`] 的单带便捷形式；语义相同。
    ///
    /// `band` 来自快照的 [`SnapshotRowBand::key`]，`first`/`count` 是从行带
    /// 几何和滚动偏移换算出的目标区间。
    pub fn set_row_window(
        &mut self,
        window: WindowCtx,
        band: u64,
        first: usize,
        count: usize,
    ) -> Result<TurnReport, WindowError> {
        self.set_row_windows(window, &[(band, RowWindow::new(first, count))])
    }

    /// 刷新全部已提交树，并返回自上次报告以来的有效呈现变化。
    ///
    /// 报告是累计的：命令内部的刷新不会丢弃变化，调用方可以在一个 turn
    /// 结束后读取它，看到本 turn 推进过 revision 的树。
    ///
    /// # 错误与优先级
    ///
    /// flush 的 typed 失败不变成入口错误：`Err` 只表示刷新前置条件不成立
    /// （没有已提交界面）；每一棵失败的树都进入 [`RefreshReport::errors`]，
    /// 同一棵树内同时记录的绑定 fault 仍由 [`RefreshReport::faults`] 交付。
    /// 活动 turn 内的多树失败仍进入该 turn 的 `TurnReport.errors`。
    ///
    /// 同一轮 flush 里结构写入拒绝、`Context` fault、`Write` 错误与隐式
    /// 创建拒绝可能同时出现；`State::take_flush_faults` 只把优先级最高的
    /// 一类作为本轮的入口错误（**StructureWriteRejected → Context → Write
    /// → Creation**），其余已经取走并以 typed 错误暂存到本轮记录，不会留在
    /// `fault`/`write_error` 里阻塞下一轮。缓冲的创建拒绝保持
    /// [`TurnError::Creation`]；多棵树同一轮失败时，第一棵树的错误是本轮
    /// 第二个错误，后续树的错误按树顺序追加。非 turn 的公开刷新把失败树
    /// 记入 `RefreshReport::errors`；非 turn 暂存的 flush 错误没有本次报告
    /// 通道，由下一次普通 turn 收尾取走，不能冒充另一批次的结果。
    pub fn refresh(&mut self) -> Result<RefreshReport, MountError> {
        if self.tree_keys().is_empty() {
            // 没有已提交界面时刷新不会运行 step 0/值阶段；委托清理丢弃
            // 已消费提交与删除行历史，返回的前置条件错误保持不变。
            self.settle_windowless_cleanup();
            return Err(MountError::Component("no committed interface is mounted"));
        }
        let result = self.refresh_internal();
        let mut report = self.take_refresh_report();
        if let Err(error) = result {
            // `refresh_internal` 把额外失败树记入 `refresh_errors`；第一棵
            // 仍经返回值传播。报告是刷新边界的唯一错误通道，两者在同一份
            // 报告里交付。
            report.errors.insert(0, error);
        }
        Ok(report)
    }

    pub(crate) fn refresh_internal(&mut self) -> Result<(), MountError> {
        // 同一个 settlement 内的刷新已经运行并失败：失败的 Show/For 仍带
        // dirty 标记，下一次独立 turn 会重试一次。这里不再重跑，避免剩余
        // 排队 Intent 的嵌套 turn 或同 turn 的后续收尾重复执行用户 factory、
        // 重复报告同一个错误。非 turn 刷新（`turn.active` 为假）不受影响。
        // 公开 `Runtime::refresh` 不安装线程上下文，这里直接借用 state。
        let settlement_failed = {
            let state = self.state.borrow();
            state.turn.active && state.turn.flush_failed
        };
        if settlement_failed {
            return Ok(());
        }
        let result = self.refresh_internal_once();
        // 已释放 Store 的读取器不参与后续 turn。成功与失败都回收：失败帧
        // 里的工厂/绑定可能登记了新的读取器，重试循环不能让
        // `store_reader_entries` 随每次失败增长。
        self.state.borrow_mut().prune_store_readers();
        if result.is_err() {
            let mut state = self.state.borrow_mut();
            if state.turn.active {
                state.turn.flush_failed = true;
            }
        }
        result
    }

    fn refresh_internal_once(&mut self) -> Result<(), MountError> {
        if self.tree_keys().is_empty() {
            // 没有已提交界面时没有绑定需要读到删除帧；延迟清理不能只等
            // 值阶段之后的清扫——窗口关闭后的应用命令、任务批次与公开
            // 刷新入口永远走不到那里，行历史与等值提交会留到 runtime 结束。
            self.settle_windowless_cleanup();
            return Err(MountError::Component("no committed interface is mounted"));
        }
        // flush 内（memo、工厂、焦点结算）发起的 Store 写入记录 `in_flush`：
        // 它们不是某个文本编辑的处理器写入，等值尝试不能结算后来的编辑。
        let flush_pending = Rc::clone(&self.state.borrow().pending);
        let _flush_scope = FlushScope::enter(&flush_pending);
        let (consumed, stores) = {
            let mut state = self.state.borrow_mut();
            state.read_faults.clear();
            if !state.turn.active {
                // 非 turn 刷新每次重新收集；未被报告取走的旁路错误不能
                // 留给下一次无关刷新。
                state.refresh_errors.clear();
            }
            // 上一个 turn 的补丁已经交付；新 turn 从空日志开始。
            let _ = state.binding_patches.take();
            let mut stores: Vec<StoreId> = state.pending.borrow().stores().collect();
            stores.sort();
            stores.dedup();
            (state.pending.borrow().mark(), stores)
        };
        // 通用 Store 的投影 `For` 没有 Todo filter 的 `Rows` 槽；按 StoreId
        // 保守标脏：任一提交都可能改变成员、顺序或行数据。
        for store in stores {
            self.state
                .borrow_mut()
                .mark_consumers_dirty(DepKey::Projection(store));
        }
        // 通用行字段：精确字段变化按 (RowId, FieldId) 失效；删除行保守失效
        // 该 Store 的全部已注册字段。Todo Store 的提交在 finish_transaction
        // 里同步应用，这里跳过以免重复。
        let state_rc = self.state.clone();
        let todo_store = state_rc.borrow().todo_store.id();
        let pending = Rc::clone(&state_rc.borrow().pending);
        {
            let mut pending = pending.borrow_mut();
            let current_turn = pending.turn;
            let mut state = state_rc.borrow_mut();
            let runtime = state.id;
            for (store, changes, updated, entry_turn, in_flush) in pending.entries_mut() {
                // 提交日志在本帧值阶段完成后丢弃；结构错误的重试仍要
                // 隔离这些删除行与成员迁移 Store，否则 memo 会在卸载前重算。
                // Todo 提交也走这里：它的删除/成员迁移在 finish_transaction
                // 里同步标脏，但隔离集合必须与其它 Store 一样在丢弃日志前
                // 留下，失败重试才不会再求值已删除行的 memo。
                if !changes.removed.is_empty() {
                    state
                        .pending_quarantine_rows
                        .extend(changes.removed.iter().copied());
                }
                if !changes.membership.is_empty() {
                    state.pending_quarantine_stores.insert(store);
                }
                if store == todo_store {
                    // Todo 的别名尝试在 finish_transaction 中同步记录；
                    // 这里仍消费掉更新的行，失败重试才不会再应用一次。
                    updated.clear();
                    continue;
                }
                // 等值尝试只在“本 turn、非 flush 产生的处理器写入”语义下
                // 推进；真实值变化不受这条限制。
                let handler_attempts = entry_turn == current_turn && !in_flush;
                for (row, field) in &changes.fields {
                    let key = crate::node::FieldKey::new(runtime, store, Some(*row), *field, None);
                    state.bump(DepKey::Field(key));
                    if !handler_attempts {
                        // 真实值变化必须送达编辑器：过期提交或 flush 内提交
                        // 若只推进失效代数，编辑器不会重新观察，会保留过期
                        // 本地文本并在下一次编辑时覆盖已提交的真实写入。
                        // 字段级尝试只结算真正变了的字段。
                        state.note_field_write_attempt(key);
                    }
                }
                if let Some(fields) = state.store_field_ids(store) {
                    // 更新尝试覆盖相等写入：字段值没变时净变化为空，但
                    // 挂载的文本输入仍要把本地编辑结算到已提交值。等值尝试
                    // 只在记录它的 turn、且不在 flush 内产生时推进：在 turn
                    // 开始前记录、但该 turn 没走到 step 0（收尾在刷新前返回
                    // fault）的尝试在这里丢弃，否则会越过下一次编辑的派发
                    // 快照；flush 内由 memo/工厂发起、或同 turn 更早一次
                    // flush 遗留的等值尝试同样不能结算后续编辑。相等写入
                    // 没有值变化，丢弃安全。
                    //
                    // `updated` 切片只应用一次并立即清空：失败的 flush 保留
                    // 净变化供重试，但这个等值尝试切片不会重放，否则失败
                    // turn 之后的编辑会被过期尝试误判为“本 turn 处理器写过”。
                    // 上面的 `changes.fields`（过期或 flush 内真实变化）与
                    // 下面的删除行不在此列：日志因值阶段失败而保留时，重试
                    // 会再次推进它们的字段/行代数；真实值变化已经送达，
                    // 重试只把同一批绑定再次结算到已提交值。
                    //
                    // `!in_flush` 是防御：现有公开入口不会在 flush 内再次
                    // 派发文本编辑，测试无法单独固定这一半条件；保留它是
                    // 防止将来嵌套 flush 把 memo/工厂写入算作处理器写入。
                    if handler_attempts {
                        // 已由派发前的落实消费过的切片为空；这里只处理
                        // 尚未在编辑派发时应用的尝试（例如 `on:input` 在
                        // 派发之后才写模型，或本 turn 没有文本编辑）。
                        state.note_row_write_attempts(store, updated);
                    }
                    // 删除先把失效代数推到已挂载绑定：文本输入与普通绑定
                    // 本帧都要读到 `FieldMissing`；历史在值阶段之后丢弃。
                    // 这一步在派发之后执行，删除行也不在 `Commit::updated`
                    // 中，因此同一 turn 的删除（即使 `on:keydown` 在默认编辑
                    // 之前删除了该行）会推进尝试代数并结算这次编辑。
                    for row in &changes.removed {
                        for field in fields.iter() {
                            let key = crate::node::FieldKey::new(
                                runtime,
                                store,
                                Some(*row),
                                *field,
                                None,
                            );
                            state.bump(DepKey::Field(key));
                            state.note_field_key_write(key);
                        }
                    }
                }
                updated.clear();
                state.queue_row_purge(&changes.removed);
            }
        }
        self.settle_quarantined_memos();
        self.take_flush_faults()?;
        self.state.borrow_mut().value_stage_incomplete = false;
        let refresh = self.refresh_all_once();
        // 删除清理与已消费提交的丢弃在值阶段完成后立即结算，而不是等整次
        // 刷新成功：结构错误之后值阶段仍然完整执行，保留日志只会让下一次
        // 重试按 removed × fields 重放失效与尝试。值阶段中途失败时后面的
        // 绑定还没读到删除帧，必须保留待清理行与日志。
        if !self.state.borrow().value_stage_incomplete {
            // 值阶段已经读到删除行的失效代数；现在才丢弃写入历史，否则
            // 同帧求值会按回落的代数把删除误判为“没有变化”。
            self.state.borrow_mut().purge_queued_rows();
            // step 6：本次消费的提交已经送达值阶段；结构重试依靠 dirty
            // 标记，不依赖提交日志。flush 执行中（结构/工厂）产生的提交
            // 追加在 mark 之后，仍保留到下一次 flush 的 step 0。写尝试在
            // step 0 已按 turn/flush 归属应用（不适用的等值尝试直接丢弃，
            // 真实值变化总是送达）；只有 `updated` 等值切片不重放，
            // `changes.fields` 与删除行若因值阶段失败而保留，重试会再次
            // 推进它们的代数。
            self.state
                .borrow()
                .pending
                .borrow_mut()
                .drain_consumed(consumed);
        }
        if let Err(error) = refresh {
            // 结构提交失败时旧行保留；memo worklist 只在本轮开始时运行，
            // flush 在错误处结束，因此本帧后续不会再结算这些行的 memo。
            // 已完成的窗口保留本帧结果；不能让焦点身份停留在已被移除或禁用的旧目标上。
            self.clear_invalid_focus();
            return Err(error);
        }
        self.settle_focus()?;
        // 结构提交与 owner 释放期间记录的创建拒绝在 flush 末尾交付；它不影响
        // 已提交的写入与结构，但必须进入本 turn 的错误通道。
        let creation = self.state.borrow_mut().creation_error.take();
        // 结构已结算：隔离集合只服务未完成的结构重试，成功一帧即可释放。
        // 创建拒绝不影响这个判断：它不改动结构，后续刷新仍从干净隔离集合出发。
        self.state.borrow_mut().clear_quarantine();
        if let Some(error) = creation {
            self.clear_invalid_focus();
            return Err(MountError::Creation(error));
        }
        Ok(())
    }

    /// 没有已提交界面时的延迟清理：丢弃已消费的提交日志、结算删除行的
    /// 写入历史并释放隔离集合。
    ///
    /// 没有树就不会再运行 step 0 与值阶段，也没有绑定需要读到删除帧；
    /// 挂载时绑定从模型当前值初始化，不依赖这份日志。窗口关闭后的应用
    /// 命令、任务批次、窗口关闭本身与不开启新 turn 的公开刷新入口都经
    /// 这里，等值提交与删除行历史不会留到 runtime 结束。
    pub(crate) fn settle_windowless_cleanup(&mut self) {
        let pending = Rc::clone(&self.state.borrow().pending);
        {
            let mut pending = pending.borrow_mut();
            let mark = pending.mark();
            pending.drain_consumed(mark);
        }
        {
            let mut state = self.state.borrow_mut();
            state.purge_queued_rows();
            state.clear_quarantine();
        }
    }

    /// flush step 0 + 1：按累计提交计算 quarantine，再结算可达的脏 memo。
    fn settle_quarantined_memos(&mut self) {
        let quarantined = self.state.borrow().quarantined_rows();
        self.settle_memos(&quarantined);
    }

    /// settle 在 Phase::Memo 中运行；非法写入要像刷新期写入一样冒泡为
    /// Context 错误，而不是被随后每棵树的 fault 重置吞掉。
    ///
    /// 同一个 memo 可能同时记录结构写入拒绝、上下文 fault、写入错误与隐式
    /// 创建拒绝。入口只能返回一个 [`MountError`]，主错误按
    /// **StructureWriteRejected → Context → Write → Creation** 的优先级
    /// 选择；其余错误已经取走，按同一优先级以 typed [`MountError`] 暂存到
    /// 本轮 turn/批次记录，不再留在 `fault`/`write_error` 里被后续 tree
    /// 刷新重置吞掉。公开 `refresh` 不经过 turn 收尾时，暂存项由下一次 turn
    /// 报告取走。
    ///
    /// 公开 API 的受门写入发生在结构 staging 作用域内，由 factory 检查点
    /// 消费或经 turn 收尾报告；turn 级 `structure_write` 没有稳定的公开
    /// 入口场景（值阶段的用户代码只有 memo compute，处于 `Phase::Memo`）。
    /// 第一优先级由 `flush_fault_tests` 直接种入 State 固定，其余三级由
    /// `tests/creation_guard.rs` 的 memo 场景覆盖。
    fn take_flush_faults(&mut self) -> Result<(), MountError> {
        let (structure_write, fault, write_error, creation) = {
            let mut state = self.state.borrow_mut();
            (
                state.take_structure_write(),
                state.fault.take(),
                state.write_error.take(),
                state.creation_error.take(),
            )
        };
        let mut deferred = Vec::new();
        let main = if let Some(error) = structure_write {
            if let Some(fault) = fault {
                deferred.push(State::context_error(fault));
            }
            if let Some(error) = write_error {
                deferred.push(MountError::Write(error));
            }
            if let Some(error) = creation {
                deferred.push(MountError::Creation(error));
            }
            Some(error)
        } else if let Some(fault) = fault {
            if let Some(error) = write_error {
                deferred.push(MountError::Write(error));
            }
            if let Some(error) = creation {
                deferred.push(MountError::Creation(error));
            }
            Some(State::context_error(fault))
        } else if let Some(error) = write_error {
            if let Some(error) = creation {
                deferred.push(MountError::Creation(error));
            }
            Some(MountError::Write(error))
        } else {
            creation.map(MountError::Creation)
        };
        self.defer_flush_errors(deferred);
        match main {
            Some(error) => {
                self.clear_invalid_focus();
                Err(error)
            }
            None => Ok(()),
        }
    }

    /// 把同一轮 flush 中未作为入口错误返回的 typed 错误暂存到本轮记录。
    ///
    /// 错误已经取走，不能再留给后续刷新；活动 turn 的收尾把这些记录并入
    /// `TurnReport.errors`，Delivery 批次则并入 `DeliveryReport`（见
    /// [`State::finish_delivery_turn`]）。公开 `Runtime::refresh` 没有 turn
    /// 报告可写，epoch 0 的记录由下一次 turn 收尾取走；再次
    /// [`Runtime::refresh`] 不会重复报告同一项。
    fn defer_flush_errors(&self, errors: impl IntoIterator<Item = MountError>) {
        // 公开 `Runtime::refresh` 不安装线程上下文；这里直接借用 state，
        // 与 take_flush_faults 的取走方式一致。
        let mut state = self.state.borrow_mut();
        for error in errors {
            state.record_pending_mount_error(error);
        }
    }

    /// 取走累计的树 revision 变化，组装公开报告。
    fn take_refresh_report(&mut self) -> RefreshReport {
        let mut state = self.state.borrow_mut();
        let keys = std::mem::take(&mut state.changed_trees);
        let faults = std::mem::take(&mut state.read_faults);
        let errors = std::mem::take(&mut state.refresh_errors);
        // 刷新报告不区分窗口；同一队列可能包含窗口 turn 产生、尚未被显式
        // 排空的诊断，因此这里取走整条队列，而不只是本次刷新新增的条目。
        let diagnostics = std::mem::take(&mut state.diagnostics)
            .into_iter()
            .map(|entry| entry.diagnostic)
            .collect();
        let mut report = RefreshReport {
            faults,
            errors,
            diagnostics,
            ..RefreshReport::default()
        };
        for key in keys {
            if !state.trees.contains_key(&key) {
                continue;
            }
            match key {
                TreeSlot::Root => report.root_changed = true,
                TreeSlot::Window(key) => report.changed_windows.push(key),
            }
        }
        report.changed = report.root_changed || !report.changed_windows.is_empty();
        report
    }

    fn tree_keys(&self) -> Vec<TreeSlot> {
        self.state.borrow().trees.keys().copied().collect()
    }

    /// flush step 1：只结算仍被已挂载消费者可达的脏 memo。
    ///
    /// 一个 memo 重算相等时不会传播，因此下游不会被拉进 worklist；只被事件
    /// 处理器读取的 memo 保持惰性，也不会有挂载期副作用。`quarantined` 行上的
    /// 绑定不作为 liveness 种子：只服务这些行的 memo 本轮跳过，边保留到结构
    /// 提交确认卸载。
    fn settle_memos(&mut self, quarantined: &BTreeSet<RowId>) {
        let state = self.state.clone();
        context::install(&state, || {
            let live = with_state(|state| state.live_memo_set(quarantined));
            let mut settled = BTreeSet::new();
            while let Some(id) = with_state(|state| state.next_dirty_live_memo(&live)) {
                // 无环图里每个 memo 一拍最多结算一次：依赖都在读取时先结算，
                // 之后的源写入在本帧被禁止。再次被选中说明动态依赖成环。
                if !settled.insert(id) {
                    with_state(|state| state.record_read_fault(ReadFault::GraphCycle));
                    break;
                }
                let (compute, previous) = with_state(|state| state.begin_memo(id));
                match catch_panic(|| compute.call()) {
                    Ok(value) => {
                        with_state(|state| state.finish_memo(id, value, previous, compute));
                    }
                    Err(panic) => {
                        with_state(|state| state.abort_memo(id, panic, previous));
                    }
                }
            }
        });
    }

    fn refresh_all_once(&mut self) -> Result<(), MountError> {
        // 每轮开始新的求值轮次；同一 binding 每轮最多求值一次。
        // 这里不在已安装的上下文里，直接借 state。
        self.state.borrow_mut().bump_refresh_round();
        // 一棵树的错误只影响它自己：后续树仍然刷新，错误在最后统一报告。
        // 第一棵树的错误经返回值传播；其余树的错误留给活动 turn 的收尾，
        // 保证一次多树 flush 的每个失败都出现在 TurnReport.errors。非 turn
        // 刷新没有 turn 报告可写，后续失败树交给 `RefreshReport::errors`。
        let mut errors = Vec::new();
        for key in self.tree_keys() {
            if let Err(error) = self.refresh_tree_once(key) {
                errors.push(error);
            }
        }
        let mut errors = errors.into_iter();
        let Some(first) = errors.next() else {
            return Ok(());
        };
        let rest: Vec<MountError> = errors.collect();
        if !rest.is_empty() {
            let mut state = self.state.borrow_mut();
            if state.turn.active {
                // 活动 turn 收尾时把其余失败树并入它的 TurnReport。
                state.turn.extra_flush_errors.extend(rest);
            } else {
                // 非 turn 刷新（`Runtime::refresh`、宿主结构入口）把其余
                // 失败树交给 `RefreshReport::errors`，不能只保留第一棵。
                state.refresh_errors.extend(rest);
            }
        }
        Err(first)
    }

    /// 刷新一棵树；返回本次是否推进了这棵树的 revision。
    fn refresh_tree_once(&mut self, key: TreeSlot) -> Result<bool, MountError> {
        let state = self.state.clone();
        context::install(&state, || {
            let (taken, previous_phase, previous_tree) = with_state(|state| {
                state.fault = None;
                let previous_phase = state.phase;
                let previous_tree = state.building_tree;
                state.phase = Phase::Binding;
                state.building_tree = Some(key);
                let focused = state.tree(key).and_then(|tree| tree.focused);
                let focused_id = state.tree(key).and_then(|tree| tree.focused_id);
                // 窗口化 For 在刷新里据此判断聚焦行是否仍在挂载窗口内；
                // 槽位可能在同帧被兄弟子树复用，身份要一起捕获。
                state.refresh_focus = focused;
                state.refresh_focus_id = focused.zip(focused_id).map(|(_, id)| id);
                let settle_before = focused.is_some().then(|| {
                    state
                        .element_order(key)
                        .into_iter()
                        .filter_map(|slot| {
                            state.elements.get(slot).map(|element| (slot, element.id))
                        })
                        .collect()
                });
                if let Some(entry) = state.tree_mut(key) {
                    entry.settle_before = settle_before;
                }
                (state.take_tree(key), previous_phase, previous_tree)
            });
            let Some(tree) = taken else {
                with_state(|state| {
                    state.refresh_focus = None;
                    state.refresh_focus_id = None;
                    state.building_tree = previous_tree;
                });
                return Ok(false);
            };
            let mut guard = TreeRefreshGuard::new(key, tree, previous_phase, previous_tree);
            let result = catch_panic(std::panic::AssertUnwindSafe(|| {
                self.refresh_nodes(guard.nodes())
            }));
            guard.restore();
            // 刷新中的 panic（例如毒化且没有最后值的 memo 被文本槽读取）
            // 不能穿过公开入口；树已经放回，旧结构仍可继续使用。
            let result = match result {
                Ok(result) => result,
                Err(panic) => {
                    // panic 可能发生在结构阶段（值阶段不会运行）或值阶段。
                    // 两种情况都不能在本次 flush 结算删除历史。
                    with_state(|state| state.value_stage_incomplete = true);
                    Err(MountError::Panic(panic))
                }
            };
            let (fault, creation, write_error) = with_state(|state| {
                state.refresh_focus = None;
                state.refresh_focus_id = None;
                // 焦点行被滚动窗口卸载时直接清除焦点；它不能结算到相邻行，
                // 那会把 Tab 的语义变成一次隐式焦点跳转（ADR-0011）。按身份
                // 比较：复用同一槽位的兄弟子树不算原焦点。
                if let Some(dropped) = state.window_focus_dropped.take()
                    && let Some((slot, id)) = state
                        .tree(key)
                        .and_then(|tree| Some((tree.focused?, tree.focused_id?)))
                    && id == dropped
                    && !state.element_is_current(slot, id)
                {
                    state.set_focused_in(key, None);
                }
                state.phase = previous_phase;
                (
                    state.fault.take(),
                    state.creation_error.take(),
                    state.write_error.take(),
                )
            });
            // revision 在焦点清理之后提交，聚焦行被窗口卸载也算本树变化。
            let changed = with_state(|state| state.commit_tree_revision(key));
            if let Err(error) = result {
                // 失败树的次要与并发 typed 失败不再写回 `state.fault`/
                // `state.write_error`：下一棵树的刷新会在入口清空 fault，
                // 后一棵树也会把上一棵的 write 当成自己的主错误，失效的
                // 通道最终还会被无关的关闭请求误领。这里按本树记录，与
                // 成功路径相同的 Context → Write → Creation 顺序暂存到本轮
                // 报告（活动 turn 的 drain、Delivery 批次，或非 turn 刷新
                // 留给下一次普通 turn）；多树刷新里每棵失败树各一次、按
                // 树序进入报告，不会因为只保留 `first_error` 而消失。
                self.defer_flush_errors(
                    fault
                        .map(State::context_error)
                        .into_iter()
                        .chain(write_error.map(MountError::Write))
                        .chain(creation.map(MountError::Creation)),
                );
                return Err(error);
            }
            // 一棵树的 refresh 可能同时记录三类错误；保留全部，主错误返回，
            // 其余进入本轮 turn 报告。
            if let Some(fault) = fault {
                self.defer_flush_errors(
                    write_error
                        .map(MountError::Write)
                        .into_iter()
                        .chain(creation.map(MountError::Creation)),
                );
                return Err(State::context_error(fault));
            }
            if let Some(error) = write_error {
                self.defer_flush_errors(creation.map(MountError::Creation));
                return Err(MountError::Write(error));
            }
            if let Some(error) = creation {
                return Err(MountError::Creation(error));
            }
            Ok(changed)
        })
    }

    /// 只求值一棵树的值绑定，不重跑结构触发。
    ///
    /// 失败批量 turn 的修复刷新重挂了旧行；新行的绑定槽没有已提交值，
    /// 必须补一次值阶段，否则动态文本/属性会呈现为空，直到下一次完整
    /// 刷新。结构已经稳定，这里只走值阶段，并沿用与完整刷新相同的
    /// panic 边界与树保护。
    ///
    /// panic 分支是防御性的：值绑定求值把来源 panic 收敛为 `ReadFault`
    /// 并保留最后已提交值，公开 API 无法让修复刷新本身 panic；`expect`
    /// 只覆盖运行时内部不变量（例如已挂载节点缺少绑定表）。因此没有
    /// 可构造的测试，保留分支是为了不变量被破坏时仍消费并发记录的
    /// 创建/上下文/写入错误。
    fn refresh_values_once(&mut self, key: TreeSlot) -> Result<(), MountError> {
        let state = self.state.clone();
        context::install(&state, || {
            let (taken, previous_phase, previous_tree) = with_state(|state| {
                let previous_phase = state.phase;
                let previous_tree = state.building_tree;
                state.phase = Phase::Binding;
                state.building_tree = Some(key);
                state.refresh_focus = None;
                state.refresh_focus_id = None;
                (state.take_tree(key), previous_phase, previous_tree)
            });
            let Some(tree) = taken else {
                with_state(|state| {
                    state.phase = previous_phase;
                    state.building_tree = previous_tree;
                });
                return Ok(());
            };
            let mut guard = TreeRefreshGuard::new(key, tree, previous_phase, previous_tree);
            let result = catch_panic(std::panic::AssertUnwindSafe(|| {
                self.refresh_value_nodes(guard.nodes())
            }));
            guard.restore();
            let (creation, fault, write_error) = with_state(|state| {
                state.phase = previous_phase;
                state.refresh_focus = None;
                state.refresh_focus_id = None;
                (
                    state.creation_error.take(),
                    state.fault.take(),
                    state.write_error.take(),
                )
            });
            if let Err(panic) = result {
                // panic 是这次值刷新的主错误，但树已经放回；并发记录的上下文/
                // 写入错误以本轮 epoch 暂存，随失败批次收尾的
                // `end_turn_scope` 一并丢弃——批次没有 `TurnReport` 通道，
                // 首错已经经 `WindowError::Mount` 返回。创建拒绝是应用契约
                // 违反，按 detached 记录（epoch 0）留给下一次普通 turn。
                // 调用方（失败批次的修复刷新）会忽略返回值。
                self.defer_flush_errors(
                    fault
                        .map(State::context_error)
                        .into_iter()
                        .chain(write_error.map(MountError::Write)),
                );
                self.detach_repair_creation(creation);
                return Err(MountError::Panic(panic));
            }
            if let Some(fault) = fault {
                self.defer_flush_errors(write_error.map(MountError::Write));
                self.detach_repair_creation(creation);
                return Err(State::context_error(fault));
            }
            if let Some(error) = write_error {
                self.detach_repair_creation(creation);
                return Err(MountError::Write(error));
            }
            if let Some(error) = creation {
                return Err(MountError::Creation(error));
            }
            Ok(())
        })
    }

    /// 把修复值刷新里的次要创建拒绝记成 detached（epoch 0）。
    ///
    /// [`Runtime::refresh_values_once`] 只被失败行窗口批次的恢复步骤调用：
    /// 该批次没有 `TurnReport` 通道，本 turn 记录会随
    /// [`State::end_turn_scope`] 结束归属。创建拒绝是应用契约违反，不能
    /// 随恢复步骤丢弃；主错误仍是同一轮更高优先级的 Context/Write/panic，
    /// 创建拒绝作为额外记录留给下一次普通 turn。
    fn detach_repair_creation(&self, creation: Option<CreationError>) {
        let Some(error) = creation else {
            return;
        };
        self.state
            .borrow_mut()
            .record_detached_mount_error(MountError::Creation(error));
    }

    fn clear_invalid_focus(&mut self) {
        let mut state = self.state.borrow_mut();
        for key in state.trees.keys().copied().collect::<Vec<_>>() {
            let Some((slot, id)) = state.focused_record(key) else {
                continue;
            };
            // 槽位被复用后 `focused_in` 已经不再指向原身份，也必须清除。
            if !state.element_is_current(slot, id) || !state.is_focusable(slot) {
                state.set_focused_in(key, None);
            }
        }
    }

    /// 结构变化后的焦点结算只做一次批量决定；handler 造成的进一步变化在下一轮结算。
    ///
    /// blur/focus 处理器可能提交 Store；每一轮在结构刷新之前重新执行
    /// step 0/1，让焦点结算产生的删除行先进入 quarantine 再求值 memo。
    fn settle_focus(&mut self) -> Result<(), MountError> {
        const MAX_SETTLEMENTS: usize = 8;

        let state = self.state.clone();
        context::install(&state, || {
            for round in 1..=MAX_SETTLEMENTS {
                with_state(|state| state.turn.structure_rounds = round as u32);
                if !self.settle_round(true)? {
                    return Ok(());
                }
                self.settle_quarantined_memos();
                self.take_flush_faults()?;
                self.refresh_all_once()?;
            }
            // 第 8 轮恰好收敛时焦点仍然有效；只有确实还有待结算的目标才做兜底清理。
            if self.settle_round(false)? {
                with_state(|state| {
                    state.turn.structure_rounds = MAX_SETTLEMENTS as u32 + 1;
                    state.turn.budget_exceeded = true;
                });
                self.settle_quarantined_memos();
                self.take_flush_faults()?;
                self.refresh_all_once()?;
            }
            Ok(())
        })
    }

    /// 结算每个有焦点的窗口一轮；返回是否还有待结算的目标。
    fn settle_round(&mut self, keep_target: bool) -> Result<bool, MountError> {
        let mut settled = false;
        for key in self.tree_keys() {
            if let Some(settlement) = with_state(|state| state.focus_settlement(key)) {
                settled = true;
                self.apply_focus_settlement(key, settlement, keep_target)?;
            }
        }
        Ok(settled)
    }

    /// 应用一次焦点结算；`keep_target` 为 false 时只清理旧目标（第 8 轮兜底）。
    fn apply_focus_settlement(
        &mut self,
        key: TreeSlot,
        settlement: FocusSettlement,
        keep_target: bool,
    ) -> Result<(), MountError> {
        with_state(|state| {
            state.phase = Phase::Event;
            state.fault = None;
            state.write_error = None;
        });
        let mut panicked = false;
        if settlement.blur_old {
            with_state(|state| state.set_focused_in(key, None));
            panicked = self.fire_blur(settlement.old, FocusCause::Settlement);
        }
        match (keep_target, settlement.target) {
            (true, Some(target)) => {
                with_state(|state| state.set_focused_in(key, Some(target)));
                if !panicked {
                    self.fire_focus(target, FocusCause::Settlement);
                }
            }
            _ => with_state(|state| state.set_focused_in(key, None)),
        }
        // 焦点/blur 处理器同样可能记录创建拒绝、Context fault 与写入错误。
        // 三类都必须在这里取走：留下 Creation 会让之后无关的刷新/关闭请求
        // 误领这次结算的拒绝。入口只返回一个错误，其余以 typed 记录暂存到
        // 产生本次结算的 turn/批次报告。
        let (creation, fault, write_error) = with_state(|state| {
            state.phase = Phase::Idle;
            (
                state.creation_error.take(),
                state.fault.take(),
                state.write_error.take(),
            )
        });
        if let Some(fault) = fault {
            self.defer_flush_errors(
                write_error
                    .map(MountError::Write)
                    .into_iter()
                    .chain(creation.map(MountError::Creation)),
            );
            return Err(State::context_error(fault));
        }
        if let Some(error) = write_error {
            self.defer_flush_errors(creation.map(MountError::Creation));
            return Err(MountError::Write(error));
        }
        if let Some(error) = creation {
            return Err(MountError::Creation(error));
        }
        Ok(())
    }

    fn mount_plan(
        &mut self,
        plan: MountPlan,
        parent: u32,
        parent_node: Option<NodeRef>,
    ) -> Result<Vec<MountedNode>, MountError> {
        // 初始挂载在 Idle 阶段构建；Children/For/Show factory 与组件 setup 一样
        // 以挂载期阶段运行，隐式 Signal/Memo 创建才按同一规则接受。
        // 结构刷新已经处于 Binding，保持原阶段。
        let ambient = with_state(|state| state.phase);
        let _phase = (ambient == Phase::Idle).then(|| PhaseGuard::enter(Phase::Setup));
        let mut nodes = Vec::with_capacity(plan.nodes.len());
        for node in plan.nodes {
            let result = match node {
                PlanNode::Children(children) => {
                    match with_owner(parent, || catch_panic(|| children.mount())) {
                        Ok(Ok(plan)) => self.mount_plan(plan, parent, parent_node),
                        Ok(Err(error)) => Err(error),
                        Err(panic) => Err(MountError::Panic(panic)),
                    }
                }
                PlanNode::Factory(factory) => {
                    match with_owner(parent, || catch_panic(|| factory.mount())) {
                        Ok(Ok(plan)) => self.mount_plan(plan, parent, parent_node),
                        Ok(Err(error)) => Err(error),
                        Err(panic) => Err(MountError::Panic(panic)),
                    }
                }
                node => self
                    .mount_node(node, parent, parent_node)
                    .map(|node| vec![node]),
            };
            match result {
                Ok(mut mounted) => nodes.append(&mut mounted),
                Err(error) => {
                    self.release_nodes(&mut nodes);
                    return Err(error);
                }
            }
        }
        Ok(nodes)
    }

    /// 挂载期求值 Show/For 触发：memo 的 panic 属于挂载失败，不能穿过
    /// `Runtime::mount`/窗口挂载等公开入口；调用方负责释放 owner。
    fn mount_refresh(
        &mut self,
        refresh: impl FnOnce(&mut Self) -> Result<(), MountError>,
    ) -> Result<(), MountError> {
        match catch_panic(std::panic::AssertUnwindSafe(|| refresh(self))) {
            Ok(result) => result,
            Err(panic) => Err(MountError::Panic(panic)),
        }
    }

    fn mount_node(
        &mut self,
        node: PlanNode,
        parent: u32,
        parent_node: Option<NodeRef>,
    ) -> Result<MountedNode, MountError> {
        match node {
            PlanNode::Text(slot) => {
                let payload = with_state(|state| {
                    let tree = state.building_tree_key();
                    let node = state.register_node(NodeKindTag::Text, parent, parent_node);
                    let (binding, source) = {
                        let table = state.nodes.binding_table_mut(tree);
                        let binding = slot.into_binding(table);
                        (binding, table.read_slot(binding))
                    };
                    let payload = state.nodes.reserve_text(TextData {
                        binding,
                        tree,
                        node,
                    });
                    state
                        .nodes
                        .set_payload(node, payload)
                        .expect("the text node is live");
                    if let Some(source) = source {
                        state.register_consumer(
                            tree,
                            node,
                            0,
                            source,
                            crate::node::ConsumerKind::Binding,
                        );
                    }
                    payload
                });
                Ok(MountedNode::Text(payload))
            }
            PlanNode::Children(_) | PlanNode::Factory(_) => {
                unreachable!("slots are spliced by mount_plan")
            }
            PlanNode::Element(plan) => {
                let owner = with_state(|state| state.create_owner(Some(parent)));
                let element_node = with_state(|state| {
                    state.register_node(NodeKindTag::Element, owner, parent_node)
                });
                // 同一种事件只允许一个槽；第二个槽永远不会被路由到。
                let mut event_kinds = Vec::new();
                for attr in &plan.attrs {
                    if let Attr::Event(event) = attr {
                        let kind = event_kind(event);
                        if event_kinds.contains(&kind) {
                            with_state(|state| state.dispose_owner(owner));
                            return Err(MountError::DuplicateHandler(event_kind_name(kind)));
                        }
                        event_kinds.push(kind);
                    }
                }
                let children =
                    match self.mount_plan(MountPlan::new(plan.children), owner, Some(element_node))
                    {
                        Ok(children) => children,
                        Err(error) => {
                            with_state(|state| state.dispose_owner(owner));
                            return Err(error);
                        }
                    };
                let tag = plan.tag;
                let id = with_state(|state| {
                    let tree = state.building_tree_key();
                    let mut attrs: Vec<MountedAttr> = Vec::new();
                    let mut events = Vec::new();
                    let mut bindings: Vec<(PartId, BindingRef)> = Vec::new();
                    for attr in plan.attrs {
                        match attr {
                            Attr::Value { name, value } => {
                                let (part, binding) = {
                                    let table = state.nodes.binding_table_mut(tree);
                                    let part = table.part_id(BindingPart::Attr(name));
                                    let binding = match value {
                                        AttrValue::Text(read) => read.into_binding(table),
                                        AttrValue::Bool(read) => read.into_binding(table),
                                    };
                                    (part, binding)
                                };
                                // 同名属性以最后一个声明为准；先归还被替换的
                                // 槽，保证元素分配的每个槽都在它的绑定列表里。
                                if let Some(index) = attrs.iter().position(|attr| attr.name == name)
                                {
                                    let replaced = attrs.remove(index);
                                    bindings.retain(|(item, _)| *item != part);
                                    state.nodes.release_binding(tree, replaced.binding);
                                }
                                attrs.push(MountedAttr { name, binding });
                                bindings.push((part, binding));
                            }
                            Attr::Event(event) => {
                                let id = state.reserve_event(event);
                                events.push(id);
                                if let Some(record) = state.owners.get_mut(&owner) {
                                    record.resources.push(Resource::Event(id));
                                }
                            }
                        }
                    }
                    let slot = state.reserve_element(owner);
                    let id = NodeId::mint(state.id, element_node);
                    state
                        .nodes
                        .set_payload(
                            element_node,
                            u32::try_from(slot).expect("node identity exhausted"),
                        )
                        .expect("the element node is live");
                    // 每次挂载（包括同 key 重挂载）都建立新的编辑 origin；
                    // 旧挂载的 Node ID 是 StaleNode，旧派发无法命中新编辑器。
                    let local = match tag {
                        "text-input" => {
                            let origin = id.generation();
                            state.push_text_trace(TextTrace::Remount { origin });
                            LocalState::TextInput(Box::new(TextEditing::new(origin)))
                        }
                        "checkbox" => LocalState::Checkbox { checked: false },
                        _ => LocalState::None,
                    };
                    let mut inline_styles: Vec<MountedInlineStyle> =
                        Vec::with_capacity(plan.inline_styles.len());
                    for InlineStyle { property, slot } in plan.inline_styles {
                        let (part, binding) = {
                            let table = state.nodes.binding_table_mut(tree);
                            let part = table.part_id(BindingPart::Style(property));
                            let binding = match slot {
                                StyleSlot::Color(read) => read.into_binding(table),
                                StyleSlot::Length(read) => read.into_binding(table),
                                StyleSlot::Opacity(read) => read.into_binding(table),
                            };
                            (part, binding)
                        };
                        // 同一 property 重复声明时最后一个生效，被替换的槽立即归还。
                        if let Some(index) = inline_styles
                            .iter()
                            .position(|style| style.property == property)
                        {
                            let replaced: MountedInlineStyle = inline_styles.remove(index);
                            bindings.retain(|(item, _)| *item != part);
                            state.nodes.release_binding(tree, replaced.binding);
                        }
                        bindings.push((part, binding));
                        inline_styles.push(MountedInlineStyle { property, binding });
                    }
                    // 文本输入的 value 绑定需要观察相等写入；其他绑定按值变化跳过。
                    let editor_bindings: Vec<BindingRef> = if tag == "text-input" {
                        attrs
                            .iter()
                            .filter(|attr| attr.name == "value")
                            .map(|attr| attr.binding)
                            .collect()
                    } else {
                        Vec::new()
                    };
                    // 显式 memo 与闭包降级的隐式 memo 都是 `ReadSlot::Memo`；
                    // 它们在 `on:input` 下无法用相等写入结算本地编辑，挂载时
                    // 按节点报告一次开发诊断。Signal/Field 有写入尝试代数，
                    // 不参与这条诊断。
                    let value_source = if tag == "text-input" {
                        attrs
                            .iter()
                            .find(|attr| attr.name == "value")
                            .and_then(|attr| {
                                let table = state.nodes.binding_table(tree)?;
                                if table.is_text(attr.binding) {
                                    table.read_slot(attr.binding)
                                } else {
                                    None
                                }
                            })
                    } else {
                        None
                    };
                    let semantics = SnapshotSemantics::new(
                        inherent_focusable(state, tag, &events),
                        actions_for_events(state, &events),
                    );
                    let aux = state.nodes.reserve_element_aux(AuxSeed {
                        attrs,
                        class_styles: plan.class_styles,
                        inline_styles,
                        events,
                        edit: local,
                        semantics,
                    });
                    // 绑定槽就位后登记消费者；列表里的 part 与绑定槽一一对应。
                    let consumer_sources: Vec<(u16, ReadSlot, crate::node::ConsumerKind)> =
                        match state.nodes.binding_table(tree) {
                            Some(table) => bindings
                                .iter()
                                .filter_map(|(part, binding)| {
                                    table.read_slot(*binding).map(|source| {
                                        let kind = if editor_bindings.contains(binding) {
                                            crate::node::ConsumerKind::Editor
                                        } else {
                                            crate::node::ConsumerKind::Binding
                                        };
                                        (part.raw(), source, kind)
                                    })
                                })
                                .collect(),
                            // 没有任何绑定（也没有 attribute/style）的元素不建表。
                            None => Vec::new(),
                        };
                    {
                        let mut replaced = Vec::new();
                        {
                            let list = state.nodes.binding_list_mut(aux.bindings);
                            for (part, binding) in bindings {
                                if let Some(old) = list.insert(part, binding) {
                                    replaced.push(old);
                                }
                            }
                        }
                        // 防御：任何替换都必须归还旧槽，不能留在表里。
                        for old in replaced {
                            state.nodes.release_binding(tree, old);
                        }
                    }
                    for (part, source, kind) in consumer_sources {
                        state.register_consumer(tree, element_node, part, source, kind);
                    }
                    // 编辑器/复选框的本地状态必须与绑定值对账一次；静态值
                    // 没有消费者边，也要在首次值阶段初始化。
                    if matches!(tag, "text-input" | "checkbox") {
                        state.mark_value_node_dirty(tree, element_node);
                    }
                    let tag_id = state.nodes.intern_tag(tag);
                    state.nodes.place_element_data(
                        slot,
                        ElementData {
                            tag: tag_id,
                            flags: ElementFlags::NONE,
                            owner,
                            aux,
                        },
                    );
                    state.place_element(slot, MountedElement { id, children });
                    // 只在挂载时记录一次；每次挂载都新建节点，刷新不会重新
                    // 发射，按值去重只是防御性措施。
                    if event_kinds.contains(&EventKind::Input)
                        && matches!(value_source, Some(ReadSlot::Memo(_)))
                    {
                        state.push_diagnostic(RuntimeDiagnostic::MemoValueBinding { node: id });
                    }
                    slot
                });
                Ok(MountedNode::Element(id))
            }
            PlanNode::Component(plan) => {
                let label = plan.label;
                let owner = with_state(|state| state.create_owner(Some(parent)));
                let component_node = with_state(|state| {
                    state.register_node(NodeKindTag::Component, owner, parent_node)
                });
                // 组件 setup 与它返回计划的展开是一个独立的拟议结构作用域：
                // setup 里的写入拒绝由组件自己的检查点消费，不会偷走外层
                // Show/For proposal 先前的标记。成功挂载后未消费的标记在
                // 作用域退出时并入父作用域，由外层发布前检查报告。
                let write_scope = StructureWriteScope::enter();
                let mounted = with_owner(owner, || {
                    let _phase = PhaseGuard::enter(Phase::Setup);
                    catch_panic(plan.mount)
                });
                // 组件 setup 在结构 staging 中运行用户代码。setup 内的写入
                // 拒绝必须先于 setup 返回值处理：`?` 传播会把同一个拒绝误报
                // 为 Reactive(Write(Context))，忽略返回值则完全丢失。用户
                // panic 仍然按 panic 报告，标记只被消费。
                let structure_write = write_scope.take();
                let fault = with_state(|state| state.fault.take());
                let plan = match mounted {
                    Ok(Ok(plan)) => match structure_write {
                        Some(error) => {
                            with_state(|state| state.dispose_owner(owner));
                            return Err(error);
                        }
                        None => plan,
                    },
                    Ok(Err(error)) => {
                        with_state(|state| state.dispose_owner(owner));
                        return Err(structure_write.unwrap_or(error));
                    }
                    Err(panic) => {
                        with_state(|state| state.dispose_owner(owner));
                        return Err(MountError::Panic(panic));
                    }
                };
                if let Some(fault) = fault {
                    with_state(|state| state.dispose_owner(owner));
                    return Err(State::context_error(fault));
                }
                let children = match self.mount_plan(plan, owner, Some(component_node)) {
                    Ok(children) => children,
                    Err(error) => {
                        // setup 返回计划后才展开的 Children/Factory 节点与嵌套
                        // setup 同样在本组件作用域里；它们失败的同一作用域里
                        // 已记录的写入拒绝优先于这个错误（panic 除外）。
                        with_state(|state| state.dispose_owner(owner));
                        return Err(structure_failure(error, write_scope.take()));
                    }
                };
                let id = with_state(|state| {
                    *state.setup_counts.entry(label).or_default() += 1;
                    let slot = state.reserve_component(owner);
                    state
                        .nodes
                        .set_payload(
                            component_node,
                            u32::try_from(slot).expect("component identity exhausted"),
                        )
                        .expect("the component node is live");
                    state.place_component(slot, MountedComponent { owner, children });
                    slot
                });
                Ok(MountedNode::Component(id))
            }
            PlanNode::Show(plan) => {
                let owner = with_state(|state| state.create_owner(Some(parent)));
                let show_node =
                    with_state(|state| state.register_node(NodeKindTag::Show, owner, parent_node));
                let payload = with_state(|state| {
                    let tree = state.building_tree_key();
                    let (when, source) = {
                        let table = state.nodes.binding_table_mut(tree);
                        let when = plan.when.into_binding(table);
                        (when, table.read_slot(when))
                    };
                    if let Some(source) = source {
                        state.register_consumer(
                            tree,
                            show_node,
                            0,
                            source,
                            crate::node::ConsumerKind::Structural,
                        );
                    }
                    let payload = state.nodes.reserve_show(ShowData {
                        owner,
                        node: show_node,
                        when,
                        then: plan.then,
                        fallback: plan.fallback,
                        active: None,
                        structure_round: u64::MAX,
                        values_round: u64::MAX,
                    });
                    state
                        .nodes
                        .set_payload(show_node, payload)
                        .expect("the Show node is live");
                    payload
                });
                let speculation = with_state(|state| state.mark_speculation());
                if let Err(error) = self.mount_refresh(|state| state.refresh_show(payload)) {
                    // refresh_show 自己的拟议作用域已经按拒绝优先结算；
                    // 不能再消费外层作用域（或 turn 级）的标记，否则会把
                    // 外层先前的拒绝算到这次挂载错误上。
                    with_state(|state| {
                        state.rollback_speculation(speculation);
                        state.dispose_owner(owner);
                    });
                    return Err(error);
                }
                Ok(MountedNode::Show(payload))
            }
            PlanNode::For(plan) => {
                let owner = with_state(|state| state.create_owner(Some(parent)));
                let for_node =
                    with_state(|state| state.register_node(NodeKindTag::For, owner, parent_node));
                let band = with_state(|state| {
                    let band = state.next_row_band;
                    state.next_row_band += 1;
                    state.owner_bands.entry(owner).or_default().push(band);
                    band
                });
                let crate::view::ForPlan {
                    store,
                    rows,
                    driver,
                    row_height,
                    attach,
                } = plan;
                // 挂载期安装提交观察者：构造 `ForSource` 可以早于 runtime。
                attach();
                // 字段句柄按 StoreId 读取；行 factory 运行前完成注册。
                let reader = driver.store_reader();
                with_state(|state| state.register_store_reader(store, reader));
                let payload = with_state(|state| {
                    let tree = state.building_tree_key();
                    let rows = match rows {
                        ForRows::Read(read) => {
                            let (binding, source) = {
                                let table = state.nodes.binding_table_mut(tree);
                                let binding = read.into_binding(table);
                                (binding, table.read_slot(binding))
                            };
                            if let Some(source) = source {
                                state.register_consumer(
                                    tree,
                                    for_node,
                                    0,
                                    source,
                                    crate::node::ConsumerKind::Structural,
                                );
                            }
                            MountedForRows::Read(binding)
                        }
                        ForRows::Projection(filter) => MountedForRows::Projection(filter),
                    };
                    // 任一 Store 提交都让 For 重跑一次：`refresh_for` 用
                    // `row_live` 剔除已删除行，静态快照与 `Read` 来源同样需要。
                    state.register_rows_consumer(tree, for_node, store);
                    let payload = state.nodes.reserve_for(ForData {
                        owner,
                        node: for_node,
                        store,
                        rows,
                        driver,
                        row_height,
                        non_windowed_warned: false,
                        band,
                        total_rows: 0,
                        first_row: 0,
                        window_count: 0,
                        spacers: None,
                        committed_rows: None,
                        items: BTreeMap::new(),
                        order: Vec::new(),
                        structure_round: u64::MAX,
                    });
                    state
                        .nodes
                        .set_payload(for_node, payload)
                        .expect("the For node is live");
                    payload
                });
                let speculation = with_state(|state| state.mark_speculation());
                if let Err(error) = self.mount_refresh(|state| state.refresh_for(payload)) {
                    // 与 Show 相同：refresh_for 自己的拟议作用域已经按拒绝
                    // 优先结算；外层作用域先前的标记必须留给外层检查。
                    with_state(|state| {
                        state.rollback_speculation(speculation);
                        state.dispose_owner(owner);
                    });
                    return Err(error);
                }
                Ok(MountedNode::For(payload))
            }
        }
    }

    fn release_nodes(&mut self, nodes: &mut Vec<MountedNode>) {
        with_state(|state| clear_history_in_nodes(state, nodes));
        let nodes = std::mem::take(nodes);
        for node in nodes {
            let owner = match node {
                // 文本节点没有自己的 owner，登记在父 owner 下；根挂载失败时
                // 父 owner 不会被释放，所以这里直接归还节点身份与绑定槽。
                MountedNode::Text(payload) => {
                    with_state(|state| {
                        let node = state.nodes.text(payload).node;
                        state.retire_node(node);
                    });
                    None
                }
                MountedNode::Element(id) => with_state(|state| Some(state.element_owner(id))),
                MountedNode::Component(id) => with_state(|state| Some(state.components[id].owner)),
                MountedNode::Show(payload) => {
                    with_state(|state| Some(state.nodes.show(payload).owner))
                }
                MountedNode::For(payload) => {
                    with_state(|state| Some(state.nodes.for_node(payload).owner))
                }
            };
            if let Some(owner) = owner {
                with_state(|state| {
                    state.dispose_owner(owner);
                    state.unmounts += 1;
                });
            }
        }
    }

    /// 一个 turn 的绑定刷新：结构触发先求值并提交，然后才求值文本/属性/样式。
    ///
    /// 这保证结构补丁先于值补丁；同一 `(tree, node, part)` 的补丁在
    /// `BindingPatchLog` 里去重一次。
    fn refresh_nodes(&mut self, nodes: &mut [MountedNode]) -> Result<(), MountError> {
        // 结构触发失败不回滚其他节点的值绑定：值阶段仍然执行，错误在最后
        // 报告。这样同一帧里已经可提交的属性（例如 disabled）不会丢失。
        let structure = self.refresh_structure_nodes(nodes);
        let values = self.refresh_value_nodes(nodes);
        if values.is_err() {
            // 值阶段中途失败：后面的绑定没有读到删除帧，删除历史与本次
            // 提交日志必须留到重试。
            with_state(|state| state.value_stage_incomplete = true);
        }
        structure.and(values)
    }

    /// 求值一个节点列表的结构触发。一个失败的分支/行只影响它自己：
    /// 后续兄弟仍在本轮求值，错误在遍历结束后统一报告。
    fn refresh_structure_nodes(&mut self, nodes: &mut [MountedNode]) -> Result<(), MountError> {
        let mut first_error = None;
        for node in nodes {
            let result = match node {
                MountedNode::Text(_) => Ok(()),
                MountedNode::Element(id) => {
                    let mut guard = ChildrenGuard::take(ChildrenOwner::Element(*id));
                    let result = self.refresh_structure_nodes(guard.children_mut());
                    guard.restore();
                    result
                }
                MountedNode::Component(id) => {
                    let mut guard = ChildrenGuard::take(ChildrenOwner::Component(*id));
                    let result = self.refresh_structure_nodes(guard.children_mut());
                    guard.restore();
                    result
                }
                MountedNode::Show(payload) => {
                    // 只有来源写入/刚挂载的触发需要重跑；分支里的值绑定由
                    // 自己的消费者边驱动，值阶段单独处理。
                    let node = with_state(|state| state.nodes.show(*payload).node);
                    let dirty = with_state(|state| {
                        state
                            .nodes
                            .tree_of(node)
                            .is_some_and(|tree| state.take_structure_dirty(tree, node))
                    });
                    if dirty {
                        let result = self.refresh_show(*payload);
                        if result.is_err()
                            && let Some(tree) = with_state(|state| state.nodes.tree_of(node))
                        {
                            with_state(|state| state.mark_structure_node_dirty(tree, node));
                        }
                        result
                    } else {
                        // 自身触发未变时仍要下钻：分支里可能有独立变脏的嵌套触发。
                        self.refresh_show_branch_structure(*payload)
                    }
                }
                MountedNode::For(payload) => {
                    let node = with_state(|state| state.nodes.for_node(*payload).node);
                    let dirty = with_state(|state| {
                        state
                            .nodes
                            .tree_of(node)
                            .is_some_and(|tree| state.take_structure_dirty(tree, node))
                    });
                    if dirty {
                        let result = self.refresh_for(*payload);
                        if result.is_err()
                            && let Some(tree) = with_state(|state| state.nodes.tree_of(node))
                        {
                            with_state(|state| state.mark_structure_node_dirty(tree, node));
                        }
                        result
                    } else {
                        // 已挂载行里的嵌套触发独立标脏，仍需遍历到它们。
                        self.refresh_for_rows_structure(*payload)
                    }
                }
            };
            if let Err(error) = result
                && first_error.is_none()
            {
                first_error = Some(error);
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// 自身触发已结算的 Show：只把已挂载分支的结构触发继续向下求值。
    fn refresh_show_branch_structure(&mut self, payload: u32) -> Result<(), MountError> {
        let data = with_state(|state| state.nodes.take_show(payload));
        let mut guard = ShowPayloadGuard {
            payload,
            data: Some(data),
        };
        if let Some(branch) = &mut guard.data_mut().active {
            self.refresh_structure_nodes(&mut branch.children)
        } else {
            Ok(())
        }
    }

    /// 自身触发已结算的 For：只把已挂载行的结构触发继续向下求值。
    fn refresh_for_rows_structure(&mut self, payload: u32) -> Result<(), MountError> {
        let data = with_state(|state| state.nodes.take_for(payload));
        let mut guard = ForPayloadGuard {
            payload,
            data: Some(data),
        };
        let data = guard.data_mut();
        let mut first_error = None;
        for key in &data.order {
            if let Some(item) = data.items.get_mut(key)
                && let Err(error) = self.refresh_structure_nodes(&mut item.children)
                && first_error.is_none()
            {
                first_error = Some(error);
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn refresh_value_nodes(&mut self, nodes: &mut [MountedNode]) -> Result<(), MountError> {
        for node in nodes {
            match node {
                MountedNode::Text(payload) => {
                    // 只有登记过的来源写入才会标脏；静态/once 文本永不重算。
                    let dirty = with_state(|state| {
                        let data = state.nodes.text(*payload);
                        state.take_value_dirty(data.tree, data.node)
                    });
                    if dirty {
                        self.refresh_text(*payload)?;
                    }
                }
                MountedNode::Element(id) => {
                    let (tree, element_node) = with_state(|state| {
                        (
                            state.element_tree(*id),
                            state.elements.get(*id).map(|element| element.id.node()),
                        )
                    });
                    if let (Some(tree), Some(element_node)) = (tree, element_node)
                        && with_state(|state| state.take_value_dirty(tree, element_node))
                    {
                        self.refresh_element(*id);
                    }
                    let mut guard = ChildrenGuard::take(ChildrenOwner::Element(*id));
                    let result = self.refresh_value_nodes(guard.children_mut());
                    guard.restore();
                    result?;
                }
                MountedNode::Component(id) => {
                    let mut guard = ChildrenGuard::take(ChildrenOwner::Component(*id));
                    let result = self.refresh_value_nodes(guard.children_mut());
                    guard.restore();
                    result?;
                }
                MountedNode::Show(payload) => self.refresh_show_values(*payload)?,
                MountedNode::For(payload) => self.refresh_for_values(*payload)?,
            }
        }
        Ok(())
    }

    /// 求值一个文本槽；`Static`/`Once` 在挂载时已提交，不再重算。
    fn refresh_text(&mut self, payload: u32) -> Result<(), MountError> {
        let (binding, source, tree, node, skip) = with_state(|state| {
            let data = state.nodes.text(payload);
            let table = state
                .nodes
                .binding_table(data.tree)
                .expect("a mounted text node has a binding table");
            let slot = table
                .slot::<String>(data.binding)
                .expect("a mounted text binding slot is live");
            // 源的值变化代数未推进时，已提交值仍然精确；带 fault 的槽每轮重试。
            let skip = !slot.source.is_static()
                && !slot.source.is_disposed(state)
                && !table.has_fault(data.binding)
                && table.last_epoch(data.binding) == slot.source.change_epoch(state)
                && !slot.source.is_dirty(state);
            (data.binding, slot.source, data.tree, data.node, skip)
        });
        if source.is_static() || skip {
            return Ok(());
        }
        let next = source.evaluate::<String>();
        with_state(|state| {
            state.binding_evaluations = state.binding_evaluations.saturating_add(1);
            let epoch = source.change_epoch(state);
            let mut value_patch = None;
            let mut fault = None;
            {
                let table = state.nodes.binding_table_mut(tree);
                let Some(slot) = table.slot_mut::<String>(binding) else {
                    return;
                };
                match next {
                    ReadValue::Value(value) => {
                        let old = slot.current.clone();
                        if old.as_ref() != Some(&value) {
                            slot.current = Some(value.clone());
                            value_patch = Some((old, value));
                        }
                        slot.fault = None;
                        if let Some(epoch) = epoch {
                            slot.record_epoch(epoch);
                        }
                    }
                    ReadValue::Fault(next_fault) => {
                        // 读取失败保留最后已提交文本；没有最后值时呈现为空串。
                        // 不记录 epoch，下一轮继续重试。
                        slot.fault = Some(next_fault.clone());
                        fault = Some(next_fault);
                    }
                }
            }
            if let Some((old, value)) = value_patch {
                state.record_binding_patch(tree, node, BindingPart::Text, old, Some(value), None);
                state.mark_building_tree_changed();
            }
            if let Some(fault) = fault {
                state.record_read_fault(fault);
            }
        });
        let failed = with_state(|state| {
            state
                .nodes
                .binding_table(tree)
                .is_some_and(|table| table.has_fault(binding))
        });
        if failed {
            // 读取失败保留最后值；下一帧继续重试，直到来源恢复或节点卸载。
            with_state(|state| state.mark_value_node_dirty(tree, node));
        }
        Ok(())
    }

    /// 求值 Show 活动分支里的值绑定；结构阶段已经决定分支。
    fn refresh_show_values(&mut self, payload: u32) -> Result<(), MountError> {
        let data = with_state(|state| state.nodes.take_show(payload));
        let mut guard = ShowPayloadGuard {
            payload,
            data: Some(data),
        };
        let round = with_state(|state| state.refresh_round);
        let show = guard.data_mut();
        // 结构阶段刚预刷新过这个分支时，值阶段不再把同一批 binding 求值一次。
        if show.values_round == round {
            return Ok(());
        }
        if let Some(branch) = &mut show.active {
            self.refresh_value_nodes(&mut branch.children)?;
        }
        show.values_round = round;
        Ok(())
    }

    /// 求值已挂载行的值绑定；结构阶段已经完成行的挂载/卸载。
    fn refresh_for_values(&mut self, payload: u32) -> Result<(), MountError> {
        let data = with_state(|state| state.nodes.take_for(payload));
        let mut guard = ForPayloadGuard {
            payload,
            data: Some(data),
        };
        let data = guard.data_mut();
        for key in &data.order {
            if let Some(item) = data.items.get_mut(key) {
                self.refresh_value_nodes(&mut item.children)?;
            }
        }
        Ok(())
    }

    fn refresh_element(&mut self, id: usize) {
        // 属性求值会读取用户 memo；panic 时 guard 把旧 attrs/styles 放回元素，
        // 已提交界面因此保持完整。
        let mut scratch = ElementScratchGuard::take(id);
        let Some(tree) = with_state(|state| state.element_tree(id)) else {
            return;
        };
        let node = with_state(|state| state.elements[id].id.node());

        // 先收集槽来源与已提交值；求值用户闭包期间不持有 State 借用。
        // 没有绑定（也没有 attribute/style）的树没有绑定表，直接跳过求值。
        let attr_plans: Vec<AttrPlan> = with_state(|state| {
            let Some(table) = state.nodes.binding_table(tree) else {
                return Vec::new();
            };
            scratch
                .attrs()
                .iter()
                .map(|attr| AttrPlan::describe(table, attr.name, attr.binding))
                .collect()
        });
        // 属性列表在 scratch 里，已提交值仍从绑定槽读取；文本编辑器据此
        // 辨认模型写入。先确定 value 绑定：文本输入用它观察每次写入尝试，
        // 其它绑定只在值变化代数推进时求值。
        let value_binding = scratch
            .attrs()
            .iter()
            .find(|attr| attr.name == "value")
            .map(|attr| attr.binding);
        let value_is_editor = with_state(|state| state.element_tag(id) == "text-input");
        let attr_evaluate: Vec<bool> = with_state(|state| {
            let Some(table) = state.nodes.binding_table(tree) else {
                return attr_plans.iter().map(|_| true).collect();
            };
            attr_plans
                .iter()
                .map(|plan| {
                    if plan.source.is_static() {
                        return false;
                    }
                    let editor_value = value_is_editor
                        && plan.name == "value"
                        && plan.value_type == BindingType::Text
                        && Some(plan.binding) == value_binding;
                    let epoch = if editor_value {
                        plan.source.epoch(state)
                    } else {
                        plan.source.change_epoch(state)
                    };
                    plan.source.is_disposed(state)
                        || table.has_fault(plan.binding)
                        || table.last_epoch(plan.binding) != epoch
                        || plan.source.is_dirty(state)
                })
                .collect()
        });
        let attr_values: Vec<Option<ReadValue<AttrCurrent>>> = attr_plans
            .iter()
            .zip(attr_evaluate)
            .map(|(plan, should_evaluate)| {
                if should_evaluate {
                    plan.evaluate()
                } else {
                    None
                }
            })
            .collect();
        let style_plans: Vec<StylePlan> = with_state(|state| {
            let Some(table) = state.nodes.binding_table(tree) else {
                return Vec::new();
            };
            scratch
                .styles()
                .iter()
                .map(|style| StylePlan::describe(table, style.property, style.binding))
                .collect()
        });
        let style_evaluate: Vec<bool> = with_state(|state| {
            let Some(table) = state.nodes.binding_table(tree) else {
                return style_plans.iter().map(|_| true).collect();
            };
            style_plans
                .iter()
                .map(|plan| {
                    if plan.source.is_static() {
                        return false;
                    }
                    plan.source.is_disposed(state)
                        || table.has_fault(plan.binding)
                        || table.last_epoch(plan.binding) != plan.source.change_epoch(state)
                        || plan.source.is_dirty(state)
                })
                .collect()
        });
        let style_values: Vec<Option<ReadValue<StyleValue>>> = style_plans
            .iter()
            .zip(style_evaluate)
            .map(|(plan, should_evaluate)| {
                if should_evaluate {
                    plan.evaluate()
                } else {
                    None
                }
            })
            .collect();

        let mut attrs_changed = false;
        let mut styles_changed = false;
        let mut had_fault = false;
        let mut faults = Vec::new();
        with_state(|state| {
            for (plan, next) in attr_plans.iter().zip(attr_values) {
                if next.is_some() {
                    state.binding_evaluations = state.binding_evaluations.saturating_add(1);
                }
                match next {
                    // 静态/once 值与跳过的动态值都保持已提交值。
                    None => {}
                    Some(ReadValue::Value(next)) => {
                        attrs_changed |= plan.commit_value(state, tree, node, next);
                        // 成功求值后记录代数；故障不记录，下一轮重试。
                        let editor_value = value_is_editor
                            && plan.name == "value"
                            && plan.value_type == BindingType::Text
                            && Some(plan.binding) == value_binding;
                        let epoch = if editor_value {
                            plan.source.epoch(state)
                        } else {
                            plan.source.change_epoch(state)
                        };
                        if let Some(epoch) = epoch {
                            state
                                .nodes
                                .binding_table_mut(tree)
                                .record_epoch(plan.binding, epoch);
                        }
                    }
                    Some(ReadValue::Fault(fault)) => {
                        // 失败不替换 current：属性保持最后已提交值，首次失败则缺席。
                        plan.mark_fault(state, tree, fault.clone());
                        faults.push(fault);
                        had_fault = true;
                    }
                }
            }
            for (plan, next) in style_plans.iter().zip(style_values) {
                if next.is_some() {
                    state.binding_evaluations = state.binding_evaluations.saturating_add(1);
                }
                match next {
                    None => {}
                    Some(ReadValue::Value(next)) => {
                        styles_changed |= plan.commit_value(state, tree, node, next);
                        if let Some(epoch) = plan.source.change_epoch(state) {
                            state
                                .nodes
                                .binding_table_mut(tree)
                                .record_epoch(plan.binding, epoch);
                        }
                    }
                    Some(ReadValue::Fault(fault)) => {
                        plan.mark_fault(state, tree, fault.clone());
                        faults.push(fault);
                        had_fault = true;
                    }
                }
            }
            for fault in faults {
                state.record_read_fault(fault);
            }
        });
        if had_fault {
            // 带 fault 的槽保留最后值，并在下一帧继续重试。
            with_state(|state| state.mark_value_node_dirty(tree, node));
        }
        let (committed, epoch) = match value_binding {
            Some(binding) => with_state(|state| {
                let Some(table) = state.element_binding_table(id) else {
                    return (String::new(), None);
                };
                let committed = table.text_current(binding).unwrap_or_default().to_owned();
                // 只有文本 `value` 绑定有编辑器写入代数；bool 绑定不参与结算。
                let epoch = if table.is_text(binding) {
                    table.read_slot(binding).and_then(|slot| slot.epoch(state))
                } else {
                    None
                };
                (committed, epoch)
            }),
            None => (String::new(), None),
        };
        let has_value_binding = value_binding.is_some();
        with_state(|state| {
            let attrs = scratch.take_attrs();
            let styles = scratch.take_styles();
            let mut local_changed = false;
            // 已提交的 `checked` 绑定先读出来，避免同时借用本地编辑状态。
            let bound = attrs
                .iter()
                .find(|attr| attr.name == "checked")
                .and_then(|attr| {
                    state
                        .element_binding_table(id)
                        .and_then(|table| table.bool_current(attr.binding))
                });
            let event = {
                if let LocalState::Checkbox { checked } = state.element_local_mut(id)
                    && let Some(value) = bound
                    && *checked != value
                {
                    *checked = value;
                    local_changed = true;
                }
                *state.element_attrs_mut(id) = attrs;
                *state.element_inline_styles_mut(id) = styles;
                let turn = state.current_turn_epoch();
                match state.element_local_mut(id) {
                    // 没有 `value` 源的输入是非受控控件：本地文本是唯一权威，
                    // 不能按空绑定把它重置为空串。
                    LocalState::TextInput(editor) if has_value_binding => {
                        editor.observe(&committed, epoch, turn)
                    }
                    _ => None,
                }
            };
            if let Some(event) = event {
                // stale settlement 与未归一化的 settlement 不改变屏幕上的文本。
                local_changed |= matches!(
                    event,
                    TextTrace::Settlement {
                        normalized: true,
                        ..
                    } | TextTrace::ExternalReset { .. }
                        | TextTrace::CompositionCancelledByReset { .. }
                );
                state.push_text_trace(event);
            }
            if attrs_changed || styles_changed || local_changed {
                state.mark_element_changed(id);
            }
        });
    }

    fn refresh_show(&mut self, payload: u32) -> Result<(), MountError> {
        let data = with_state(|state| state.nodes.take_show(payload));
        let mut guard = ShowPayloadGuard {
            payload,
            data: Some(data),
        };
        let show = guard.data_mut();
        let round = with_state(|state| state.refresh_round);
        // 同一触发每轮最多求值一次；本轮挂载的行/分支不会在尾随结构遍历里重跑。
        if show.structure_round == round {
            return Ok(());
        }
        show.structure_round = round;
        // 本次 Show 求值的写入标记归属：从 `when` 求值到分支发布都属于同一
        // 个拟议结构；嵌套 Show/For 与组件 setup 各有自己的作用域。
        let write_scope = StructureWriteScope::enter();
        let node = show.node;
        let binding = show.when;
        let tree = with_state(|state| state.nodes.tree_of(node))
            .expect("a mounted Show node belongs to a tree");
        let (source, committed, skip) = with_state(|state| {
            let table = state
                .nodes
                .binding_table(tree)
                .expect("a mounted Show node has a binding table");
            let slot = table
                .slot::<bool>(binding)
                .expect("a mounted Show binding slot is live");
            // 值变化代数未推进且没有 fault 时，已提交分支仍然精确。
            let skip = !slot.source.is_static()
                && slot.current.is_some()
                && !slot.source.is_disposed(state)
                && !table.has_fault(binding)
                && table.last_epoch(binding) == slot.source.change_epoch(state)
                && !slot.source.is_dirty(state);
            (slot.source, slot.current, skip)
        });
        // `Static`/`Once` 在挂载时提交；动态源失败时保持当前分支。
        let active = if source.is_static() {
            let Some(active) = committed else {
                return Ok(());
            };
            active
        } else if skip {
            committed.expect("a skipped Show slot has a committed branch")
        } else {
            with_state(|state| {
                state.binding_evaluations = state.binding_evaluations.saturating_add(1);
            });
            match source.evaluate::<bool>() {
                ReadValue::Value(value) => {
                    let changed = committed != Some(value);
                    with_state(|state| {
                        let epoch = source.change_epoch(state);
                        if let Some(slot) = state
                            .nodes
                            .binding_table_mut(tree)
                            .slot_mut::<bool>(binding)
                        {
                            slot.fault = None;
                            if changed {
                                slot.current = Some(value);
                            }
                            if let Some(epoch) = epoch {
                                slot.record_epoch(epoch);
                            }
                        }
                        if changed {
                            state.record_binding_patch(
                                tree,
                                node,
                                BindingPart::ShowWhen,
                                committed,
                                Some(value),
                                None,
                            );
                        }
                    });
                    value
                }
                ReadValue::Fault(fault) => {
                    // 读取失败不伪造 false：保持当前分支，并报告 typed fault。
                    // 分支里的结构触发仍要在这一帧继续向下求值。
                    with_state(|state| {
                        if let Some(slot) = state
                            .nodes
                            .binding_table_mut(tree)
                            .slot_mut::<bool>(binding)
                        {
                            slot.fault = Some(fault.clone());
                        }
                        state.record_read_fault(fault);
                        // 带 fault 的触发保留当前分支，下一帧继续重试。
                        state.mark_structure_node_dirty(tree, node);
                    });
                    if let Some(branch) = &mut show.active {
                        self.refresh_structure_nodes(&mut branch.children)?;
                    }
                    return Ok(());
                }
            }
        };
        let wanted = if active {
            Some(true)
        } else if show.fallback.is_some() {
            Some(false)
        } else {
            None
        };
        let branch_changed = show.active.as_ref().map(|branch| branch.which) != wanted;
        if !branch_changed {
            // 分支保持挂载时，嵌套的 Show/For 触发仍属于结构阶段。
            if let Some(branch) = &mut show.active {
                self.refresh_structure_nodes(&mut branch.children)?;
            }
            return Ok(());
        }

        // 拟议分支的预挂载/预刷新会写补丁；被拒绝的分支必须把补丁和
        // dirty 标记回滚到拟议之前，快照与 revision 都保持原样。
        let speculation = with_state(|state| state.mark_speculation());
        // factory 返回的 Children/Factory 节点在 mount_plan 中运行，嵌套
        // 组件 setup 与预刷新也会执行用户代码；整个拟议结构都处于显式
        // staging 作用域，发布前统一检查写入拒绝。
        let _staging = StructureStagingGuard::enter();
        let replacement = match wanted {
            Some(which) => {
                let owner = with_state(|state| state.create_owner(Some(show.owner)));
                let factory = if which {
                    &show.then
                } else {
                    show.fallback.as_ref().expect("fallback is present")
                };
                let mounted = with_owner(owner, || catch_panic(|| factory.mount()));
                // Show 分支 factory 与行 factory 同属结构 staging；写入拒绝
                // 让拟议分支整批失败，旧分支保持挂载。用户 panic 优先于写入
                // 标记（标记仍被消费，不能泄漏），返回的 Err 则让写入拒绝
                // 胜出，避免 setup 的 `?` 把同一个拒绝误报成 Reactive(Write)。
                let structure_write = write_scope.take();
                let plan = match mounted {
                    Ok(Ok(plan)) => match structure_write {
                        Some(error) => {
                            with_state(|state| {
                                state.dispose_owner(owner);
                                state.rollback_speculation(speculation);
                            });
                            return self.reject_show_branch(show, error);
                        }
                        None => plan,
                    },
                    Ok(Err(error)) => {
                        with_state(|state| {
                            state.dispose_owner(owner);
                            state.rollback_speculation(speculation);
                        });
                        return self.reject_show_branch(show, structure_write.unwrap_or(error));
                    }
                    Err(panic) => {
                        with_state(|state| {
                            state.dispose_owner(owner);
                            state.rollback_speculation(speculation);
                        });
                        return self.reject_show_branch(show, MountError::Panic(panic));
                    }
                };
                let children = match self.mount_plan(plan, owner, Some(show.node)) {
                    Ok(children) => children,
                    Err(error) => {
                        // mount_plan 自身失败已经拒绝了拟议结构；同一作用域里
                        // 已记录的写入拒绝仍优先报告（panic 除外），不能让
                        // 后来的挂载错误把它降级成静默丢弃。
                        with_state(|state| {
                            state.dispose_owner(owner);
                            state.rollback_speculation(speculation);
                        });
                        return self.reject_show_branch(
                            show,
                            structure_failure(error, write_scope.take()),
                        );
                    }
                };
                Some(MountedBranch {
                    which,
                    owner,
                    children,
                })
            }
            None => None,
        };

        // 先刷新拟议分支；失败时释放它并保留旧分支，结构提交是最后一步。
        let mut replacement = replacement;
        if let Some(branch) = &mut replacement {
            let result = catch_panic(std::panic::AssertUnwindSafe(|| {
                self.refresh_nodes(&mut branch.children)
            }));
            let failure = match result {
                Ok(Ok(())) => None,
                Ok(Err(error)) => Some(error),
                Err(panic) => Some(MountError::Panic(panic)),
            };
            if let Some(error) = failure {
                // 预刷新失败已经拒绝拟议分支；同一分支展开里已记录的写入
                // 拒绝优先于预刷新返回的错误（panic 除外）。
                with_state(|state| {
                    clear_history_in_nodes(state, &branch.children);
                    state.dispose_owner(branch.owner);
                    state.rollback_speculation(speculation);
                    state.unmounts += 1;
                });
                return self.reject_show_branch(show, structure_failure(error, write_scope.take()));
            }
        }

        // 整个拟议分支（factory、mount_plan 展开与预刷新）已完整展开；
        // 发布前再检查一次。factory 之后才执行的 Children/Factory 节点、
        // 嵌套组件 setup 与预刷新里的嵌套结构都可能在早期检查之后写入。
        if replacement.is_some()
            && let Some(error) = write_scope.take()
        {
            if let Some(branch) = &mut replacement {
                with_state(|state| {
                    clear_history_in_nodes(state, &branch.children);
                    state.dispose_owner(branch.owner);
                    state.rollback_speculation(speculation);
                    state.unmounts += 1;
                });
            }
            return self.reject_show_branch(show, error);
        }

        if let Some(branch) = &show.active {
            with_state(|state| clear_history_in_nodes(state, &branch.children));
        }
        if let Some(branch) = show.active.take() {
            with_state(|state| {
                state.dispose_owner(branch.owner);
                state.unmounts += 1;
            });
        }
        // 拟议分支的预刷新已经提交了分支里的值；值阶段不再重跑这一轮。
        if replacement.is_some() {
            show.values_round = round;
        }
        show.active = replacement;
        if branch_changed {
            with_state(State::mark_building_tree_changed);
        }
        Ok(())
    }

    /// 拟议分支被拒绝后的收尾：保留的旧分支仍是已提交结构，它里面的
    /// Show/For 触发仍要在这一帧继续求值；拟议分支的错误保持为第一个
    /// 错误，保留分支的错误留到下一轮重新报告。
    fn reject_show_branch(
        &mut self,
        show: &mut ShowData,
        error: MountError,
    ) -> Result<(), MountError> {
        if let Some(branch) = &mut show.active {
            let _ = self.refresh_structure_nodes(&mut branch.children);
        }
        Err(error)
    }

    /// 行集来源/投影被拒绝后的收尾。
    ///
    /// 已提交行的嵌套结构仍要在这帧继续求值；同一次求值里的用户 key
    /// 选择器或 `FilterSpec::matches` 留下的写入拒绝随这次拒绝一起结束。
    /// 标记先于已提交行刷新被丢弃：已提交行的 Show/For 不是本次拟议结构，
    /// 不能继承这次拒绝的标记。外层作用域先前的标记在更深的槽里，本层
    /// 只消费自己求值期间的记录。这条提前返回若留下标记，它会在下一次
    /// 公开刷新里冒充那一次刷新的首个错误，并让刷新在任何树被刷新之前中止。
    fn reject_for_rows(
        &mut self,
        for_node: &mut ForData,
        write_scope: &StructureWriteScope,
        error: MountError,
    ) -> Result<(), MountError> {
        write_scope.discard();
        let _ = self.refresh_committed_for_rows(for_node);
        Err(error)
    }

    fn refresh_for(&mut self, payload: u32) -> Result<(), MountError> {
        let data = with_state(|state| state.nodes.take_for(payload));
        let mut guard = ForPayloadGuard {
            payload,
            data: Some(data),
        };
        let for_node = guard.data_mut();
        let round = with_state(|state| state.refresh_round);
        // 同一触发每轮最多求值一次；本轮挂载的行不会在尾随结构遍历里重跑。
        if for_node.structure_round == round {
            return Ok(());
        }
        for_node.structure_round = round;
        // 本次 For 求值的写入标记归属：行集来源、key 选择器、行 factory 与
        // 行内嵌套结构都在这个作用域内。嵌套 Show/For 与组件 setup 各自
        // 压入更深的作用域，只结算自己的标记。
        let write_scope = StructureWriteScope::enter();
        let node = for_node.node;
        let tree = with_state(|state| state.nodes.tree_of(node))
            .expect("a mounted For node belongs to a tree");
        // 1) 求值行集来源。源失败时保留最后一次提交的行；首次失败视为空列表。
        let mut source_error = None;
        let rows: Option<RowSet> = match for_node.rows {
            MountedForRows::Read(binding) => {
                let (source, committed, skip) = with_state(|state| {
                    let table = state
                        .nodes
                        .binding_table(tree)
                        .expect("a mounted For node has a binding table");
                    let slot = table
                        .slot::<RowSet>(binding)
                        .expect("a mounted For binding slot is live");
                    // 行集 memo 的值变化 algebra 未推进时，投影保持不变；带
                    // fault 的槽仍每轮重试。
                    let skip = !slot.source.is_static()
                        && slot.current.is_some()
                        && !slot.source.is_disposed(state)
                        && !table.has_fault(binding)
                        && table.last_epoch(binding) == slot.source.change_epoch(state)
                        && !slot.source.is_dirty(state);
                    (slot.source, slot.current.clone(), skip)
                });
                if source.is_static() || skip {
                    committed
                } else {
                    with_state(|state| {
                        state.binding_evaluations = state.binding_evaluations.saturating_add(1);
                    });
                    match source.evaluate::<RowSet>() {
                        ReadValue::Value(next) => {
                            let changed = committed.as_ref() != Some(&next);
                            with_state(|state| {
                                let epoch = source.change_epoch(state);
                                if let Some(slot) = state
                                    .nodes
                                    .binding_table_mut(tree)
                                    .slot_mut::<RowSet>(binding)
                                {
                                    slot.fault = None;
                                    if changed {
                                        slot.current = Some(next.clone());
                                    }
                                    if let Some(epoch) = epoch {
                                        slot.record_epoch(epoch);
                                    }
                                }
                                if changed {
                                    state.record_binding_patch(
                                        tree,
                                        node,
                                        BindingPart::ForEach,
                                        committed.clone(),
                                        Some(next.clone()),
                                        None,
                                    );
                                }
                            });
                            Some(next)
                        }
                        ReadValue::Fault(fault) => {
                            with_state(|state| {
                                if let Some(slot) = state
                                    .nodes
                                    .binding_table_mut(tree)
                                    .slot_mut::<RowSet>(binding)
                                {
                                    slot.fault = Some(fault.clone());
                                }
                                state.record_read_fault(fault);
                                // 带 fault 的触发保留最后行集，下一帧继续重试。
                                state.mark_structure_node_dirty(tree, node);
                            });
                            // 槽位可能已写入一个被拒绝的拟议投影；源失败时回到
                            // 最后一次真正提交的行集，而不是那个拟议值。
                            for_node.committed_rows.clone()
                        }
                    }
                }
            }
            MountedForRows::Projection(filter) => match for_node.driver.projection_rowset(filter) {
                Ok(next) => Some(next),
                Err(error) => {
                    source_error = Some(MountError::Store(error));
                    for_node.committed_rows.clone()
                }
            },
        };
        if let Some(rows) = &rows
            && rows.store() != for_node.store
        {
            let error = MountError::WrongStore {
                expected: for_node.store,
                found: rows.store(),
            };
            return self.reject_for_rows(for_node, &write_scope, error);
        }
        if let Some(error) = source_error {
            return self.reject_for_rows(for_node, &write_scope, error);
        }
        // 2) 投影变化时用驱动快照重建键映射：重复键在任何行挂载之前拒绝。
        // 同一份投影（含等价的独立 Arc）不重复运行用户 key 选择器。
        let projection_changed = match (&rows, &for_node.committed_rows) {
            (Some(next), Some(committed)) => next != committed,
            (Some(_), None) | (None, Some(_)) => true,
            (None, None) => false,
        };
        let driver = Rc::clone(&for_node.driver);
        let mut projection_failure = None;
        if projection_changed && let Some(next) = &rows {
            let mut buckets: BTreeMap<u64, Vec<RowId>> = BTreeMap::new();
            for id in next.ids().iter().copied() {
                // key 选择器是用户代码；panic 时不改写已提交的行映射。
                let hash = match catch_panic(|| driver.key_hash(id)) {
                    Ok(Some(hash)) => hash,
                    // 已删除的行不再挂载；遗留身份的完整策略属于行身份工作。
                    Ok(None) => continue,
                    Err(panic) => {
                        projection_failure = Some(MountError::Panic(panic));
                        break;
                    }
                };
                let mut panic = None;
                let duplicate = buckets.get(&hash).is_some_and(|bucket| {
                    bucket
                        .iter()
                        .any(|other| match catch_panic(|| driver.key_eq(*other, id)) {
                            Ok(equal) => equal,
                            Err(caught) => {
                                panic = Some(caught);
                                true
                            }
                        })
                });
                if let Some(panic) = panic {
                    projection_failure = Some(MountError::Panic(panic));
                    break;
                }
                if duplicate {
                    projection_failure = Some(MountError::DuplicateKey);
                    break;
                }
                buckets.entry(hash).or_default().push(id);
            }
        }
        if let Some(error) = projection_failure {
            // 拟议行集被拒绝：已提交的行映射、窗口与 spacer 保持原样。
            // 拒绝本身的错误保持为第一个错误；key 选择器写入的标记随本次
            // 拒绝结束，不遗留到下一次刷新。
            return self.reject_for_rows(for_node, &write_scope, error);
        }
        // total 来自行集快照本身；静态快照里已删除的行不挂载，但仍计入声明范围，
        // 窗口因此保留一个空槽而不是报错或回退。
        let total = rows.as_ref().map_or(0, RowSet::len);
        if for_node.row_height.is_none()
            && total > NON_WINDOWED_FOR_WARN_ROWS
            && !for_node.non_windowed_warned
        {
            for_node.non_windowed_warned = true;
            with_state(|state| {
                state.push_diagnostic(RuntimeDiagnostic::NonWindowedFor { total_rows: total });
            });
        }
        let previous_order = for_node.order.clone();
        let previous_first = for_node.first_row;
        let previous_total = for_node.total_rows;
        let had_spacers = for_node.spacers.is_some();

        let mut first = 0;
        let mut count = total;
        if for_node.row_height.is_some() {
            if for_node.spacers.is_none() {
                let spacers =
                    with_state(|state| ensure_spacers(state, for_node.owner, Some(for_node.node)));
                for_node.spacers = Some(spacers);
            }
            let requested = with_state(|state| state.row_windows.get(&for_node.band).copied())
                .unwrap_or(RowWindow {
                    first: 0,
                    count: DEFAULT_WINDOW_ROWS,
                });
            first = requested.first.min(total);
            count = requested.count.min(total - first);
            // 聚焦行在窗口外一行以内时扩大窗口，保留它的节点、caret 与组合；
            // 更远则由宿主在应用新窗口前完成 blur 与组合取消。只在已挂载行
            // 里查找焦点所属行，因此刷新成本与总行数无关。
            let focused = with_state(|state| {
                let focused = state.refresh_focus?;
                let focused_id = state.refresh_focus_id?;
                // 槽位可能已被同帧挂载的兄弟子树复用；旧身份不再挂载时
                // 不能把新行当成本次刷新前的焦点行。
                if !state.element_is_current(focused, focused_id) {
                    return None;
                }
                for_node
                    .items
                    .iter()
                    .find(|(_, item)| contains_element(state, &item.children, focused))
                    .map(|(id, _)| *id)
            });
            if let Some(row) = focused {
                // 投影变化时按新顺序定位；未变化时用已提交行下标，保持 O(窗口)。
                let index = if projection_changed {
                    rows.as_ref()
                        .and_then(|rows| rows.ids().iter().position(|id| *id == row))
                } else {
                    for_node.items.get(&row).map(|item| item.row_index)
                };
                if let Some(index) = index {
                    if index + 1 == first {
                        first = index;
                        count += 1;
                    } else if index == first + count {
                        count += 1;
                    }
                    count = count.min(total - first);
                    if index < first || index >= first + count {
                        with_state(|state| {
                            state.window_focus_dropped = state.refresh_focus_id;
                        });
                    }
                }
            }
        }

        let mut order = Vec::with_capacity(count);
        let mut fresh = Vec::new();
        let mut row_indices = Vec::new();
        // 预挂载的 fresh 行会写入补丁和 dirty 标记；行挂载失败并释放时
        // 一起回滚，未提交的行不影响 revision。
        let speculation = with_state(|state| state.mark_speculation());
        // 整批拟议行（行 factory、每个返回计划的 mount_plan 展开）都属于
        // 结构 staging；写入拒绝在发布前统一检查。
        let _staging = StructureStagingGuard::enter();
        let mut mount_failure = None;
        if let Some(rows) = &rows {
            for index in first..first + count {
                let id = rows.ids()[index];
                // 静态快照可能早于删除：已删除的行不再挂载，也不进入已提交顺序，
                // 已挂载的旧项随普通卸载路径移除。遗留身份的完整策略属于行身份工作。
                if !driver.row_live(id) {
                    continue;
                }
                order.push(id);
                if for_node.items.contains_key(&id) {
                    row_indices.push((id, index));
                    continue;
                }
                let owner = with_state(|state| state.create_owner(Some(for_node.owner)));
                let snapshot = match catch_panic(|| driver.row_snapshot(id)) {
                    Ok(Some(snapshot)) => snapshot,
                    Ok(None) => {
                        with_state(|state| state.dispose_owner(owner));
                        order.pop();
                        continue;
                    }
                    Err(panic) => {
                        with_state(|state| state.dispose_owner(owner));
                        mount_failure = Some(MountError::Panic(panic));
                        break;
                    }
                };
                let erased = ErasedRowView {
                    id,
                    store: ErasedStore {
                        store: for_node.store,
                    },
                    row: snapshot,
                };
                let mounted = with_owner(owner, || catch_panic(|| driver.mount_row(erased)));
                // 行 factory 是结构 staging 的用户入口：返回 Ok 也不能带着
                // 被拒绝的写入提交；返回 Err 时写入拒绝优先，避免 setup 的
                // `?` 误报为 Reactive(Write)；用户 panic 优先于写入标记。
                let structure_write = write_scope.take();
                let plan = match mounted {
                    Ok(Ok(plan)) => match structure_write {
                        Some(error) => {
                            with_state(|state| state.dispose_owner(owner));
                            mount_failure = Some(error);
                            break;
                        }
                        None => plan,
                    },
                    Ok(Err(error)) => {
                        with_state(|state| state.dispose_owner(owner));
                        mount_failure = Some(
                            structure_write
                                .unwrap_or_else(|| MountError::FactoryFailed(Box::new(error))),
                        );
                        break;
                    }
                    Err(panic) => {
                        with_state(|state| state.dispose_owner(owner));
                        mount_failure = Some(MountError::FactoryPanicked(panic));
                        break;
                    }
                };
                let children = self.mount_plan(plan, owner, Some(for_node.node));
                // 行 factory 返回的计划此时才展开：Children/Factory 节点与
                // 嵌套组件 setup 都在 factory 检查之后运行。行的拟议结构
                // 完成后再检查一次；mount_plan 自身失败时消费标记，保留
                // 首个错误（包括 panic）。
                let structure_write = write_scope.take();
                let children = match children {
                    Ok(children) => match structure_write {
                        Some(error) => {
                            with_state(|state| state.dispose_owner(owner));
                            mount_failure = Some(error);
                            break;
                        }
                        None => children,
                    },
                    Err(error) => {
                        // 行 factory 返回的计划此时才展开；Children/Factory
                        // 节点与嵌套 setup 的写入拒绝记录在同一 staging 作用域，
                        // 优先于展开时遇到的错误（panic 除外）。
                        with_state(|state| state.dispose_owner(owner));
                        mount_failure = Some(structure_failure(error, structure_write));
                        break;
                    }
                };
                let instance = with_state(|state| {
                    let instance = state.next_instance;
                    state.next_instance += 1;
                    instance
                });
                fresh.push((
                    id,
                    MountedItem {
                        owner,
                        row_index: index,
                        instance,
                        children,
                    },
                ));
            }
        }
        // 最后一道发布前检查：整批拟议行已经全部展开。任何在行检查之后
        // 才落下的 staging 写入都让本批不提交，错误留在同一个 turn。
        if rows.is_some()
            && let Some(error) = write_scope.take()
        {
            mount_failure.get_or_insert(error);
        }
        if let Some(error) = mount_failure {
            // 拟议窗口没有提交：丢弃预挂载行和它们的补丁/dirty 标记。
            with_state(|state| state.rollback_speculation(speculation));
            self.release_items(&mut fresh);
            // 保留行不是拟议结构：它们里面的结构触发仍要在这一帧继续求值。
            let _ = self.refresh_committed_for_rows(for_node);
            return Err(error);
        }

        let keep: BTreeSet<RowId> = order.iter().copied().collect();
        let removed: Vec<RowId> = for_node
            .items
            .keys()
            .filter(|id| !keep.contains(id))
            .copied()
            .collect();
        for id in removed {
            if let Some(item) = for_node.items.remove(&id) {
                with_state(|state| clear_history_in_nodes(state, &item.children));
                with_state(|state| {
                    state.dispose_owner(item.owner);
                    state.unmounts += 1;
                });
            }
        }
        for (id, item) in fresh {
            for_node.items.insert(id, item);
        }
        for (id, index) in row_indices {
            if let Some(item) = for_node.items.get_mut(&id) {
                item.row_index = index;
            }
        }
        for_node.order = order;
        // 投影只在窗口挂载成功后提交：失败帧不会留下新顺序与旧行下标的分叉。
        for_node.committed_rows = rows;
        // 行带字段只在窗口化 For 上构成结构变化：未窗口化 For 的
        // `first_row`/`total_rows` 不在快照里（见 `collect_row_bands`），
        // 静态行集里从未挂载的已删除行消失不能提交新 revision。
        let row_band = for_node.host_row_band().is_some();
        let structural_changed = previous_order != for_node.order
            || (row_band && (previous_first != first || previous_total != total))
            || (!had_spacers && for_node.spacers.is_some());
        if structural_changed {
            with_state(State::mark_building_tree_changed);
        }
        // 行内嵌套的 Show/For 触发仍属于结构阶段；值绑定由值阶段求值，
        // 保证结构补丁先于值补丁。一行失败不影响后续行，错误在最后报告。
        let first_error = self.refresh_committed_for_rows(for_node);
        if let (Some(row_height), Some((top, bottom))) = (for_node.row_height, for_node.spacers) {
            let mounted = for_node.order.len().min(total - first);
            with_state(|state| {
                set_spacer_height(state, top, first, row_height);
                set_spacer_height(state, bottom, total - first - mounted, row_height);
            });
        }
        for_node.total_rows = total;
        for_node.first_row = first;
        for_node.window_count = count;
        if for_node.row_height.is_some() {
            // 本批请求的窗口已经消费并提交；失败的 turn 据此决定是否需要
            // 修复刷新。只有批量 turn 内的刷新才记录，普通刷新不留下标记。
            let band = for_node.band;
            with_state(|state| {
                if let Some(batch) = &mut state.row_window_batch
                    && batch.bands.contains(&band)
                {
                    batch.applied.insert(band);
                }
            });
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// 继续求值已提交行里的嵌套结构触发，返回第一个错误。
    ///
    /// 拟议窗口被拒绝时，已提交的行不是拟议结构：它们不能随拟议一起冻结，
    /// 否则失败行仍在行集里的每一帧都会跳过这些行里的 Show/For 触发。
    fn refresh_committed_for_rows(&mut self, for_node: &mut ForData) -> Option<MountError> {
        let mut first_error = None;
        for key in &for_node.order {
            if let Some(item) = for_node.items.get_mut(key)
                && let Err(error) = self.refresh_structure_nodes(&mut item.children)
                && first_error.is_none()
            {
                first_error = Some(error);
            }
        }
        first_error
    }

    fn release_items(&mut self, items: &mut Vec<(RowId, MountedItem)>) {
        for (_, item) in items.drain(..) {
            with_state(|state| {
                state.dispose_owner(item.owner);
                state.unmounts += 1;
            });
        }
    }

    /// 指针点击：解析到元素后走 closest-wins 路由，并返回 turn 报告。
    pub fn click_text(&mut self, text: &str) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Text(text.to_owned()),
            "click target not found",
            "click target not found",
            Self::activate_node,
        )
    }

    /// 指针点击：解析到元素后走 closest-wins 路由，并返回 turn 报告。
    pub fn click_label(&mut self, label: &str) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "click target not found",
            "click target not found",
            Self::activate_node,
        )
    }

    /// 已解析目标的直接 click：只运行该元素自己的 click handler 与节点默认。
    ///
    /// 不回溯祖先、不执行 capture/bubble、不触发表单提交；需要完整路由时用
    /// [`Self::activate_node`] 或 `dispatch_intent`。
    pub fn click_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            if with_state(|state| state.element_effectively_disabled(element)) {
                return Ok(TurnReport::default());
            }
            let tree = with_state(|state| state.tree_for_element(element));
            // 收尾 flush 可能发布早先失败 turn 保留的帧；turn 开始时的已提交
            // 影子才是宿主看到的上一次提交。
            let frames = CommittedFrameBaseline::capture();
            // 直接原语只接受自身有 click 处理器或节点内建默认的元素；
            // 普通容器需要完整路由，回到 activate_node。
            let handled = with_state(|state| {
                state.has_click_handler(element) || state.element_tag(element) == "checkbox"
            });
            if !handled {
                return Err(DispatchError::WrongKind {
                    node,
                    operation: NodeOperation::Click,
                });
            }
            let mut click = ClickEvent::new(
                EventSource::Accessibility,
                node,
                None,
                None,
                1,
                Modifiers::default(),
            );
            let _phase = self.enter_event_phase();
            // 与 route_click 相同：节点默认可能在自己的收尾里先提交处理器
            // 写入，外层 finish_turn 只剩零 revision 差。证据在收尾 flush
            // 之后才比较，memo 链的后续传播才会计入。
            let writes_before = with_state(State::write_witness);
            let revision_before = with_state(|state| state.next_tree_revision);
            let mut report = TurnReport::default();
            let stop = self
                .run_click_event(element, EventKind::Click, &mut click, &mut report)?
                .unwrap_or(false);
            // 直接原语只跳过路由，不改变默认动作的门：与路由激活一样，
            // consume/prevent_default 都阻止节点默认。
            let mut nested_finalized = false;
            if !stop && !click.is_consumed() && !click.prevents_default() && report.is_ok() {
                nested_finalized = self.apply_click_default(
                    element,
                    false,
                    EventSource::Accessibility,
                    &mut report,
                )?;
            }
            report.extend_outcome(click.is_consumed(), click.prevents_default());
            with_state(|state| state.phase = Phase::Idle);
            if nested_finalized {
                // 复选默认的 change turn 已经刷新并结算了本 turn；直接
                // click 只补一次幂等的 record drain，不再重跑刷新。
                self.drain_turn_state(&mut report);
                self.drain_queued_intents(&mut report);
            } else {
                self.finish_turn_committed(&mut report);
            }
            let turn_committed = with_state(|state| state.next_tree_revision) != revision_before;
            let handler_wrote = with_state(State::write_witness) != writes_before;
            // 嵌套默认可能已经提交了整个 turn，使收尾只剩零 revision 差；
            // 处理器自己的可见写入仍随那次提交进入呈现。等值对齐与恢复的
            // 相同帧没有影子差异，保持沉默。reveal 同样只取已提交帧。
            let diff = frames.diff_since(tree);
            if diff.moved || (turn_committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 路由后的激活：capture → 最近普通 handler → bubble → 节点/表单默认。
    fn activate_element(
        &mut self,
        element: usize,
        source: EventSource,
    ) -> Result<(TurnReport, bool), DispatchError> {
        if with_state(|state| state.element_effectively_disabled(element)) {
            return Ok((TurnReport::default(), false));
        }
        let node = with_state(|state| state.elements[element].id);
        self.route_click(node, source, None, None, 1, Modifiers::default())
    }

    /// 完整 click 路由；`hit` 是原始命中节点，普通处理器按 closest-wins 选择。
    ///
    /// 返回的报告附带本 turn 是否已经收尾：嵌套的 change/submit 默认在
    /// 自己的 turn 里运行刷新，route_click 因而跳过第二次收尾（失败 factory
    /// 不会被重跑）；没有嵌套默认时由 route_click 自己收尾。
    fn route_click(
        &mut self,
        hit: NodeId,
        source: EventSource,
        position: Option<crate::view::Point>,
        button: Option<crate::view::MouseButton>,
        click_count: u8,
        modifiers: Modifiers,
    ) -> Result<(TurnReport, bool), DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            // 本 turn 的 click 处理器可能写状态，但节点默认（受控复选框的
            // change）会在自己的收尾里先提交这次写入；外层 finish_turn 再看
            // 不到 revision 差。这里记录派发前的写入证据与整次路由的
            // revision 水位，收尾后把“真实处理器写入 + 本 turn 确实提交过”
            // 补进 changed。证据窗口覆盖到默认动作的收尾 flush 之后：
            // memo 链的后续跳只在 flush 里重算，提前取样会漏掉它们。
            let writes_before = with_state(State::write_witness);
            let revision_before = with_state(|state| state.next_tree_revision);
            let hit_element = with_state(|state| state.element_for_node(hit))?;
            if with_state(|state| state.element_effectively_disabled(hit_element)) {
                return Ok((TurnReport::default(), false));
            }
            let tree = with_state(|state| state.tree_for_element(hit_element));
            // 收尾 flush 可能发布早先失败 turn 保留的帧；turn 开始时的已提交
            // 影子才是宿主看到的上一次提交。
            let frames = CommittedFrameBaseline::capture();
            let path = with_state(|state| state.element_path(hit_element));
            let normal = with_state(|state| state.closest_click_target(hit))?;
            let mut click = ClickEvent::new(source, hit, position, button, click_count, modifiers);
            let _phase = self.enter_event_phase();
            let mut report = TurnReport::default();
            let mut stopped = false;

            for element in &path {
                if self
                    .run_click_event(*element, EventKind::ClickCapture, &mut click, &mut report)?
                    .unwrap_or(false)
                {
                    stopped = true;
                    break;
                }
            }
            if !stopped
                && let Some(element) = normal
                && self
                    .run_click_event(element, EventKind::Click, &mut click, &mut report)?
                    .unwrap_or(false)
            {
                stopped = true;
            }
            if !stopped {
                for element in path.iter().rev().skip(1) {
                    if self
                        .run_click_event(*element, EventKind::ClickBubble, &mut click, &mut report)?
                        .unwrap_or(false)
                    {
                        stopped = true;
                        break;
                    }
                }
            }
            if !stopped && click_count >= 2 {
                let target = with_state(|state| state.closest_dblclick_target(hit_element));
                if let Some(element) = target
                    && self
                        .run_click_event(element, EventKind::DblClick, &mut click, &mut report)?
                        .unwrap_or(false)
                {
                    stopped = true;
                }
            }
            let mut nested_finalized = false;
            if !stopped
                && !click.is_consumed()
                && !click.prevents_default()
                && report.is_ok()
                && !self.turn_budget_exceeded()
                && let Some(element) = normal
            {
                nested_finalized = self.apply_click_default(element, true, source, &mut report)?;
            }
            report.extend_outcome(click.is_consumed(), click.prevents_default());
            with_state(|state| state.phase = Phase::Idle);
            if nested_finalized {
                // 嵌套 change/submit 已经运行了本 turn 的刷新并结算了 turn
                // 状态与排队 Intent；外层只补一次 record drain（幂等），不再
                // 重跑刷新。
                self.drain_turn_state(&mut report);
                self.drain_queued_intents(&mut report);
            } else {
                self.finish_turn_committed(&mut report);
            }
            let handler_wrote = with_state(State::write_witness) != writes_before;
            // 嵌套默认（change/activate）可能已经提交了整个 turn，使这里
            // 的收尾看不到 revision 差；处理器自己的可见写入仍随那次提交
            // 进入呈现，按本 turn 的 revision 水位补报。同一收尾发布的保留
            // 帧按已提交影子差异置位；等值对齐与恢复的相同帧保持沉默。
            // reveal 同样只取已提交帧。
            let turn_committed = with_state(|state| state.next_tree_revision) != revision_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (turn_committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok((report, true))
        })
    }

    /// 运行一个 click 家族槽；返回该阶段是否有处理器以及是否停止传播。
    fn run_click_event(
        &mut self,
        element: usize,
        kind: EventKind,
        click: &mut ClickEvent,
        report: &mut TurnReport,
    ) -> Result<Option<bool>, DispatchError> {
        let Some((event_id, event)) = with_state(|state| state.take_element_event(element, kind))
        else {
            return Ok(None);
        };
        let node = with_state(|state| state.elements[element].id);
        click.set_current_target(node);
        let outcome = invoke_click_event(event_id, event, click);
        let stop = record_handler_stop(outcome, report)
            || click.is_consumed()
            || self.turn_budget_exceeded();
        Ok(Some(stop))
    }

    /// 内建 click 默认：复选框切换；`allow_submit` 为 false 时不触发表单提交。
    ///
    /// 返回值表示嵌套的 change/submit 是否已经结束本 turn 的收尾（刷新是否
    /// 已经运行）；外层 route_click/keydown 据此跳过自己的收尾，避免失败
    /// 的 factory 被同一个 turn 重跑。
    fn apply_click_default(
        &mut self,
        element: usize,
        allow_submit: bool,
        source: EventSource,
        report: &mut TurnReport,
    ) -> Result<bool, DispatchError> {
        if with_state(|state| state.element_tag(element) == "checkbox") {
            let next = with_state(|state| match state.element_local(element) {
                LocalState::Checkbox { checked } => Some(!checked),
                _ => None,
            });
            let Some(next) = next else {
                return Ok(false);
            };
            let id = with_state(|state| state.elements[element].id);
            let (changed, finalized) = self.change_node_inner(id, next, source)?;
            report.absorb(changed);
            return Ok(finalized);
        }
        if !allow_submit || !with_state(|state| state.is_submit_button(element)) {
            return Ok(false);
        }
        let Some(form) = with_state(|state| state.ancestor_form(element)) else {
            return Ok(false);
        };
        if !with_state(|state| state.has_event(form, EventKind::Submit)) {
            return Ok(false);
        }
        let form = with_state(|state| state.elements[form].id);
        let (submitted, finalized) = self.submit_node_inner(form, source)?;
        report.absorb(submitted);
        Ok(finalized)
    }

    /// 路由一个 typed Intent；窗口/activation 目标先校验再询问处理器。
    ///
    /// 在处理器内再次派发时进入本 turn 的 FIFO 队列，等外层 turn flush 后
    /// 按入队顺序执行；不重入同一棵树的 flush。
    pub fn dispatch_intent(&mut self, intent: Intent) -> Result<TurnReport, DispatchError> {
        {
            let mut state = self.state.borrow_mut();
            if state.phase != Phase::Idle {
                if state.turn.queued_intents.len() >= TurnBudget::DEFAULT.handlers as usize {
                    state.turn.budget_exceeded = true;
                } else {
                    let epoch = state.current_turn_epoch();
                    state
                        .turn
                        .queued_intents
                        .push_back(QueuedIntent { epoch, intent });
                }
                return Ok(TurnReport::default());
            }
        }
        let _turn = self.begin_direct_turn()?;
        self.dispatch_intent_now(intent)
    }

    fn dispatch_intent_now(&mut self, intent: Intent) -> Result<TurnReport, DispatchError> {
        match intent.payload() {
            IntentPayload::KeyDown {
                key,
                code,
                modifiers,
                repeat,
            } => {
                return self.dispatch_keydown_intent(intent.target(), key, code, modifiers, repeat);
            }
            IntentPayload::Press { caret } => {
                return self.dispatch_press_intent(intent.target(), caret);
            }
            IntentPayload::Click {
                position,
                button,
                click_count,
            } => {
                return match intent.target() {
                    EventTarget::Node(node) => {
                        let state = self.state.clone();
                        context::install(&state, || {
                            with_state(|state| state.element_for_node(node))?;
                            self.route_click(
                                node,
                                intent.source(),
                                position,
                                button,
                                click_count,
                                intent.modifiers(),
                            )
                            .map(|(report, _)| report)
                        })
                    }
                    EventTarget::Window(window) => {
                        if !self.state.borrow().intent_window_usable(window) {
                            return Err(DispatchError::TargetClosed);
                        }
                        Ok(TurnReport::default())
                    }
                    EventTarget::App => Ok(TurnReport::default()),
                };
            }
            IntentPayload::Activate => {}
        }
        match intent.target() {
            EventTarget::Node(_) => Ok(TurnReport::default()),
            EventTarget::Window(window) => {
                if !self.state.borrow().intent_window_usable(window) {
                    return Err(DispatchError::TargetClosed);
                }
                Ok(TurnReport::default())
            }
            EventTarget::App => Ok(TurnReport::default()),
        }
    }

    /// 路由原语：等价于派发一个指针 Click Intent。
    pub fn activate_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        self.dispatch_intent(Intent::click(node))
    }

    /// 命中节点最终会激活的元素；`None` 表示没有可用的 click 目标。
    ///
    /// 宿主在按下时解析并记住该目标，松开时再用同一目标比较，避免容器
    /// 子节点或槽位复用把激活落到错误元素。自身或祖先禁用返回 `None`。
    pub fn click_target(&self, node: NodeId) -> Result<Option<NodeId>, DispatchError> {
        let state = self.state.borrow();
        match state.closest_click_target(node)? {
            Some(element) => Ok(Some(state.elements[element].id)),
            None => Ok(None),
        }
    }

    /// 命中节点最终会触发的 dblclick 元素；`None` 表示没有可用的双击目标。
    ///
    /// 宿主在按下时与 [`Self::click_target`] 分开解析并记住该目标：它只在
    /// 松开时 `click_count >= 2` 且普通 click 目标为空时接管，因此单次点击
    /// 的分派不变。自身或祖先禁用返回 `None`。
    pub fn dblclick_target(&self, node: NodeId) -> Result<Option<NodeId>, DispatchError> {
        let state = self.state.borrow();
        let element = state.element_for_node(node)?;
        if state.element_effectively_disabled(element) {
            return Ok(None);
        }
        Ok(state
            .closest_dblclick_target(element)
            .map(|element| state.elements[element].id))
    }

    /// 节点是否处于禁用子树；宿主据此抑制 hover/press 与激活。
    pub fn node_effectively_disabled(&self, node: NodeId) -> Result<bool, DispatchError> {
        let state = self.state.borrow();
        let element = state.element_for_node(node)?;
        Ok(state.element_effectively_disabled(element))
    }

    /// Press turn：最近可聚焦祖先获得焦点，text-input 按宿主偏移放置 caret。
    ///
    /// 禁用目标（含禁用祖先）不改变焦点；隐藏或挂起窗口由目标校验拒绝。
    fn dispatch_press_intent(
        &mut self,
        target: EventTarget,
        caret: Option<usize>,
    ) -> Result<TurnReport, DispatchError> {
        let EventTarget::Node(node) = target else {
            return Ok(TurnReport::default());
        };
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            let path = with_state(|state| state.element_path(element));
            if path
                .iter()
                .any(|element| with_state(|state| state.element_is_disabled(*element)))
            {
                return Ok(TurnReport::default());
            }
            let focusable = path
                .iter()
                .rev()
                .copied()
                .find(|element| with_state(|state| state.is_focusable(*element)));
            let focus_node =
                focusable.map(|element| with_state(|state| state.elements[element].id));
            let tree = with_state(|state| state.tree_for_element(element))
                .ok_or(DispatchError::StaleNode(node))?;
            // 收尾 flush 可能发布早先失败 turn 保留的帧；turn 开始时的已提交
            // 影子才是宿主看到的上一次提交。
            let frames = CommittedFrameBaseline::capture();
            // 焦点/blur 处理器的可见写入可能落在别的树；写入证据只在本次
            // turn 确实提交过任何树时计入，不能只看被按压树的 revision。
            let revision_before = with_state(|state| state.next_tree_revision);
            let writes_before = with_state(State::write_witness);
            let baseline = self.focus_baseline(tree, focusable);
            let mut report = TurnReport::default();
            // 焦点移动的收尾 flush 失败属于本 turn；按压入口返回报告，宿主
            // 记录诊断后继续处理后续消息，不再升级成命令派发错误。
            let moved = with_state(|state| state.focused_in(tree)) != focusable;
            let mut caret_eligible = true;
            let mut finalize = None;
            if moved {
                let result = self.move_focus(tree, focusable);
                caret_eligible = result.is_ok();
                finalize = Some(result);
            }
            if caret_eligible {
                // focus handler 可能写入并重挂载；caret 只落在 flush 后仍然聚焦、
                // 仍是同一个 text-input 的目标上。失败的 flush 没有补发刷新，
                // caret 不能落在未发布的树上。
                if let (Some(focus_node), Some(caret)) = (focus_node, caret)
                    && let Some(focusable) =
                        with_state(|state| state.element_for_node(focus_node).ok())
                    && with_state(|state| state.focused_in(tree)) == Some(focusable)
                    && with_state(|state| state.element_tag(focusable)) == "text-input"
                {
                    let length = with_state(|state| text_length(state.element_local(focusable)));
                    let offset = caret.min(length);
                    let changed = with_state(|state| {
                        let LocalState::TextInput(editor) = state.element_local_mut(focusable)
                        else {
                            return false;
                        };
                        if editor.is_composing() {
                            return false;
                        }
                        let changed = editor.caret != offset
                            || editor.anchor != offset
                            || editor.selection != Some((offset, offset));
                        editor.caret = offset;
                        editor.anchor = offset;
                        editor.selection = Some((offset, offset));
                        editor.history.break_run();
                        if changed {
                            state.mark_element_changed(focusable);
                        }
                        changed
                    });
                    if changed {
                        // caret 落位先提交，让收尾的对账以它为基线；这次
                        // 提交是否构成呈现变化由 turn 开始时的已提交影子
                        // 判定，本地 caret 的移动本身不是证据。
                        if let Some(key) = with_state(|state| state.tree_for_element(focusable)) {
                            with_state(|state| state.commit_tree_revision(key));
                        }
                    }
                }
            }
            if let Some(result) = finalize {
                // 收尾恰好一次，且在 caret 之后：排队 Intent 在 caret 落位后
                // 才 drain，多树的其余失败也仍归属本 turn 的报告。
                self.finish_focus_turn(&mut report, result, baseline);
            } else {
                self.finish_turn_plain(&mut report);
            }
            // 刷新已经运行并失败时 `refresh_tree_once` 仍提交焦点/caret
            // 所在的树；刷新之前的失败（settle/fault）没有新快照，宿主的
            // 已提交帧仍是旧的。提交之后才报错的收尾同样算这次提交。
            // caret 只在 flush 成功时落位，失败路径没有额外的 caret 变化。
            let turn_committed = with_state(|state| state.next_tree_revision) != revision_before;
            let handler_wrote = with_state(State::write_witness) != writes_before;
            // 同一收尾在任一树里发布的保留帧也是呈现变化；处理器写入是
            // 等值提交的补充证据，只在本次 turn 确实提交过时计入。reveal
            // 只取已提交帧：caret 落位已由上面的提交进入影子，本地 caret
            // 的移动不另置位。
            let diff = frames.diff_since(Some(tree));
            if diff.moved || (turn_committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 一个 keydown turn：capture → closest 普通 handler → bubble → L4 默认。
    fn dispatch_keydown_intent(
        &mut self,
        target: EventTarget,
        key: Key,
        code: Code,
        modifiers: Modifiers,
        repeat: bool,
    ) -> Result<TurnReport, DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            // `Some` 表示这次 keydown 走了普通路由：reveal 由已提交影子
            // 判定；`None` 是组合中的直接处理，已经在内层按同一影子合并。
            let (mut report, frame) = match target {
                EventTarget::Node(node) => {
                    let element = with_state(|state| state.element_for_node(node))?;
                    if with_state(|state| state.element_local(element).is_composing()) {
                        let report = self.keydown_node_inner(node, key)?;
                        (report, None)
                    } else {
                        let window = with_state(|state| {
                            state.tree_for_element(element).and_then(|tree| match tree {
                                TreeSlot::Window(key) => state.window_ctx(key),
                                TreeSlot::Root => None,
                            })
                        });
                        let (report, frame) = self.route_keydown(
                            Some(element),
                            window,
                            key,
                            code,
                            modifiers,
                            repeat,
                            target,
                        )?;
                        (report, Some(frame))
                    }
                }
                EventTarget::Window(window) => {
                    if !with_state(|state| state.intent_window_usable(window)) {
                        return Err(DispatchError::TargetClosed);
                    }
                    let focused =
                        with_state(|state| state.presented_focus_in(TreeSlot::Window(window.key)));
                    // 组合中的按键不进入普通路由与 L4 默认；窗口目标与节点
                    // 目标必须遵守同一条 L0 规则。
                    if let Some(element) = focused
                        && with_state(|state| state.element_local(element).is_composing())
                    {
                        let node = with_state(|state| state.elements[element].id);
                        let report = self.keydown_node_inner(node, key)?;
                        (report, None)
                    } else {
                        // 事件 target 是路由节点：窗口目标有焦点时是焦点
                        // Node，Window 只在没有焦点时作为窗口根 fallback。
                        let event_target = match focused {
                            Some(element) => {
                                EventTarget::Node(with_state(|state| state.elements[element].id))
                            }
                            None => target,
                        };
                        let (report, frame) = self.route_keydown(
                            focused,
                            Some(window),
                            key,
                            code,
                            modifiers,
                            repeat,
                            event_target,
                        )?;
                        (report, Some(frame))
                    }
                }
                EventTarget::App => (TurnReport::default(), None),
            };
            // 路由 keydown 的显露只看两次提交之间的差异：派发前的本地帧
            // 可能带着失败的 turn 留下的未发布位置（失败的组合取消、保留
            // 的文本编辑），不能作为比较基线。节点目标的 caret 默认还可以
            // 移动未持有焦点的输入，已提交的 caret/组合变化一并并入报告。
            // 组合中的直接处理已在 `keydown_node_inner` 里按已提交影子合并，
            // App 目标没有树；两者都不再补充本地探针。
            if let Some(frame) = frame {
                let mut reveal = report.reveal();
                reveal.merge(frame.reveal());
                report.set_reveal(reveal);
            }
            Ok(report)
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn route_keydown(
        &mut self,
        hit: Option<usize>,
        window: Option<WindowCtx>,
        key: Key,
        code: Code,
        modifiers: Modifiers,
        repeat: bool,
        target: EventTarget,
    ) -> Result<(TurnReport, RoutedKeyFrame), DispatchError> {
        // 禁用子树整次不派发：capture、target、bubble 与 L4 默认都属于派发。
        // 节点目标与窗口目标共用 `hit`（窗口目标是呈现焦点），同一规则优先于
        // 任何 handler；没有焦点时 `hit` 为 `None`，窗口根 fallback 照常运行。
        if let Some(element) = hit
            && with_state(|state| state.element_effectively_disabled(element))
        {
            return Ok((TurnReport::default(), RoutedKeyFrame::default()));
        }
        let path = hit
            .map(|element| with_state(|state| state.element_path(element)))
            .unwrap_or_default();
        // 路由开始时的已提交指纹：收尾提交之后用它和写入证据一起判定
        // changed，而不是把“推进了 revision”本身当成呈现变化。
        let frame_before = hit.and_then(|element| {
            with_state(|state| {
                state
                    .tree_for_element(element)
                    .map(|tree| (tree, state.reveal_probe(tree)))
            })
        });
        // 路由节点自己的完整文本帧。RevealProbe 只有焦点元素的 caret 与
        // preedit，没有文本值：节点目标的 caret 默认作用在不持有焦点的
        // 输入上，值阶段又可能在收尾里发布上一 turn 的模型写入。两者都
        // 是已提交帧的变化，必须按路由节点比较。窗口目标有焦点时 `hit`
        // 就是焦点节点；没有焦点时不存在可比较的元素帧。
        let hit_frame_before = hit.and_then(|element| {
            with_state(|state| {
                let node = state.elements.get(element)?.id;
                text_frame(state, node, element).map(|frame| (element, node, frame))
            })
        });
        // 路由开始时的已提交呈现。失败的 turn 可能把未发布的本地帧留在
        // 树里（组合取消移除、保留的文本编辑），值阶段也可能在这个收尾里
        // 发布上一 turn 的模型写入；派发前后的本地帧不是宿主看到的上一次
        // 提交，changed/reveal 必须与提交时重建的影子比较。
        let routed_tree = hit
            .and_then(|element| with_state(|state| state.tree_for_element(element)))
            .or_else(|| window.map(|window| TreeSlot::Window(window.key)));
        let routed_revision = routed_tree.map(|tree| self.tree_revision(tree));
        let committed_before = routed_tree.and_then(|tree| {
            with_state(|state| state.tree(tree).and_then(|tree| tree.committed.clone()))
        });
        // 被路由元素与提交前焦点元素的身份：caret/selection 变化只在这两个
        // 仍挂载的输入上并入 reveal。
        let routed_identity = hit.and_then(|element| {
            with_state(|state| state.elements.get(element).map(|held| (element, held.id)))
        });
        let focused_before = routed_tree.and_then(|tree| {
            with_state(|state| {
                state
                    .presented_focus_in(tree)
                    .map(|element| (element, state.elements[element].id))
            })
        });
        // 收尾 flush 刷新所有树：别的窗口里上一 turn 未结算的模型写入也会
        // 在这次 turn 里发布。`changed` 描述整次 turn 已提交的呈现，因此
        // 同时记录每棵树的提交水位与影子；reveal 仍只取被路由树的帧。
        let trees_before: Vec<(TreeSlot, u64, Option<Rc<CommittedPresentation>>)> =
            with_state(|state| {
                state
                    .trees
                    .iter()
                    .map(|(key, tree)| (*key, tree.revision, tree.committed.clone()))
                    .collect()
            });
        // caret/selection 默认只改本地位置；收尾没有提交时恢复（见下）。
        let caret_baseline = matches!(
            key,
            Key::ArrowLeft | Key::ArrowRight | Key::Home | Key::End | Key::PageUp | Key::PageDown
        )
        .then_some(hit)
        .flatten()
        .and_then(|element| {
            with_state(|state| match state.element_local(element) {
                LocalState::TextInput(editor) => Some(CaretBaseline {
                    node: state.elements[element].id,
                    element,
                    caret: editor.caret,
                    anchor: editor.anchor,
                    selection: editor.selection,
                    dirty: state.tree_dirty_baseline(element),
                }),
                LocalState::Checkbox { .. } | LocalState::None => None,
            })
        });
        let _phase = self.enter_event_phase();
        // 节点/窗口 keydown 处理器可能写状态，而 L4 默认（Tab 遍历、Enter
        // 激活、Backspace/Delete 编辑）会在自己的收尾里先提交这次写入；外层
        // finish_turn 随后看不到 revision 差。记录派发前的写入证据与整次
        // 路由的 revision 水位，收尾后补报“真实处理器写入 + 本 turn 确实
        // 提交过”。证据窗口覆盖到默认动作的收尾 flush 之后：memo 链的后续
        // 跳只在 flush 里重算，提前取样会漏掉它们；默认内部 handler 由各自
        // 的 turn 报告负责。
        let writes_before = with_state(State::write_witness);
        let revision_before = with_state(|state| state.next_tree_revision);
        let mut key_event = KeyEvent::with_details(key, code, modifiers, repeat, target);
        let mut report = TurnReport::default();
        let mut stopped = false;

        for element in &path {
            if let Some(stop) = self.run_key_event(
                *element,
                EventKind::KeyDownCapture,
                &mut key_event,
                &mut report,
            )? && stop
            {
                stopped = true;
                break;
            }
        }
        let mut ran_normal = false;
        if !stopped {
            for element in path.iter().rev() {
                if let Some(stop) =
                    self.run_key_event(*element, EventKind::KeyDown, &mut key_event, &mut report)?
                {
                    ran_normal = true;
                    stopped = stop;
                    break;
                }
            }
        }
        if !stopped
            && !ran_normal
            && let Some(window) = window
            && let Some(stop) = self.run_window_key_event(window, &mut key_event, &mut report)?
        {
            stopped = stop;
        }
        if !stopped {
            for element in path.iter().rev().skip(1) {
                if let Some(stop) = self.run_key_event(
                    *element,
                    EventKind::KeyDownBubble,
                    &mut key_event,
                    &mut report,
                )? && stop
                {
                    stopped = true;
                    break;
                }
            }
        }
        let mut turn_finalized = false;
        if !stopped
            && !key_event.is_consumed()
            && !key_event.prevents_default()
            && !self.turn_budget_exceeded()
        {
            turn_finalized = self.apply_key_default(hit, window, key, modifiers, &mut report)?;
        }
        report.extend_outcome(key_event.is_consumed(), key_event.prevents_default());
        with_state(|state| state.phase = Phase::Idle);
        // 嵌套默认（Tab 的焦点移动、Enter/Space 的 change/submit/激活、
        // Backspace/Delete 的编辑）已经在自己的收尾里刷新并结算了 turn。
        // 再跑收尾会重试失败的 Show/For，把同一个 factory 错误重复写进
        // 报告并重跑用户 factory；这里只补结算本 turn 的其余记录与排队
        // Intent。普通收尾不用 `finish_turn`：它把“推进了 revision”直接
        // 当成 changed，早先失败 turn 遗留的脏帧会让一次等值提交谎报变化。
        if turn_finalized {
            self.drain_turn_state(&mut report);
            self.drain_queued_intents(&mut report);
        } else {
            self.finish_turn_plain(&mut report);
        }
        let committed = with_state(|state| state.next_tree_revision) != revision_before;
        // 路由节点的树是否提交了这次 turn。caret 默认的本地恢复与帧差
        // 判定都按这棵树：另一棵树（例如 handler 写入的另一个窗口）提交
        // 不能让未发布的本地位置留下，也不能把它算成本节点的变化。
        let routed_committed = match (routed_tree, routed_revision) {
            (Some(tree), Some(revision)) => self.tree_revision(tree) != revision,
            _ => false,
        };
        // 未提交的 caret 默认从未发布：把本地位置恢复到默认之前，下一次
        // turn 的基线（caret/anchor/selection）才与已提交帧一致。
        if let Some(baseline) = caret_baseline.as_ref()
            && !routed_committed
        {
            with_state(|state| restore_caret_frame(state, baseline));
        }
        let handler_wrote = with_state(State::write_witness) != writes_before;
        // 提交后的差异按两次已提交影子计算：树里任一文本帧/复选值/焦点/
        // 结构或快照渲染内容（纯文本、属性、样式）的移动都计入
        // changed，caret/组合显露只来自已提交帧。影子总在首次提交时建立；
        // 缺失时回退到派发前后的本地探针（内部不变量的防御路径，正常入口
        // 走不到）。
        let (frame, frame_moved) = match (routed_committed, committed_before.as_deref()) {
            (true, Some(before)) => {
                let after = routed_tree.and_then(|tree| {
                    with_state(|state| state.tree(tree).and_then(|tree| tree.committed.clone()))
                });
                match after {
                    Some(after) => {
                        let frame =
                            committed_routed_frame(before, &after, routed_identity, focused_before);
                        (frame, frame.moved)
                    }
                    // 树在 turn 里被卸载：界面消失本身就是呈现变化。
                    None => (
                        RoutedKeyFrame {
                            moved: true,
                            ..RoutedKeyFrame::default()
                        },
                        true,
                    ),
                }
            }
            (true, None) => live_routed_frame(frame_before.as_ref(), hit_frame_before.as_ref()),
            (false, _) => (RoutedKeyFrame::default(), false),
        };
        // 收尾 flush 也可能在别的树里发布已提交帧（多窗口共享的模型写入）；
        // 本 turn 推进了哪棵树的 revision，就比较哪棵树的影子。
        let mut presentation_moved = frame_moved;
        if committed {
            for (key, revision, before) in &trees_before {
                if Some(*key) == routed_tree {
                    continue;
                }
                let after = with_state(|state| {
                    state
                        .tree(*key)
                        .map(|tree| (tree.revision, tree.committed.clone()))
                });
                let Some((after_revision, after)) = after else {
                    continue;
                };
                if after_revision == *revision {
                    continue;
                }
                presentation_moved |= match (before.as_deref(), after.as_deref()) {
                    (Some(before), Some(after)) => before.differs(after),
                    _ => true,
                };
            }
        }
        // 默认动作（遍历、激活嵌套的 change/click）可能已经提交了整个
        // turn；keydown 处理器自己的可见写入仍随那次提交进入呈现。空
        // handler 与受控对齐不产生写入证据或已提交帧差，保持 silent；
        // 失败的 turn 留下的等值本地帧随之后的提交也不报告。
        if committed && (handler_wrote || presentation_moved) {
            report.mark_changed();
        }
        Ok((report, frame))
    }

    /// 运行一个 keydown 槽；None 表示该阶段没有处理器。
    fn run_key_event(
        &mut self,
        element: usize,
        kind: EventKind,
        key_event: &mut KeyEvent,
        report: &mut TurnReport,
    ) -> Result<Option<bool>, DispatchError> {
        let Some((event_id, event)) = with_state(|state| state.take_element_event(element, kind))
        else {
            return Ok(None);
        };
        let node = with_state(|state| state.elements[element].id);
        key_event.set_current_target(EventTarget::Node(node));
        let result = invoke_event(event_id, event, |event| match event {
            Event::KeyDown(handler)
            | Event::KeyDownCapture(handler)
            | Event::KeyDownBubble(handler) => handler(key_event),
            _ => HandlerOutcome::Ok,
        });
        let mut stop = false;
        match result {
            Ok(HandlerOutcome::Ok) => {}
            Ok(HandlerOutcome::Err(error)) => {
                report.push_error(TurnError::HandlerFailed(error));
                stop = true;
            }
            Err(panic) => {
                report.push_error(TurnError::HandlerPanicked(panic));
                stop = true;
            }
        }
        Ok(Some(
            stop || key_event.is_consumed() || self.turn_budget_exceeded(),
        ))
    }

    fn run_window_key_event(
        &mut self,
        window: WindowCtx,
        key_event: &mut KeyEvent,
        report: &mut TurnReport,
    ) -> Result<Option<bool>, DispatchError> {
        let handler = self
            .state
            .borrow()
            .keydown_handlers
            .get(window.key)
            .cloned();
        let Some(handler) = handler else {
            return Ok(None);
        };
        if self.charge_handler() {
            return Ok(Some(true));
        }
        key_event.set_current_target(EventTarget::Window(window));
        let outcome = catch_panic(|| {
            let mut handler = handler.borrow_mut();
            handler(key_event)
        });
        let mut stop = false;
        match outcome {
            Ok(HandlerOutcome::Ok) => {}
            Ok(HandlerOutcome::Err(error)) => {
                report.push_error(TurnError::HandlerFailed(error));
                stop = true;
            }
            Err(panic) => {
                report.push_error(TurnError::HandlerPanicked(panic));
                stop = true;
            }
        }
        Ok(Some(stop || key_event.is_consumed()))
    }

    /// L4 控件默认：只在没有 consume/prevent_default 且没有 handler 错误时运行。
    ///
    /// 返回值表示默认动作是否已经结束本 turn 的收尾（刷新已经运行）：
    /// Tab 的焦点移动、Enter/Space 的 change/submit/激活与 Backspace/Delete
    /// 的编辑都在自己的收尾里提交。调用方这时只结算本 turn 的其余记录与
    /// 排队 Intent，不得再调用 `finish_turn`：失败的 Show/For 仍带 dirty
    /// 标记，重试会重跑用户 factory 并把同一个错误重复记入报告。
    fn apply_key_default(
        &mut self,
        hit: Option<usize>,
        window: Option<WindowCtx>,
        key: Key,
        modifiers: Modifiers,
        report: &mut TurnReport,
    ) -> Result<bool, DispatchError> {
        match key {
            Key::Tab => {
                let Some(window) = window else {
                    return Ok(false);
                };
                let (traversed, finalized) = self
                    .traverse_focus_in_inner_with_flush(window, !modifiers.shift())
                    .map_err(|_| DispatchError::TargetClosed)?;
                report.absorb(traversed);
                return Ok(finalized);
            }
            Key::Enter | Key::Space => {
                let Some(element) = hit else {
                    return Ok(false);
                };
                let tag = with_state(|state| state.element_tag(element));
                let mut finalized = false;
                match (key, tag) {
                    (Key::Enter | Key::Space, "button") => {
                        if with_state(|state| {
                            state.has_click_handler(element) || state.is_submit_button(element)
                        }) {
                            let (activated, done) =
                                self.activate_element(element, EventSource::Keyboard)?;
                            report.absorb(activated);
                            finalized = done;
                        }
                    }
                    (Key::Enter | Key::Space, "checkbox") => {
                        let (activated, done) =
                            self.activate_element(element, EventSource::Keyboard)?;
                        report.absorb(activated);
                        finalized = done;
                    }
                    (Key::Enter, "text-input") => {
                        let form = with_state(|state| state.ancestor_form(element));
                        if let Some(form) = form {
                            let form_id = with_state(|state| state.elements[form].id);
                            let has_submit =
                                with_state(|state| state.has_event(form, EventKind::Submit));
                            if has_submit {
                                let (submitted, done) =
                                    self.submit_node_inner(form_id, EventSource::Keyboard)?;
                                report.absorb(submitted);
                                finalized = done;
                            }
                        }
                    }
                    _ => {}
                }
                return Ok(finalized);
            }
            Key::Backspace | Key::Delete => {
                let Some(element) = hit else {
                    return Ok(false);
                };
                if with_state(|state| state.element_tag(element)) != "text-input"
                    || with_state(|state| state.element_effectively_disabled(element))
                {
                    return Ok(false);
                }
                let id = with_state(|state| state.elements[element].id);
                let (edited, finalized) = if key == Key::Backspace {
                    self.backspace_node_inner(id, false)?
                } else {
                    self.delete_forward_node_inner(id, false)?
                };
                // 归约器没有可删除内容时不派发、也不提交；`changed` 只来自
                // 这次编辑实际提交的 revision（`absorb` 会合并它）。
                report.absorb(edited);
                return Ok(finalized);
            }
            Key::ArrowLeft
            | Key::ArrowRight
            | Key::Home
            | Key::End
            | Key::PageUp
            | Key::PageDown => {
                let Some(element) = hit else {
                    return Ok(false);
                };
                if with_state(|state| state.element_tag(element)) != "text-input"
                    || with_state(|state| state.element_effectively_disabled(element))
                {
                    return Ok(false);
                }
                // 只标脏元素；`changed` 由随后的收尾提交判定。刷新之前失败的
                // 收尾不会发布 caret 帧，不能在这里提前置位。
                if with_state(|state| state.move_text_caret(element, key, modifiers.shift())) {
                    with_state(|state| state.mark_element_changed(element));
                }
            }
            _ => {}
        }
        Ok(false)
    }

    /// 先取事件再进入 Event 阶段：被拒绝的派发不会把运行时留在 Event 阶段。
    fn take_node_event(
        &mut self,
        node: NodeId,
        element: usize,
        kind: EventKind,
        operation: NodeOperation,
    ) -> Result<(usize, Event), DispatchError> {
        let Some(taken) = with_state(|state| state.take_element_event(element, kind)) else {
            return Err(DispatchError::WrongKind { node, operation });
        };
        with_state(|state| {
            state.phase = Phase::Event;
            state.fault = None;
            state.write_error = None;
        });
        Ok(taken)
    }

    /// label 只是查找助手：解析到 Node ID 后与原生派发共用同一条路径。
    fn dispatch_label<T>(
        &mut self,
        target: FindTarget,
        not_found: &'static str,
        wrong_kind: &'static str,
        dispatch: impl FnOnce(&mut Self, NodeId) -> Result<T, DispatchError>,
    ) -> Result<T, MountError> {
        let Some(node) = self.label_node(&target) else {
            return Err(MountError::Component(not_found));
        };
        dispatch(self, node).map_err(|error| match error {
            DispatchError::UnknownNode(_) | DispatchError::StaleNode(_) => {
                MountError::Component(not_found)
            }
            DispatchError::Hidden(_) => MountError::Component(HIDDEN_TARGET),
            DispatchError::Suspended(_) => MountError::Component(SUSPENDED_TARGET),
            DispatchError::WrongKind { .. } => MountError::Component(wrong_kind),
            DispatchError::Rejected { reason, .. } => MountError::Component(reason),
            DispatchError::Command(error) => error,
            DispatchError::Panic(panic) => MountError::Panic(panic),
            DispatchError::TargetClosed => MountError::Component("target is closed"),
            DispatchError::Reentrant => {
                MountError::Component("a direct primitive cannot run inside an active turn")
            }
            DispatchError::BudgetExceeded(_) => {
                MountError::Component("the turn budget was exceeded")
            }
        })
    }

    fn label_node(&self, target: &FindTarget) -> Option<NodeId> {
        let state = self.state.borrow();
        let element = state.find_element(target)?;
        Some(state.elements[element].id)
    }

    /// label 助手的整体值替换；视为外部替换并清空该输入的撤销/重做历史。
    ///
    /// 它仍然派发一次 `on:input`，应用模型保持值的权威；handler 错误与 panic
    /// 进入返回的 turn 报告。`changed`/`reveal` 只与 turn 开始时的已提交
    /// 影子比较：绑定丢弃的替换、被对齐回已提交帧的保留本地状态与整体
    /// 替换（包括等值替换）移动的已提交 caret 都由这次提交的帧差判定。
    /// 收尾在刷新之前失败时替换从未发布，本地帧回到 turn 前值。
    pub fn input(&mut self, label: &str, value: &str) -> Result<TurnReport, MountError> {
        let _turn = self
            .begin_direct_turn()
            .map_err(|_| MountError::Component(REENTRANT_TURN))?;
        let target = FindTarget::Label(label.to_owned());
        let state = self.state.clone();
        context::install(&state, || {
            let Some(element) = with_state(|state| state.find_element(&target)) else {
                return Err(MountError::Component("input target not found"));
            };
            if !with_state(|state| state.element_is_visible(element)) {
                return Err(MountError::Component(HIDDEN_TARGET));
            }
            if !with_state(|state| state.element_accepts_input(element)) {
                return Err(MountError::Component(SUSPENDED_TARGET));
            }
            if with_state(|state| state.element_local(element).is_composing()) {
                return Err(MountError::Component("text input is composing"));
            }
            let tree = with_state(|state| state.tree_for_element(element));
            // 收尾 flush 可能发布别的输入早先失败的 turn 保留的帧；turn 开始
            // 时的已提交影子才是宿主看到的上一次提交。
            let frames = CommittedFrameBaseline::capture();
            // 外部整体替换先写本地值；受控绑定可能在收尾里把它对齐回原值。
            // turn 前的本地帧只用于未提交收尾的恢复（值、caret、anchor 与
            // selection），不是 changed/reveal 的比较基线。
            let before = with_state(|state| match state.element_local(element) {
                LocalState::TextInput(editor) => Some(TextSnapshot {
                    value: editor.value.clone(),
                    caret: editor.caret,
                    anchor: editor.anchor,
                    selection: editor.selection,
                }),
                LocalState::Checkbox { .. } | LocalState::None => None,
            });
            // `update_local` 会标脏树；失败的收尾恢复本地帧时一并回滚。
            let dirty = with_state(|state| state.tree_dirty_baseline(element));
            let Some((event_id, event)) =
                with_state(|state| state.take_element_event(element, EventKind::Input))
            else {
                return Err(MountError::Component("input target not found"));
            };
            // 事件槽与 Event 阶段必须在 handler panic 时也恢复；guard 只
            // 兜住没有走到 Idle 收尾的出口。
            let _phase = self.enter_event_phase();
            with_state(|state| {
                if let LocalState::TextInput(editor) = state.element_local_mut(element) {
                    editor.history.clear();
                }
                state.update_local(element, LocalUpdate::Input(value.to_owned()));
            });
            let node = with_state(|state| state.elements[element].id);
            let mut input = InputEvent::new(EventSource::Accessibility, node, value.to_owned());
            let writes_before = with_state(State::write_witness);
            let outcome = invoke_input_event(event_id, event, &mut input);
            let mut report = TurnReport::default();
            let panicked = record_handler_outcome(outcome, &mut report);
            report.set_outcome(input.is_consumed(), input.prevents_default());
            with_state(|state| state.phase = Phase::Idle);
            // 处理器写入证据在收尾 flush 之后比较：memo 链的后续跳在 flush
            // 里重算，提前比较会漏掉它们。
            let restore_failed = |before: &Option<TextSnapshot>| {
                if let Some(before) = before {
                    with_state(|state| restore_text_frame(state, node, element, before, dirty));
                }
            };
            if panicked {
                // handler panic 不取消 flush：第一棵失败树与其余树一样进入
                // 本 turn 的报告，不能把首错丢在 `finish_command` 的返回值里。
                // 整体替换不会被 handler panic 撤销；changed/reveal 跟随
                // 实际提交，而不是收尾是否报错。
                let finish = self.finish_command_changed();
                if let Some(error) = finish.error {
                    report.push_error(turn_error_from_mount(error));
                }
                if !finish.committed {
                    // 刷新之前失败：替换从未发布。恢复 turn 前的帧，下一次
                    // turn 的基线不会被未发布的本地值污染。
                    restore_failed(&before);
                }
                self.drain_turn_state(&mut report);
                let committed = finish.committed;
                let handler_wrote = with_state(State::write_witness) != writes_before;
                let diff = frames.diff_since(tree);
                // 已提交影子是唯一的变化证据；处理器写入只是等值提交的
                // 补充证据。reveal 只取已提交帧。
                if diff.moved || (committed && handler_wrote) {
                    report.mark_changed();
                }
                report.merge_reveal(diff.reveal);
                // 处理器内排队的 Intent 在 changed/reveal 证据取样之后按
                // FIFO 执行：嵌套 turn 自己的写入与提交不冒充本次替换的
                // 变化证据。
                self.drain_queued_intents(&mut report);
                return Ok(report);
            }
            // 只有收尾提交了新 revision，且已提交影子不同于 turn 开始，
            // 或处理器写入了已挂载的可见状态，才是呈现变化。绑定丢弃的
            // 替换与对齐回已提交帧的保留本地状态都保持静默。
            let committed = self.finish_turn_committed(&mut report);
            if !committed {
                restore_failed(&before);
            }
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 在 caret/selection 处插入文本；一次编辑恰好派发一次 `on:input`。
    ///
    /// 连续的单字符插入合并为一个有界撤销步（ADR-0014）；多字符插入结束当前步。
    pub fn insert_text_node(
        &mut self,
        node: NodeId,
        text: &str,
    ) -> Result<TurnReport, DispatchError> {
        self.type_text_node(node, text)
    }

    /// 宿主可打印字符默认：执行一次插入编辑与一次 `on:input`，返回 turn 报告。
    ///
    /// 不形成 `Input` intent；headless 与 Win32 宿主共用这条路径。handler 的
    /// `Err` 或 panic 进入报告：`Err` 保留已提交的编辑，panic 撤销尚未结算的
    /// 本地编辑，并保持事件槽可复用。
    pub fn type_text_node(
        &mut self,
        node: NodeId,
        text: &str,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            self.apply_text_edit(
                node,
                element,
                NodeOperation::InsertText,
                Edit::Insert(text),
                EventSource::Keyboard,
                true,
            )
            .map(|(report, _)| report)
        })
    }

    /// 整体替换文本输入的已提交值；一次编辑、一次 `on:input`，caret 到末尾。
    ///
    /// 与 `input` 的外部替换语义不同，这次替换保留既有撤销/重做历史，并作为
    /// 一条新的撤销记录；新值与当前值相同时是静默无操作。组合中、禁用或
    /// 非文本输入的目标被拒绝。
    pub fn replace_text_node(
        &mut self,
        node: NodeId,
        value: &str,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            self.apply_text_edit(
                node,
                element,
                NodeOperation::SetValue,
                Edit::Replace(value),
                EventSource::Accessibility,
                true,
            )
            .map(|(report, _)| report)
        })
    }

    /// 删除 selection，或 caret 前一个字符；没有可删除内容时是不派发事件的无操作。
    pub fn backspace_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        self.backspace_node_inner(node, true)
            .map(|(report, _)| report)
    }

    /// Backspace 默认在 Event 阶段复用；重入门禁由外层原语负责。只有公开
    /// 原语在收尾后 drain 排队 Intent，routed keydown 的默认把 drain 留给
    /// 外层 keydown turn。返回值附带本次编辑是否已经运行 turn 收尾。
    fn backspace_node_inner(
        &mut self,
        node: NodeId,
        drain_intents: bool,
    ) -> Result<(TurnReport, bool), DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            self.apply_text_edit(
                node,
                element,
                NodeOperation::Backspace,
                Edit::Backspace,
                EventSource::Keyboard,
                drain_intents,
            )
        })
    }

    /// 删除 selection，或 caret 后一个字符；没有可删除内容时是不派发事件的无操作。
    pub fn delete_forward_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        self.delete_forward_node_inner(node, true)
            .map(|(report, _)| report)
    }

    /// Delete 默认在 Event 阶段复用；重入门禁由外层原语负责。只有公开
    /// 原语在收尾后 drain 排队 Intent，routed keydown 的默认把 drain 留给
    /// 外层 keydown turn。返回值附带本次编辑是否已经运行 turn 收尾。
    fn delete_forward_node_inner(
        &mut self,
        node: NodeId,
        drain_intents: bool,
    ) -> Result<(TurnReport, bool), DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            self.apply_text_edit(
                node,
                element,
                NodeOperation::DeleteForward,
                Edit::DeleteForward,
                EventSource::Keyboard,
                drain_intents,
            )
        })
    }

    /// 设置折叠 caret；偏移按字符夹取到当前值，不派发事件。
    pub fn set_caret_node(
        &mut self,
        node: NodeId,
        offset: usize,
    ) -> Result<TurnReport, DispatchError> {
        self.place_selection(node, NodeOperation::SetCaret, Movement::Caret(offset))
    }

    /// 设置 selection；起点终点按字符夹取并归一化，不派发事件。
    pub fn set_selection_node(
        &mut self,
        node: NodeId,
        start: usize,
        end: usize,
    ) -> Result<TurnReport, DispatchError> {
        self.place_selection(
            node,
            NodeOperation::SetSelection,
            Movement::Selection(start, end),
        )
    }

    /// 选中全部文本；caret 停在末尾，不派发事件。
    pub fn select_all_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        self.place_selection(node, NodeOperation::SelectAll, Movement::SelectAll)
    }

    fn place_selection(
        &mut self,
        node: NodeId,
        operation: NodeOperation,
        movement: Movement,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let mut state = self.state.borrow_mut();
        let element = state.element_for_node(node)?;
        state.require_editable_text_input(node, element, operation)?;
        let key = state.tree_for_element(element);
        let reveal_before = key.map(|key| state.reveal_probe(key));
        let length = text_length(state.element_local(element));
        let (anchor, focus) = match movement {
            Movement::Caret(offset) => {
                let offset = offset.min(length);
                (offset, offset)
            }
            Movement::Selection(anchor, focus) => (anchor.min(length), focus.min(length)),
            Movement::SelectAll => (0, length),
        };
        let selection = Some((anchor.min(focus), anchor.max(focus)));
        let changed = {
            let LocalState::TextInput(editor) = state.element_local(element) else {
                unreachable!("require_editable_text_input validated the input");
            };
            // 折叠选择的 `None` 与 `Some((c, c))` 是同一位置：已提交文本帧
            // （`TextFrame`）也这样归一化，按位置比较才不会把编码差异当成变化。
            let stored = editor.selection.filter(|(start, end)| start != end);
            let placed = selection.filter(|(start, end)| start != end);
            editor.caret != focus || editor.anchor != anchor || stored != placed
        };
        // 等位重复写入不改本地帧：否则未提交的 selection 编码会在之后任何
        // 一次同树提交重建快照时随它发布，成为本 turn 没有报告过的变化。
        if changed {
            set_local_selection(state.element_local_mut(element), anchor, focus);
        }
        if let LocalState::TextInput(editor) = state.element_local_mut(element) {
            editor.history.break_run();
        }
        // 直接 selection 原语不经过 refresh；只有编辑位置真的变化、且这次
        // 提交推进了 revision，宿主可见的文本帧才变了。等位重复写入不提交，
        // 也不报告变化。
        let mut report = TurnReport::default();
        if changed {
            state.mark_element_changed(element);
            if key.is_some_and(|key| state.commit_tree_revision(key)) {
                report.mark_changed();
            }
        }
        if let (Some(key), Some(before)) = (key, reveal_before) {
            let after = state.reveal_probe(key);
            report.set_reveal(RevealProbe::diff(&before, &after));
        }
        Ok(report)
    }

    /// `drain_intents` 由公开编辑入口设置：routed keydown 的 Backspace/
    /// Delete 默认复用本函数，但外层 keydown turn 会在自己的收尾里 drain，
    /// 这里不能提前执行排队 Intent。
    ///
    /// 返回值附带本次调用是否已经运行了 turn 收尾（刷新）：无操作归约只
    /// 结算 turn 状态、不刷新；其余路径都在这里恰好收尾一次。routed keydown
    /// 的默认据此跳过自己的收尾，避免对失败的 factory 再跑一遍。
    fn apply_text_edit(
        &mut self,
        node: NodeId,
        element: usize,
        operation: NodeOperation,
        edit: Edit<'_>,
        source: EventSource,
        drain_intents: bool,
    ) -> Result<(TurnReport, bool), DispatchError> {
        with_state(|state| state.require_editable_text_input(node, element, operation))?;
        let tree = with_state(|state| state.tree_for_element(element));
        // 收尾 flush 可能发布早先失败 turn 保留的帧：受控输入把编辑写回
        // 原值、等值替换丢弃时，本元素的完整帧可能不变，但同一棵树（或
        // 另一棵树）的保留帧会在这份 flush 里进入呈现。turn 开始时的已
        // 提交影子才是宿主看到的上一次提交，也是 changed/reveal 的唯一
        // 比较基线；本地 turn 前帧只用于未提交收尾的恢复。
        let frames = CommittedFrameBaseline::capture();
        let (before, caret, selection) = with_state(|state| {
            let LocalState::TextInput(editor) = state.element_local(element) else {
                unreachable!("require_editable_text_input validated the input");
            };
            let before = TextSnapshot {
                value: editor.value.clone(),
                caret: editor.caret,
                anchor: editor.anchor,
                selection: editor.selection,
            };
            (before, editor.caret, editor.selection)
        });
        // `dispatch_text_edit` 会标脏树与值节点；恢复本地帧的路径把树级
        // 标记一并回滚，值节点留给值阶段对账。
        let dirty = with_state(|state| state.tree_dirty_baseline(element));
        let kind = match edit {
            Edit::Insert(text) => {
                let mut scalars = text.chars();
                match (scalars.next(), scalars.next()) {
                    (Some(scalar), None) => EditKind::Typing(scalar),
                    _ => EditKind::Boundary,
                }
            }
            Edit::Replace(_) | Edit::Backspace | Edit::DeleteForward => EditKind::Boundary,
        };
        let Some(outcome) = text_edit::apply(&before.value, caret, selection, edit) else {
            // 归约器判定为无操作：本地帧与已提交帧都不动，不请求显露。
            let mut report = TurnReport::default();
            self.drain_turn_state(&mut report);
            if drain_intents {
                self.drain_queued_intents(&mut report);
            }
            // 归约器没有可编辑内容：没有运行刷新，外层 turn 仍要收尾。
            return Ok((report, false));
        };
        let text_edit::EditOutcome {
            value: new_value,
            caret: next_caret,
        } = outcome;
        let (event_id, event) = self.take_node_event(node, element, EventKind::Input, operation)?;
        with_state(|state| {
            if let LocalState::TextInput(editor) = state.element_local_mut(element) {
                editor.caret = next_caret;
                editor.anchor = next_caret;
                editor.selection = None;
            }
            state.dispatch_text_edit(element, &new_value);
        });
        // 事件槽与 Event 阶段必须在 handler panic 时也恢复；panic 撤销这次
        // 尚未结算的本地编辑，handler `Err` 则保留已提交的编辑。
        let mut input = InputEvent::new(source, node, new_value.clone());
        let writes_before = with_state(State::write_witness);
        let outcome = invoke_input_event(event_id, event, &mut input);
        let mut report = TurnReport::default();
        let panicked = record_handler_outcome(outcome, &mut report);
        report.set_outcome(input.is_consumed(), input.prevents_default());
        with_state(|state| state.phase = Phase::Idle);
        if panicked {
            with_state(|state| abort_text_dispatch_if_current(state, node, element));
            // 与 input() 相同：panic 之后仍完整 flush，首棵失败树也要进入
            // 本 turn 的报告，而不是被收尾返回值丢弃。受控输入由 `value`
            // 绑定在收尾里还原；先把本地编辑恢复到 turn 前帧，回滚的 caret
            // 才停在原处而不是被夹到半个回滚位置。未绑定输入没有模型可回
            // 滚：已提交的输入文本保留，按提交帧的完整差异置位。
            if with_state(|state| text_input_has_value_binding(state, element)) {
                with_state(|state| restore_text_frame(state, node, element, &before, dirty));
            }
            let finish = self.finish_command_changed();
            if let Some(error) = finish.error {
                report.push_error(turn_error_from_mount(error));
            }
            if !finish.committed {
                // 刷新之前失败：这次编辑从未发布，恢复 turn 前帧，下一次
                // turn 的基线不会被未发布的本地值污染。
                with_state(|state| restore_text_frame(state, node, element, &before, dirty));
            }
            self.drain_turn_state(&mut report);
            // 处理器证据在收尾 flush 之后比较：memo 链的后续跳只在 flush
            // 里重算，提前比较会漏掉它们。已提交影子是唯一的变化证据。
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (finish.committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            if drain_intents {
                // 排队 Intent 在 changed/reveal 证据取样之后执行。
                self.drain_queued_intents(&mut report);
            }
            return Ok((report, true));
        }
        let finish = self.finish_command_changed();
        if let Some(error) = finish.error {
            // 命令失败不放弃派发：本地编辑仍待结算，之后 turn 的删除是
            // 投递滞后，本地文本保留到卸载。只有处理器 panic 与组合提交
            // 发布前的回滚放弃派发。
            report.push_error(turn_error_from_mount(error));
            self.drain_turn_state(&mut report);
            // 刷新可能在提交这次编辑之后才失败：已提交的帧仍然呈现并按
            // 提交请求显露；未提交的本地编辑没有新帧，也不请求显露。
            // 未提交的本地文本按既有语义保留在编辑器里（之后的值变化
            // 仍按外部替换处理），不在这里回滚。
            let diff = frames.diff_since(tree);
            if finish.committed {
                // 提交帧与 turn 开始时的已提交帧相同（受控绑定把编辑写回
                // 原值、caret 也没有移动）时，提交本身不是呈现变化。
                let handler_wrote = with_state(State::write_witness) != writes_before;
                if diff.moved || handler_wrote {
                    report.mark_changed();
                }
                report.merge_reveal(diff.reveal);
            }
            if drain_intents {
                // 排队 Intent 在 changed/reveal 证据取样之后执行。
                self.drain_queued_intents(&mut report);
            }
            return Ok((report, true));
        }
        let committed = finish.committed;
        // 结算可能卸载这个输入；只有同一个 NodeId 仍是占用者时才夹取偏移。
        with_state(|state| {
            if state.element_is_current(element, node) {
                clamp_local_edit(state, element);
            }
        });
        // 编辑的本地状态已经标脏；变化证据只看 turn 开始时的已提交影子。
        // 受控绑定把编辑写回原值且 caret 未移动时，已提交帧不变，保持静默。
        let handler_wrote = with_state(State::write_witness) != writes_before;
        self.record_text_edit(node, element, before, kind);
        let diff = frames.diff_since(tree);
        if diff.moved || (committed && handler_wrote) {
            report.mark_changed();
        }
        report.merge_reveal(diff.reveal);
        self.drain_turn_state(&mut report);
        if drain_intents {
            self.drain_queued_intents(&mut report);
        }
        Ok((report, true))
    }

    /// 把一次编辑前后的编辑器状态记入该输入自己的历史。
    ///
    /// 只记录仍然挂载的元素；同一命令内结算的归一化值已经写回编辑器，
    /// 因此条目以提交后的文本为准；提交前后值相同的编辑不产生条目。
    fn record_text_edit(
        &mut self,
        node: NodeId,
        element: usize,
        before: TextSnapshot,
        kind: EditKind,
    ) {
        with_state(|state| {
            if !state.element_is_current(element, node) {
                return;
            }
            let Some(after) = text_snapshot(state.element_local(element)) else {
                return;
            };
            let LocalState::TextInput(editor) = state.element_local_mut(element) else {
                return;
            };
            editor.history.record(before, after, kind);
        });
    }

    /// 撤销该输入最近一个撤销步；空栈是静默无操作。
    ///
    /// 连续单字符插入可能已合并为一个撤销步。撤销通过一次 `on:input` 写回该步
    /// 开始前的值，应用模型仍是值的权威。精确恢复 caret/anchor/selection 只对
    /// 原样提交值的处理器成立。
    pub fn undo_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        self.apply_history(node, NodeOperation::Undo, HistoryDirection::Undo)
    }

    /// 重做该输入最近一个被撤销的撤销步；空栈是静默无操作。
    ///
    /// 重做同样通过一次 `on:input` 写回，恢复的是该步提交后的状态；合并 run
    /// 的重做仍是一步。
    pub fn redo_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        self.apply_history(node, NodeOperation::Redo, HistoryDirection::Redo)
    }

    fn apply_history(
        &mut self,
        node: NodeId,
        operation: NodeOperation,
        direction: HistoryDirection,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            with_state(|state| state.require_editable_text_input(node, element, operation))?;
            let tree = with_state(|state| state.tree_for_element(element));
            // 收尾 flush 可能发布早先失败 turn 保留的帧；turn 开始时的已提交
            // 影子才是宿主看到的上一次提交，也是 changed/reveal 的比较基线。
            let frames = CommittedFrameBaseline::capture();
            // 派发的 turn 前本地帧：失败的撤销/重做恢复到这里，下一次派发
            // 才从与本地状态一致的基线开始；它不是已提交帧的比较基线。
            let current = with_state(|state| {
                text_snapshot(state.element_local(element))
                    .expect("require_editable_text_input validated the input")
            });
            // 撤销/重做后继续输入必须开启新的 run，不能并入更早的条目。
            with_state(|state| {
                let LocalState::TextInput(editor) = state.element_local_mut(element) else {
                    unreachable!("require_editable_text_input validated the input");
                };
                editor.history.break_run();
            });
            let entry = with_state(|state| {
                let LocalState::TextInput(editor) = state.element_local(element) else {
                    unreachable!("require_editable_text_input validated the input");
                };
                match direction {
                    HistoryDirection::Undo => editor.history.undo.back(),
                    HistoryDirection::Redo => editor.history.redo.back(),
                }
                .cloned()
            });
            let Some(entry) = entry else {
                // 空历史栈是静默无操作：没有本地变化可提交，不请求显露。
                let mut report = TurnReport::default();
                self.drain_turn_state(&mut report);
                self.drain_queued_intents(&mut report);
                return Ok(report);
            };
            let target = match direction {
                HistoryDirection::Undo => entry.before.clone(),
                HistoryDirection::Redo => entry.after.clone(),
            };
            let (event_id, event) =
                self.take_node_event(node, element, EventKind::Input, operation)?;
            // 派发会标脏树；被拒绝的撤销/重做把本地帧恢复后，树级标记也要
            // 回到 turn 前，否则下一次普通收尾会提交一棵等值的树。
            let dirty = with_state(|state| state.tree_dirty_baseline(element));
            let length = target.value.chars().count();
            let (caret, anchor, selection) = (
                target.caret.min(length),
                target.anchor.min(length),
                target
                    .selection
                    .map(|(start, end)| text_edit::normalized_range(start, end, length)),
            );
            with_state(|state| {
                if let LocalState::TextInput(editor) = state.element_local_mut(element) {
                    editor.caret = caret;
                    editor.anchor = anchor;
                    editor.selection = selection;
                }
                state.dispatch_text_edit(element, &target.value);
            });
            let mut input = InputEvent::new(EventSource::Keyboard, node, target.value.clone());
            let mut report = TurnReport::default();
            // 处理器写入证据在派发前取、在收尾 flush 之后比较：memo 链的
            // 后续跳只在 flush 里重算。失败的撤销/重做同样按这份证据判断
            // handler 在失败前写下的绑定值是否随收尾进入呈现。
            let writes_before = with_state(State::write_witness);
            let failed =
                record_handler_stop(invoke_input_event(event_id, event, &mut input), &mut report)
                    || self.turn_budget_exceeded();
            report.set_outcome(input.is_consumed(), input.prevents_default());
            with_state(|state| state.phase = Phase::Idle);
            if failed {
                with_state(|state| {
                    if state.element_is_current(element, node) {
                        abort_text_dispatch(state, element);
                        if let LocalState::TextInput(editor) = state.element_local_mut(element) {
                            editor.restore_dispatch(&current);
                        }
                        state.restore_tree_dirty(dirty);
                    }
                });
            }
            let finish = self.finish_command_changed();
            let committed = finish.committed;
            if let Some(error) = finish.error {
                report.push_error(turn_error_from_mount(error));
                // 命令失败不放弃派发：处理器已经接受的目标值在之后的
                // turn 里仍可结算。未发布的本地目标值回到 turn 前帧，
                // 下一次 turn 的基线不会被未发布的本地值污染。
                if !failed && !committed {
                    with_state(|state| restore_text_frame(state, node, element, &current, dirty));
                }
            }
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if failed {
                // 派发已被拒绝并恢复：本地状态回到派发前的值，收尾的提交
                // 可能只是这次恢复的临时脏标记，不是呈现变化。handler 在
                // 失败前写下的可见状态若随收尾提交，仍按写入证据置位；
                // 只有已提交影子相同且没有写入证据时才保持沉默。收尾在
                // 同一 flush 里发布的保留帧同样是呈现变化。
                self.drain_turn_state(&mut report);
                if diff.moved || (committed && handler_wrote) {
                    report.mark_changed();
                    report.merge_reveal(diff.reveal);
                }
                // 证据取样之后再执行处理器内排队的 Intent。
                self.drain_queued_intents(&mut report);
                return Ok(report);
            }
            // 撤销/重做只有在收尾真的提交了目标帧之后才算应用：未提交的
            // 本地目标已经恢复，历史栈也必须留在原处。否则条目会被静默
            // 消费，下一次撤销/重做跳过仍是已提交状态的中间条目。
            if committed {
                with_state(|state| {
                    if !state.element_is_current(element, node) {
                        return;
                    }
                    clamp_local_edit(state, element);
                    let LocalState::TextInput(editor) = state.element_local_mut(element) else {
                        return;
                    };
                    match direction {
                        HistoryDirection::Undo => {
                            if editor.history.pop_undo().is_some() {
                                editor.history.push_redo(entry);
                            }
                        }
                        HistoryDirection::Redo => {
                            if editor.history.pop_redo().is_some() {
                                editor.history.push_undo(entry);
                            }
                        }
                    }
                });
                // 撤销/重做通过一次派发写回目标状态；收尾提交了不同的已
                // 提交帧（本元素或同一 flush 里的保留帧）才是呈现变化。
                // reveal 只取已提交帧。
                if diff.moved || handler_wrote {
                    report.mark_changed();
                }
                report.merge_reveal(diff.reveal);
            }
            self.drain_turn_state(&mut report);
            // 证据取样之后再执行处理器内排队的 Intent。
            self.drain_queued_intents(&mut report);
            Ok(report)
        })
    }

    /// 开始一次本地 composition；preedit 只进入编辑器，不写入模型。
    pub fn compose_start(&mut self, label: &str) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "composition target not found",
            "composition target is not a text input",
            Self::compose_start_node,
        )
    }

    /// 按 Node ID 开始组合；目标必须是文本输入且未在组合中。
    ///
    /// handler 的 `Err` 与 panic 进入返回的报告；本地组合状态已经建立。
    pub fn compose_start_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            with_state(|state| {
                state.require_enabled_text_input(node, element, NodeOperation::CompositionStart)
            })?;
            let tree = with_state(|state| state.tree_for_element(element));
            // 收尾 flush 可能发布早先失败 turn 保留的帧；turn 开始时的已提交
            // 影子才是宿主看到的上一次提交，也是 changed/reveal 的基线。
            let frames = CommittedFrameBaseline::capture();
            let (caret, selection) = with_state(|state| {
                let LocalState::TextInput(editor) = state.element_local_mut(element) else {
                    unreachable!("require_enabled_text_input validated the input");
                };
                if editor.is_composing() {
                    return Err(DispatchError::Rejected {
                        node,
                        operation: NodeOperation::CompositionStart,
                        reason: "text input is already composing",
                    });
                }
                editor.composition = Some(Composition {
                    base_caret: editor.caret,
                    base_anchor: editor.anchor,
                    base_selection: editor.selection,
                    preedit: String::new(),
                });
                editor.history.break_run();
                Ok((editor.caret, editor.selection))
            })?;
            with_state(|state| state.mark_element_changed(element));
            let writes_before = with_state(State::write_witness);
            let _phase = self.enter_event_phase();
            let mut payload = CompositionEvent::new(
                node,
                CompositionPhase::Start,
                String::new(),
                caret,
                selection,
            );
            let mut report = TurnReport::default();
            if let Some(outcome) =
                self.invoke_element_outcome(element, EventKind::CompositionStart, |event| {
                    match event {
                        Event::CompositionStart(handler) => handler(&mut payload),
                        _ => HandlerOutcome::Ok,
                    }
                })
            {
                record_handler_outcome(outcome, &mut report);
            }
            report.set_outcome(payload.is_consumed(), payload.prevents_default());
            with_state(|state| state.phase = Phase::Idle);
            let any_committed = self.finish_turn_committed(&mut report);
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (any_committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 更新编辑器本地的 preedit；caret 跟随 preedit 末尾，模型保持不变。
    pub fn compose_update(&mut self, label: &str, preedit: &str) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "composition target not found",
            "composition target is not a text input",
            move |runtime, node| runtime.compose_update_node(node, preedit),
        )
    }

    /// 按 Node ID 更新 preedit；目标必须已在组合中。
    pub fn compose_update_node(
        &mut self,
        node: NodeId,
        preedit: &str,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            with_state(|state| {
                state.require_enabled_text_input(node, element, NodeOperation::CompositionUpdate)
            })?;
            let tree = with_state(|state| state.tree_for_element(element));
            // 相同的 preedit 不标脏本元素；但收尾 flush 仍可能发布早先失败
            // turn 保留的帧，changed 必须与 turn 开始时的已提交影子比较。
            let frames = CommittedFrameBaseline::capture();
            let (caret, selection, preedit_changed) = with_state(|state| {
                let LocalState::TextInput(editor) = state.element_local_mut(element) else {
                    unreachable!("require_enabled_text_input validated the input");
                };
                let Some(composition) = editor.composition.as_mut() else {
                    return Err(DispatchError::Rejected {
                        node,
                        operation: NodeOperation::CompositionUpdate,
                        reason: "text input is not composing",
                    });
                };
                let previous_preedit = composition.preedit.clone();
                let (previous_caret, previous_anchor, previous_selection) =
                    (editor.caret, editor.anchor, editor.selection);
                composition.preedit = preedit.to_owned();
                let caret = composition.base_range().0 + preedit.chars().count();
                editor.caret = caret;
                editor.anchor = caret;
                editor.selection = None;
                let changed = previous_preedit != preedit
                    || previous_caret != caret
                    || previous_anchor != caret
                    // 折叠选择的 `Some((c, c))` 与 `None` 是同一呈现位置。
                    || previous_selection.is_some_and(|(start, end)| start != end);
                Ok((caret, editor.selection, changed))
            })?;
            // 重复提交同一个 preedit 不改变本地帧；不标脏就没有可提交的
            // 呈现变化，changed/reveal 保持沉默。
            if preedit_changed {
                with_state(|state| state.mark_element_changed(element));
            }
            let writes_before = with_state(State::write_witness);
            let _phase = self.enter_event_phase();
            let mut payload = CompositionEvent::new(
                node,
                CompositionPhase::Update,
                preedit.to_owned(),
                caret,
                selection,
            );
            let mut report = TurnReport::default();
            if let Some(outcome) =
                self.invoke_element_outcome(element, EventKind::CompositionUpdate, |event| {
                    match event {
                        Event::CompositionUpdate(handler) => handler(&mut payload),
                        _ => HandlerOutcome::Ok,
                    }
                })
            {
                record_handler_outcome(outcome, &mut report);
            }
            report.set_outcome(payload.is_consumed(), payload.prevents_default());
            with_state(|state| state.phase = Phase::Idle);
            let any_committed = self.finish_turn_committed(&mut report);
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (any_committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 候选确认：用 `text` 替换组合区间，清除 preedit 并派发一次 `on:input`。
    pub fn compose_commit(&mut self, label: &str, text: &str) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "composition target not found",
            "composition target is not a text input",
            move |runtime, node| runtime.compose_commit_node(node, text),
        )
    }

    /// 按 Node ID 确认候选；只有组合中的文本输入接受该操作。
    pub fn compose_commit_node(
        &mut self,
        node: NodeId,
        text: &str,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            with_state(|state| {
                state.require_enabled_text_input(
                    node,
                    element,
                    NodeOperation::CompositionCommit,
                )?;
                state.require_composing_text_input(node, element, NodeOperation::CompositionCommit)
            })?;
            let tree = with_state(|state| state.tree_for_element(element));
            // `require_composing_text_input` 保证这里一定有组合；`commit_composition`
            // 在派发任何处理器之前就取走了 preedit。因此只要收尾提交了新帧，
            // 这个帧必然包含 preedit 移除——放弃派发（处理器 panic）与提交
            // 后报错都按同一条件报告。收尾 flush 也可能发布别处保留的帧，
            // changed 与 turn 开始时的已提交影子比较。
            let frames = CommittedFrameBaseline::capture();
            let baseline = with_state(|state| composition_baseline(state, node, element));
            let writes_before = with_state(State::write_witness);
            let _phase = self.enter_event_phase();
            let (before, mut report, abandoned) = match self.commit_composition(node, element, text)
            {
                Ok(done) => done,
                Err(error) => {
                    with_state(|state| state.phase = Phase::Idle);
                    return Err(error);
                }
            };
            let finish = self.leave_event_phase_changed();
            let committed = finish.committed;
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if let Some(error) = finish.error {
                // 组合结束/`on:input` 的处理器报告已经写进 `report`；
                // 收尾 flush 的错误与 `input()`/`apply_text_edit` 一样
                // 并入同一份报告，不能把已记录的 HandlerFailed/
                // HandlerPanicked 丢掉。已发布的提交保留派发：命令失败
                // 不放弃尚未结算的本地编辑。未发布的提交已经把本地帧
                // 回滚到提交前，派发文本不在编辑器里，随回滚一起放弃，
                // 避免之后的值阶段结算一个用户看不到的编辑。处理器
                // panic 已在 `commit_composition` 里放弃过，不能重复：
                // 再次放弃会弹掉更早的待结算编辑；放弃只作用于当前
                // 派发，更早的编辑保留自己的投递滞后。
                if !abandoned && !committed {
                    with_state(|state| abort_text_dispatch_if_current(state, node, element));
                }
                report.push_error(turn_error_from_mount(error));
                self.drain_turn_state(&mut report);
                // 收尾在提交组合编辑之后才报错时，新帧已经进入呈现并包含
                // preedit 移除；刷新之前失败没有新帧，不请求显露，本地
                // 组合帧回到 turn 前。
                if committed {
                    if diff.moved || handler_wrote {
                        report.mark_changed();
                    }
                    report.merge_reveal(diff.reveal);
                } else {
                    self.restore_unpublished_composition(node, element, baseline.as_ref());
                }
                self.drain_queued_intents(&mut report);
                return Ok(report);
            }
            if abandoned {
                // 与 `apply_text_edit` 的 panic 路径一致：派发已被放弃，收尾
                // 刷新把编辑器带回最后已提交值；这次编辑不再夹取偏移或记入
                // 历史。已提交帧仍包含 preedit 移除，changed 按提交报告；
                // 未提交时恢复 turn 前的组合帧。
                self.drain_turn_state(&mut report);
                if committed {
                    if diff.moved || handler_wrote {
                        report.mark_changed();
                    }
                    report.merge_reveal(diff.reveal);
                } else {
                    self.restore_unpublished_composition(node, element, baseline.as_ref());
                }
                self.drain_queued_intents(&mut report);
                return Ok(report);
            }
            with_state(|state| {
                if state.element_is_current(element, node) {
                    clamp_local_edit(state, element);
                }
            });
            if let Some(before) = before {
                self.record_text_edit(node, element, before, EditKind::Boundary);
            }
            // 与文本编辑相同：收尾提交了不同的已提交帧（本输入的 preedit
            // 移除或同一 flush 里别处保留的帧）才是呈现变化与显露。
            if committed {
                if diff.moved || handler_wrote {
                    report.mark_changed();
                }
                report.merge_reveal(diff.reveal);
            } else {
                self.restore_unpublished_composition(node, element, baseline.as_ref());
            }
            self.drain_turn_state(&mut report);
            // 组合结束与 `on:input` 处理器内排队的 Intent 在证据取样之后执行。
            self.drain_queued_intents(&mut report);
            Ok(report)
        })
    }

    /// 取消组合：丢弃 preedit，恢复组合开始时的 caret/selection，不派发 `on:input`。
    pub fn compose_cancel(&mut self, label: &str) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "composition target not found",
            "composition target is not a text input",
            Self::compose_cancel_node,
        )
    }

    /// 按 Node ID 取消组合；取消不写模型，因此组合期间被禁用的输入仍可取消。
    pub fn compose_cancel_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            // 取消组合是模态提示下的清理动作，不写入模型；挂起的父窗口也必须允许。
            let element = with_state(|state| state.element_for_node_with(node, true))?;
            with_state(|state| {
                state.require_text_input(node, element, NodeOperation::CompositionCancel)?;
                state.require_composing_text_input(node, element, NodeOperation::CompositionCancel)
            })?;
            let tree = with_state(|state| state.tree_for_element(element));
            // 收尾 flush 可能发布早先失败 turn 保留的帧；turn 开始时的已提交
            // 影子才是宿主看到的上一次提交，也是 changed/reveal 的基线。
            let frames = CommittedFrameBaseline::capture();
            let writes_before = with_state(State::write_witness);
            let _phase = self.enter_event_phase();
            if let Err(error) = self.cancel_composition(node, element) {
                with_state(|state| state.phase = Phase::Idle);
                return Err(error);
            }
            let mut report = TurnReport::default();
            with_state(|state| state.phase = Phase::Idle);
            let any_committed = self.finish_turn_committed(&mut report);
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (any_committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// `abandoned` 表示处理器 panic 已经放弃这次派发。
    fn commit_composition(
        &mut self,
        node: NodeId,
        element: usize,
        text: &str,
    ) -> Result<(Option<TextSnapshot>, TurnReport, bool), DispatchError> {
        // 组合期间外部 value 可能已更新；候选插入编辑器当前文本并按长度夹取组合区间。
        let current_text = with_state(|state| {
            let LocalState::TextInput(editor) = state.element_local(element) else {
                return Err(DispatchError::WrongKind {
                    node,
                    operation: NodeOperation::CompositionCommit,
                });
            };
            Ok::<_, DispatchError>(editor.value.clone())
        })?;
        let (before, new_text, caret) = with_state(|state| {
            let LocalState::TextInput(editor) = state.element_local_mut(element) else {
                return Err(DispatchError::WrongKind {
                    node,
                    operation: NodeOperation::CompositionCommit,
                });
            };
            let Some(composition) = editor.composition.take() else {
                return Err(DispatchError::Rejected {
                    node,
                    operation: NodeOperation::CompositionCommit,
                    reason: "text input is not composing",
                });
            };
            // 撤销回到组合开始前的已提交状态，而不是临时的 preedit caret。
            let before = TextSnapshot {
                value: current_text.clone(),
                caret: composition.base_caret,
                anchor: composition.base_anchor,
                selection: composition.base_selection,
            };
            let (start, end) = composition.base_range();
            let (new_text, next_caret) = text_edit::replace_range(&current_text, start, end, text);
            editor.caret = next_caret;
            editor.anchor = next_caret;
            editor.selection = None;
            Ok::<_, DispatchError>((before, new_text, next_caret))
        })?;
        with_state(|state| state.dispatch_text_edit(element, &new_text));
        let mut report = TurnReport::default();
        // 派发在组合结束与 `on:input` 处理器运行期间仍待结算。handler panic
        // 与 `apply_text_edit` 一样放弃这次派发，编辑器由收尾刷新带回最后
        // 已提交值；handler 返回普通 `Err` 只停止后续阶段，不放弃派发。
        // 放弃只作用于当前派发：投递滞后不再适用于它，更早的待结算编辑
        // 保留自己的投递滞后。
        let mut abandoned = false;
        let mut end_payload =
            CompositionEvent::new(node, CompositionPhase::End, text.to_owned(), caret, None);
        let end_outcome =
            self.invoke_element_outcome(element, EventKind::CompositionEnd, |event| match event {
                Event::CompositionEnd(handler) => handler(&mut end_payload),
                _ => HandlerOutcome::Ok,
            });
        let end_panicked = end_outcome.as_ref().is_some_and(|outcome| outcome.is_err());
        let end_stopped = match end_outcome {
            Some(outcome) => record_handler_stop(outcome, &mut report),
            None => false,
        };
        report.extend_outcome(end_payload.is_consumed(), end_payload.prevents_default());
        if end_panicked {
            with_state(|state| abort_text_dispatch_if_current(state, node, element));
            abandoned = true;
        }
        if end_stopped {
            return Ok((Some(before), report, abandoned));
        }
        if let Some((event_id, event)) =
            with_state(|state| state.take_element_event(element, EventKind::Input))
        {
            let mut input = InputEvent::new(EventSource::Keyboard, node, new_text.clone());
            let outcome = invoke_input_event(event_id, event, &mut input);
            let panicked = outcome.is_err();
            // 这是组合提交的最后一个处理器；停止标志不再影响后续阶段。
            record_handler_stop(outcome, &mut report);
            report.extend_outcome(input.is_consumed(), input.prevents_default());
            if panicked {
                with_state(|state| abort_text_dispatch_if_current(state, node, element));
                abandoned = true;
            }
        }
        Ok((Some(before), report, abandoned))
    }

    fn cancel_composition(&mut self, node: NodeId, element: usize) -> Result<(), DispatchError> {
        let (discarded, caret, selection) = with_state(|state| {
            let LocalState::TextInput(editor) = state.element_local_mut(element) else {
                return Err(DispatchError::WrongKind {
                    node,
                    operation: NodeOperation::CompositionCancel,
                });
            };
            let Some(composition) = editor.composition.take() else {
                return Err(DispatchError::Rejected {
                    node,
                    operation: NodeOperation::CompositionCancel,
                    reason: "text input is not composing",
                });
            };
            editor.caret = composition.base_caret;
            editor.anchor = composition.base_anchor;
            editor.selection = composition.base_selection;
            Ok((composition.preedit, editor.caret, editor.selection))
        })?;
        with_state(|state| state.mark_element_changed(element));
        let mut payload = CompositionEvent::new(
            node,
            CompositionPhase::Cancel,
            discarded.clone(),
            caret,
            selection,
        );
        if let Some(outcome) = self.invoke_element_outcome(
            element,
            EventKind::CompositionCancel,
            |event| match event {
                Event::CompositionCancel(handler) => handler(&mut payload),
                _ => HandlerOutcome::Ok,
            },
        ) {
            self.record_pending_handler(outcome);
        }
        Ok(())
    }

    pub fn change(&mut self, label: &str, value: bool) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "change target not found",
            "change target not found",
            move |runtime, node| runtime.change_node(node, value),
        )
    }

    /// 按 Node ID 派发一次复选框 change。
    ///
    /// `on:change` 先运行，本地值只在 handler 未 panic 后应用；受控 checkbox
    /// 在 flush 后按 `checked` 绑定对齐，非受控的本地值由呈现层继续报告。
    /// 自身或祖先禁用时整次派发为空操作。
    pub fn change_node(&mut self, node: NodeId, value: bool) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        self.change_node_inner(node, value, EventSource::Accessibility)
            .map(|(report, _)| report)
    }

    /// 直接 change 的内部实现；click 默认在 Event 阶段复用，不再做重入门禁。
    ///
    /// 返回值附带本次 change 是否已经运行 turn 收尾（刷新）：禁用的目标
    /// 提前返回、没有刷新；其余路径恰好收尾一次。外层 click/keydown 默认
    /// 据此跳过自己的收尾。
    fn change_node_inner(
        &mut self,
        node: NodeId,
        value: bool,
        source: EventSource,
    ) -> Result<(TurnReport, bool), DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            if with_state(|state| state.element_effectively_disabled(element)) {
                return Ok((TurnReport::default(), false));
            }
            let tree = with_state(|state| state.tree_for_element(element));
            // 收尾 flush 可能发布早先失败 turn 保留的帧（例如同一棵树里
            // 未绑定输入的文本编辑）；派发前的本地帧不是宿主看到的上一次
            // 提交，changed/reveal 都与 turn 开始时的已提交影子比较。
            let frames = CommittedFrameBaseline::capture();
            if with_state(|state| {
                !matches!(state.element_local(element), LocalState::Checkbox { .. })
            }) {
                return Err(DispatchError::WrongKind {
                    node,
                    operation: NodeOperation::Change,
                });
            }
            let event = with_state(|state| state.take_element_event(element, EventKind::Change));
            let mut change = ChangeEvent::new(source, node, value);
            let mut report = TurnReport::default();
            let mut writes_before = None;
            if let Some((event_id, event)) = event {
                // 事件槽与 Event 阶段必须在 handler panic 时也恢复；guard
                // 只覆盖处理器调用，本地默认仍在回到 Idle 后按原顺序应用。
                let outcome = {
                    let _phase = self.enter_event_phase();
                    // 处理器的可见写入与本地默认都会推进 revision：受控控件的
                    // 本地切换即使被绑定重新对齐，`update_local` 也已把树标脏。
                    // 在派发前取一次写入证据，收尾 flush 之后才能把“handler 写
                    // 了可见状态”从“本地默认对齐”里分出来；memo 链的后续跳在
                    // flush 里重算，只在 handler 返回时比较会漏掉它们。
                    writes_before = Some(with_state(State::write_witness));
                    invoke_change_event(event_id, event, &mut change)
                };
                let stop = record_handler_stop(outcome, &mut report) || self.turn_budget_exceeded();
                with_state(|state| state.phase = Phase::Idle);
                if !stop && !change.is_consumed() && !change.prevents_default() {
                    with_state(|state| state.update_local(element, LocalUpdate::Change(value)));
                }
            } else if !change.is_consumed()
                && !change.prevents_default()
                && !self.turn_budget_exceeded()
            {
                with_state(|state| state.update_local(element, LocalUpdate::Change(value)));
            }
            report.set_outcome(change.is_consumed(), change.prevents_default());
            let committed = self.finish_turn_committed(&mut report);
            let handler_wrote =
                writes_before.is_some_and(|before| with_state(State::write_witness) != before);
            // 已提交影子是唯一的变化证据：本地默认切换被受控绑定重新对齐
            // 时已提交呈现没有变化；处理器的可见写入即使没有消费事件、默认
            // 切换也被对齐回去，仍然是呈现变化。收尾在同一 flush 里发布
            // 的保留帧（包括别的树里的延迟模型写入）同样是呈现变化，即使
            // 它不在被切换的复选元素上。reveal 只取已提交帧。
            let diff = frames.diff_since(tree);
            if diff.moved || (committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok((report, true))
        })
    }

    pub fn submit(&mut self, label: &str) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "submit target not found",
            "submit target not found",
            Self::submit_node,
        )
    }

    /// 按 Node ID 派发一次 submit；handler 的 `Err`/panic 进入 turn 报告。
    pub fn submit_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        self.submit_node_inner(node, EventSource::Accessibility)
            .map(|(report, _)| report)
    }

    /// 直接 submit 的内部实现；click/keydown 默认在 Event 阶段复用。
    ///
    /// 返回值附带本次 submit 是否已经运行 turn 收尾（刷新）：禁用的目标
    /// 提前返回、没有刷新；其余路径恰好收尾一次。外层 click/keydown 默认
    /// 据此跳过自己的收尾。
    fn submit_node_inner(
        &mut self,
        node: NodeId,
        source: EventSource,
    ) -> Result<(TurnReport, bool), DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            if with_state(|state| state.element_effectively_disabled(element)) {
                return Ok((TurnReport::default(), false));
            }
            let tree = with_state(|state| state.tree_for_element(element));
            // 收尾 flush 可能发布早先失败 turn 保留的帧；turn 开始时的已提交
            // 影子才是宿主看到的上一次提交，也是 changed/reveal 的基线。
            // 处理器写入仍是等值提交的呈现变化证据。
            let frames = CommittedFrameBaseline::capture();
            let (event_id, event) =
                self.take_node_event(node, element, EventKind::Submit, NodeOperation::Submit)?;
            let mut submit_event = SubmitEvent::new(node, source);
            let writes_before = with_state(State::write_witness);
            let outcome = invoke_event(event_id, event, |event| match event {
                Event::Submit(handler) => handler(&mut submit_event),
                _ => HandlerOutcome::Ok,
            });
            let mut report = TurnReport::default();
            record_handler_outcome(outcome, &mut report);
            with_state(|state| state.phase = Phase::Idle);
            let committed = self.finish_turn_committed(&mut report);
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (committed && handler_wrote) {
                report.mark_changed();
            }
            report.extend_outcome(submit_event.is_consumed(), submit_event.is_prevented());
            report.merge_reveal(diff.reveal);
            Ok((report, true))
        })
    }

    /// 组合中的候选 Enter 与取消 Escape 在用户 key handler 之前被消费；
    /// 候选文本由 IME 随后通过 compositionend/`compose_commit` 确认。
    /// 其他键仍按普通路由派发。未消费的 Enter 才是表单提交命令。
    pub fn keydown(&mut self, label: &str, key: Key) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "keydown target not found",
            "keydown target not found",
            move |runtime, node| runtime.keydown_node(node, key),
        )
    }

    /// 按 Node ID 派发 keydown；组合中的 Enter/Escape 仍然优先被编辑器消费。
    /// 已解析目标的直接 keydown：只运行节点自己的普通 handler，不回溯祖先。
    pub fn keydown_node(&mut self, node: NodeId, key: Key) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        self.keydown_node_inner(node, key)
    }

    /// keydown 的本地处理；路由默认与排队 Intent 在 turn 内复用。
    fn keydown_node_inner(&mut self, node: NodeId, key: Key) -> Result<TurnReport, DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            if with_state(|state| state.element_effectively_disabled(element)) {
                return Ok(TurnReport::default());
            }
            let tree = with_state(|state| state.tree_for_element(element));
            // 收尾 flush 可能发布早先失败 turn 保留的帧；turn 开始时的已提交
            // 影子才是宿主看到的上一次提交，也是 changed/reveal 的基线。
            let frames = CommittedFrameBaseline::capture();
            let writes_before = with_state(State::write_witness);
            if with_state(|state| state.element_local(element).is_composing()) {
                let mut report = TurnReport::default();
                if key == Key::Escape {
                    let _phase = self.enter_event_phase();
                    if let Err(error) = self.cancel_composition(node, element) {
                        with_state(|state| state.phase = Phase::Idle);
                        return Err(error);
                    }
                }
                report.set_outcome(true, false);
                with_state(|state| state.phase = Phase::Idle);
                let any_committed = self.finish_turn_committed(&mut report);
                // 取消组合的本地 preedit 移除只有在收尾提交后才进入呈现；
                // 取消 handler 留下刷新前故障时没有新帧，不能请求显露。
                let handler_wrote = with_state(State::write_witness) != writes_before;
                let diff = frames.diff_since(tree);
                if diff.moved || (any_committed && handler_wrote) {
                    report.mark_changed();
                }
                report.merge_reveal(diff.reveal);
                return Ok(report);
            }
            let (event_id, event) =
                self.take_node_event(node, element, EventKind::KeyDown, NodeOperation::KeyDown)?;
            // 直接原语的路由节点就是 handler 的 target；它与路由 keydown
            // 的节点目标一致，不能沿用 `KeyEvent::new` 的 App 初始目标。
            let mut key_event = KeyEvent::with_details(
                key,
                Code::Other(0),
                Modifiers::new(false, false, false, false),
                false,
                EventTarget::Node(node),
            );
            let outcome = invoke_event(event_id, event, |event| match event {
                Event::KeyDown(handler) => handler(&mut key_event),
                _ => HandlerOutcome::Ok,
            });
            let mut report = TurnReport::default();
            match outcome {
                Ok(HandlerOutcome::Ok) => {}
                Ok(HandlerOutcome::Err(error)) => {
                    report.push_error(TurnError::HandlerFailed(error));
                }
                Err(panic) => report.push_error(TurnError::HandlerPanicked(panic)),
            }
            report.set_outcome(
                key_event.is_consumed()
                    || report
                        .errors()
                        .iter()
                        .any(|error| matches!(error, TurnError::HandlerPanicked(_))),
                key_event.prevents_default(),
            );
            with_state(|state| state.phase = Phase::Idle);
            let any_committed = self.finish_turn_committed(&mut report);
            // 直接 keydown 与路由 keydown 相同：变化与显露都只取已提交
            // 影子；刷新之前失败的收尾没有新帧。空 handler 与恢复的相同
            // 帧不推进已提交呈现，保持沉默；同一收尾发布的保留帧是呈现
            // 变化，即使它在被路由元素之外。
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (any_committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// headless 焦点命令：先对旧目标派发一次 blur，再对新目标派发一次 focus。
    ///
    /// blur/focus 处理器与焦点移动收尾 flush 的失败进入返回的报告；只有调用
    /// 约定错误（查找失败、目标不可聚焦、重入）返回 [`MountError`]。
    pub fn focus(&mut self, label: &str) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "focus target not found",
            "focus target is not focusable",
            Self::focus_node,
        )
    }

    /// 按 Node ID 移动焦点；不可聚焦的目标返回 `WrongKind`，焦点保持不变。
    ///
    /// 焦点移动收尾 flush 的失败（factory、绑定、焦点结算）进入返回的报告，
    /// 不再变成 [`DispatchError::Command`]。
    pub fn focus_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            let tree = with_state(|state| state.tree_for_element(element))
                .ok_or(DispatchError::StaleNode(node))?;
            if !with_state(|state| state.is_focusable(element)) {
                return Err(DispatchError::WrongKind {
                    node,
                    operation: NodeOperation::Focus,
                });
            }
            // 焦点移动前的已提交影子：变化的唯一比较基线。刷新已经运行并
            // 失败时 `refresh_tree_once` 仍提交了焦点所在的树，提交之后才
            // 报错也算这次提交；刷新之前的失败（settle/fault）没有新快照。
            let frames = CommittedFrameBaseline::capture();
            let baseline = self.focus_baseline(tree, Some(element));
            let mut report = TurnReport::default();
            // 焦点移动的收尾 flush 失败属于本 turn：handler 已经运行；失败的
            // 刷新仍可能先提交焦点所在的树、再报错。错误留在报告里，不升级
            // 成 `DispatchError::Command` 结束宿主会话。
            let result = self.move_focus(tree, Some(element));
            self.finish_focus_turn(&mut report, result, baseline);
            // 目标已经是焦点时 move_focus 不派发 handler、不移动焦点，但收尾
            // flush 仍可能发布早先失败 turn 保留的帧。changed 取已提交影子
            // 的差异：焦点真的换了，或这次 flush 提交了任何与 turn 开始不同
            // 的已发布呈现。等值对齐（已提交呈现没有变化）保持静默；
            // Stalled 的补发刷新与提交后报错的刷新都由同一份影子覆盖。
            let diff = frames.diff_since(Some(tree));
            if diff.moved {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 按 Node ID 清除焦点：只有该元素仍是当前焦点时才清空，绝不改焦到其他元素。
    ///
    /// 已提交但未持有焦点的元素返回 `Rejected`；迟到的原生 blur 不会命中新的焦点。
    /// blur 处理器与收尾 flush 的失败进入返回的报告，而不是入口错误。
    pub fn blur_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            let tree = with_state(|state| state.tree_for_element(element))
                .ok_or(DispatchError::StaleNode(node))?;
            let focused = with_state(|state| state.focused_in(tree));
            if focused != Some(element) {
                return Err(DispatchError::Rejected {
                    node,
                    operation: NodeOperation::Blur,
                    reason: "node is not focused",
                });
            }
            // 与 `focus_node` 相同：变化与显露都只取焦点移动前后的已提交
            // 影子；提交之后才报错的收尾同样已经发布了焦点。没有移动焦点
            // 的 blur 也可能由收尾 flush 提交早先失败 turn 保留的帧。
            let frames = CommittedFrameBaseline::capture();
            let baseline = self.focus_baseline(tree, None);
            let mut report = TurnReport::default();
            // blur 的 handler 与收尾 flush 失败都进入报告；入口不再把它们
            // 变成命令派发错误。
            let result = self.move_focus(tree, None);
            self.finish_focus_turn(&mut report, result, baseline);
            let diff = frames.diff_since(Some(tree));
            if diff.moved {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 清空焦点窗口的焦点；没有当前目标时不派发事件。
    ///
    /// blur 处理器与收尾 flush 的失败进入返回的报告；只有调用约定错误返回
    /// [`MountError`]。
    pub fn blur(&mut self) -> Result<TurnReport, MountError> {
        let _turn = self
            .begin_direct_turn()
            .map_err(|_| MountError::Component(REENTRANT_TURN))?;
        let state = self.state.clone();
        context::install(&state, || {
            let mut report = TurnReport::default();
            let Some(tree) = with_state(|state| state.active_tree_key()) else {
                return Ok(report);
            };
            // 与 `focus_node` 相同：提交之后才报错的刷新同样发布了焦点，
            // 变化与显露都只取已提交影子；没有焦点时收尾 flush 提交的保留
            // 帧同样是呈现变化。
            let frames = CommittedFrameBaseline::capture();
            let baseline = self.focus_baseline(tree, None);
            let result = self.move_focus(tree, None);
            self.finish_focus_turn(&mut report, result, baseline);
            let diff = frames.diff_since(Some(tree));
            if diff.moved {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// Tab / 方向键的向前遍历；到末尾后回到第一个可聚焦控件。
    pub fn focus_next(&mut self) -> Result<TurnReport, MountError> {
        self.traverse_focus(true)
    }

    /// Tab / 方向键的向后遍历；到开头后回到最后一个可聚焦控件。
    pub fn focus_previous(&mut self) -> Result<TurnReport, MountError> {
        self.traverse_focus(false)
    }

    /// 在指定窗口内向前遍历焦点；焦点不会越过窗口边界。
    ///
    /// 窗口没有可聚焦控件时什么也不做；原生输入不应因为一个空窗口而报错。
    pub fn focus_next_in(&mut self, window: WindowCtx) -> Result<TurnReport, WindowError> {
        self.traverse_focus_in(window, true)
    }

    /// 在指定窗口内向后遍历焦点；焦点不会越过窗口边界。
    ///
    /// 窗口没有可聚焦控件时什么也不做。
    pub fn focus_previous_in(&mut self, window: WindowCtx) -> Result<TurnReport, WindowError> {
        self.traverse_focus_in(window, false)
    }

    /// 只清除指定窗口的焦点；其他窗口的焦点保持不变。
    ///
    /// blur 处理器与 flush/刷新产生的错误都进入返回的 [`TurnReport::errors`]，
    /// 宿主按可恢复诊断处理；只有调用约定失败（重入、其他 Runtime、已关闭的
    /// 窗口）返回 [`WindowError`]。
    pub fn blur_in(&mut self, window: WindowCtx) -> Result<TurnReport, WindowError> {
        let _turn = self
            .begin_direct_turn()
            .map_err(|_| WindowError::State(REENTRANT_TURN))?;
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(WindowError::WrongRuntime);
        }
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(WindowError::Stale);
            }
            let tree = TreeSlot::Window(window.key);
            // 与 `blur` 相同：revision 已经提交的失败刷新仍然发布了焦点，
            // 变化与显露都只取已提交影子；没有焦点时收尾 flush 提交的保留
            // 帧同样是呈现变化。
            let frames = CommittedFrameBaseline::capture();
            let baseline = self.focus_baseline(tree, None);
            let mut report = TurnReport::default();
            // fire_blur 暂存的 HandlerFailed/HandlerPanicked 与收尾失败都进入
            // 同一报告；失败的阶段决定 `finish_focus_turn` 是否补一次刷新。
            let result = self.move_focus(tree, None);
            self.finish_focus_turn(&mut report, result, baseline);
            let diff = frames.diff_since(Some(tree));
            if diff.moved {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    fn traverse_focus(&mut self, forward: bool) -> Result<TurnReport, MountError> {
        let _turn = self
            .begin_direct_turn()
            .map_err(|_| MountError::Component(REENTRANT_TURN))?;
        let state = self.state.clone();
        context::install(&state, || {
            let tree = with_state(|state| state.active_tree_key())
                .ok_or(MountError::Component("no focusable target"))?;
            self.traverse_focus_for(tree, forward)
        })
    }

    fn traverse_focus_in(
        &mut self,
        window: WindowCtx,
        forward: bool,
    ) -> Result<TurnReport, WindowError> {
        let _turn = self
            .begin_direct_turn()
            .map_err(|_| WindowError::State(REENTRANT_TURN))?;
        self.traverse_focus_in_inner(window, forward)
    }

    /// Tab 默认在 Event 阶段复用；重入门禁由外层原语负责。
    fn traverse_focus_in_inner(
        &mut self,
        window: WindowCtx,
        forward: bool,
    ) -> Result<TurnReport, WindowError> {
        self.traverse_focus_in_inner_with_flush(window, forward)
            .map(|(report, _)| report)
    }

    /// 与 [`Self::traverse_focus_in_inner`] 相同，并报告焦点移动是否已经
    /// 结束本 turn 的收尾（`finish_focus_turn` 运行了刷新）。
    ///
    /// Tab 默认据此跳过 `route_keydown` 的最终 `finish_turn`：无论收尾成功
    /// 还是失败，刷新已经恰好运行一次；失败的 Show/For 仍带 dirty 标记，
    /// 再收尾只会重跑用户 factory 并把同一个 factory 错误重复记入报告。
    fn traverse_focus_in_inner_with_flush(
        &mut self,
        window: WindowCtx,
        forward: bool,
    ) -> Result<(TurnReport, bool), WindowError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(WindowError::WrongRuntime);
        }
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(WindowError::Stale);
            }
            let tree = TreeSlot::Window(window.key);
            if with_state(|state| state.focus_order(tree)).is_empty() {
                // 没有可聚焦控件：默认没有派发焦点事件，也没有运行收尾。
                return Ok((TurnReport::default(), false));
            }
            self.traverse_focus_for_with_flush(tree, forward)
                .map_err(WindowError::Mount)
        })
    }

    fn traverse_focus_for(
        &mut self,
        tree: TreeSlot,
        forward: bool,
    ) -> Result<TurnReport, MountError> {
        self.traverse_focus_for_with_flush(tree, forward)
            .map(|(report, _)| report)
    }

    /// 依次聚焦下一个目标并结束 turn；返回值同时报告这次收尾是否运行
    /// （移动焦点总是运行 `finish_focus_turn`）。
    fn traverse_focus_for_with_flush(
        &mut self,
        tree: TreeSlot,
        forward: bool,
    ) -> Result<(TurnReport, bool), MountError> {
        let order = with_state(|state| state.focus_order(tree));
        if order.is_empty() {
            return Err(MountError::Component("no focusable target"));
        }
        let current = with_state(|state| state.focused_in(tree))
            .and_then(|focused| order.iter().position(|id| *id == focused));
        let index = match (forward, current) {
            (true, Some(index)) => (index + 1) % order.len(),
            (true, None) => 0,
            (false, Some(0)) => order.len() - 1,
            (false, Some(index)) => index - 1,
            (false, None) => order.len() - 1,
        };
        // 与 `focus_node` 相同：失败刷新在 `refresh_tree_once` 里提交的
        // 焦点仍进入已提交快照；刷新之前的失败没有新帧，不请求显露。
        // 变化与显露都只取焦点移动前后的已提交影子。
        let frames = CommittedFrameBaseline::capture();
        let baseline = self.focus_baseline(tree, Some(order[index]));
        let mut report = TurnReport::default();
        // Tab/方向键的焦点移动同样把收尾失败留在报告里；宿主键盘入口
        // 只把报告错误转成诊断，不再当成 target 失效吞掉。
        let result = self.move_focus(tree, Some(order[index]));
        self.finish_focus_turn(&mut report, result, baseline);
        let diff = frames.diff_since(Some(tree));
        // changed 取已提交影子的差异：焦点真的换了，或收尾 flush 发布了
        // 早先失败 turn 保留的帧。只有一个可聚焦控件时目标就是当前焦点，
        // 本身不移动焦点，但等值提交必须保持静默；Stalled 的补发刷新成功
        // 时同样由这次提交置位。
        if diff.moved {
            report.mark_changed();
        }
        report.merge_reveal(diff.reveal);
        Ok((report, true))
    }

    fn move_focus(&mut self, tree: TreeSlot, target: Option<usize>) -> Result<(), FocusFlushError> {
        if let TreeSlot::Window(key) = tree {
            with_state(|state| state.focused_window = Some(key));
        }
        let current = with_state(|state| state.focused_in(tree));
        if current == target {
            return Ok(());
        }
        with_state(|state| {
            state.phase = Phase::Event;
            state.fault = None;
            state.write_error = None;
        });
        let mut panicked = false;
        if let Some(old) = current {
            with_state(|state| state.set_focused_in(tree, None));
            if with_state(|state| state.element_is_mounted(old)) {
                panicked = self.fire_blur(old, FocusCause::Command);
            }
        }
        if let Some(target) = target {
            with_state(|state| state.set_focused_in(tree, Some(target)));
            if !panicked {
                self.fire_focus(target, FocusCause::Command);
            }
        }
        with_state(|state| state.phase = Phase::Idle);
        // 与 `finish_command` 相同的两段，但保留失败发生在刷新之前还是之后：
        // 调用方据此决定是否需要补一次收尾 flush。
        if let Err(error) = self.finish_command_without_ui() {
            return Err(FocusFlushError::Stalled(error));
        }
        self.refresh_internal().map_err(FocusFlushError::Refreshed)
    }

    /// 运行 blur 处理器；`Err`/panic 暂存进当前 turn，返回是否 panic。
    ///
    /// 焦点结算发生在 flush 内，没有独立报告可写，因此结果由外层 turn 的
    /// `finish_turn*` 统一并入 `TurnReport.errors`。
    fn fire_blur(&mut self, element: usize, cause: FocusCause) -> bool {
        let Some((id, mut event)) =
            with_state(|state| state.take_element_event(element, EventKind::Blur))
        else {
            return false;
        };
        let node = with_state(|state| state.elements[element].id);
        let mut payload = BlurEvent::new(node, cause);
        let outcome = if self.charge_handler() {
            Ok(HandlerOutcome::Ok)
        } else {
            catch_panic(|| match &mut event {
                Event::Blur(handler) => handler(&mut payload),
                _ => HandlerOutcome::Ok,
            })
        };
        with_state(|state| state.put_event(id, event));
        self.record_pending_handler(outcome)
    }

    fn fire_focus(&mut self, element: usize, cause: FocusCause) -> bool {
        let Some((id, mut event)) =
            with_state(|state| state.take_element_event(element, EventKind::Focus))
        else {
            return false;
        };
        let node = with_state(|state| state.elements[element].id);
        let mut payload = FocusEvent::new(node, cause);
        let outcome = if self.charge_handler() {
            Ok(HandlerOutcome::Ok)
        } else {
            catch_panic(|| match &mut event {
                Event::Focus(handler) => handler(&mut payload),
                _ => HandlerOutcome::Ok,
            })
        };
        with_state(|state| state.put_event(id, event));
        self.record_pending_handler(outcome)
    }

    /// 取事件槽、运行 handler、无条件放回；handler 结果与 panic 一起返回。
    ///
    /// 预算耗尽时跳过 handler，由 turn 收尾报告 `BudgetExceeded`。
    fn invoke_element_outcome(
        &mut self,
        element: usize,
        kind: EventKind,
        invoke: impl FnOnce(&mut Event) -> HandlerOutcome,
    ) -> Option<Result<HandlerOutcome, PanicInfo>> {
        let (id, mut event) = with_state(|state| state.take_element_event(element, kind))?;
        let outcome = if self.charge_handler() {
            Ok(HandlerOutcome::Ok)
        } else {
            catch_panic(|| invoke(&mut event))
        };
        with_state(|state| state.put_event(id, event));
        Some(outcome)
    }

    /// 进入 Event 阶段；返回的 guard 在退出（含提前返回与 unwind）时恢复
    /// 进入前的阶段。
    ///
    /// 事件入口在进入阶段后仍可能因内建默认被拒绝而提前返回（例如没有
    /// `on:input` 的文本输入上的 Backspace/Delete）。阶段必须与事件槽一起
    /// 恢复，否则后续直接原语会一直看到 [`DispatchError::Reentrant`]，排队
    /// Intent 也永远等不到 Idle。正常路径仍在 flush 前显式回到 Idle，guard
    /// 只兜住没有走到收尾的出口。
    #[must_use = "the guard restores the previous phase on drop"]
    fn enter_event_phase(&self) -> PhaseGuard {
        let guard = PhaseGuard::enter(Phase::Event);
        with_state(|state| {
            state.fault = None;
            state.write_error = None;
        });
        guard
    }

    /// 直接原语入口：turn 内重入返回 [`DispatchError::Reentrant`]，Idle 入口
    /// 清零本 turn 的预算计数。条目错误在 turn 内由 `finish_turn*` 汇总。
    ///
    /// 返回的 [`TurnScopeGuard`] 必须活到入口函数结束：没有 `finish_turn*`
    /// 的提前返回由它结束 turn 归属，下一次公开刷新不会再看到残留的
    /// `turn.active`。
    fn begin_direct_turn(&self) -> Result<TurnScopeGuard, DispatchError> {
        {
            let mut state = self.state.borrow_mut();
            if matches!(
                state.phase,
                Phase::Event | Phase::Delivery | Phase::Binding | Phase::Memo
            ) {
                return Err(DispatchError::Reentrant);
            }
            state.begin_turn();
        }
        Ok(TurnScopeGuard::adopt(Rc::clone(&self.state)))
    }

    /// 为一次处理器调用计数；超过 `TurnBudget::DEFAULT.handlers` 时返回 true，
    /// 调用方停止本事件的后续处理器与默认动作。
    fn charge_handler(&self) -> bool {
        charge_handler_slot()
    }

    /// 暂存没有报告可写的处理器结果；返回是否发生 panic。
    fn record_pending_handler(&self, outcome: Result<HandlerOutcome, PanicInfo>) -> bool {
        with_state(|state| {
            let epoch = state.current_turn_epoch();
            match outcome {
                Ok(HandlerOutcome::Ok) => false,
                Ok(HandlerOutcome::Err(error)) => {
                    state.turn.pending_errors.push(PendingError {
                        epoch,
                        result: PendingResult::HandlerFailed(error),
                    });
                    false
                }
                Err(panic) => {
                    state.turn.pending_errors.push(PendingError {
                        epoch,
                        result: PendingResult::HandlerPanicked(panic),
                    });
                    true
                }
            }
        })
    }

    /// 本 turn 的处理器或请求预算是否已耗尽。
    fn turn_budget_exceeded(&self) -> bool {
        with_state(|state| state.turn.budget_exceeded)
    }

    /// 把本 turn 暂存的处理器错误、读失败、cleanup panic、其余树的 flush
    /// 错误与预算超限并入报告，并结束这个 turn 的错误归属。
    fn drain_turn_state(&self, report: &mut TurnReport) {
        self.drain_turn_state_inner(report, None);
    }

    /// 只收走属于 `epoch` 的 pending 处理器错误。
    ///
    /// 关闭 panic turn 在公开入口之外运行：没有归属的记录（例如公开
    /// `refresh` 为下一次普通 turn 暂存的 handler 错误）不能被关闭错误
    /// 认领。其余 turn 级记录（field fault、cleanup panic、多树失败、
    /// 预算）仍按本 turn 取走。
    fn drain_turn_state_for_epoch(&self, report: &mut TurnReport, epoch: u64) {
        self.drain_turn_state_inner(report, Some(epoch));
    }

    fn drain_turn_state_inner(&self, report: &mut TurnReport, only_epoch: Option<u64>) {
        let (mut errors, exceeded, field, cleanup, extra, structure_write) = with_state(|state| {
            let pending = std::mem::take(&mut state.turn.pending_errors);
            let errors: Vec<TurnError> = match only_epoch {
                Some(epoch) => {
                    let (mine, others): (Vec<_>, Vec<_>) = pending
                        .into_iter()
                        .partition(|pending| pending.epoch == epoch);
                    state.turn.pending_errors = others;
                    mine.into_iter()
                        .map(PendingError::into_turn_error)
                        .collect()
                }
                None => pending
                    .into_iter()
                    .map(PendingError::into_turn_error)
                    .collect(),
            };
            let exceeded = std::mem::take(&mut state.turn.budget_exceeded);
            let field = std::mem::take(&mut state.turn.field_faults);
            let cleanup = std::mem::take(&mut state.turn.cleanup_panics);
            let extra = std::mem::take(&mut state.turn.extra_flush_errors);
            // 没有被任何 staging 检查消费的写入标记仍属于本 turn；
            // 在结束归属前报告，不能留给下一次无关 turn。
            let structure_write = state.take_structure_write();
            state.turn.active = false;
            (errors, exceeded, field, cleanup, extra, structure_write)
        });
        errors.extend(structure_write.into_iter().map(turn_error_from_mount));
        errors.extend(field.into_iter().map(TurnError::FieldFault));
        errors.extend(cleanup.into_iter().map(TurnError::CleanupPanicked));
        errors.extend(extra.into_iter().map(turn_error_from_mount));
        report.errors.extend(errors);
        if exceeded {
            report.push_error(TurnError::BudgetExceeded(TurnBudget::DEFAULT));
        }
    }

    /// 取走结构 turn 的 flush 级 fault 集合，并把缺的项并入该 turn 报告。
    ///
    /// [`State::record_read_fault`] 同时写入 `read_faults` 与
    /// `turn.field_faults`；正常路径上 [`Runtime::drain_turn_state`] 已经
    /// 覆盖全部 fault。这里按错误值去重后补入，让两条通道即使在未来分叉
    /// 也不会漏掉本 turn 的 fault；集合本身必须取走，否则连续两个结构
    /// turn 读到同一个 fault 时第二个会因去重而静默丢失。
    fn drain_structure_turn_faults(&self, report: &mut TurnReport) {
        let faults = std::mem::take(&mut self.state.borrow_mut().read_faults);
        for fault in faults {
            let error = TurnError::FieldFault(fault);
            if !report.errors.contains(&error) {
                report.errors.push(error);
            }
        }
    }

    /// 按 FIFO 执行处理器内排队的 Intent；嵌套 turn 不再递归 drain，
    /// 保证先排队的先运行。目标在排队后失效是正常竞态，不产生错误。
    ///
    /// 队列可能包含更早被放弃的批次留下的 Intent；它们在这里与本次 turn
    /// 排队的项一起按 FIFO 执行，只有真正执行才出队。
    fn drain_queued_intents(&mut self, report: &mut TurnReport) {
        self.drain_queued_intents_with(|nested| report.absorb(nested));
    }

    /// Delivery 批次末 drain：每个嵌套 turn 的报告转换成批次通道的错误。
    ///
    /// 批次外暂存的 pending 记录（例如公开刷新留给下一次普通 turn 的
    /// handler 错误）先移出：嵌套 turn 的 `drain_turn_state` 会收走全部
    /// pending 记录，不能让它把非批次错误带进 `DeliveryReport`。drain 结束
    /// 后原样放回，保持“批次只认领本批次 epoch”的契约。
    pub(crate) fn drain_delivery_intents(&mut self, report: &mut crate::task::DeliveryReport) {
        let foreign = with_state(|state| std::mem::take(&mut state.turn.pending_errors));
        self.drain_queued_intents_with(|nested| report.absorb_turn(nested));
        with_state(|state| {
            state.turn.pending_errors.splice(0..0, foreign);
        });
    }

    fn drain_queued_intents_with(&mut self, mut absorb: impl FnMut(TurnReport)) {
        let already = with_state(|state| {
            let was = state.turn.draining_intents;
            state.turn.draining_intents = true;
            was
        });
        if already {
            return;
        }
        // 外层 settlement 的刷新已经失败时，嵌套 turn 不再重跑刷新：dirty
        // 的失败结构留给下一次独立 turn 重试一次。`begin_turn` 为独立 turn
        // 清零该标记，这里在每次 begin 之后恢复；某个嵌套 turn 自己失败后
        // 同一 drain 里的后续兄弟也不重试，保证一次 settlement 至多一次
        // 失败刷新。
        let mut flush_failed = with_state(|state| state.turn.flush_failed);
        while let Some(queued) = with_state(|state| state.turn.queued_intents.pop_front()) {
            // 每个排队 Intent 是外层 turn 之后独立结算的 turn：它自己的
            // 绑定 fault、cleanup panic 与多树 flush 错误必须归入它自己的
            // 报告，再由外层报告合并。`draining_intents` 保持为真，后续
            // 再排队的 Intent 仍按 FIFO 留给本轮。
            with_state(|state| {
                state.begin_turn();
                state.turn.draining_intents = true;
                state.turn.flush_failed = flush_failed;
            });
            let mut nested = match self.dispatch_intent_now(queued.intent) {
                Ok(nested) => nested,
                Err(
                    DispatchError::UnknownNode(_)
                    | DispatchError::StaleNode(_)
                    | DispatchError::Hidden(_)
                    | DispatchError::Suspended(_)
                    | DispatchError::TargetClosed,
                ) => TurnReport::default(),
                Err(error) => {
                    let mut nested = TurnReport::default();
                    nested.push_error(TurnError::HandlerFailed(HandlerError::new(format!(
                        "queued intent rejected: {error}"
                    ))));
                    nested
                }
            };
            // 提前返回的路径（目标在排队后失效等）没有经过 finish_turn；
            // 立即结算本次 Intent 的 turn 状态，避免归属到下一条 Intent。
            self.drain_turn_state(&mut nested);
            flush_failed |= with_state(|state| state.turn.flush_failed);
            absorb(nested);
        }
        with_state(|state| state.turn.draining_intents = false);
    }

    /// 回到 Idle 并收尾，报告本次收尾的错误与提交结果。
    fn leave_event_phase_changed(&mut self) -> FinishOutcome {
        with_state(|state| state.phase = Phase::Idle);
        self.finish_command_changed()
    }

    fn finish_command(&mut self) -> Result<(), MountError> {
        self.finish_command_without_ui()?;
        self.refresh_internal()
    }

    /// 普通收尾并报告本次收尾是否提交了新的树 revision；不直接改 `changed`。
    ///
    /// 刷新在提交 revision 之后报错时仍然算提交：已经提交的帧进入呈现，
    /// 错误只是附在同一个 turn 报告里。刷新之前的失败没有新帧。
    ///
    /// 供需要把自己的可见性判断与提交合并的入口使用：change 的本地默认
    /// 可能被受控绑定重新对齐，这类提交不改变已提交的呈现。
    fn finish_turn_committed(&mut self, report: &mut TurnReport) -> bool {
        let committed = self.finish_command_changed().into_committed(report);
        self.drain_turn_state(report);
        self.drain_queued_intents(report);
        committed
    }

    fn finish_turn_plain(&mut self, report: &mut TurnReport) {
        if let Err(error) = self.finish_command() {
            report.push_error(turn_error_from_mount(error));
        }
        self.drain_turn_state(report);
        self.drain_queued_intents(report);
    }

    /// 用一次焦点移动的收尾结果结束本 turn。
    ///
    /// - `Ok`：焦点移动自己的 flush 已经发布了树；这里只做普通收尾。
    /// - [`FocusFlushError::Stalled`]：先把刷新前取走的 fault/write 记入报告，
    ///   再补上尚未运行的那次刷新；补发的刷新成功提交 revision 才算发布。
    /// - [`FocusFlushError::Refreshed`] 的 flush 已经失败并结束了本轮刷新；
    ///   失败的 Show/For 仍带 dirty 标记，再 flush 只会重跑用户 factory 并把
    ///   同一个错误重复记入报告。这里只结算本 turn 暂存的处理器错误、其余树
    ///   的失败与排队 Intent，保证公开入口返回 `Ok(TurnReport)` 时错误已经
    ///   就位，宿主按可恢复诊断处理。
    ///
    /// 调用方不能从这个结果推断“有没有新帧”：失败的刷新同样可能先在
    /// [`Self::refresh_tree_once`] 里提交 revision、后报错。`changed` 与
    /// `reveal` 按调用方在移动前后取到的已提交影子
    /// （[`CommittedFrameBaseline`]）判定，不只看焦点身份：收尾 flush 发布
    /// 早先失败 turn 保留的帧同样是呈现变化。
    ///
    /// 失败刷新写回 `State` 的次要 typed 失败不再留给下一次无关 turn：本
    /// turn 是它们的归属，在这里并入报告（见
    /// [`Self::report_residual_flush_errors`]）。
    ///
    /// 收尾完成后用 `baseline` 检查这次移动是否真的提交：没有提交的焦点
    /// 移动只存在于本地状态，必须回到移动前（见
    /// [`Self::restore_unpublished_focus`]）。
    fn finish_focus_turn(
        &mut self,
        report: &mut TurnReport,
        result: Result<(), FocusFlushError>,
        baseline: FocusBaseline,
    ) {
        match result {
            Ok(()) => {
                self.finish_focus_turn_plain(report);
            }
            Err(FocusFlushError::Stalled(error)) => {
                report.push_error(turn_error_from_mount(error));
                self.finish_focus_turn_plain(report);
            }
            Err(FocusFlushError::Refreshed(error)) => {
                report.push_error(turn_error_from_mount(error));
                self.report_residual_flush_errors(report);
                self.drain_turn_state(report);
                self.drain_queued_intents(report);
            }
        }
        self.restore_unpublished_focus(baseline);
    }

    /// 在焦点移动之前取基线；与 [`Self::restore_unpublished_focus`] 配对。
    fn focus_baseline(&self, tree: TreeSlot, target: Option<usize>) -> FocusBaseline {
        let focused = with_state(|state| state.focused_in(tree));
        FocusBaseline {
            tree,
            focused,
            window: with_state(|state| state.focused_window),
            revision: self.tree_revision(tree),
            moved: focused != target,
            dirty: with_state(|state| state.tree_dirty_baseline_for(tree)),
        }
    }

    /// 收尾没有提交这棵树的新 revision 时，把本地焦点恢复到移动前。
    ///
    /// 失败的刷新不会发布焦点：本地焦点若留在目标上，下一次焦点命令会
    /// early-return，之后才提交的那一帧既没有 `changed` 也没有 `reveal`。
    /// `Stalled` 之后补发的刷新、以及“先提交后报错”的刷新都推进 revision，
    /// 属于已发布，不在这里回滚。未改变树内焦点的命令（目标已经是当前
    /// 焦点）只切换活动窗口，不提交 revision，也不回滚窗口激活。恢复只改
    /// 本地状态并标脏，不派发焦点事件。
    fn restore_unpublished_focus(&mut self, baseline: FocusBaseline) {
        if !baseline.moved || self.tree_revision(baseline.tree) != baseline.revision {
            return;
        }
        with_state(|state| {
            state.set_focused_in(baseline.tree, baseline.focused);
            state.focused_window = baseline.window;
            // set_focused_in 会重新标脏；本地焦点已经回到已提交帧，树级
            // 标记也回到移动之前，下一次普通收尾不会再提交这棵等值的树。
            state.restore_tree_dirty(baseline.dirty);
        });
    }

    /// 组合终态收尾没有提交时恢复派发前的值/caret/preedit。
    ///
    /// 与 [`Self::restore_unpublished_focus`] 相同：未发布的本地帧不能成为
    /// 下一次 turn 的基线，否则 preedit 移除会在之后某个提交里悄悄发布而
    /// 不报告 `composition_changed`。
    fn restore_unpublished_composition(
        &mut self,
        node: NodeId,
        element: usize,
        baseline: Option<&CompositionBaseline>,
    ) {
        if let Some(baseline) = baseline {
            with_state(|state| restore_composition_baseline(state, node, element, baseline));
        }
    }

    /// 失败刷新之后的普通收尾：`finish_command`、错误并入报告、结束 turn
    /// 归属与排队 Intent。
    ///
    /// 与 [`Self::finish_turn_plain`] 的差别只在错误路径：刷新失败时先把
    /// 写回 `State` 的次要 typed 失败并进同一报告，再结束 turn。这里不返回
    /// 提交结果：调用方（焦点/blur/遍历入口）用移动前后的已提交影子判定
    /// changed，提交后才报错的刷新也算提交，收尾 flush 发布的保留帧同样
    /// 计入。
    fn finish_focus_turn_plain(&mut self, report: &mut TurnReport) {
        let finish = self.finish_command_changed();
        if let Some(error) = finish.error {
            report.push_error(turn_error_from_mount(error));
            self.report_residual_flush_errors(report);
        }
        self.drain_turn_state(report);
        self.drain_queued_intents(report);
    }

    /// 把失败刷新写回 `State` 的次要 typed 失败并入本 turn 报告。
    ///
    /// 普通收尾在刷新之前运行 `finish_command_without_ui`，会取走这些通道；
    /// 刷新已经失败的路径跳过了那一步，若不在这里取走，`fault` 与
    /// `write_error` 会留给下一次无关 turn。关闭 panic 的收尾同样复用本
    /// 路径：入口错误的优先级只允许一条旁路随 `finish.error` 交付，其余
    /// 必须折叠进同一个关闭报告。与收尾相同的优先级：Context 先于 Write；
    /// 创建拒绝由 `finish_command_without_ui` 转成 pending 记录，随后由
    /// `drain_turn_state` 并入报告。
    fn report_residual_flush_errors(&mut self, report: &mut TurnReport) {
        while let Err(error) = self.finish_command_without_ui() {
            report.push_error(turn_error_from_mount(error));
        }
    }

    /// 收尾并报告本次 flush 的错误与是否推进了任一树的 revision。
    ///
    /// `changed` 必须来自实际提交，而不是命令类型：空 click、无移动的 Tab
    /// 与无写入的 submit 都不能让宿主做第二次场景构建。刷新可能在提交
    /// revision 之后才返回错误（失败的工厂不撤销该帧），所以提交结果不能
    /// 从 `Result` 推导；刷新之前的失败没有提交，`committed` 为假。
    fn finish_command_changed(&mut self) -> FinishOutcome {
        if let Err(error) = self.finish_command_without_ui() {
            return FinishOutcome {
                error: Some(error),
                committed: false,
            };
        }
        let before = with_state(|state| state.next_tree_revision);
        let result = self.refresh_internal();
        let committed = with_state(|state| state.next_tree_revision) != before;
        FinishOutcome {
            error: result.err(),
            committed,
        }
    }

    /// 没有挂载界面时的命令收尾：报告 handler 的 fault、写错误与创建拒绝。
    ///
    /// 创建拒绝不是 flush 失败：它进入 `TurnReport.errors`，本 turn 已提交的
    /// 写入仍会呈现。
    fn finish_command_without_ui(&mut self) -> Result<(), MountError> {
        if let Some(error) = with_state(|state| state.creation_error.take()) {
            with_state(|state| state.record_pending_mount_error(MountError::Creation(error)));
        }
        // 窗口全部关闭后没有绑定需要读取删除帧：延迟清理在 turn 收尾
        // 立即结算，而不是留给永远不会运行的刷新值阶段。没有树也永远走
        // 不到 step 0；已消费的提交（尤其是没有净变化的等值写入）必须
        // 在这里丢弃，否则会留到 runtime 结束。
        if self.tree_keys().is_empty() {
            self.settle_windowless_cleanup();
        }
        let fault = with_state(|state| state.fault.take());
        if let Some(fault) = fault {
            return Err(State::context_error(fault));
        }
        let write_error = with_state(|state| state.write_error.take());
        if let Some(error) = write_error {
            return Err(MountError::Write(error));
        }
        Ok(())
    }

    /// 当前焦点窗口中的文本；多窗口下不会混入其他窗口。
    pub fn texts(&self) -> Vec<String> {
        let state = self.state.borrow();
        let mut texts = Vec::new();
        if let Some(tree) = state.active_tree_key().and_then(|key| state.tree(key)) {
            collect_texts(&state, &tree.nodes, &mut texts);
        }
        texts
    }

    /// 当前焦点窗口中的 `For` 行；多窗口下不会混入其他窗口。
    pub fn for_items(&self) -> Vec<ItemInfo> {
        let state = self.state.borrow();
        let mut items = Vec::new();
        if let Some(tree) = state.active_tree_key().and_then(|key| state.tree(key)) {
            collect_items(&state, &tree.nodes, &mut items);
        }
        items
    }

    pub fn setup_count(&self, label: &str) -> u64 {
        self.state
            .borrow()
            .setup_counts
            .get(label)
            .copied()
            .unwrap_or(0)
    }

    pub fn once_reads(&self) -> u64 {
        self.state.borrow().once_reads
    }

    pub fn live_signals(&self) -> usize {
        self.state
            .borrow()
            .signals
            .iter()
            .filter(|cell| !cell.disposed)
            .count()
    }

    pub fn live_memos(&self) -> usize {
        self.state
            .borrow()
            .memos
            .iter()
            .filter(|cell| !cell.disposed)
            .count()
    }

    pub fn unmounts(&self) -> u64 {
        self.state.borrow().unmounts
    }

    pub fn counters(&self) -> Counters {
        self.state.borrow().store_counters
    }

    /// 当前 live 数据的内存报告；UI/For 持久内存与共享 `RowSet` 分开计。
    ///
    /// 诊断与内存门禁使用；见 [`MemoryReport`] 的计费边界。报告只观察，
    /// 不触发回收：已释放 Store 的读取器条目要到下一次 turn 开始或 flush
    /// 结束才移除。`memory_report` 的 live 计数已经过滤释放条目。
    pub fn memory_report(&self) -> MemoryReport {
        self.state.borrow().memory_report()
    }

    /// arena 存储与依赖图的容量报告；反复 churn 后应与高水位持平。
    ///
    /// [`StorageReport::store_reader_entries`] 是原始映射长度，回收滞后会
    /// 直接出现在这里；[`StorageReport::store_readers`] 只计存活 Store。
    pub fn storage_report(&self) -> StorageReport {
        self.state.borrow().storage_report()
    }

    /// 测试/差分：当前未消费的提交日志长度。
    #[cfg(test)]
    pub(crate) fn pending_change_count(&self) -> usize {
        self.state.borrow().pending.borrow().len()
    }

    /// 当前焦点窗口的呈现 revision。
    ///
    /// 每个树维护自己的计数器；这里只读取当前活动树的版本，不再混合
    /// 全局计数器或其他窗口的变化。
    pub fn presentation_revision(&self) -> u64 {
        let state = self.state.borrow();
        state
            .active_tree_key()
            .and_then(|key| state.tree(key))
            .map_or(0, |tree| tree.revision)
    }

    /// 一棵已提交树的 revision；树不存在时为 0。
    ///
    /// 失败的 flush 只有在 `refresh_tree_once` 已经提交 revision 后才把
    /// 焦点/caret 写进 presentation；刷新之前的失败保持旧 revision，宿主
    /// 的已提交帧不会包含这次变化。
    fn tree_revision(&self, tree: TreeSlot) -> u64 {
        self.state
            .borrow()
            .tree(tree)
            .map_or(0, |tree| tree.revision)
    }

    /// 指定窗口所属树的呈现 revision；隐藏但存活的窗口也可以读取。
    pub fn presentation_revision_of(&self, window: WindowCtx) -> Result<u64, WindowError> {
        let state = self.state.borrow();
        if window.runtime != state.id {
            return Err(WindowError::WrongRuntime);
        }
        if !state.window_live_in_tree(window) {
            return Err(WindowError::Stale);
        }
        state
            .tree(TreeSlot::Window(window.key))
            .map(|tree| tree.revision)
            .ok_or(WindowError::Stale)
    }

    /// 动态绑定槽求值总次数；静态/once 槽与 setup 读取不计入。
    ///
    /// 性能门禁按 turn 读取差值；该计数与 Store 指标独立。
    pub fn binding_evaluations(&self) -> u64 {
        self.state.borrow().binding_evaluations
    }

    /// 完成的 memo compute 总次数；相等值与毒化恢复都按一次结算计数。
    pub fn memo_recomputes(&self) -> u64 {
        self.state.borrow().memo_recomputes
    }

    /// 实际构建 presentation snapshot 根的总次数；revision 未变的读取复用
    /// 共享根、不计数。用于验证滚动与指针输入不重建快照。
    pub fn presentation_builds(&self) -> u64 {
        self.state.borrow().presentation_builds.get()
    }

    /// 取走自上次 [`Runtime::refresh`] 或本方法调用以来累积的开发诊断。
    ///
    /// headless 调用方通常改用 [`Runtime::refresh`]，同一次刷新报告会携带
    /// 这些诊断。各入口共享同一条队列，每条诊断只会被其中一次取走；原生
    /// 宿主需要窗口归属时改用 [`Runtime::take_diagnostics_with_windows`]。
    pub fn take_diagnostics(&mut self) -> Vec<RuntimeDiagnostic> {
        std::mem::take(&mut self.state.borrow_mut().diagnostics)
            .into_iter()
            .map(|entry| entry.diagnostic)
            .collect()
    }

    /// 取走累积的开发诊断，并附上产生时的窗口目录键。
    ///
    /// 归属由运行时在产生诊断的生命周期动作中记录：`show`/`open_window`
    /// 挂载、`hide`、关闭与确认协议释放 owner 产生的诊断归到该窗口；窗口
    /// turn 内的刷新、任务交付，以及没有窗口的根挂载返回 `None`。目录窗口
    /// 在宿主接管前的挂载仍保留自己的目录键；宿主在 `Host::open` 的启动
    /// 排空里整体取走它们，并在公开队列里报告为无窗口。与
    /// [`Runtime::take_diagnostics`] 和 [`Runtime::refresh`] 的报告共享同一
    /// 队列，每条诊断只从其中一个入口交付一次。
    pub fn take_diagnostics_with_windows(
        &mut self,
    ) -> Vec<(Option<&'static str>, RuntimeDiagnostic)> {
        std::mem::take(&mut self.state.borrow_mut().diagnostics)
            .into_iter()
            .map(|entry| (entry.window, entry.diagnostic))
            .collect()
    }

    pub fn caret(&self, label: &str) -> Option<usize> {
        self.state
            .borrow()
            .text_input(&FindTarget::Label(label.to_owned()))
    }

    /// 当前编辑器本地的 preedit；未在组合中时为 `None`。
    pub fn preedit(&self, label: &str) -> Option<String> {
        let state = self.state.borrow();
        let element = state.find_element(&FindTarget::Label(label.to_owned()))?;
        match state.element_local(element) {
            LocalState::TextInput(editor) => editor
                .composition
                .as_ref()
                .map(|composition| composition.preedit.clone()),
            _ => None,
        }
    }

    pub fn set_caret(&mut self, label: &str, offset: usize) -> bool {
        self.state
            .borrow_mut()
            .set_text_input_caret(&FindTarget::Label(label.to_owned()), offset)
    }

    /// 当前接收输入的窗口；没有可见窗口时为 `None`。
    pub fn focused_window(&self) -> Option<WindowCtx> {
        let state = self.state.borrow();
        state
            .focused_window
            .filter(|key| state.window_is_visible(key))
            .and_then(|key| state.window_ctx(key))
    }

    pub fn focused(&self) -> Option<FocusInfo> {
        let state = self.state.borrow();
        let element = state.presented_focus()?;
        Some(FocusInfo {
            tag: state.element_tag(element),
            label: state.element_label_text(element).map(ToOwned::to_owned),
        })
    }

    pub fn checked(&self, label: &str) -> Option<bool> {
        let state = self.state.borrow();
        let element = state.find_element(&FindTarget::Label(label.to_owned()))?;
        match state.element_local(element) {
            LocalState::Checkbox { checked } => Some(*checked),
            _ => None,
        }
    }

    /// 焦点窗口最近一次提交界面的只读呈现描述；生成过程不执行用户闭包，也不改变界面。
    pub fn presentation(&self) -> Result<PresentationSnapshot, MountError> {
        let state = self.state.borrow();
        state
            .active_tree_key()
            .and_then(|key| state.snapshot(key))
            .ok_or(MountError::Component(
                "presentation snapshot requires a visible committed interface",
            ))
    }

    /// 指定窗口的呈现快照；窗口已关闭、属于其他 Runtime 或没有已提交树时拒绝。
    ///
    /// 这是给 UIA、测试与查询使用的便捷入口，不发布 delta，也不推进发布基线。
    pub fn presentation_of(&self, window: WindowCtx) -> Result<PresentationSnapshot, WindowError> {
        let state = self.state.borrow();
        if window.runtime != state.id {
            return Err(WindowError::WrongRuntime);
        }
        if !state.window_is_live(window.key, window.activation, window.owner) {
            return Err(WindowError::Stale);
        }
        if !state.window_is_visible(window.key) {
            return Err(WindowError::Hidden);
        }
        state
            .snapshot(TreeSlot::Window(window.key))
            .ok_or(WindowError::Stale)
    }

    /// 当前活动树的呈现发布单位：快照与相对上次成功发布的累计 delta。
    ///
    /// 首次发布、隐藏窗口重新显示后的首次发布，或没有可安全累计的基线时，
    /// [`PresentationUpdate::delta`] 为 `None`，消费方按完整根重建。
    pub fn presentation_update(&self) -> Result<PresentationUpdate, MountError> {
        let state = self.state.borrow();
        state
            .active_tree_key()
            .and_then(|key| state.presentation_update(key))
            .ok_or(MountError::Component(
                "presentation update requires a visible committed interface",
            ))
    }

    /// 指定窗口的呈现发布单位；隐藏窗口拒绝发布，显示后的首次发布是完整根。
    pub fn presentation_update_of(
        &self,
        window: WindowCtx,
    ) -> Result<PresentationUpdate, WindowError> {
        let state = self.state.borrow();
        if window.runtime != state.id {
            return Err(WindowError::WrongRuntime);
        }
        if !state.window_is_live(window.key, window.activation, window.owner) {
            return Err(WindowError::Stale);
        }
        if !state.window_is_visible(window.key) {
            return Err(WindowError::Hidden);
        }
        state
            .presentation_update(TreeSlot::Window(window.key))
            .ok_or(WindowError::Stale)
    }

    /// 当前应用外观。
    pub fn appearance(&self) -> Appearance {
        self.state.borrow().appearance
    }

    /// 设置应用外观；只失效依赖外观的 memo，并在已挂载时刷新一帧。
    ///
    /// 这是宿主/应用边界上的结构 turn：外观写入会让所有树重新结算依赖
    /// 外观的 memo 与结构触发。报告收集每一条 typed 失败（包括多棵树的
    /// flush 失败），不把第一棵树的错误变成入口错误。
    ///
    /// 当前实现**总是**返回 `Ok(report)`：`Runtime` 自己持有状态，这条路径
    /// 没有“运行时不可用”的分支；保留 `Result` 是为了与其它宿主 turn 入口
    /// （例如带窗口校验的 `set_row_windows`）同型，并为将来的前置校验保留
    /// 错误位。
    pub fn set_appearance(&mut self, appearance: Appearance) -> Result<TurnReport, MountError> {
        let state = self.state.clone();
        context::install(&state, || {
            let mut report = TurnReport::default();
            with_state(|state| state.set_appearance(appearance));
            if with_state(|state| state.trees.is_empty()) {
                // 外观写入确实发生了，但没有界面进入刷新；与其它无树
                // 入口一样在这里结算延迟清理与提交日志。
                self.settle_windowless_cleanup();
                return Ok(report);
            }
            let before = with_state(|state| state.next_tree_revision);
            with_state(State::begin_turn);
            if let Err(error) = self.refresh_internal() {
                report.push_error(turn_error_from_mount(error));
            }
            if with_state(|state| state.next_tree_revision) != before {
                report.mark_changed();
            }
            self.drain_turn_state(&mut report);
            Ok(report)
        })
    }

    /// 对照当前已提交界面判定一个 Node ID：存活、已卸载或从未分配。
    pub fn node_status(&self, node: NodeId) -> NodeStatus {
        self.state.borrow().node_status(node)
    }
}

impl Default for Runtime {
    fn default() -> Self {
        Self::new()
    }
}

fn contains_element(state: &State, nodes: &[MountedNode], wanted: usize) -> bool {
    nodes.iter().any(|node| match node {
        MountedNode::Text(_) => false,
        MountedNode::Element(id) => {
            *id == wanted || contains_element(state, &state.elements[*id].children, wanted)
        }
        MountedNode::Component(id) => {
            contains_element(state, &state.components[*id].children, wanted)
        }
        MountedNode::Show(payload) => {
            let show = state.nodes.show(*payload);
            show.active
                .as_ref()
                .is_some_and(|branch| contains_element(state, &branch.children, wanted))
        }
        MountedNode::For(payload) => {
            let for_node = state.nodes.for_node(*payload);
            if for_node
                .spacers
                .is_some_and(|(top, bottom)| top == wanted || bottom == wanted)
            {
                return true;
            }
            for_node.order.iter().any(|key| {
                for_node
                    .items
                    .get(key)
                    .is_some_and(|item| contains_element(state, &item.children, wanted))
            })
        }
    })
}

fn collect_band_keys(state: &State, nodes: &[MountedNode], out: &mut BTreeSet<u64>) {
    for node in nodes {
        match node {
            MountedNode::Text(_) => {}
            MountedNode::Element(id) => {
                collect_band_keys(state, &state.elements[*id].children, out);
            }
            MountedNode::Component(id) => {
                collect_band_keys(state, &state.components[*id].children, out);
            }
            MountedNode::Show(payload) => {
                let show = state.nodes.show(*payload);
                if let Some(branch) = &show.active {
                    collect_band_keys(state, &branch.children, out);
                }
            }
            MountedNode::For(payload) => {
                let for_node = state.nodes.for_node(*payload);
                // 只有声明了 `row-height` 的 For 才发布行带；其他 For 的键
                // 不是宿主可以寻址的窗口。
                if for_node.row_height.is_some() {
                    out.insert(for_node.band);
                }
                for key in &for_node.order {
                    if let Some(item) = for_node.items.get(key) {
                        collect_band_keys(state, &item.children, out);
                    }
                }
            }
        }
    }
}

fn find_for_payload(state: &State, nodes: &[MountedNode], band: u64) -> Option<u32> {
    for node in nodes {
        match node {
            MountedNode::Text(_) => {}
            MountedNode::Element(id) => {
                if let Some(payload) = find_for_payload(state, &state.elements[*id].children, band)
                {
                    return Some(payload);
                }
            }
            MountedNode::Component(id) => {
                if let Some(payload) =
                    find_for_payload(state, &state.components[*id].children, band)
                {
                    return Some(payload);
                }
            }
            MountedNode::Show(payload) => {
                let show = state.nodes.show(*payload);
                if let Some(branch) = &show.active
                    && let Some(payload) = find_for_payload(state, &branch.children, band)
                {
                    return Some(payload);
                }
            }
            MountedNode::For(payload) => {
                let for_node = state.nodes.for_node(*payload);
                if for_node.band == band && for_node.row_height.is_some() {
                    return Some(*payload);
                }
                for key in &for_node.order {
                    if let Some(item) = for_node.items.get(key)
                        && let Some(payload) = find_for_payload(state, &item.children, band)
                    {
                        return Some(payload);
                    }
                }
            }
        }
    }
    None
}

fn contains_band(state: &State, nodes: &[MountedNode], band: u64) -> bool {
    nodes.iter().any(|node| match node {
        MountedNode::Text(_) => false,
        MountedNode::Element(id) => contains_band(state, &state.elements[*id].children, band),
        MountedNode::Component(id) => contains_band(state, &state.components[*id].children, band),
        MountedNode::Show(payload) => {
            let show = state.nodes.show(*payload);
            show.active
                .as_ref()
                .is_some_and(|branch| contains_band(state, &branch.children, band))
        }
        MountedNode::For(payload) => {
            let for_node = state.nodes.for_node(*payload);
            // 只有声明了 `row-height` 的 For 才发布行带；其他 For 的键
            // 不是宿主可以寻址的窗口。
            (for_node.band == band && for_node.row_height.is_some())
                || for_node.order.iter().any(|key| {
                    for_node
                        .items
                        .get(key)
                        .is_some_and(|item| contains_band(state, &item.children, band))
                })
        }
    })
}

fn focus_replacement(
    state: &State,
    before: &[(usize, NodeId)],
    after: &[usize],
    old: usize,
    old_id: NodeId,
    tag: Option<&'static str>,
) -> Option<usize> {
    let index = before
        .iter()
        .position(|(slot, id)| *slot == old && *id == old_id)?;
    let tag = tag?;
    let live: BTreeSet<usize> = after.iter().copied().collect();
    // 候选必须仍是刷新前的同一身份；复用槽位上的新控件不能返场接任。
    let current =
        |(slot, id): &(usize, NodeId)| live.contains(slot) && state.element_is_current(*slot, *id);
    let same_tag =
        |candidate: &(usize, NodeId)| current(candidate) && state.element_tag(candidate.0) == tag;
    before[index + 1..]
        .iter()
        .find(|candidate| same_tag(candidate))
        .map(|(slot, _)| *slot)
        .or_else(|| {
            before[..index]
                .iter()
                .rev()
                .find(|candidate| same_tag(candidate))
                .map(|(slot, _)| *slot)
        })
        .or_else(|| {
            before[index + 1..]
                .iter()
                .find(|candidate| current(candidate))
                .map(|(slot, _)| *slot)
        })
        .or_else(|| {
            before[..index]
                .iter()
                .rev()
                .find(|candidate| current(candidate))
                .map(|(slot, _)| *slot)
        })
}

fn text_length(local: &LocalState) -> usize {
    match local {
        LocalState::TextInput(editor) => editor.value.chars().count(),
        _ => 0,
    }
}

fn abort_text_dispatch(state: &mut State, element: usize) {
    if let LocalState::TextInput(editor) = state.element_local_mut(element) {
        editor.lineage.abort_dispatch();
    }
}

/// 撤销派发只作用于同一个仍挂载的输入；失败的刷新可能已卸载它并复用槽位。
fn abort_text_dispatch_if_current(state: &mut State, node: NodeId, element: usize) {
    if state.element_is_current(element, node) {
        abort_text_dispatch(state, element);
    }
}

/// 释放一批已卸载节点及其子树中的编辑器文本、历史与谱系观察值。
fn clear_history_in_nodes(state: &mut State, nodes: &[MountedNode]) {
    let mut elements = Vec::new();
    collect_elements(state, nodes, &mut elements);
    for element in elements {
        if let LocalState::TextInput(editor) = state.element_local_mut(element) {
            editor.reset();
        }
    }
}

/// handler 可能改写了值；刷新后把本地 caret/selection 夹回新值范围。
fn clamp_local_edit(state: &mut State, element: usize) {
    if let LocalState::TextInput(editor) = state.element_local_mut(element) {
        editor.clamp_offsets();
    }
}

fn set_local_selection(local: &mut LocalState, anchor: usize, focus: usize) {
    if let LocalState::TextInput(editor) = local {
        editor.caret = focus;
        editor.anchor = anchor;
        editor.selection = Some((anchor.min(focus), anchor.max(focus)));
    }
}

/// 收集一棵树的已发布帧：文本/复选本地值、树内焦点、挂载结构指纹与快照
/// 渲染的其余内容指纹。
///
/// 结构指纹按遍历顺序写入每个挂载节点的身份；值刷新不会改变挂载节点身份，
/// Show 分支切换、For 已挂载行集变化与挂载/卸载会。窗口化 For 的行带
/// 字段（`first_row`/`total_rows`）也属于指纹：它们经快照的 `row_bands`
/// 发布。未窗口化 For 不发布行带，这两个字段不参与。指纹在提交时从
/// **已提交的挂载树**计算，拟议结构回滚后的临时挂载不会留在基线里。
///
/// 内容指纹只覆盖快照渲染、但不在 `frames`/`checkboxes`/结构里的已提交
/// 状态：纯文本节点文本、属性值与样式值。绑定槽仍是值权威，这里读取已
/// 提交值而不重新求值。
fn collect_committed_presentation(
    state: &State,
    nodes: &[MountedNode],
    out: &mut CommittedPresentation,
    structure: &mut DefaultHasher,
    content: &mut DefaultHasher,
) {
    for node in nodes {
        match node {
            MountedNode::Text(id) => {
                0u8.hash(structure);
                id.hash(structure);
                hash_committed_text(state, *id, content);
            }
            MountedNode::Element(id) => {
                1u8.hash(structure);
                id.hash(structure);
                match state.element_local(*id) {
                    LocalState::TextInput(editor) => {
                        out.frames
                            .insert(*id, (state.elements[*id].id, TextFrame::of(editor)));
                    }
                    LocalState::Checkbox { checked } => {
                        out.checkboxes
                            .insert(*id, (state.elements[*id].id, *checked));
                    }
                    LocalState::None => {}
                }
                hash_committed_element_content(state, *id, content);
                collect_committed_presentation(
                    state,
                    &state.elements[*id].children,
                    out,
                    structure,
                    content,
                );
            }
            MountedNode::Component(id) => {
                2u8.hash(structure);
                id.hash(structure);
                collect_committed_presentation(
                    state,
                    &state.components[*id].children,
                    out,
                    structure,
                    content,
                );
            }
            MountedNode::Show(payload) => {
                3u8.hash(structure);
                payload.hash(structure);
                let show = state.nodes.show(*payload);
                if let Some(branch) = &show.active {
                    collect_committed_presentation(
                        state,
                        &branch.children,
                        out,
                        structure,
                        content,
                    );
                }
            }
            MountedNode::For(payload) => {
                4u8.hash(structure);
                payload.hash(structure);
                let for_node = state.nodes.for_node(*payload);
                // 只有窗口化 For 的行带属于已提交呈现：快照仅在行高与
                // spacer 同时存在时发布 `row_bands`，此时已挂载行不变而
                // 总行数/窗口起点移动也已经改变滚动几何与 spacer 高度。
                // 未窗口化 For 的这两个字段不在快照里；静态行集里从未挂载
                // 的已删除行消失只改变 `total_rows`。`window_count` 只是
                // 宿主请求的跨度，快照不暴露、也不标脏，同样不能进入指纹。
                if for_node.host_row_band().is_some() {
                    for_node.first_row.hash(structure);
                    for_node.total_rows.hash(structure);
                }
                if let Some((top, _)) = for_node.spacers {
                    5u8.hash(structure);
                    top.hash(structure);
                    // spacer 与普通元素一样经 `collect_element` 进入快照：
                    // 它的 role 与高度样式属于渲染内容。
                    hash_committed_element_content(state, top, content);
                }
                for key in &for_node.order {
                    key.hash(structure);
                    if let Some(item) = for_node.items.get(key) {
                        collect_committed_presentation(
                            state,
                            &item.children,
                            out,
                            structure,
                            content,
                        );
                    }
                }
                if let Some((_, bottom)) = for_node.spacers {
                    6u8.hash(structure);
                    bottom.hash(structure);
                    hash_committed_element_content(state, bottom, content);
                }
            }
        }
    }
}

/// 快照渲染的一个属性值：文本或布尔。
#[derive(Clone, Copy)]
enum RenderedValue<'a> {
    Text(&'a str),
    Bool(bool),
}

/// 哈希纯文本节点在已提交快照里渲染的文本。
///
/// 与 [`State::text_value`] 的渲染一致：没有绑定表或首次求值尚未成功时
/// 呈现为空串，因此指纹也按空串计。
fn hash_committed_text(state: &State, payload: u32, hasher: &mut DefaultHasher) {
    let text = state.nodes.text(payload);
    let committed = state
        .nodes
        .binding_table(text.tree)
        .and_then(|table| table.text_current(text.binding))
        .unwrap_or_default();
    7u8.hash(hasher);
    committed.hash(hasher);
}

/// 哈希元素在已提交快照里渲染的属性与样式值。
///
/// 逐项复现 [`snapshot_attrs`] 与 [`snapshot_styles`] 的渲染：没有绑定表、
/// 没有已提交值或类型不是 text/bool/样式值的条目都不进入指纹；文本输入与
/// 复选框的本地 `value`/`checked` 覆盖与快照一致（这些本地值也已在
/// `frames`/`checkboxes` 里比较，这里保持指纹与快照同形）。class 声明虽由
/// 挂载计划静态给出，也按快照顺序廉价哈希，指纹才与 `snapshot_styles` 的
/// 输出一一对应。
fn hash_committed_element_content(state: &State, element: usize, hasher: &mut DefaultHasher) {
    let table = state.element_binding_table(element);
    let local = state.element_local(element);
    let mut rendered_value = false;
    let mut rendered_checked = false;
    for attr in state.element_attrs(element) {
        let Some(table) = table else {
            break;
        };
        let rendered = if table.is_text(attr.binding) {
            table.text_current(attr.binding).map(RenderedValue::Text)
        } else if table.is_bool(attr.binding) {
            table.bool_current(attr.binding).map(RenderedValue::Bool)
        } else {
            None
        };
        let Some(rendered) = rendered else {
            continue;
        };
        // 快照在绑定值之后用本地状态覆盖同名属性，位置保持不变。
        match (attr.name, local) {
            ("value", LocalState::TextInput(editor)) => {
                rendered_value = true;
                hash_rendered_attr(hasher, attr.name, RenderedValue::Text(&editor.value));
            }
            ("checked", LocalState::Checkbox { checked }) => {
                rendered_checked = true;
                hash_rendered_attr(hasher, attr.name, RenderedValue::Bool(*checked));
            }
            _ => {
                rendered_value |= attr.name == "value";
                rendered_checked |= attr.name == "checked";
                hash_rendered_attr(hasher, attr.name, rendered);
            }
        }
    }
    // 快照为没有同名已渲染属性的本地状态补一条；顺序在绑定属性之后。
    if let LocalState::Checkbox { checked } = local
        && !rendered_checked
    {
        hash_rendered_attr(hasher, "checked", RenderedValue::Bool(*checked));
    }
    if let LocalState::TextInput(editor) = local
        && !rendered_value
    {
        hash_rendered_attr(hasher, "value", RenderedValue::Text(&editor.value));
    }
    for style in state.element_class_styles(element) {
        8u8.hash(hasher);
        style.property().hash(hasher);
        style.value().hash(hasher);
        style.condition().hash(hasher);
    }
    let Some(table) = table else {
        return;
    };
    for style in state.element_inline_styles(element) {
        let Some(value) = table.inline_style(style.binding) else {
            continue;
        };
        9u8.hash(hasher);
        style.property.hash(hasher);
        value.hash(hasher);
    }
}

/// 哈希一个已渲染属性；组件类型标签区分同名但不同值类型的属性。
fn hash_rendered_attr(hasher: &mut DefaultHasher, name: &'static str, value: RenderedValue<'_>) {
    10u8.hash(hasher);
    name.hash(hasher);
    match value {
        RenderedValue::Text(text) => {
            0u8.hash(hasher);
            text.hash(hasher);
        }
        RenderedValue::Bool(value) => {
            1u8.hash(hasher);
            value.hash(hasher);
        }
    }
}

fn collect_elements(state: &State, nodes: &[MountedNode], order: &mut Vec<usize>) {
    for node in nodes {
        match node {
            MountedNode::Text(_) => {}
            MountedNode::Element(id) => {
                order.push(*id);
                collect_elements(state, &state.elements[*id].children, order);
            }
            MountedNode::Component(id) => {
                collect_elements(state, &state.components[*id].children, order);
            }
            MountedNode::Show(payload) => {
                let show = state.nodes.show(*payload);
                if let Some(branch) = &show.active {
                    collect_elements(state, &branch.children, order);
                }
            }
            MountedNode::For(payload) => {
                let for_node = state.nodes.for_node(*payload);
                if let Some((top, _)) = for_node.spacers {
                    order.push(top);
                }
                for key in &for_node.order {
                    if let Some(item) = for_node.items.get(key) {
                        collect_elements(state, &item.children, order);
                    }
                }
                if let Some((_, bottom)) = for_node.spacers {
                    order.push(bottom);
                }
            }
        }
    }
}

fn collect_focusable(state: &State, nodes: &[MountedNode], order: &mut Vec<usize>) {
    for node in nodes {
        match node {
            MountedNode::Text(_) => {}
            MountedNode::Element(id) => {
                if state.is_focusable(*id) {
                    order.push(*id);
                }
                // 禁用元素的子树整体退出焦点顺序，不能只跳过元素本身。
                if !state.element_is_disabled(*id) {
                    collect_focusable(state, &state.elements[*id].children, order);
                }
            }
            MountedNode::Component(id) => {
                collect_focusable(state, &state.components[*id].children, order);
            }
            MountedNode::Show(payload) => {
                let show = state.nodes.show(*payload);
                if let Some(branch) = &show.active {
                    collect_focusable(state, &branch.children, order);
                }
            }
            MountedNode::For(payload) => {
                let for_node = state.nodes.for_node(*payload);
                for key in &for_node.order {
                    if let Some(item) = for_node.items.get(key) {
                        collect_focusable(state, &item.children, order);
                    }
                }
            }
        }
    }
}

/// 只复制已提交的文本、属性值与本地编辑状态；不重新求值 slot，也不改变任何界面状态。
fn collect_snapshot(state: &State, nodes: &[MountedNode], out: &mut Vec<SnapshotNode>) {
    for node in nodes {
        match node {
            MountedNode::Text(payload) => {
                let key = PresentationKey::from_node(state.nodes.text(*payload).node);
                out.push(SnapshotNode::Text(SnapshotText {
                    key,
                    text: state.text_value(*payload),
                }));
            }
            MountedNode::Element(id) => collect_element(state, *id, out),
            MountedNode::Component(id) => {
                collect_snapshot(state, &state.components[*id].children, out);
            }
            MountedNode::Show(payload) => {
                let show = state.nodes.show(*payload);
                if let Some(branch) = &show.active {
                    collect_snapshot(state, &branch.children, out);
                }
            }
            MountedNode::For(payload) => {
                let for_node = state.nodes.for_node(*payload);
                if let Some((top, _)) = for_node.spacers {
                    collect_element(state, top, out);
                }
                for key in &for_node.order {
                    if let Some(item) = for_node.items.get(key) {
                        collect_snapshot(state, &item.children, out);
                    }
                }
                if let Some((_, bottom)) = for_node.spacers {
                    collect_element(state, bottom, out);
                }
            }
        }
    }
}

fn collect_element(state: &State, id: usize, out: &mut Vec<SnapshotNode>) {
    let element = &state.elements[id];
    let mut children = Vec::new();
    collect_snapshot(state, &element.children, &mut children);
    out.push(SnapshotNode::Element(SnapshotElement {
        id: element.id,
        tag: state.element_tag(id),
        attrs: snapshot_attrs(state, id),
        styles: snapshot_styles(state, id),
        edit: snapshot_edit(state.element_local(id)),
        semantics: state.element_semantics(id),
        children,
    }));
}

/// 收集窗口化 For 的行带元数据；窗口外行没有节点，几何全靠这条记录定位。
fn collect_row_bands(state: &State, nodes: &[MountedNode], out: &mut Vec<SnapshotRowBand>) {
    for node in nodes {
        match node {
            MountedNode::Text(_) => {}
            MountedNode::Element(id) => {
                collect_row_bands(state, &state.elements[*id].children, out);
            }
            MountedNode::Component(id) => {
                collect_row_bands(state, &state.components[*id].children, out);
            }
            MountedNode::Show(payload) => {
                let show = state.nodes.show(*payload);
                if let Some(branch) = &show.active {
                    collect_row_bands(state, &branch.children, out);
                }
            }
            MountedNode::For(payload) => {
                let for_node = state.nodes.for_node(*payload);
                if let Some((row_height, top)) = for_node.host_row_band() {
                    out.push(SnapshotRowBand {
                        key: for_node.band,
                        top: state.elements[top].id,
                        row_height,
                        first_row: for_node.first_row,
                        total_rows: for_node.total_rows,
                    });
                }
                for key in &for_node.order {
                    if let Some(item) = for_node.items.get(key) {
                        collect_row_bands(state, &item.children, out);
                    }
                }
            }
        }
    }
}

fn snapshot_edit(local: &LocalState) -> Option<TextEditState> {
    let LocalState::TextInput(editor) = local else {
        return None;
    };
    Some(TextEditState {
        caret: editor.caret,
        anchor: editor.anchor,
        selection: editor.selection,
        preedit: editor
            .composition
            .as_ref()
            .map(|composition| composition.preedit.clone()),
        composition: editor
            .composition
            .as_ref()
            .map(|composition| composition.base_range()),
    })
}

/// 只复制已提交的声明；inline 槽的当前值在刷新时已经算好。
/// 没有 inline 声明时借用 class 切片，避免每个元素都分配。
fn snapshot_styles(
    state: &State,
    element: usize,
) -> std::borrow::Cow<'static, [zenui_style::StyleDeclaration]> {
    let class_styles = state.element_class_styles(element);
    let inline_styles = state.element_inline_styles(element);
    if inline_styles.is_empty() {
        return std::borrow::Cow::Borrowed(class_styles);
    }
    let table = state.element_binding_table(element);
    let mut styles = class_styles.to_vec();
    styles.extend(inline_styles.iter().filter_map(|style| {
        let value = table.and_then(|table| table.inline_style(style.binding))?;
        Some(zenui_style::StyleDeclaration::inline(style.property, value))
    }));
    std::borrow::Cow::Owned(styles)
}

fn snapshot_attrs(state: &State, element: usize) -> Vec<SnapshotAttr> {
    let table = state.element_binding_table(element);
    let mut attrs: Vec<SnapshotAttr> = state
        .element_attrs(element)
        .iter()
        .filter_map(|attr| {
            let table = table?;
            if table.is_text(attr.binding) {
                table.text_current(attr.binding).map(|text| SnapshotAttr {
                    name: attr.name,
                    value: SnapshotValue::Text(text.to_owned()),
                })
            } else if table.is_bool(attr.binding) {
                table.bool_current(attr.binding).map(|value| SnapshotAttr {
                    name: attr.name,
                    value: SnapshotValue::Bool(value),
                })
            } else {
                None
            }
        })
        .collect();
    // 无 `checked` 绑定的 checkbox 由本地编辑状态决定呈现；有绑定时两者在已提交帧一致。
    if let LocalState::Checkbox { checked } = state.element_local(element) {
        match attrs.iter_mut().find(|attr| attr.name == "checked") {
            Some(attr) => attr.value = SnapshotValue::Bool(*checked),
            None => attrs.push(SnapshotAttr {
                name: "checked",
                value: SnapshotValue::Bool(*checked),
            }),
        }
    }
    // 文本输入无条件发布编辑器文本：没有 `value` 绑定的输入同样要呈现
    // 已提交的本地编辑，Scene 与 UIA 都读取这个属性。
    if let LocalState::TextInput(editor) = state.element_local(element) {
        match attrs.iter_mut().find(|attr| attr.name == "value") {
            Some(attr) => attr.value = SnapshotValue::Text(editor.value.clone()),
            None => attrs.push(SnapshotAttr {
                name: "value",
                value: SnapshotValue::Text(editor.value.clone()),
            }),
        }
    }
    attrs
}

fn collect_texts(state: &State, nodes: &[MountedNode], texts: &mut Vec<String>) {
    for node in nodes {
        match node {
            MountedNode::Text(payload) => texts.push(state.text_value(*payload)),
            MountedNode::Element(id) => collect_texts(state, &state.elements[*id].children, texts),
            MountedNode::Component(id) => {
                collect_texts(state, &state.components[*id].children, texts);
            }
            MountedNode::Show(payload) => {
                let show = state.nodes.show(*payload);
                if let Some(branch) = &show.active {
                    collect_texts(state, &branch.children, texts);
                }
            }
            MountedNode::For(payload) => {
                let for_node = state.nodes.for_node(*payload);
                for key in &for_node.order {
                    if let Some(item) = for_node.items.get(key) {
                        collect_texts(state, &item.children, texts);
                    }
                }
            }
        }
    }
}

fn collect_items(state: &State, nodes: &[MountedNode], items: &mut Vec<ItemInfo>) {
    for node in nodes {
        match node {
            MountedNode::Text(_) => {}
            MountedNode::Element(id) => {
                collect_items(state, &state.elements[*id].children, items);
            }
            MountedNode::Component(id) => {
                collect_items(state, &state.components[*id].children, items);
            }
            MountedNode::Show(payload) => {
                let show = state.nodes.show(*payload);
                if let Some(branch) = &show.active {
                    collect_items(state, &branch.children, items);
                }
            }
            MountedNode::For(payload) => {
                let for_node = state.nodes.for_node(*payload);
                for id in &for_node.order {
                    if let Some(item) = for_node.items.get(id) {
                        items.push(ItemInfo {
                            store: for_node.store,
                            row: *id,
                            instance: item.instance,
                            owner: item.owner,
                        });
                        collect_items(state, &item.children, items);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod history_tests {
    #![allow(unused_braces)]

    use super::*;
    use crate::{component, memo, signal, view};

    #[component]
    fn Toggle() -> MountResult<MountPlan> {
        let visible = signal(true);
        let draft = signal(String::from("abcd"));
        let shown = memo(move || visible.get());

        view! {
            <view>
                <Show when={shown}>
                    <text-input
                        aria:label="toggle"
                        value={draft}
                        on:input={move |value: String| draft.set(value)}
                    />
                </Show>
                <button aria:label="hide-toggle" on:click={move || visible.set(false)}>"Hide"</button>
            </view>
        }
    }

    #[test]
    fn unmounting_clears_the_history_snapshot_text() {
        let mut app = Runtime::new();
        app.mount(|| view! { <Toggle /> }).expect("mount");
        let input = app
            .presentation()
            .expect("snapshot")
            .find_label("toggle")
            .expect("the input")
            .id();
        app.set_caret_node(input, 4).expect("caret");
        app.insert_text_node(input, "secret").expect("edit");

        app.click_label("hide-toggle").expect("unmount the input");

        let state = app.state.borrow();
        let slot = state
            .elements
            .iter()
            .position(|element| element.id == input)
            .expect("the retired element keeps its identity tombstone");
        let element = &state.elements[slot];
        assert_eq!(element.id, input, "the dead slot keeps the stale NodeId");
        assert!(
            element.children.is_empty() && state.element_aux_opt(slot).is_none(),
            "the dead slot releases its children and auxiliary payload"
        );
        assert!(
            state.nodes.get(input.node()).is_err(),
            "the arena node rejects the stale identity"
        );
        assert!(
            state.free_elements.contains(&slot),
            "the dead slot is available for reuse"
        );
    }

    #[test]
    fn replacing_the_value_dispatches_one_input_and_records_one_undo_entry() {
        use std::cell::{Cell, RefCell};
        use std::rc::Rc;

        let calls = Rc::new(Cell::new(0));
        let seen = Rc::new(RefCell::new(Vec::new()));
        let input_calls = Rc::clone(&calls);
        let input_seen = Rc::clone(&seen);
        let mut app = Runtime::new();
        app.mount(move || {
            let draft = signal(String::from("old"));
            view! {
                <text-input
                    aria:label="field"
                    value={draft}
                    on:input={move |value: String| {
                        input_calls.set(input_calls.get() + 1);
                        input_seen.borrow_mut().push(value.clone());
                        draft.set(value);
                    }}
                />
            }
        })
        .expect("mount");

        let input = app
            .presentation()
            .expect("snapshot")
            .find_label("field")
            .expect("the input")
            .id();
        app.replace_text_node(input, "new").expect("replace");
        assert_eq!(calls.get(), 1);
        assert_eq!(seen.borrow().as_slice(), ["new"]);
        let edited = app.presentation().expect("snapshot");
        let field = edited.find_label("field").expect("the input");
        assert_eq!(field.text_value(), Some("new"));
        assert_eq!(field.edit().expect("edit state").caret(), 3);

        app.undo_node(input).expect("undo");
        assert_eq!(calls.get(), 2);
        assert_eq!(seen.borrow().as_slice(), ["new", "old"]);
        app.redo_node(input).expect("redo");
        assert_eq!(calls.get(), 3);
        assert_eq!(seen.borrow().as_slice(), ["new", "old", "new"]);
    }
}

#[cfg(test)]
mod lineage_tests {
    #![allow(unused_braces)]

    use super::*;
    use crate::prelude::*;
    use crate::{component, memo, signal, view};

    fn text_of(app: &Runtime, label: &str) -> String {
        app.presentation()
            .expect("snapshot")
            .find_label(label)
            .expect("the input")
            .text_value()
            .unwrap_or_default()
            .to_owned()
    }

    fn input_id(app: &Runtime, label: &str) -> NodeId {
        app.presentation()
            .expect("snapshot")
            .find_label(label)
            .expect("the input")
            .id()
    }

    fn trace(app: &Runtime) -> Vec<TextTrace> {
        app.state.borrow().text_trace.iter().copied().collect()
    }

    /// 处理器不写 `value` 绑定：写入推迟到之后的按钮命令。
    #[component]
    fn Deferred() -> MountResult<MountPlan> {
        let draft = signal(String::from("a"));
        let first = signal(String::new());
        let second = signal(String::new());
        let calls = signal(0u32);

        view! {
            <view>
                <text-input
                    aria:label="deferred"
                    value={draft}
                    on:input={move |value: String| {
                        let count = calls.get();
                        calls.set(count + 1);
                        if count == 0 {
                            first.set(value);
                        } else {
                            second.set(value);
                        }
                    }}
                />
                <button aria:label="first" on:click={move || draft.set(first.get())}>
                    "Deliver first"
                </button>
                <button aria:label="second" on:click={move || draft.set(second.get())}>
                    "Deliver second"
                </button>
            </view>
        }
    }

    #[test]
    fn a_late_settlement_of_an_older_edit_is_ignored() {
        let mut app = Runtime::new();
        app.mount(|| view! { <Deferred /> }).expect("mount");
        let input = input_id(&app, "deferred");

        app.set_caret_node(input, 1).expect("caret");
        app.insert_text_node(input, "b").expect("first edit");
        // 移动 caret 结束连续输入 run，让两次编辑各有一个撤销步。
        app.set_caret_node(input, 2).expect("caret");
        app.insert_text_node(input, "c").expect("second edit");
        assert_eq!(text_of(&app, "deferred"), "abc");

        app.click_label("first")
            .expect("deliver the first edit's value");
        assert_eq!(
            text_of(&app, "deferred"),
            "abc",
            "the stale settlement must not roll the editor back"
        );

        app.click_label("second")
            .expect("deliver the second edit's value");
        assert_eq!(text_of(&app, "deferred"), "abc");

        let events = trace(&app);
        let origin = match events[0] {
            TextTrace::Remount { origin } => origin,
            other => panic!("the first event is the mount: {other:?}"),
        };
        assert_eq!(
            events,
            [
                TextTrace::Remount { origin },
                TextTrace::LocalEdit {
                    origin,
                    revision: 1,
                },
                TextTrace::LocalEdit {
                    origin,
                    revision: 2,
                },
                TextTrace::StaleSettlement {
                    origin,
                    current: 2,
                    stale: 1,
                },
                TextTrace::Settlement {
                    origin,
                    revision: 2,
                    normalized: false,
                },
            ],
            "each delivery is classified once, in revision order"
        );

        app.undo_node(input)
            .expect("the stale settlement kept the newest history");
        assert_eq!(text_of(&app, "deferred"), "ab");
    }

    /// 处理器把值截断到两个字符：归一化后的提交值仍是这次编辑的结算。
    #[component]
    fn Capped() -> MountResult<MountPlan> {
        let draft = signal(String::from("abc"));

        view! {
            <text-input
                aria:label="cap"
                value={draft}
                on:input={move |value: String| draft.set(value.chars().take(2).collect())}
            />
        }
    }

    #[test]
    fn a_normalizing_handler_settles_with_the_committed_value() {
        let mut app = Runtime::new();
        app.mount(|| view! { <Capped /> }).expect("mount");
        let input = input_id(&app, "cap");

        app.set_caret_node(input, 3).expect("caret");
        app.insert_text_node(input, "Z").expect("edit");

        let snapshot = app.presentation().expect("snapshot");
        let field = snapshot.find_label("cap").expect("the input");
        assert_eq!(field.text_value(), Some("ab"));
        assert_eq!(
            field.edit().expect("edit").caret(),
            2,
            "the caret is clamped to the committed value"
        );

        let events = trace(&app);
        let origin = match events[0] {
            TextTrace::Remount { origin } => origin,
            other => panic!("the first event is the mount: {other:?}"),
        };
        assert_eq!(
            events.last(),
            Some(&TextTrace::Settlement {
                origin,
                revision: 1,
                normalized: true,
            }),
            "the truncated value is the edit's settlement"
        );
    }

    /// 处理器把一位上限写回编辑前的值：相等写入仍表示应用处理了这次编辑。
    #[component]
    fn CappedAtOne() -> MountResult<MountPlan> {
        let draft = signal(String::from("a"));

        view! {
            <text-input
                aria:label="same"
                value={draft}
                on:input={move |value: String| draft.set(value.chars().take(1).collect())}
            />
        }
    }

    #[test]
    fn a_handler_that_writes_the_old_value_settles_the_edit() {
        let mut app = Runtime::new();
        app.mount(|| view! { <CappedAtOne /> }).expect("mount");
        let input = input_id(&app, "same");

        app.set_caret_node(input, 1).expect("caret");
        app.insert_text_node(input, "b").expect("edit");
        assert_eq!(
            text_of(&app, "same"),
            "a",
            "a write of the old value still settles the edit"
        );

        let events = trace(&app);
        let origin = match events[0] {
            TextTrace::Remount { origin } => origin,
            other => panic!("the first event is the mount: {other:?}"),
        };
        assert_eq!(
            events.last(),
            Some(&TextTrace::Settlement {
                origin,
                revision: 1,
                normalized: true,
            })
        );

        let recorded = events.len();
        app.undo_node(input)
            .expect("an edit with unchanged committed text records nothing");
        assert_eq!(trace(&app).len(), recorded, "undo dispatched no edit");
    }

    /// Store 字段与 Signal 一样：处理器写回旧值仍表示应用处理了这次编辑。
    #[component]
    fn StoreCappedAtOne() -> MountResult<MountPlan> {
        let store = Store::new();
        let rows = memo(move || store.rows(Filter::All));

        view! {
            <view>
                <button
                    aria:label="seed"
                    on:click={move || -> Result<(), WriteError> {
                        Transaction::new().write(store.insert("a")).finish()
                    }}
                >"seed"</button>
                <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                    {move |row: RowView<TodoRow>| {
                        let id = row.key();
                        view! {
                            <text-input
                                aria:label="store-same"
                                value={store.title(id)}
                                on:input={move |value: String| {
                                    let capped = value.chars().take(1).collect::<String>();
                                    let _ = Transaction::new()
                                        .write(store.set_title(id, capped))
                                        .finish();
                                }}
                            />
                        }
                    }}
                </For>
            </view>
        }
    }

    #[test]
    fn a_store_handler_that_writes_the_old_value_settles_the_edit() {
        let mut app = Runtime::new();
        app.mount(|| view! { <StoreCappedAtOne /> }).expect("mount");
        app.click_label("seed").expect("seed the row");
        let input = app
            .presentation()
            .expect("snapshot")
            .find_label("store-same")
            .expect("the input")
            .id();

        app.set_caret_node(input, 1).expect("caret");
        app.insert_text_node(input, "b").expect("edit");
        assert_eq!(
            text_of(&app, "store-same"),
            "a",
            "a store write of the old value still settles the edit"
        );

        let events = trace(&app);
        assert!(
            matches!(
                events.last(),
                Some(TextTrace::Settlement {
                    revision: 1,
                    normalized: true,
                    ..
                })
            ),
            "unexpected: {:?}",
            events.last()
        );
    }

    #[component]
    fn Toggle() -> MountResult<MountPlan> {
        let visible = signal(true);
        let draft = signal(String::from("abcd"));
        let shown = memo(move || visible.get());

        view! {
            <view>
                <Show when={shown}>
                    <text-input
                        aria:label="toggle"
                        value={draft}
                        on:input={move |value: String| draft.set(value)}
                    />
                </Show>
                <button aria:label="hide-toggle" on:click={move || visible.set(false)}>
                    "Hide"
                </button>
                <button aria:label="show-toggle" on:click={move || visible.set(true)}>
                    "Show"
                </button>
            </view>
        }
    }

    #[test]
    fn a_same_key_remount_starts_a_new_origin_and_revision() {
        let mut app = Runtime::new();
        app.mount(|| view! { <Toggle /> }).expect("mount");
        let first = input_id(&app, "toggle");
        app.set_caret_node(first, 4).expect("caret");
        app.insert_text_node(first, "X").expect("edit");

        app.click_label("hide-toggle").expect("hide the input");
        assert_eq!(app.node_status(first), NodeStatus::Stale);
        app.click_label("show-toggle")
            .expect("show the input again");
        let second = input_id(&app, "toggle");
        assert_ne!(first, second, "a remount is a new node identity");
        let before_undo = trace(&app).len();
        app.undo_node(second)
            .expect("the remount starts with an empty history");
        assert_eq!(trace(&app).len(), before_undo, "undo dispatched no edit");
        app.set_caret_node(second, 0).expect("caret");
        app.insert_text_node(second, "Y").expect("edit the remount");
        assert_eq!(
            app.insert_text_node(first, "Z"),
            Err(DispatchError::StaleNode(first)),
            "a delivery to the old mount is rejected"
        );
        assert_eq!(app.undo_node(first), Err(DispatchError::StaleNode(first)));

        let events = trace(&app);
        let origins: Vec<u64> = events
            .iter()
            .filter_map(|event| match event {
                TextTrace::Remount { origin } => Some(*origin),
                _ => None,
            })
            .collect();
        assert_eq!(origins.len(), 2, "each mount records its origin");
        assert_ne!(origins[0], origins[1], "a remount gets a fresh origin");
        assert!(
            events.contains(&TextTrace::LocalEdit {
                origin: origins[0],
                revision: 1,
            }),
            "the first mount starts at revision one"
        );
        assert!(
            events.contains(&TextTrace::LocalEdit {
                origin: origins[1],
                revision: 1,
            }),
            "the remount restarts revisions"
        );
        assert!(
            events.contains(&TextTrace::Settlement {
                origin: origins[1],
                revision: 1,
                normalized: false,
            }),
            "the remounted input settles its own edit"
        );
    }

    /// 最新编辑先结算后，旧 revision 的晚到值不能被当成新的当前结算。
    #[test]
    fn a_settled_edit_keeps_older_late_values_stale() {
        let mut app = Runtime::new();
        app.mount(|| view! { <Deferred /> }).expect("mount");
        let input = input_id(&app, "deferred");

        app.set_caret_node(input, 1).expect("caret");
        app.insert_text_node(input, "b").expect("first edit");
        app.set_caret_node(input, 2).expect("caret");
        app.insert_text_node(input, "c").expect("second edit");

        app.click_label("second")
            .expect("deliver the newest edit's value");
        assert_eq!(text_of(&app, "deferred"), "abc");
        app.click_label("first")
            .expect("deliver the older edit's value");
        assert_eq!(
            text_of(&app, "deferred"),
            "abc",
            "a settled revision must stay stale"
        );

        let events = trace(&app);
        let origin = match events[0] {
            TextTrace::Remount { origin } => origin,
            other => panic!("the first event is the mount: {other:?}"),
        };
        assert_eq!(
            events.last(),
            Some(&TextTrace::StaleSettlement {
                origin,
                current: 2,
                stale: 1,
            })
        );

        app.undo_node(input)
            .expect("the stale delivery kept the history");
        assert_eq!(text_of(&app, "deferred"), "ab");
    }

    /// Memo 值绑定读取 draft 与 cap；处理器只把 cap 写成相同值，推迟 draft。
    #[component]
    fn DeferredMemo() -> MountResult<MountPlan> {
        let draft = signal(String::from("a"));
        let cap = signal(10u32);
        let shown = memo(move || {
            draft
                .get()
                .chars()
                .take(cap.get() as usize)
                .collect::<String>()
        });

        view! {
            <text-input
                aria:label="deferred-memo"
                value={shown}
                on:input={move |_value: String| cap.set(cap.get())}
            />
        }
    }

    #[test]
    fn a_deferred_memo_write_does_not_roll_back_the_edit() {
        let mut app = Runtime::new();
        app.mount(|| view! { <DeferredMemo /> }).expect("mount");
        let input = input_id(&app, "deferred-memo");

        app.set_caret_node(input, 1).expect("caret");
        app.insert_text_node(input, "b").expect("edit");
        assert_eq!(
            text_of(&app, "deferred-memo"),
            "ab",
            "a written memo dependency is not the value write"
        );

        let events = trace(&app);
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, TextTrace::Settlement { .. })),
            "an equal dependency write must not settle the edit"
        );
    }

    /// 闭包降级的隐式 memo `value`；处理器把旧值相等地写回依赖。
    #[component]
    fn ImplicitMemoEqualWrite() -> MountResult<MountPlan> {
        let draft = signal(String::from("a"));
        view! {
            <text-input
                aria:label="implicit-memo-equal"
                value={move || draft.get()}
                on:input={move |_value: String| draft.set(draft.get())}
            />
        }
    }

    #[test]
    fn an_equal_write_cannot_settle_an_implicit_memo_editor() {
        let mut app = Runtime::new();
        app.mount(|| view! { <ImplicitMemoEqualWrite /> })
            .expect("mount");
        let diagnostics = app.take_diagnostics();
        assert!(
            matches!(
                diagnostics.as_slice(),
                [RuntimeDiagnostic::MemoValueBinding { .. }]
            ),
            "the implicit memo binding is diagnosed: {diagnostics:?}"
        );

        let input = input_id(&app, "implicit-memo-equal");
        app.set_caret_node(input, 1).expect("caret");
        app.insert_text_node(input, "b").expect("edit");
        assert_eq!(text_of(&app, "implicit-memo-equal"), "ab");

        let events = trace(&app);
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, TextTrace::Settlement { .. })),
            "an equal write must not settle an implicit memo editor: {events:?}"
        );
    }

    /// Memo 绑定的计算值随处理器写入变化时仍按结算处理。
    #[component]
    fn MemoIdentity() -> MountResult<MountPlan> {
        let draft = signal(String::from("a"));
        let shown = memo(move || draft.get());

        view! {
            <text-input
                aria:label="memo-identity"
                value={shown}
                on:input={move |value: String| draft.set(value)}
            />
        }
    }

    #[test]
    fn a_memo_value_binding_settles_a_changed_value() {
        let mut app = Runtime::new();
        app.mount(|| view! { <MemoIdentity /> }).expect("mount");
        let input = input_id(&app, "memo-identity");

        app.set_caret_node(input, 1).expect("caret");
        app.insert_text_node(input, "b").expect("edit");
        assert_eq!(text_of(&app, "memo-identity"), "ab");

        let events = trace(&app);
        let origin = match events[0] {
            TextTrace::Remount { origin } => origin,
            other => panic!("the first event is the mount: {other:?}"),
        };
        assert_eq!(
            events.last(),
            Some(&TextTrace::Settlement {
                origin,
                revision: 1,
                normalized: false,
            })
        );
    }

    #[component]
    fn Resettable(calls: Rc<Cell<u32>>) -> MountResult<MountPlan> {
        let draft = signal(String::from("abcd"));

        view! {
            <view>
                <text-input
                    aria:label="reset"
                    value={draft}
                    on:input={move |value: String| {
                        calls.set(calls.get() + 1);
                        draft.set(value);
                    }}
                />
                <button
                    aria:label="external"
                    on:click={move || draft.set(String::from("remote"))}
                >
                    "External"
                </button>
            </view>
        }
    }

    #[test]
    fn an_external_reset_during_composition_traces_the_cancellation() {
        let calls = Rc::new(Cell::new(0));
        let mut app = Runtime::new();
        app.mount({
            let calls = calls.clone();
            move || view! { <Resettable calls={calls} /> }
        })
        .expect("mount");
        let input = input_id(&app, "reset");

        app.set_selection_node(input, 1, 3).expect("selection");
        app.compose_start_node(input).expect("start composing");
        app.compose_update_node(input, "ni").expect("preedit");
        assert_eq!(
            app.presentation()
                .expect("snapshot")
                .find_label("reset")
                .expect("the input")
                .edit()
                .expect("edit")
                .preedit(),
            Some("ni")
        );

        app.click_label("external")
            .expect("replace the value from outside");
        let snapshot = app.presentation().expect("snapshot");
        let field = snapshot.find_label("reset").expect("the input");
        assert_eq!(field.text_value(), Some("remote"));
        let edit = field.edit().expect("edit");
        assert_eq!((edit.caret(), edit.anchor()), (6, 6));
        assert_eq!(edit.selection(), None);
        assert_eq!(edit.preedit(), None);
        assert_eq!(edit.composition(), None);
        assert_eq!(calls.get(), 0, "the cancellation dispatches no on:input");

        let events = trace(&app);
        let origin = match events[0] {
            TextTrace::Remount { origin } => origin,
            other => panic!("the first event is the mount: {other:?}"),
        };
        assert_eq!(
            events.last(),
            Some(&TextTrace::CompositionCancelledByReset {
                origin,
                revision: 0,
            })
        );
    }
}

#[cfg(test)]
mod recycling_tests {
    #![allow(unused_braces)]

    use super::*;
    use crate::prelude::*;

    /// 一行一个组件、一个元素与一个 click handler：覆盖元素、组件与事件槽位。
    #[component]
    fn RecycledRow(id: TodoId, store: Store) -> MountResult<MountPlan> {
        let title = store.title(id).read_once()?;
        let label = format!("Row {title}");
        view! {
            <view style:height={once(px(20.0))}>
                <button aria:label={once(label)} on:click={move || {}}>"row"</button>
            </view>
        }
    }

    #[component]
    fn RecycledList(store: Store) -> MountResult<MountPlan> {
        let rows = memo(move || store.rows(Filter::All));
        let seed = move || {
            let mut transaction = Transaction::new();
            for index in 0..200 {
                transaction = transaction.write(store.insert(format!("r{index}")));
            }
            transaction.finish().expect("seed the rows");
        };
        view! {
            <view role="main">
                <button aria:label="Seed" on:click={move || seed()}>"Seed"</button>
                <view class="gap-0">
                    <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                        {move |row: RowView<TodoRow>| view! {
                            <RecycledRow id={row.key()} store={store} />
                        }}
                    </For>
                </view>
            </view>
        }
    }

    fn fixture() -> (Runtime, WindowCtx, u64) {
        let mut app = Runtime::new();
        let store = app.setup(Store::new).expect("application setup");
        app.declare_windows(move |catalog| {
            catalog.window(
                WindowSpec::new("main").primary().sized(900, 700),
                move |_| view! { <RecycledList store={store} /> },
            )
        })
        .expect("declare the window");
        let window = app.show("main").expect("show the window");
        app.click_label("Seed").expect("seed the rows");
        let band = app.presentation_of(window).expect("snapshot").row_bands()[0].key();
        (app, window, band)
    }

    /// 当前所有挂载存储的长度；槽位复用时这些长度不随挂载次数增长。
    fn store_lengths(app: &Runtime) -> (usize, usize, usize, usize) {
        let state = app.state.borrow();
        (
            state.elements.len(),
            state.components.len(),
            state.events.len(),
            state.owners.len(),
        )
    }

    #[test]
    fn windowed_remounts_recycle_slots_and_keep_stale_ids() {
        let (mut app, window, band) = fixture();
        let baseline = store_lengths(&app);
        let first = app
            .presentation_of(window)
            .expect("snapshot")
            .find_label("Row r0")
            .expect("row zero")
            .id();

        // 两个窗口尺寸来回切换：挂载与卸载交错，槽位只应稳定在第一个
        // 生命周期内的峰值，而不是随切换次数增长。
        for _ in 0..40 {
            let report = app
                .set_row_window(window, band, 40, 10)
                .expect("shrink the row window");
            assert!(
                report.is_ok(),
                "a clean window tick reports no tree failure: {:?}",
                report.errors()
            );
            assert!(report.changed());
            let report = app
                .set_row_window(window, band, 0, 32)
                .expect("restore the row window");
            assert!(
                report.is_ok(),
                "a clean window tick reports no tree failure: {:?}",
                report.errors()
            );
            assert!(report.changed());
        }
        let steady = store_lengths(&app);
        assert_eq!(
            app.node_status(first),
            NodeStatus::Stale,
            "the first row was unmounted and remounted with a new identity"
        );
        for _ in 0..40 {
            let report = app
                .set_row_window(window, band, 40, 10)
                .expect("shrink the row window");
            assert!(
                report.is_ok(),
                "a clean window tick reports no tree failure: {:?}",
                report.errors()
            );
            assert!(report.changed());
            let report = app
                .set_row_window(window, band, 0, 32)
                .expect("restore the row window");
            assert!(
                report.is_ok(),
                "a clean window tick reports no tree failure: {:?}",
                report.errors()
            );
            assert!(report.changed());
        }
        assert_eq!(
            store_lengths(&app),
            steady,
            "repeated remounts reuse the same slots"
        );
        assert!(
            steady.0 <= baseline.0 + 32
                && steady.1 <= baseline.1 + 16
                && steady.2 <= baseline.2 + 16
                && steady.3 <= baseline.3 + 16,
            "the steady state stays near the live window: baseline {baseline:?}, steady {steady:?}"
        );
    }
}

#[cfg(test)]
mod arena_tests {
    #![allow(unused_braces)]

    use super::*;
    use crate::node::NodeError;
    use crate::prelude::*;

    /// 覆盖 For 行：每个行组件拥有元素与文本节点。
    #[component]
    fn ArenaRow(id: TodoId, store: Store) -> MountResult<MountPlan> {
        let title = store.title(id).read_once()?;
        let label = format!("Row {title}");
        view! {
            <view>
                <text>{once(label)}</text>
            </view>
        }
    }

    /// 覆盖 Show 的活动分支与卸载后的分支释放。
    #[component]
    fn ArenaShow() -> MountResult<MountPlan> {
        let visible = signal(true);
        let shown = memo(move || visible.get());
        view! {
            <view>
                <Show when={shown}>
                    <view aria:label="branch"><text>"shown"</text></view>
                </Show>
                <button
                    aria:label="toggle-show"
                    on:click={move || visible.set(!visible.get())}
                >"toggle"</button>
            </view>
        }
    }

    /// 覆盖元素、文本、组件、Show 与 For 五种节点。
    #[component]
    fn ArenaList(store: Store) -> MountResult<MountPlan> {
        let rows = memo(move || store.rows(Filter::All));
        let seed = move || {
            let mut transaction = Transaction::new();
            for index in 0..2 {
                transaction = transaction.write(store.insert(format!("r{index}")));
            }
            transaction.finish().expect("seed the rows");
        };
        view! {
            <view role="main">
                <button aria:label="Seed" on:click={move || seed()}>"Seed"</button>
                <text>"plain"</text>
                <ArenaShow />
                <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                    {move |row: RowView<TodoRow>| view! {
                        <ArenaRow id={row.key()} store={store} />
                    }}
                </For>
            </view>
        }
    }

    fn fixture() -> (Runtime, WindowCtx) {
        let mut app = Runtime::new();
        let store = app.setup(Store::new).expect("application setup");
        app.declare_windows(move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                view! { <ArenaList store={store} /> }
            })
        })
        .expect("declare the window");
        let window = app.show("main").expect("show the window");
        app.click_label("Seed").expect("seed the rows");
        (app, window)
    }

    /// 当前由 owner 回收的 arena 节点；覆盖文本与结构节点的登记路径。
    fn owned_nodes(state: &State) -> Vec<(NodeRef, NodeKindTag)> {
        let mut nodes = Vec::new();
        for record in state.owners.values() {
            for resource in &record.resources {
                if let Resource::Node(node) = resource
                    && let Ok(slot) = state.nodes.get(*node)
                {
                    nodes.push((*node, slot.kind.expect("listed nodes are live")));
                }
            }
        }
        nodes
    }

    fn count_kind(nodes: &[(NodeRef, NodeKindTag)], kind: NodeKindTag) -> usize {
        nodes.iter().filter(|(_, actual)| *actual == kind).count()
    }

    #[test]
    fn every_mounted_kind_is_reachable_through_the_node_arena() {
        let (app, window) = fixture();
        let state = app.state.borrow();
        let tree = state.arena_trees[&TreeSlot::Window(window.key)];
        let nodes = owned_nodes(&state);

        assert!(count_kind(&nodes, NodeKindTag::Element) >= 5);
        let texts = count_kind(&nodes, NodeKindTag::Text);
        assert!(texts >= 3);
        assert!(count_kind(&nodes, NodeKindTag::Component) >= 3);
        assert_eq!(count_kind(&nodes, NodeKindTag::Show), 1);
        assert_eq!(count_kind(&nodes, NodeKindTag::For), 1);
        assert_eq!(
            state.nodes.texts.live(),
            texts,
            "every text node owns one text payload"
        );
        assert_eq!(state.nodes.shows.live(), 1);
        assert_eq!(state.nodes.forces.live(), 1);

        let mut roots = 0;
        let mut elements = 0;
        for (node, kind) in &nodes {
            let slot = state.nodes.get(*node).expect("listed nodes are live");
            assert_eq!(
                slot.tree, tree,
                "every mounted node belongs to the window tree"
            );
            match slot.parent {
                Some(parent) => {
                    assert!(
                        state.nodes.get(parent).is_ok(),
                        "the parent link never dangles"
                    );
                }
                None => roots += 1,
            }
            match kind {
                NodeKindTag::Element => {
                    elements += 1;
                    let payload = slot.payload as usize;
                    let element = state
                        .elements
                        .get(payload)
                        .expect("the element payload index is live");
                    assert_eq!(
                        element.id.node(),
                        *node,
                        "the element resolves back to its node identity"
                    );
                    assert_eq!(
                        state.tree_for_element(payload),
                        Some(TreeSlot::Window(window.key))
                    );
                    let aux = state.element_aux(payload);
                    for handle in [
                        aux.attrs.raw(),
                        aux.class_styles.raw(),
                        aux.inline_styles.raw(),
                        aux.events.raw(),
                        aux.edit.raw(),
                        aux.bindings.raw(),
                        aux.semantics.raw(),
                    ] {
                        assert_ne!(handle, u32::MAX, "every element owns auxiliary handles");
                    }
                }
                NodeKindTag::Component => {
                    let payload = slot.payload as usize;
                    assert!(
                        state.components.get(payload).is_some(),
                        "the component payload index is live"
                    );
                }
                NodeKindTag::Text | NodeKindTag::Show | NodeKindTag::For => {}
            }
        }
        assert_eq!(roots, 1, "only the window root has no parent");
        assert_eq!(
            state.nodes.aux_live(),
            elements * 7,
            "one auxiliary handle set per live element"
        );
    }

    #[test]
    fn hiding_a_show_branch_releases_nodes_and_aux_handles() {
        let (mut app, _window) = fixture();
        let branch = app
            .presentation()
            .expect("snapshot")
            .find_label("branch")
            .expect("the active branch")
            .id();
        assert_eq!(
            branch.presentation_key().raw(),
            branch.node().raw(),
            "NodeId and PresentationKey share one encoding"
        );

        let before = {
            let state = app.state.borrow();
            (state.nodes.live(), state.nodes.storage_len())
        };
        let (aux_before, texts_before, shows_before, forces_before) = {
            let state = app.state.borrow();
            (
                state.nodes.aux_live(),
                state.nodes.texts.live(),
                state.nodes.shows.live(),
                state.nodes.forces.live(),
            )
        };
        assert_eq!(aux_before % 7, 0);

        app.click_label("toggle-show").expect("hide the branch");
        assert!(!app.texts().iter().any(|text| text == "shown"));
        assert_eq!(
            app.node_status(branch),
            NodeStatus::Stale,
            "the hide retires the old element identity"
        );
        {
            let state = app.state.borrow();
            assert_eq!(
                state.nodes.live(),
                before.0 - 3,
                "the branch view, its text element and raw text node were released"
            );
            assert_eq!(
                state.nodes.storage_len(),
                before.1,
                "release keeps slots for reuse"
            );
            assert_eq!(
                state.nodes.aux_live(),
                aux_before - 14,
                "both retired elements return their auxiliary handles"
            );
            assert_eq!(
                state.nodes.texts.live(),
                texts_before - 1,
                "the branch text payload is released"
            );
            assert_eq!(state.nodes.shows.live(), shows_before);
            assert_eq!(state.nodes.forces.live(), forces_before);
            assert!(
                matches!(
                    state.nodes.get(branch.node()),
                    Err(NodeError::Vacant { .. } | NodeError::StaleGeneration { .. })
                ),
                "the arena rejects the retired identity"
            );
        }

        app.click_label("toggle-show")
            .expect("show the branch again");
        let fresh = app
            .presentation()
            .expect("snapshot")
            .find_label("branch")
            .expect("the remounted branch")
            .id();
        assert_ne!(fresh, branch, "a reused arena slot gets a new generation");
        assert_eq!(app.node_status(fresh), NodeStatus::Live);
        let state = app.state.borrow();
        assert_eq!(state.nodes.live(), before.0, "the live set is restored");
        assert_eq!(
            state.nodes.storage_len(),
            before.1,
            "the remount reuses arena slots"
        );
        assert_eq!(
            state.nodes.aux_live(),
            aux_before,
            "the remount reserves a fresh handle set"
        );
        assert_eq!(state.nodes.texts.live(), texts_before);
        assert_eq!(state.nodes.shows.live(), shows_before);
        assert_eq!(state.nodes.forces.live(), forces_before);
    }
}

#[cfg(test)]
mod binding_tests {
    #![allow(unused_braces)]

    use super::*;
    use crate::prelude::*;
    use crate::view::{attr, child, element, style_color, styled_element};

    #[test]
    fn a_completed_flush_drains_pending_changes() {
        #[component]
        fn PendingHost(probe: Rc<Cell<usize>>) -> MountResult<MountPlan> {
            let store = Store::new();
            let rows = memo(move || store.rows(Filter::All));

            view! {
                <view>
                    <button aria:label="commit" on:click={move || {
                        Transaction::new()
                            .write(store.insert("A"))
                            .finish()
                            .expect("seed the row");
                        // 处理器执行时 flush 尚未开始：累计器已经看到提交。
                        crate::context::with_state(|state| {
                            probe.set(state.pending.borrow().len());
                        });
                    }}>"Commit"</button>
                    <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                        {move |_row: RowView<TodoRow>| view! { <text>"row"</text> }}
                    </For>
                </view>
            }
        }

        let probe = Rc::new(Cell::new(0usize));
        let mut app = Runtime::new();
        app.mount({
            let probe = Rc::clone(&probe);
            move || view! { <PendingHost probe={probe} /> }
        })
        .expect("mount");
        let pending = Rc::clone(&app.state.borrow().pending);

        app.click_label("commit").expect("commit during the turn");
        assert_eq!(
            probe.get(),
            1,
            "the handler observes the commit before the flush"
        );
        assert!(
            pending.borrow().is_empty(),
            "the completed flush drains the consumed PendingChanges"
        );
    }

    #[component]
    fn PatchHost() -> MountResult<MountPlan> {
        let expanded = signal(false);
        let label = signal(String::from("a"));
        view! {
            <view>
                <Show when={expanded}><text>"shown"</text></Show>
                <text>{label}</text>
                <button
                    aria:label="go"
                    on:click={move || {
                        expanded.set(true);
                        label.set(String::from("b"));
                    }}
                >"go"</button>
            </view>
        }
    }

    #[test]
    fn a_turn_records_structure_patches_before_value_patches() {
        let mut app = Runtime::new();
        app.mount(|| view! { <PatchHost /> }).expect("mount");
        app.click_label("go").expect("toggle the frame");

        let mut state = app.state.borrow_mut();
        let patches = state.binding_patches.take();
        let show = patches
            .iter()
            .position(|patch| patch.part == BindingPart::ShowWhen)
            .expect("the Show trigger changed");
        let text = patches
            .iter()
            .position(|patch| patch.part == BindingPart::Text)
            .expect("the text changed");
        assert!(
            show < text,
            "structure patches precede value patches: {:?}",
            patches.iter().map(|patch| patch.part).collect::<Vec<_>>()
        );
    }

    #[component]
    fn TwoValueHost() -> MountResult<MountPlan> {
        let left = signal(String::from("left-0"));
        let right = signal(String::from("right-0"));
        view! {
            <view>
                <text aria:label="left">{left}</text>
                <text aria:label="right">{right}</text>
                <button
                    aria:label="both"
                    on:click={move || {
                        left.set(String::from("left-1"));
                        right.set(String::from("right-1"));
                    }}
                >"both"</button>
            </view>
        }
    }

    #[test]
    fn a_presentation_update_publishes_a_cumulative_delta_for_one_turn() {
        let mut app = Runtime::new();
        app.mount(|| view! { <TwoValueHost /> }).expect("mount");
        let report = app.refresh().expect("drain the mount report");
        assert!(
            report.is_ok(),
            "the mount drain reports no tree failure: {:?}",
            report.errors()
        );
        let first = app.presentation_update().expect("the first publication");
        assert!(
            first.delta().is_none(),
            "the first publication has no baseline and is a full root"
        );
        let from = first.snapshot().revision();
        assert_eq!(from, app.presentation_revision());

        app.click_label("both").expect("change both values");
        let update = app.presentation_update().expect("the changed publication");
        let delta = update.delta().expect("a cumulative delta");
        assert_eq!(delta.from_revision(), from);
        assert_eq!(delta.to_revision(), update.snapshot().revision());
        assert_ne!(delta.to_revision(), from, "the turn advanced the revision");
        for label in ["left", "right"] {
            let key = update.snapshot().find_label(label).expect("label").key();
            assert!(
                delta.changed().contains(&key),
                "{label} is part of the cumulative delta: {:?}",
                delta.changed()
            );
        }
    }

    #[component]
    fn SharedWindowText(shared: Signal<String>) -> MountResult<MountPlan> {
        view! {
            <view>
                <text aria:label="shared">{shared}</text>
                <button
                    aria:label="update"
                    on:click={move || shared.set(String::from("updated"))}
                >"Update"</button>
            </view>
        }
    }

    #[test]
    fn a_hidden_window_publishes_a_full_root_after_show() {
        let mut app = Runtime::new();
        let shared = app
            .setup(|| signal(String::from("initial")))
            .expect("application setup");
        app.declare_windows(move |catalog| {
            catalog.window(WindowSpec::new("a").primary(), move |_| {
                view! { <SharedWindowText shared={shared} /> }
            })?;
            catalog.window(WindowSpec::new("b"), move |_| {
                view! { <SharedWindowText shared={shared} /> }
            })?;
            Ok(())
        })
        .expect("declare the windows");

        app.show("a").expect("show a");
        let b = app.show("b").expect("show b");
        let first = app
            .presentation_update_of(b)
            .expect("the first b publication");
        assert!(first.delta().is_none());
        assert_eq!(
            first.snapshot().revision(),
            app.presentation_revision_of(b).expect("b revision")
        );

        app.hide(b).expect("hide b");
        assert!(matches!(
            app.presentation_update_of(b),
            Err(WindowError::Hidden)
        ));
        let hidden_revision = app
            .presentation_revision_of(b)
            .expect("the hidden tree revision");
        app.click_label("update")
            .expect("update the shared value from the visible window");
        assert!(
            app.presentation_revision_of(b).expect("revision") > hidden_revision,
            "the hidden tree flushes the shared write synchronously"
        );

        let restored = app.show("b").expect("show b again");
        let update = app
            .presentation_update_of(restored)
            .expect("the publication after show");
        assert!(
            update.delta().is_none(),
            "a shown window publishes a full root, not a guessed delta"
        );
        assert_eq!(
            update.snapshot().revision(),
            app.presentation_revision_of(restored).expect("revision")
        );
        assert_eq!(
            update.snapshot().find_label("shared").expect("text").text(),
            "updated",
            "the full root already contains the flush performed while hidden"
        );
    }

    #[component]
    fn RootShowHost() -> MountResult<MountPlan> {
        let show = signal(false);
        view! {
            <Show when={show}><text aria:label="first">"first"</text></Show>
            <text aria:label="second">"second"</text>
            <button
                aria:label="toggle"
                on:click={move || show.set(!show.get())}
            >"toggle"</button>
        }
    }

    #[test]
    fn a_root_list_change_publishes_a_full_root_instead_of_an_empty_delta() {
        let mut app = Runtime::new();
        app.mount(|| view! { <RootShowHost /> }).expect("mount");
        let first = app.presentation_update().expect("the first publication");
        assert!(first.delta().is_none());
        let before = first.snapshot().roots().len();

        app.click_label("toggle").expect("add a top-level root");
        let update = app.presentation_update().expect("the changed publication");
        assert!(
            update.delta().is_none(),
            "a top-level root list change has no keyed representation"
        );
        assert_eq!(update.snapshot().roots().len(), before + 1);
    }

    #[component]
    fn NestedToggleHost() -> MountResult<MountPlan> {
        let show = signal(true);
        view! {
            <view>
                <Show when={show}><text aria:label="detail">"detail"</text></Show>
                <button
                    aria:label="toggle"
                    on:click={move || show.set(!show.get())}
                >"toggle"</button>
            </view>
        }
    }

    #[test]
    fn a_nested_removal_publishes_removed_keys_and_flags() {
        let mut app = Runtime::new();
        app.mount(|| view! { <NestedToggleHost /> }).expect("mount");
        let first = app.presentation_update().expect("the first publication");
        assert!(first.delta().is_none());
        let root = first
            .snapshot()
            .roots()
            .first()
            .and_then(SnapshotNode::as_element)
            .expect("the root view");
        let root_key = root.key();
        assert_eq!(first.snapshot().roots().len(), 1, "the view stays the root");

        app.click_label("toggle").expect("remove the detail text");
        let update = app.presentation_update().expect("the changed publication");
        let delta = update.delta().expect("a cumulative delta");
        assert!(
            !delta.removed().is_empty(),
            "the removed element and its text node are listed"
        );
        assert_eq!(
            delta.removed_subtrees().len(),
            1,
            "the removed subtree has one root"
        );
        assert!(
            delta
                .removed_subtrees()
                .iter()
                .all(|key| delta.removed().contains(key)),
            "subtree roots are part of the removed set"
        );
        assert!(
            delta.changed().contains(&root_key),
            "the surviving parent is on the changed path"
        );
        assert_eq!(
            delta.layout_roots(),
            &[root_key],
            "the topmost dirty node is the surviving root view"
        );
    }

    #[test]
    fn a_focus_change_publishes_its_flag() {
        let mut app = Runtime::new();
        app.mount(|| view! { <NestedToggleHost /> }).expect("mount");
        let first = app.presentation_update().expect("the first publication");
        assert!(first.delta().is_none());
        let button = first
            .snapshot()
            .find_label("toggle")
            .expect("the toggle button")
            .id();

        app.focus_node(button).expect("focus the button");
        let update = app.presentation_update().expect("the changed publication");
        let delta = update.delta().expect("a delta");
        assert!(delta.focus_changed(), "the committed focus moved");
        assert_eq!(update.snapshot().focus(), Some(button));
    }

    #[test]
    fn an_appearance_change_publishes_its_flag() {
        let mut app = Runtime::new();
        app.mount(|| view! { <NestedToggleHost /> }).expect("mount");
        let first = app.presentation_update().expect("the first publication");
        assert!(first.delta().is_none());

        app.set_appearance(Appearance::Dark)
            .expect("switch the appearance");
        let update = app.presentation_update().expect("the changed publication");
        let delta = update.delta().expect("a delta");
        assert!(delta.appearance_changed());
        assert_eq!(update.snapshot().appearance(), Appearance::Dark);
    }

    #[test]
    fn a_row_window_change_publishes_row_band_and_node_changes() {
        let (mut app, window, bands) = two_band_fixture();
        let first = app
            .presentation_update_of(window)
            .expect("the first publication");
        assert!(first.delta().is_none());

        let report = app
            .set_row_window(window, bands[0], 4, 8)
            .expect("scroll the first band");
        assert!(
            report.is_ok(),
            "a clean scroll turn reports no tree failure: {:?}",
            report.errors()
        );
        let update = app
            .presentation_update_of(window)
            .expect("the changed publication");
        let delta = update.delta().expect("a delta");
        assert!(delta.row_bands_changed(), "the row band metadata changed");
        assert!(
            !delta.changed().is_empty()
                || !delta.inserted().is_empty()
                || !delta.removed().is_empty(),
            "entering and leaving rows are keyed"
        );
    }

    #[component]
    fn TwoTaskHost(window: WindowCtx) -> MountResult<MountPlan> {
        let left = signal(String::from("left-0"));
        let right = signal(String::from("right-0"));
        let scope = window.task_scope();
        view! {
            <view>
                <text aria:label="left">{left}</text>
                <text aria:label="right">{right}</text>
                <button
                    aria:label="spawn"
                    on:click={move || {
                        if let Ok(task) = scope.spawn(|_| String::from("left-1")) {
                            let _ = task.on_done(move |value| {
                                left.set(value);
                                Ok(())
                            });
                        }
                        if let Ok(task) = scope.spawn(|_| String::from("right-1")) {
                            let _ = task.on_done(move |value| {
                                right.set(value);
                                Ok(())
                            });
                        }
                    }}
                >"spawn"</button>
            </view>
        }
    }

    #[test]
    fn multiple_delivery_commits_publish_one_cumulative_delta() {
        let mut app = Runtime::new();
        app.declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |window| {
                view! { <TwoTaskHost window={window} /> }
            })
        })
        .expect("declare the window");
        let window = app.show("main").expect("show the window");
        let first = app
            .presentation_update_of(window)
            .expect("the first publication");
        assert!(first.delta().is_none());
        let from = first.snapshot().revision();

        app.click_label("spawn").expect("spawn both tasks");
        let before_settle = app.presentation_revision_of(window).expect("revision");
        app.settle_tasks().expect("deliver both results");
        let after_settle = app.presentation_revision_of(window).expect("revision");
        assert_eq!(
            after_settle,
            before_settle + 1,
            "one delivery batch flushes both commits once"
        );

        let update = app
            .presentation_update_of(window)
            .expect("the cumulative publication");
        let delta = update.delta().expect("a cumulative delta");
        assert_eq!(
            delta.from_revision(),
            from,
            "the delta starts at the last publication, not the last commit"
        );
        assert_eq!(delta.to_revision(), after_settle);
        for label in ["left", "right"] {
            let key = update.snapshot().find_label(label).expect("label").key();
            assert!(
                delta.changed().contains(&key),
                "both delivery commits are in the delta: {label}"
            );
        }
    }

    #[component]
    fn NestedShowHost() -> MountResult<MountPlan> {
        let outer = signal(true);
        let inner = signal(false);
        view! {
            <view>
                <Show when={outer}>
                    <Show when={inner}><text>"nested"</text></Show>
                    <button
                        aria:label="inner"
                        on:click={move || inner.set(!inner.get())}
                    >"toggle"</button>
                </Show>
                <button
                    aria:label="outer"
                    on:click={move || outer.set(!outer.get())}
                >"outer"</button>
            </view>
        }
    }

    #[test]
    fn a_nested_show_updates_while_the_outer_branch_stays_mounted() {
        let mut app = Runtime::new();
        app.mount(|| view! { <NestedShowHost /> }).expect("mount");
        assert!(app.texts().iter().all(|text| text != "nested"));

        app.click_label("inner").expect("show the nested branch");
        assert!(
            app.texts().iter().any(|text| text == "nested"),
            "the nested Show re-evaluates while the outer branch is unchanged"
        );
        app.click_label("inner").expect("hide the nested branch");
        assert!(app.texts().iter().all(|text| text != "nested"));
    }

    #[component]
    fn ForNestedShowHost() -> MountResult<MountPlan> {
        let store = Store::new();
        let rows = memo(move || store.rows(Filter::All));
        let inner = signal(false);
        view! {
            <view>
                <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                    Transaction::new().write(store.insert("row")).finish()?;
                    Ok(())
                }}>"seed"</button>
                <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                    {move |_row: RowView<TodoRow>| view! {
                        <view>
                            <Show when={inner}><text>"row-inner"</text></Show>
                            <text>"row"</text>
                        </view>
                    }}
                </For>
                <button
                    aria:label="inner"
                    on:click={move || inner.set(!inner.get())}
                >"inner"</button>
            </view>
        }
    }

    #[test]
    fn a_show_inside_a_for_row_updates_with_the_row_mounted() {
        let mut app = Runtime::new();
        app.mount(|| view! { <ForNestedShowHost /> })
            .expect("mount");
        app.click_label("seed").expect("seed a row");
        assert_eq!(app.for_items().len(), 1);
        assert!(app.texts().iter().all(|text| text != "row-inner"));

        app.click_label("inner").expect("show the nested branch");
        assert!(
            app.texts().iter().any(|text| text == "row-inner"),
            "structure triggers inside mounted rows still run"
        );
    }

    #[test]
    fn static_and_once_text_is_committed_at_mount_and_never_patched() {
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view>
                    <text>"static"</text>
                    <text>{once(String::from("snapshot"))}</text>
                </view>
            }
        })
        .expect("mount");
        assert_eq!(
            app.texts(),
            vec![String::from("static"), String::from("snapshot")],
            "static/once values are committed before the first refresh"
        );

        // 丢弃挂载期的补丁；下一次刷新不应再为静态槽产生任何补丁。
        let _ = app.state.borrow_mut().binding_patches.take();
        let report = app.refresh().expect("refresh");
        assert!(
            report.is_ok(),
            "the static/once refresh reports no tree failure: {:?}",
            report.errors()
        );
        let mut state = app.state.borrow_mut();
        assert!(
            state.binding_patches.take().is_empty(),
            "static and once slots are written once at mount"
        );
        for tree in state.trees.values() {
            for node in &tree.nodes {
                let MountedNode::Text(payload) = node else {
                    continue;
                };
                let data = state.nodes.text(*payload);
                let slot = state
                    .nodes
                    .binding_table(data.tree)
                    .and_then(|table| table.slot::<String>(data.binding))
                    .expect("a mounted text slot");
                assert!(slot.source.is_static());
                assert!(slot.current.is_some(), "the mount snapshot stays committed");
            }
        }
    }

    fn live_binding_slots(app: &Runtime) -> usize {
        let state = app.state.borrow();
        state
            .nodes
            .binding_tables
            .values()
            .map(BindingTable::live)
            .sum()
    }

    #[component]
    fn ToggleText() -> MountResult<MountPlan> {
        let visible = signal(true);
        let label = signal(String::from("branch"));
        view! {
            <view>
                <Show when={visible}>
                    <view aria:label="branch">
                        <text>{label}</text>
                        <button disabled={once(false)}>"inside"</button>
                    </view>
                </Show>
                <button
                    aria:label="toggle"
                    on:click={move || visible.set(!visible.get())}
                >"toggle"</button>
            </view>
        }
    }

    #[test]
    fn a_show_branch_switch_returns_its_binding_slots() {
        let mut app = Runtime::new();
        app.mount(|| view! { <ToggleText /> }).expect("mount");
        let mounted = live_binding_slots(&app);
        assert!(mounted > 0);

        app.click_label("toggle").expect("hide the branch");
        let hidden = live_binding_slots(&app);
        assert!(
            hidden < mounted,
            "hiding the branch returns its text and attr slots"
        );
        app.click_label("toggle").expect("show the branch");
        assert_eq!(
            live_binding_slots(&app),
            mounted,
            "the remounted branch allocates the same number of slots"
        );
        app.click_label("toggle").expect("hide the branch again");
        assert_eq!(
            live_binding_slots(&app),
            hidden,
            "repeated mount/unmount does not grow the binding table"
        );
    }

    #[test]
    fn closing_a_window_releases_every_binding_slot_and_list() {
        let mut app = Runtime::new();
        app.declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| {
                view! {
                    <view>
                        <text>"hello"</text>
                        <button
                            aria:label="go"
                            disabled={once(false)}
                            style:width={once(px(10.0))}
                        >"go"</button>
                    </view>
                }
            })
        })
        .expect("declare the window");
        let window = app.show("main").expect("show the window");
        {
            let state = app.state.borrow();
            assert!(
                state
                    .nodes
                    .binding_tables
                    .values()
                    .any(|table| table.live() > 0),
                "the mount created typed binding slots"
            );
            assert!(
                state.nodes.aux.binding_lists.live() > 0,
                "elements keep their binding lists"
            );
        }

        app.close_window(window).expect("close the window");
        let state = app.state.borrow();
        assert!(
            state.nodes.binding_tables.is_empty(),
            "the retired tree drops its binding table"
        );
        assert_eq!(
            state.nodes.aux.binding_lists.live(),
            0,
            "every element returns its binding list"
        );
    }

    #[component]
    fn ForHost() -> MountResult<MountPlan> {
        let store = Store::new();
        let rows = memo(move || store.rows(Filter::All));
        view! {
            <view>
                <button aria:label="Seed" on:click={move || -> Result<(), WriteError> {
                    let mut transaction = Transaction::new();
                    for index in 0..2 {
                        transaction = transaction.write(store.insert(format!("r{index}")));
                    }
                    transaction.finish()?;
                    Ok(())
                }}>"Seed"</button>
                <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                    {move |row: RowView<TodoRow>| view! {
                        <text>{once(format!("row {}", row.key().raw()))}</text>
                    }}
                </For>
            </view>
        }
    }

    #[component]
    fn FaultFallbackHost() -> MountResult<MountPlan> {
        let store = Store::new();
        let rows = memo(move || store.rows(Filter::All));
        view! {
            <view>
                <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                    Transaction::new().write(store.insert("a")).finish()
                }}>"Seed"</button>
                <button aria:label="duplicate" on:click={move || -> Result<(), WriteError> {
                    Transaction::new().write(store.insert("b")).finish()
                }}>"Duplicate"</button>
                <For each={rows} store={store} key={|row: &TodoRow| row.title.len()}>
                    {move |row: RowView<TodoRow>| view! {
                        <text>{once(format!("row {}", row.get().title))}</text>
                    }}
                </For>
            </view>
        }
    }

    #[component]
    fn PanicText() -> MountResult<MountPlan> {
        panic!("branch setup boom")
    }

    #[component]
    fn RejectHost() -> MountResult<MountPlan> {
        let label = signal(String::from("a"));
        let open = signal(false);
        view! {
            <view>
                <Show when={open}>
                    <text>{label}</text>
                    <PanicText />
                </Show>
                <button
                    aria:label="go"
                    on:click={move || {
                        label.set(String::from("b"));
                        open.set(true);
                    }}
                >"go"</button>
            </view>
        }
    }

    #[test]
    fn a_rejected_show_branch_rolls_back_its_pre_refresh_patches() {
        let mut app = Runtime::new();
        app.mount(|| view! { <RejectHost /> }).expect("mount");
        let report = app.refresh().expect("drain the mount turn");
        assert!(
            report.is_ok(),
            "the mount drain reports no tree failure: {:?}",
            report.errors()
        );
        let revision = app.presentation_revision();
        let before = app.presentation().expect("snapshot");
        let report = app
            .click_label("go")
            .expect("the proposed branch panic is contained");
        assert!(matches!(
            report.errors(),
            [TurnError::FactoryPanicked(panic)] if panic.message() == "branch setup boom"
        ));
        assert_eq!(
            app.presentation_revision(),
            revision,
            "a rejected branch is not a visible change"
        );
        assert_eq!(
            app.presentation().expect("snapshot"),
            before,
            "the snapshot is byte-identical after the rejection"
        );

        let mut state = app.state.borrow_mut();
        let patches = state.binding_patches.take();
        assert!(
            patches.iter().all(|patch| patch.part != BindingPart::Text),
            "patches for the rejected branch are rolled back: {:?}",
            patches.iter().map(|patch| patch.part).collect::<Vec<_>>()
        );
        assert!(
            patches
                .iter()
                .any(|patch| patch.part == BindingPart::ShowWhen),
            "the committed trigger patch is kept"
        );
    }

    #[test]
    fn a_root_first_refresh_failure_rolls_back_the_committed_tree() {
        let mut app = Runtime::new();
        let error = app
            .mount(|| view! { <PanicText /> })
            .expect_err("the first refresh evaluates the poisoned memo");
        assert!(matches!(error, MountError::Panic(_)));
        {
            let state = app.state.borrow();
            assert!(
                state.trees.is_empty(),
                "a failed mount leaves no committed root tree"
            );
            assert_eq!(state.nodes.live(), 0, "every node is released");
            assert!(
                state.nodes.binding_tables.is_empty(),
                "the failed root mount drops its binding table"
            );
            assert_eq!(
                state.nodes.aux.binding_lists.live(),
                0,
                "every binding list is returned"
            );
        }
        assert_eq!(app.live_memos(), 0, "the component memo is released");

        app.mount(|| view! { <text>"calm"</text> })
            .expect("the failed mount can be retried");
        assert_eq!(app.texts(), vec![String::from("calm")]);
    }

    #[component]
    fn WriteThenPanicShow() -> MountResult<MountPlan> {
        let store = Store::new();
        let failing: Memo<bool> = memo(move || {
            let _ = Transaction::new().write(store.insert("ghost")).finish();
            panic!("write then panic");
        });
        // Read via `get` inside the factory: the poisoned memo becomes a factory
        // panic, so the activation fails after the model write.
        let then = ChildrenFactory::from(move || {
            let _ = failing.get();
            view! { <text>"x"</text> }
        });
        Ok(MountPlan::new(vec![zenui::view::show(
            once(true),
            then,
            None,
        )]))
    }

    #[test]
    fn a_failed_window_activation_discards_its_write_error() {
        let mut app = Runtime::new();
        app.declare_windows(|catalog| {
            catalog.window(WindowSpec::new("a").primary(), |_| {
                view! { <text>"a"</text> }
            })?;
            catalog.window(WindowSpec::new("b"), |_| {
                view! { <WriteThenPanicShow /> }
            })?;
            Ok(())
        })
        .expect("declare the windows");
        app.show("a").expect("show the calm window");
        let report = app.refresh().expect("drain the mount report");
        assert!(
            report.is_ok(),
            "the mount drain reports no tree failure: {:?}",
            report.errors()
        );
        let error = app
            .show("b")
            .expect_err("the b source writes and then panics");
        assert!(matches!(error, WindowError::Mount(MountError::Panic(_))));
        let report = app
            .refresh()
            .expect("the aborted activation's write error is discarded");
        assert!(
            report.is_ok(),
            "the discarded activation leaves no tree failure: {:?}",
            report.errors()
        );
        assert!(!report.changed(), "nothing visible changed");
    }

    #[component]
    fn LiveThenPanicText() -> MountResult<MountPlan> {
        let live = signal(String::from("live"));
        view! { <view><text>{live}</text><PanicText /></view> }
    }

    #[test]
    fn a_failed_window_first_refresh_removes_its_released_patches() {
        let mut app = Runtime::new();
        app.declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| {
                view! { <LiveThenPanicText /> }
            })
        })
        .expect("declare the window");
        let error = app
            .show("main")
            .expect_err("the second child panics during the first refresh");
        assert!(matches!(error, WindowError::Mount(MountError::Panic(_))));
        let mut state = app.state.borrow_mut();
        assert!(
            state.binding_patches.take().is_empty(),
            "no patch survives the released window tree"
        );
        assert!(
            state.nodes.binding_tables.is_empty(),
            "the failed window mount drops its binding table"
        );
    }

    #[component]
    fn WindowedRowsHost() -> MountResult<MountPlan> {
        let store = Store::new();
        let rows = memo(move || store.rows(Filter::All));
        view! {
            <view>
                <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                    let mut transaction = Transaction::new();
                    for index in 0..40 {
                        transaction = transaction.write(store.insert(format!("r{index}")));
                    }
                    transaction.finish()?;
                    Ok(())
                }}>"seed"</button>
                <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                    {move |row: RowView<TodoRow>| view! {
                        <text>{once(format!("row {}", row.key().raw()))}</text>
                    }}
                </For>
            </view>
        }
    }

    #[test]
    fn row_window_ticks_do_not_accumulate_stale_patches() {
        let mut app = Runtime::new();
        app.declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| {
                view! { <WindowedRowsHost /> }
            })
        })
        .expect("declare the window");
        let window = app.show("main").expect("show the window");
        app.click_label("seed").expect("seed the rows");
        let band = app.presentation_of(window).expect("snapshot").row_bands()[0].key();
        for tick in 0..6 {
            let revision = app.presentation_revision_of(window).expect("revision");
            let report = app
                .set_row_window(window, band, 4 + tick * 4, 4)
                .expect("scroll down");
            assert!(
                report.is_ok(),
                "tick {tick} reports no tree failure: {:?}",
                report.errors()
            );
            assert_ne!(
                app.presentation_revision_of(window).expect("revision"),
                revision,
                "tick {tick} advances the revision for a changed window"
            );
            let mut state = app.state.borrow_mut();
            let patches = state.binding_patches.parts();
            assert!(
                !patches.is_empty(),
                "tick {tick} changes the spacer heights"
            );
            for (tree, node, part) in &patches {
                assert!(
                    state.nodes.get(*node).is_ok(),
                    "tick {tick} left a patch for a released node: {part:?}"
                );
                assert_eq!(
                    state.nodes.tree_of(*node),
                    Some(*tree),
                    "tick {tick} patch names its tree"
                );
            }
            assert!(
                patches.len() <= 8,
                "tick {tick} keeps a bounded per-turn log: {}",
                patches.len()
            );
            let _ = state.binding_patches.take();
        }
    }

    #[component]
    fn ShowTextHost() -> MountResult<MountPlan> {
        let open = signal(false);
        let label = signal(String::from("a"));
        view! {
            <view>
                <Show when={open}><text>{label}</text></Show>
                <button
                    aria:label="open"
                    on:click={move || {
                        label.set(String::from("b"));
                        open.set(true);
                    }}
                >"open"</button>
            </view>
        }
    }

    #[test]
    fn a_show_mount_turn_evaluates_each_binding_once() {
        let mut app = Runtime::new();
        app.mount(|| view! { <ShowTextHost /> }).expect("mount");
        let report = app.refresh().expect("drain the mount turn");
        assert!(
            report.is_ok(),
            "the mount drain reports no tree failure: {:?}",
            report.errors()
        );
        let _ = crate::view::take_binding_evaluations();
        app.click_label("open").expect("open the branch");
        assert_eq!(
            crate::view::take_binding_evaluations(),
            2,
            "one when evaluation and one text evaluation in the turn"
        );
    }

    #[component]
    fn ForShowHost() -> MountResult<MountPlan> {
        let store = Store::new();
        let rows = memo(move || store.rows(Filter::All));
        let inner = signal(true);
        view! {
            <view>
                <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                    Transaction::new().write(store.insert("row")).finish()
                }}>"seed"</button>
                <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                    {move |_row: RowView<TodoRow>| view! {
                        <Show when={inner}><text>"row"</text></Show>
                    }}
                </For>
            </view>
        }
    }

    #[test]
    fn a_for_row_mount_evaluates_nested_triggers_once() {
        let mut app = Runtime::new();
        app.mount(|| view! { <ForShowHost /> }).expect("mount");
        let report = app.refresh().expect("drain the mount turn");
        assert!(
            report.is_ok(),
            "the mount drain reports no tree failure: {:?}",
            report.errors()
        );
        let _ = crate::view::take_binding_evaluations();
        app.click_label("seed").expect("seed a row");
        assert_eq!(
            crate::view::take_binding_evaluations(),
            2,
            "one ForEach evaluation and one nested when evaluation in the turn"
        );
    }

    #[component]
    fn ForRejectHost() -> MountResult<MountPlan> {
        let store = Store::new();
        let rows = memo(move || store.rows(Filter::All));
        let calls = Rc::new(Cell::new(0usize));
        let item_calls = calls.clone();
        view! {
            <view>
                <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                    Transaction::new()
                        .write(store.insert("A"))
                        .write(store.insert("B"))
                        .finish()
                }}>"seed"</button>
                <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                    {move |_row: RowView<TodoRow>| -> MountResult<MountPlan> {
                        let index = item_calls.get();
                        item_calls.set(index + 1);
                        if index == 1 {
                            return Err(MountError::Component("row factory boom"));
                        }
                        view! { <Show when={once(true)}><text>"row"</text></Show> }
                    }}
                </For>
            </view>
        }
    }

    #[test]
    fn a_rejected_for_row_does_not_bump_the_tree_revision() {
        let mut app = Runtime::new();
        app.mount(|| view! { <ForRejectHost /> }).expect("mount");
        let report = app.refresh().expect("drain the mount turn");
        assert!(
            report.is_ok(),
            "the mount drain reports no tree failure: {:?}",
            report.errors()
        );
        let revision = app.presentation_revision();
        let before = app.presentation().expect("snapshot");
        let report = app
            .click_label("seed")
            .expect("the second fresh row failure is contained");
        assert!(matches!(
            report.errors(),
            [TurnError::FactoryFailed(MountError::Component(
                "row factory boom"
            ))]
        ));
        assert_eq!(
            app.presentation_revision(),
            revision,
            "rejected rows are not a visible change"
        );
        assert_eq!(
            app.presentation().expect("snapshot"),
            before,
            "the snapshot is unchanged after the rejected rows"
        );
    }

    #[component]
    fn FailingBranch() -> MountResult<MountPlan> {
        Err(MountError::Component("branch boom"))
    }

    #[component]
    fn BrokenShowHost() -> MountResult<MountPlan> {
        let first = signal(false);
        let second = signal(false);
        view! {
            <view>
                <Show when={first}><FailingBranch /></Show>
                <Show when={second}><text>"second shown"</text></Show>
                <button
                    aria:label="go"
                    on:click={move || {
                        first.set(true);
                        second.set(true);
                    }}
                >"go"</button>
            </view>
        }
    }

    #[test]
    fn a_rejected_branch_does_not_freeze_later_structure() {
        let mut app = Runtime::new();
        app.mount(|| view! { <BrokenShowHost /> }).expect("mount");
        let report = app.refresh().expect("drain the mount turn");
        assert!(
            report.is_ok(),
            "the mount drain reports no tree failure: {:?}",
            report.errors()
        );
        let report = app
            .click_label("go")
            .expect("the first branch failure is contained");
        assert!(
            matches!(
                report.errors(),
                [TurnError::FactoryFailed(MountError::Component(
                    "branch boom"
                ))]
            ),
            "unexpected failure: {:?}",
            report.errors()
        );
        assert!(
            app.texts().iter().any(|text| text == "second shown"),
            "the sibling Show still evaluates and mounts"
        );

        let report = app
            .refresh()
            .expect("the broken branch is retried next turn");
        assert_eq!(
            report.errors(),
            [MountError::Component("branch boom")],
            "the retried refresh reports exactly the rejected branch"
        );
        assert!(
            app.texts().iter().any(|text| text == "second shown"),
            "the sibling stays mounted while the failure persists"
        );
    }

    #[component]
    fn FailingWindowA(store: Store) -> MountResult<MountPlan> {
        let open = signal(false);
        view! {
            <view>
                <button aria:label="break" on:click={move || -> Result<(), WriteError> {
                    Transaction::new().write(store.insert("row")).finish()?;
                    open.set(true);
                    Ok(())
                }}>"break"</button>
                <Show when={open}><FailingBranch /></Show>
            </view>
        }
    }

    #[component]
    fn StatusWindowB(store: Store) -> MountResult<MountPlan> {
        let status = memo(move || format!("{} rows", store.rows(Filter::All).len()));
        view! { <text aria:label="status">{status}</text> }
    }

    fn status_text(app: &Runtime, window: WindowCtx) -> String {
        app.presentation_of(window)
            .expect("snapshot")
            .find_label("status")
            .expect("the status element")
            .text()
    }

    #[test]
    fn a_failing_window_does_not_freeze_other_windows() {
        let mut app = Runtime::new();
        let store = app.setup(Store::new).expect("application setup");
        app.declare_windows(move |catalog| {
            catalog.window(WindowSpec::new("a").primary(), move |_| {
                view! { <FailingWindowA store={store} /> }
            })?;
            catalog.window(WindowSpec::new("b"), move |_| {
                view! { <StatusWindowB store={store} /> }
            })?;
            Ok(())
        })
        .expect("declare the windows");
        let a = app.show("a").expect("show window a");
        let b = app.show("b").expect("show window b");
        assert_eq!(status_text(&app, b), "0 rows");

        let node = app
            .presentation_of(a)
            .expect("snapshot")
            .find_label("break")
            .expect("the break button")
            .id();
        let report = app
            .click_node(node)
            .expect("the a branch failure is contained");
        assert!(
            matches!(
                report.errors(),
                [TurnError::FactoryFailed(MountError::Component(
                    "branch boom"
                ))]
            ),
            "unexpected failure: {:?}",
            report.errors()
        );
        assert_eq!(
            status_text(&app, b),
            "1 rows",
            "the later window still refreshes in the failing turn"
        );
    }

    #[component]
    fn RowFaultWindow() -> MountResult<MountPlan> {
        let store = Store::new();
        let rows = memo(move || store.rows(Filter::All));
        let calls = Rc::new(Cell::new(0usize));
        let item_calls = calls.clone();
        let armed = signal(false);
        view! {
            <view>
                <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                    let mut transaction = Transaction::new();
                    for index in 0..40 {
                        transaction = transaction.write(store.insert(format!("r{index}")));
                    }
                    transaction.finish()
                }}>"seed"</button>
                <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
                <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
                <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                    {move |_row: RowView<TodoRow>| -> MountResult<MountPlan> {
                        let index = item_calls.get();
                        item_calls.set(index + 1);
                        if armed.get() && index >= 34 {
                            return Err(MountError::Component("row boom"));
                        }
                        view! { <text>"row"</text> }
                    }}
                </For>
            </view>
        }
    }

    #[test]
    fn a_failed_row_window_tick_keeps_the_revision_and_can_retry() {
        let mut app = Runtime::new();
        app.declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| {
                view! { <RowFaultWindow /> }
            })
        })
        .expect("declare the window");
        let window = app.show("main").expect("show the window");
        app.click_label("seed").expect("seed the rows");
        app.click_label("arm").expect("arm the row fault");
        let band = app.presentation_of(window).expect("snapshot").row_bands()[0].key();
        let revision = app.presentation_revision_of(window).expect("revision");

        let failure = app
            .set_row_window(window, band, 32, 8)
            .expect_err("the fresh row fails");
        assert!(
            matches!(
                &failure,
                WindowError::Mount(MountError::FactoryFailed(error))
                    if **error == MountError::Component("row boom")
            ),
            "unexpected failure: {failure:?}"
        );
        assert_eq!(
            app.presentation_revision_of(window).expect("revision"),
            revision,
            "a rejected window request does not advance the revision"
        );
        assert_eq!(
            app.presentation_of(window).expect("snapshot").row_bands()[0].first_row(),
            0,
            "the failed request is rolled back"
        );

        let failure = app
            .set_row_window(window, band, 32, 8)
            .expect_err("the retry still hits the armed fault");
        assert!(
            matches!(
                &failure,
                WindowError::Mount(MountError::FactoryFailed(error))
                    if **error == MountError::Component("row boom")
            ),
            "an identical retry is not swallowed: {failure:?}"
        );

        app.click_label("disarm").expect("disarm the row fault");
        let report = app
            .set_row_window(window, band, 32, 8)
            .expect("the retry applies");
        assert!(
            report.is_ok(),
            "the recovered structure turn is clean: {:?}",
            report.errors()
        );
        assert!(
            report.changed(),
            "the window change is applied once the rows mount"
        );
        assert_eq!(
            app.presentation_of(window).expect("snapshot").row_bands()[0].first_row(),
            32
        );
    }

    #[component]
    fn CommittedTickWindow() -> MountResult<MountPlan> {
        let store = Store::new();
        let rows = memo(move || store.rows(Filter::All));
        let broken = signal(false);
        view! {
            <view>
                <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                    let mut transaction = Transaction::new();
                    for index in 0..40 {
                        transaction = transaction.write(store.insert(format!("r{index}")));
                    }
                    transaction.finish()
                }}>"seed"</button>
                <button aria:label="break" on:click={move || broken.set(true)}>"break"</button>
                <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                    {move |_row: RowView<TodoRow>| view! { <text>"row"</text> }}
                </For>
                <Show when={broken}><FailingBranch /></Show>
            </view>
        }
    }

    fn row_band_first(app: &Runtime, window: WindowCtx) -> usize {
        app.presentation_of(window).expect("snapshot").row_bands()[0].first_row()
    }

    #[test]
    fn a_failed_batch_restores_the_committed_windows() {
        let mut app = Runtime::new();
        app.declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| {
                view! { <CommittedTickWindow /> }
            })
        })
        .expect("declare the window");
        let window = app.show("main").expect("show the window");
        app.click_label("seed").expect("seed the rows");
        let band = app.presentation_of(window).expect("snapshot").row_bands()[0].key();
        let report = app
            .set_row_window(window, band, 2, 8)
            .expect("the first window applies");
        assert!(
            report.is_ok(),
            "a clean window application reports no tree failure: {:?}",
            report.errors()
        );
        assert!(report.changed());
        assert_eq!(row_band_first(&app, window), 2);

        // 后续兄弟节点失败：整个批量结构 turn 失败，已经提交的新窗口也要
        // 搬回旧窗口，请求映射与已提交的 first_row/spacer 不能分叉。
        let report = app
            .click_label("break")
            .expect("the show branch failure is contained");
        assert!(
            matches!(
                report.errors(),
                [TurnError::FactoryFailed(MountError::Component(
                    "branch boom"
                ))]
            ),
            "unexpected failure: {:?}",
            report.errors()
        );
        let revision = app.presentation_revision_of(window).expect("revision");
        let failure = app
            .set_row_window(window, band, 4, 8)
            .expect_err("the later sibling fails the turn");
        assert!(
            matches!(
                failure,
                WindowError::Mount(MountError::Component("branch boom"))
            ),
            "unexpected failure: {failure:?}"
        );
        assert_eq!(
            row_band_first(&app, window),
            2,
            "the failed batch restores the committed window"
        );
        {
            let state = app.state.borrow();
            assert!(
                state.row_window_batch.is_none(),
                "the failed turn leaves no batch marker behind"
            );
        }
        assert_ne!(
            app.presentation_revision_of(window).expect("revision"),
            revision,
            "the failed batch reports the restored window as a change"
        );
        let report = app
            .set_row_window(window, band, 2, 8)
            .expect("the restored request is recorded");
        assert!(
            report.is_ok(),
            "the restored request is not a failure: {:?}",
            report.errors()
        );
        assert!(
            !report.changed(),
            "the restored request matches the committed window"
        );

        // 普通刷新失败也不能把窗口悄悄挪回默认值：请求映射必须描述
        // 已提交的行窗口。
        let report = app.refresh().expect("the branch still fails");
        assert_eq!(
            report.errors(),
            [MountError::Component("branch boom")],
            "the failing refresh reports exactly the rejected branch"
        );
        assert_eq!(
            row_band_first(&app, window),
            2,
            "a failing refresh keeps the committed window"
        );

        // 被回滚的请求不会因为“请求已存在”被吞掉：重试仍然先经过
        // 结构 turn，并再次失败。
        let failure = app
            .set_row_window(window, band, 4, 8)
            .expect_err("the retry still fails the turn");
        assert!(
            matches!(
                failure,
                WindowError::Mount(MountError::Component("branch boom"))
            ),
            "unexpected failure: {failure:?}"
        );
        assert_eq!(
            row_band_first(&app, window),
            2,
            "the retried batch restores the committed window again"
        );
    }

    #[component]
    fn RetainedRowStructureHost() -> MountResult<MountPlan> {
        let store = Store::new();
        let rows = memo(move || store.rows(Filter::All));
        let inner = signal(false);
        let armed = signal(false);
        view! {
            <view>
                <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                    Transaction::new()
                        .write(store.insert("a"))
                        .write(store.insert("b"))
                        .finish()
                }}>"seed"</button>
                <button aria:label="go" on:click={move || -> Result<(), WriteError> {
                    Transaction::new().write(store.insert("c")).finish()?;
                    armed.set(true);
                    inner.set(true);
                    Ok(())
                }}>"go"</button>
                <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
                <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                    {move |_row: RowView<TodoRow>| -> MountResult<MountPlan> {
                        if armed.get() {
                            return Err(MountError::Component("row boom"));
                        }
                        view! { <Show when={inner}><text>"row-inner"</text></Show> }
                    }}
                </For>
            </view>
        }
    }

    #[test]
    fn a_failed_for_row_does_not_freeze_retained_row_structure() {
        let mut app = Runtime::new();
        app.mount(|| view! { <RetainedRowStructureHost /> })
            .expect("mount");
        let report = app.refresh().expect("drain the mount turn");
        assert!(
            report.is_ok(),
            "the mount drain reports no tree failure: {:?}",
            report.errors()
        );
        app.click_label("seed").expect("seed the retained rows");

        // 新插入的行挂载失败，但已提交行的嵌套 Show 仍要在这一帧求值。
        let report = app
            .click_label("go")
            .expect("the fresh row failure is contained");
        assert!(
            matches!(
                report.errors(),
                [TurnError::FactoryFailed(MountError::Component("row boom"))]
            ),
            "unexpected failure: {:?}",
            report.errors()
        );
        let inners = app
            .texts()
            .iter()
            .filter(|text| text.as_str() == "row-inner")
            .count();
        assert_eq!(
            inners, 2,
            "both retained rows mount their nested branch in the failing turn"
        );

        let report = app.refresh().expect("the fresh row still fails");
        assert_eq!(
            report.errors(),
            [MountError::FactoryFailed(Box::new(MountError::Component(
                "row boom"
            )))],
            "the failing fresh row stays a typed refresh failure"
        );
        assert_eq!(
            app.texts()
                .iter()
                .filter(|text| text.as_str() == "row-inner")
                .count(),
            2,
            "the retained branches stay mounted while the failure persists"
        );

        app.click_label("disarm").expect("disarm the row fault");
        assert_eq!(
            app.texts()
                .iter()
                .filter(|text| text.as_str() == "row-inner")
                .count(),
            3,
            "the fresh row mounts its nested branch once the fault clears"
        );
    }

    #[component]
    fn RetainedFallbackStructureHost() -> MountResult<MountPlan> {
        let inner = signal(false);
        let broken = signal(false);
        view! {
            <view>
                <button aria:label="go" on:click={move || {
                    broken.set(true);
                    inner.set(true);
                }}>"go"</button>
                <Show when={broken} fallback={move || view! {
                    <Show when={inner}><text>"fallback-inner"</text></Show>
                }}>
                    <FailingBranch />
                </Show>
            </view>
        }
    }

    #[test]
    fn a_failed_show_branch_does_not_freeze_the_retained_branch_structure() {
        let mut app = Runtime::new();
        app.mount(|| view! { <RetainedFallbackStructureHost /> })
            .expect("mount");
        let report = app.refresh().expect("drain the mount turn");
        assert!(
            report.is_ok(),
            "the mount drain reports no tree failure: {:?}",
            report.errors()
        );

        let report = app
            .click_label("go")
            .expect("the proposed branch failure is contained");
        assert!(
            matches!(
                report.errors(),
                [TurnError::FactoryFailed(MountError::Component(
                    "branch boom"
                ))]
            ),
            "unexpected failure: {:?}",
            report.errors()
        );
        assert!(
            app.texts().iter().any(|text| text == "fallback-inner"),
            "the retained fallback still evaluates its nested Show"
        );

        let report = app
            .refresh()
            .expect("the proposed branch is retried next turn");
        assert_eq!(
            report.errors(),
            [MountError::Component("branch boom")],
            "the retried refresh reports exactly the rejected branch"
        );
        assert!(
            app.texts().iter().any(|text| text == "fallback-inner"),
            "the retained fallback stays mounted while the failure persists"
        );
    }

    #[component]
    fn RetainedThenStructureHost() -> MountResult<MountPlan> {
        let inner = signal(false);
        let shown = signal(true);
        view! {
            <view>
                <button aria:label="go" on:click={move || {
                    shown.set(false);
                    inner.set(true);
                }}>"go"</button>
                <Show
                    when={shown}
                    fallback={move || -> MountResult<MountPlan> {
                        Err(MountError::Component("fallback boom"))
                    }}
                >
                    <Show when={inner}><text>"then-inner"</text></Show>
                </Show>
            </view>
        }
    }

    #[test]
    fn a_failed_fallback_factory_does_not_freeze_the_retained_then_branch() {
        let mut app = Runtime::new();
        app.mount(|| view! { <RetainedThenStructureHost /> })
            .expect("mount");
        let report = app.refresh().expect("drain the mount turn");
        assert!(
            report.is_ok(),
            "the mount drain reports no tree failure: {:?}",
            report.errors()
        );

        let report = app
            .click_label("go")
            .expect("the proposed fallback failure is contained");
        assert!(
            matches!(
                report.errors(),
                [TurnError::FactoryFailed(MountError::Component(
                    "fallback boom"
                ))]
            ),
            "unexpected failure: {:?}",
            report.errors()
        );
        assert!(
            app.texts().iter().any(|text| text == "then-inner"),
            "the retained then branch still evaluates its nested Show"
        );
    }

    #[component]
    fn WindowedForInShowHost() -> MountResult<MountPlan> {
        let store = Store::new();
        let rows = memo(move || store.rows(Filter::All));
        let open = signal(false);
        view! {
            <view>
                <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                    let mut transaction = Transaction::new();
                    for index in 0..40 {
                        transaction = transaction.write(store.insert(format!("r{index}")));
                    }
                    transaction.finish()
                }}>"seed"</button>
                <button aria:label="toggle" on:click={move || open.set(!open.get())}>"toggle"</button>
                <Show when={open}>
                    <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                        {move |_row: RowView<TodoRow>| view! { <text>"row"</text> }}
                    </For>
                </Show>
            </view>
        }
    }

    fn assert_no_row_window_batch_state(app: &Runtime) {
        let state = app.state.borrow();
        assert!(
            state.row_window_batch.is_none(),
            "no row-window batch state survives its turn"
        );
    }

    #[test]
    fn row_window_batch_state_does_not_survive_or_accumulate() {
        let mut app = Runtime::new();
        app.declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| {
                view! { <WindowedForInShowHost /> }
            })
        })
        .expect("declare the window");
        let window = app.show("main").expect("show the window");
        app.click_label("seed").expect("seed the rows");
        // 普通刷新（没有宿主批量 turn）不留下任何批状态。
        app.click_label("toggle").expect("open the windowed for");
        assert_no_row_window_batch_state(&app);
        let band = app.presentation_of(window).expect("snapshot").row_bands()[0].key();

        // 成功的批量 turn 结束后同样清零，而不是把批标记留给下一轮。
        let report = app
            .set_row_window(window, band, 2, 4)
            .expect("the batch applies");
        assert!(
            report.is_ok(),
            "a clean batch reports no tree failure: {:?}",
            report.errors()
        );
        assert!(report.changed());
        assert_no_row_window_batch_state(&app);
        assert_eq!(
            app.presentation_of(window).expect("snapshot").row_bands()[0].first_row(),
            2,
            "the successful batch applies its window"
        );

        // 卸载/重挂多轮也不会累积批状态；行带请求随 owner 释放。
        for _ in 0..4 {
            app.click_label("toggle").expect("close the windowed for");
            app.click_label("toggle").expect("reopen the windowed for");
            assert_no_row_window_batch_state(&app);
        }
        {
            let state = app.state.borrow();
            assert_eq!(
                state.owner_bands.len(),
                1,
                "the live windowed for owns exactly one band"
            );
        }
        app.click_label("toggle").expect("close the windowed for");
        assert_no_row_window_batch_state(&app);
        let state = app.state.borrow();
        assert!(
            state.row_windows.is_empty(),
            "row-window requests die with their for"
        );
        assert!(
            state.owner_bands.is_empty(),
            "band ownership dies with its for"
        );
    }

    /// 两个兄弟窗口化 `For`：A 正常，B 在 armed 时让新行工厂失败。
    #[component]
    fn TwoBandRows() -> MountResult<MountPlan> {
        let store = Store::new();
        let rows = memo(move || store.rows(Filter::All));
        let armed = signal(false);
        // 动态文本绑定：失败回滚重挂的行必须重新求值。
        let mark = signal(String::from("m"));
        view! {
            <view>
                <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                    let mut transaction = Transaction::new();
                    for index in 0..40 {
                        transaction = transaction.write(store.insert(format!("r{index}")));
                    }
                    transaction.finish()
                }}>"seed"</button>
                <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
                <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
                <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                    {move |row: RowView<TodoRow>| view! {
                        <button aria:label={once(format!("a {}", row.key().raw()))}>
                            <text>{mark}</text>
                        </button>
                    }}
                </For>
                <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                    {move |row: RowView<TodoRow>| {
                        if armed.get() {
                            return Err(MountError::Component("b boom"));
                        }
                        view! {
                            <button aria:label={once(format!("b {}", row.key().raw()))}>"b"</button>
                        }
                    }}
                </For>
            </view>
        }
    }

    /// 第一条 band 的焦点行可通过一行 grace 保留，第二条 band 可注入工厂失败。
    #[component]
    fn GraceBandRows() -> MountResult<MountPlan> {
        let store = Store::new();
        let rows = memo(move || store.rows(Filter::All));
        let armed = signal(false);
        view! {
            <view>
                <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                    let mut transaction = Transaction::new();
                    for index in 0..40 {
                        transaction = transaction.write(store.insert(format!("r{index}")));
                    }
                    transaction.finish()
                }}>"seed"</button>
                <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
                <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
                <view class="gap-0">
                    <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                        {move |row: RowView<TodoRow>| {
                            let label = format!("a {}", row.key().raw());
                            view! {
                                <view style:height={once(px(20.0))}>
                                    <text-input
                                        aria:label={once(label)}
                                        value={once(format!("v{}", row.key().raw()))}
                                    />
                                </view>
                            }
                        }}
                    </For>
                </view>
                <view class="gap-0">
                    <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                        {move |row: RowView<TodoRow>| {
                            if armed.get() {
                                return Err(MountError::Component("b boom"));
                            }
                            view! {
                                <view style:height={once(px(20.0))}>
                                    <text>{once(format!("b {}", row.key().raw()))}</text>
                                </view>
                            }
                        }}
                    </For>
                </view>
            </view>
        }
    }

    #[test]
    fn a_failed_band_batch_keeps_the_focused_grace_row_and_its_caret() {
        let mut app = Runtime::new();
        app.declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| {
                view! { <GraceBandRows /> }
            })
        })
        .expect("declare the window");
        let window = app.show("main").expect("show the window");
        app.click_label("seed").expect("seed the rows");
        let bands = {
            let snapshot = app.presentation_of(window).expect("snapshot");
            [snapshot.row_bands()[0].key(), snapshot.row_bands()[1].key()]
        };

        app.focus("a 5").expect("focus the grace row");
        assert!(app.set_caret("a 5", 1), "place the caret in the row");
        let focused = app
            .presentation_of(window)
            .expect("snapshot")
            .find_label("a 5")
            .expect("the focused row")
            .id();
        assert_eq!(
            app.presentation_of(window).expect("snapshot").focus(),
            Some(focused),
            "the input holds the presented focus before the window move"
        );

        let report = app
            .set_row_window(window, bands[0], 5, 10)
            .expect("the focused row is kept by one-row grace");
        assert!(
            report.is_ok(),
            "the grace window turn is clean: {:?}",
            report.errors()
        );
        let snapshot = app.presentation_of(window).expect("snapshot");
        assert_eq!(
            snapshot.row_bands()[0].first_row(),
            4,
            "the grace row expands the committed window"
        );
        assert_eq!(snapshot.focus(), Some(focused));

        app.click_label("arm").expect("arm the second band");
        let failure = app
            .set_row_windows(
                window,
                &[
                    (bands[0], RowWindow::new(4, 10)),
                    (bands[1], RowWindow::new(35, 5)),
                ],
            )
            .expect_err("the second band's factory fails");
        assert!(
            matches!(
                &failure,
                WindowError::Mount(MountError::FactoryFailed(error))
                    if **error == MountError::Component("b boom")
            ),
            "unexpected failure: {failure:?}"
        );

        let snapshot = app.presentation_of(window).expect("snapshot");
        assert_eq!(
            snapshot.row_bands()[0].first_row(),
            4,
            "the repair restores the pre-turn grace window"
        );
        assert!(
            snapshot.find_label("a 5").is_some(),
            "the focused row stays mounted"
        );
        assert_eq!(snapshot.focus(), Some(focused));
        assert_eq!(
            app.caret("a 5"),
            Some(1),
            "the focused input keeps its caret"
        );
        assert_eq!(
            app.state.borrow().row_windows.get(&bands[0]),
            Some(&RowWindow::new(5, 10)),
            "the request is rolled back to the pre-turn raw window"
        );
    }

    #[test]
    fn a_hidden_window_rejects_row_window_batches_before_any_structure_change() {
        let (mut app, window, bands) = two_band_fixture();
        app.hide(window).expect("hide the window");
        let failure = app
            .set_row_windows(window, &[(bands[0], RowWindow::new(5, 10))])
            .expect_err("a hidden window rejects the batch");
        assert!(matches!(failure, WindowError::Hidden));
        assert!(
            app.state.borrow().row_windows.is_empty(),
            "the rejected batch installs no request"
        );
    }

    /// Confirm 策略的双 band 列表；close handler 显示声明的确认窗口并
    /// 返回 `Pending`。epoch 完全由公开 `request_close` 建立，测试不注入
    /// `state.close_epochs`。
    fn two_band_confirm_fixture() -> (Runtime, WindowCtx, [u64; 2]) {
        let mut app = Runtime::new();
        app.declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new("main")
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                |window| {
                    window
                        .on_close(move |_event| {
                            window
                                .request_show("confirm")
                                .expect("the close handler shows the confirmation window");
                            CloseOutcome::Pending
                        })
                        .expect("register the close handler");
                    view! { <TwoBandRows /> }
                },
            )?;
            catalog.window(WindowSpec::new("confirm").confirmation_for("main"), |_| {
                view! { <view><text>"confirm"</text></view> }
            })
        })
        .expect("declare the confirm windows");
        let window = app.show("main").expect("show the main window");
        app.click_label("seed").expect("seed the rows");
        let snapshot = app.presentation_of(window).expect("snapshot");
        assert_eq!(snapshot.row_bands().len(), 2, "two windowed fors");
        let bands = [snapshot.row_bands()[0].key(), snapshot.row_bands()[1].key()];
        (app, window, bands)
    }

    #[test]
    fn a_close_suspended_window_rejects_row_window_batches_before_any_factory() {
        let (mut app, window, bands) = two_band_confirm_fixture();
        app.request_close(window)
            .expect("the public close request creates the pending epoch");
        assert!(
            !app.window_accepts_input(window),
            "the pending epoch suspends the parent window"
        );

        let failure = app
            .set_row_windows(window, &[(bands[0], RowWindow::new(5, 10))])
            .expect_err("a close-suspended window rejects the batch");
        assert!(matches!(failure, WindowError::Suspended));
        assert!(
            app.state.borrow().row_windows.is_empty(),
            "the rejected batch installs no request"
        );
        let snapshot = app.presentation_of(window).expect("snapshot");
        assert_eq!(
            snapshot.row_bands()[0].first_row(),
            0,
            "the rejected batch does not move the mounted band"
        );
    }

    /// 公开关闭协议：Deny 解除 epoch 后父窗口恢复输入；随后关闭并重开的
    /// 新 activation 不受任何遗留挂起影响，窗口化批次正常应用。
    #[test]
    fn a_denied_close_epoch_does_not_suspend_the_reopened_window() {
        let (mut app, window, _) = two_band_confirm_fixture();
        app.request_close(window)
            .expect("the public close request creates the pending epoch");
        assert!(!app.window_accepts_input(window));

        let confirmation = app
            .windows()
            .iter()
            .find(|info| info.spec.key() == "confirm")
            .expect("the close handler showed the confirmation window")
            .window;
        app.request_close(confirmation)
            .expect("the confirmation close denies the pending epoch");
        assert!(
            app.window_accepts_input(window),
            "Deny restores the parent's input"
        );
        assert!(app.window_alive(window), "the parent stays open");

        app.close_window(window).expect("close the parent");
        let reopened = app.show("main").expect("reopen the window");
        assert_ne!(
            window.activation(),
            reopened.activation(),
            "a reopened key gets a new activation"
        );
        assert!(
            app.window_accepts_input(reopened),
            "the old activation's epoch does not suspend the reopened window"
        );
        app.click_label("seed").expect("seed the reopened rows");
        let snapshot = app.presentation_of(reopened).expect("snapshot");
        assert_eq!(snapshot.row_bands().len(), 2, "two windowed fors");
        let bands = [snapshot.row_bands()[0].key(), snapshot.row_bands()[1].key()];
        let report = app
            .set_row_windows(reopened, &[(bands[0], RowWindow::new(5, 10))])
            .expect("the reopened window accepts row-window batches");
        assert!(
            report.is_ok(),
            "the reopened batch reports no tree failure: {:?}",
            report.errors()
        );
        let snapshot = app.presentation_of(reopened).expect("snapshot");
        assert_eq!(
            snapshot.row_bands()[0].first_row(),
            5,
            "the batch applies to the new activation"
        );
    }

    fn count_labels(app: &Runtime, window: WindowCtx, prefix: &str) -> usize {
        app.presentation_of(window)
            .expect("snapshot")
            .elements()
            .filter_map(SnapshotElement::label)
            .filter(|label| label.starts_with(prefix))
            .count()
    }

    fn two_band_fixture() -> (Runtime, WindowCtx, [u64; 2]) {
        let mut app = Runtime::new();
        app.declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| {
                view! { <TwoBandRows /> }
            })
        })
        .expect("declare the window");
        let window = app.show("main").expect("show the window");
        app.click_label("seed").expect("seed the rows");
        let snapshot = app.presentation_of(window).expect("snapshot");
        assert_eq!(snapshot.row_bands().len(), 2, "two windowed fors");
        let bands = [snapshot.row_bands()[0].key(), snapshot.row_bands()[1].key()];
        (app, window, bands)
    }

    #[test]
    fn a_batch_applies_every_band_and_unchanged_batches_reuse_the_scene() {
        let (mut app, window, bands) = two_band_fixture();
        let revision = app.presentation_revision_of(window).expect("revision");
        let report = app
            .set_row_windows(
                window,
                &[
                    (bands[0], RowWindow::new(40, 10)),
                    (bands[1], RowWindow::new(20, 5)),
                ],
            )
            .expect("both bands apply");
        assert!(
            report.is_ok(),
            "a clean batch reports no tree failure: {:?}",
            report.errors()
        );
        assert!(report.changed(), "a changed batch reports a new scene");
        let snapshot = app.presentation_of(window).expect("snapshot");
        assert_eq!(snapshot.row_bands()[0].first_row(), 40);
        assert_eq!(snapshot.row_bands()[1].first_row(), 20);
        assert_eq!(
            count_labels(&app, window, "b "),
            5,
            "the second band mounts exactly its own window"
        );
        assert_eq!(
            count_labels(&app, window, "a "),
            0,
            "the first band unmounts rows outside its empty window"
        );
        assert_ne!(
            app.presentation_revision_of(window).expect("revision"),
            revision,
            "a changed batch advances the revision"
        );

        let revision = app.presentation_revision_of(window).expect("revision");
        let report = app
            .set_row_windows(
                window,
                &[
                    (bands[0], RowWindow::new(40, 10)),
                    (bands[1], RowWindow::new(20, 5)),
                ],
            )
            .expect("the identical batch is a no-op");
        assert!(
            report.is_ok(),
            "an identical batch reports no tree failure: {:?}",
            report.errors()
        );
        assert!(
            !report.changed(),
            "an identical batch reuses the committed scene"
        );
        assert_eq!(
            app.presentation_revision_of(window).expect("revision"),
            revision,
            "an identical batch does not advance the revision"
        );
    }

    #[test]
    fn an_empty_batch_is_a_no_op() {
        let (mut app, window, _bands) = two_band_fixture();
        let revision = app.presentation_revision_of(window).expect("revision");
        let report = app
            .set_row_windows(window, &[])
            .expect("an empty batch succeeds");
        assert!(
            report.is_ok(),
            "an empty batch reports no tree failure: {:?}",
            report.errors()
        );
        assert!(!report.changed());
        assert_eq!(
            app.presentation_revision_of(window).expect("revision"),
            revision
        );
    }

    #[test]
    fn a_batch_with_one_stale_band_applies_none_of_its_bands() {
        let (mut app, window, bands) = two_band_fixture();
        let revision = app.presentation_revision_of(window).expect("revision");
        let failure = app
            .set_row_windows(
                window,
                &[
                    (bands[0], RowWindow::new(40, 10)),
                    (bands[1].wrapping_add(1), RowWindow::new(20, 5)),
                ],
            )
            .expect_err("the stale band rejects the batch");
        assert!(
            matches!(failure, WindowError::Stale),
            "unexpected failure: {failure:?}"
        );
        let snapshot = app.presentation_of(window).expect("snapshot");
        assert_eq!(snapshot.row_bands()[0].first_row(), 0);
        assert_eq!(snapshot.row_bands()[1].first_row(), 0);
        assert_eq!(
            app.presentation_revision_of(window).expect("revision"),
            revision,
            "a rejected batch does not refresh"
        );
        assert!(
            app.state.borrow().row_windows.is_empty(),
            "a rejected batch installs no requests"
        );
    }

    #[test]
    fn a_batch_with_a_foreign_band_applies_none_of_its_bands() {
        let mut app = Runtime::new();
        app.declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| {
                view! { <TwoBandRows /> }
            })?;
            catalog.window(WindowSpec::new("other"), |_| {
                view! { <TwoBandRows /> }
            })?;
            Ok(())
        })
        .expect("declare the windows");
        let main = app.show("main").expect("show main");
        let other = app.show("other").expect("show other");
        app.show("main").expect("focus main again");
        let main_band = app.presentation_of(main).expect("snapshot").row_bands()[0].key();
        let other_band = app.presentation_of(other).expect("snapshot").row_bands()[0].key();
        let failure = app
            .set_row_windows(
                main,
                &[
                    (main_band, RowWindow::new(20, 5)),
                    (other_band, RowWindow::new(20, 5)),
                ],
            )
            .expect_err("a band from another window rejects the batch");
        assert!(
            matches!(failure, WindowError::Stale),
            "unexpected failure: {failure:?}"
        );
        assert!(
            app.state.borrow().row_windows.is_empty(),
            "the foreign band applies nothing"
        );
        assert_eq!(
            app.presentation_of(main).expect("snapshot").row_bands()[0].first_row(),
            0
        );
    }

    /// 两个行带的工厂共享同一个失败条件：回滚时旧行也挂不回去。
    #[component]
    fn SharedFaultBands() -> MountResult<MountPlan> {
        let store = Store::new();
        let rows = memo(move || store.rows(Filter::All));
        let armed = signal(false);
        // 动态文本绑定：修复重挂的行必须重新求值，否则呈现为空。
        let mark = signal(String::from("m"));
        view! {
            <view>
                <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                    let mut transaction = Transaction::new();
                    for index in 0..40 {
                        transaction = transaction.write(store.insert(format!("r{index}")));
                    }
                    transaction.finish()
                }}>"seed"</button>
                <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
                <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
                <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                    {move |row: RowView<TodoRow>| {
                        if armed.get() {
                            return Err(MountError::Component("a boom"));
                        }
                        view! {
                            <button aria:label={once(format!("a {}", row.key().raw()))}>
                                <text>{mark}</text>
                            </button>
                        }
                    }}
                </For>
                <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                    {move |row: RowView<TodoRow>| {
                        if armed.get() {
                            return Err(MountError::Component("b boom"));
                        }
                        view! {
                            <button aria:label={once(format!("b {}", row.key().raw()))}>"b"</button>
                        }
                    }}
                </For>
            </view>
        }
    }

    #[test]
    fn a_failed_rollback_keeps_requests_describing_the_committed_windows() {
        let mut app = Runtime::new();
        app.declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| {
                view! { <SharedFaultBands /> }
            })
        })
        .expect("declare the window");
        let window = app.show("main").expect("show the window");
        app.click_label("seed").expect("seed the rows");
        let snapshot = app.presentation_of(window).expect("snapshot");
        let bands = [snapshot.row_bands()[0].key(), snapshot.row_bands()[1].key()];
        app.click_label("arm").expect("arm the shared fault");
        let failure = app
            .set_row_windows(
                window,
                &[
                    // 第一个行带的目标区间已经挂载，不需要运行工厂即可提交。
                    (bands[0], RowWindow::new(5, 10)),
                    // 第二个行带必须新挂载行，共享故障让它失败。
                    (bands[1], RowWindow::new(35, 5)),
                ],
            )
            .expect_err("the second band's factory fails");
        assert!(
            matches!(
                &failure,
                WindowError::Mount(MountError::FactoryFailed(error))
                    if **error == MountError::Component("b boom")
            ),
            "unexpected failure: {failure:?}"
        );
        let snapshot = app.presentation_of(window).expect("snapshot");
        assert_eq!(
            snapshot.row_bands()[0].first_row(),
            5,
            "the first band keeps its committed window when its old rows cannot remount"
        );
        assert_eq!(
            app.texts()
                .iter()
                .filter(|text| text.as_str() == "m")
                .count(),
            10,
            "the repaired rows evaluate their value bindings instead of rendering empty"
        );
        assert_eq!(
            app.state.borrow().row_windows.get(&bands[0]).copied(),
            Some(RowWindow::new(5, 10)),
            "the request map describes the window that is actually committed"
        );
        assert_eq!(
            app.state.borrow().row_windows.get(&bands[1]).copied(),
            None,
            "the failed band keeps its old default window"
        );

        // 失败的修复不能留下一个会在下一次普通刷新时偷偷移动的窗口。
        app.click_label("disarm").expect("disarm the shared fault");
        let report = app.refresh().expect("the ordinary refresh succeeds");
        assert!(
            report.is_ok(),
            "the ordinary refresh after the repair is clean: {:?}",
            report.errors()
        );
        assert_eq!(
            app.presentation_of(window).expect("snapshot").row_bands()[0].first_row(),
            5,
            "the committed window stays where the failed batch left it"
        );
        assert_eq!(
            count_labels(&app, window, "a "),
            10,
            "the committed window still mounts exactly its rows"
        );
    }

    /// 外层、嵌套内层与兄弟三个行带共享同一个失败条件；外层与内层的目标
    /// 区间都已挂载（提交不需要工厂），兄弟行带需要新行并失败。
    #[component]
    fn NestedFaultBands() -> MountResult<MountPlan> {
        let store = Store::new();
        let rows = memo(move || store.rows(Filter::All));
        let armed = signal(false);
        view! {
            <view>
                <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                    let mut transaction = Transaction::new();
                    for index in 0..40 {
                        transaction = transaction.write(store.insert(format!("r{index}")));
                    }
                    transaction.finish()
                }}>"seed"</button>
                <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
                <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(40.0)}>
                    {move |group: RowView<TodoRow>| view! {
                        <view>
                            <text>{once(format!("g{}", group.key().raw()))}</text>
                            <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                                {move |item: RowView<TodoRow>| {
                                    if armed.get() {
                                        return Err(MountError::Component("item boom"));
                                    }
                                    view! {
                                        <text>{once(format!("i{}", item.key().raw()))}</text>
                                    }
                                }}
                            </For>
                        </view>
                    }}
                </For>
                <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                    {move |_item: RowView<TodoRow>| {
                        if armed.get() {
                            return Err(MountError::Component("c boom"));
                        }
                        view! { <text>"c"</text> }
                    }}
                </For>
            </view>
        }
    }

    #[test]
    fn a_nested_applied_band_is_repaired_in_its_own_refresh_round() {
        let mut app = Runtime::new();
        app.declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| {
                view! { <NestedFaultBands /> }
            })
        })
        .expect("declare the window");
        let window = app.show("main").expect("show the window");
        app.click_label("seed").expect("seed the rows");
        let snapshot = app.presentation_of(window).expect("snapshot");
        // O band，随后每个已挂载外层行一个 B band，最后是兄弟 C band。
        let outer = snapshot.row_bands()[0].key();
        let nested = snapshot.row_bands()[1 + 5].key();
        let sibling = snapshot.row_bands().last().expect("the sibling band").key();
        // 内层 band 的 id 总是大于外层；确认选择的是一个嵌套行带。
        assert!(
            nested > outer,
            "the chosen band is nested in the outer rows"
        );
        app.click_label("arm").expect("arm the shared fault");
        let failure = app
            .set_row_windows(
                window,
                &[
                    (outer, RowWindow::new(5, 10)),
                    (nested, RowWindow::new(5, 10)),
                    (sibling, RowWindow::new(35, 5)),
                ],
            )
            .expect_err("the sibling needs new rows from a failing factory");
        assert!(
            matches!(&failure, WindowError::Mount(MountError::FactoryFailed(_))),
            "unexpected failure: {failure:?}"
        );
        let requests = app.state.borrow().row_windows.clone();
        assert_eq!(
            requests.get(&nested).copied(),
            Some(RowWindow::new(5, 10)),
            "the nested band's request describes its committed window"
        );
        assert_eq!(
            requests.get(&outer).copied(),
            Some(RowWindow::new(5, 10)),
            "the outer band's request describes its committed window"
        );
        assert_eq!(
            requests.get(&sibling).copied(),
            None,
            "the failed sibling keeps its old window"
        );
        let snapshot = app.presentation_of(window).expect("snapshot");
        let nested_band = snapshot
            .row_bands()
            .iter()
            .find(|band| band.key() == nested)
            .expect("the nested band stays mounted");
        assert_eq!(nested_band.first_row(), 5);

        // 请求与已提交窗口一致后，普通刷新不会搬动任何行带。
        let report = app.refresh().expect("the ordinary refresh succeeds");
        assert!(
            report.is_ok(),
            "the ordinary refresh after the nested repair is clean: {:?}",
            report.errors()
        );
        let snapshot = app.presentation_of(window).expect("snapshot");
        assert_eq!(
            snapshot.row_bands()[0].first_row(),
            5,
            "the outer window stays where the failed batch left it"
        );
        assert_eq!(
            app.state.borrow().row_windows.get(&nested).copied(),
            Some(RowWindow::new(5, 10)),
            "the nested request is stable across an ordinary refresh"
        );
    }

    #[test]
    fn a_batch_with_a_duplicate_band_is_rejected() {
        let (mut app, window, bands) = two_band_fixture();
        let failure = app
            .set_row_windows(
                window,
                &[
                    (bands[0], RowWindow::new(4, 2)),
                    (bands[0], RowWindow::new(8, 2)),
                ],
            )
            .expect_err("a duplicate band is ambiguous");
        assert!(
            matches!(failure, WindowError::DuplicateRowBand),
            "unexpected failure: {failure:?}"
        );
        assert!(
            app.state.borrow().row_windows.is_empty(),
            "a duplicate band installs no requests"
        );
    }

    #[test]
    fn one_failed_band_rolls_back_every_band_in_the_batch() {
        let (mut app, window, bands) = two_band_fixture();
        app.click_label("arm").expect("arm the second factory");
        let failure = app
            .set_row_windows(
                window,
                &[
                    (bands[0], RowWindow::new(40, 10)),
                    (bands[1], RowWindow::new(35, 5)),
                ],
            )
            .expect_err("the second band's factory fails");
        assert!(
            matches!(
                &failure,
                WindowError::Mount(MountError::FactoryFailed(error))
                    if **error == MountError::Component("b boom")
            ),
            "unexpected failure: {failure:?}"
        );
        let snapshot = app.presentation_of(window).expect("snapshot");
        assert_eq!(
            snapshot.row_bands()[0].first_row(),
            0,
            "the committed first band is rolled back with the failed batch"
        );
        assert_eq!(
            count_labels(&app, window, "a "),
            32,
            "the first band's old rows are restored"
        );
        assert_eq!(
            app.texts()
                .iter()
                .filter(|text| text.as_str() == "m")
                .count(),
            32,
            "the restored rows evaluate their value bindings"
        );
        assert_eq!(snapshot.row_bands()[1].first_row(), 0);
        assert!(
            app.state.borrow().row_windows.is_empty(),
            "the rollback leaves no requests behind"
        );
        assert!(
            app.state.borrow().row_window_batch.is_none(),
            "the failed batch leaves no marker behind"
        );

        app.click_label("disarm")
            .expect("disarm the second factory");
        let report = app
            .set_row_windows(
                window,
                &[
                    (bands[0], RowWindow::new(40, 10)),
                    (bands[1], RowWindow::new(35, 5)),
                ],
            )
            .expect("the retried batch applies");
        assert!(
            report.is_ok(),
            "the retried batch reports no tree failure: {:?}",
            report.errors()
        );
        assert!(report.changed());
        let snapshot = app.presentation_of(window).expect("snapshot");
        assert_eq!(snapshot.row_bands()[0].first_row(), 40);
        assert_eq!(snapshot.row_bands()[1].first_row(), 35);
        assert_eq!(
            count_labels(&app, window, "b "),
            5,
            "the retried batch mounts the second band's new rows"
        );
    }

    /// 一个外层窗口化行，每行里面再挂一个窗口化 `For`。
    ///
    /// Todo facade 的 `Store::new()` 是同一个共享模型的句柄，因此内外两层
    /// 读同一份行集；行工厂只在内层挂文本，不会递归。
    #[component]
    fn NestedBandsHost() -> MountResult<MountPlan> {
        let store = Store::new();
        let rows = memo(move || store.rows(Filter::All));
        view! {
            <view>
                <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                    let mut transaction = Transaction::new();
                    for index in 0..26 {
                        transaction = transaction.write(store.insert(format!("r{index}")));
                    }
                    transaction.finish()
                }}>"seed"</button>
                <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(40.0)}>
                    {move |group: RowView<TodoRow>| view! {
                        <view>
                            <text>{once(format!("g{}", group.key().raw()))}</text>
                            <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                                {move |item: RowView<TodoRow>| view! {
                                    <text>{once(format!("i{}", item.key().raw()))}</text>
                                }}
                            </For>
                        </view>
                    }}
                </For>
            </view>
        }
    }

    #[test]
    fn a_batch_applies_nested_bands_without_rejecting_unmounted_inner_bands() {
        let mut app = Runtime::new();
        app.declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| {
                view! { <NestedBandsHost /> }
            })
        })
        .expect("declare the window");
        let window = app.show("main").expect("show the window");
        app.click_label("seed").expect("seed both levels");
        let snapshot = app.presentation_of(window).expect("snapshot");
        // 第一项是外层行带；其余按已挂载外层行的顺序排列内层行带。
        let total = snapshot.row_bands()[0].total_rows();
        assert_eq!(
            snapshot.row_bands().len(),
            1 + total,
            "one outer band and one inner band per mounted outer row"
        );
        let outer = snapshot.row_bands()[0].key();
        let leaving_inner = snapshot.row_bands()[1].key();
        let staying_inner = snapshot.row_bands()[3].key();

        let report = app
            .set_row_windows(
                window,
                &[
                    (outer, RowWindow::new(2, 4)),
                    // 外层窗口卸载第 0 行后，这个内层行带随行一起释放；它的
                    // 请求可以留在同一批里，不能因此拒绝整批。
                    (leaving_inner, RowWindow::new(0, 2)),
                    (staying_inner, RowWindow::new(5, 2)),
                ],
            )
            .expect("nested bands apply atomically");
        assert!(
            report.is_ok(),
            "the nested batch reports no tree failure: {:?}",
            report.errors()
        );
        assert!(report.changed());
        let snapshot = app.presentation_of(window).expect("snapshot");
        assert_eq!(snapshot.row_bands()[0].first_row(), 2);
        assert_eq!(
            snapshot.row_bands().len(),
            1 + 4,
            "only the surviving outer rows keep their inner bands"
        );
        let inner = snapshot
            .row_bands()
            .iter()
            .find(|band| band.key() == staying_inner)
            .expect("the surviving inner band stays mounted");
        assert_eq!(inner.first_row(), 5);
    }

    #[test]
    fn a_failed_batch_clears_focus_on_rows_it_remounted() {
        let (mut app, window, bands) = two_band_fixture();
        let snapshot = app.presentation_of(window).expect("snapshot");
        let label = snapshot
            .elements()
            .find_map(|element| {
                element
                    .label()
                    .filter(|label| label.starts_with("a "))
                    .map(str::to_owned)
            })
            .expect("the first band has a focusable row");
        app.focus(&label).expect("focus a row");
        let focused = app
            .presentation_of(window)
            .expect("snapshot")
            .focus()
            .expect("the row holds focus");
        app.click_label("arm").expect("arm the second factory");
        app.set_row_windows(
            window,
            &[
                (bands[0], RowWindow::new(40, 10)),
                (bands[1], RowWindow::new(35, 5)),
            ],
        )
        .expect_err("the second band's factory fails");
        // 已提交的行带被回滚刷新重挂：旧行身份不存在，焦点按行窗口卸载
        // 策略清除，而不是结算到相邻行或复活一个 Stale 节点。
        assert_eq!(
            app.presentation_of(window).expect("snapshot").focus(),
            None,
            "a failed batch never leaves focus on a remounted row"
        );
        assert_eq!(app.node_status(focused), NodeStatus::Stale);
        assert!(app.focused().is_none());
        app.focus(&label)
            .expect("the restored row is focusable again");
    }

    #[test]
    fn a_batch_clears_focus_that_leaves_its_window_instead_of_settling() {
        let (mut app, window, bands) = two_band_fixture();
        let snapshot = app.presentation_of(window).expect("snapshot");
        let focused_label = snapshot
            .elements()
            .find_map(|element| {
                element
                    .label()
                    .filter(|label| label.starts_with("a "))
                    .map(str::to_owned)
            })
            .expect("the first band has a focusable row");
        app.focus(&focused_label).expect("focus a row");
        assert!(app.focused().is_some());
        let report = app
            .set_row_windows(
                window,
                &[
                    (bands[0], RowWindow::new(40, 10)),
                    (bands[1], RowWindow::new(20, 5)),
                ],
            )
            .expect("the batch applies");
        assert!(
            report.is_ok(),
            "the clean batch reports no tree failure: {:?}",
            report.errors()
        );
        let snapshot = app.presentation_of(window).expect("snapshot");
        assert_eq!(
            snapshot.focus(),
            None,
            "a focused row that leaves the window is cleared, not reassigned"
        );
        assert!(app.focused().is_none());
    }

    #[component]
    fn PlainForHost() -> MountResult<MountPlan> {
        let store = Store::new();
        let rows = memo(move || store.rows(Filter::All));
        view! {
            <view>
                <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                    {move |_row: RowView<TodoRow>| view! { <text>"row"</text> }}
                </For>
            </view>
        }
    }

    #[test]
    fn a_band_without_a_row_height_is_not_a_window() {
        let mut app = Runtime::new();
        app.declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| {
                view! { <PlainForHost /> }
            })
        })
        .expect("declare the window");
        let window = app.show("main").expect("show the window");
        let band = {
            let state = app.state.borrow();
            *state
                .owner_bands
                .values()
                .flatten()
                .next()
                .expect("the plain for owns its band")
        };
        let failure = app
            .set_row_windows(window, &[(band, RowWindow::new(0, 4))])
            .expect_err("a non-windowed band is not addressable");
        assert!(
            matches!(failure, WindowError::Stale),
            "unexpected failure: {failure:?}"
        );
    }

    #[component]
    fn EqualWriteHost() -> MountResult<MountPlan> {
        let store = Store::new();
        let rows = memo(move || store.rows(Filter::All));
        view! {
            <view>
                <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                    Transaction::new().write(store.insert("row")).finish()
                }}>"seed"</button>
                <button aria:label="equal" on:click={move || -> Result<(), WriteError> {
                    if let Some(id) = store.keys(Filter::All).into_iter().next() {
                        Transaction::new()
                            .write(store.set_title(id, "row"))
                            .write(store.set_completed(id, false))
                            .write(store.reorder(&[id]))
                            .finish()?;
                    }
                    Ok(())
                }}>"equal"</button>
                <button aria:label="change" on:click={move || -> Result<(), WriteError> {
                    if let Some(id) = store.keys(Filter::All).into_iter().next() {
                        Transaction::new().write(store.set_title(id, "changed")).finish()?;
                    }
                    Ok(())
                }}>"change"</button>
                <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                    {move |row: RowView<TodoRow>| view! {
                        <text>{store.title(row.key())}</text>
                    }}
                </For>
            </view>
        }
    }

    #[test]
    fn equal_store_writes_do_not_bump_field_or_row_dependencies() {
        use crate::context::filter_slot;

        let mut app = Runtime::new();
        app.declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| {
                view! { <EqualWriteHost /> }
            })
        })
        .expect("declare the window");
        let window = app.show("main").expect("show the window");
        app.click_label("seed").expect("seed the row");
        let (id, row, runtime, store) = {
            let state = app.state.borrow();
            let row = state.todo_store.ids()[0];
            let id = state.todo_store.key_of(row).expect("todo row");
            (id, row, state.id, state.todo_store.id())
        };
        assert!(app.texts().iter().any(|text| text == "row"));

        let (view_key, store_key) = crate::context::install(&app.state, || {
            let model = app.state.borrow().todo_store.clone();
            let view: crate::store::Field<String> =
                crate::store::RowStoreField::field(&model, row, crate::store::TITLE_FIELD);
            let store = crate::store::Store::new();
            (view.field_key(), store.title(id).field_key())
        });
        assert_eq!(
            view_key, store_key,
            "RowView::field and Store::title share one Todo field key"
        );

        let title = crate::node::FieldKey::new(
            runtime,
            store,
            Some(row),
            crate::store::TITLE_FIELD,
            Some(id),
        );
        let completed = crate::node::FieldKey::new(
            runtime,
            store,
            Some(row),
            crate::store::COMPLETED_FIELD,
            Some(id),
        );
        let fields = [DepKey::Field(title), DepKey::Field(completed)];
        let rows = [
            DepKey::Rows(filter_slot(Filter::All)),
            DepKey::Rows(filter_slot(Filter::Active)),
            DepKey::Rows(filter_slot(Filter::Completed)),
        ];
        let before: Vec<u64> = {
            let state = app.state.borrow();
            fields
                .iter()
                .chain(rows.iter())
                .map(|key| state.write_epochs.get(key).copied().unwrap_or(0))
                .collect()
        };
        let revision = app.presentation_revision_of(window).expect("revision");
        let attempts = {
            let state = app.state.borrow();
            [
                state.field_write_epoch(title),
                state.field_write_epoch(completed),
            ]
        };
        let io_writes = app.counters().io_writes;

        app.click_label("equal").expect("equal writes are allowed");
        {
            let state = app.state.borrow();
            let after: Vec<u64> = fields
                .iter()
                .chain(rows.iter())
                .map(|key| state.write_epochs.get(key).copied().unwrap_or(0))
                .collect();
            assert_eq!(after, before, "equal writes bump no field or row epoch");
            assert!(
                state.field_write_epoch(title) > attempts[0],
                "the title write attempt is still recorded"
            );
            assert!(
                state.field_write_epoch(completed) > attempts[1],
                "the completed write attempt is still recorded"
            );
        }
        assert_eq!(
            app.counters().io_writes,
            io_writes,
            "equal writes are not io writes"
        );
        assert_eq!(
            app.presentation_revision_of(window).expect("revision"),
            revision,
            "equal writes change nothing visible"
        );

        app.click_label("change").expect("real title write");
        assert!(app.presentation_revision_of(window).expect("revision") > revision);
        assert_eq!(
            app.counters().io_writes,
            io_writes + 1,
            "a real write counts once"
        );
        assert!(app.texts().iter().any(|text| text == "changed"));
    }

    #[component]
    fn WriteCountingHost() -> MountResult<MountPlan> {
        let store = Store::new();
        view! {
            <view>
                <button aria:label="two-inserts" on:click={move || -> Result<(), WriteError> {
                    Transaction::new()
                        .write(store.insert("a"))
                        .write(store.insert("b"))
                        .finish()
                }}>"two"</button>
                <button aria:label="empty-clear" on:click={move || -> Result<(), WriteError> {
                    Transaction::new().write(store.clear_completed()).finish()
                }}>"clear"</button>
            </view>
        }
    }

    #[test]
    fn a_transaction_counts_each_effective_write() {
        let mut app = Runtime::new();
        app.mount(|| view! { <WriteCountingHost /> })
            .expect("mount");

        let before = app.counters();
        app.click_label("two-inserts").expect("two inserts");
        let after = app.counters();
        assert_eq!(
            after.io_writes - before.io_writes,
            2,
            "each insert is one write"
        );
        assert_eq!(
            after.commits - before.commits,
            1,
            "one transaction commits once"
        );

        let before = app.counters();
        app.click_label("empty-clear").expect("nothing to clear");
        let after = app.counters();
        assert_eq!(
            after.io_writes, before.io_writes,
            "an empty clear batch writes nothing"
        );
    }

    fn first_for(state: &State, nodes: &[MountedNode]) -> Option<u32> {
        for node in nodes {
            match node {
                MountedNode::Text(_) => {}
                MountedNode::Element(id) => {
                    if let Some(found) = first_for(state, &state.elements[*id].children) {
                        return Some(found);
                    }
                }
                MountedNode::Component(id) => {
                    if let Some(found) = first_for(state, &state.components[*id].children) {
                        return Some(found);
                    }
                }
                MountedNode::Show(payload) => {
                    let show = state.nodes.show(*payload);
                    if let Some(branch) = &show.active
                        && let Some(found) = first_for(state, &branch.children)
                    {
                        return Some(found);
                    }
                }
                MountedNode::For(payload) => return Some(*payload),
            }
        }
        None
    }

    #[test]
    fn duplicate_attribute_and_style_declarations_keep_one_live_slot() {
        let mut app = Runtime::new();
        app.declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| {
                Ok(MountPlan::new(vec![
                    element(
                        "view",
                        vec![attr("role", "a"), attr("role", "b")],
                        vec![child("dup")],
                    ),
                    styled_element(
                        "view",
                        Vec::new(),
                        &[],
                        vec![
                            style_color(once(Color::Literal([1, 2, 3, 255]))),
                            style_color(once(Color::Literal([9, 8, 7, 255]))),
                        ],
                        Vec::new(),
                    ),
                ]))
            })
        })
        .expect("declare the window");
        let window = app.show("main").expect("show the window");
        {
            let state = app.state.borrow();
            let tree = state
                .trees
                .get(&TreeSlot::Window("main"))
                .expect("the window tree");
            let MountedNode::Element(bound) = tree.nodes[0] else {
                panic!("the first node is the bound element");
            };
            assert_eq!(
                state.element_attrs(bound).len(),
                1,
                "duplicate attribute declarations collapse into one"
            );
            assert_eq!(
                state.element_attr_text(bound, "role"),
                Some("b"),
                "the last attribute declaration wins"
            );
            let MountedNode::Element(styled) = tree.nodes[1] else {
                panic!("the second node is the styled element");
            };
            let styles = state.element_inline_styles(styled);
            assert_eq!(
                styles.len(),
                1,
                "duplicate style declarations collapse into one"
            );
            let table = state
                .element_binding_table(styled)
                .expect("the styled element's binding table");
            assert_eq!(
                table.inline_style(styles[0].binding),
                Some(StyleValue::Color(Color::Literal([9, 8, 7, 255]))),
                "the last style declaration wins"
            );
            assert_eq!(
                live_binding_slots(&app),
                3,
                "role, one text and one style slot stay live"
            );
        }

        app.close_window(window).expect("close the window");
        assert!(
            app.state.borrow().nodes.binding_tables.is_empty(),
            "the retired tree returned every slot before its table was dropped"
        );
    }

    #[component]
    fn PanicShow() -> MountResult<MountPlan> {
        let then =
            ChildrenFactory::from(|| -> MountResult<MountPlan> { panic!("show factory boom") });
        Ok(MountPlan::new(vec![zenui::view::show(
            once(true),
            then,
            None,
        )]))
    }

    #[component]
    fn PanicFor() -> MountResult<MountPlan> {
        let store = Store::new();
        let failing: Memo<RowSet> = memo(|| panic!("for memo boom"));
        view! {
            <For each={failing} store={store} key={|row: &TodoRow| row.id}>
                {move |_row: RowView<TodoRow>| view! { <text>"row"</text> }}
            </For>
        }
    }

    #[test]
    fn a_show_factory_panic_at_mount_is_a_contained_mount_error() {
        let mut app = Runtime::new();
        let error = app
            .mount(|| view! { <PanicShow /> })
            .expect_err("the factory panic fails the mount");
        assert!(matches!(error, MountError::Panic(_)));
        let state = app.state.borrow();
        assert!(
            state.nodes.binding_tables.is_empty(),
            "the failed mount drops its binding table"
        );
        assert_eq!(state.nodes.live(), 0, "no node stays live");
        assert_eq!(
            state.nodes.aux.binding_lists.live(),
            0,
            "no binding list stays live"
        );
    }

    #[test]
    fn a_for_source_panic_at_mount_is_a_typed_fault() {
        let mut app = Runtime::new();
        app.mount(|| view! { <PanicFor /> })
            .expect("the source fault does not fail the mount");
        let report = app.refresh().expect("refresh reports the source fault");
        assert!(
            report.is_ok(),
            "a typed binding fault is not a failed tree: {:?}",
            report.errors()
        );
        assert!(
            report.faults().contains(&ReadFault::ComputedPanicked),
            "the For source fault is typed: {:?}",
            report.faults()
        );
        assert_eq!(
            app.for_items().len(),
            0,
            "a faulting source mounts an empty committed row set"
        );
        assert!(
            !app.state.borrow().nodes.binding_tables.is_empty(),
            "the mounted tree keeps its binding table"
        );
    }

    #[test]
    fn a_root_mount_fault_releases_root_text_slots() {
        let mut app = Runtime::new();
        let error = app
            .mount(|| {
                let value = signal(0u32);
                let _derived: Memo<u32> = memo(move || value.get() + 1);
                value.set(1);
                Ok(MountPlan::new(vec![child("root text")]))
            })
            .expect_err("an idle-phase write is a context fault");
        assert!(matches!(error, MountError::Context { .. }));
        {
            let state = app.state.borrow();
            assert!(
                state.nodes.binding_tables.is_empty(),
                "the faulted root mount drops its binding table"
            );
            assert_eq!(state.nodes.live(), 0, "the root text node is released");
        }
        assert_eq!(
            app.live_signals(),
            0,
            "the failed mount releases owner-0 signals"
        );
        assert_eq!(
            app.live_memos(),
            0,
            "the failed mount releases owner-0 memos"
        );
    }

    #[component]
    fn BrokenSibling() -> MountResult<MountPlan> {
        Err(MountError::Component("broken sibling"))
    }

    #[component]
    fn PatchLeakHost() -> MountResult<MountPlan> {
        let open = signal(true);
        view! {
            <view>
                <Show when={open}><text>"branch"</text></Show>
                <BrokenSibling />
            </view>
        }
    }

    #[test]
    fn a_failed_mount_rolls_back_the_patches_of_its_mounted_siblings() {
        let mut app = Runtime::new();
        let error = app
            .mount(|| view! { <PatchLeakHost /> })
            .expect_err("the sibling fails the mount");
        assert!(matches!(error, MountError::Component("broken sibling")));
        let mut state = app.state.borrow_mut();
        assert!(
            state.binding_patches.take().is_empty(),
            "no patch survives for a released mount"
        );
        assert!(
            state.nodes.binding_tables.is_empty(),
            "the failed mount drops its binding table"
        );
    }

    #[test]
    fn a_failed_window_mount_rolls_back_its_patches() {
        let mut app = Runtime::new();
        app.declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| {
                view! { <PatchLeakHost /> }
            })
        })
        .expect("declare the window");
        let error = app
            .show("main")
            .expect_err("the sibling fails the window mount");
        assert!(matches!(
            error,
            WindowError::Mount(MountError::Component("broken sibling"))
        ));
        let mut state = app.state.borrow_mut();
        assert!(
            state.binding_patches.take().is_empty(),
            "no patch survives for a released window mount"
        );
        assert!(
            state.nodes.binding_tables.is_empty(),
            "the failed window mount drops its binding table"
        );
    }

    #[component]
    fn StyledFaultHost() -> MountResult<MountPlan> {
        let width = signal(px(10.0));
        view! { <button aria:label="styled" style:width={width}>"styled"</button> }
    }

    fn styled_width(app: &Runtime) -> Option<StyleValue> {
        let snapshot = app.presentation().expect("snapshot");
        snapshot
            .find_label("styled")
            .expect("the styled element")
            .styles()
            .iter()
            .find(|declaration| declaration.property() == Property::Width)
            .map(|declaration| declaration.value())
    }

    /// 找到带 `aria:label` 的元素并释放它 `style:width` 的来源。
    fn dispose_width_source(app: &Runtime, clear_current: bool) {
        let mut state = app.state.borrow_mut();
        let element = (0..state.elements.len())
            .find(|element| state.element_attr_text(*element, "aria:label") == Some("styled"))
            .expect("the styled element");
        let tree = state
            .element_tree(element)
            .expect("the element belongs to a tree");
        let binding = state
            .element_inline_styles(element)
            .iter()
            .find(|style| style.property == Property::Width)
            .expect("the width declaration")
            .binding;
        let slot = state
            .nodes
            .binding_table_mut(tree)
            .slot_mut::<Length>(binding)
            .expect("the width slot");
        let ReadSlot::Signal(source) = slot.source else {
            panic!("the width is bound to a signal");
        };
        if clear_current {
            slot.current = None;
            slot.fault = None;
        }
        state
            .signals
            .get_mut(source.id as usize)
            .expect("the width signal")
            .disposed = true;
        // 复刻生产释放路径：卸载消费者边并让绑定重新求值。
        state.detach_source_consumers(DepKey::Signal(source.id));
    }

    #[test]
    fn a_style_slot_keeps_its_last_committed_value_after_a_source_fault() {
        let mut app = Runtime::new();
        app.mount(|| view! { <StyledFaultHost /> }).expect("mount");
        assert_eq!(
            styled_width(&app),
            Some(StyleValue::Length(px(10.0))),
            "the mounted style is committed"
        );

        dispose_width_source(&app, false);
        let report = app.refresh().expect("refresh reports the fault");
        assert!(
            report.is_ok(),
            "a typed binding fault is not a failed tree: {:?}",
            report.errors()
        );
        assert!(
            report
                .faults()
                .iter()
                .any(|fault| matches!(fault, ReadFault::Disposed)),
            "the disposed style source is a typed fault: {:?}",
            report.faults()
        );
        assert_eq!(
            styled_width(&app),
            Some(StyleValue::Length(px(10.0))),
            "a later failure keeps the last committed style"
        );
    }

    #[test]
    fn a_first_style_failure_uses_the_intrinsic_default() {
        let mut app = Runtime::new();
        app.mount(|| view! { <StyledFaultHost /> }).expect("mount");
        dispose_width_source(&app, true);

        let report = app.refresh().expect("refresh reports the fault");
        assert!(
            report.is_ok(),
            "a typed binding fault is not a failed tree: {:?}",
            report.errors()
        );
        assert!(
            report
                .faults()
                .iter()
                .any(|fault| matches!(fault, ReadFault::Disposed)),
            "the disposed style source is a typed fault: {:?}",
            report.faults()
        );
        assert_eq!(
            styled_width(&app),
            None,
            "a first failure falls back to the intrinsic default instead of a value"
        );
    }

    #[test]
    fn a_first_failed_for_evaluation_mounts_an_empty_row_set() {
        let mut app = Runtime::new();
        app.mount(|| view! { <ForHost /> }).expect("mount");
        assert!(app.for_items().is_empty());

        {
            let mut state = app.state.borrow_mut();
            let tree_key = state.arena_trees[&TreeSlot::Root];
            let payload = {
                let tree = state.trees.get(&TreeSlot::Root).expect("root tree");
                first_for(&state, &tree.nodes).expect("the For node")
            };
            let MountedForRows::Read(binding) = state.nodes.for_node(payload).rows else {
                panic!("the For is bound to a memo");
            };
            let slot = state
                .nodes
                .binding_table_mut(tree_key)
                .slot_mut::<RowSet>(binding)
                .expect("the For binding slot");
            let ReadSlot::Memo(source) = slot.source else {
                panic!("For is bound to a memo");
            };
            // 注入“首次求值前源已释放”：没有最后值，也没有可重算的 compute。
            slot.current = None;
            slot.fault = None;
            let memo = state
                .memos
                .get_mut(source.id as usize)
                .expect("the For memo cell");
            memo.disposed = true;
            memo.compute = None;
            memo.value = None;
            memo.dirty = true;
            memo.poisoned = None;
            state.detach_source_consumers(DepKey::Memo(source.id));
        }

        let report = app.refresh().expect("refresh");
        assert!(
            report.is_ok(),
            "a typed binding fault is not a failed tree: {:?}",
            report.errors()
        );
        assert!(
            app.for_items().is_empty(),
            "a source that never produced rows mounts an empty row set"
        );
        assert!(
            report
                .faults()
                .iter()
                .any(|fault| matches!(fault, ReadFault::Disposed)),
            "the disposed For source is a typed fault: {:?}",
            report.faults()
        );
    }

    #[test]
    fn a_disposed_for_source_keeps_the_committed_rows() {
        let mut app = Runtime::new();
        app.mount(|| view! { <ForHost /> }).expect("mount");
        app.click_label("Seed").expect("seed the rows");
        assert_eq!(app.for_items().len(), 2);

        {
            let mut state = app.state.borrow_mut();
            let tree_key = state.arena_trees[&TreeSlot::Root];
            let payload = {
                let tree = state.trees.get(&TreeSlot::Root).expect("root tree");
                first_for(&state, &tree.nodes).expect("the For node")
            };
            let MountedForRows::Read(binding) = state.nodes.for_node(payload).rows else {
                panic!("the For is bound to a memo");
            };
            let slot = state
                .nodes
                .binding_table_mut(tree_key)
                .slot_mut::<RowSet>(binding)
                .expect("the For binding slot");
            let ReadSlot::Memo(source) = slot.source else {
                panic!("For is bound to a memo");
            };
            // 槽位没有最后值，但已提交投影仍在：失败帧必须保留它。
            slot.current = None;
            slot.fault = None;
            state.memos[source.id as usize].disposed = true;
            state.detach_source_consumers(DepKey::Memo(source.id));
        }

        let report = app
            .refresh()
            .expect("a fault keeps the committed rows and reports the fault");
        assert!(
            report.is_ok(),
            "a typed binding fault is not a failed tree: {:?}",
            report.errors()
        );
        assert!(
            report
                .faults()
                .iter()
                .any(|fault| matches!(fault, ReadFault::Disposed)),
            "the disposed source is still reported: {:?}",
            report.faults()
        );
        assert_eq!(
            app.for_items().len(),
            2,
            "a source fault keeps the last committed rows"
        );
    }

    #[test]
    fn a_faulting_for_source_keeps_the_committed_projection() {
        let mut app = Runtime::new();
        app.mount(|| view! { <FaultFallbackHost /> })
            .expect("mount");
        app.click_label("seed").expect("seed a");
        let report = app
            .click_label("duplicate")
            .expect("the duplicate key failure is contained");
        assert_eq!(
            report.errors(),
            [TurnError::Reactive(ReactiveError::DuplicateKey)]
        );
        assert_eq!(
            app.for_items().len(),
            1,
            "the rejected frame kept the old mapping"
        );

        {
            let mut state = app.state.borrow_mut();
            let tree_key = state.arena_trees[&TreeSlot::Root];
            let payload = {
                let tree = state.trees.get(&TreeSlot::Root).expect("root tree");
                first_for(&state, &tree.nodes).expect("the For node")
            };
            let MountedForRows::Read(binding) = state.nodes.for_node(payload).rows else {
                panic!("the For is bound to a memo");
            };
            let memo_id = {
                let slot = state
                    .nodes
                    .binding_table_mut(tree_key)
                    .slot_mut::<RowSet>(binding)
                    .expect("the For binding slot");
                let ReadSlot::Memo(source) = slot.source else {
                    panic!("For is bound to a memo");
                };
                source.id as usize
            };
            // 修复 b 的键，并在同一帧让源失效：失败帧不能把拟议行集变成已提交顺序。
            let b = state.todo_store.ids()[1];
            state
                .todo_store
                .update(b, |row| row.title = String::from("bb"))
                .expect("heal b");
            state.memos[memo_id].disposed = true;
            state.detach_source_consumers(DepKey::Memo(memo_id as u32));
        }

        let report = app.refresh().expect("a fault keeps the committed rows");
        assert!(
            report.is_ok(),
            "a typed binding fault is not a failed tree: {:?}",
            report.errors()
        );
        assert!(
            report
                .faults()
                .iter()
                .any(|fault| matches!(fault, ReadFault::Disposed)),
            "the disposed source is still reported: {:?}",
            report.faults()
        );
        assert_eq!(
            app.for_items().len(),
            1,
            "the never-committed b row must not mount"
        );
        let rows: Vec<String> = app
            .texts()
            .into_iter()
            .filter(|text| text.starts_with("row "))
            .collect();
        assert_eq!(rows, vec!["row a"]);
    }
}

#[cfg(test)]
mod turn_budget_tests {
    #![allow(unused_braces)]

    use super::*;
    use crate::prelude::*;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    /// 值析构 panic：信号槽释放时会穿过生命周期入口。
    #[derive(Clone, PartialEq)]
    struct PanicOnDrop;

    impl Drop for PanicOnDrop {
        fn drop(&mut self) {
            panic!("signal value drop boom");
        }
    }

    #[component]
    fn PanicDropWindow(slot: Rc<RefCell<Option<Signal<PanicOnDrop>>>>) -> MountResult<MountPlan> {
        *slot.borrow_mut() = Some(signal(PanicOnDrop));
        view! { <text>"panic drop"</text> }
    }

    #[test]
    fn direct_primitives_reject_reentry_during_an_event_turn() {
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view>
                    <button aria:label="go" on:click={|| {}}>"Go"</button>
                </view>
            }
        })
        .expect("mount");
        let node = app
            .presentation()
            .expect("snapshot")
            .find_label("go")
            .expect("the button")
            .id();

        app.state.borrow_mut().phase = Phase::Event;
        assert_eq!(
            app.click_node(node),
            Err(DispatchError::Reentrant),
            "a direct primitive cannot run inside an active turn"
        );
        assert_eq!(app.change_node(node, true), Err(DispatchError::Reentrant));
        app.state.borrow_mut().phase = Phase::Idle;
        app.click_node(node).expect("an Idle entry is legal");
    }

    #[test]
    fn a_handler_loop_cannot_queue_more_than_the_request_budget() {
        #[component]
        fn Probe(
            window: WindowCtx,
            accepted: Rc<Cell<u32>>,
            rejected: Rc<Cell<u32>>,
        ) -> MountResult<MountPlan> {
            let click_accepted = accepted.clone();
            let click_rejected = rejected.clone();
            view! {
                <view>
                    <button
                        aria:label="shower"
                        on:click={move || {
                            for _ in 0..100 {
                                match window.request_show("details") {
                                    Ok(()) => {
                                        click_accepted.set(click_accepted.get() + 1);
                                    }
                                    Err(WindowError::BudgetExceeded) => {
                                        click_rejected.set(click_rejected.get() + 1);
                                    }
                                    Err(_) => {}
                                }
                            }
                        }}
                    >"Show"</button>
                </view>
            }
        }

        let accepted = Rc::new(Cell::new(0));
        let rejected = Rc::new(Cell::new(0));
        let mut app = Runtime::new();
        app.declare_windows({
            let accepted = accepted.clone();
            let rejected = rejected.clone();
            move |catalog| {
                let accepted = accepted.clone();
                let rejected = rejected.clone();
                catalog.window(WindowSpec::new("main").primary(), move |window| {
                    let accepted = accepted.clone();
                    let rejected = rejected.clone();
                    view! {
                        <Probe window={window} accepted={accepted} rejected={rejected} />
                    }
                })?;
                catalog.window(WindowSpec::new("details"), |_| view! { <view /> })
            }
        })
        .expect("declare the windows");
        let main = app.show("main").expect("show main");
        let report = app.click_label("shower").expect("the click turn");
        assert!(
            report
                .errors()
                .iter()
                .any(|error| matches!(error, TurnError::BudgetExceeded(_))),
            "the overflow is a turn diagnostic: {:?}",
            report.errors()
        );
        assert_eq!(report.errors().len(), 1, "one budget error per turn");
        assert_eq!(accepted.get(), 64, "the first 64 requests are accepted");
        assert_eq!(
            rejected.get(),
            36,
            "the remaining requests are typed errors"
        );
        app.apply_window_requests()
            .expect("settle the accepted requests");
        assert!(app.window_alive(main));
        assert!(
            app.windows()
                .iter()
                .any(|info| info.spec.key() == "details"),
            "the accepted requests still open the window"
        );
    }

    #[test]
    fn nested_intents_run_after_the_outer_turn_in_fifo_order() {
        let log = Rc::new(std::cell::RefCell::new(Vec::new()));
        let root_log = log.clone();
        let a_log = log.clone();
        let b_log = log.clone();
        let mut app = Runtime::new();
        app.mount(move || {
            let root_log = root_log.clone();
            let a_log = a_log.clone();
            let b_log = b_log.clone();
            view! {
                <view>
                    <button
                        aria:label="root"
                        on:click={move || root_log.borrow_mut().push("root")}
                    >"Root"</button>
                    <button
                        aria:label="a"
                        on:click={move || a_log.borrow_mut().push("a")}
                    >"A"</button>
                    <button
                        aria:label="b"
                        on:click={move || b_log.borrow_mut().push("b")}
                    >"B"</button>
                </view>
            }
        })
        .expect("mount");
        let snapshot = app.presentation().expect("snapshot");
        let a = snapshot.find_label("a").expect("a").id();
        let b = snapshot.find_label("b").expect("b").id();

        // 模拟处理器内再次派发：turn 不是 Idle 时 Intent 进入 FIFO 队列。
        app.state.borrow_mut().phase = Phase::Event;
        app.dispatch_intent(Intent::click(a))
            .expect("queue the first intent");
        app.dispatch_intent(Intent::click(b))
            .expect("queue the second intent");
        app.state.borrow_mut().phase = Phase::Idle;

        app.click_label("root").expect("the outer click turn");
        assert_eq!(
            *log.borrow(),
            ["root", "a", "b"],
            "queued intents run after the outer turn in FIFO order"
        );
    }

    #[test]
    fn an_abandoned_direct_turn_keeps_intents_queued_by_an_earlier_delivery_batch() {
        let runs = Rc::new(Cell::new(0_u32));
        let click_runs = runs.clone();

        let mut app = Runtime::new();
        app.mount(move || {
            view! {
                <view aria:label="container">
                    <button aria:label="root" on:click={|| {}}>"Root"</button>
                    <button
                        aria:label="queued"
                        on:click={move || click_runs.set(click_runs.get() + 1)}
                    >"Queued"</button>
                </view>
            }
        })
        .expect("mount the queued-intent probe");

        let snapshot = app.presentation().expect("snapshot");
        let queued = snapshot.find_label("queued").expect("queued button").id();
        let container = snapshot.find_label("container").expect("container").id();

        // 模拟一个在批次末 drain 之前中止的 Delivery 批次：`drive_tasks`
        // 会在 `finish_delivery_turn` 之后 drain，但进程级中断或测试注入
        // 可以留下队列项。被放弃的直接原语只能结束自己的 turn，不能连带
        // 清掉这些 Intent。
        {
            let mut state = app.state.borrow_mut();
            state.begin_turn();
            state.phase = Phase::Delivery;
        }
        app.dispatch_intent(Intent::click(queued))
            .expect("queue the intent in the delivery batch");
        app.state.borrow_mut().phase = Phase::Idle;
        let errors = app.state.borrow_mut().finish_delivery_turn();
        assert!(
            errors.is_empty(),
            "the simulated delivery batch has no errors: {errors:?}"
        );

        // 提前返回的直接原语只结束自己的 turn，不能连带清掉上一批的 Intent。
        let error = app
            .click_node(container)
            .expect_err("a plain container has no direct click handler");
        assert!(
            matches!(error, DispatchError::WrongKind { node, .. } if node == container),
            "the container is rejected as a wrong kind: {error:?}"
        );
        assert_eq!(
            runs.get(),
            0,
            "the abandoned turn did not run the queued intent"
        );

        // 下一次带收尾报告的 turn 仍然 drain 那个 Intent，且只执行一次。
        app.click_label("root").expect("the finishing turn");
        assert_eq!(
            runs.get(),
            1,
            "the delivery-batch intent is not silently dropped"
        );
        app.click_label("root").expect("a later turn");
        assert_eq!(runs.get(), 1, "the queued intent runs exactly once");
    }

    #[component]
    fn QueuedBombHost() -> MountResult<MountPlan> {
        let armed = signal(false);
        let bomb = memo(move || {
            if armed.get() {
                panic!("queued boom");
            }
            String::from("ok")
        });
        view! {
            <view>
                <button aria:label="root" on:click={|| {}}>"Root"</button>
                <button aria:label="arm" on:click={move || armed.set(true)}>"Arm"</button>
                <text>{bomb}</text>
            </view>
        }
    }

    #[test]
    fn a_queued_intent_reports_its_binding_faults_in_the_outer_turn() {
        let mut app = Runtime::new();
        app.mount(|| view! { <QueuedBombHost /> }).expect("mount");
        assert!(app.texts().iter().any(|text| text == "ok"));
        let arm = app
            .presentation()
            .expect("snapshot")
            .find_label("arm")
            .expect("arm button")
            .id();

        // 模拟处理器内再次派发：turn 不是 Idle 时 Intent 进入 FIFO 队列。
        app.state.borrow_mut().phase = Phase::Event;
        app.dispatch_intent(Intent::click(arm))
            .expect("queue the intent");
        app.state.borrow_mut().phase = Phase::Idle;

        let report = app.click_label("root").expect("the outer click turn");
        assert!(
            report
                .errors()
                .iter()
                .any(|error| matches!(error, TurnError::FieldFault(ReadFault::ComputedPanicked))),
            "a queued intent owns its own turn's binding fault: {:?}",
            report.errors()
        );
        assert!(
            app.texts().iter().any(|text| text == "ok"),
            "the queued turn keeps the last committed text"
        );
    }

    #[test]
    fn a_contained_value_drop_restores_the_diagnostic_window() {
        let slot: Rc<RefCell<Option<Signal<PanicOnDrop>>>> = Rc::new(RefCell::new(None));
        let mut app = Runtime::new();
        app.declare_windows({
            let slot = Rc::clone(&slot);
            move |catalog| {
                let slot = Rc::clone(&slot);
                catalog.window(WindowSpec::new("main").primary(), move |_| {
                    let slot = Rc::clone(&slot);
                    view! { <PanicDropWindow slot={slot} /> }
                })?;
                Ok(())
            }
        })
        .expect("declare the window");
        let window = app.show("main").expect("show the window");
        assert!(slot.borrow().is_some(), "the window owns the value");

        // 关闭释放 signal 槽位；值析构 panic 由释放批次收敛（#399），
        // close 正常返回。无论收尾路径如何，诊断归属都不能把 "main"
        // 永久留在 diagnostic_window。
        app.close_window(window)
            .expect("the value destructor panic is contained by the close");
        assert!(
            app.take_diagnostics().iter().any(|diagnostic| matches!(
                diagnostic,
                crate::RuntimeDiagnostic::CleanupPanicked(panic)
                    if panic.message() == "signal value drop boom"
            )),
            "the contained destructor panic is reported as a cleanup diagnostic"
        );
        assert_eq!(
            app.state.borrow().diagnostic_window,
            None,
            "the close does not leave its window key behind"
        );
    }

    /// 关闭的 cleanup 返回 typed `CreationError`（Err 路径，不是 panic）时，
    /// 生命周期入口也要恢复诊断归属。
    #[test]
    fn a_close_cleanup_creation_error_restores_the_diagnostic_window() {
        let mut app = Runtime::new();
        app.declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| {
                on_cleanup(|| {
                    let _rejected = signal(1_u32);
                });
                view! { <view /> }
            })?;
            Ok(())
        })
        .expect("declare the window");
        let window = app.show("main").expect("show the window");

        let error = app
            .close_window(window)
            .expect_err("the cleanup creation rejection is reported");
        assert!(
            matches!(error, WindowError::Creation(CreationError::Cleanup)),
            "unexpected close error: {error:?}"
        );
        assert!(
            !app.window_alive(window),
            "the window is released despite the typed cleanup error"
        );
        assert_eq!(
            app.state.borrow().diagnostic_window,
            None,
            "the typed close error does not leave its window key behind"
        );
    }
}

#[cfg(test)]
mod handler_drain_tests {
    #![allow(unused_braces)]

    use super::*;
    use crate::prelude::*;
    use std::cell::Cell;
    use std::rc::Rc;

    /// 排队 Intent 的探针：run 计一次，write 可见地改值，input 可配置 panic。
    #[component]
    fn DrainProbe(runs: Rc<Cell<u32>>, panic_input: Rc<Cell<bool>>) -> MountResult<MountPlan> {
        let draft = signal(String::from("abc"));
        let shown = memo(move || draft.get());
        let run_runs = runs.clone();
        let input_panic = panic_input.clone();
        let write_draft = draft;
        view! {
            <view>
                <text>{shown}</text>
                <text-input
                    aria:label="editor"
                    value={draft}
                    on:input={move |next: String| {
                        if input_panic.get() {
                            panic!("input boom");
                        }
                        draft.set(next);
                    }}
                />
                <button aria:label="run" on:click={move || {
                    run_runs.set(run_runs.get() + 1);
                }}>"Run"</button>
                <button aria:label="write" on:click={move || {
                    write_draft.set(String::from("xyz"));
                }}>"Write"</button>
                <button aria:label="fail" on:click={move || -> Result<(), HandlerError> {
                    Err(HandlerError::new("queued fail"))
                }}>"Fail"</button>
                <button aria:label="panic" on:click={move || -> () {
                    panic!("queued panic");
                }}>"Panic"</button>
            </view>
        }
    }

    fn mounted_probe() -> (Runtime, Rc<Cell<u32>>, Rc<Cell<bool>>) {
        let runs = Rc::new(Cell::new(0));
        let panic_input = Rc::new(Cell::new(false));
        let mut app = Runtime::new();
        app.mount({
            let runs = runs.clone();
            let panic_input = panic_input.clone();
            move || view! { <DrainProbe runs={runs} panic_input={panic_input} /> }
        })
        .expect("mount the drain probe");
        (app, runs, panic_input)
    }

    fn node_id(app: &Runtime, label: &str) -> NodeId {
        app.presentation()
            .expect("snapshot")
            .find_label(label)
            .unwrap_or_else(|| panic!("label {label}"))
            .id()
    }

    /// 内部状态机用例：公开 API 当前没有“处理器内再次派发 Intent”的入口，
    /// 因此这里直接设置 phase 来填充队列。它固定 `drain_queued_intents` 的
    /// 实现契约，不冒充公开路径证据；公开可达的排队通道（窗口请求 FIFO、
    /// 关闭回复、Delivery 批次）由 `tests/multi_window.rs`、
    /// `tests/close_confirmation.rs` 与 `tests/tasks.rs` 覆盖。
    fn queue_intent(app: &mut Runtime, intent: Intent) {
        app.state.borrow_mut().phase = Phase::Event;
        app.dispatch_intent(intent).expect("queue the intent");
        app.state.borrow_mut().phase = Phase::Idle;
    }

    #[test]
    fn a_text_edit_entry_drains_its_queued_intent_before_returning() {
        let (mut app, runs, _) = mounted_probe();
        let editor = node_id(&app, "editor");
        let run = node_id(&app, "run");
        queue_intent(&mut app, Intent::click(run));

        let report = app.type_text_node(editor, "X").expect("the edit turn");
        assert_eq!(
            runs.get(),
            1,
            "the intent queued before the text edit runs inside the same entry"
        );
        assert!(report.is_ok(), "the queued intent is clean: {report:?}");
    }

    #[test]
    fn the_insert_compatibility_entry_also_drains_queued_intents() {
        let (mut app, runs, _) = mounted_probe();
        let editor = node_id(&app, "editor");
        let run = node_id(&app, "run");
        queue_intent(&mut app, Intent::click(run));

        app.insert_text_node(editor, "X").expect("the edit turn");
        assert_eq!(
            runs.get(),
            1,
            "insert_text_node delegates to a draining entry"
        );
    }

    #[test]
    fn replace_text_node_drains_queued_intents() {
        let (mut app, runs, _) = mounted_probe();
        let editor = node_id(&app, "editor");
        let run = node_id(&app, "run");
        queue_intent(&mut app, Intent::click(run));

        app.replace_text_node(editor, "new").expect("the edit turn");
        assert_eq!(runs.get(), 1);
    }

    #[test]
    fn backspace_and_delete_entries_drain_queued_intents() {
        let (mut app, runs, _) = mounted_probe();
        let editor = node_id(&app, "editor");
        let run = node_id(&app, "run");
        app.set_caret_node(editor, 3).expect("caret at the end");
        queue_intent(&mut app, Intent::click(run));
        app.backspace_node(editor).expect("the backspace turn");
        assert_eq!(runs.get(), 1, "backspace drains after the edit");

        app.set_caret_node(editor, 0).expect("caret at the start");
        queue_intent(&mut app, Intent::click(run));
        app.delete_forward_node(editor).expect("the delete turn");
        assert_eq!(runs.get(), 2, "delete drains after the edit");
    }

    #[test]
    fn the_input_panic_entry_drains_queued_intents() {
        let (mut app, runs, panic_input) = mounted_probe();
        let run = node_id(&app, "run");
        panic_input.set(true);
        queue_intent(&mut app, Intent::click(run));

        let report = app.input("editor", "boom").expect("the input turn");
        assert_eq!(
            runs.get(),
            1,
            "the still-flushing panic path drains queued work"
        );
        assert!(
            report
                .errors()
                .iter()
                .any(|error| matches!(error, TurnError::HandlerPanicked(panic) if panic.message() == "input boom")),
            "the input panic stays in the report: {:?}",
            report.errors()
        );
    }

    #[test]
    fn undo_and_redo_drain_queued_intents() {
        let (mut app, runs, _) = mounted_probe();
        let editor = node_id(&app, "editor");
        let run = node_id(&app, "run");
        app.type_text_node(editor, "X")
            .expect("record an undo step");

        queue_intent(&mut app, Intent::click(run));
        app.undo_node(editor).expect("the undo turn");
        assert_eq!(runs.get(), 1, "undo drains after the history dispatch");

        queue_intent(&mut app, Intent::click(run));
        app.redo_node(editor).expect("the redo turn");
        assert_eq!(runs.get(), 2, "redo drains after the history dispatch");
    }

    #[test]
    fn compose_commit_drains_queued_intents() {
        let (mut app, runs, _) = mounted_probe();
        let editor = node_id(&app, "editor");
        let run = node_id(&app, "run");
        app.compose_start_node(editor)
            .expect("start the composition");
        app.compose_update_node(editor, "に")
            .expect("update preedit");
        queue_intent(&mut app, Intent::click(run));

        app.compose_commit_node(editor, "日本")
            .expect("the composition commit turn");
        assert_eq!(
            runs.get(),
            1,
            "the composition end/input handlers' queued intent runs in the same turn"
        );
    }

    #[test]
    fn a_windowless_command_entry_drains_queued_intents() {
        let mut app = Runtime::new();
        app.on_app_command("noop", move |_| {})
            .expect("register the app command");
        let mut state = app.state.borrow_mut();
        state.phase = Phase::Event;
        drop(state);
        app.dispatch_intent(Intent::activate_app())
            .expect("queue the intent");
        app.state.borrow_mut().phase = Phase::Idle;
        let epoch_before = app.state.borrow().next_turn_epoch;

        app.dispatch_app_command("noop", CommandSource::Tray, None)
            .expect("the windowless command turn");
        let state = app.state.borrow();
        assert!(
            state.turn.queued_intents.is_empty(),
            "the command entry drains queued intents even without a tree"
        );
        // 没有树的窗口/应用目标派发在执行后仍返回空报告，队列清空也可能
        // 来自错误清理；每个 Intent 都以 `begin_turn` 开始自己的 turn，
        // 因此 epoch 推进数与 drain 次数一一对应（命令 turn 本身 + 一次
        // drain = +2）。这条断言证明队列是被执行掉的，而不是被清空的。
        assert_eq!(
            state.next_turn_epoch,
            epoch_before + 2,
            "the queued intent ran as its own turn inside the command entry"
        );
        assert!(!state.turn.draining_intents, "the drain flag is restored");
    }

    #[test]
    fn an_empty_delivery_batch_drains_queued_intents() {
        let (mut app, runs, _) = mounted_probe();
        let run = node_id(&app, "run");
        queue_intent(&mut app, Intent::click(run));

        let report = app.drive_tasks().expect("the empty delivery batch");
        assert_eq!(
            runs.get(),
            1,
            "the batch drains queued work before returning"
        );
        assert!(report.is_ok(), "the intent is clean: {report:?}");
        assert_eq!(report.delivered, 0);
    }

    #[test]
    fn a_delivery_batch_drains_intents_and_merges_their_errors() {
        let (mut app, _, _) = mounted_probe();
        let fail = node_id(&app, "fail");
        let task = app
            .spawn_task(app.task_scope(), |_| ())
            .expect("spawn the delivery task");
        app.task_done(task, move |_| Ok(()))
            .expect("register the continuation");
        app.wait_for_tasks();
        queue_intent(&mut app, Intent::click(fail));

        let report = app.drive_tasks().expect("the delivery batch");
        assert_eq!(report.delivered, 1, "the continuation still runs once");
        assert!(
            matches!(
                report.errors(),
                [MountError::HandlerFailed(error)] if error.to_string() == "queued fail"
            ),
            "the queued intent's handler error belongs to the batch report: {:?}",
            report.errors()
        );

        // 嵌套 turn 只执行一次；后续批次不会重复。
        let report = app.drive_tasks().expect("the next batch");
        assert!(report.is_ok(), "the intent is not replayed: {report:?}");
    }

    #[test]
    fn a_delivery_intent_does_not_claim_a_non_turn_pending_error() {
        let (mut app, runs, _) = mounted_probe();
        let run = node_id(&app, "run");
        // 模拟公开 refresh 结算焦点时暂存、等待下一次普通 turn 的 handler
        // 错误（epoch 0）。
        app.state
            .borrow_mut()
            .turn
            .pending_errors
            .push(PendingError {
                epoch: 0,
                result: PendingResult::HandlerFailed(HandlerError::new("non-turn refused")),
            });
        queue_intent(&mut app, Intent::click(run));

        let report = app.drive_tasks().expect("the delivery batch");
        assert_eq!(runs.get(), 1, "the queued intent still runs");
        assert!(
            report.is_ok(),
            "the non-turn error is not claimed by the batch: {:?}",
            report.errors()
        );

        let report = app.click_label("run").expect("the next ordinary turn");
        assert!(
            matches!(
                report.errors(),
                [TurnError::HandlerFailed(error)] if error.to_string() == "non-turn refused"
            ),
            "the non-turn error keeps waiting for an ordinary turn: {:?}",
            report.errors()
        );
    }

    #[test]
    fn a_close_panic_report_does_not_claim_a_non_turn_pending_error() {
        let mut app = Runtime::new();
        app.declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new("main")
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                |window| {
                    window
                        .on_close(|_| -> CloseOutcome { panic!("close drain boom") })
                        .expect("register the close handler");
                    view! {
                        <view>
                            <button aria:label="noop" on:click={|| {}}>"Noop"</button>
                        </view>
                    }
                },
            )?;
            catalog.window(
                WindowSpec::new("confirm").confirmation_for("main"),
                |_| view! { <view /> },
            )?;
            Ok(())
        })
        .expect("declare the windows");
        let main = app.show("main").expect("show the primary window");
        app.state
            .borrow_mut()
            .turn
            .pending_errors
            .push(PendingError {
                epoch: 0,
                result: PendingResult::HandlerFailed(HandlerError::new("non-turn refused")),
            });

        let error = app
            .request_close(main)
            .expect_err("the close handler panics");
        let WindowError::Close(CloseError::HandlerPanicked { report, .. }) = &error else {
            panic!("unexpected close error: {error:?}");
        };
        assert!(
            matches!(
                report.errors(),
                [TurnError::HandlerPanicked(panic)] if panic.message() == "close drain boom"
            ),
            "the close report only claims its own turn's records: {:?}",
            report.errors()
        );

        let report = app.click_label("noop").expect("the next ordinary turn");
        assert!(
            matches!(
                report.errors(),
                [TurnError::HandlerFailed(error)] if error.message() == "non-turn refused"
            ),
            "the non-turn error keeps waiting for an ordinary turn: {:?}",
            report.errors()
        );
    }

    /// 收尾 flush 失败探针：`on:input` 写入同时打开一个失败分支。
    #[component]
    fn FlushFaultProbe(runs: Rc<Cell<u32>>) -> MountResult<MountPlan> {
        let draft = signal(String::from("abc"));
        let broken = signal(false);
        let when = memo(move || broken.get());
        view! {
            <view>
                <text-input
                    aria:label="fault-editor"
                    value={draft}
                    on:input={move |next: String| {
                        draft.set(next);
                        broken.set(true);
                    }}
                />
                <Show when={when}>
                    <Boom />
                </Show>
                <button aria:label="fault-run" on:click={move || {
                    runs.set(runs.get() + 1);
                }}>"Run"</button>
            </view>
        }
    }

    #[component]
    fn Boom() -> MountResult<MountPlan> {
        Err(MountError::Component("flush boom"))
    }

    fn mounted_flush_fault_probe() -> (Runtime, Rc<Cell<u32>>) {
        let runs = Rc::new(Cell::new(0));
        let mut app = Runtime::new();
        app.mount({
            let runs = runs.clone();
            move || view! { <FlushFaultProbe runs={runs} /> }
        })
        .expect("mount the flush fault probe");
        (app, runs)
    }

    fn has_flush_boom(report: &TurnReport) -> bool {
        report.errors().iter().any(|error| {
            matches!(
                error,
                TurnError::FactoryFailed(MountError::Component("flush boom"))
            )
        })
    }

    #[test]
    fn a_noop_text_edit_entry_drains_queued_intents() {
        let (mut app, runs, _) = mounted_probe();
        let editor = node_id(&app, "editor");
        let run = node_id(&app, "run");
        app.set_caret_node(editor, 0).expect("caret at the start");
        queue_intent(&mut app, Intent::click(run));

        let report = app.backspace_node(editor).expect("the no-op edit");
        assert_eq!(runs.get(), 1, "the reducer no-op exit still drains");
        assert!(report.is_ok(), "the no-op edit is clean: {report:?}");
    }

    #[test]
    fn a_panicking_text_edit_entry_drains_queued_intents() {
        let (mut app, runs, panic_input) = mounted_probe();
        let editor = node_id(&app, "editor");
        let run = node_id(&app, "run");
        panic_input.set(true);
        queue_intent(&mut app, Intent::click(run));

        let report = app.type_text_node(editor, "X").expect("the edit turn");
        assert_eq!(runs.get(), 1, "the edit panic path drains queued work");
        assert!(
            report.errors().iter().any(
                |error| matches!(error, TurnError::HandlerPanicked(panic) if panic.message() == "input boom")
            ),
            "the edit panic stays in the report: {:?}",
            report.errors()
        );
    }

    #[test]
    fn a_text_edit_flush_error_entry_drains_queued_intents() {
        let (mut app, runs) = mounted_flush_fault_probe();
        let editor = node_id(&app, "fault-editor");
        let run = node_id(&app, "fault-run");
        queue_intent(&mut app, Intent::click(run));

        let report = app.type_text_node(editor, "X").expect("the edit turn");
        assert_eq!(runs.get(), 1, "the flush-error exit drains queued work");
        assert!(
            has_flush_boom(&report),
            "the flush failure is reported: {:?}",
            report.errors()
        );
    }

    #[test]
    fn an_empty_history_entry_drains_queued_intents() {
        let (mut app, runs, _) = mounted_probe();
        let editor = node_id(&app, "editor");
        let run = node_id(&app, "run");
        queue_intent(&mut app, Intent::click(run));

        let report = app.undo_node(editor).expect("the empty undo");
        assert_eq!(runs.get(), 1, "the empty-history exit drains");
        assert!(report.is_ok(), "the empty undo is clean: {report:?}");
    }

    #[test]
    fn a_panicking_compose_commit_drains_queued_intents() {
        let (mut app, runs, panic_input) = mounted_probe();
        let editor = node_id(&app, "editor");
        let run = node_id(&app, "run");
        app.compose_start_node(editor)
            .expect("start the composition");
        app.compose_update_node(editor, "に")
            .expect("update preedit");
        panic_input.set(true);
        queue_intent(&mut app, Intent::click(run));

        let report = app
            .compose_commit_node(editor, "日本")
            .expect("the commit turn");
        assert_eq!(
            runs.get(),
            1,
            "the abandoned commit exit drains queued work"
        );
        assert!(
            report.errors().iter().any(
                |error| matches!(error, TurnError::HandlerPanicked(panic) if panic.message() == "input boom")
            ),
            "the commit panic stays in the report: {:?}",
            report.errors()
        );
    }

    #[test]
    fn a_compose_commit_flush_error_drains_queued_intents() {
        let (mut app, runs) = mounted_flush_fault_probe();
        let editor = node_id(&app, "fault-editor");
        let run = node_id(&app, "fault-run");
        app.compose_start_node(editor)
            .expect("start the composition");
        app.compose_update_node(editor, "に")
            .expect("update preedit");
        queue_intent(&mut app, Intent::click(run));

        let report = app
            .compose_commit_node(editor, "日本")
            .expect("the commit turn");
        assert_eq!(
            runs.get(),
            1,
            "the finish-error commit exit drains queued work"
        );
        assert!(
            has_flush_boom(&report),
            "the commit flush failure is reported: {:?}",
            report.errors()
        );
    }

    /// 路由 keydown 的无操作默认编辑：队列必须留给外层 keydown turn。
    #[component]
    fn RoutedDrainProbe() -> MountResult<MountPlan> {
        let draft = signal(String::from("abc"));
        let broken = signal(false);
        let when = memo(move || broken.get());
        view! {
            <view>
                <text-input aria:label="routed-editor" value={draft} />
                <button aria:label="routed-break" on:click={move || broken.set(true)}>"Break"</button>
                <Show when={when}><RoutedBoom /></Show>
            </view>
        }
    }

    #[component]
    fn RoutedBoom() -> MountResult<MountPlan> {
        Err(MountError::Component("routed boom"))
    }

    /// 路由 keydown 的 Backspace/Delete 默认把 `drain_intents=false` 传给
    /// `apply_text_edit`：无操作编辑不在默认动作里执行队列，外层 keydown
    /// turn 的收尾才 drain 且只执行一次。若默认动作提前 drain，嵌套 turn
    /// 的失败工厂会留下 dirty，外层收尾重试同一个错误，报告出现两条。
    #[test]
    fn routed_backspace_and_delete_noop_defaults_leave_draining_to_the_outer_turn() {
        for (key, caret) in [(Key::Backspace, 0), (Key::Delete, 3)] {
            let mut app = Runtime::new();
            app.mount(|| view! { <RoutedDrainProbe /> })
                .expect("mount the routed drain probe");
            let editor = node_id(&app, "routed-editor");
            let break_button = node_id(&app, "routed-break");
            app.set_caret_node(editor, caret)
                .expect("position the caret at the no-op boundary");
            queue_intent(&mut app, Intent::click(break_button));

            let report = app
                .dispatch_intent(Intent::keydown(
                    editor,
                    key,
                    Modifiers::new(false, false, false, false),
                ))
                .expect("the routed keydown turn");
            assert_eq!(
                report.errors(),
                [TurnError::FactoryFailed(MountError::Component(
                    "routed boom"
                ))],
                "the outer keydown turn drains the queued intent exactly once for {key:?}"
            );
            assert!(
                app.state.borrow().turn.queued_intents.is_empty(),
                "the routed default does not leave the queue behind for {key:?}"
            );
        }
    }

    /// 排队链探针：处理器直接向队列追加下一项（模拟 turn 内再次派发），
    /// 并记录每个 handler 运行时的 turn epoch。
    #[component]
    fn EpochChainProbe(
        state: Rc<RefCell<State>>,
        nodes: Rc<RefCell<Vec<NodeId>>>,
        log: Rc<RefCell<Vec<(&'static str, u64)>>>,
    ) -> MountResult<MountPlan> {
        let a_state = state.clone();
        let a_nodes = nodes.clone();
        let a_log = log.clone();
        let b_state = state.clone();
        let b_nodes = nodes.clone();
        let b_log = log.clone();
        let c_state = state.clone();
        let c_log = log.clone();
        view! {
            <view>
                <button aria:label="epoch-root" on:click={move || {
                    let epoch = state.borrow().turn.epoch;
                    log.borrow_mut().push(("root", epoch));
                }}>"Root"</button>
                <button aria:label="epoch-a" on:click={move || {
                    let epoch = a_state.borrow().turn.epoch;
                    a_log.borrow_mut().push(("a", epoch));
                    let next = a_nodes.borrow()[2];
                    a_state.borrow_mut().turn.queued_intents.push_back(QueuedIntent {
                        epoch,
                        intent: Intent::click(next),
                    });
                }}>"A"</button>
                <button aria:label="epoch-b" on:click={move || {
                    let epoch = b_state.borrow().turn.epoch;
                    b_log.borrow_mut().push(("b", epoch));
                    let next = b_nodes.borrow()[3];
                    b_state.borrow_mut().turn.queued_intents.push_back(QueuedIntent {
                        epoch,
                        intent: Intent::click(next),
                    });
                }}>"B"</button>
                <button aria:label="epoch-c" on:click={move || {
                    let epoch = c_state.borrow().turn.epoch;
                    c_log.borrow_mut().push(("c", epoch));
                }}>"C"</button>
            </view>
        }
    }

    /// 每个排队 Intent 由 drain 循环以 `begin_turn` 开始自己的 turn：A 排 B、
    /// B 排 C 时三者按 FIFO 各执行一次，且 epoch 严格递增。删除循环里的
    /// `begin_turn` 会让三者共享外层 turn 的 epoch。
    #[test]
    fn each_drained_intent_owns_its_own_turn_epoch() {
        let log = Rc::new(std::cell::RefCell::new(Vec::new()));
        let nodes = Rc::new(std::cell::RefCell::new(Vec::new()));
        let mut app = Runtime::new();
        let state = app.state.clone();
        app.mount({
            let state = state.clone();
            let nodes = nodes.clone();
            let log = log.clone();
            move || view! { <EpochChainProbe state={state} nodes={nodes} log={log} /> }
        })
        .expect("mount the epoch chain probe");
        {
            let snapshot = app.presentation().expect("snapshot");
            *nodes.borrow_mut() = ["epoch-root", "epoch-a", "epoch-b", "epoch-c"]
                .into_iter()
                .map(|label| {
                    snapshot
                        .find_label(label)
                        .unwrap_or_else(|| panic!("label {label}"))
                        .id()
                })
                .collect();
        }
        let a = nodes.borrow()[1];
        queue_intent(&mut app, Intent::click(a));

        app.click_label("epoch-root").expect("the outer turn");

        let log = log.borrow();
        let labels: Vec<_> = log.iter().map(|(label, _)| *label).collect();
        assert_eq!(
            labels,
            ["root", "a", "b", "c"],
            "each queued intent runs exactly once in FIFO order: {log:?}"
        );
        let epochs: Vec<_> = log.iter().map(|(_, epoch)| *epoch).collect();
        assert!(
            epochs.windows(2).all(|pair| pair[0] < pair[1]),
            "every drained intent begins a fresh turn: {log:?}"
        );
    }

    /// 外层 panic 收尾在取样 changed/reveal 之后 drain：队列里先移动 caret、
    /// 再可见地写入值的两个 Intent 都并入同一报告。
    #[test]
    fn drained_intents_merge_their_changed_and_reveal_evidence() {
        let (mut app, _, panic_input) = mounted_probe();
        let editor = node_id(&app, "editor");
        let write = node_id(&app, "write");
        panic_input.set(true);
        app.set_caret_node(editor, 0).expect("caret at the start");
        queue_intent(
            &mut app,
            Intent::keydown(
                editor,
                Key::ArrowRight,
                Modifiers::new(false, false, false, false),
            ),
        );
        queue_intent(&mut app, Intent::click(write));

        let report = app
            .type_text_node(editor, "X")
            .expect("the panicking edit turn");
        assert!(
            report
                .errors()
                .iter()
                .any(|error| matches!(error, TurnError::HandlerPanicked(panic) if panic.message() == "input boom")),
            "the outer panic stays in the report: {:?}",
            report.errors()
        );
        assert!(
            app.texts().iter().any(|text| text == "xyz"),
            "the second queued intent (the visible write) actually ran"
        );
        assert!(
            report.changed(),
            "the queued intent's committed write is merged into the outer report"
        );
        assert!(
            report.reveal().caret_changed(),
            "the queued keydown's committed caret move is merged into reveal"
        );
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum HistoryFailure {
        Ok,
        Err,
        Panic,
        Budget,
    }

    /// 失败的历史入口探针：handler 返回 Err、panic 或设置预算标记。
    #[component]
    fn HistoryFailureProbe(
        state: Rc<RefCell<State>>,
        mode: Rc<Cell<HistoryFailure>>,
    ) -> MountResult<MountPlan> {
        let draft = signal(String::from("abc"));
        view! {
            <view>
                <text-input
                    aria:label="history-editor"
                    value={draft}
                    on:input={move |next: String| -> Result<(), HandlerError> {
                        match mode.get() {
                            HistoryFailure::Ok => {}
                            HistoryFailure::Err => {
                                return Err(HandlerError::new("history refused"));
                            }
                            HistoryFailure::Panic => panic!("history boom"),
                            HistoryFailure::Budget => {
                                state.borrow_mut().turn.budget_exceeded = true;
                            }
                        }
                        draft.set(next);
                        Ok(())
                    }}
                />
                <button aria:label="history-run" on:click={|| {}}>"Run"</button>
            </view>
        }
    }

    /// 失败的历史派发（handler Err/panic/预算）同样在 `Ok(report)` 返回前
    /// drain 排队 Intent。
    #[test]
    fn failed_history_entries_drain_queued_intents() {
        for (failure, expected) in [
            (
                HistoryFailure::Err,
                TurnError::HandlerFailed(HandlerError::new("history refused")),
            ),
            (
                HistoryFailure::Panic,
                TurnError::HandlerPanicked(PanicInfo::new("history boom")),
            ),
            (
                HistoryFailure::Budget,
                TurnError::BudgetExceeded(TurnBudget::DEFAULT),
            ),
        ] {
            let mode = Rc::new(Cell::new(HistoryFailure::Ok));
            let mut app = Runtime::new();
            let state = app.state.clone();
            app.mount({
                let state = state.clone();
                let mode = mode.clone();
                move || view! { <HistoryFailureProbe state={state} mode={mode} /> }
            })
            .expect("mount the history failure probe");
            let editor = node_id(&app, "history-editor");
            let run = node_id(&app, "history-run");
            app.type_text_node(editor, "X")
                .expect("record an undo step");

            mode.set(failure);
            queue_intent(&mut app, Intent::click(run));
            let report = app.undo_node(editor).expect("the failing undo turn");
            assert_eq!(
                report.errors(),
                [expected],
                "the failing history exit drains its queue for {failure:?}"
            );
            assert!(
                app.state.borrow().turn.queued_intents.is_empty(),
                "the failed history exit does not leave the queue behind for {failure:?}"
            );
        }
    }

    /// 侧窗口探针：处理器直接撤销主窗口的关闭 epoch（模拟 drain 期间解除
    /// 挂起；生产入口由确认回复在宿主侧完成）。
    #[component]
    fn SuspensionReleaseProbe(state: Rc<RefCell<State>>) -> MountResult<MountPlan> {
        view! {
            <view>
                <button aria:label="release" on:click={move || {
                    state.borrow_mut().close_epochs.remove("main");
                }}>"Release"</button>
            </view>
        }
    }

    /// `DeliveryReport::deferred` 在批次内 Intent drain 之后重新取样：drain
    /// 解除主窗口挂起后，同一批次不能再报告旧快照。
    #[test]
    fn a_delivery_batch_re_snapshots_deferred_after_the_intent_drain() {
        let mut app = Runtime::new();
        let state = app.state.clone();
        app.declare_windows(move |catalog| {
            catalog.window(
                WindowSpec::new("main")
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                |window| {
                    window
                        .on_close(move |_| {
                            window
                                .request_show("confirm")
                                .expect("queue the confirmation");
                            CloseOutcome::Pending
                        })
                        .expect("register the close handler");
                    view! { <view /> }
                },
            )?;
            catalog.window(
                WindowSpec::new("confirm").confirmation_for("main"),
                |_| view! { <view /> },
            )?;
            catalog.window(WindowSpec::new("side"), move |_| {
                let state = state.clone();
                view! { <SuspensionReleaseProbe state={state} /> }
            })?;
            Ok(())
        })
        .expect("declare the windows");
        let main = app.show("main").expect("show main");
        let side = app.show("side").expect("show side");
        let task = app
            .spawn_task(main.task_scope(), |_| 1u32)
            .expect("spawn the suspended task");
        app.task_done(task, |_| Ok(()))
            .expect("register the continuation");
        app.wait_for_tasks();
        app.request_close(main).expect("begin the close epoch");
        assert_eq!(
            app.state.borrow().suspended_delivery_count(),
            1,
            "the completed window task is suspended by the close epoch"
        );
        let release = app
            .presentation_of(side)
            .expect("side snapshot")
            .find_label("release")
            .expect("release button")
            .id();
        queue_intent(&mut app, Intent::click(release));

        let report = app.drive_tasks().expect("the pending batch");
        assert_eq!(report.delivered, 0, "the suspended task is not delivered");
        assert_eq!(
            report.deferred, 0,
            "deferred is re-snapshotted after the queued intent releases the epoch"
        );
        assert_eq!(app.state.borrow().suspended_delivery_count(), 0);

        let report = app.drive_tasks().expect("the resumed batch");
        assert_eq!(
            report.delivered, 1,
            "the released task is ready immediately"
        );
    }

    /// `absorb_turn` 的探针行；只为取得两个可比较的 `StoreId`。
    #[derive(Clone)]
    struct MappingRow;

    impl Row for MappingRow {
        type Key = u32;

        fn key(&self) -> u32 {
            0
        }
    }

    fn mapping_store_id() -> StoreId {
        RowStore::<MappingRow>::new(
            crate::model::SchemaBuilder::new()
                .build()
                .expect("empty mapping schema"),
        )
        .id()
    }

    #[test]
    fn delivery_error_preserves_every_nested_turn_variant() {
        use crate::task::DeliveryReport;

        let expected_store = mapping_store_id();
        let found_store = mapping_store_id();

        // 15 个 `TurnError` 叶子全部逐一固定映射；任何一个被重定向到别的
        // `MountError`（例如 HandlerPanicked → HandlerFailed）都会让本测试
        // 的精确向量失败。
        let mut report = TurnReport::default();
        report.push_error(TurnError::HandlerFailed(HandlerError::new(
            "handler failed",
        )));
        report.push_error(TurnError::HandlerPanicked(PanicInfo::new("handler boom")));
        report.push_error(TurnError::Reactive(ReactiveError::Context {
            operation: "probe",
            phase: Phase::Event,
        }));
        report.push_error(TurnError::Reactive(ReactiveError::Write(
            WriteError::Context {
                operation: "probe write",
                phase: Phase::Event,
            },
        )));
        report.push_error(TurnError::Reactive(ReactiveError::Store(
            StoreError::IncompleteOrder,
        )));
        report.push_error(TurnError::Reactive(ReactiveError::WrongStore {
            expected: expected_store,
            found: found_store,
        }));
        report.push_error(TurnError::Reactive(ReactiveError::DuplicateKey));
        report.push_error(TurnError::FactoryFailed(MountError::Component(
            "factory failed",
        )));
        report.push_error(TurnError::FactoryPanicked(PanicInfo::new("factory boom")));
        report.push_error(TurnError::CleanupPanicked(PanicInfo::new("cleanup boom")));
        report.push_error(TurnError::StructureWriteRejected);
        report.push_error(TurnError::FieldFault(ReadFault::Disposed));
        report.push_error(TurnError::Creation(CreationError::NoRuntime));
        report.push_error(TurnError::CloseConfirmationNotShown {
            window: ActivationId::from_bits(7),
            key: String::from("main"),
        });
        report.push_error(TurnError::BudgetExceeded(TurnBudget::DEFAULT));

        let mut delivery = DeliveryReport::default();
        delivery.absorb_turn(report);
        assert_eq!(
            delivery.errors(),
            [
                MountError::HandlerFailed(HandlerError::new("handler failed")),
                MountError::HandlerPanicked(PanicInfo::new("handler boom")),
                MountError::Context {
                    operation: "probe",
                    phase: Phase::Event,
                },
                MountError::Write(WriteError::Context {
                    operation: "probe write",
                    phase: Phase::Event,
                }),
                MountError::Store(StoreError::IncompleteOrder),
                MountError::WrongStore {
                    expected: expected_store,
                    found: found_store,
                },
                MountError::DuplicateKey,
                MountError::FactoryFailed(Box::new(MountError::Component("factory failed"))),
                MountError::FactoryPanicked(PanicInfo::new("factory boom")),
                MountError::CleanupPanicked(PanicInfo::new("cleanup boom")),
                MountError::StructureWriteRejected {
                    operation: "a UI write",
                },
                MountError::Read(ReadFault::Disposed),
                MountError::Creation(CreationError::NoRuntime),
                MountError::Delivery("a close confirmation was not shown"),
                MountError::BudgetExceeded,
            ],
            "every nested TurnError leaf keeps its typed batch counterpart"
        );
    }

    #[test]
    fn a_delivery_batch_maps_a_panicking_intent_to_handler_panicked() {
        let (mut app, _, _) = mounted_probe();
        let panic = node_id(&app, "panic");
        queue_intent(&mut app, Intent::click(panic));

        let report = app.drive_tasks().expect("the empty delivery batch");
        assert_eq!(
            report.errors(),
            [MountError::HandlerPanicked(PanicInfo::new("queued panic"))],
            "a nested Intent panic keeps the HandlerPanicked batch mapping"
        );
    }

    #[test]
    fn the_delivery_finish_tail_reports_residual_flush_records() {
        let app = Runtime::new();
        let mut state = app.state.borrow_mut();
        state
            .turn
            .extra_flush_errors
            .push(MountError::Component("extra boom"));
        state.structure_write = Some("probe structure write");

        let errors = state.finish_delivery_turn();
        assert_eq!(
            errors,
            [
                MountError::Component("extra boom"),
                MountError::StructureWriteRejected {
                    operation: "probe structure write",
                },
            ],
            "the batch tail must not silently drop unconsumed flush records"
        );
    }

    thread_local! {
        /// 失败 factory 的执行次数。工厂体里写 Signal 本身是结构写入
        /// （`StructureWriteRejected`），测试因此用线程本地计数。
        static REFRESHED_DRAIN_FACTORY_RUNS: Cell<u32> = const { Cell::new(0) };
    }

    #[component]
    fn RefreshedDrainBomb() -> MountResult<MountPlan> {
        REFRESHED_DRAIN_FACTORY_RUNS.with(|runs| runs.set(runs.get() + 1));
        Err(MountError::Component("refreshed boom"))
    }

    #[component]
    fn RefreshedDrainHost(changes: Rc<Cell<u32>>) -> MountResult<MountPlan> {
        let open = signal(false);
        let when = memo(move || open.get());
        let changed = Rc::clone(&changes);
        view! {
            <view>
                <button
                    aria:label="victim"
                    on:focus={move |_event: FocusEvent| open.set(true)}
                >"Victim"</button>
                <button aria:label="noop" on:click={|| {}}>"Noop"</button>
                <checkbox
                    aria:label="gate"
                    on:change={move |_next: bool| changed.set(changed.get() + 1)}
                />
                <Show when={when}><RefreshedDrainBomb /></Show>
            </view>
        }
    }

    /// 焦点 turn 的刷新在提交之后失败（`Refreshed`）时，drain 的排队 click
    /// 属于同一个 settlement：它的 change 默认仍然执行 handler 与本地切换，
    /// 但不得再跑一次刷新。修复前嵌套 change 的收尾会重试带 dirty 标记的
    /// Show factory，在同一个报告里追加第二条相同的 FactoryFailed 并第二次
    /// 执行用户 factory。下一次独立 turn 才重试一次。
    #[test]
    fn a_refreshed_focus_drain_does_not_retry_the_dirty_factory() {
        REFRESHED_DRAIN_FACTORY_RUNS.with(|runs| runs.set(0));
        let changes = Rc::new(Cell::new(0_u32));
        let mut app = Runtime::new();
        app.declare_windows({
            let changes = Rc::clone(&changes);
            move |catalog| {
                let changes = Rc::clone(&changes);
                catalog.window(WindowSpec::new("main").primary(), move |_| {
                    let changes = Rc::clone(&changes);
                    view! { <RefreshedDrainHost changes={changes} /> }
                })?;
                Ok(())
            }
        })
        .expect("declare the window");
        let _window = app.show("main").expect("show the window");
        let gate = node_id(&app, "gate");
        queue_intent(&mut app, Intent::click(gate));

        let report = app
            .focus("victim")
            .expect("the refreshed focus turn is contained");
        assert_eq!(
            report.errors(),
            [TurnError::FactoryFailed(MountError::Component(
                "refreshed boom"
            ))],
            "the settlement reports the failing factory exactly once"
        );
        assert_eq!(changes.get(), 1, "the queued click still runs");
        assert_eq!(
            REFRESHED_DRAIN_FACTORY_RUNS.with(Cell::get),
            1,
            "the drained click's finalize does not retry the dirty factory"
        );

        // 下一次独立 turn 才带着新的 settlement 重试一次；排队 click 的本地
        // 复选框切换也随这次提交发布。
        let report = app.click_label("noop").expect("the next independent turn");
        assert_eq!(
            report.errors(),
            [TurnError::FactoryFailed(MountError::Component(
                "refreshed boom"
            ))],
            "the next turn retries the still-broken branch once"
        );
        assert_eq!(
            REFRESHED_DRAIN_FACTORY_RUNS.with(Cell::get),
            2,
            "the retry happens on the next turn, not inside the failed settlement"
        );
        assert_eq!(
            app.checked("gate"),
            Some(true),
            "the queued click's local change is published by the next turn"
        );
    }
}

#[cfg(test)]
mod field_attempt_tests {
    #![allow(unused_braces)]

    use super::*;
    use crate::model::{FieldDef, SchemaBuilder};
    use crate::prelude::*;
    use crate::{component, memo, signal, view};

    const TEXT: FieldId = FieldId::new(0);

    #[derive(Clone, Debug, PartialEq)]
    struct AttemptNote {
        key: u32,
        text: String,
    }

    impl Row for AttemptNote {
        type Key = u32;

        fn key(&self) -> u32 {
            self.key
        }
    }

    fn attempt_store() -> RowStore<AttemptNote> {
        let schema = SchemaBuilder::new()
            .field(FieldDef::comparing(TEXT, |note: &AttemptNote| &note.text))
            .build()
            .expect("attempt schema");
        RowStore::new(schema)
    }

    fn insert_note(store: &RowStore<AttemptNote>, text: &str) -> RowId {
        store
            .insert(AttemptNote {
                key: 1,
                text: text.to_owned(),
            })
            .expect("insert the row")
            .0
    }

    fn input_node(app: &Runtime, label: &str) -> NodeId {
        app.presentation()
            .expect("snapshot")
            .find_label(label)
            .expect("the text input")
            .id()
    }

    fn input_text(app: &Runtime, label: &str) -> Option<String> {
        app.presentation()
            .expect("snapshot")
            .find_label(label)
            .expect("the text input")
            .text_value()
            .map(str::to_owned)
    }

    fn attempt_key(
        app: &Runtime,
        store: &RowStore<AttemptNote>,
        row: RowId,
    ) -> crate::node::FieldKey {
        let state = app.state.borrow();
        crate::node::FieldKey::new(state.id, store.id(), Some(row), TEXT, None)
    }

    /// 值阶段的 memo 在 flush 内发起一次等值写入；提交记录在 step 0 之后。
    #[component]
    fn InFlushEqualEditor(store: RowStore<AttemptNote>, row: RowId) -> MountResult<MountPlan> {
        let text = store.field::<String>(row, TEXT);
        let trip = signal(false);
        let write = store.clone();
        let probe = memo(move || {
            if trip.get() {
                write
                    .update(row, |note| note.text = String::from("alpha"))
                    .expect("equal write during the flush");
            }
            String::from("probe")
        });
        view! {
            <view>
                <text aria:label="in-flush probe">{probe}</text>
                <button aria:label="in-flush trip" on:click={move || trip.set(true)}>"Trip"</button>
                <text-input
                    aria:label="in-flush editor"
                    value={text}
                    on:input={move |_value: String| {}}
                />
            </view>
        }
    }

    /// flush 内产生的等值提交不结算之后派发的编辑：FIFO 队列里的 Backspace
    /// 由 `drain_queued_intents` 以新 turn 派发，因此这条提交在 flush 2 的
    /// step 0 已经过期。`in_flush` 归属是同一规则的第二道保险：即使下一个
    /// `begin_turn` 之前的 `Runtime::refresh()` 重试，也不能把它当成本 turn
    /// 的处理器写入。`!in_flush` 这一半没有独立的公开路径，源码注释已说明。
    #[test]
    fn an_in_flush_equal_write_does_not_settle_a_later_turn_edit() {
        let store = attempt_store();
        let row = insert_note(&store, "alpha");
        let mut app = Runtime::new();
        app.mount({
            let store = store.clone();
            move || view! { <InFlushEqualEditor store={store} row={row} /> }
        })
        .expect("mount the editor host");
        let input = input_node(&app, "in-flush editor");
        app.focus_node(input).expect("focus the editor");
        app.set_caret_node(input, 5).expect("caret at the end");

        // 内部状态机用例：公开 API 没有 handler 内再次派发的入口，这里与
        // `nested_intents_run_after_the_outer_turn_in_fifo_order` 一样直接
        // 设置 phase 来填充队列，只固定 drain 实现本身；公开队列证据见
        // `tests/multi_window.rs::handler_queued_window_requests_apply_in_fifo_order_after_the_turn`。
        app.state.borrow_mut().phase = Phase::Event;
        app.dispatch_intent(Intent::keydown(
            input,
            Key::Backspace,
            Modifiers::new(false, false, false, false),
        ))
        .expect("queue the backspace");
        app.state.borrow_mut().phase = Phase::Idle;

        // 外层 turn：flush 1 结算 memo 并记录等值提交；同一 turn 的
        // FIFO drain 随后派发 Backspace，flush 2 在同一个 turn 内运行。
        app.click_label("in-flush trip").expect("the outer turn");

        assert_eq!(
            input_text(&app, "in-flush editor").as_deref(),
            Some("alph"),
            "an equal write recorded during a flush must not settle the later edit"
        );
        assert_eq!(
            app.storage_report().field_write_entries,
            0,
            "the dropped equal attempt leaves no field attempt entry"
        );

        // 下一个真实 turn 仍然干净：没有遗留尝试结算新编辑。直接派发
        // 走 Backspace 内建默认，编辑器不需要 `on:keydown`。
        app.dispatch_intent(Intent::keydown(
            input,
            Key::Backspace,
            Modifiers::new(false, false, false, false),
        ))
        .expect("a real next turn");
        assert_eq!(
            input_text(&app, "in-flush editor").as_deref(),
            Some("alp"),
            "the next real turn keeps the local text"
        );
    }

    /// 处理器先做等值写入，再让 memo 在 Memo 阶段写 Signal；flush 在 step 0
    /// 之后、值阶段之前以 Context fault 结束，提交留在日志里。
    #[component]
    fn FailedFlushEditor(store: RowStore<AttemptNote>, row: RowId) -> MountResult<MountPlan> {
        let text = store.field::<String>(row, TEXT);
        let trip = signal(false);
        let sink = signal(0u32);
        let probe = memo(move || {
            if trip.get() {
                // Memo 阶段写 Signal 非法：本轮 flush 在值阶段之前失败。
                sink.set(0);
            }
            String::from("probe")
        });
        let write = store.clone();
        view! {
            <view>
                <text aria:label="failed probe">{probe}</text>
                <button aria:label="failed trip" on:click={move || {
                    write
                        .update(row, |note| note.text = String::from("alpha"))
                        .expect("equal write");
                    trip.set(true);
                }}>"Trip"</button>
                <text-input
                    aria:label="failed editor"
                    value={text}
                    on:input={move |_value: String| {}}
                />
            </view>
        }
    }

    /// 没有已提交界面时，`refresh_internal` 的前置检查也必须结算删除清理
    /// 并丢弃提交日志；否则窗口关闭后的行历史与等值提交会留到 runtime 结束。
    #[test]
    fn a_no_tree_refresh_internal_settles_the_deferred_deletion() {
        let mut app = Runtime::new();
        let store = attempt_store();
        let row = insert_note(&store, "alpha");
        let key = attempt_key(&app, &store, row);
        {
            let mut state = app.state.borrow_mut();
            state.bump(DepKey::Field(key));
            state.note_field_key_write(key);
            state.queue_row_purge(&[row]);
            state
                .pending
                .borrow_mut()
                .record(store.id(), &ChangeSet::default(), &[row]);
        }
        let before = app.storage_report();
        assert_eq!(before.field_write_entries, 1);
        assert_eq!(before.write_epoch_entries, 1);
        assert_eq!(before.pending_row_purges, 1);

        let error = app
            .refresh_internal()
            .expect_err("a refresh without a committed interface reports the precondition");
        assert!(matches!(error, MountError::Component(_)));
        let after = app.storage_report();
        assert_eq!(
            after.field_write_entries, 0,
            "the no-tree refresh releases the field attempts"
        );
        assert_eq!(
            after.write_epoch_entries, 0,
            "the no-tree refresh releases the field epochs"
        );
        assert_eq!(
            after.pending_row_purges, 0,
            "the no-tree refresh settles the deferred purge"
        );
        assert!(
            app.state.borrow().pending.borrow().is_empty(),
            "the no-tree refresh discards the commit log"
        );
    }

    /// 在 setup 内创建字段句柄，为 Store 安装提交观察者；返回的观察者
    /// 在 runtime 存活期间记录等值写入。
    fn observed_windowless_store(app: &mut Runtime) -> (RowStore<AttemptNote>, RowId) {
        app.setup(|| {
            let store = attempt_store();
            let row = insert_note(&store, "alpha");
            let _observer = store.field::<String>(row, TEXT);
            (store, row)
        })
        .expect("application setup")
    }

    /// 没有已提交界面时，命令收尾丢弃提交日志：只有等值写入的提交没有
    /// 净变化，也不会进入刷新 step 0，否则会按命令次数常驻。必须先安装
    /// 观察者：没有观察者的等值写入根本不进入日志，断言会是空转。
    #[test]
    fn a_windowless_equal_command_discards_the_commit_log() {
        let mut app = Runtime::new();
        let (store, row) = observed_windowless_store(&mut app);
        app.on_app_command("noop", move |_| {})
            .expect("register the noop command");
        store
            .update(row, |note| note.text = note.text.clone())
            .expect("equal write");
        assert_eq!(
            app.state.borrow().pending.borrow().len(),
            1,
            "the installed observer records the equal commit"
        );

        app.dispatch_app_command("noop", CommandSource::Tray, None)
            .expect("run the command without a tree");
        assert!(
            app.state.borrow().pending.borrow().is_empty(),
            "a windowless turn must discard the commit log"
        );
    }

    /// 公开 `refresh()` 在无树时返回前置条件错误，但仍必须结算延迟清理并
    /// 丢弃日志；这条入口不经过 `refresh_internal` 的 step 0。
    #[test]
    fn a_windowless_refresh_discards_the_commit_log() {
        let mut app = Runtime::new();
        let (store, row) = observed_windowless_store(&mut app);
        store
            .update(row, |note| note.text = note.text.clone())
            .expect("equal write");
        assert_eq!(app.state.borrow().pending.borrow().len(), 1);

        let error = app
            .refresh()
            .expect_err("refresh requires a committed interface");
        assert!(matches!(error, MountError::Component(_)));
        assert!(
            app.state.borrow().pending.borrow().is_empty(),
            "the windowless refresh discards the commit log"
        );
    }

    /// 无树的外观 turn 不进入刷新；它同样结算延迟清理并丢弃日志。
    #[test]
    fn a_windowless_appearance_turn_discards_the_commit_log() {
        let mut app = Runtime::new();
        let (store, row) = observed_windowless_store(&mut app);
        store
            .update(row, |note| note.text = note.text.clone())
            .expect("equal write");
        assert_eq!(app.state.borrow().pending.borrow().len(), 1);

        app.set_appearance(Appearance::Dark)
            .expect("appearance without a tree");
        assert!(
            app.state.borrow().pending.borrow().is_empty(),
            "the windowless appearance turn discards the commit log"
        );
    }

    /// 一个只在按下后于 Memo 阶段非法写 Signal 的探针；flush 在值阶段之前
    /// 以 Context fault 结束，提交日志与持久隔离集合因此保留下来。
    #[component]
    fn MemoFaultProbe() -> MountResult<MountPlan> {
        let trip = signal(false);
        let sink = signal(0u32);
        let probe = memo(move || {
            if trip.get() {
                sink.set(0);
            }
            String::from("probe")
        });
        view! {
            <view>
                <text aria:label="memo fault probe">{probe}</text>
                <button aria:label="memo fault trip" on:click={move || trip.set(true)}>"Trip"</button>
            </view>
        }
    }

    /// Todo 删除只有 `removed`、没有 filter 成员迁移时，step 0 仍要把删除行
    /// 记入持久隔离集合。公开 API 的 Todo 删除必然带成员迁移（存活行至少
    /// 属于 `All`），构造不出空 membership；这里直接向提交日志记录一条只有
    /// `removed` 的 Todo 提交，单独固定删除行记录路径。
    ///
    /// 只有 `pending_quarantine_rows` 含该行是独立 pin：失败的 flush 仍保留
    /// 提交日志，`quarantined_rows()` 只是同一集合的派生视图，
    /// `pending_quarantine_stores` 为空说明本提交没有成员迁移；后两条是
    /// 一致性观察，不是互相独立的回归证据。
    #[test]
    fn a_todo_removal_without_membership_is_recorded_in_the_persistent_quarantine() {
        let store = attempt_store();
        let row = insert_note(&store, "alpha");
        let mut app = Runtime::new();
        app.mount(|| view! { <MemoFaultProbe /> })
            .expect("mount the memo fault probe");
        let todo = app.state.borrow().todo_store.id();
        app.state.borrow().pending.borrow_mut().record(
            todo,
            &ChangeSet {
                removed: vec![row],
                ..ChangeSet::default()
            },
            &[],
        );
        assert_eq!(app.pending_change_count(), 1);

        let report = app
            .click_label("memo fault trip")
            .expect("the memo fault is contained in the turn report");
        assert!(
            report.errors().iter().any(|error| matches!(
                error,
                TurnError::Reactive(ReactiveError::Context {
                    operation: "Signal::set",
                    ..
                })
            )),
            "the flush ends before the value stage: {:?}",
            report.errors()
        );
        let state = app.state.borrow();
        assert!(
            state.pending_quarantine_rows.contains(&row),
            "the Todo removed row is quarantined without a membership change"
        );
        assert!(
            state.pending_quarantine_stores.is_empty(),
            "consistency: the commit carries no membership change"
        );
        assert!(
            state.quarantined_rows().contains(&row),
            "consistency: the derived quarantine view contains the same row"
        );
    }

    /// 编辑所在命令在值阶段之前失败：派发与 turn 身份保留，之后 turn 的
    /// 删除是投递滞后（trace 不出现 `Settlement`/`ExternalReset`），本地
    /// 文本保留到卸载。删掉 turn 身份闸门时本用例按 `Settlement` 丢字。
    #[component]
    fn PreValueStageFaultEditor(
        store: RowStore<AttemptNote>,
        row: RowId,
    ) -> MountResult<MountPlan> {
        let text = store.field::<String>(row, TEXT);
        let trip = signal(false);
        let sink = signal(0u32);
        let probe = memo(move || {
            if trip.get() {
                // Memo 阶段写 Signal 非法：本轮 flush 在值阶段之前失败。
                sink.set(0);
            }
            String::from("probe")
        });
        let write = store.clone();
        view! {
            <view>
                <text aria:label="pre-value probe">{probe}</text>
                <button aria:label="pre-value delete" on:click={move || {
                    // 先停止故障，让删除 turn 的 flush 完成值阶段。
                    trip.set(false);
                    write.remove(row).expect("delete the edited row");
                }}>"Delete"</button>
                <text-input
                    aria:label="pre-value editor"
                    value={text}
                    on:input={move |_value: String| trip.set(true)}
                />
            </view>
        }
    }

    #[test]
    fn a_pre_value_stage_command_failure_keeps_the_dispatch_as_delivery_lag() {
        let store = attempt_store();
        let row = insert_note(&store, "alpha");
        let mut app = Runtime::new();
        app.mount({
            let store = store.clone();
            move || view! { <PreValueStageFaultEditor store={store} row={row} /> }
        })
        .expect("mount the pre-value fault host");
        let input = input_node(&app, "pre-value editor");
        app.focus_node(input).expect("focus the editor");
        app.set_caret_node(input, 5).expect("caret at the end");

        let report = app
            .type_text_node(input, "X")
            .expect("the memo fault stays in the turn report");
        assert!(
            report.errors().iter().any(|error| matches!(
                error,
                TurnError::Reactive(ReactiveError::Context {
                    operation: "Signal::set",
                    ..
                })
            )),
            "the edit's flush ends before the value stage: {:?}",
            report.errors()
        );
        assert_eq!(
            input_text(&app, "pre-value editor").as_deref(),
            Some("alphaX"),
            "the failed turn leaves the residual local text on screen"
        );

        let report = app
            .click_label("pre-value delete")
            .expect("the deletion turn completes");
        assert!(
            report.errors().iter().any(|error| matches!(
                error,
                TurnError::FieldFault(ReadFault::FieldMissing(FieldError::MissingRow(missing)))
                    if *missing == row
            )),
            "the deleted row is reported as MissingRow: {:?}",
            report.errors()
        );
        assert_eq!(
            input_text(&app, "pre-value editor").as_deref(),
            Some("alphaX"),
            "the later deletion is delivery lag; the pending edit keeps its text"
        );

        let events: Vec<TextTrace> = app.state.borrow().text_trace.iter().copied().collect();
        let origin = match events.first().copied() {
            Some(TextTrace::Remount { origin }) => origin,
            other => panic!("the first event is the mount: {other:?}"),
        };
        assert_eq!(
            events,
            [
                TextTrace::Remount { origin },
                TextTrace::LocalEdit {
                    origin,
                    revision: 1,
                },
            ],
            "the deletion neither settles nor resets the pending edit"
        );
    }

    /// 失败的窗口挂载是“最后一棵树”上的失败：abort 之后没有绑定会再运行
    /// 刷新 step 0/值阶段，等值提交、排队删除与隔离集合必须在入口立即
    /// 结算，否则会留到 runtime 结束；反复失败的打开不得累积这些状态。
    /// 仍存活的其它树需要这份日志，测试见
    /// `a_failed_open_keeps_the_commit_log_for_the_surviving_tree`。
    #[test]
    fn a_failed_open_as_the_last_tree_settles_the_commit_log() {
        let mut app = Runtime::new();
        let (store, row) = observed_windowless_store(&mut app);
        // 失败的 flush 会留下这些延迟清理状态；无树入口必须立即结算。
        let key = attempt_key(&app, &store, row);
        {
            let mut state = app.state.borrow_mut();
            state.bump(DepKey::Field(key));
            state.note_field_key_write(key);
            state.queue_row_purge(&[row]);
            state.pending_quarantine_rows.insert(row);
        }
        let before = app.storage_report();
        assert_eq!(before.field_write_entries, 1);
        assert_eq!(before.write_epoch_entries, 1);
        assert_eq!(before.pending_row_purges, 1);
        assert_eq!(
            app.state.borrow().quarantined_rows().len(),
            1,
            "the queued deletion is quarantined before the failed open"
        );

        let error = app
            .open_window("bad", {
                let store = store.clone();
                move |_| {
                    store
                        .update(row, |note| note.text = note.text.clone())
                        .expect("equal write during the failed open");
                    Err(MountError::Component("open boom"))
                }
            })
            .expect_err("the window factory fails");
        assert!(matches!(
            error,
            WindowError::Mount(MountError::Component("open boom"))
        ));
        assert!(
            app.state.borrow().pending.borrow().is_empty(),
            "a failed open as the last tree settles the commit log"
        );
        let after = app.storage_report();
        assert_eq!(
            after.field_write_entries, 0,
            "the failed-open cleanup releases the queued row's write attempts"
        );
        assert_eq!(
            after.write_epoch_entries, 0,
            "the failed-open cleanup releases the queued row's field epochs"
        );
        assert_eq!(
            after.pending_row_purges, 0,
            "the failed-open cleanup purges the queued row"
        );
        assert!(
            app.state.borrow().quarantined_rows().is_empty(),
            "the failed-open cleanup clears the quarantine"
        );

        // 反复失败的打开每次都会让 factory 记录一条等值提交；结算必须逐次
        // 发生，不能累积到下一次打开或 runtime 结束。
        for round in 0..3 {
            let error = app
                .open_window("bad", {
                    let store = store.clone();
                    move |_| {
                        store
                            .update(row, |note| note.text = note.text.clone())
                            .expect("equal write during the repeated failed open");
                        Err(MountError::Component("open boom"))
                    }
                })
                .expect_err("the repeated window factory fails");
            assert!(matches!(
                error,
                WindowError::Mount(MountError::Component("open boom"))
            ));
            assert!(
                app.state.borrow().pending.borrow().is_empty(),
                "failed open {round} leaves no commit log behind"
            );
            let storage = app.storage_report();
            assert_eq!(
                storage.pending_row_purges, 0,
                "failed open {round} leaves no queued purge behind"
            );
            assert_eq!(
                storage.field_write_entries, 0,
                "failed open {round} leaves no field attempt entry behind"
            );
            assert_eq!(
                storage.write_epoch_entries, 0,
                "failed open {round} leaves no field epoch behind"
            );
        }
    }

    /// 关闭最后一个窗口本身不是 flush；它也必须丢弃已消费的提交日志，
    /// 否则行历史与等值提交会留到下一次挂载或 runtime 结束。
    #[test]
    fn closing_the_last_window_discards_the_commit_log() {
        let store = attempt_store();
        let row = insert_note(&store, "alpha");
        let mut app = Runtime::new();
        let window = app
            .open_window("main", {
                let store = store.clone();
                move |_| {
                    let store = store.clone();
                    view! { <InFlushEqualEditor store={store} row={row} /> }
                }
            })
            .expect("open the editor window");
        // 组件里的字段句柄安装了观察者；turn 之外的等值写入进入日志。
        store
            .update(row, |note| note.text = note.text.clone())
            .expect("equal write");
        assert_eq!(app.pending_change_count(), 1);

        app.close_window(window).expect("close the last window");
        assert_eq!(
            app.pending_change_count(),
            0,
            "closing the last window discards the commit log"
        );
    }

    #[component]
    fn WindowFieldNote(store: RowStore<AttemptNote>, row: RowId) -> MountResult<MountPlan> {
        let text = store.field::<String>(row, TEXT);
        view! { <text aria:label="window field">{text}</text> }
    }

    /// 关闭两个窗口中的一个不是“没有已提交界面”：存活树的下一次 flush 仍要
    /// 消费提交日志。`close_window_now` 只在释放最后一棵树时结算延迟清理；
    /// 无条件调用会把日志与待清理行提前丢弃，存活树的绑定再也看不到更新。
    #[test]
    fn closing_one_of_two_windows_keeps_the_commit_log_for_the_remaining_tree() {
        let store = attempt_store();
        let row = insert_note(&store, "alpha");
        let mut app = Runtime::new();
        app.declare_windows({
            let store = store.clone();
            move |catalog| {
                let main_store = store.clone();
                catalog.window(WindowSpec::new("main").primary(), move |_| {
                    let store = main_store.clone();
                    view! { <WindowFieldNote store={store} row={row} /> }
                })?;
                catalog.window(WindowSpec::new("details"), move |_| {
                    let store = store.clone();
                    view! { <WindowFieldNote store={store} row={row} /> }
                })?;
                Ok(())
            }
        })
        .expect("declare the two windows");
        app.show("main").expect("show the main window");
        let details = app.show("details").expect("show the details window");
        assert_eq!(app.windows().len(), 2);

        store
            .update(row, |note| note.text = String::from("changed"))
            .expect("the remote update");
        assert_eq!(
            app.pending_change_count(),
            1,
            "the mounted field's observer records the update"
        );

        app.close_window(details)
            .expect("close the non-last window");
        assert_eq!(
            app.pending_change_count(),
            1,
            "closing one of two windows must not settle the windowless cleanup"
        );

        app.refresh()
            .expect("the remaining tree consumes the retained log");
        assert!(
            app.texts().iter().any(|text| text == "changed"),
            "the remaining window's binding sees the update: {:?}",
            app.texts()
        );
    }

    /// `abort_open` 只在被放弃的挂载是最后一棵树时立即结算延迟清理。
    /// 仍存活的树还要在后续值阶段消费提交日志：把守卫改成无条件结算会让
    /// 存活窗口的绑定再也看不到 turn 之外的更新。
    #[test]
    fn a_failed_open_keeps_the_commit_log_for_the_surviving_tree() {
        let store = attempt_store();
        let row = insert_note(&store, "alpha");
        let mut app = Runtime::new();
        app.declare_windows({
            let store = store.clone();
            move |catalog| {
                let main_store = store.clone();
                catalog.window(WindowSpec::new("main").primary(), move |_| {
                    let store = main_store.clone();
                    view! { <WindowFieldNote store={store} row={row} /> }
                })?;
                let details_store = store.clone();
                catalog.window(WindowSpec::new("details"), move |_| {
                    let store = details_store.clone();
                    view! { <WindowFieldNote store={store} row={row} /> }
                })?;
                catalog.window(WindowSpec::new("bad"), move |_| {
                    Err(MountError::Component("bad open boom"))
                })?;
                Ok(())
            }
        })
        .expect("declare the windows");
        let main = app.show("main").expect("show the main window");
        app.show("details").expect("show the details window");

        store
            .update(row, |note| note.text = String::from("changed"))
            .expect("the remote update");
        assert_eq!(
            app.pending_change_count(),
            1,
            "the mounted field's observer records the update"
        );

        let error = app.show("bad").expect_err("the bad window factory fails");
        assert!(matches!(
            error,
            WindowError::Mount(MountError::Component("bad open boom"))
        ));
        assert_eq!(
            app.pending_change_count(),
            1,
            "a surviving tree still needs the commit log: the failed open must not settle it"
        );

        app.refresh()
            .expect("the surviving windows consume the retained log");
        let snapshot = app.presentation_of(main).expect("the main window snapshot");
        assert_eq!(
            snapshot
                .find_label("window field")
                .expect("the main field text")
                .text(),
            "changed",
            "the surviving tree's binding sees the pending update"
        );
    }

    /// step 0 应用等值尝试后 flush 失败，记录保留给同一 turn 内的重试。
    /// 重试不能再推进尝试代数一次（`updated` 切片必须已被消费清空）。
    /// 条目计数无法区分重复推进（map 长度不变），这里直接比较代数。
    #[test]
    fn a_same_turn_flush_retry_does_not_advance_the_attempt_epoch_again() {
        let store = attempt_store();
        let row = insert_note(&store, "alpha");
        let mut app = Runtime::new();
        app.mount({
            let store = store.clone();
            move || view! { <FailedFlushEditor store={store} row={row} /> }
        })
        .expect("mount the editor host");
        let key = attempt_key(&app, &store, row);
        let before = app.state.borrow().field_write_epoch(key);

        let report = app
            .click_label("failed trip")
            .expect("the fault is contained in the turn report");
        assert!(
            matches!(
                report.errors(),
                [TurnError::Reactive(ReactiveError::Context {
                    operation: "Signal::set",
                    ..
                })]
            ),
            "the failed flush is reported after step 0: {:?}",
            report.errors()
        );
        let applied = app.state.borrow().field_write_epoch(key);
        assert_eq!(
            applied,
            before + 1,
            "step 0 applies the handler's equal attempt once before the flush fails"
        );
        assert_eq!(app.storage_report().field_write_entries, 1);

        // 同一 turn 内再 flush 一次：`Runtime::refresh` 在下一个
        // `begin_turn` 之前仍看到同一条记录（turn 归属不变）。
        let _ = app.refresh();
        assert_eq!(
            app.state.borrow().field_write_epoch(key),
            applied,
            "the retry must not advance the consumed attempt again"
        );
    }
}

#[cfg(test)]
mod mount_cx_tests {
    use super::*;

    /// 两个入口各自的既有覆盖：本模块的
    /// `mount_cx_requires_a_mount_phase_with_a_live_owner` 只经过
    /// `Runtime::mount_cx`，`tests/creation_guard.rs` 的
    /// `mount_cx_in_a_binding_factory_creates_and_releases_branch_resources`
    /// 只经过自由函数 `mount_cx`。下面的测试同时调用两者，任一入口把
    /// `Phase::Binding` 移出合法集合都会失败。
    #[test]
    fn binding_is_a_mount_phase_for_both_entry_points() {
        let app = Runtime::new();
        {
            let mut state = app.state.borrow_mut();
            state.current_owner = Some(0);
            state.phase = Phase::Binding;
            state.disposing = 0;
        }
        let state = app.state.clone();
        let (runtime_cx, free_cx) =
            crate::context::install(&state, || (app.mount_cx(), crate::owner::mount_cx()));
        let runtime_owner = runtime_cx
            .expect("Runtime::mount_cx accepts Binding with a live owner")
            .owner();
        let free_owner = free_cx
            .expect("the free mount_cx accepts Binding with a live owner")
            .owner();
        assert_eq!(runtime_owner.slot(), 0);
        assert_eq!(free_owner.slot(), 0);
        assert_eq!(
            runtime_owner, free_owner,
            "both entry points resolve the same current owner"
        );
    }

    #[test]
    fn mount_cx_requires_a_mount_phase_with_a_live_owner() {
        let app = Runtime::new();
        assert_eq!(
            app.mount_cx().err(),
            Some(CreationError::NoOwner { phase: Phase::Idle }),
            "idle outside a mount scope has no current owner"
        );

        {
            let mut state = app.state.borrow_mut();
            state.current_owner = Some(0);
            state.phase = Phase::Memo;
        }
        assert_eq!(
            app.mount_cx().err(),
            Some(CreationError::ForbiddenPhase { phase: Phase::Memo }),
            "an owner in scope does not make the Memo phase a mount phase"
        );

        {
            let mut state = app.state.borrow_mut();
            state.phase = Phase::Setup;
        }
        let cx = app
            .mount_cx()
            .expect("Setup with a live owner yields a mount context");
        assert_eq!(cx.owner().slot(), 0);

        {
            let mut state = app.state.borrow_mut();
            state.phase = Phase::Binding;
            state.disposing = 0;
        }
        let cx = app
            .mount_cx()
            .expect("Binding with a live owner yields a mount context");
        assert_eq!(
            cx.owner().slot(),
            0,
            "a structure refresh belongs to the current owner, not a fresh slot"
        );

        {
            let mut state = app.state.borrow_mut();
            state.phase = Phase::Binding;
            state.disposing = 1;
        }
        assert_eq!(
            app.mount_cx().err(),
            Some(CreationError::Cleanup),
            "cleanup rejects the mount context even in a mount phase"
        );
    }
}

#[cfg(test)]
mod close_channel_tests {
    #![allow(unused_braces)]

    use super::*;
    use crate::prelude::*;

    /// 模拟其它操作留给全局通道的陈旧错误；关闭入口必须在调用处理器或
    /// cleanup 之前丢弃它们，否则一次干净的关闭会被误判为失败。
    fn seed_stale_channels(app: &Runtime) {
        let mut state = app.state.borrow_mut();
        state.fault = Some(crate::context::ContextFault {
            operation: "Signal::set",
            phase: Phase::Memo,
        });
        state.write_error = Some(WriteError::Context {
            operation: "Transaction::finish",
            phase: Phase::Memo,
        });
        state.creation_error = Some(CreationError::NoOwner {
            phase: Phase::Event,
        });
    }

    fn assert_channels_empty(app: &Runtime) {
        let state = app.state.borrow();
        assert!(state.fault.is_none(), "the context fault is consumed");
        assert!(state.write_error.is_none(), "the write error is consumed");
        assert!(
            state.creation_error.is_none(),
            "the creation rejection is consumed"
        );
    }

    #[test]
    fn begin_confirm_close_discards_stale_entry_errors() {
        let mut app = Runtime::new();
        app.declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new("main")
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                |window| {
                    window
                        .on_close(move |_| {
                            window
                                .request_show("confirm")
                                .expect("queue the confirmation");
                            CloseOutcome::Pending
                        })
                        .expect("register the close handler");
                    view! { <view><text>"parent"</text></view> }
                },
            )?;
            catalog.window(
                WindowSpec::new("confirm").confirmation_for("main"),
                |_| view! { <view /> },
            )?;
            Ok(())
        })
        .expect("declare the windows");
        let main = app.show("main").expect("show the primary window");
        seed_stale_channels(&app);

        app.request_close(main)
            .expect("stale errors from other operations must not reject the close");
        assert!(app.window_alive(main), "the parent stays open");
        assert!(
            app.windows()
                .iter()
                .any(|info| info.spec.key() == "confirm" && info.visible),
            "the confirmation opens despite the stale channel entries"
        );
        assert_channels_empty(&app);
    }

    #[test]
    fn close_window_now_discards_stale_entry_errors() {
        let mut app = Runtime::new();
        app.declare_windows(|catalog| {
            catalog.window(WindowSpec::new("main").primary(), |_| view! { <view /> })?;
            catalog.window(WindowSpec::new("other"), |_| view! { <view /> })?;
            Ok(())
        })
        .expect("declare the windows");
        let main = app.show("main").expect("show the main window");
        app.show("other").expect("show the other window");
        seed_stale_channels(&app);

        app.close_window(main)
            .expect("stale errors must not reject an unconditional close");
        assert!(!app.window_alive(main), "the window is closed");
        app.refresh().expect("the surviving window stays clean");
        assert_channels_empty(&app);
    }

    #[test]
    fn quit_reports_the_first_activation_error_and_consumes_every_channel() {
        let mut app = Runtime::new();
        app.declare_windows(|catalog| {
            // 字典序 "alpha" 在前：它的 cleanup fault 是 quit 报告的错误。
            catalog.window(WindowSpec::new("alpha").primary(), |_| {
                let sink = signal(0_i32);
                on_cleanup(move || sink.set(1));
                view! { <view /> }
            })?;
            catalog.window(WindowSpec::new("beta"), |_| {
                on_cleanup(|| {
                    let _rejected = signal(1_u32);
                });
                view! { <view /> }
            })?;
            Ok(())
        })
        .expect("declare the windows");
        app.show("alpha").expect("show alpha");
        app.show("beta").expect("show beta");

        let error = app.quit().expect_err("alpha's cleanup fault is reported");
        assert_eq!(
            error,
            SessionError::Window(WindowError::Mount(MountError::Context {
                operation: "Signal::set",
                phase: Phase::Idle,
            })),
            "quit keeps the first activation's error and drops beta's rejection"
        );
        assert!(app.windows().is_empty(), "both activations are released");
        assert!(!app.session_alive(), "quit ends the session");
        assert_channels_empty(&app);
    }

    #[test]
    fn confirmation_settlement_consumes_every_cleanup_channel() {
        let mut app = Runtime::new();
        app.declare_windows(|catalog| {
            catalog.window(
                WindowSpec::new("main")
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                |window| {
                    window
                        .on_close(move |_| {
                            window
                                .request_show("confirm")
                                .expect("queue the confirmation");
                            CloseOutcome::Pending
                        })
                        .expect("register the close handler");
                    view! { <view><text>"parent"</text></view> }
                },
            )?;
            catalog.window(
                WindowSpec::new("confirm").confirmation_for("main"),
                |window| {
                    let request = window
                        .close_request()
                        .expect("read the pending request")
                        .expect("a pending epoch");
                    let sink = signal(0_i32);
                    on_cleanup(move || {
                        let _rejected = signal(1_u32);
                        sink.set(1);
                    });
                    view! {
                        <view>
                            <button
                                aria:label="allow"
                                on:click={move || request.allow().expect("allow")}
                            >"Allow"</button>
                        </view>
                    }
                },
            )?;
            Ok(())
        })
        .expect("declare the windows");
        let main = app.show("main").expect("show the primary window");
        app.request_close(main).expect("open the confirmation");
        app.click_label("allow").expect("queue the allow reply");

        let error = app
            .apply_window_requests()
            .expect_err("the cleanup creation rejection is reported");
        assert_eq!(error, WindowError::Creation(CreationError::Cleanup));
        assert!(app.windows().is_empty(), "the close group is released");
        assert_channels_empty(&app);
    }
}

#[cfg(test)]
mod close_report_tests {
    #![allow(unused_braces)]

    use super::*;
    use crate::prelude::*;

    /// 关闭 panic 报告的处理器 typed 旁路。公开处理器可以通过 `Signal::with`
    /// 写这两类通道（`tests/close_confirmation.rs` 的
    /// `a_panicking_close_handler_reports_handler_channels_and_budget` 固定
    /// 该路径）；这里的内部探针直接种入三个通道，用来固定 `owned=true`
    /// 的预取顺序与 `owned=false`（关闭入口在既有 turn 内）的折叠路径。
    fn declare_channel_windows(app: &mut Runtime, state: Rc<RefCell<State>>) {
        app.declare_windows(move |catalog| {
            catalog.window(
                WindowSpec::new("main")
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                move |window| {
                    let state = state.clone();
                    window
                        .on_close(move |_| {
                            {
                                let mut state = state.borrow_mut();
                                state.creation_error = Some(CreationError::NoOwner {
                                    phase: Phase::Event,
                                });
                                state.fault = Some(ContextFault {
                                    operation: "Signal::set",
                                    phase: Phase::Event,
                                });
                                state.write_error = Some(WriteError::Context {
                                    operation: "Transaction::finish",
                                    phase: Phase::Event,
                                });
                            }
                            panic!("close channel boom");
                        })
                        .expect("register the close handler");
                    view! { <view /> }
                },
            )?;
            catalog.window(
                WindowSpec::new("confirm").confirmation_for("main"),
                |_| view! { <view /> },
            )?;
            Ok(())
        })
        .expect("declare the windows");
    }

    /// 关闭入口拥有独立 turn 时，panic 分支在 `begin_turn` 之前取走处理器
    /// 的 Creation/Context/Write，并按同一优先级进入报告。
    #[test]
    fn a_panicking_close_handler_reports_pre_taken_channels_in_order() {
        let mut app = Runtime::new();
        let state = app.state.clone();
        declare_channel_windows(&mut app, state);
        let main = app.show("main").expect("show the primary window");

        let error = app
            .request_close(main)
            .expect_err("the close handler panics");
        let WindowError::Close(CloseError::HandlerPanicked { report, .. }) = &error else {
            panic!("unexpected close error: {error:?}");
        };
        assert_eq!(
            report.errors(),
            [
                TurnError::HandlerPanicked(PanicInfo::new("close channel boom")),
                TurnError::Creation(CreationError::NoOwner {
                    phase: Phase::Event
                }),
                TurnError::Reactive(ReactiveError::Context {
                    operation: "Signal::set",
                    phase: Phase::Event,
                }),
                TurnError::Reactive(ReactiveError::Write(WriteError::Context {
                    operation: "Transaction::finish",
                    phase: Phase::Event,
                })),
            ],
            "handler-time typed channels keep the creation → Context → Write order"
        );
        assert!(
            !report.changed(),
            "typed channels alone are not presentation evidence"
        );
        assert!(
            app.window_alive(main),
            "the aborted epoch keeps the window open"
        );
    }

    thread_local! {
        /// 种入残留通道的工厂状态；测试串行运行。
        static RESIDUAL_SEED: RefCell<Option<Rc<RefCell<State>>>> = const { RefCell::new(None) };
    }

    /// 失败分支工厂直接种入 fault/write 旁路：`refresh_tree_once` 的失败
    /// 路径把它们写回 `State`，形成关闭收尾的残留通道。工厂体（而非组件
    /// setup）不会被结构挂载提前取走 fault，因此两个通道都会留到失败树
    /// 刷新之后。公开 factory 不能直接写 `State`，这是内部探针。
    #[component]
    fn CloseResidualSeedHost(seed: Signal<bool>) -> MountResult<MountPlan> {
        let then = crate::view::ChildrenFactory::from(|| {
            let state = RESIDUAL_SEED
                .with(|slot| slot.borrow().clone())
                .expect("the residual seeder is installed");
            {
                let mut state = state.borrow_mut();
                state.fault = Some(ContextFault {
                    operation: "Signal::set",
                    phase: Phase::Memo,
                });
                state.write_error = Some(WriteError::Context {
                    operation: "Transaction::finish",
                    phase: Phase::Memo,
                });
            }
            Err(MountError::Component("seed boom"))
        });
        Ok(crate::view::MountPlan::new(vec![crate::view::show(
            seed, then, None,
        )]))
    }

    #[component]
    fn CloseMainBoom() -> MountResult<MountPlan> {
        Err(MountError::Component("main boom"))
    }

    /// 残留在同一关闭报告里的位置固定：首个 flush 失败之后、drain 组
    /// （多树其余失败）之前。失败树的次级 typed 失败由 `refresh_tree_once`
    /// 按树序暂存为 pending 记录（#429），而 `drain_turn_state_for_epoch`
    /// 先于 `extra_flush_errors` 报告 pending；种入残留的失败树因此可以是
    /// 任意一棵，不再依赖“最后一棵树”的旧写回顺序。把折叠移到
    /// `drain_turn_state_for_epoch` 之后，精确向量就会变成
    /// [panic, first, extra, Context, Write]。
    #[test]
    fn close_panic_residual_channels_precede_the_drain_group() {
        let mut app = Runtime::new();
        let state = app.state.clone();
        let (main_broken, seed) = app
            .setup(|| (signal(false), signal(false)))
            .expect("setup the failing branches");
        app.declare_windows(move |catalog| {
            catalog.window(
                WindowSpec::new("main")
                    .primary()
                    .close_policy(ClosePolicy::Confirm),
                move |window| {
                    window
                        .on_close(move |_| {
                            main_broken.set(true);
                            seed.set(true);
                            panic!("close residual order boom");
                        })
                        .expect("register the close handler");
                    let when = memo(move || main_broken.get());
                    view! {
                        <view>
                            <Show when={when}><CloseMainBoom /></Show>
                        </view>
                    }
                },
            )?;
            catalog.window(WindowSpec::new("other"), move |_| {
                view! {
                    <view>
                        <CloseResidualSeedHost seed={seed} />
                    </view>
                }
            })?;
            catalog.window(
                WindowSpec::new("confirm").confirmation_for("main"),
                |_| view! { <view /> },
            )?;
            Ok(())
        })
        .expect("declare the windows");
        let main = app.show("main").expect("show the primary window");
        app.show("other").expect("show the other window");
        RESIDUAL_SEED.with(|slot| *slot.borrow_mut() = Some(state));

        let error = app
            .request_close(main)
            .expect_err("the close handler panics");
        let WindowError::Close(CloseError::HandlerPanicked { report, .. }) = &error else {
            panic!("unexpected close error: {error:?}");
        };
        assert_eq!(
            report.errors(),
            [
                TurnError::HandlerPanicked(PanicInfo::new("close residual order boom")),
                TurnError::FactoryFailed(MountError::Component("main boom")),
                TurnError::Reactive(ReactiveError::Context {
                    operation: "Signal::set",
                    phase: Phase::Memo,
                }),
                TurnError::Reactive(ReactiveError::Write(WriteError::Context {
                    operation: "Transaction::finish",
                    phase: Phase::Memo,
                })),
                TurnError::FactoryFailed(MountError::Component("seed boom")),
            ],
            "residual Context/Write sit between the first flush error and the drain group"
        );
    }

    /// 关闭入口运行在既有 turn 内时 panic 分支不预取；收尾的入口错误只
    /// 取走 Context，残留 Write 必须由 `report_residual_flush_errors` 折叠
    /// 进关闭报告，而不是留给下一次无关刷新或外层 turn。
    ///
    /// 该模式下处理器创建拒绝由 `finish_command_without_ui` 暂存给外层
    /// turn，处理器预算也不进入关闭报告；文档只对公开入口（`owned=true`）
    /// 承诺完整的预取顺序。
    #[test]
    fn a_close_panic_inside_an_outer_turn_folds_the_residual_write() {
        let mut app = Runtime::new();
        let state = app.state.clone();
        declare_channel_windows(&mut app, state);
        let main = app.show("main").expect("show the primary window");
        // 模拟处理器内发起关闭：外层 turn 仍活动，关闭入口没有独立报告。
        app.state.borrow_mut().begin_turn();

        let error = app
            .request_close(main)
            .expect_err("the close handler panics");
        let WindowError::Close(CloseError::HandlerPanicked { report, .. }) = &error else {
            panic!("unexpected close error: {error:?}");
        };
        assert_eq!(
            report.errors(),
            [
                TurnError::HandlerPanicked(PanicInfo::new("close channel boom")),
                TurnError::Reactive(ReactiveError::Context {
                    operation: "Signal::set",
                    phase: Phase::Event,
                }),
                TurnError::Reactive(ReactiveError::Write(WriteError::Context {
                    operation: "Transaction::finish",
                    phase: Phase::Event,
                })),
            ],
            "the first flush error is followed by the residual write channel"
        );
    }
}

#[cfg(test)]
mod flush_fault_tests {
    use super::*;

    fn pending_mounts(state: &State) -> Vec<MountError> {
        state
            .turn
            .pending_errors
            .iter()
            .map(|pending| match &pending.result {
                PendingResult::Mount(error) => error.clone(),
                PendingResult::HandlerFailed(error) => {
                    panic!("unexpected handler failure: {error:?}")
                }
                PendingResult::HandlerPanicked(panic) => {
                    panic!("unexpected handler panic: {panic:?}")
                }
            })
            .collect()
    }

    /// `take_flush_faults` 的入口错误按 **StructureWriteRejected → Context →
    /// Write → Creation** 选择；其余三类都已取走，并按同一优先级暂存到
    /// 本轮记录。
    ///
    /// 公开 API 的受门写入发生在结构 staging 作用域内，由 factory 检查点
    /// 消费或经 turn 收尾报告；值阶段能运行的用户代码（memo compute）处于
    /// `Phase::Memo`，字段 accessor 又无法回调 runtime，因此 turn 级
    /// `structure_write` 没有稳定的公开入口场景。这里直接种入 State，固定
    /// flush 起点的阶梯行为与“取走后不阻塞下一轮”。
    #[test]
    fn structure_write_wins_and_the_rest_are_deferred_in_order() {
        let mut app = Runtime::new();
        {
            let mut state = app.state.borrow_mut();
            state.structure_write = Some("Signal::set");
            state.fault = Some(crate::context::ContextFault {
                operation: "Signal::set",
                phase: Phase::Memo,
            });
            state.write_error = Some(WriteError::Context {
                operation: "Transaction::finish",
                phase: Phase::Memo,
            });
            state.creation_error = Some(CreationError::NoOwner { phase: Phase::Memo });
        }
        let error = app
            .take_flush_faults()
            .expect_err("the structure write is the entry error");
        assert_eq!(
            error,
            MountError::StructureWriteRejected {
                operation: "Signal::set"
            }
        );
        {
            let state = app.state.borrow();
            assert!(state.structure_write.is_none(), "the entry error is taken");
            assert!(state.fault.is_none(), "the context fault is consumed");
            assert!(state.write_error.is_none(), "the write error is consumed");
            assert!(
                state.creation_error.is_none(),
                "the creation rejection is consumed"
            );
            assert_eq!(
                pending_mounts(&state),
                [
                    MountError::Context {
                        operation: "Signal::set",
                        phase: Phase::Memo,
                    },
                    MountError::Write(WriteError::Context {
                        operation: "Transaction::finish",
                        phase: Phase::Memo,
                    }),
                    MountError::Creation(CreationError::NoOwner { phase: Phase::Memo }),
                ],
                "the deferred errors keep the documented Context -> Write -> Creation order"
            );
            assert!(
                state
                    .turn
                    .pending_errors
                    .iter()
                    .all(|pending| pending.epoch == 0),
                "a flush outside a turn defers with epoch 0"
            );
        }
        // 取走的四类错误都不再阻塞下一次 flush。
        assert!(
            app.take_flush_faults().is_ok(),
            "the taken channels do not leak into the next flush"
        );
    }
}

#[cfg(test)]
mod focus_finalize_tests {
    #![allow(unused_braces)]

    use super::*;
    use crate::prelude::*;

    #[component]
    fn PressFinalizeProbe() -> MountResult<MountPlan> {
        view! {
            <view>
                <button aria:label="first">"First"</button>
                <button aria:label="second">"Second"</button>
            </view>
        }
    }

    /// 成功的按压移动焦点时收尾恰好一次：`move_focus` 自己发布焦点移动，
    /// `finish_focus_turn` 在 caret 决策之后再做一次收尾。多一次收尾会让
    /// `refresh_round` 多推进一轮（重复的整树刷新）。
    #[test]
    fn a_successful_focus_press_finalizes_the_turn_once() {
        let mut app = Runtime::new();
        app.mount(|| view! { <PressFinalizeProbe /> })
            .expect("mount the press probe");
        app.focus("first").expect("focus the first button");
        let second = app
            .presentation()
            .expect("snapshot")
            .find_label("second")
            .expect("second")
            .id();
        let rounds = app.state.borrow().refresh_round;

        let report = app
            .dispatch_intent(Intent::press(second, None))
            .expect("press the second button");
        assert!(report.is_ok());
        assert!(report.changed(), "the focus move published a change");
        assert_eq!(
            app.state.borrow().refresh_round - rounds,
            2,
            "one flush publishes the focus move, one publishes the turn's single finalize"
        );
    }

    /// `Refreshed` 跳过了 `finish_command_without_ui`；刷新期间写进 `State`
    /// 的 fault/write 与暂存的创建拒绝都必须并入本 turn，而不是留给下一次
    /// 无关 turn。公开路径（结构阶段创建、值阶段第一次计算的 memo 加同树的
    /// 失败 factory）由 `tests/focus.rs` 的
    /// `a_refreshed_focus_turn_folds_a_lazy_memos_residual_channels` 固定，
    /// 这里直接种入三个通道，固定折叠顺序与“不泄漏到下一轮”。#429 删除了
    /// 旧注释里“公共 API 构造不出该场景”的错误前提。
    #[test]
    fn a_refreshed_focus_turn_folds_every_residual_channel() {
        let mut app = Runtime::new();
        app.mount(|| view! { <PressFinalizeProbe /> })
            .expect("mount the press probe");
        let _turn = app.begin_direct_turn().expect("begin the turn");
        let state = app.state.clone();
        let mut report = TurnReport::default();
        let revision = app.tree_revision(TreeSlot::Root);
        crate::context::install(&state, || {
            let baseline = app.focus_baseline(TreeSlot::Root, None);
            {
                let mut state = app.state.borrow_mut();
                state.fault = Some(crate::context::ContextFault {
                    operation: "Signal::set",
                    phase: Phase::Memo,
                });
                state.write_error = Some(WriteError::Context {
                    operation: "Transaction::finish",
                    phase: Phase::Memo,
                });
                state.creation_error = Some(CreationError::NoOwner { phase: Phase::Memo });
            }
            app.finish_focus_turn(
                &mut report,
                Err(FocusFlushError::Refreshed(MountError::FactoryFailed(
                    Box::new(MountError::Component("boom")),
                ))),
                baseline,
            );
        });
        assert_eq!(
            app.tree_revision(TreeSlot::Root),
            revision,
            "a failed refresh without a commit publishes nothing"
        );
        assert_eq!(
            report.errors(),
            [
                TurnError::FactoryFailed(MountError::Component("boom")),
                TurnError::Reactive(ReactiveError::Context {
                    operation: "Signal::set",
                    phase: Phase::Memo,
                }),
                TurnError::Reactive(ReactiveError::Write(WriteError::Context {
                    operation: "Transaction::finish",
                    phase: Phase::Memo,
                })),
                TurnError::Creation(CreationError::NoOwner { phase: Phase::Memo }),
            ],
            "the residuals are folded after the flush's primary error in Context -> Write -> Creation order"
        );
        {
            let state = app.state.borrow();
            assert!(state.fault.is_none(), "the folded fault does not leak");
            assert!(
                state.write_error.is_none(),
                "the folded write does not leak"
            );
            assert!(
                state.creation_error.is_none(),
                "the folded creation does not leak"
            );
        }
    }
}
