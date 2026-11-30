//! 宿主中立窗口身份与原生 `HWND` 的私有转换。
//!
//! 契约层只使用 [`HostWindowId`]；本模块是 `zenui-windows` 内唯一知道两者
//! 对应关系的地方。转换只做数值搬运，不解引用句柄。

use windows::Win32::Foundation::HWND;
use zenui_host::HostWindowId;

/// 把原生窗口句柄包装为契约身份。
pub(crate) fn to_anchor(hwnd: HWND) -> HostWindowId {
    HostWindowId::from_raw(hwnd.0 as usize as u64)
}

/// 还原契约身份对应的原生窗口句柄。
pub(crate) fn to_hwnd(anchor: HostWindowId) -> HWND {
    HWND(anchor.raw() as usize as *mut core::ffi::c_void)
}
