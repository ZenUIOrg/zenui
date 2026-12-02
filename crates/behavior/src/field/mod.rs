//! 字段与表单语义行为：label/description/error 目标、required/invalid、
//! disabled/read-only、值状态，以及表单的提交/取消/重置合成。
//!
//! [`Field`] 是显式状态机：适配器把控件的必填、禁用、只读、值与校验结果
//! 投影成 [`FieldEvent`]，行为维护公开的 [`FieldState`] 并在错误从不可见
//! 变为可见时给出一条 [`FieldCommand::Announce`]。行为不写属性、不渲染错误
//! 文本、不读时钟；错误元素的 live-region 角色、可见性与文本由适配器按
//! 命令与状态落地，播报本身沿用已提交 `status`/`alert` 角色的实时区域契约。
//!
//! [`FieldTargets`] 保存 label、description 与 error 元素引用。label 与
//! description 是关系语义的目标（`labelled-by`/`described-by`），error 是
//! 播报目标；构造时拒绝重复目标，避免同一元素承担两个语义角色。目标未挂载
//! 时 runtime 不发布对应关系，行为不按字符串 id、label 或相邻结构回退。
//!
//! [`FormModel`] 是以稳定字段键登记 [`FormEntry`] 的合成模型：提交只读取
//! 已登记的摘要，返回接受或拒绝结果；重置与取消返回需要适配器处理的字段
//! 键；Enter 策略按字段决定是否提交。模型没有全局注册表，也没有隐藏的
//! “表单单例”：每个表单实例由组件自己持有。
//!
//! 字段行为不实现业务校验：适配器把校验结果经 [`FieldEvent::SetInvalid`]
//! 写入，必填空值只在提交尝试后成为无效。文本编辑、数值解析与密码掩码属于
//! 编辑器与输入行为，本模块只消费它们的“空/已填写”结果。

mod behavior;
mod form;
mod state;
mod targets;

pub use behavior::{Field, FieldCommand};
pub use form::{EnterPolicy, FormEntry, FormEvent, FormModel, FormOutcome};
pub use state::{FieldEvent, FieldPoliteness, FieldState, FieldValueState};
pub use targets::{FieldConfigError, FieldPart, FieldTargets};

#[cfg(test)]
mod tests;
