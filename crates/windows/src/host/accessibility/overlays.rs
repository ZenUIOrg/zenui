//! 窗口内对话框的 UIA `WindowPattern` provider。
//!
//! 窗口内对话框没有独立 HWND，控制类型保持 `Pane`；`WindowPattern` 报告
//! 已提交的模态/置顶状态与当前可交互性。`Close` 与 `SetVisualState` 没有
//! 已提交的关闭或视觉状态契约：对话框由应用状态关闭，因此显式返回
//! `UIA_E_NOTSUPPORTED`，不伪造成功。
//!
//! 置顶与阻塞按发布树的模态根判定：前序最后的 `modal={true}` 对话框是
//! topmost 作用域；作用域之外的对话框报告 `BlockedByModalWindow`，与运行时
//! 焦点作用域使用同一份已提交语义。

use std::sync::{Arc, Weak};

use windows::Win32::UI::Accessibility::{
    IWindowProvider, IWindowProvider_Impl, WindowInteractionState,
    WindowInteractionState_BlockedByModalWindow, WindowInteractionState_NotResponding,
    WindowInteractionState_ReadyForUserInteraction, WindowVisualState, WindowVisualState_Normal,
};
use windows::core::{BOOL, Result as WinResult, implement};
use zenui_presentation::NodeId;

use super::{
    AccessibilityTree, AccessibleNode, WindowAccessibility, element_not_available, node_enabled,
    not_supported, resolve_node,
};

/// 构造对话框节点的 `WindowPattern` provider。
pub(super) fn window_provider(window: Weak<WindowAccessibility>, node: NodeId) -> IWindowProvider {
    WindowPattern { window, node }.into()
}

#[implement(IWindowProvider)]
struct WindowPattern {
    window: Weak<WindowAccessibility>,
    node: NodeId,
}

impl WindowPattern {
    /// 解析当前发布中的对话框节点；角色在排队期间可能已经改变。
    fn resolve(&self) -> WinResult<(Arc<WindowAccessibility>, Arc<AccessibilityTree>, usize)> {
        let (window, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        if !node.is_dialog() {
            return Err(not_supported());
        }
        Ok((window, tree, index))
    }
}

fn dialog_node(tree: &AccessibilityTree, index: usize) -> WinResult<&AccessibleNode> {
    tree.node_at(index).ok_or_else(element_not_available)
}

impl IWindowProvider_Impl for WindowPattern_Impl {
    #[allow(non_snake_case)]
    fn SetVisualState(&self, _state: WindowVisualState) -> WinResult<()> {
        Err(not_supported())
    }

    fn Close(&self) -> WinResult<()> {
        // 窗口内对话框没有可以派发的关闭命令；应用以自身状态关闭对话框。
        Err(not_supported())
    }

    #[allow(non_snake_case)]
    fn WaitForInputIdle(&self, _milliseconds: i32) -> WinResult<BOOL> {
        let _ = self.resolve()?;
        // provider 调用已经运行在 UI 线程上，窗口正在处理输入。
        Ok(BOOL::from(true))
    }

    #[allow(non_snake_case)]
    fn CanMaximize(&self) -> WinResult<BOOL> {
        let _ = self.resolve()?;
        Ok(BOOL::from(false))
    }

    #[allow(non_snake_case)]
    fn CanMinimize(&self) -> WinResult<BOOL> {
        let _ = self.resolve()?;
        Ok(BOOL::from(false))
    }

    #[allow(non_snake_case)]
    fn IsModal(&self) -> WinResult<BOOL> {
        let (_, tree, index) = self.resolve()?;
        let node = dialog_node(&tree, index)?;
        Ok(BOOL::from(node.modal() == Some(true)))
    }

    #[allow(non_snake_case)]
    fn WindowVisualState(&self) -> WinResult<WindowVisualState> {
        let _ = self.resolve()?;
        Ok(WindowVisualState_Normal)
    }

    #[allow(non_snake_case)]
    fn WindowInteractionState(&self) -> WinResult<WindowInteractionState> {
        let (window, tree, index) = self.resolve()?;
        let node = dialog_node(&tree, index)?;
        if let Some(topmost) = tree.topmost_modal_root()
            && !tree.is_in_subtree(index, topmost)
        {
            return Ok(WindowInteractionState_BlockedByModalWindow);
        }
        if !node_enabled(&window, node) {
            return Ok(WindowInteractionState_NotResponding);
        }
        Ok(WindowInteractionState_ReadyForUserInteraction)
    }

    #[allow(non_snake_case)]
    fn IsTopmost(&self) -> WinResult<BOOL> {
        let (_, tree, index) = self.resolve()?;
        Ok(BOOL::from(tree.topmost_modal_root() == Some(index)))
    }
}
