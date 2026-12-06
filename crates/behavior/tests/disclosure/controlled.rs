//! 受控展开值：请求/同步边界、去重与单开提案。

use zenui_behavior::disclosure::{DisclosureConfig, DisclosureEvent, DisclosureOwnership};
use zenui_behavior::kernel::{ChangeReason, Command};

use super::support::{apply, blocked, items, start};

fn controlled(config: DisclosureConfig) -> DisclosureConfig {
    config.ownership(DisclosureOwnership::Controlled)
}

#[test]
fn expand_request_waits_for_the_parent_sync() {
    let (behavior, state) = start(controlled(DisclosureConfig::multiple()), items(&["a"]));

    let out = apply(&behavior, &state, DisclosureEvent::Expand(0));
    assert!(out.changed);
    assert!(!out.state.is_open(0), "a request is not a committed value");
    assert_eq!(out.state.pending(0), Some(true));
    assert_eq!(
        out.commands,
        vec![Command::Open {
            target: "a",
            reason: ChangeReason::TriggerPress
        }]
    );

    let out = apply(
        &behavior,
        &out.state,
        DisclosureEvent::SetExpanded {
            index: 0,
            expanded: true,
        },
    );
    assert!(out.state.is_open(0));
    assert_eq!(out.state.pending(0), None);
    assert!(
        out.commands.is_empty(),
        "the sync confirms a request that already produced a command"
    );
}

#[test]
fn repeated_requests_are_deduplicated() {
    let (behavior, state) = start(controlled(DisclosureConfig::multiple()), items(&["a"]));
    let out = apply(&behavior, &state, DisclosureEvent::Expand(0));
    let out = apply(&behavior, &out.state, DisclosureEvent::Expand(0));
    assert!(!out.changed);
    assert!(out.commands.is_empty());
    assert_eq!(out.state.pending(0), Some(true));
}

#[test]
fn collapse_withdraws_an_unsynchronized_expand_request() {
    let (behavior, state) = start(controlled(DisclosureConfig::multiple()), items(&["a"]));
    let out = apply(&behavior, &state, DisclosureEvent::Expand(0));
    let out = apply(&behavior, &out.state, DisclosureEvent::Collapse(0));
    assert!(out.changed);
    assert_eq!(out.state.pending(0), None);
    assert!(!out.state.is_open(0));
    assert!(
        out.commands.is_empty(),
        "the parent never committed the expand request"
    );
}

#[test]
fn close_request_produces_one_command_and_the_sync_is_silent() {
    let (behavior, state) = start(controlled(DisclosureConfig::multiple()), items(&["a"]));
    let out = apply(&behavior, &state, DisclosureEvent::Expand(0));
    let out = apply(
        &behavior,
        &out.state,
        DisclosureEvent::SetExpanded {
            index: 0,
            expanded: true,
        },
    );

    let out = apply(&behavior, &out.state, DisclosureEvent::Collapse(0));
    assert!(
        out.state.is_open(0),
        "the committed value waits for the parent"
    );
    assert_eq!(out.state.pending(0), Some(false));
    assert_eq!(
        out.commands,
        vec![Command::Close {
            target: "a",
            reason: ChangeReason::TriggerPress
        }]
    );

    let out = apply(
        &behavior,
        &out.state,
        DisclosureEvent::SetExpanded {
            index: 0,
            expanded: false,
        },
    );
    assert!(!out.state.is_open(0));
    assert_eq!(out.state.pending(0), None);
    assert!(out.commands.is_empty());

    let out = apply(
        &behavior,
        &out.state,
        DisclosureEvent::SetExpanded {
            index: 0,
            expanded: false,
        },
    );
    assert!(!out.changed);
    assert!(out.commands.is_empty());
}

