//! `Form`：字段组合、提交/取消/重置与校验错误摘要。
//!
//! 表单是字段组合的适配器，不是第二套校验实现：
//!
//! - 字段通过 [`FormController::field`] 取得登记句柄，再用字段选项的
//!   `form_field` setter 交给 [`Field`](crate::Field) 或任一字段控件。字段
//!   挂载时登记自己的 C07 派生摘要、提交尝试入口与控件引用，卸载时注销。
//! - 根节点是运行时 `form` intrinsic。单行输入的 Enter、`type="submit"`
//!   按钮与辅助技术提交都走运行时唯一的表单提交路径；多行输入自己消费
//!   Enter 插入换行。组件不叠加第二条 Enter 处理。
//! - 提交时按登记顺序构造 [`FormModel`](zenui_behavior::field::FormModel)
//!   快照。通过时调用应用提交回调；拒绝时让每个无效字段进入“已提交
//!   尝试”、聚焦第一个无效控件，并显示字段标签组成的错误摘要。
//! - 表单不复制选项里的必填、无效、值或焦点：摘要每次读取字段自己的
//!   投影，字段错误区域仍由字段行为实时驱动。
//!
//! 字段不应再配置自己的 [`FieldOptions::on_submit`](crate::FieldOptions::on_submit)：
//! 那会创建一个单字段嵌套表单，形成第二条提交入口。表单的禁用经继承
//! 语义覆盖子字段；加载只门禁提交与重置，字段仍可编辑。

mod controller;
mod options;
mod render;

#[cfg(test)]
mod tests;

pub(crate) use controller::FormFieldRegistration;
pub use controller::{FormController, FormField};
pub use options::{
    FormCancelHandler, FormOptions, FormRejectHandler, FormResetHandler, FormSubmitHandler,
};

use zenui_macro::component;
// 组件签名在展开期被宏改写成配置根下的同名类型；这里的导入只服务源码
// 签名的可读性，实际解析由宏生成的路径完成。
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};
use zenui_view::Children;

/// 组合字段、动作与错误摘要的表单容器。
///
/// `label` 是表单组的可访问名称，空白名称在挂载期拒绝。`controller` 持有
/// 字段登记、摘要与回调；`children` 是已用 `form_field` 登记的字段与其他
/// 内容。提交按钮由组件添加；重置与取消按 [`FormOptions`] 的标签渲染。
///
/// # Errors
///
/// 空白 `label` 返回 [`MountError::Component`](zenui_runtime::MountError)。
#[component(root = ::zenui_runtime)]
pub fn Form(
    label: impl Into<String>,
    controller: FormController,
    children: Children,
) -> MountResult<MountPlan> {
    let label = label.into();
    if label.trim().is_empty() {
        return Err(zenui_runtime::MountError::Component("Form"));
    }
    let root = render::root(&controller, label, children)?;
    Ok(MountPlan::new(vec![root]))
}
