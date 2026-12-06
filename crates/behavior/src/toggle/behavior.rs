//! 勾选行为定义：把激活、请求与同步映射成状态和命令。

use crate::kernel::{Behavior, ChangeReason, Command, Transition};

use super::{ToggleConfig, ToggleEvent, ToggleOwnership, ToggleState, ToggleValue};

type ToggleTransition<T> = Transition<ToggleState<T>, Command<T>, ToggleEvent>;

/// 复选框与开关共享的勾选行为。
///
/// 定义持有配置、命令目标与初始值；实例状态由
/// [`BehaviorHost`](crate::kernel::BehaviorHost) 持有，组件适配器也可以
/// 直接对状态调用 [`Behavior::transition`] 并把结果写进本地 signal。
///
/// 每次被接受的用户意图最多产生一条
/// [`Command::Activate`](crate::kernel::Command::Activate) 与一次状态替换。
/// 受控模式下命令携带的是一次待同步提案，适配器读取
/// [`ToggleState::pending`] 拿到目标值；父级调用 `SetValue` 后提案清除。
/// 相同提案的重复请求不再产生命令，因此“父级尚未回写”不会造成重复回调。
pub struct ToggleBehavior<T> {
    target: T,
    config: ToggleConfig,
    initial: ToggleValue,
}

impl<T> ToggleBehavior<T> {
    /// 以 `Off` 初始值构造行为。
    pub fn new(config: ToggleConfig, target: T) -> Self {
        Self {
            target,
            config,
            initial: ToggleValue::Off,
        }
    }

    /// 以指定初始值构造行为；开关上的 `Mixed` 退化为 `Off`。
    pub fn with_value(config: ToggleConfig, target: T, initial: ToggleValue) -> Self {
        let initial = if config.kind.allows(initial) {
            initial
        } else {
            ToggleValue::Off
        };
        Self {
            target,
            config,
            initial,
        }
    }

    /// 行为配置。
    pub const fn config(&self) -> &ToggleConfig {
        &self.config
    }

    /// 初始值。
    pub const fn initial_value(&self) -> ToggleValue {
        self.initial
    }

    fn controlled(&self) -> bool {
        self.config.ownership == ToggleOwnership::Controlled
    }
}

impl<T: Clone + 'static> Behavior for ToggleBehavior<T> {
    type State = ToggleState<T>;
    type Event = ToggleEvent;
    type Command = Command<T>;

    fn initial(&self) -> Self::State {
        ToggleState::new(
            self.target.clone(),
            self.initial,
            self.config.enabled,
            self.config.read_only,
        )
    }

    fn transition(&self, state: &Self::State, event: Self::Event) -> ToggleTransition<T> {
        // 状态自带的启用/只读是最近一次投影；配置只提供初始值。适配器在
        // 事件前用 SetEnabled/SetReadOnly 同步动态 props。
        match event {
            ToggleEvent::Activate => {
                if !state.can_activate() {
                    return Transition::stay();
                }
                self.request(state, state.value().next())
            }
            ToggleEvent::Request(value) => {
                if !state.can_activate() || !self.config.kind.allows(value) {
                    return Transition::stay();
                }
                self.request(state, value)
            }
            ToggleEvent::SetValue(value) => {
                if !self.config.kind.allows(value) {
                    return Transition::stay();
                }
                if state.value() == value && state.pending().is_none() {
                    return Transition::stay();
                }
                Transition::to(state.clone().commit(value))
            }
            ToggleEvent::SetEnabled(enabled) => {
                if enabled == state.is_enabled() {
                    return Transition::stay();
                }
                Transition::to(state.clone().with_enabled(enabled))
            }
            ToggleEvent::SetReadOnly(read_only) => {
                if read_only == state.is_read_only() {
                    return Transition::stay();
                }
                Transition::to(state.clone().with_read_only(read_only))
            }
        }
    }
}

impl<T: Clone> ToggleBehavior<T> {
    /// 记录一次被接受的目标值。
    fn request(&self, state: &ToggleState<T>, value: ToggleValue) -> ToggleTransition<T> {
        let mut next = state.clone();
        if self.controlled() {
            // 已提交的相同值或相同的待同步提案都不再产生边沿：前者没有
            // 语义变化，后者会让同一次未确认的请求重复回调。
            if state.pending() == Some(value)
                || (state.pending().is_none() && state.value() == value)
            {
                return Transition::stay();
            }
            next = next.request(value);
        } else {
            if state.value() == value {
                return Transition::stay();
            }
            next = next.commit(value);
        }
        Transition::to(next).with_command(Command::Activate {
            target: self.target.clone(),
            reason: ChangeReason::Press,
        })
    }
}
