//! 表单合成：稳定字段键、提交校验、取消/重置与 Enter 策略。

use super::state::{FieldState, FieldValueState};

/// 焦点在字段上按 Enter 时的表单策略。
///
/// 策略只回答“这次 Enter 是否请求提交表单”；提交是否通过仍由
/// [`FormModel::apply`] 的校验结果决定。单行文本字段默认提交；多行编辑器
/// 等需要保留换行的控件配置为 [`EnterPolicy::Ignore`]。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum EnterPolicy {
    /// Enter 请求提交最近表单。
    #[default]
    Submit,
    /// Enter 属于控件自身（例如插入换行或确认候选），不提交表单。
    Ignore,
}

/// 表单登记的一个字段摘要。
///
/// 摘要只保存校验需要的稳定键与事实：必填、当前无效、值状态、禁用与 Enter
/// 策略。字段的完整状态仍由 [`crate::field::FieldState`] 与行为 host 持有；
/// 表单不复制文本、错误文本或焦点。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormEntry<K> {
    key: K,
    required: bool,
    invalid: bool,
    value: FieldValueState,
    disabled: bool,
    enter: EnterPolicy,
}

impl<K> FormEntry<K> {
    /// 以稳定字段键构造摘要：非必填、有效、空值、启用、Enter 提交。
    pub const fn new(key: K) -> Self {
        Self {
            key,
            required: false,
            invalid: false,
            value: FieldValueState::Empty,
            disabled: false,
            enter: EnterPolicy::Submit,
        }
    }

    /// 从字段的公开状态复制校验所需的摘要。
    ///
    /// 字段报告的无效会原样保留；必填空值即使尚未提交尝试，也在表单校验
    /// 时按无效处理。
    pub fn from_field(key: K, state: &FieldState) -> Self {
        Self {
            key,
            required: state.required(),
            invalid: state.is_invalid(),
            value: state.value(),
            disabled: state.is_disabled(),
            enter: EnterPolicy::Submit,
        }
    }

    /// 稳定字段键。
    pub const fn key(&self) -> &K {
        &self.key
    }

    /// 是否必填。
    pub const fn is_required(&self) -> bool {
        self.required
    }

    /// 当前是否无效。
    ///
    /// 禁用字段恒为有效；否则取登记的校验失败，或“必填且值为空”。必填空值
    /// 不依赖字段是否已经提交尝试，提交校验必须没有未尝试的空必填字段。
    pub const fn is_invalid(&self) -> bool {
        !self.disabled
            && (self.invalid || (self.required && matches!(self.value, FieldValueState::Empty)))
    }

    /// 值状态。
    pub const fn value_state(&self) -> FieldValueState {
        self.value
    }

    /// 是否禁用；禁用的字段不进入提交结果，也不阻止提交。
    pub const fn is_disabled(&self) -> bool {
        self.disabled
    }

    /// Enter 策略。
    pub const fn enter(&self) -> EnterPolicy {
        self.enter
    }

    /// 设置必填。
    #[must_use]
    pub fn required(mut self, required: bool) -> Self {
        self.required = required;
        self
    }

    /// 设置校验失败。
    #[must_use]
    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    /// 设置值状态。
    #[must_use]
    pub fn value(mut self, value: FieldValueState) -> Self {
        self.value = value;
        self
    }

    /// 设置禁用。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 设置 Enter 策略。
    #[must_use]
    pub fn enter_policy(mut self, policy: EnterPolicy) -> Self {
        self.enter = policy;
        self
    }
}

/// 一次表单输入事件。
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FormEvent<K> {
    /// 请求提交；按已登记摘要校验全部启用字段。
    Submit,
    /// 请求重置；返回需要适配器重置的字段键。
    Reset,
    /// 请求取消；返回表单当前登记的字段键。
    Cancel,
    /// 焦点字段收到 Enter；按该字段的 Enter 策略决定是否请求提交。
    Enter {
        /// 焦点字段键。
        key: K,
    },
}

/// 表单事件的结果。
///
/// 结果只描述这次请求：模型不保存“提交过”“校验失败”等隐藏状态，字段的
/// 无效、提交尝试与错误可见性仍由字段行为持有。字段键按登记顺序排列。
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FormOutcome<K> {
    /// 提交通过；`fields` 是按登记顺序排列的启用字段键。
    Submitted {
        /// 应提交的启用字段。
        fields: Vec<K>,
    },
    /// 提交被拒绝；`invalid` 按登记顺序列出无效字段，至少一项。
    Rejected {
        /// 无效的启用字段。
        invalid: Vec<K>,
    },
    /// 重置请求；`fields` 是全部已登记字段。
    Reset {
        /// 需要重置的字段。
        fields: Vec<K>,
    },
    /// 取消请求；`fields` 是全部已登记字段。
    Cancelled {
        /// 表单登记的全部字段。
        fields: Vec<K>,
    },
    /// Enter 决策；`submit` 表示适配器应把这次 Enter 交给表单提交。
    Enter {
        /// 是否请求提交。
        submit: bool,
    },
}

