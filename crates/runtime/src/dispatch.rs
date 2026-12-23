//! 按 Node ID 派发命令的公开错误类型。

use std::fmt;

use zenui_core::PanicInfo;

use zenui_presentation::NodeId;
use zenui_view::MountError;

/// 一次按 Node ID 派发所执行的操作。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NodeOperation {
    /// 派发一次 click；路由派发按 closest-wins 解析目标，直接原语只运行
    /// 该元素自己的 handler。
    Click,
    /// 向节点派发一次 contextmenu；路由时按 closest-wins 解析处理器。
    ContextMenu,
    /// 向节点派发一次 keydown。
    KeyDown,
    /// 派发复选框 change；本地值只在 handler 未失败、未消费事件且未阻止
    /// 默认时应用。
    Change,
    /// 派发表单 submit。
    Submit,
    /// 派发表单 reset。
    Reset,
    /// 向节点派发一次 keyup。
    KeyUp,
    /// 向节点派发一次可取消的 beforeinput。
    BeforeInput,
    /// 向节点派发一次剪贴板事件（copy/cut/paste）。
    Clipboard,
    /// 向节点派发一次选区变化事件。
    SelectionChange,
    /// 向节点派发一次滚动事件（scroll/scrollend）。
    Scroll,
    /// 向节点派发一次尺寸变化事件。
    Resize,
    /// 把焦点移到一个可聚焦元素。
    Focus,
    /// 向当前焦点元素派发 blur 并清除焦点。
    Blur,
    /// 开始一次 IME 组合；输入必须是可编辑文本输入且尚未在组合中。
    CompositionStart,
    /// 更新组合中的 preedit；没有进行中的组合时拒绝。
    CompositionUpdate,
    /// 提交组合：preedit 进入已提交文本并触发一次 input。
    CompositionCommit,
    /// 取消组合：恢复组合开始时的文本与选择。
    CompositionCancel,
    /// 在 caret 处插入文本；通常由宿主输入路径产生。
    InsertText,
    /// 整体替换文本输入的已提交值。
    SetValue,
    /// 删除 caret 前一个字符（或选区）。
    Backspace,
    /// 删除 caret 后一个字符（或选区）。
    DeleteForward,
    /// 把 caret 移到给定字符偏移。
    SetCaret,
    /// 设置带 anchor 的选区。
    SetSelection,
    /// 选中全部文本。
    SelectAll,
    /// 恢复该输入最近一次已提交编辑；空栈是静默无操作。
    Undo,
    /// 重新应用该输入最近一次被撤销的编辑；空栈是静默无操作。
    Redo,
    /// 把当前指针按下序列捕获到该元素；只在指针事件派发中允许。
    CapturePointer,
    /// 释放该元素持有的指针捕获；没有捕获时是静默无操作。
    ReleasePointer,
    /// 设置或清除控件的动态 active descendant。
    SetActiveDescendant,
}

impl NodeOperation {
    /// 用于错误文本的稳定操作名。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Click => "click",
            Self::ContextMenu => "context menu",
            Self::KeyDown => "keydown",
            Self::Change => "change",
            Self::Submit => "submit",
            Self::Reset => "reset",
            Self::KeyUp => "keyup",
            Self::BeforeInput => "beforeinput",
            Self::Clipboard => "clipboard",
            Self::SelectionChange => "selectionchange",
            Self::Scroll => "scroll",
            Self::Resize => "resize",
            Self::Focus => "focus",
            Self::Blur => "blur",
            Self::CompositionStart => "composition start",
            Self::CompositionUpdate => "composition update",
            Self::CompositionCommit => "composition commit",
            Self::CompositionCancel => "composition cancel",
            Self::InsertText => "insert text",
            Self::SetValue => "set value",
            Self::Backspace => "backspace",
            Self::DeleteForward => "delete forward",
            Self::SetCaret => "set caret",
            Self::SetSelection => "set selection",
            Self::SelectAll => "select all",
            Self::Undo => "undo",
            Self::Redo => "redo",
            Self::CapturePointer => "capture pointer",
            Self::ReleasePointer => "release pointer",
            Self::SetActiveDescendant => "set active descendant",
        }
    }
}

/// 按 Node ID 派发失败的原因。
///
/// 派发只使用给出的身份：不会回退到 label、内部下标或相邻元素。
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum DispatchError {
    /// 本 Runtime 从未分配过该 Node ID。
    UnknownNode(NodeId),
    /// 该 Node ID 曾被分配，但对应元素已不在已提交界面中。
    StaleNode(NodeId),
    /// 元素仍挂在隐藏窗口里，不能接收输入。
    Hidden(NodeId),
    /// 元素所属窗口正在等待关闭确认，输入已挂起。
    Suspended(NodeId),
    /// 元素位于当前 topmost 模态作用域之外；背景子树对焦点、指针、
    /// 键盘与 UIA 动作都不接受目标级操作。
    Inert(NodeId),
    /// 元素仍然存在，但不接受该操作：缺少事件 handler、不是文本输入或不可聚焦。
    WrongKind {
        /// 被派发的节点。
        node: NodeId,
        /// 被拒绝的操作。
        operation: NodeOperation,
    },
    /// 操作与控件本地状态冲突，例如组合中的输入或尚未开始的组合。
    Rejected {
        /// 被派发的节点。
        node: NodeId,
        /// 被拒绝的操作。
        operation: NodeOperation,
        /// 稳定的、面向开发者的拒绝原因。
        reason: &'static str,
    },
    /// handler 或随后的界面刷新失败。
    Command(MountError),
    /// handler panic 已被 contain；事件槽与 phase 已恢复，可以继续派发。
    Panic(PanicInfo),
    /// 窗口/activation 目标已关闭或被新一代替换。
    TargetClosed,
    /// 直接原语在 Event/Delivery/Binding/Memo 内被重入调用。
    Reentrant,
    /// 本 turn 的处理器预算已耗尽；已执行的写入保留。
    BudgetExceeded(crate::runtime::TurnBudget),
}

impl fmt::Display for DispatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownNode(node) => write!(f, "unknown node {node:?}"),
            Self::StaleNode(node) => write!(f, "stale node {node:?}"),
            Self::Hidden(node) => write!(f, "node {node:?} belongs to a hidden window"),
            Self::Suspended(node) => {
                write!(
                    f,
                    "node {node:?} belongs to a window awaiting close confirmation"
                )
            }
            Self::Inert(node) => {
                write!(f, "node {node:?} is inert behind a modal focus scope")
            }
            Self::WrongKind { node, operation } => {
                write!(f, "node {node:?} does not accept {}", operation.as_str())
            }
            Self::Rejected {
                node,
                operation,
                reason,
            } => write!(f, "node {node:?} rejected {}: {reason}", operation.as_str()),
            Self::Command(error) => write!(f, "{error}"),
            Self::Panic(panic) => write!(f, "{panic}"),
            Self::TargetClosed => f.write_str("target is closed"),
            Self::Reentrant => f.write_str("a direct primitive cannot run inside an active turn"),
            Self::BudgetExceeded(budget) => write!(
                f,
                "the turn budget was exceeded (handlers {}, window requests {}, structure rounds {})",
                budget.handlers, budget.window_requests, budget.structure_rounds
            ),
        }
    }
}

impl std::error::Error for DispatchError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Command(error) => Some(error),
            Self::Panic(panic) => Some(panic),
            _ => None,
        }
    }
}
