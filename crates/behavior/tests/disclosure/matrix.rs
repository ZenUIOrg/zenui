//! 展开/折叠的基础转移矩阵：多开/单开、禁用、幂等与成员变化。

use zenui_behavior::disclosure::{DisclosureConfig, DisclosureEvent};
use zenui_behavior::kernel::{ChangeReason, Command};

use super::support::{apply, blocked, items, start};

#[test]
fn toggle_opens_and_closes_a_single_item() {
    let (behavior, state) = start(DisclosureConfig::multiple(), items(&["a", "b"]));

    let out = apply(&behavior, &state, DisclosureEvent::Toggle(0));
    assert!(out.changed);
    assert!(out.state.is_open(0));
    assert!(!out.state.is_open(1));
    assert_eq!(
        out.commands,
        vec![Command::Open {
            target: "a",
            reason: ChangeReason::TriggerPress
        }]
    );

    let out = apply(&behavior, &out.state, DisclosureEvent::Toggle(0));
    assert!(out.changed);
    assert!(!out.state.is_open(0));
    assert_eq!(
        out.commands,
        vec![Command::Close {
            target: "a",
            reason: ChangeReason::TriggerPress
        }]
    );
}

#[test]
fn multiple_policy_keeps_siblings_open() {
    let (behavior, state) = start(DisclosureConfig::multiple(), items(&["a", "b", "c"]));

    let out = apply(&behavior, &state, DisclosureEvent::Expand(0));
    let out = apply(&behavior, &out.state, DisclosureEvent::Expand(2));
    assert!(out.state.is_open(0));
    assert!(!out.state.is_open(1));
    assert!(out.state.is_open(2));
    assert_eq!(out.state.open_count(), 2);
    assert_eq!(
        out.commands,
        vec![Command::Open {
            target: "c",
            reason: ChangeReason::TriggerPress
        }]
    );

    let out = apply(&behavior, &out.state, DisclosureEvent::Collapse(0));
    assert!(!out.state.is_open(0));
    assert!(out.state.is_open(2));
    assert_eq!(
        out.commands,
        vec![Command::Close {
            target: "a",
            reason: ChangeReason::TriggerPress
        }]
    );
}

#[test]
fn single_policy_closes_the_previous_item_before_opening() {
    let (behavior, state) = start(DisclosureConfig::single(), items(&["a", "b"]));

    let out = apply(&behavior, &state, DisclosureEvent::Expand(0));
    assert_eq!(
        out.commands,
        vec![Command::Open {
            target: "a",
            reason: ChangeReason::TriggerPress
        }]
    );

    let out = apply(&behavior, &out.state, DisclosureEvent::Expand(1));
    assert!(out.changed);
    assert!(!out.state.is_open(0));
    assert!(out.state.is_open(1));
    assert_eq!(out.state.open_count(), 1);
    assert_eq!(
        out.commands,
        vec![
            Command::Close {
                target: "a",
                reason: ChangeReason::TriggerPress
            },
            Command::Open {
                target: "b",
                reason: ChangeReason::TriggerPress
            }
        ]
    );

    let out = apply(&behavior, &out.state, DisclosureEvent::Toggle(1));
    assert!(!out.state.is_open(1));
    assert_eq!(
        out.commands,
        vec![Command::Close {
            target: "b",
            reason: ChangeReason::TriggerPress
        }]
    );
}

#[test]
fn expand_and_collapse_are_idempotent() {
    let (behavior, state) = start(DisclosureConfig::multiple(), items(&["a"]));

    let out = apply(&behavior, &state, DisclosureEvent::Collapse(0));
    assert!(!out.changed);
    assert!(out.commands.is_empty());

    let out = apply(&behavior, &state, DisclosureEvent::Expand(0));
    let out = apply(&behavior, &out.state, DisclosureEvent::Expand(0));
    assert!(!out.changed);
    assert!(out.commands.is_empty());
    assert!(out.state.is_open(0));
}

#[test]
fn disabled_items_reject_user_intents() {
    let (behavior, state) = start(
        DisclosureConfig::multiple(),
        blocked(&["a", "b"], &[true, false]),
    );

    for event in [
        DisclosureEvent::Toggle(0),
        DisclosureEvent::Expand(0),
        DisclosureEvent::Collapse(0),
    ] {
        let out = apply(&behavior, &state, event);
        assert!(!out.changed);
        assert!(out.commands.is_empty());
        assert!(!out.state.is_open(0));
    }

    let out = apply(&behavior, &state, DisclosureEvent::Expand(1));
    assert!(out.changed);
    assert_eq!(
        out.commands,
        vec![Command::Open {
            target: "b",
            reason: ChangeReason::TriggerPress
        }]
    );
}

