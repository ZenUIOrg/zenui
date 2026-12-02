//! roving 集成测试的共享构造器与一步过渡结果。

use std::time::Duration;

use zenui_behavior::kernel::{Behavior, Command};
use zenui_behavior::roving::{RovingBehavior, RovingConfig, RovingEvent, RovingItem, RovingState};

pub type TestCommand = Command<&'static str>;
pub type TestBehavior = RovingBehavior<&'static str>;
pub type TestState = RovingState<&'static str>;

/// 启用成员；目标与显示文本相同。
pub fn items(targets: &[&'static str]) -> Vec<RovingItem<&'static str>> {
    targets
        .iter()
        .map(|target| RovingItem::new(*target, *target))
        .collect()
}

/// 按禁用矩阵构造成员；目标与显示文本相同。
pub fn blocked(targets: &[&'static str], disabled: &[bool]) -> Vec<RovingItem<&'static str>> {
    targets
        .iter()
        .zip(disabled)
        .map(|(target, disabled)| RovingItem::with_disabled(*target, *target, *disabled))
        .collect()
}

/// 目标与显示文本分开的成员，用来验证命令带的是目标而不是标签。
pub fn labeled(entries: &[(&'static str, &'static str)]) -> Vec<RovingItem<&'static str>> {
    entries
        .iter()
        .map(|(target, label)| RovingItem::new(*target, *label))
        .collect()
}

/// 构造行为与初始状态。
pub fn start(
    config: RovingConfig,
    items: Vec<RovingItem<&'static str>>,
) -> (TestBehavior, TestState) {
    let behavior = RovingBehavior::new(config, items);
    let state = behavior.initial();
    (behavior, state)
}

/// 派发前的 typeahead 文本事件；`at_ms` 是注入时钟读数。
pub fn text(text: &str, at_ms: u64) -> RovingEvent<&'static str> {
    RovingEvent::Text {
        text: text.to_owned(),
        now: Duration::from_millis(at_ms),
    }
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
    event: RovingEvent<&'static str>,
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
