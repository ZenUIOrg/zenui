//! 窗口级上下文菜单的宿主实现。
//!
//! 运行时只声明菜单；宿主在 `WM_CONTEXTMENU` 中把请求交给 presenter。presenter
//! 在任何 `&mut Host` 借用之外打开菜单，因此菜单的模态消息循环仍可交付 worker
//! 唤醒并重入宿主。返回的命令 id 由宿主重新验证窗口状态后再派发一次。展示
//! 契约由 `zenui-host` 定义，这里的原生实现内部使用 `HWND`，在调用边界与
//! `HostWindowId` 互转。

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    PostMessageW, SetForegroundWindow, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx, WM_NULL,
};
use zenui_host::ProviderError;

use crate::host_id::to_hwnd;
use crate::menus::NativeMenu;

// 展示契约由 `zenui-host` 定义；这里保留同名 re-export，既有
// `zenui_windows::ContextMenuPresenter` 与 `ContextMenuRequest` 路径保持有效。
pub use zenui_host::{ContextMenuPresenter, ContextMenuRequest};

/// 可见宿主使用 `TrackPopupMenuEx(TPM_RETURNCMD)`；它不发送第二次 `WM_COMMAND`。
pub(crate) struct NativeContextMenuPresenter;

impl ContextMenuPresenter for NativeContextMenuPresenter {
    fn show(&mut self, request: ContextMenuRequest) -> Result<Option<&'static str>, ProviderError> {
        let menu = NativeMenu::build_popup(request.menu()).map_err(|error| {
            ProviderError::new(format!("context menu creation failed: {error}"))
        })?;
        let (x, y) = request.point();
        let owner = to_hwnd(request.anchor());
        // 安全：owner 由宿主持有；菜单句柄由局部 NativeMenu 持有到调用结束。
        unsafe {
            let _ = SetForegroundWindow(owner);
            let command = TrackPopupMenuEx(
                menu.handle(),
                (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
                x,
                y,
                owner,
                None,
            );
            // 菜单关闭后投递空消息，让系统完成前台与捕获清理。
            let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
            if command.0 == 0 {
                return Ok(None);
            }
            let id = (command.0 as u32 & 0xFFFF) as u16;
            Ok(menu.command(id).map(|command| command.id()))
        }
    }
}
