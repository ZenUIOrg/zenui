//! 嵌套 overlay 栈：打开顺序、父子约束、级联关闭与模态查询。

use zenui_behavior::kernel::ChangeReason;
use zenui_behavior::popup::{FocusRestore, PopupEvent, PopupPhase};

use crate::support::{
    assert_phase, close_command, closed, focus_command, open_command, opened, panel, register,
    request_close, request_open, set_open, stack,
};

#[test]
fn open_order_and_topmost_track_the_opening_sequence() {
    let mut stack = stack();
    let first = register(&mut stack, panel("first"));
    let second = register(&mut stack, panel("second"));
    request_open(&mut stack, first);
    request_open(&mut stack, second);

    assert_eq!(stack.open_ids().collect::<Vec<_>>(), vec![first, second]);
    assert_eq!(stack.topmost(), Some(second));

    request_close(&mut stack, second);
    assert_eq!(stack.topmost(), Some(first));
    assert_eq!(stack.open_ids().collect::<Vec<_>>(), vec![first]);

    request_open(&mut stack, second);
    assert_eq!(
        stack.open_ids().collect::<Vec<_>>(),
        vec![first, second],
        "reopening an entry moves it to the top"
    );
}

#[test]
fn children_open_only_while_the_parent_is_open() {
    let mut stack = stack();
    let parent = register(&mut stack, panel("parent"));
    let child = register(&mut stack, panel("child").with_parent(parent));

    let blocked = request_open(&mut stack, child);
    assert!(blocked.is_empty());
    assert_phase(&stack, child, PopupPhase::Closed);

    request_open(&mut stack, parent);
    let opened_child = request_open(&mut stack, child);
    assert_eq!(
        opened_child.commands(),
        &[open_command("child", ChangeReason::TriggerPress)]
    );
    assert_phase(&stack, child, PopupPhase::Open);

    request_close(&mut stack, parent);
    assert_phase(&stack, child, PopupPhase::Closed);

    let reopen_child = set_open(&mut stack, child, true);
    assert!(reopen_child.is_empty(), "a closed parent blocks the child");
    assert_phase(&stack, child, PopupPhase::Closed);
}

#[test]
fn closing_a_parent_cascades_to_children_before_the_parent() {
    let mut stack = stack();
    let parent = register(
        &mut stack,
        panel("parent")
            .with_trigger("parent-trigger")
            .with_focus_restore(FocusRestore::Trigger),
    );
    let child = register(&mut stack, panel("child").with_parent(parent));
    request_open(&mut stack, parent);
    request_open(&mut stack, child);

    let update = request_close(&mut stack, parent);
    assert_eq!(
        update.commands(),
        &[
            close_command("child", ChangeReason::ParentClose),
            close_command("parent", ChangeReason::Imperative),
            focus_command("parent-trigger"),
        ],
        "children close first; only the parent restores focus"
    );
    assert_eq!(
        update.changes(),
        &[
            // 子项的公开原因与它的 Close 命令一致：父层关闭，不是父项那次输入。
            closed(child, ChangeReason::ParentClose),
            closed(parent, ChangeReason::Imperative),
        ]
    );
    assert_eq!(stack.open_ids().count(), 0);
}

#[test]
fn a_cascaded_child_reports_parent_close_not_the_parent_input() {
    let mut stack = stack();
    let parent = register(&mut stack, panel("parent"));
    let child = register(&mut stack, panel("child").with_parent(parent));
    request_open(&mut stack, parent);
    request_open(&mut stack, child);

    let update = stack.apply(PopupEvent::AnchorLost { id: parent });
    assert_eq!(
        update.changes(),
        &[
            closed(child, ChangeReason::ParentClose),
            closed(parent, ChangeReason::AnchorLost),
        ]
    );
}

