//! 按 Node ID 派发命令的公开错误类型。

use std::fmt;

use zenui_core::PanicInfo;

use zenui_presentation::NodeId;
use zenui_view::MountError;

/// 一次按 Node ID 派发所执行的操作。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NodeOperation {
    Click,
    KeyDown,
    Change,
    Submit,
    Focus,
    Blur,
    CompositionStart,
    CompositionUpdate,
    CompositionCommit,
    CompositionCancel,
    InsertText,
    /// 整体替换文本输入的已提交值。
    SetValue,
    Backspace,
    DeleteForward,
    SetCaret,
    SetSelection,
    SelectAll,
    /// 恢复该输入最近一次已提交编辑；空栈是静默无操作。
    Undo,
    /// 重新应用该输入最近一次被撤销的编辑；空栈是静默无操作。
    Redo,
}

impl NodeOperation {
    /// 用于错误文本的稳定操作名。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Click => "click",
            Self::KeyDown => "keydown",
            Self::Change => "change",
            Self::Submit => "submit",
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
    /// 元素仍然存在，但不接受该操作：缺少事件 handler、不是文本输入或不可聚焦。
    WrongKind {
        node: NodeId,
        operation: NodeOperation,
    },
    /// 操作与控件本地状态冲突，例如组合中的输入或尚未开始的组合。
    Rejected {
        node: NodeId,
        operation: NodeOperation,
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
