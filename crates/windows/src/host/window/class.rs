//! 窗口类注册与原生窗口创建。
//!
//! 类名、光标与 `WNDCLASSEXW` 只注册一次；[`NativeWindow`] 拥有 HWND，并在
//! 析构时销毁它。初始尺寸按窗口 DPI 换算，菜单栏计入非客户区。

use super::*;

use super::proc::wndproc;

use crate::host::menu_tray::menus::NativeMenu;

impl NativeWindow {
    pub(super) fn new(
        spec: WindowSpec,
        hinstance: HINSTANCE,
        mut menu: Option<NativeMenu>,
    ) -> Result<(Self, Option<NativeMenu>), HostError> {
        let title: HSTRING = spec.title().into();
        let style = WS_OVERLAPPEDWINDOW;
        let (width, height) = spec.size();
        // 目录尺寸是逻辑像素；按系统 DPI 换算成初始物理客户区。
        // 安全：进程 DPI awareness 已在 Host::open 设置。
        let dpi = unsafe { GetDpiForSystem() };
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: (width as f32 * scale) as i32,
            bottom: (height as f32 * scale) as i32,
        };
        // 安全：rect 与 style 来自本地值；菜单栏计入非客户区。
        unsafe {
            AdjustWindowRectExForDpi(
                &mut rect,
                style,
                menu.is_some(),
                WINDOW_EX_STYLE::default(),
                dpi.max(96),
            )
        }
        .map_err(|error| HostError::Window(error.to_string()))?;
        // 安全：类名已在 register_class 注册；标题、菜单与实例句柄在调用期间有效。
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("ZenUIHostWindow"),
                &title,
                style,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                rect.right - rect.left,
                rect.bottom - rect.top,
                None,
                menu.as_ref().map(NativeMenu::handle),
                Some(hinstance),
                None,
            )
        }
        .map_err(|error| HostError::Window(error.to_string()))?;
        // 窗口创建成功后菜单归 Win32 所有；创建失败时菜单仍由局部值注销。
        if let Some(menu) = menu.as_mut() {
            menu.assigned_to_window();
        }
        Ok((Self { hwnd, shown: false }, menu))
    }
}

impl Drop for NativeWindow {
    fn drop(&mut self) {
        // 安全：HWND 由本结构独占；重复销毁只返回错误。
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

pub(super) fn module_handle() -> Result<HINSTANCE, HostError> {
    // 安全：请求当前进程的可执行模块句柄。
    unsafe { GetModuleHandleW(None) }
        .map(|module| HINSTANCE(module.0))
        .map_err(|error| HostError::Window(error.to_string()))
}

pub(super) fn register_class(hinstance: HINSTANCE) -> Result<(), HostError> {
    // 安全：加载系统光标；失败时退回默认光标。
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        // CS_DBLCLKS 让系统把同一位置的第二次按下送成 WM_LBUTTONDBLCLK；
        // 缺少它时双击只会得到两条 WM_LBUTTONDOWN，click_count 永远是 1。
        style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
        lpfnWndProc: Some(wndproc),
        hInstance: hinstance,
        hCursor: cursor,
        lpszClassName: w!("ZenUIHostWindow"),
        ..Default::default()
    };
    // 安全：class 在调用期间有效。
    let atom = unsafe { RegisterClassExW(&class) };
    if atom == 0 {
        let error = unsafe { GetLastError() };
        if error != ERROR_CLASS_ALREADY_EXISTS {
            return Err(HostError::Window(format!(
                "RegisterClassExW failed: {error:?}"
            )));
        }
    }
    Ok(())
}