#[test]
fn invalid_indices_and_empty_groups_are_ignored() {
    let (behavior, state) = start(DisclosureConfig::multiple(), items(&["a"]));
    for event in [
        DisclosureEvent::Toggle(1),
        DisclosureEvent::Expand(9),
        DisclosureEvent::Collapse(9),
        DisclosureEvent::SetExpanded {
            index: 9,
            expanded: true,
        },
    ] {
        let out = apply(&behavior, &state, event);
        assert!(!out.changed);
        assert!(out.commands.is_empty());
    }

    let (behavior, state) = start(DisclosureConfig::single(), Vec::new());
    let out = apply(&behavior, &state, DisclosureEvent::Toggle(0));
    assert!(!out.changed);
    assert!(out.state.is_empty());
    assert_eq!(out.state.open_count(), 0);
}

#[test]
fn open_indices_follow_logical_order() {
    let (behavior, state) = start(DisclosureConfig::multiple(), items(&["a", "b", "c"]));
    let out = apply(&behavior, &state, DisclosureEvent::Expand(2));
    let out = apply(&behavior, &out.state, DisclosureEvent::Expand(0));
    assert_eq!(out.state.open_indices().collect::<Vec<_>>(), vec![0, 2]);
    assert_eq!(out.state.open_count(), 2);
}

#[test]
fn set_expanded_is_authoritative_and_programmatic() {
    let (behavior, state) = start(DisclosureConfig::multiple(), items(&["a", "b"]));

    let out = apply(
        &behavior,
        &state,
        DisclosureEvent::SetExpanded {
            index: 1,
            expanded: true,
        },
    );
    assert!(out.state.is_open(1));
    assert_eq!(
        out.commands,
        vec![Command::Open {
            target: "b",
            reason: ChangeReason::Imperative
        }]
    );

    let out = apply(
        &behavior,
        &out.state,
        DisclosureEvent::SetExpanded {
            index: 1,
            expanded: false,
        },
    );
    assert!(!out.state.is_open(1));
    assert_eq!(
        out.commands,
        vec![Command::Close {
            target: "b",
            reason: ChangeReason::Imperative
        }]
    );

    let out = apply(
        &behavior,
        &out.state,
        DisclosureEvent::SetExpanded {
            index: 1,
            expanded: false,
        },
    );
    assert!(!out.changed);
    assert!(out.commands.is_empty());
}

#[test]
fn set_expanded_enforces_single_policy() {
    let (behavior, state) = start(DisclosureConfig::single(), items(&["a", "b"]));
    let out = apply(
        &behavior,
        &state,
        DisclosureEvent::SetExpanded {
            index: 0,
            expanded: true,
        },
    );
    let out = apply(
        &behavior,
        &out.state,
        DisclosureEvent::SetExpanded {
            index: 1,
            expanded: true,
        },
    );
    assert!(!out.state.is_open(0));
    assert!(out.state.is_open(1));
    assert_eq!(
        out.commands,
        vec![
            Command::Close {
                target: "a",
                reason: ChangeReason::Imperative
            },
            Command::Open {
                target: "b",
                reason: ChangeReason::Imperative
            }
        ]
    );
}

#[test]
fn items_changed_keeps_open_values_by_index_and_closes_removed_targets() {
    let (behavior, state) = start(DisclosureConfig::multiple(), items(&["a", "b", "c"]));
    let out = apply(&behavior, &state, DisclosureEvent::Expand(1));
    assert!(out.state.is_open(1));

    // 缩短到两项：已展开的下标 1 仍然有效，被移除的下标 2 未展开。
    let out = apply(
        &behavior,
        &out.state,
        DisclosureEvent::ItemsChanged(items(&["a", "b"])),
    );
    assert!(out.state.is_open(1));
    assert_eq!(out.state.len(), 2);
    assert!(out.commands.is_empty());

    // 再缩短到一项：已展开的下标 1 被移除，适配器收到 Close。
    let out = apply(
        &behavior,
        &out.state,
        DisclosureEvent::ItemsChanged(items(&["a"])),
    );
    assert!(!out.state.is_open(0));
    assert_eq!(
        out.commands,
        vec![Command::Close {
            target: "b",
            reason: ChangeReason::Imperative
        }]
    );

    // 增长列表：原有展开值保持，新项默认收起。
    let out = apply(
        &behavior,
        &out.state,
        DisclosureEvent::ItemsChanged(items(&["a", "b", "c"])),
    );
    assert!(!out.state.is_open(0));
    assert!(!out.state.is_open(1));
    assert!(!out.state.is_open(2));
}

#[test]
fn commands_use_targets_not_indices() {
    let (behavior, state) = start(DisclosureConfig::multiple(), items(&["first", "second"]));
    let out = apply(&behavior, &state, DisclosureEvent::Toggle(1));
    assert_eq!(
        out.commands,
        vec![Command::Open {
            target: "second",
            reason: ChangeReason::TriggerPress
        }]
    );
}
