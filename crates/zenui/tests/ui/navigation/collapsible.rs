//! `Collapsible` 的结构、键盘、禁用、受控与 UIA 矩阵。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui::prelude::*;
use zenui::style::vocabulary::Role;
use zenui::ui::{Collapsible, CollapsibleOpen, CollapsibleOptions};

use super::support::{
    alt_key, by_role, child_icon_name, click_pointer, label_id, only_role, role_label, snapshot,
    state, texts,
};

type ChangeLog = Rc<RefCell<Vec<bool>>>;

fn log() -> ChangeLog {
    Rc::new(RefCell::new(Vec::new()))
}

fn mount_collapsible(
    open: CollapsibleOpen,
    options: CollapsibleOptions,
    log: ChangeLog,
    runs: Rc<Cell<u32>>,
) -> Runtime {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let on_change = {
                let log = Rc::clone(&log);
                move |open: bool| log.borrow_mut().push(open)
            };
            let content = {
                let runs = Rc::clone(&runs);
                move || -> MountResult<MountPlan> {
                    runs.set(runs.get() + 1);
                    view! { <text>"details body"</text> }
                }
            };
            view! {
                <Collapsible
                    label="Details"
                    open={open}
                    on_change={on_change}
                    options={options}
                    content={content}
                />
            }
        })
        .expect("mount");
    runtime
}

#[test]
fn a_trigger_owns_expanded_state_and_mounts_content_lazily() {
    let log = log();
    let runs = Rc::new(Cell::new(0));
    let mut runtime = mount_collapsible(
        CollapsibleOpen::from(false),
        CollapsibleOptions::default().access_key('d'),
        Rc::clone(&log),
        Rc::clone(&runs),
    );
    let presenting = snapshot(&runtime);
    let trigger = role_label(&presenting, Role::Button, "Details");
    assert!(trigger.semantics().focusable());
    assert!(trigger.semantics().has_action(SnapshotAction::Click));
    assert!(
        trigger.semantics().has_action(SnapshotAction::Change),
        "ExpandCollapse writes reach the trigger through change"
    );
    assert_eq!(state(trigger, SnapshotState::Expanded), Some(false));
    assert_eq!(child_icon_name(trigger).as_deref(), Some("chevron-down"));
    assert!(by_role(&presenting, Role::Group).is_empty());
    assert_eq!(runs.get(), 0, "closed content never runs its factory");

    let trigger_id = trigger.id();
    click_pointer(&mut runtime, trigger_id, 0);
    assert_eq!(*log.borrow(), [true], "one gesture emits once");
    assert_eq!(runs.get(), 1);
    let presenting = snapshot(&runtime);
    let trigger = role_label(&presenting, Role::Button, "Details");
    assert_eq!(state(trigger, SnapshotState::Expanded), Some(true));
    assert_eq!(child_icon_name(trigger).as_deref(), Some("chevron-up"));
    let panel = only_role(&presenting, Role::Group);
    assert_eq!(
        panel
            .semantics()
            .relations()
            .and_then(|relations| relations.labelled_by()),
        Some(trigger.id())
    );
    assert_eq!(
        trigger
            .semantics()
            .relations()
            .and_then(|relations| relations.controls()),
        Some(panel.id())
    );
    assert_eq!(texts(panel), vec!["details body"]);

    click_pointer(&mut runtime, trigger_id, 200);
    assert_eq!(*log.borrow(), [true, false]);
    let presenting = snapshot(&runtime);
    assert!(by_role(&presenting, Role::Group).is_empty());
    assert_eq!(
        runs.get(),
        1,
        "collapse unmounts without rerunning the factory"
    );

    click_pointer(&mut runtime, trigger_id, 400);
    assert_eq!(*log.borrow(), [true, false, true]);
    assert_eq!(runs.get(), 2, "re-expanding mounts fresh content");
}

