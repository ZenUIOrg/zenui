//! Win32 宿主（Tier 1）：一个 HWND 对应一个 activation，DX12 surface 呈现
//! `zenui-render` 从 presentation snapshot 生成的场景。
//!
//! 宿主 API 只在 Windows 上提供；其他平台只转发 `zenui-render` 的文本资产类型，
//! 因此根 workspace 的 format、Clippy 与测试不需要 Windows SDK。
//!
//! 本 crate 依赖 `zenui-runtime`、`zenui-render`、`zenui-host` 与
//! `zenui-presentation`，不依赖 `zenui` facade；`zenui-render` 依赖跨平台存在，
//! 用于转发文本资产类型。unsafe 只出现在这个宿主 crate；其余 SDK crate 的
//! 源码保持 unsafe-free。

#![deny(missing_docs)]

// `zenui-macro` 的展开使用 `::zenui::…` 绝对路径；测试构建把 runtime 暴露为
// `zenui`。runtime 的公开面与 facade 是同一份实现，测试不需要 facade 依赖。
#[cfg(all(test, windows))]
extern crate zenui_runtime as zenui;

// 平台能力的模块归属一次固定：后续工单只增加实现，不再改动 crate 结构。
#[cfg(windows)]
pub mod accessibility;
#[cfg(windows)]
pub mod clipboard;
#[cfg(windows)]
mod context_menu;
#[cfg(windows)]
pub mod drag_drop;
#[cfg(windows)]
mod file_dialog;
#[cfg(windows)]
mod host;
#[cfg(windows)]
mod host_id;
#[cfg(windows)]
pub mod menus;
#[cfg(windows)]
mod ole;
#[cfg(windows)]
mod shortcuts;
#[cfg(windows)]
mod startup;
#[cfg(windows)]
mod tray;

#[cfg(windows)]
pub use clipboard::{ClipboardError, ClipboardProvider};
#[cfg(windows)]
pub use context_menu::{ContextMenuPresenter, ContextMenuRequest};
#[cfg(windows)]
pub use drag_drop::DragDropError;
#[cfg(windows)]
pub use file_dialog::FileDialogPresenter;
#[cfg(windows)]
pub use host::{
    DeviceLostError, Frame, GpuAdapterInfo, Host, HostConfig, HostDiagnostic, HostDiagnosticKind,
    HostError,
};
#[cfg(windows)]
pub use startup::show_startup_error;
#[cfg(windows)]
pub use tray::{TrayIconRequest, TrayMenuRequest, TrayPresenter, TrayTooltipRequest};
// 平台中立的宿主能力契约；宿主实现这些 trait，嵌入方与测试也可以注入。
#[cfg(windows)]
pub use zenui_host::{
    HostWindowId, ProviderError, SystemPreferences, SystemPreferencesProvider, TrayIcon,
};
// 文本资产类型属于渲染器，跨平台可用；模板的资产加载不依赖宿主。
pub use zenui_render::{FontAsset, TextAssetError, TextAssets};