impl<K> FormOutcome<K> {
    /// 提交是否通过。
    pub const fn is_submitted(&self) -> bool {
        matches!(self, Self::Submitted { .. })
    }

    /// 拒绝结果里的第一个无效字段；其他结果返回 `None`。
    pub fn first_invalid(&self) -> Option<&K> {
        match self {
            Self::Rejected { invalid } => invalid.first(),
            _ => None,
        }
    }
}

/// 一个表单实例的字段登记与校验模型。
///
/// 模型没有全局注册表、单例或跨表单共享状态：组件为每个表单持有自己的
/// 实例。适配器在提交前用 [`FormEntry::from_field`] 同步字段摘要，再按结果
/// 决定运行提交、聚焦 `first_invalid`，或向字段派发
/// [`FieldEvent::SubmitAttempt`](crate::field::FieldEvent::SubmitAttempt)。
/// 重复键按“原位替换”处理，登记顺序保持稳定。
#[derive(Clone, Debug)]
pub struct FormModel<K> {
    entries: Vec<FormEntry<K>>,
}

impl<K> Default for FormModel<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K> FormModel<K> {
    /// 空表单。
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// 已登记字段摘要，按登记顺序。
    pub fn fields(&self) -> &[FormEntry<K>] {
        &self.entries
    }

    /// 已登记字段数。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 是否没有登记任何字段。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl<K: PartialEq> FormModel<K> {
    /// 以给定摘要初始化；重复键保留第一次出现，后续替换原位条目。
    pub fn with_entries(entries: impl IntoIterator<Item = FormEntry<K>>) -> Self {
        let mut form = Self::new();
        for entry in entries {
            form.set_field(entry);
        }
        form
    }

    /// 按稳定键查找字段摘要。
    pub fn field(&self, key: &K) -> Option<&FormEntry<K>> {
        self.entries.iter().find(|entry| entry.key() == key)
    }

    /// 登记或原位替换一个字段摘要。
    ///
    /// 返回 `true` 表示替换了同键条目；新键追加到末尾。替换不改变该键在
    /// 登记顺序中的位置。
    pub fn set_field(&mut self, entry: FormEntry<K>) -> bool {
        if let Some(existing) = self
            .entries
            .iter_mut()
            .find(|existing| existing.key() == entry.key())
        {
            *existing = entry;
            true
        } else {
            self.entries.push(entry);
            false
        }
    }

    /// 移除一个字段；返回该键是否存在。
    pub fn remove_field(&mut self, key: &K) -> bool {
        let Some(position) = self.entries.iter().position(|entry| entry.key() == key) else {
            return false;
        };
        self.entries.remove(position);
        true
    }
}

impl<K: Clone + PartialEq> FormModel<K> {
    /// 处理一次表单事件。
    ///
    /// `Submit` 只读取已登记摘要：空表单通过；禁用字段既不会让提交失败，也
    /// 不出现在 `Submitted::fields`。`Reset` 与 `Cancel` 不修改模型，返回的
    /// 键供适配器重置字段或结束表单；未知字段上的 `Enter` 不提交。
    pub fn apply(&self, event: FormEvent<K>) -> FormOutcome<K> {
        match event {
            FormEvent::Submit => {
                let invalid: Vec<K> = self
                    .entries
                    .iter()
                    .filter(|entry| entry.is_invalid())
                    .map(|entry| entry.key().clone())
                    .collect();
                if invalid.is_empty() {
                    FormOutcome::Submitted {
                        fields: self
                            .entries
                            .iter()
                            .filter(|entry| !entry.is_disabled())
                            .map(|entry| entry.key().clone())
                            .collect(),
                    }
                } else {
                    FormOutcome::Rejected { invalid }
                }
            }
            FormEvent::Reset => FormOutcome::Reset {
                fields: self
                    .entries
                    .iter()
                    .map(|entry| entry.key().clone())
                    .collect(),
            },
            FormEvent::Cancel => FormOutcome::Cancelled {
                fields: self
                    .entries
                    .iter()
                    .map(|entry| entry.key().clone())
                    .collect(),
            },
            FormEvent::Enter { key } => {
                let submit = self.field(&key).is_some_and(|entry| {
                    !entry.is_disabled() && entry.enter() == EnterPolicy::Submit
                });
                FormOutcome::Enter { submit }
            }
        }
    }
}
