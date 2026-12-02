//! 平台中立的宿主能力契约（Tier 2）。
//!
//! 这里定义宿主平台必须提供的能力边界：剪贴板、文件对话框、托盘、窗口级
//! 上下文菜单与系统偏好。契约只使用宿主中立的数据：原生窗口以
//! [`HostWindowId`] 标识，托盘图标以 [`TrayIcon`] 承载不透明平台负载，
//! presenter 失败以 [`ProviderError`] 上报。本 crate 不含 Win32 类型、不调用
//! 操作系统，也不依赖 renderer；原生实现与句柄转换由具体宿主 crate 承担。
//! 正常依赖只有 `zenui-runtime`，使用它的公开宿主数据，不依赖 facade。
//!
//! 注入 seam 保持开放：嵌入方与测试可以直接实现这些 trait，不需要原生窗口。
//! 窗口、菜单与文件对话框的数据类型来自 `zenui-runtime`；运行时语义仍归
//! runtime，本 crate 只传递请求与结果。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod clipboard;
mod context_menu;
mod dialog;
mod error;
mod icon;
mod preferences;
mod tray;
mod window;

pub use clipboard::{ClipboardError, ClipboardProvider, multiline_text, single_line_text};
pub use context_menu::{ContextMenuPresenter, ContextMenuRequest};
pub use dialog::FileDialogPresenter;
pub use error::ProviderError;
pub use icon::TrayIcon;
pub use preferences::{SystemPreferences, SystemPreferencesProvider};
pub use tray::{TrayIconRequest, TrayMenuRequest, TrayPresenter, TrayTooltipRequest};
pub use window::HostWindowId;

#[cfg(test)]
mod tests;
