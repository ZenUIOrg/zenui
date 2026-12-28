//! 字段组合层对外的选项、读源与回调类型。
//!
//! 这里的类型不保存界面状态：`FieldOptions` 是挂载期配置，`FieldFlag` 是
//! 布尔事实的响应式来源，`FieldControl` 是接收关系目标与控制语义的挂载
//! 闭包。字段状态仍由 C07 行为派生，组件只在挂载时组装。

use std::fmt;
use std::rc::Rc;

use zenui_behavior::field::FieldPoliteness;
use zenui_runtime::{ElementRef, Memo, MountPlan, MountResult, Once, Read, Signal};

use crate::form::FormField;

/// 字段布尔事实的响应式来源。
///
/// `required`、`invalid`、`read-only`、`disabled` 与 `filled` 接受静态
/// `bool`、`Once<bool>`、`Signal<bool>`、`Memo<bool>` 或类型擦除的
/// `Read<bool>`。`Signal`、`Memo` 与动态 `Read` 均保留响应式更新，读取失败
/// 按“收紧”处理：禁用与只读按真，必填与校验失败按假，已填写按真。
#[derive(Clone)]
pub enum FieldFlag {
    /// 静态值或显式一次快照。
    Static(bool),
    /// 响应式 signal。
    Signal(Signal<bool>),
    /// 响应式 memo。
    Memo(Memo<bool>),
    /// 类型擦除读源；按响应式追踪语义读取。
    Read(Read<bool>),
}

impl FieldFlag {
    /// 当前值；读取失败时返回 `unknown`。
    pub(crate) fn value_or(&self, unknown: bool) -> bool {
        match self {
            Self::Static(value) => *value,
            Self::Signal(signal) => signal.try_get().unwrap_or(unknown),
            Self::Memo(memo) => memo.try_get().unwrap_or(unknown),
            Self::Read(read) => read.read_tracked().unwrap_or(unknown),
        }
    }
}

impl Default for FieldFlag {
    fn default() -> Self {
        Self::Static(false)
    }
}

impl fmt::Debug for FieldFlag {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("FieldFlag")
    }
}

impl From<bool> for FieldFlag {
    fn from(value: bool) -> Self {
        Self::Static(value)
    }
}

impl From<Once<bool>> for FieldFlag {
    fn from(value: Once<bool>) -> Self {
        Self::Static(value.into_inner())
    }
}

impl From<Signal<bool>> for FieldFlag {
    fn from(value: Signal<bool>) -> Self {
        Self::Signal(value)
    }
}

impl From<Memo<bool>> for FieldFlag {
    fn from(value: Memo<bool>) -> Self {
        Self::Memo(value)
    }
}

impl From<Read<bool>> for FieldFlag {
    fn from(value: Read<bool>) -> Self {
        Self::Read(value)
    }
}

/// 单字段提交回调。
///
/// 字段没有被禁用且校验通过时，表单提交入口调用一次；必填空值或应用报告
/// 的校验失败会让提交被拒绝，不会调用本回调。回调没有参数：应用自己持有
/// 值，提交时读取自己的模型。
#[derive(Clone)]
pub struct FieldSubmitHandler(Rc<dyn Fn()>);

impl FieldSubmitHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn() + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 调用一次。
    pub fn call(&self) {
        (self.0)();
    }
}

impl<F: Fn() + 'static> From<F> for FieldSubmitHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for FieldSubmitHandler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("FieldSubmitHandler")
    }
}

/// 字段组合的共享选项。
///
/// label 是组件的独立 prop；描述、错误文本、required/invalid/read-only/
/// disabled、错误播报优先级与可选提交入口都在这里配置。空描述不发布
/// `described-by`；空错误文本不挂载错误实时区域。`filled` 是适配器对
/// “值是否已填写”的归纳，默认视为已填写，避免未提供值状态的控件在必填
/// 字段上出现假错误。
#[derive(Clone)]
pub struct FieldOptions {
    description: String,
    error: String,
    required: FieldFlag,
    invalid: FieldFlag,
    read_only: FieldFlag,
    disabled: FieldFlag,
    filled: FieldFlag,
    access_key: Option<char>,
    politeness: FieldPoliteness,
    on_submit: Option<FieldSubmitHandler>,
    form_field: Option<FormField>,
}

impl Default for FieldOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl FieldOptions {
    /// 没有描述、错误文本与约束的选项；`filled` 默认为真。
    pub fn new() -> Self {
        Self {
            description: String::new(),
            error: String::new(),
            required: FieldFlag::Static(false),
            invalid: FieldFlag::Static(false),
            read_only: FieldFlag::Static(false),
            disabled: FieldFlag::Static(false),
            filled: FieldFlag::Static(true),
            access_key: None,
            politeness: FieldPoliteness::default(),
            on_submit: None,
            form_field: None,
        }
    }

