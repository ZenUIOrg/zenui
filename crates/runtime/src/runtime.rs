//! turn 引擎与公开的 `Runtime`。
//!
//! 一个 turn 从派发（Intent、命令、拖放、UIA 动作或任务交付批次）开始，
//! 经过 handler、模型/UI 写入、flush 与快照发布，到宿主动作结算结束；
//! runtime 是挂载树、焦点与 close epoch 的唯一所有者。本模块按职责拆分
//! 为 `mount`/`turn`/`input`/`focus`/`text`/`window`/`task`/`observe` 等
//! 子模块，公开类型保留在这里。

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
use zenui_presentation::{NodeRef, PresentationKey};
use zenui_style::Length;
use zenui_style::vocabulary::{AttrKey, Role, access_key_character, access_key_matches};

use crate::context::{self, ContextFault, DepKey, Phase, with_state};
use crate::dispatch::{DispatchError, NodeOperation};
use crate::menu::{
    CommandError, CommandEvent, CommandHandler, CommandSource, MenuCommand, MenuCommandState,
    MenuSpec, MenuStateError, MenuStateHandler, TextMenuCommand,
};
use crate::node::{
    AttrListId, AuxHandles, BindingList, BindingListId, BindingPart, BindingPatchLog,
    BindingPatchMark, BindingRef, BindingTable, BindingType, BindingValue, EditStateId,
    ElementData, ElementFlags, EventListId, NO_PAYLOAD, NodeKindTag, PartId, Pool, ReadSlot,
    SemanticsId, SlotArena, TagId, TreeKey,
};
use crate::owner::{CreationError, MountCx, Owner};
use crate::session::{SessionAction, SessionCtx, SessionError, SessionPolicy};
use crate::signal::{MemoCell, SignalCell};
use crate::store::{CachedRowSet, TodoRow, WriteError};
use crate::task::{TaskRecord, WakeCallback};
use crate::text_edit::{self, Edit, Movement};
use crate::tray::{TrayError, TraySpec};
use crate::window::{
    ActivationId, CatalogEntry, CatalogError, CloseError, CloseEvent, CloseHandler, CloseOutcome,
    ClosePolicy, CloseReply, CloseRequest, CloseSource, DropError, DropEvent, DropHandler,
    WindowAction, WindowCatalog, WindowCtx, WindowError, WindowInfo, WindowRecord, WindowRequest,
    WindowRole,
};
use zenui_presentation::{
    Appearance, NodeId, NodeStatus, PresentationDelta, PresentationSnapshot, PresentationUpdate,
    SnapshotAction, SnapshotActions, SnapshotAttr, SnapshotElement, SnapshotNode, SnapshotRowBand,
    SnapshotSemantics, SnapshotText, SnapshotValue, TextEditState,
};
use zenui_view::{
    AnchorLostEvent, AnchorVisibilityEvent, Attr, AttrValue, BeforeInputEvent, BlurEvent,
    ChangeEvent, ChildrenFactory, ClickEvent, ClipboardEvent, Code, CompositionEvent,
    CompositionPhase, ElementRefId, EnterFinishedEvent, ErasedRowView, ErasedStore, Event,
    ExitFinishedEvent, FactTree, FocusCause, FocusEvent, FocusOrigin, ForDriver, ForRows,
    HandlerError, HandlerOutcome, InputEvent, Key, KeyEvent, MountError, MountPlan, MountResult,
    PlanNode, Read, ReadFault, ReadValue, ResetEvent, ResizeEvent, ScrollEvent,
    SelectionChangeEvent, SemanticsValue, SubmitEvent, WindowClosedEvent, WindowHiddenEvent,
};

/// 事件来源、目标与修饰键定义位于 `zenui-view`；这里保持 `crate::runtime::*` 路径。
pub use zenui_view::{ChangeSubject, EventSource, EventTarget, Modifiers};

use zenui_view::WindowTarget;

#[cfg(test)]
pub(crate) use crate::clock::FakeClock;

// 引擎核心按职责拆分；类型定义与共享常量保留在本模块。
mod access_key;
mod context_menu;
mod diagnostics;
mod element_query;
mod element_ref;
pub(crate) mod facts;
pub use self::facts::FactFailure;
mod focus;
mod focus_scope;
mod gesture;
mod input;
mod input_events;
mod intent;
mod mount_attr;
mod spacers;
mod style_mount;
use self::diagnostics::DiagnosticEntry;
pub use self::diagnostics::RuntimeDiagnostic;
pub(crate) use element_ref::{CapabilityCommand, ElementRefLookup};
pub use gesture::{GestureSettings, LongPressMenuRequest};
pub(crate) use mount_attr::{push_mounted_attr, push_relation_attr};
pub use pointer::PointerSettings;
pub use schedule::{
    DeadlineFault, DeadlineFaultKind, DeadlinePhase, DeadlineRegistration, DeadlineSource,
    DeadlineSourceError, DeadlineSourceId, PreparedDeadlines, ScheduleQuery,
};
pub(crate) use spacers::{ensure_spacers, set_spacer_height};
pub(crate) mod memo_deps;
mod menu;
mod mount;
mod node_arena;
mod observe;
mod pointer;
mod row_window;
pub(crate) mod schedule;
mod session;
mod snapshot;
mod state;
mod task;
mod text;
mod text_nav;
mod text_pointer;
mod tray;
mod turn;
mod window;

