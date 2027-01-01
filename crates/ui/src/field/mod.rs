//! `Field`：label/description/error 与 required/invalid/read-only/disabled
//! 的字段组合。
//!
//! 字段行为与有效性规则由 C07 拥有；组件只创建目标引用、把当前事实交给
//! 行为派生状态，并投影成类型化语义与可见结构。控件可以是任意挂载计划：
//! [`FieldContext`] 把控件引用、标签/描述引用与状态读源交给调用方的挂载
//! 闭包，由闭包把它们绑定到自己的控件上。
//!
//! - 标签文本是 `labelled-by` 目标，因此 UIA Name 来自可见标签；空标签
//!   不发布名称关系，也不回退到字符串 id。
//! - 非空描述是 `described-by` 目标，UIA HelpText 读取它的文本。
//! - 错误文本只在字段无效时挂载为 `alert`/`status` 实时区域；空错误文本
//!   不创建区域，但控件仍发布无效语义。
//! - 未配置提交回调时不创建表单；配置后 Enter 走运行时唯一的表单提交
//!   路径，拒绝时把必填空值变成可见错误并聚焦控件。

pub(crate) mod mount;
mod options;
pub(crate) mod styles;

#[allow(unused_imports)]
pub(crate) use options::FieldFlag;
pub use options::{FieldContext, FieldControl, FieldOptions, FieldSubmitHandler};

use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

/// 用 label/description/error 与字段状态组合任意控件。
///
/// 控件的挂载闭包接收 [`FieldContext`]：必须把 `context.control()` 绑定为
/// 控件引用，并用 `context` 的关系与状态读源装饰控件。标签为空时仍可组合
/// 自命名控件，此时不发布名称关系；描述或错误为空时不创建对应节点。
///
/// 字段状态按 C07 派生：禁用字段恒为有效；必填空值只在一次提交尝试后
/// 变为无效。配置 [`FieldOptions::on_submit`] 时组件创建单字段 `form`，
/// Enter 与提交按钮走运行时唯一的提交路径。
#[component(root = ::zenui_runtime)]
pub fn Field(
    label: impl Into<String>,
    options: FieldOptions,
    control: FieldControl,
) -> MountResult<MountPlan> {
    let spec = mount::FieldSpec::new("Field", label.into(), &options);
    mount::mount_field(spec, |context| control.mount(context))
}
