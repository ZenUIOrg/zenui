//! 文件对话框的展示 seam。

use zenui_runtime::{FileDialogOptions, FileDialogOutcome};

use crate::HostWindowId;

/// 在宿主 UI 线程上展示一次文件选择请求。
///
/// 具体宿主提供原生 shell 对话框实现；嵌入方与测试可以注入自己的实现。
/// presenter 必须返回结果，并且在返回后不得保留锚点。为 `FnMut` 闭包提供
/// blanket 实现，便于测试注入。
pub trait FileDialogPresenter {
    /// 为 `anchor` 展示请求的选择器并返回用户的选择。
    fn present(&mut self, anchor: HostWindowId, options: &FileDialogOptions) -> FileDialogOutcome;
}

impl<F> FileDialogPresenter for F
where
    F: FnMut(HostWindowId, &FileDialogOptions) -> FileDialogOutcome,
{
    fn present(&mut self, anchor: HostWindowId, options: &FileDialogOptions) -> FileDialogOutcome {
        self(anchor, options)
    }
}