#[test]
fn keyboard_and_the_declared_mnemonic_toggle_once_each() {
    let log = log();
    let runs = Rc::new(Cell::new(0));
    let mut runtime = mount_collapsible(
        CollapsibleOpen::from(false),
        CollapsibleOptions::default().access_key('d'),
        Rc::clone(&log),
        runs,
    );
    let trigger = label_id(&runtime, "Details");
    runtime.focus_node(trigger).expect("focus the trigger");

    runtime.keydown_node(trigger, Key::Enter).expect("enter");
    runtime.keydown_node(trigger, Key::Space).expect("space");
    assert_eq!(*log.borrow(), [true, false]);

    alt_key(&mut runtime, trigger, 'd');
    assert_eq!(*log.borrow(), [true, false, true]);
    assert_eq!(
        runtime
            .focused()
            .as_ref()
            .and_then(|focus| focus.label.clone()),
        Some("Details".to_owned()),
        "mnemonic activation does not move focus"
    );
}

#[test]
fn uia_expand_collapse_writes_use_the_change_action() {
    let log = log();
    let runs = Rc::new(Cell::new(0));
    let mut runtime = mount_collapsible(
        CollapsibleOpen::from(false),
        CollapsibleOptions::default(),
        Rc::clone(&log),
        runs,
    );
    let trigger = label_id(&runtime, "Details");

    runtime
        .change_node_with_subject(trigger, true, ChangeSubject::Expanded)
        .expect("expand");
    assert_eq!(*log.borrow(), [true]);
    runtime
        .change_node_with_subject(trigger, true, ChangeSubject::Expanded)
        .expect("expand again");
    assert_eq!(*log.borrow(), [true], "an idempotent write is a no-op");
    runtime
        .change_node_with_subject(trigger, false, ChangeSubject::Expanded)
        .expect("collapse");
    assert_eq!(*log.borrow(), [true, false]);
    runtime
        .change_node_with_subject(trigger, true, ChangeSubject::Selected)
        .expect("a foreign state subject is ignored");
    assert_eq!(*log.borrow(), [true, false]);
}

#[test]
fn controlled_open_converges_after_the_parent_write_without_feedback() {
    let log = log();
    let runs = Rc::new(Cell::new(0));
    let holder: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            let runs = Rc::clone(&runs);
            let holder = Rc::clone(&holder);
            move || {
                let open = signal(false);
                *holder.borrow_mut() = Some(open);
                let on_change = {
                    let log = Rc::clone(&log);
                    move |open: bool| log.borrow_mut().push(open)
                };
                let content = {
                    let runs = Rc::clone(&runs);
                    move || -> MountResult<MountPlan> {
                        runs.set(runs.get() + 1);
                        view! { <text>"details body"</text> }
                    }
                };
                view! {
                    <view>
                        <Collapsible
                            label="Details"
                            open={open}
                            on_change={on_change}
                            options={CollapsibleOptions::default()}
                            content={content}
                        />
                        <button
                            aria:label="open-details"
                            on:click={move || open.set(true)}
                        >"open"</button>
                        <button
                            aria:label="close-details"
                            on:click={move || open.set(false)}
                        >"close"</button>
                    </view>
                }
            }
        })
        .expect("mount");
    let trigger = label_id(&runtime, "Details");

    click_pointer(&mut runtime, trigger, 0);
    assert_eq!(*log.borrow(), [true], "one gesture emits one proposal");
    {
        let presenting = snapshot(&runtime);
        assert_eq!(
            state(
                role_label(&presenting, Role::Button, "Details"),
                SnapshotState::Expanded
            ),
            Some(false),
            "the controlled value stays authoritative until the parent writes"
        );
        assert!(by_role(&presenting, Role::Group).is_empty());
        assert_eq!(runs.get(), 0);
    }

    let open = label_id(&runtime, "open-details");
    runtime.click_node(open).expect("parent opens the panel");
    {
        let presenting = snapshot(&runtime);
        assert_eq!(
            state(
                role_label(&presenting, Role::Button, "Details"),
                SnapshotState::Expanded
            ),
            Some(true)
        );
        assert_eq!(
            texts(only_role(&presenting, Role::Group)),
            vec!["details body"]
        );
    }
    assert_eq!(*log.borrow(), [true], "the parent write does not feed back");
    assert_eq!(runs.get(), 1);

    click_pointer(&mut runtime, trigger, 200);
    assert_eq!(*log.borrow(), [true, false]);
    {
        let presenting = snapshot(&runtime);
        assert_eq!(
            state(
                role_label(&presenting, Role::Button, "Details"),
                SnapshotState::Expanded
            ),
            Some(true),
            "a refused collapse proposal does not flip the local value"
        );
    }
    assert_eq!(
        log.borrow().len(),
        2,
        "a refused proposal is one emit, not a loop"
    );

    let close = label_id(&runtime, "close-details");
    runtime.click_node(close).expect("parent closes the panel");
    let presenting = snapshot(&runtime);
    assert_eq!(
        state(
            role_label(&presenting, Role::Button, "Details"),
            SnapshotState::Expanded
        ),
        Some(false)
    );
    assert!(by_role(&presenting, Role::Group).is_empty());
}

