//! stale 标识与失效焦点目标：未知 id、注销、未知父项与显式错误。

use std::cell::Cell;
use std::rc::Rc;

use zenui_behavior::kernel::{ChangeReason, Command, CommandError, CommandTarget};
use zenui_behavior::popup::{
    FocusRestore, PopupConfig, PopupError, PopupEvent, PopupId, PopupStack,
};
use zenui_runtime::ElementRefError;

use crate::support::{panel, register, request_open, stack};

/// 带存活标记的焦点目标；用于验证失效目标得到显式错误而不是回退。
#[derive(Clone, Debug)]
struct SlotTarget {
    live: Rc<Cell<bool>>,
}

impl SlotTarget {
    fn new() -> Self {
        Self {
            live: Rc::new(Cell::new(true)),
        }
    }
}

impl CommandTarget for SlotTarget {
    fn focus(&self) -> Result<(), CommandError> {
        if self.live.get() {
            Ok(())
        } else {
            Err(CommandError::Failed(ElementRefError::Stale))
        }
    }
}

fn stale_id() -> PopupId {
    let mut stack = stack();
    let id = register(&mut stack, panel("transient"));
    assert!(stack.unregister(id));
    id
}

#[test]
fn unknown_and_unregistered_ids_are_stale_for_every_id_event() {
    let mut stack = stack();
    let id = stale_id();
    let phantom = PopupEvent::AnchorLost { id };
    assert!(stack.apply(phantom).is_empty());
    assert!(
        stack
            .apply(PopupEvent::RequestOpen {
                id,
                reason: ChangeReason::TriggerPress,
            })
            .is_empty()
    );
    assert!(
        stack
            .apply(PopupEvent::RequestClose {
                id,
                reason: ChangeReason::Imperative,
            })
            .is_empty()
    );
    assert!(
        stack
            .apply(PopupEvent::SetOpen {
                id,
                open: true,
                reason: ChangeReason::Imperative,
            })
            .is_empty()
    );
    assert!(
        stack
            .apply(PopupEvent::SetDisabled { id, disabled: true })
            .is_empty()
    );
    assert!(
        stack
            .apply(PopupEvent::SetModal { id, modal: true })
            .is_empty()
    );
    assert!(
        stack
            .apply(PopupEvent::AnchorVisibility { id, visible: false })
            .is_empty()
    );
    assert!(stack.apply(PopupEvent::TriggerUnmounted { id }).is_empty());
    assert!(stack.apply(PopupEvent::EnterFinished { id }).is_empty());
    assert!(stack.apply(PopupEvent::ExitFinished { id }).is_empty());

    assert_eq!(stack.state(id), None);
    assert!(!stack.is_registered(id));
    assert!(!stack.is_open(id));
    assert!(stack.config(id).is_none());
    assert!(stack.trigger(id).is_none());
    assert_eq!(stack.parent(id), None);
    assert!(!stack.contains(id, id));
    assert!(!stack.unregister(id));
}

#[test]
fn ids_are_never_reused_after_unregister() {
    let mut stack = stack();
    let first = register(&mut stack, panel("first"));
    stack.unregister(first);
    let second = register(&mut stack, panel("second"));
    assert_ne!(first, second);
    assert!(first < second, "ids are monotonic");

    let update = stack.apply(PopupEvent::RequestOpen {
        id: first,
        reason: ChangeReason::TriggerPress,
    });
    assert!(update.is_empty());
    assert_eq!(
        stack.state(second),
        Some(zenui_behavior::popup::PopupPhase::Closed)
    );
}

#[test]
fn an_unknown_parent_is_rejected_at_registration() {
    let mut stack = stack();
    let parent = register(&mut stack, panel("parent"));
    stack.unregister(parent);
    let error = stack
        .register(panel("child").with_parent(parent))
        .expect_err("unknown parent");
    assert_eq!(error, PopupError::UnknownParent(parent));
}

#[test]
fn a_stale_restore_target_reports_an_explicit_error() {
    let mut stack = PopupStack::new();
    let target = SlotTarget::new();
    let id = stack
        .register(
            PopupConfig::new(target.clone())
                .with_trigger(target.clone())
                .with_focus_restore(FocusRestore::Trigger),
        )
        .expect("register");
    stack.apply(PopupEvent::RequestOpen {
        id,
        reason: ChangeReason::TriggerPress,
    });
    let update = stack.apply(PopupEvent::Escape);
    let focus = update
        .into_commands()
        .into_iter()
        .find_map(|command| match command {
            Command::Focus(target) => Some(target),
            _ => None,
        })
        .expect("the restore command");

    // 模型无法读元素身份；失效由 ElementRef 在应用时显式报告，不回退到相邻元素。
    focus.live.set(false);
    let error = Command::Focus(focus).apply().expect_err("stale focus");
    assert_eq!(error, CommandError::Failed(ElementRefError::Stale));
}

#[test]
fn an_unmounted_trigger_produces_no_restore_command() {
    let mut stack = PopupStack::new();
    let target = SlotTarget::new();
    let id = stack
        .register(
            PopupConfig::new(target.clone())
                .with_trigger(target.clone())
                .with_focus_restore(FocusRestore::Trigger),
        )
        .expect("register");
    stack.apply(PopupEvent::RequestOpen {
        id,
        reason: ChangeReason::TriggerPress,
    });
    stack.apply(PopupEvent::TriggerUnmounted { id });
    assert!(stack.trigger(id).is_none());

    stack.apply(PopupEvent::RequestOpen {
        id,
        reason: ChangeReason::TriggerPress,
    });
    let update = stack.apply(PopupEvent::Escape);
    let commands = update.commands();
    assert!(
        !commands
            .iter()
            .any(|command| matches!(command, Command::Focus(_))),
        "no focus command may target a cleared trigger: {commands:?}"
    );
}

#[test]
fn stale_hits_are_treated_as_page_presses() {
    let mut stack = stack();
    let live = register(&mut stack, panel("live"));
    request_open(&mut stack, live);
    let transient = register(&mut stack, panel("transient"));
    stack.unregister(transient);

    let outside = stack.apply(PopupEvent::OutsidePress {
        hit: Some(transient),
    });
    assert_eq!(
        outside.changes(),
        &[crate::support::closed(
            live,
            zenui_behavior::popup::DismissReason::OutsidePress
        )]
    );
}
