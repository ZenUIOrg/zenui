//! 字段的公开状态、输入事件与错误播报优先级。

/// 字段的值状态。
///
/// 字段不保存文本、勾选或选择值本身：适配器把控件当前的值归纳成“空”或
/// “已填写”。文本、数字与密码输入取非空文本；选择取非空选择；复选框组取
/// 至少一项勾选。必填只在“空”时参与无效判定。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FieldValueState {
    /// 没有值；必填字段在提交尝试后因此无效。
    Empty,
    /// 有值；必填约束满足。
    Filled,
}

/// 错误实时区域的播报优先级。
///
/// 适配器把它映射到错误元素的已提交角色：`Polite` 对应 `status`，`Assertive`
/// 对应 `alert`。字段错误默认立即播报；表单级摘要等非打断性消息可以配置为
/// 礼貌播报。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FieldPoliteness {
    /// 等待读屏空闲后播报；对应 `status`。
    Polite,
    /// 立即打断并播报；对应 `alert`。
    #[default]
    Assertive,
}

/// 字段的公开状态。
///
/// 状态由行为 host 按实例保存；两个字段互不共享。`required`、`disabled`、
/// `read_only` 与值状态是适配器写入的事实，无效状态是行为按当前事实派生的
/// 结果：适配器报告的校验失败，或提交尝试后必填字段仍为空。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FieldState {
    required: bool,
    invalid: bool,
    attempted: bool,
    disabled: bool,
    read_only: bool,
    value: FieldValueState,
}

impl FieldState {
    pub(crate) const fn new(
        required: bool,
        invalid: bool,
        attempted: bool,
        disabled: bool,
        read_only: bool,
        value: FieldValueState,
    ) -> Self {
        Self {
            required,
            invalid,
            attempted,
            disabled,
            read_only,
            value,
        }
    }

    /// 字段是否必填。
    pub const fn required(self) -> bool {
        self.required
    }

    /// 字段是否已提交过校验尝试。
    ///
    /// 必填空值只在提交尝试后让字段无效；未尝试的必填空字段不会在挂载时
    /// 立即标成错误。
    pub const fn has_attempted(self) -> bool {
        self.attempted
    }

    /// 字段当前是否无效。
    ///
    /// 无效是派生值：禁用字段恒为有效；否则取适配器报告的校验失败，或
    /// “提交尝试过、必填、且值仍为空”。只读字段仍参与校验，只读不等于
    /// 禁用。
    pub const fn is_invalid(self) -> bool {
        !self.disabled && (self.invalid || (self.attempted && self.required && self.is_empty()))
    }

    /// 字段是否禁用。禁用的字段不接受编辑，也不进入校验与错误播报。
    pub const fn is_disabled(self) -> bool {
        self.disabled
    }

    /// 字段是否只读。只读字段的值不可编辑，但仍可参与校验与错误播报。
    pub const fn is_read_only(self) -> bool {
        self.read_only
    }

    /// 当前值状态。
    pub const fn value(self) -> FieldValueState {
        self.value
    }

    /// 值是否为空。
    pub const fn is_empty(self) -> bool {
        matches!(self.value, FieldValueState::Empty)
    }

    /// 值是否已填写。
    pub const fn is_filled(self) -> bool {
        matches!(self.value, FieldValueState::Filled)
    }

    pub(crate) const fn with_required(self, required: bool) -> Self {
        Self { required, ..self }
    }

    pub(crate) const fn with_disabled(self, disabled: bool) -> Self {
        Self { disabled, ..self }
    }

    pub(crate) const fn with_read_only(self, read_only: bool) -> Self {
        Self { read_only, ..self }
    }

    pub(crate) const fn with_value(self, value: FieldValueState) -> Self {
        Self { value, ..self }
    }

    pub(crate) const fn with_invalid(self, invalid: bool) -> Self {
        Self { invalid, ..self }
    }

    pub(crate) const fn with_attempted(self, attempted: bool) -> Self {
        Self { attempted, ..self }
    }
}

/// 字段行为的输入事件。
///
/// 事件是适配器从控件事实与业务校验投影出的封闭集合；行为按值消费，重复
/// 应用同一事件是幂等的。`Reset` 把状态恢复成构造配置，不产生播报。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FieldEvent {
    /// 必填约束变化。
    SetRequired(bool),
    /// 禁用状态变化；禁用会立即让无效状态暂时失效。
    SetDisabled(bool),
    /// 只读状态变化；只读不影响校验。
    SetReadOnly(bool),
    /// 值状态变化。
    SetValue(FieldValueState),
    /// 适配器业务校验的结果；`true` 表示校验失败。
    ///
    /// 行为不解释校验规则；清除失败也要由适配器显式报告 `false`。
    SetInvalid(bool),
    /// 表单提交尝试：必填空值从这一时刻起参与无效判定。
    SubmitAttempt,
    /// 恢复构造时的必填、禁用、只读、值与校验状态，并清除提交尝试。
    Reset,
}