pub(crate) use state::{drain_disposals, observe_store_commits};

pub use context_menu::{ContextMenuError, ContextMenuReport, NodeContextMenuRequest};
pub use text_pointer::{TextKeyHint, TextPressHint};

/// 类型化载荷；后续切片的键盘、菜单等 intent 在此扩展。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum IntentPayload {
    /// 一次点击；`closest-wins` 解析目标，松开时派发。
    Click {
        /// 场景中的逻辑坐标；UIA 与测试使用 `None`。
        position: Option<zenui_view::Point>,
        /// 触发点击的鼠标键；UIA 与测试使用 `None`。
        button: Option<zenui_view::MouseButton>,
        /// 连续点击次数；`1` 是普通 click，`>= 2` 可触发 dblclick 默认。
        click_count: u8,
        /// 指针序列合成的点击由宿主声明种类；没有指针序列在后面的点击是
        /// `None`。
        pointer_type: Option<zenui_view::PointerType>,
    },
    /// 激活一个窗口目标或应用自身；runtime 只校验目标仍然可用，原生激活
    /// 由宿主执行。
    Activate,
    /// 指针按下；宿主已算好 text-input 的字符偏移与词/行区间。
    Press {
        /// 按下位置与多击选择提示；不在文本上时各字段为空。
        hint: TextPressHint,
        /// 触发本次按下的指针种类；未知时为 `None`。
        pointer_type: Option<zenui_view::PointerType>,
    },
    /// 一次键盘按下；目标可以是节点或窗口根。
    ///
    /// 没有 Ctrl 的 Alt+字符由 runtime 当作 access key：在目标树当前的
    /// topmost 模态作用域内按前序解析并走普通 click 激活；`repeat` 为真时
    /// 不激活。Ctrl+Alt（AltGr）与普通字符不触发。
    KeyDown {
        /// 逻辑键；组合键与字符映射由视图层解释。
        key: Key,
        /// 物理键码；`Code::Other(0)` 表示宿主没有提供。
        code: Code,
        /// 本次按下的修饰键状态。
        modifiers: Modifiers,
        /// 是否为按住产生的重复事件；处理器可据此跳过重复动作。
        repeat: bool,
        /// 宿主按场景 caret 与分词几何算好的移动/删除提示。
        ///
        /// 只有文本输入的默认动作读取它；runtime 不依赖 renderer，没有
        /// 几何的调用保持空提示，词级操作退回字素边界。
        hint: TextKeyHint,
    },
    /// 一次键盘抬起；目标可以是节点或窗口根。
    KeyUp {
        /// 逻辑键。
        key: Key,
        /// 物理键码。
        code: Code,
        /// 本次抬起时的修饰键状态。
        modifiers: Modifiers,
    },
    /// 一次节点上下文菜单请求；位置缺失表示键盘调用。
    ContextMenu {
        /// 场景中的逻辑指针位置；键盘调用（Apps/Shift+F10）为 `None`。
        position: Option<zenui_view::Point>,
    },
}

/// 剪贴板动作类型，用于 [`Runtime::dispatch_clipboard_node`]。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClipboardAction {
    /// 复制到剪贴板（`on:copy`）。
    Copy,
    /// 剪切到剪贴板（`on:cut`）。
    Cut,
    /// 从剪贴板粘贴（`on:paste`）。
    Paste,
}

/// 一个路由型用户意图。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Intent {
    source: EventSource,
    target: EventTarget,
    payload: IntentPayload,
    modifiers: Modifiers,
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
    /// 以逐节点独立哈希经可交换模加汇总：单节点变更只重算该节点并做差量更新，
    /// 相同内容（包括 `A -> B -> A` 等值往返）恒得相同指纹。
    content: u64,
    /// 提交时仍挂载的文本输入帧（按 `Rc` 共享，增量提交零全量克隆）。
    frames: Rc<BTreeMap<usize, (NodeId, TextFrame)>>,
    /// 提交时的复选本地值（按 `Rc` 共享，增量提交零全量克隆）。
    checkboxes: Rc<BTreeMap<usize, (NodeId, bool)>>,
    /// 提交时的树内焦点身份。
    focused: Option<NodeId>,
    /// 焦点元素槽位；`focused` 是身份，查帧需要槽位键。
    focused_element: Option<usize>,
}

/// 每棵树的增量已提交影子缓存：结构未变时只重算脏元素与脏文本节点。
#[derive(Default)]
struct CommittedTreeCache {
    initialized: bool,
    structure_dirty: bool,
    structure_hash: u64,
    content_acc: u64,
    element_hashes: std::collections::HashMap<usize, u64>,
    text_hashes: std::collections::HashMap<u32, u64>,
    dirty_elements: Vec<usize>,
    dirty_texts: Vec<u32>,
    frames: Rc<BTreeMap<usize, (NodeId, TextFrame)>>,
    checkboxes: Rc<BTreeMap<usize, (NodeId, bool)>>,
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

/// 两次已提交影子之间与 turn 报告有关的差异。
#[derive(Clone, Copy, Default)]
struct CommittedFrameDiff {
    /// 任一树的已提交呈现变了。
    moved: bool,
    /// 受影响树的已提交焦点、caret/selection 与 preedit 差异。
    reveal: RevealFlags,
}

/// 一次 turn 的 flow 结果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TurnOutcome {
    consumed: bool,
    prevent_default: bool,
}

