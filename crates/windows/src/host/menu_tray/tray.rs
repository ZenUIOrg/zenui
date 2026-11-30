//! 托盘图标的宿主实现。
//!
//! 宿主拥有托盘 HWND、共享系统图标与声明；presenter 执行 `Shell_NotifyIconW`
//! 和弹出菜单。隐藏模式不安装原生 presenter，测试用 fake 记录 add/update/
//! remove 与菜单选择，CI 不会触碰真实通知区域。展示契约由 `zenui-host`
//! 定义，这里的原生实现内部使用 `HWND`/`HICON`，在调用边界与
//! `HostWindowId`/`TrayIcon` 互转。

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
    NOTIFY_ICON_MESSAGE, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    HICON, PostMessageW, SetForegroundWindow, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx,
    WM_NULL,
};
use zenui_host::ProviderError;

use super::menus::NativeMenu;
use crate::host_id::to_hwnd;

// 能力契约由 `zenui-host` 定义；这里保留同名 re-export，既有
// `zenui_windows::TrayPresenter` 等路径保持有效。
pub use zenui_host::{TrayIconRequest, TrayMenuRequest, TrayPresenter, TrayTooltipRequest};

/// 托盘图标在通知区域的稳定 id。
const TRAY_ID: u32 = 1;

/// 可见宿主使用 `Shell_NotifyIconW` 与 `TrackPopupMenuEx(TPM_RETURNCMD)`。
pub(crate) struct NativeTrayPresenter;

impl NativeTrayPresenter {
    fn data(hwnd: HWND) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ID,
            ..Default::default()
        }
    }

    fn notify(message: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> Result<(), ProviderError> {
        // 安全：data 在调用期间有效。
        let result = unsafe { Shell_NotifyIconW(message, data) };
        result
            .as_bool()
            .then_some(())
            .ok_or_else(|| ProviderError::new("Shell_NotifyIconW failed"))
    }
}

impl TrayPresenter for NativeTrayPresenter {
    fn add(&mut self, request: TrayIconRequest) -> Result<(), ProviderError> {
        let hwnd = to_hwnd(request.anchor());
        let icon = request
            .icon()
            .downcast_ref::<HICON>()
            .copied()
            .ok_or_else(|| ProviderError::new("the tray icon payload is not an HICON"))?;
        let mut data = Self::data(hwnd);
        data.uFlags = NIF_MESSAGE | NIF_ICON;
        data.uCallbackMessage = request.callback_message();
        data.hIcon = icon;
        Self::notify(NIM_ADD, &data)?;
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        if let Err(error) = Self::notify(NIM_SETVERSION, &data) {
            // 版本协商失败时撤回已经添加的图标；宿主不会把这次添加记为成功。
            let _ = Self::notify(NIM_DELETE, &Self::data(hwnd));
            return Err(error);
        }
        Ok(())
    }

    fn update(&mut self, request: TrayTooltipRequest<'_>) -> Result<(), ProviderError> {
        let mut data = Self::data(to_hwnd(request.anchor()));
        // 版本 4 下工具提示由系统绘制，需要显式声明标准 tooltip。
        data.uFlags = NIF_TIP | NIF_SHOWTIP;
        let units = request
            .tooltip()
            .encode_utf16()
            .take(data.szTip.len() - 1)
            .collect::<Vec<_>>();
        data.szTip[..units.len()].copy_from_slice(&units);
        Self::notify(NIM_MODIFY, &data)
    }

    fn remove(&mut self, anchor: zenui_host::HostWindowId) -> Result<(), ProviderError> {
        let data = Self::data(to_hwnd(anchor));
        Self::notify(NIM_DELETE, &data)
    }

    fn show_menu(
        &mut self,
        request: TrayMenuRequest<'_>,
    ) -> Result<Option<&'static str>, ProviderError> {
        let menu = NativeMenu::build_popup(request.menu())
            .map_err(|error| ProviderError::new(format!("tray menu creation failed: {error}")))?;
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
