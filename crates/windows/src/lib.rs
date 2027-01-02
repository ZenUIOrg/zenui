//! Win32 宿主（Tier 1）：一个 HWND 对应一个 activation，DX12 surface 呈现
//! `zenui-render` 从 presentation snapshot 生成的场景。
//!
//! 宿主 API 只在 Windows 上提供；其他平台只转发 `zenui-render` 的文本资产类型，
//! 因此根 workspace 的 format、Clippy 与测试不需要 Windows SDK。
//!
//! 本 crate 依赖 `zenui-gpu`、`zenui-dx12`、`zenui-runtime`、`zenui-render`、
//! `zenui-host`、`zenui-presentation` 与 `zenui-style`，不依赖 `zenui` facade；
//! `zenui-render` 依赖跨平台存在，用于转发文本资产类型；`zenui-style` 提供宿主选择
//! class token 主题的取值契约。平台 `unsafe` 仅允许出现在白名单 crate `zenui-windows`
//! 与独立 DX12 后端 `zenui-dx12`；其余 SDK crate 的源码保持 `#![forbid(unsafe_code)]`。

#![deny(missing_docs)]

// `zenui-macro` 的展开使用 `::zenui::…` 绝对路径；测试构建把 runtime 暴露为
// `zenui`。runtime 的公开面与 facade 是同一份实现，测试不需要 facade 依赖。
#[cfg(all(test, windows))]
extern crate zenui_runtime as zenui;

// 平台能力按系统拆分；宿主的子模块放在 `host` 下，根级 re-export 保持公开路径不变。
#[cfg(windows)]
pub mod drag_drop;
#[cfg(windows)]
mod file_dialog;
#[cfg(windows)]
mod host;
#[cfg(windows)]
mod host_id;
#[cfg(windows)]
pub mod image;
#[cfg(windows)]
mod ole;
#[cfg(windows)]
mod shortcuts;
#[cfg(windows)]
mod startup;

#[cfg(windows)]
pub use drag_drop::DragDropError;
#[cfg(windows)]
pub use file_dialog::FileDialogPresenter;
#[cfg(windows)]
pub use host::accessibility;
#[cfg(windows)]
pub use host::clipboard::{self, ClipboardError, ClipboardProvider};
#[cfg(windows)]
pub use host::menu_tray::context_menu::{ContextMenuPresenter, ContextMenuRequest};
#[cfg(windows)]
pub use host::menu_tray::menus;
#[cfg(windows)]
pub use host::menu_tray::tray::{
    TrayIconRequest, TrayMenuRequest, TrayPresenter, TrayTooltipRequest,
};
#[cfg(windows)]
pub use host::{
    DeviceLostError, Frame, GpuAdapterInfo, Host, HostConfig, HostDiagnostic, HostDiagnosticKind,
    HostError,
};
#[cfg(windows)]
pub use image::{ImageDecodeError, WicImageDecoder, decode_image, decode_image_file};
#[cfg(windows)]
pub use startup::show_startup_error;
#[cfg(windows)]
pub use zenui_dx12::CompositorClockMode;
#[cfg(windows)]
pub use zenui_gpu::WindowColorTrack;
#[cfg(windows)]
pub use zenui_render::HoverOscillationDiagnostic;
// 平台中立的宿主能力契约；宿主实现这些 trait，嵌入方与测试也可以注入。
#[cfg(windows)]
pub use zenui_host::{
    HostWindowId, ProviderError, SystemPreferences, SystemPreferencesProvider, TrayIcon,
};
// 文本资产类型属于渲染器，跨平台可用；模板的资产加载不依赖宿主。
pub use zenui_render::{FontAsset, HyphenationProvider, TextAssetError, TextAssets};