/// 一个 turn 的处理器、窗口/会话请求与结构结算轮数上限。
///
/// 超限后不再运行用户处理器或接受请求，已执行写入保留；turn 收尾把
/// [`TurnError::BudgetExceeded`] 并入报告。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct TurnBudget {
    /// 本 turn 允许运行的用户处理器数；超限后不再运行处理器。
    pub handlers: u32,
    /// 本 turn 允许排队的窗口/会话请求数。
    pub window_requests: u32,
    /// 本 turn 允许的结构/焦点结算轮数；超限后停止继续结算结构。
    pub structure_rounds: u32,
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
    /// 正在路由的 contextmenu 事件位置；请求据此携带菜单锚点。
    /// 外层 `None` 表示没有正在路由的 contextmenu，内层 `None` 是键盘调用。
    context_menu_position: Option<Option<zenui_view::Point>>,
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
    /// 处理器返回 `Err`；本事件剩余处理器与默认动作停止，已提交写入保留。
    HandlerFailed(HandlerError),
    /// 处理器 panic 被 contain；事件槽与阶段已恢复，turn 继续收尾。
    HandlerPanicked(PanicInfo),
    /// 响应式/结构结算的 typed 失败；具体原因保留在 [`ReactiveError`]。
    Reactive(ReactiveError),
    /// `Show`/`For`/`Children` factory 返回错误；该拟议结构不发布。
    FactoryFailed(MountError),
    /// factory panic 被 contain；该拟议结构不发布。
    FactoryPanicked(PanicInfo),
    /// owner cleanup 或释放批次中的用户值析构 panic；释放链继续。
    CleanupPanicked(PanicInfo),
    /// 结构 staging 的受门写入（`Signal::set`、Todo `Transaction::finish`
    /// 与通用 `RowStore` 事务）被拒绝；该写入不改变模型，拟议结构不发布。
    StructureWriteRejected,
    /// 绑定读取失败；最后已提交值保留。
    FieldFault(ReadFault),
    /// Signal/Memo 创建被拒绝；已提交写入保留，turn 继续收尾。
    Creation(crate::owner::CreationError),
    /// `Confirm` 关闭处理器返回 `Pending`，但声明的确认窗口在关闭 turn
    /// 结束后仍不可见；父窗口按 `Deny` 失败关闭并保持打开。
    CloseConfirmationNotShown {
        /// 父窗口 activation。
        window: ActivationId,
        /// 父窗口目录键。
        key: String,
    },
    /// 本 turn 的处理器、窗口请求或结构结算预算耗尽；已执行写入保留。
    BudgetExceeded(TurnBudget),
    /// 截止来源在查询、冻结或执行入口失败；该登记已标为 Faulted，其它来源
    /// 继续，已消费工作不重放。
    Schedule(DeadlineFault),
}

/// turn 内响应式或结构结算的 typed 失败。
///
/// 每个变体保留原始错误，不压成字符串；绑定读取失败单独走
/// [`TurnError::FieldFault`]。
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ReactiveError {
    /// 只读阶段尝试创建资源或写入；操作与 phase 来自写入门。
    Context {
        /// 被拒绝的操作名。
        operation: &'static str,
        /// 拒绝发生时的阶段。
        phase: Phase,
    },
    /// Store/Signal 写入被拒绝；具体原因保留。
    Write(WriteError),
    /// `For` 的 key 投影重复；不提交任何行变化。
    DuplicateKey,
    /// Store 拒绝的读取或投影。
    Store(StoreError),
    /// 行集来自另一个 Store。
    WrongStore {
        /// `For` 声明的来源 Store。
        expected: StoreId,
        /// 行集实际所属的 Store。
        found: StoreId,
    },
}

/// 一次用户输入 turn 的报告；宿主据此决定是否执行原生默认动作。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnReport {
    outcome: TurnOutcome,
    errors: Vec<TurnError>,
    reveal: RevealFlags,
    changed: bool,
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
/// 目标位于 topmost 模态作用域之外时 label 入口的稳定错误文本。
const INERT_TARGET: &str = "target is inert behind a modal focus scope";

const SUSPENDED_TARGET: &str = "target window input is suspended";

const REENTRANT_TURN: &str = "a direct primitive cannot run inside an active turn";