#[test]
fn sync_open_cancels_a_pending_close() {
    let (behavior, state) = start(controlled(DisclosureConfig::multiple()), items(&["a"]));
    let out = apply(&behavior, &state, DisclosureEvent::Expand(0));
    let out = apply(
        &behavior,
        &out.state,
        DisclosureEvent::SetExpanded {
            index: 0,
            expanded: true,
        },
    );
    let out = apply(&behavior, &out.state, DisclosureEvent::Collapse(0));
    assert_eq!(out.state.pending(0), Some(false));

    let out = apply(
        &behavior,
        &out.state,
        DisclosureEvent::SetExpanded {
            index: 0,
            expanded: true,
        },
    );
    assert!(out.state.is_open(0));
    assert_eq!(out.state.pending(0), None);
    assert!(out.commands.is_empty());
}

#[test]
fn single_policy_requests_closing_the_other_committed_item() {
    let (behavior, state) = start(controlled(DisclosureConfig::single()), items(&["a", "b"]));
    let out = apply(
        &behavior,
        &state,
        DisclosureEvent::SetExpanded {
            index: 0,
            expanded: true,
        },
    );
    assert!(out.state.is_open(0));
    assert!(out.commands.is_empty());

    let out = apply(&behavior, &out.state, DisclosureEvent::Expand(1));
    assert!(
        out.state.is_open(0),
        "the committed sibling stays open until the parent syncs"
    );
    assert!(!out.state.is_open(1));
    assert_eq!(out.state.pending(0), Some(false));
    assert_eq!(out.state.pending(1), Some(true));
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

    let out = apply(
        &behavior,
        &out.state,
        DisclosureEvent::SetExpanded {
            index: 0,
            expanded: false,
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
    assert_eq!(out.state.open_count(), 1);
    assert!(out.commands.is_empty());
}

#[test]
fn single_policy_sync_closes_the_other_item_and_reports_it() {
    let (behavior, state) = start(controlled(DisclosureConfig::single()), items(&["a", "b"]));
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
        vec![Command::Close {
            target: "a",
            reason: ChangeReason::Imperative
        }],
        "only the sibling closed by policy needs a command"
    );
}

#[test]
fn authoritative_sync_opens_a_disabled_item() {
    let (behavior, state) = start(
        controlled(DisclosureConfig::multiple()),
        blocked(&["a"], &[true]),
    );
    let out = apply(&behavior, &state, DisclosureEvent::Expand(0));
    assert!(!out.changed);
    assert!(out.commands.is_empty());

    let out = apply(
        &behavior,
        &out.state,
        DisclosureEvent::SetExpanded {
            index: 0,
            expanded: true,
        },
    );
    assert!(out.state.is_open(0));
    assert!(!out.state.is_enabled(0));
    assert!(out.commands.is_empty());
}

#[test]
fn items_changed_reports_removed_open_and_pending_targets() {
    let (behavior, state) = start(controlled(DisclosureConfig::multiple()), items(&["a", "b"]));
    let out = apply(
        &behavior,
        &state,
        DisclosureEvent::SetExpanded {
            index: 1,
            expanded: true,
        },
    );
    let out = apply(
        &behavior,
        &out.state,
        DisclosureEvent::ItemsChanged(items(&["a"])),
    );
    assert_eq!(
        out.commands,
        vec![Command::Close {
            target: "b",
            reason: ChangeReason::Imperative
        }]
    );
    assert_eq!(out.state.len(), 1);
    assert!(!out.state.is_open(0));

    let (behavior, state) = start(controlled(DisclosureConfig::multiple()), items(&["a", "b"]));
    let out = apply(&behavior, &state, DisclosureEvent::Expand(1));
    let out = apply(
        &behavior,
        &out.state,
        DisclosureEvent::ItemsChanged(items(&["a"])),
    );
    assert_eq!(
        out.commands,
        vec![Command::Close {
            target: "b",
            reason: ChangeReason::Imperative
        }]
    );
    assert_eq!(out.state.len(), 1);
    assert_eq!(out.state.pending(0), None);
}
