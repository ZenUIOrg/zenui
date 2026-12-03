//! 表单组合的公开选项与回调类型。
//!
//! 选项只保存挂载期配置：禁用/加载读源、动作按钮标签、错误摘要前缀与
//! 提交/拒绝/取消/重置回调。字段状态仍由每个字段的 C07 行为持有；表单不
//! 复制必填、无效、值状态或焦点，只在提交时从字段登记读取当前摘要。

use std::fmt;
use std::rc::Rc;

use crate::field::FieldFlag;

type FieldKeyCallback = dyn Fn(&[String]);

/// 成功提交回调：接收按登记顺序排列的已提交字段键。
///
/// 禁用字段不进入列表；校验失败时回调不运行。回调必须可重复调用（`Fn`），
/// 同一个表单可以多次提交。
#[derive(Clone)]
pub struct FormSubmitHandler(Rc<FieldKeyCallback>);

impl FormSubmitHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(&[String]) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 用本次提交的字段键调用一次。
    pub fn call(&self, fields: &[String]) {
        (self.0)(fields);
    }
}

impl<F: Fn(&[String]) + 'static> From<F> for FormSubmitHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for FormSubmitHandler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("FormSubmitHandler")
    }
}

/// 校验拒绝回调：接收按登记顺序排列的无效字段键。
///
/// 拒绝时表单已经让每个无效字段进入“已提交尝试”并聚焦第一个无效控件；
/// 本回调只用于应用自己的提示或诊断，不参与字段错误显示。
#[derive(Clone)]
pub struct FormRejectHandler(Rc<FieldKeyCallback>);

impl FormRejectHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(&[String]) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 用本次拒绝的字段键调用一次。
    pub fn call(&self, invalid: &[String]) {
        (self.0)(invalid);
    }
}

impl<F: Fn(&[String]) + 'static> From<F> for FormRejectHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for FormRejectHandler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("FormRejectHandler")
    }
}

/// 取消回调：用户按下取消失败动作时调用一次。
#[derive(Clone)]
pub struct FormCancelHandler(Rc<dyn Fn()>);

impl FormCancelHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn() + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次。
    pub fn call(&self) {
        (self.0)();
    }
}

impl<F: Fn() + 'static> From<F> for FormCancelHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for FormCancelHandler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("FormCancelHandler")
    }
}

/// 重置回调：用户按下重置动作时调用一次。
#[derive(Clone)]
pub struct FormResetHandler(Rc<dyn Fn()>);

impl FormResetHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn() + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次。
    pub fn call(&self) {
        (self.0)();
    }
}

impl<F: Fn() + 'static> From<F> for FormResetHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for FormResetHandler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("FormResetHandler")
    }
}

/// 表单组合的共享选项。
///
/// 默认启用、未加载、三个动作按钮都显示；提交标签是 `Submit`，重置是
/// `Reset`，取消是 `Cancel`。字段通过 [`FormController::field`] 登记，
/// 不在这里逐字段配置。
///
/// [`FormController::field`]: super::FormController::field
#[derive(Clone)]
pub struct FormOptions {
    disabled: FieldFlag,
    loading: FieldFlag,
    submit_label: String,
    reset_label: Option<String>,
    cancel_label: Option<String>,
    summary: String,
    on_submit: Option<FormSubmitHandler>,
    on_reject: Option<FormRejectHandler>,
    on_cancel: Option<FormCancelHandler>,
    on_reset: Option<FormResetHandler>,
}

impl Default for FormOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl FormOptions {
    /// 启用、未加载、显示提交/重置/取消按钮的选项。
    pub fn new() -> Self {
        Self {
            disabled: FieldFlag::Static(false),
            loading: FieldFlag::Static(false),
            submit_label: String::from("Submit"),
            reset_label: Some(String::from("Reset")),
            cancel_label: Some(String::from("Cancel")),
            summary: String::from("Fix the highlighted fields"),
            on_submit: None,
            on_reject: None,
            on_cancel: None,
            on_reset: None,
        }
    }

    /// 设置禁用事实；禁用会经 `disabled` 语义继承到子字段与动作按钮。
    ///
    /// 禁用期间提交（包括单行输入 Enter）被忽略，不写模型、不调用回调。
    #[must_use]
    pub fn disabled(mut self, disabled: impl Into<FieldFlag>) -> Self {
        self.disabled = disabled.into();
        self
    }

