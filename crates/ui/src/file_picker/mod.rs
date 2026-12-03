//! `FilePicker`：原生打开/保存/文件夹对话框的触发按钮与结果状态。
//!
//! 文件选择是宿主服务，不是自绘对话框：组件把运行时的
//! [`FileDialogOptions`](zenui_runtime::FileDialogOptions) 交给应用注入的
//! presenter。默认 presenter 以窗口为 owner 排队
//! `WindowCtx::request_file_dialog`，由 Windows 宿主呈现原生 shell 对话框；
//! 测试与嵌入方可以注入自己的 presenter，用 worker 任务返回确定结果。
//!
//! 状态机只有空闲、打开中与终态：打开期间触发器禁用，再次激活被忽略；
//! 用户取消、对话框失败与请求被拒是不同类型的结果，取消不是错误。所选
//! 路径保持平台返回的顺序。
//!
//! ```rust,ignore
//! // 在窗口 factory 中创建控制器；`window` 是 factory 参数。
//! let attachments = FilePickerController::new(
//!     FilePickerOptions::open_files()
//!         .window(window)
//!         .titled("Choose attachments")
//!         .filter("Text files", ["txt", "md"])
//!         .on_result(move |result| match result {
//!             FilePickerResult::Picked(paths) => import(paths.clone()),
//!             FilePickerResult::Cancelled => {}
//!             FilePickerResult::Failed(error) => report(error.to_string()),
//!         }),
//! )?;
//! view! { <FilePicker label="Attach files" controller={attachments} /> }
//! ```

mod controller;
mod options;
mod render;

#[cfg(test)]
mod tests;

pub use controller::FilePickerController;
pub use options::{
    FilePickerError, FilePickerOptions, FilePickerPresenter, FilePickerResult,
    FilePickerResultHandler, FilePickerScope, FilePickerStatus,
};

use zenui_macro::component;
// 组件签名在展开期被宏改写成配置根下的同名类型；这里的导入只服务源码
// 签名的可读性，实际解析由宏生成的路径完成。
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

/// 打开、保存或选择文件夹的触发按钮。
///
/// `label` 同时是按钮的可见文本与可访问名称，空白名称在挂载期拒绝。
/// `controller` 持有对话框选项、任务归属、禁用读源与结果状态；结果文本
/// 作为 `status` 实时区域暴露给辅助技术。
///
/// # Errors
///
/// 空白 `label` 返回 [`MountError::Component`](zenui_runtime::MountError)。
#[component(root = ::zenui_runtime)]
pub fn FilePicker(
    label: impl Into<String>,
    controller: FilePickerController,
) -> MountResult<MountPlan> {
    let label = label.into();
    if label.trim().is_empty() {
        return Err(zenui_runtime::MountError::Component("FilePicker"));
    }
    let root = render::root(&controller, label)?;
    Ok(MountPlan::new(vec![root]))
}
