//! disclosure 集成测试的共享构造器与一步过渡结果。

use zenui_behavior::disclosure::{
    DisclosureBehavior, DisclosureConfig, DisclosureEvent, DisclosureItem, DisclosureState,
};
use zenui_behavior::kernel::{Behavior, Command};

pub type TestBehavior = DisclosureBehavior<&'static str>;
pub type TestState = DisclosureState<&'static str>;
pub type TestCommand = Command<&'static str>;

/// 启用成员；目标与显示文本相同。
pub fn items(targets: &[&'static str]) -> Vec<DisclosureItem<&'static str>> {
    targets
        .iter()
        .map(|target| DisclosureItem::new(*target))
        .collect()
}

/// 按禁用矩阵构造成员。
pub fn blocked(targets: &[&'static str], disabled: &[bool]) -> Vec<DisclosureItem<&'static str>> {
    targets
        .iter()
        .zip(disabled)
        .map(|(target, disabled)| DisclosureItem::with_disabled(*target, *disabled))
        .collect()
}

/// 构造行为与初始状态。
pub fn start(
    config: DisclosureConfig,
    items: Vec<DisclosureItem<&'static str>>,
) -> (TestBehavior, TestState) {
    let behavior = DisclosureBehavior::new(config, items);
    let state = behavior.initial();
    (behavior, state)
}

/// 一步过渡后的状态、命令与是否替换了状态。
pub struct Outcome {
    pub state: TestState,
    pub commands: Vec<TestCommand>,
    pub changed: bool,
}

/// 在给定状态上应用一个事件。
pub fn apply(
    behavior: &TestBehavior,
    state: &TestState,
    event: DisclosureEvent<&'static str>,
) -> Outcome {
    let transition = behavior.transition(state, event);
    let changed = transition.next_state().is_some();
    let state = transition
        .next_state()
        .cloned()
        .unwrap_or_else(|| state.clone());
    Outcome {
        state,
        commands: transition.commands().to_vec(),
        changed,
    }
}
