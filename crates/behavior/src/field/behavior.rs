//! 字段行为定义、类型化命令与状态转移。

use crate::kernel::{Behavior, Transition};

use super::state::{FieldEvent, FieldPoliteness, FieldState, FieldValueState};
use super::targets::{FieldConfigError, FieldPart, FieldTargets};

/// 字段行为输出的一条命令。
///
/// `Announce` 是错误实时区域的适配器钩子，不是第二套播报实现：它表示错误
/// 从不可见变为可见，适配器必须确保 error 元素以对应优先级的已提交角色
/// （`alert`/`status`）呈现。文本变化本身由已提交快照的实时区域差分播报；
/// 适配器持续挂载错误元素时不应为同一次文本变化重复播报。
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FieldCommand<T> {
    /// 错误变为可见；`target` 是错误元素，`politeness` 决定 live-region 角色。
    Announce {
        /// 错误元素目标。
        target: T,
        /// 播报优先级；映射到 `alert` 或 `status`。
        politeness: FieldPoliteness,
    },
}

impl<T> FieldCommand<T> {
    /// 命令目标：错误元素。
    pub fn target(&self) -> &T {
        match self {
            Self::Announce { target, .. } => target,
        }
    }

    /// 播报优先级。
    pub const fn politeness(&self) -> FieldPoliteness {
        match self {
            Self::Announce { politeness, .. } => *politeness,
        }
    }
}

/// 一个字段的语义行为定义。
///
/// `T` 是命令与关系目标；生产代码通常是
/// [`ElementRef`](zenui_runtime::ElementRef)。定义持有配置与目标，状态由
/// [`BehaviorHost`](crate::kernel::BehaviorHost) 按实例保存。
///
/// 适配器把行为状态投影到控件：
///
/// - `label`/`description` 目标经 [`FieldTargets::relations`] 成为
///   `labelled-by`/`described-by`，UIA 名称与 HelpText 从已提交目标文本派生；
/// - `required`、`invalid`、`read-only` 是类型化语义状态，`disabled` 是数据
///   属性；UIA 分别发布 IsRequiredForForm、IsDataValidForForm、
///   RangeValueIsReadOnly 与 IsEnabled；
/// - `error` 元素按 [`FieldCommand::Announce`] 的优先级呈现为实时区域。
#[derive(Clone, Debug)]
pub struct Field<T> {
    control: T,
    targets: FieldTargets<T>,
    required: bool,
    disabled: bool,
    read_only: bool,
    value: FieldValueState,
    invalid: bool,
    politeness: FieldPoliteness,
}

impl<T: PartialEq> Field<T> {
    /// 以控件目标与可选关系目标构造字段。
    ///
    /// # Errors
    ///
    /// 两个角色引用同一个目标时返回 [`FieldConfigError::DuplicateTarget`]：
    /// 名称、描述与错误必须由不同元素承担，否则已提交关系会指向同一
    /// NodeId，读屏语义互相覆盖。
    pub fn new(control: T, targets: FieldTargets<T>) -> Result<Self, FieldConfigError> {
        let mut seen: Vec<(FieldPart, &T)> = vec![(FieldPart::Control, &control)];
        for (part, target) in [
            (FieldPart::Label, targets.label_target()),
            (FieldPart::Description, targets.description_target()),
            (FieldPart::Error, targets.error_target()),
        ] {
            let Some(target) = target else {
                continue;
            };
            if let Some((first, _)) = seen.iter().find(|(_, seen)| *seen == target) {
                return Err(FieldConfigError::DuplicateTarget {
                    first: *first,
                    second: part,
                });
            }
            seen.push((part, target));
        }
        Ok(Self {
            control,
            targets,
            required: false,
            disabled: false,
            read_only: false,
            value: FieldValueState::Empty,
            invalid: false,
            politeness: FieldPoliteness::default(),
        })
    }
}

impl<T> Field<T> {
    /// 初始必填状态；默认非必填。
    #[must_use]
    pub fn required(mut self, required: bool) -> Self {
        self.required = required;
        self
    }

    /// 初始禁用状态；默认启用。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 初始只读状态；默认可编辑。
    #[must_use]
    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// 初始值状态；默认空。
    #[must_use]
    pub fn value(mut self, value: FieldValueState) -> Self {
        self.value = value;
        self
    }

    /// 初始校验失败状态；默认有效。
    ///
    /// 必填空值不在这里判定：它只在运行中的提交尝试后让字段无效。
    #[must_use]
    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    /// 错误实时区域的播报优先级；默认立即播报。
    #[must_use]
    pub fn error_politeness(mut self, politeness: FieldPoliteness) -> Self {
        self.politeness = politeness;
        self
    }

    /// 字段控件目标。
    pub fn control(&self) -> &T {
        &self.control
    }

    /// 已配置的关系与错误目标。
    pub fn targets(&self) -> &FieldTargets<T> {
        &self.targets
    }

    /// 构造配置对应的初始状态；[`Behavior::initial`] 返回同一值。
    pub fn initial_state(&self) -> FieldState {
        FieldState::new(
            self.required,
            self.invalid,
            false,
            self.disabled,
            self.read_only,
            self.value,
        )
    }
}

impl<T: Clone + 'static> Behavior for Field<T> {
    type State = FieldState;
    type Event = FieldEvent;
    type Command = FieldCommand<T>;

    fn initial(&self) -> Self::State {
        self.initial_state()
    }

    fn transition(
        &self,
        state: &Self::State,
        event: Self::Event,
    ) -> Transition<Self::State, Self::Command, Self::Event> {
        // 重置是静默回到构造配置：错误可能从可见变为不可见或相反，但重置
        // 不是一次新的错误，不产生播报。
        if matches!(event, FieldEvent::Reset) {
            let initial = self.initial_state();
            return if initial == *state {
                Transition::stay()
            } else {
                Transition::to(initial)
            };
        }
        let next = match event {
            FieldEvent::SetRequired(required) => state.with_required(required),
            FieldEvent::SetDisabled(disabled) => state.with_disabled(disabled),
            FieldEvent::SetReadOnly(read_only) => state.with_read_only(read_only),
            FieldEvent::SetValue(value) => state.with_value(value),
            FieldEvent::SetInvalid(invalid) => state.with_invalid(invalid),
            FieldEvent::SubmitAttempt => state.with_attempted(true),
            FieldEvent::Reset => unreachable!("reset is handled above"),
        };
        if *state == next {
            return Transition::stay();
        }
        let mut transition = Transition::to(next);
        // 只有“错误从不可见变为可见”产生播报；隐藏、重复无效与禁用期间
        // 的状态变化都不播报。错误元素缺失时字段仍可无效，但没有可呈报的
        // 实时区域目标，因此不产生命令。
        if !state.is_invalid()
            && next.is_invalid()
            && let Some(target) = self.targets.error_target()
        {
            transition = transition.with_command(FieldCommand::Announce {
                target: target.clone(),
                politeness: self.politeness,
            });
        }
        transition
    }
}