#[test]
fn a_memo_open_stays_controlled_and_reactive() {
    let log = log();
    let runs = Rc::new(Cell::new(0));
    let holder: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            let runs = Rc::clone(&runs);
            let holder = Rc::clone(&holder);
            move || {
                let base = signal(false);
                let open = memo(move || base.get());
                *holder.borrow_mut() = Some(base);
                let on_change = {
                    let log = Rc::clone(&log);
                    move |open: bool| log.borrow_mut().push(open)
                };
                let content = {
                    let runs = Rc::clone(&runs);
                    move || -> MountResult<MountPlan> {
                        runs.set(runs.get() + 1);
                        view! { <text>"details body"</text> }
                    }
                };
                view! {
                    <view>
                        <Collapsible
                            label="Details"
                            open={open}
                            on_change={on_change}
                            options={CollapsibleOptions::default()}
                            content={content}
                        />
                        <button
                            aria:label="open-details"
                            on:click={move || base.set(true)}
                        >"open"</button>
                    </view>
                }
            }
        })
        .expect("mount");
    let trigger = label_id(&runtime, "Details");

    click_pointer(&mut runtime, trigger, 0);
    assert_eq!(*log.borrow(), [true]);
    assert!(by_role(&snapshot(&runtime), Role::Group).is_empty());

    let open = label_id(&runtime, "open-details");
    runtime.click_node(open).expect("parent opens the panel");
    assert_eq!(
        state(
            role_label(&snapshot(&runtime), Role::Button, "Details"),
            SnapshotState::Expanded
        ),
        Some(true),
        "the derived memo follows the parent signal"
    );
    assert_eq!(runs.get(), 1);
    assert_eq!(*log.borrow(), [true]);
}

#[test]
fn a_disabled_trigger_rejects_every_activation_path() {
    let log = log();
    let runs = Rc::new(Cell::new(0));
    let mut runtime = mount_collapsible(
        CollapsibleOpen::from(false),
        CollapsibleOptions::default().disabled(true).access_key('d'),
        Rc::clone(&log),
        runs,
    );
    let trigger = label_id(&runtime, "Details");

    assert!(runtime.focus_node(trigger).is_err());
    click_pointer(&mut runtime, trigger, 0);
    runtime.keydown_node(trigger, Key::Enter).expect("enter");
    alt_key(&mut runtime, trigger, 'd');
    runtime
        .change_node_with_subject(trigger, true, ChangeSubject::Expanded)
        .expect("expand");
    assert!(log.borrow().is_empty());

    let presenting = snapshot(&runtime);
    let trigger = role_label(&presenting, Role::Button, "Details");
    assert!(trigger.disabled());
    assert_eq!(state(trigger, SnapshotState::Expanded), Some(false));
    assert!(by_role(&presenting, Role::Group).is_empty());
}