    /// 设置可见描述；同时作为控件 `described-by` 的 HelpText 来源。
    #[must_use]
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    /// 设置无效时显示的错误文本与实时区域内容。
    ///
    /// 空文本不挂载错误区域；控件仍发布无效语义。
    #[must_use]
    pub fn error(mut self, error: impl Into<String>) -> Self {
        self.error = error.into();
        self
    }

    /// 设置必填事实；控件发布 `required` 语义与 UIA IsRequiredForForm。
    #[must_use]
    pub fn required(mut self, required: impl Into<FieldFlag>) -> Self {
        self.required = required.into();
        self
    }

    /// 设置应用校验结果；`true` 表示无效。
    ///
    /// 行为不解释校验规则，清除失败也要由应用显式写回 `false`。
    #[must_use]
    pub fn invalid(mut self, invalid: impl Into<FieldFlag>) -> Self {
        self.invalid = invalid.into();
        self
    }

    /// 设置只读事实；只读仍参与校验与播报。
    #[must_use]
    pub fn read_only(mut self, read_only: impl Into<FieldFlag>) -> Self {
        self.read_only = read_only.into();
        self
    }

    /// 设置禁用事实；禁用控件不接受编辑，也不进入校验与播报。
    #[must_use]
    pub fn disabled(mut self, disabled: impl Into<FieldFlag>) -> Self {
        self.disabled = disabled.into();
        self
    }

    /// 设置值状态事实；`false` 表示空值。默认已填写。
    #[must_use]
    pub fn filled(mut self, filled: impl Into<FieldFlag>) -> Self {
        self.filled = filled.into();
        self
    }

    /// 声明 Alt 助记符；有可见标签时标签文本承载助记符并聚焦控件。
    #[must_use]
    pub fn access_key(mut self, key: char) -> Self {
        self.access_key = Some(key);
        self
    }

    /// 设置错误实时区域的播报优先级；默认立即播报。
    #[must_use]
    pub const fn error_politeness(mut self, politeness: FieldPoliteness) -> Self {
        self.politeness = politeness;
        self
    }

    /// 设置单字段提交入口。
    ///
    /// 设置后组件把字段包在 `form` 中；聚焦控件的 Enter 走运行时唯一的
    /// 表单提交路径，校验通过才调用回调。未设置时组件不创建表单，Enter
    /// 仍由最近的祖先表单处理。字段已登记到 [`Form`](crate::Form) 时不要
    /// 再设置本入口：父表单已经是唯一的提交路径。
    #[must_use]
    pub fn on_submit(mut self, handler: impl Fn() + 'static) -> Self {
        self.on_submit = Some(FieldSubmitHandler::new(handler));
        self
    }

    /// 把字段登记到父 [`Form`](crate::Form) 的字段句柄。
    ///
    /// 登记让父表单在提交时读取该字段的必填、无效、值状态与控件引用；
    /// 字段自身的错误区域、必填派生与焦点仍是唯一来源，父表单不复制它们。
    /// 同一表单内两个同时挂载的字段不能使用相同键。
    #[must_use]
    pub fn form_field(mut self, field: FormField) -> Self {
        self.form_field = Some(field);
        self
    }

    pub(crate) fn description_text(&self) -> &str {
        &self.description
    }

    pub(crate) fn error_text(&self) -> &str {
        &self.error
    }

    pub(crate) fn required_flag(&self) -> &FieldFlag {
        &self.required
    }

    pub(crate) fn invalid_flag(&self) -> &FieldFlag {
        &self.invalid
    }

    pub(crate) fn read_only_flag(&self) -> &FieldFlag {
        &self.read_only
    }

    pub(crate) fn disabled_flag(&self) -> &FieldFlag {
        &self.disabled
    }

    pub(crate) fn filled_flag(&self) -> &FieldFlag {
        &self.filled
    }

    pub(crate) const fn access_key_value(&self) -> Option<char> {
        self.access_key
    }

    pub(crate) const fn politeness(&self) -> FieldPoliteness {
        self.politeness
    }

    pub(crate) fn submit_handler(&self) -> Option<&FieldSubmitHandler> {
        self.on_submit.as_ref()
    }

    pub(crate) fn form_field_handle(&self) -> Option<&FormField> {
        self.form_field.as_ref()
    }
}