#[test]
fn nested_escape_closes_one_layer_at_a_time() {
    let mut stack = stack();
    let root = register(&mut stack, panel("root"));
    let menu = register(&mut stack, panel("menu").with_parent(root));
    let submenu = register(&mut stack, panel("submenu").with_parent(menu));
    request_open(&mut stack, root);
    request_open(&mut stack, menu);
    request_open(&mut stack, submenu);

    assert_eq!(stack.topmost(), Some(submenu));
    let update = stack.apply(PopupEvent::Escape);
    assert_eq!(
        update.commands(),
        &[close_command("submenu", ChangeReason::EscapeKey)]
    );
    assert_phase(&stack, menu, PopupPhase::Open);

    let update = stack.apply(PopupEvent::Escape);
    assert_eq!(
        update.commands(),
        &[close_command("menu", ChangeReason::EscapeKey)]
    );
    assert_phase(&stack, root, PopupPhase::Open);

    let update = stack.apply(PopupEvent::Escape);
    assert_eq!(
        update.commands(),
        &[close_command("root", ChangeReason::EscapeKey)]
    );
    assert_eq!(stack.open_ids().count(), 0);
}

#[test]
fn modal_queries_follow_the_open_stack() {
    let mut stack = stack();
    let popover = register(&mut stack, panel("popover"));
    let dialog = register(&mut stack, panel("dialog").with_modal(true));
    request_open(&mut stack, popover);
    assert!(!stack.has_modal());
    assert_eq!(stack.topmost_modal(), None);

    request_open(&mut stack, dialog);
    assert!(stack.has_modal());
    assert_eq!(stack.topmost_modal(), Some(dialog));

    stack.apply(PopupEvent::SetModal {
        id: dialog,
        modal: false,
    });
    assert!(!stack.has_modal());

    stack.apply(PopupEvent::SetModal {
        id: dialog,
        modal: true,
    });
    assert_eq!(stack.topmost_modal(), Some(dialog));
}

#[test]
fn contains_walks_parents_and_stops_at_detached_roots() {
    let mut stack = stack();
    let root = register(&mut stack, panel("root"));
    let child = register(&mut stack, panel("child").with_parent(root));
    let grandchild = register(&mut stack, panel("grandchild").with_parent(child));

    assert!(stack.contains(root, grandchild));
    assert!(stack.contains(child, grandchild));
    assert!(stack.contains(grandchild, grandchild));
    assert!(!stack.contains(grandchild, child));
    assert_eq!(stack.parent(grandchild), Some(child));

    stack.unregister(child);
    assert_eq!(stack.parent(grandchild), None);
    assert!(!stack.contains(root, grandchild));
    assert!(stack.contains(grandchild, grandchild));
}

#[test]
fn unregistering_a_parent_reparents_children_without_commands() {
    let mut stack = stack();
    let parent = register(&mut stack, panel("parent"));
    let child = register(&mut stack, panel("child").with_parent(parent));
    request_open(&mut stack, parent);
    request_open(&mut stack, child);

    assert!(stack.unregister(parent));
    assert_eq!(stack.state(parent), None);
    assert_eq!(stack.parent(child), None);
    assert_phase(&stack, child, PopupPhase::Open);
    assert_eq!(stack.topmost(), Some(child));
    assert!(!stack.unregister(parent));
    assert_eq!(
        stack.apply(PopupEvent::Escape).commands(),
        &[close_command("child", ChangeReason::EscapeKey)],
        "the detached child remains a root entry"
    );
}

#[test]
fn opening_a_child_after_a_parent_close_is_a_noop() {
    let mut stack = stack();
    let parent = register(&mut stack, panel("parent"));
    let child = register(&mut stack, panel("child").with_parent(parent));
    request_open(&mut stack, parent);
    request_open(&mut stack, child);
    request_close(&mut stack, parent);

    let update = request_open(&mut stack, child);
    assert!(update.is_empty());
    assert_phase(&stack, child, PopupPhase::Closed);
    assert_eq!(stack.open_ids().count(), 0);
}

#[test]
fn a_reopened_parent_starts_a_fresh_child_stack() {
    let mut stack = stack();
    let parent = register(&mut stack, panel("parent"));
    let child = register(&mut stack, panel("child").with_parent(parent));
    request_open(&mut stack, parent);
    request_open(&mut stack, child);
    request_close(&mut stack, parent);
    request_open(&mut stack, parent);

    let update = request_open(&mut stack, child);
    assert_eq!(
        update.commands(),
        &[open_command("child", ChangeReason::TriggerPress)]
    );
    assert_eq!(update.changes(), &[opened(child)]);
    assert_eq!(stack.open_ids().collect::<Vec<_>>(), vec![parent, child]);
}
