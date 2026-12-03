//! `DropZone`：复用宿主 OLE 文件拖放的区域与接受/拒绝策略。
//!
//! 拖放仍是窗口级宿主服务：可见且注册了 `on_drop` 的窗口拥有 OLE
//! `IDropTarget`，只在启用窗口接受 COPY `CF_HDROP`，路径按源顺序在
//! `Phase::Event` 交付。区域在窗口 factory 中通过
//! [`DropZoneController::bind`] 接到该处理器上，再按扩展名策略分区；组件
//! 不注册第二套拖放目标，也不展开目录或读取文件系统。
//!
//! 视觉状态来自宿主：根节点是唯一命中元素，`hover:` 与 `drag-over:` 条件
//! 读取 `SceneEnv` 的指针与拖放悬停瞬态。禁用区域不写状态、不调用回调；
//! 启用区域每次拖放调用一次回调，两侧分区都保持源顺序与重复项。
//!
//! ```rust,ignore
//! // 在窗口 factory 中创建并绑定；`window` 是 factory 参数。
//! let imports = DropZoneController::new(
//!     DropZoneOptions::new()
//!         .accept_extensions(["txt", "md"])
//!         .on_drop(move |report| import(report.accepted().to_vec())),
//! )?;
//! imports.bind(window)?;
//! view! {
//!     <DropZone
//!         label="Drop notes here"
//!         description="Text and Markdown files."
//!         controller={imports}
//!     />
//! }
//! ```

mod controller;
mod options;
mod render;

#[cfg(test)]
mod tests;

pub use controller::DropZoneController;
pub use options::{DropZoneAccept, DropZoneHandler, DropZoneOptions, DropZoneReport};

use zenui_macro::component;
// 组件签名在展开期被宏改写成配置根下的同名类型；这里的导入只服务源码
// 签名的可读性，实际解析由宏生成的路径完成。
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

/// 一个文件拖放区域。
///
/// `label` 是区域组的可访问名称，空白名称在挂载期拒绝；`description`
/// 非空时作为可见说明并成为 `described-by`（UIA HelpText）；`controller`
/// 持有接受策略、禁用读源与最近一次分区。状态文本以 `status` 角色播报。
///
/// # Errors
///
/// 空白 `label` 返回 [`MountError::Component`](zenui_runtime::MountError)。
#[component(root = ::zenui_runtime)]
pub fn DropZone(
    label: impl Into<String>,
    description: impl Into<String>,
    controller: DropZoneController,
) -> MountResult<MountPlan> {
    let label = label.into();
    if label.trim().is_empty() {
        return Err(zenui_runtime::MountError::Component("DropZone"));
    }
    let root = render::root(&controller, label, description.into())?;
    Ok(MountPlan::new(vec![root]))
}