impl fmt::Debug for FieldOptions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FieldOptions")
            .field("description", &self.description)
            .field("error", &self.error)
            .field("required", &self.required)
            .field("invalid", &self.invalid)
            .field("read_only", &self.read_only)
            .field("disabled", &self.disabled)
            .field("filled", &self.filled)
            .field("access_key", &self.access_key)
            .field("politeness", &self.politeness)
            .field("on_submit", &self.on_submit.is_some())
            .field("form_field", &self.form_field)
            .finish()
    }
}

/// 任意控件接入字段组合的挂载闭包。
///
/// 字段组件先创建 label/description/error 与控件引用，再把
/// [`FieldContext`] 交给闭包；闭包必须用 `ref` 绑定 `context.control()`，
/// 并用 context 提供的关系与状态读源装饰控件。闭包在字段组件 setup 中
/// 恰好运行一次，返回的计划被放进字段的标签、描述与控制位置之间。
pub struct FieldControl(Box<dyn FnOnce(FieldContext) -> MountResult<MountPlan>>);

impl FieldControl {
    /// 从一次性闭包构造。
    pub fn new(control: impl FnOnce(FieldContext) -> MountResult<MountPlan> + 'static) -> Self {
        Self(Box::new(control))
    }

    pub(crate) fn mount(self, context: FieldContext) -> MountResult<MountPlan> {
        (self.0)(context)
    }
}

impl<F> From<F> for FieldControl
where
    F: FnOnce(FieldContext) -> MountResult<MountPlan> + 'static,
{
    fn from(control: F) -> Self {
        Self::new(control)
    }
}

impl fmt::Debug for FieldControl {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("FieldControl")
    }
}

/// 字段组合交给任意控件的引用与状态读源。
///
/// 引用在字段挂载时创建；闭包把它们绑定到自己的控件，关系语义才能解析到
/// 已提交节点。`required`、`invalid`、`read_only` 与 `disabled` 是描述字段
/// 当前状态的响应式读源，闭包应原样绑定到控件的类型化语义与数据属性。
#[derive(Clone)]
pub struct FieldContext {
    pub(crate) control: ElementRef,
    pub(crate) label: ElementRef,
    pub(crate) description: ElementRef,
    pub(crate) required: Memo<bool>,
    pub(crate) invalid: Memo<bool>,
    pub(crate) read_only: Memo<bool>,
    pub(crate) disabled: Memo<bool>,
    pub(crate) access_key: Option<char>,
}

impl FieldContext {
    /// 控件引用；闭包必须把它绑定到实际控件。
    pub const fn control(&self) -> ElementRef {
        self.control
    }

    /// 标签引用；标签为空时它不会绑定到任何元素。
    ///
    /// 关系目标未挂载时 runtime 不发布 `labelled-by`，因此无条件绑定安全。
    pub const fn label(&self) -> ElementRef {
        self.label
    }

    /// 描述引用；没有非空描述时它不会绑定到任何元素。
    ///
    /// 关系目标未挂载时 runtime 不发布 `described-by`，因此无条件绑定安全，
    /// 也不会回退到字符串 id 或相邻结构。
    pub const fn description(&self) -> ElementRef {
        self.description
    }

    /// 必填状态读源；控件应绑定到 `required` 语义。
    pub fn required(&self) -> Read<bool> {
        Read::from(self.required)
    }

    /// 派生无效状态读源；控件应绑定到 `invalid` 语义。
    pub fn invalid(&self) -> Read<bool> {
        Read::from(self.invalid)
    }

    /// 只读状态读源；控件应绑定到 `read-only` 语义。
    pub fn read_only(&self) -> Read<bool> {
        Read::from(self.read_only)
    }

    /// 禁用状态读源；控件应绑定到 `disabled` 数据属性。
    pub fn disabled(&self) -> Read<bool> {
        Read::from(self.disabled)
    }

    /// 字段声明的助记符；没有可见标签的控件可自行绑定。
    pub const fn access_key(&self) -> Option<char> {
        self.access_key
    }

    pub(crate) const fn invalid_memo(&self) -> Memo<bool> {
        self.invalid
    }

    /// 禁用状态；组合控件在自己的派生 memo 里保持响应式。
    pub(crate) const fn disabled_memo(&self) -> Memo<bool> {
        self.disabled
    }

    /// 只读状态；组合控件在自己的派生 memo 里保持响应式。
    pub(crate) const fn read_only_memo(&self) -> Memo<bool> {
        self.read_only
    }
}

impl fmt::Debug for FieldContext {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FieldContext")
            .field("label", &self.label)
            .field("description", &self.description)
            .field("access_key", &self.access_key)
            .finish_non_exhaustive()
    }
}