    /// 设置加载事实；加载只门禁提交与重置动作，字段仍可编辑。
    ///
    /// 加载期间表单不产生第二次提交；取消仍可用，便于应用结束等待。
    #[must_use]
    pub fn loading(mut self, loading: impl Into<FieldFlag>) -> Self {
        self.loading = loading.into();
        self
    }

    /// 设置提交按钮的可见文本与可访问名称。
    #[must_use]
    pub fn submit_label(mut self, label: impl Into<String>) -> Self {
        self.submit_label = label.into();
        self
    }

    /// 设置重置按钮文本；空文本让重置按钮不显示。
    #[must_use]
    pub fn reset_label(mut self, label: impl Into<String>) -> Self {
        let label = label.into();
        self.reset_label = (!label.trim().is_empty()).then_some(label);
        self
    }

    /// 不显示重置按钮。
    #[must_use]
    pub fn without_reset(mut self) -> Self {
        self.reset_label = None;
        self
    }

    /// 设置取消按钮文本；空文本让取消按钮不显示。
    #[must_use]
    pub fn cancel_label(mut self, label: impl Into<String>) -> Self {
        let label = label.into();
        self.cancel_label = (!label.trim().is_empty()).then_some(label);
        self
    }

    /// 不显示取消按钮。
    #[must_use]
    pub fn without_cancel(mut self) -> Self {
        self.cancel_label = None;
        self
    }

    /// 设置校验拒绝时错误摘要的前缀。
    ///
    /// 摘要文本由前缀与无效字段标签按登记顺序组成，例如
    /// `Fix the highlighted fields: Email, Password`。空前缀只显示字段标签。
    #[must_use]
    pub fn summary(mut self, summary: impl Into<String>) -> Self {
        self.summary = summary.into();
        self
    }

    /// 设置成功提交回调；接收按登记顺序排列的已提交字段键。
    #[must_use]
    pub fn on_submit(mut self, handler: impl Into<FormSubmitHandler>) -> Self {
        self.on_submit = Some(handler.into());
        self
    }

    /// 设置校验拒绝回调；接收按登记顺序排列的无效字段键。
    #[must_use]
    pub fn on_reject(mut self, handler: impl Into<FormRejectHandler>) -> Self {
        self.on_reject = Some(handler.into());
        self
    }

    /// 设置取消回调。
    #[must_use]
    pub fn on_cancel(mut self, handler: impl Into<FormCancelHandler>) -> Self {
        self.on_cancel = Some(handler.into());
        self
    }

    /// 设置重置回调。
    #[must_use]
    pub fn on_reset(mut self, handler: impl Into<FormResetHandler>) -> Self {
        self.on_reset = Some(handler.into());
        self
    }

    pub(crate) fn disabled_flag(&self) -> &FieldFlag {
        &self.disabled
    }

    pub(crate) fn loading_flag(&self) -> &FieldFlag {
        &self.loading
    }

    pub(crate) fn submit_text(&self) -> &str {
        &self.submit_label
    }

    pub(crate) fn reset_text(&self) -> Option<&str> {
        self.reset_label.as_deref()
    }

    pub(crate) fn cancel_text(&self) -> Option<&str> {
        self.cancel_label.as_deref()
    }

    pub(crate) fn summary_text(&self) -> &str {
        &self.summary
    }

    pub(crate) fn submit_handler(&self) -> Option<&FormSubmitHandler> {
        self.on_submit.as_ref()
    }

    pub(crate) fn reject_handler(&self) -> Option<&FormRejectHandler> {
        self.on_reject.as_ref()
    }

    pub(crate) fn cancel_handler(&self) -> Option<&FormCancelHandler> {
        self.on_cancel.as_ref()
    }

    pub(crate) fn reset_handler(&self) -> Option<&FormResetHandler> {
        self.on_reset.as_ref()
    }
}

impl fmt::Debug for FormOptions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FormOptions")
            .field("disabled", &self.disabled)
            .field("loading", &self.loading)
            .field("submit_label", &self.submit_label)
            .field("reset_label", &self.reset_label)
            .field("cancel_label", &self.cancel_label)
            .field("summary", &self.summary)
            .field("on_submit", &self.on_submit.is_some())
            .field("on_reject", &self.on_reject.is_some())
            .field("on_cancel", &self.on_cancel.is_some())
            .field("on_reset", &self.on_reset.is_some())
            .finish()
    }
}