pub(crate) enum Resource {
    Signal(u32, u32),
    Memo(u32, u32),
    /// 按键扇出选择器槽位与代际；随所属 owner 释放并回收槽位。
    Selector(u32, u32),
    /// 元素引用槽位与代际；释放后旧句柄读取被拒绝。
    ElementRef(u32, u32),
    Event(usize),
    /// 随 owner 释放的 arena 节点；保证文本/Show/For 等没有元素槽的节点也能回收。
    Node(NodeRef),
    /// 组件截止来源登记槽位与代际；释放后旧句柄与已冻结工作都失效。
    Deadline(u32, u64),
    /// 受控打开来源的提交观察；挂载失败或 owner 释放时移除。
    Observation(TreeSlot, u64),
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

/// 通用行 Store 的类型擦除读取入口；定义位于 `zenui-view`。
///
/// `Field<T>` 只保存 `StoreId + RowId + FieldId`，读取都经这里分派回
/// typed Store，避免运行时依赖具体的 `R`。
pub(crate) use zenui_view::StoreReader;

/// 一次字段读取的 typed 结果；区分已删除行与未注册字段。
pub(crate) enum ModelFieldRead {
    Value(Box<dyn std::any::Any>),
    MissingRow,
    UnknownField,
}

pub(crate) struct OwnerRecord {
    parent: Option<u32>,
    children: Vec<u32>,
    /// 创建该 owner 时正在挂载的树；组件来源按它决定窗口隐藏/待决关闭时
    /// 是否参与截止聚合。应用 owner 没有树；窗口根 owner 捕获 factory 的
    /// 窗口树。
    tree: Option<TreeSlot>,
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
    style_set: zenui_style::cascade::StyleSet,
    events: Vec<usize>,
    edit: LocalState,
    semantics: SnapshotSemantics,
}

struct AuxArenas {
    attrs: Pool<Vec<MountedAttr>>,
    events: Pool<Vec<usize>>,
    edits: Pool<LocalState>,
    binding_lists: Pool<BindingList>,
    semantics: Pool<SnapshotSemantics>,
}

static NEXT_RUNTIME: AtomicU32 = AtomicU32::new(1);

/// 一棵已提交树的身份：headless 根，或目录中的窗口键。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum TreeSlot {
    Root,
    Window(&'static str),
}

/// 一个登记了锚点事实的元素。
///
/// 关系修订只在目标真正改变时推进；`last_delivered` 与 `last_scene` 是
/// runtime 的去重权威：同一关系同一值的重复场景不重复派发，旧场景序号
/// 不覆盖新读数。关系从有到无只产生一次 `AnchorLost`。
#[derive(Clone, Copy)]
pub(crate) struct AnchorReceiver {
    pub(crate) element: NodeRef,
    pub(crate) anchor_ref: ElementRefId,
    /// 最近一次解析出的锚点；关系失效后保留最后目标，供 `AnchorLost` 载荷。
    pub(crate) anchor: Option<NodeRef>,
    pub(crate) revision: u64,
    /// 是否曾经解析出锚点；从未绑定的引用不产生 `AnchorLost`。
    pub(crate) ever_bound: bool,
    /// 当前关系是否已失效。
    pub(crate) lost: bool,
    pub(crate) lost_delivered: bool,
    /// 最后一次实际派发的 `(关系修订, 可见性)`。
    pub(crate) last_delivered: Option<(u64, bool)>,
    /// 已接纳的最高场景发布序号。
    pub(crate) last_scene: u64,
}

/// 一个受控打开来源的提交观察登记。
///
/// `read` 在原值阶段求值；成功值只有在变化或显式请求时才交付。读取失败保留
/// 上一个成功值并报告 fault，不把失败当成 `false`。
pub(crate) struct OpenObservationEntry {
    pub(crate) id: u64,
    pub(crate) owner: u32,
    pub(crate) read: Read<bool>,
    pub(crate) last: Option<bool>,
    pub(crate) fault: Option<ReadFault>,
    /// 下一次结算必须交付，即使值与上次相同（显式意图或 `sync()` 请求）。
    pub(crate) dirty: bool,
    pub(crate) callback: Rc<RefCell<dyn FnMut(bool)>>,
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
    /// 当前树的 `:focus-visible` 模态标志（键盘/无障碍获焦为真，指针按压为假）。
    focus_visible: bool,
    /// 活动焦点作用域栈，外层在前；最后一个是 topmost 模态 scope。
    ///
    /// 条目按已提交树的模态根身份同步；根消失时按保存的焦点恢复，
    /// 窗口关闭整棵树被丢弃，不跨窗口恢复。
    focus_scopes: Vec<FocusScopeEntry>,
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

pub(crate) struct State {
    pub(crate) id: u32,
    /// 构造时选定的唯一时钟来源；只读句柄共享它。
    pub(crate) clock: crate::clock::RuntimeClock,
    /// 组件截止来源登记表与调度修订号。
    pub(crate) deadline: schedule::DeadlineRegistry,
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
    pub(crate) pending_value_drops: Vec<Box<dyn Any>>,
    /// 正在挂载或刷新的树；元素挂载时记录自己的树，查找为 O(1)。
    building_tree: Option<TreeSlot>,
    /// 统一 UI 节点身份；旧 payload 存储仍由 elements/components/trees 承担。
    nodes: NodeArena,
    /// 带动态 `class={expr}` 绑定的稀疏元素状态表（随元素卸载清理）。
    pub(super) dynamic_classes: BTreeMap<usize, style_mount::DynamicClassState>,
    pub(super) dynamic_css_styles: BTreeMap<usize, Vec<style_mount::MountedCssStyle>>,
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
    /// 当前带有未中断连续输入撤销 run 的文本输入元素槽位，供焦点切换 O(active) 断开。
    active_edit_runs: Vec<usize>,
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
    /// 布尔信号零堆分配共享单例。
    pub(crate) bool_false: Rc<dyn Any>,
    pub(crate) bool_true: Rc<dyn Any>,
    /// 按键扇出选择器槽位与空闲表。
    pub(crate) selectors: Vec<crate::selector::SelectorCell>,
    pub(crate) free_selectors: Vec<u32>,
    /// 脏 memo 候选列表，避免 `settle_memos` 在零脏 memo 时全树扫描。
    pub(crate) dirty_memos: Vec<u32>,
    /// 声明了 `modal` 属性的存活元素槽位集合；为空时 `modal_roots` 走 O(1) 快路径。
    pub(crate) modal_elements: BTreeSet<usize>,
    /// `ElementRef` 绑定/解绑/释放单调版本号；未变时带引用关系的元素也可复用缓存快照。
    pub(crate) element_ref_binding_version: u64,
    /// 每棵树的增量已提交影子缓存。
    committed_caches: BTreeMap<TreeSlot, CommittedTreeCache>,
    /// `invalidate_dependents` 复用工作区（零堆分配下游消费者标脏）。
    pub(crate) inv_walk_stack: Vec<u32>,
    pub(crate) inv_walk_seen: Vec<u32>,
    pub(crate) inv_walk_stamp: u32,
    /// 元素引用槽位；绑定目标与 owner 归属保存在这里。
    pub(crate) element_refs: Vec<element_ref::ElementRefCell>,
    /// 已释放的引用槽位；复用时递增代际。
    pub(crate) free_element_refs: Vec<u32>,
    /// 本 turn 处理器排队的引用能力命令；在 turn 收尾按 FIFO 结算。
    pub(crate) pending_capabilities: VecDeque<element_ref::CapabilityCommand>,
    /// 正在结算引用能力命令；嵌套 turn 不再递归处理队列。
    pub(crate) capability_drain_active: bool,
    /// 本次最外层 turn 已结算的能力命令数；用于有界结算。
    pub(crate) settlement_capabilities: u32,
    /// 宿主尚未取走的滚动请求，按树保存；同一目标只保留一次。
    pub(crate) pending_scroll_requests:
        BTreeMap<TreeSlot, Vec<(NodeId, crate::element_ref::ScrollRequestKind)>>,
    /// 宿主/场景同步回运行时的最新元素布局与滚动几何；元素卸载时清理。
    pub(crate) element_geometries: BTreeMap<NodeId, crate::element_ref::ElementGeometry>,
    /// `<Show>` / `<For>` 卸载节点后暂存的 `on:exitfinished` 处理器；等待渲染器退场幽灵
    /// 动画完成时经 `dispatch_overlay_motion` 交付（有界 FIFO，防止无动画卸载泄漏）。
    pub(crate) pending_exit_finished: VecDeque<(NodeId, PendingExitFinished)>,
    /// 每棵树按已提交 revision 缓存的模态作用域根；焦点遍历、inert 与
    /// 作用域同步读同一份结果。
    modal_cache: RefCell<BTreeMap<TreeSlot, ModalRootCache>>,
    /// 登记了锚点事实的元素，按树保存；关系目标与去重游标属于这里的条目。
    ///
    /// 只有挂载成功才登记，元素卸载或 owner 释放时移除；宿主读到的订阅
    /// 描述不会包含已经卸载的根。
    pub(crate) anchor_receivers: BTreeMap<TreeSlot, Vec<AnchorReceiver>>,
    /// 登记了窗口隐藏/最终关闭事实的元素槽位，按树保存。
    ///
    /// 槽位只在所属元素存活期间有效；卸载时从所有树移除，槽位复用不会让
    /// 旧订阅命中新元素。
    pub(crate) window_receivers: BTreeMap<TreeSlot, Vec<NodeRef>>,
    /// headless 根树的挂载代际；根树重新挂载时推进，旧事实不命中新根。
    pub(crate) root_generation: u64,
    /// 关系修订分配器；建立、解绑或改向关系时递增且不复用。
    pub(crate) next_relation_revision: u64,
    /// 受控打开来源的提交观察登记，按树保存；由独立观察 turn 交付。
    pub(crate) observations: BTreeMap<TreeSlot, Vec<OpenObservationEntry>>,
    /// 观察登记标识分配器；注销后旧句柄不命中新登记。
    pub(crate) next_observation: u64,
    /// 关闭决定已生效、正在交付最终关闭事实的窗口键。
    ///
    /// 终止阶段拒绝新的直接 show/hide/close 重入，也不创建任务或恢复焦点；
    /// 通知完成后窗口才释放。
    pub(crate) terminating_windows: BTreeSet<&'static str>,
    /// 统一指针状态：hover 路径、捕获、按压序列与 click 合成设置。
    pub(crate) pointer: pointer::PointerState,
    /// memo 依赖条目；槽位只保存 24-bit 列表句柄，条目在这里连续存放。
    pub(crate) memo_deps: crate::runtime::memo_deps::MemoDepsArena,
    /// 毒化 memo 的 compute panic 诊断；槽位只保留 poison 标志。
    ///
    /// 诊断是冷路径，槽位内联 `PanicInfo`（24 B）会破坏 48 B 预算。
    pub(crate) memo_panics: BTreeMap<u32, PanicInfo>,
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
    /// 每个窗口当前待宿主取走的节点级上下文菜单请求。
    ///
    /// 请求按窗口键保存，不随 turn 结束清空：宿主在 turn 与窗口请求结算
    /// 之后用 `take_context_menu_request` 取走；窗口隐藏或关闭时丢弃。
    pending_context_menus: BTreeMap<&'static str, context_menu::PendingContextMenu>,
    /// 按父窗口键索引的待决关闭 epoch；存在即表示父窗口输入被挂起。
    close_epochs: BTreeMap<&'static str, CloseEpoch>,
    /// UI 处理期排队的 Allow/Deny 回复，在事件/交付结算后执行。
    close_replies: Vec<CloseReplyRequest>,
    next_close_epoch: u64,
    /// 窗口打开/关闭/隐藏/显示时递增；原生宿主据此跳过无变化的扫描。
    window_revision: u64,
    /// 已构建的 presentation snapshot 次数；宿主与基准用它验证滚动不重建快照。
    presentation_builds: Cell<u64>,
    /// 路径复制新分配的元素与文本节点数；完整根记全部节点。
    pub(crate) snapshot_nodes_copied: Cell<u64>,
    /// 以共享引用挂接、未复制的子树根数；趋势与 soak 观察，不是上限。
    pub(crate) snapshot_subtrees_reused: Cell<u64>,
    /// 每树待反映到快照的已提交变化与构建基线。
    ///
    /// 树在刷新期间被临时取出，因此与 `dirty_trees` 一样保存在树外；节点
    /// 自身的缓存保存在节点槽位里，跨 `take_tree` 仍然有效。
    pub(crate) snapshot_track: RefCell<snapshot::SnapshotTrack>,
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
    /// 调度修订号变化时通知宿主重新核对唯一截止唤醒。
    ///
    /// 回调在 State 借用内调用，必须线程安全且不能访问本 runtime；生产宿主
    /// 只投递一条私有消息。它与 worker 结果唤醒分开，不消费就绪合并标志。
    pub(crate) schedule_wake_callback: Arc<RwLock<Option<WakeCallback>>>,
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

/// 一个已打开的焦点作用域。
///
/// `saved_focus` 是打开前的焦点身份；作用域关闭时只在它仍是同一棵树里
/// 的当前元素时恢复，失效时记录显式诊断而不是回退到相邻节点。
#[derive(Clone)]
struct FocusScopeEntry {
    root: NodeId,
    saved_focus: Option<NodeId>,
}

/// 模态作用域模式：`Full` 同时锁焦点与指针，`TrapFocus` 只锁焦点，`Pointer` 只锁指针。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ModalMode {
    Full,
    TrapFocus,
    Pointer,
}

/// 一棵树按 revision 缓存的模态作用域根；`roots` 按前序排列，最后一个是
/// topmost。缓存同时供焦点遍历与 inert 判定使用。
struct ModalRootCache {
    revision: u64,
    roots: Vec<(usize, NodeId, ModalMode)>,
}

/// 旧焦点离开可见集合后的一次结算：旧目标（可选 blur）与接任目标。
struct FocusSettlement {
    /// 结算前的焦点槽位；作用域打开前没有焦点时为 `None`。
    old: Option<usize>,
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

/// 当前焦点窗口中一个已挂载 `For` 行的公开身份。
///
/// `Runtime::for_items` 按呈现顺序返回这些条目；行被窗口化 `For` 卸载后
/// 不再出现。它描述已提交挂载树，不是模型查询结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemInfo {
    /// 行数据来源 Store。
    pub store: StoreId,
    /// 行身份；业务键用应用自己的 Store 按它解析。
    pub row: RowId,
    /// 这一行本次挂载的实例编号；行离开再重新进入挂载窗口会得到新编号，
    /// 可用于区分同一行身份前后两次挂载。
    pub instance: u64,
    /// 行 owner 的 arena 槽位；随行卸载释放。
    pub owner: u32,
}

/// 当前焦点目标的公开身份；`label` 为空表示只有遍历顺序和标签名可用。
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FocusInfo {
    /// 焦点元素的 tag，例如 `text-input`。
    pub tag: &'static str,
    /// 焦点元素的可访问标签；没有标签时为 `None`，此时只能按 tag 与遍历
    /// 顺序识别。
    pub label: Option<String>,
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

/// 已提交挂载树中的一个节点位置。
///
/// payload 下标指向 runtime 的 arena，只在所属挂载树存活期间有效。
pub enum MountedNode {
    /// 文本节点；payload 是文本数据槽位。
    Text(u32),
    /// 元素节点；payload 是元素槽位。
    Element(usize),
    /// 组件节点；payload 是组件槽位。
    Component(usize),
    /// `Show` 节点；payload 是 Show 数据槽位。
    Show(u32),
    /// `For` 节点；payload 是 For 数据槽位。
    For(u32),
}

/// 一个已挂载元素：稳定 Node ID 与其已提交子节点。
pub struct MountedElement {
    id: NodeId,
    children: Vec<MountedNode>,
    /// 绑定到此元素的引用槽位与代际；卸载时据此逐个移除自己的绑定。
    element_refs: Vec<(u32, u32)>,
    /// 属性里存在引用关系目标；快照构建因此不使用干净子树复用，关系目标
    /// 变化才能在引用元素不是祖先时进入语义。
    ref_relations: bool,
    /// 组件经引用能力设置的动态 active descendant；优先于静态关系属性。
    /// 目标卸载后不再发布，但不回退到相邻元素。
    active_descendant: Option<NodeId>,
    /// 动态能力是否接管过 active descendant；清除后同键静态关系也被遮蔽。
    active_descendant_dynamic: bool,
}

/// 一个已挂载属性：属性名、词汇登记键与其绑定槽。
///
/// 已提交值只保存在绑定槽里；这里保存来源引用，值阶段按槽位求值。
/// `key` 来自视图计划的类型化身份，快照构建用它区分数据属性与语义属性：
/// 数据属性按 `name` 进入快照属性列表，语义属性只投影进
/// `SnapshotSemantics`。语义属性的 `name` 是词汇登记的 canonical 名称。
pub struct MountedAttr {
    name: &'static str,
    key: Option<AttrKey>,
    /// 属性值的绑定槽；引用关系目标没有绑定槽。
    binding: Option<BindingRef>,
    /// 关系属性引用的一个或多个元素；快照构建时按顺序解析为已提交节点身份。
    relation_refs: Vec<zenui_view::ElementRefId>,
}

/// 已提交属性值的比较用投影；值本身只在 `BindingSlot.current`。
#[derive(Clone, PartialEq, Eq)]
enum AttrCurrent {
    Text(String),
    OptText(Option<String>),
    Bool(bool),
    Role(Role),
}

/// 一个属性绑定的求值计划；已提交值只用于比较，写回仍以槽位为唯一权威。
struct AttrPlan {
    name: &'static str,
    binding: BindingRef,
    source: ReadSlot,
    value_type: BindingType,
    committed: Option<AttrCurrent>,
}

pub(crate) enum LocalState {
    None,
    /// Box 让每个元素槽位保持小尺寸，只有文本输入承担编辑器状态的分配。
    TextInput(Box<TextEditing>),
    Checkbox {
        checked: bool,
    },
}

/// 一个已挂载文本输入的本地编辑状态。
///
/// `value` 是编辑器当前文本：本地编辑先写这里，模型结算或外部替换再更新它。
/// 渲染与辅助功能读取的是这个值，因此模型滞后时不会把刚输入的文字回滚。
pub(crate) struct TextEditing {
    value: String,
    caret: usize,
    /// 选择的活动端（焦点）；`caret` 与它相同表示折叠。
    anchor: usize,
    selection: Option<(usize, usize)>,
    composition: Option<Composition>,
    /// 这个输入自己的撤销/重做历史；随元素卸载释放。
    history: TextHistory,
    lineage: EditLineage,
    /// 已提交属性投影出的编辑配置；值阶段每次刷新后更新。
    config: crate::text_edit::EditorConfig,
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

/// 一次已派发、尚未被模型结算的本地编辑。
struct DispatchedEdit {
    revision: u64,
    /// 派发值的摘要。保留摘要而不是整段文本，让证据窗口覆盖更多编辑；
    /// 模型值是普通 `String`，识别晚到结算只需要相等性。
    digest: u64,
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

#[derive(Clone, PartialEq, Eq, Debug)]
struct TextEntry {
    before: TextSnapshot,
    after: TextSnapshot,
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum HistoryDirection {
    Undo,
    Redo,
}

enum LocalUpdate {
    Input(String),
    Change(bool),
}

/// 已卸载元素暂存的 `on:exitfinished` 回调载荷。
pub(crate) struct PendingExitFinished {
    pub(crate) tree: TreeSlot,
    pub(crate) event: Event,
}

/// 一个已挂载组件：拥有其资源的 owner 与已提交子节点。
///
/// 组件自己的 owner 随组件卸载释放；子树中的 `Show`/`For` 各有独立 owner。
pub struct MountedComponent {
    owner: u32,
    node: NodeRef,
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

/// 一个已提交的 `Show` 分支：取的是 then 还是 fallback，及其子节点。
///
/// 分支 owner 随分支切换或卸载释放；`which` 为真表示 then 分支。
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
    /// 窗口化 `For` 直接行根声明兄弟关系选择器时只报告一次。
    sibling_relation_warned: bool,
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

/// 一个已挂载的 `For` 行：行 owner、投影下标、挂载实例与子节点。
///
/// 行离开挂载窗口时 owner 释放；同一 `RowId` 重新进入窗口会得到新的
/// instance 与新的本地状态。
pub struct MountedItem {
    owner: u32,
    /// 已提交投影中的下标；焦点 grace 在投影未变时 O(1) 取用。
    row_index: usize,
    instance: u64,
    children: Vec<MountedNode>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EventKind {
    Click,
    ClickCapture,
    ClickBubble,
    DblClick,
    ContextMenu,
    ContextMenuCapture,
    ContextMenuBubble,
    Input,
    Change,
    Submit,
    Reset,
    KeyDown,
    KeyDownCapture,
    KeyDownBubble,
    KeyUp,
    KeyUpCapture,
    KeyUpBubble,
    Focus,
    Blur,
    FocusIn,
    FocusOut,
    CompositionStart,
    CompositionUpdate,
    CompositionEnd,
    CompositionCancel,
    BeforeInput,
    Copy,
    Paste,
    Cut,
    SelectionChange,
    Scroll,
    ScrollEnd,
    Resize,
    PointerDown,
    PointerDownCapture,
    PointerDownBubble,
    PointerMove,
    PointerMoveCapture,
    PointerMoveBubble,
    PointerUp,
    PointerUpCapture,
    PointerUpBubble,
    PointerCancel,
    PointerCancelCapture,
    PointerCancelBubble,
    PointerEnter,
    PointerLeave,
    LostPointerCapture,
    GestureTap,
    GestureLongPress,
    GesturePanStart,
    GesturePanMove,
    GesturePanEnd,
    GesturePanCancel,
    GesturePinchStart,
    GesturePinchMove,
    GesturePinchEnd,
    GesturePinchCancel,
    Wheel,
    WheelCapture,
    WheelBubble,
    AnchorVisibility,
    AnchorLost,
    WindowHidden,
    EnterFinished,
    ExitFinished,
    WindowClosed,
}

enum FindTarget {
    Label(String),
    Text(String),
}

struct OwnerGuard {
    previous: Option<u32>,
}

/// 进入一个阶段并在退出（包括 unwind）时恢复之前的阶段。
struct PhaseGuard {
    previous: Phase,
}

impl PhaseGuard {
    pub(super) fn enter(phase: Phase) -> Self {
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

/// 命令 handler 的关闭来源作用域；退出（包括 unwind）时恢复进入前的来源。
///
/// 正常路径在收尾 drain 之前显式 [`CloseSourceGuard::restore`]：排队的
/// Intent 在独立 turn 里运行，不能继承命令 handler 的关闭来源。`Drop`
/// 只兜住 unwind；显式恢复之后它不再覆盖收尾期间设置的来源。
struct CloseSourceGuard {
    previous: Option<CloseSource>,
    restored: bool,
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

/// 挂载/刷新期间指定元素归属的树；Drop 恢复调用前的上下文。
struct TreeContextGuard {
    previous: Option<TreeSlot>,
}

/// 刷新期间临时借出一棵树；无论正常返回还是 unwind 都把树放回。
struct TreeRefreshGuard {
    key: TreeSlot,
    tree: Option<MountedTree>,
    previous_phase: Phase,
    previous_tree: Option<TreeSlot>,
}

/// 求值元素属性期间临时借出 attrs；unwind 时原样放回。
struct ElementScratchGuard {
    id: usize,
    aux: AuxHandles,
    attrs: Option<Vec<MountedAttr>>,
}

/// 刷新期间临时借出 Show payload；返回或 unwind 时放回同一个槽位。
struct ShowPayloadGuard {
    payload: u32,
    data: Option<ShowData>,
}

/// 刷新期间临时借出 For payload；返回或 unwind 时放回同一个槽位。
struct ForPayloadGuard {
    payload: u32,
    data: Option<ForData>,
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
    /// 未释放 Signal/Memo 的槽头、值估算与依赖列表区间容量。
    ///
    /// 值的堆字节是诊断估算：`String` 按容量、其他类型按 inline 大小；
    /// 共享 `RowSet` 缓冲只计入 [`MemoryReport::rowset_bytes`]。memo 依赖
    /// 条目在独立 arena 中，按各 live 列表的区间容量归集。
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
/// 这是一个公开的字段集合：新增字段（例如
/// [`StorageReport::pending_row_purges`]）对按字段穷举构造或解构
/// `StorageReport` 的下游代码是源码级破坏；使用结构体更新语法
/// （`..Default::default()`）或按字段读取的代码不受影响。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StorageReport {
    /// 统一节点 arena 的槽位存储长度（含已释放但未回收的槽位）。
    pub node_slots: usize,
    /// 元素 payload 向量长度；卸载后保留 tombstone 的槽位也计入。
    pub element_payloads: usize,
    /// 文本节点 payload 池的存储长度。
    pub text_payloads: usize,
    /// `Show` payload 池的存储长度。
    pub show_payloads: usize,
    /// `For` payload 池的存储长度。
    pub for_payloads: usize,
    /// 属性、样式、事件、编辑状态等辅助 arena 的槽位总数。
    pub aux_slots: usize,
    /// 各棵树绑定槽表的存储长度总和。
    pub binding_slots: usize,
    /// Signal 槽数组长度（含 free 槽位）。
    pub signal_slots: usize,
    /// Memo 槽数组长度（含 free 槽位）。
    pub memo_slots: usize,
    /// free list 中可复用的 Signal/Memo 槽位；与 storage 长度一起说明回收率。
    pub free_signal_slots: usize,
    /// free list 中可复用的 Memo 槽位。
    pub free_memo_slots: usize,
    /// owner 记录数；普通元素不单独创建 owner，只有组件/Show/For/窗口/应用。
    pub owner_records: usize,
    /// 已挂载 memo 的依赖条目总数。
    pub memo_deps_live: usize,
    /// memo 依赖 arena 的条目存储长度；含已归还但尚未复用的区间。
    ///
    /// soak 用它确认存储不按重算/churn 历史增长：同容量的列表复用同一
    /// 区间，只有长度不同的列表会追加一次性区间。
    pub memo_deps_storage: usize,
    /// memo 槽数组容量对应的字节数（48 B/槽）。
    pub memo_storage_bytes: usize,
    /// memo 依赖 arena 条目容量对应的字节数。
    pub memo_deps_storage_bytes: usize,
    /// 响应式依赖表中被依赖来源的条目数。
    pub dep_entries: usize,
    /// memo 之间的依赖边（`State::reverse`）。
    pub consumer_edges: usize,
    /// 绑定/结构触发消费者边与节点数；来源写入只沿这些边标脏。
    pub binding_consumer_edges: usize,
    /// 登记了绑定/结构消费者的节点数。
    pub binding_consumer_nodes: usize,
    /// 字段写入尝试与失效代数条目；删除行后必须释放。
    pub field_write_entries: usize,
    /// 值失效代数表的条目数；删除行与其字段后应回落。
    pub write_epoch_entries: usize,
    /// 等待值阶段结束后清理的删除行；没有已提交界面时在 turn 收尾结算。
    pub pending_row_purges: usize,
    /// 三个过滤各自缓存的旧 `RowSet` 投影数；0 到 3。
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

/// 快照渲染的一个属性值：文本、布尔或类型化角色。
#[derive(Clone, Copy)]
enum RenderedValue<'a> {
    Text(&'a str),
    Bool(bool),
    Role(Role),
}

#[cfg(test)]
mod tests;
