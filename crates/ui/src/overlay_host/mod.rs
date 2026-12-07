//! overlay host：代码打开的 `confirm` 与 `toast` 及其注册表。
//!
//! 应用程序按实例创建 [`OverlayRegistry`]，在窗口或应用根挂载一次 [`OverlayHost`]，
//! 即可在任意事件处理器中以代码方式串行弹出确认对话框（[`OverlayRegistry::confirm`]）
//! 或懒挂载并推送通知（[`OverlayRegistry::toast`]）。

mod mount;
mod registry;

pub use mount::OverlayHost;
pub use registry::{
    ConfirmAnswer, ConfirmOutcome, ConfirmRequest, OverlayDiagnostic, OverlayDiagnosticKind,
    OverlayEntry, OverlayEntryId, OverlayEntryKind, OverlayHostGuard, OverlayRegistry,
    OverlaySubscription,
};
