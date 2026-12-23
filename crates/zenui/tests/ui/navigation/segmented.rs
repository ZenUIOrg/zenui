//! `SegmentedControl` 的结构、指针、键盘、RTL、多选、受控与 UIA 矩阵。

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use zenui::prelude::*;
use zenui::presentation::{PresentationSnapshot, SnapshotElement, SnapshotOrientation};
use zenui::style::vocabulary::Role;
use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};
use zenui::ui::behavior::roving::RovingDirection;
use zenui::ui::{SegmentEntry, SegmentedControl, SegmentedOptions, SegmentedSelection};

use super::support::{
    alt_key, click_pointer, click_pointer_type, key_with, label_id, only_role, snapshot, state,
    tab_stop, type_character,
};

type ChangeLog = Rc<RefCell<Vec<Vec<String>>>>;

fn log() -> ChangeLog {
    Rc::new(RefCell::new(Vec::new()))
}

fn element<'a>(snapshot: &'a PresentationSnapshot, label: &str) -> &'a SnapshotElement {
    snapshot
        .find_label(label)
        .unwrap_or_else(|| panic!("labelled element `{label}`"))
}

fn mount(selection: SegmentedSelection, options: SegmentedOptions, log: ChangeLog) -> Runtime {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let on_change = {
                let log = Rc::clone(&log);
                move |keys: Vec<String>, _| log.borrow_mut().push(keys)
            };
            view! {
                <SegmentedControl
                    segments={vec![
                        SegmentEntry::new("alpha", "Alpha").access_key('a'),
                        SegmentEntry::new("beta", "Beta").access_key('b'),
                        SegmentEntry::new("gamma", "Gamma").disabled(true),
                    ]}
                    selected={selection}
                    label="View"
                    on_change={on_change}
                    options={options}
                />
            }
        })
        .expect("mount");
    runtime
}

fn focused_label(runtime: &Runtime) -> Option<String> {
    runtime
        .focused()
        .as_ref()
        .and_then(|focus| focus.label.clone())
}

#[test]
fn structure_publishes_a_group_with_one_tab_stop_and_selected_items() {
    let mut runtime = mount(
        SegmentedSelection::single("alpha"),
        SegmentedOptions::default(),
        log(),
    );
    let presenting = snapshot(&runtime);

    let group = only_role(&presenting, Role::Group);
    assert_eq!(group.label(), Some("View"));
    assert_eq!(
        group.semantics().orientation(),
        Some(SnapshotOrientation::Horizontal)
    );
    assert_eq!(
        state(group, SnapshotState::MultiSelectable),
        Some(false),
        "single selection is not a multi-select container"
    );

    let alpha = element(&presenting, "Alpha");
    let beta = element(&presenting, "Beta");
    let gamma = element(&presenting, "Gamma");
    assert!(alpha.semantics().focusable());
    assert!(alpha.semantics().has_action(SnapshotAction::Click));
    assert!(
        alpha.semantics().has_action(SnapshotAction::Change),
        "SelectionItem writes reach the segment through change"
    );
    assert_eq!(state(alpha, SnapshotState::Selected), Some(true));
    assert_eq!(state(beta, SnapshotState::Selected), Some(false));
    assert_eq!(state(gamma, SnapshotState::Selected), Some(false));
    assert_eq!(
        tab_stop(alpha),
        Some(true),
        "the selected segment is the stop"
    );
    assert_eq!(tab_stop(beta), Some(false));
    assert_eq!(tab_stop(gamma), Some(false));
    assert!(gamma.disabled(), "the disabled segment stays in the group");
    assert!(
        runtime.focus_node(gamma.id()).is_err(),
        "a disabled segment cannot take focus"
    );
}

#[test]
fn pointer_activation_selects_once_and_focuses_the_pressed_segment() {
    let log = log();
    let mut runtime = mount(
        SegmentedSelection::single("alpha"),
        SegmentedOptions::default(),
        Rc::clone(&log),
    );
    let beta = label_id(&runtime, "Beta");
    let gamma = label_id(&runtime, "Gamma");

    click_pointer(&mut runtime, beta, 0);
    assert_eq!(*log.borrow(), [vec!["beta".to_owned()]]);
    assert_eq!(focused_label(&runtime), Some("Beta".to_owned()));
    let presenting = snapshot(&runtime);
    assert_eq!(
        state(element(&presenting, "Beta"), SnapshotState::Selected),
        Some(true)
    );
    assert_eq!(tab_stop(element(&presenting, "Beta")), Some(true));

    click_pointer(&mut runtime, beta, 200);
    assert_eq!(
        *log.borrow(),
        [vec!["beta".to_owned()]],
        "re-activating the selected segment proposes nothing"
    );

    click_pointer(&mut runtime, gamma, 400);
    assert_eq!(*log.borrow(), [vec!["beta".to_owned()]]);
    assert_eq!(focused_label(&runtime), Some("Beta".to_owned()));
}

#[test]
fn arrows_move_focus_without_selecting_and_skip_disabled_segments() {
    let log = log();
    let mut runtime = mount(
        SegmentedSelection::single("alpha"),
        SegmentedOptions::default(),
        Rc::clone(&log),
    );
    let alpha = label_id(&runtime, "Alpha");
    runtime.focus_node(alpha).expect("focus Alpha");

    runtime.keydown_node(alpha, Key::ArrowRight).expect("right");
    assert_eq!(focused_label(&runtime), Some("Beta".to_owned()));
    assert!(log.borrow().is_empty(), "navigation alone selects nothing");
    let presenting = snapshot(&runtime);
    assert_eq!(
        state(element(&presenting, "Alpha"), SnapshotState::Selected),
        Some(true),
        "selection stays until activation"
    );
    assert_eq!(
        tab_stop(element(&presenting, "Beta")),
        Some(true),
        "the tab stop follows focus"
    );

    let beta = label_id(&runtime, "Beta");
    runtime.keydown_node(beta, Key::Enter).expect("enter");
    assert_eq!(
        *log.borrow(),
        [vec!["beta".to_owned()]],
        "Enter activates the focused segment, not the previously selected one"
    );
    runtime.keydown_node(beta, Key::ArrowRight).expect("wrap");
    assert_eq!(
        focused_label(&runtime),
        Some("Alpha".to_owned()),
        "Gamma is disabled and skipped; the group wraps"
    );
    runtime.keydown_node(beta, Key::End).expect("end");
    assert_eq!(
        focused_label(&runtime),
        Some("Beta".to_owned()),
        "End stops at the last enabled segment"
    );
    runtime.keydown_node(alpha, Key::Home).expect("home");
    assert_eq!(focused_label(&runtime), Some("Alpha".to_owned()));
    runtime.keydown_node(alpha, Key::Space).expect("space down");
    runtime
        .dispatch_keyup_node(alpha, Key::Space, Code::Space, Modifiers::default())
        .expect("space up");
    assert_eq!(
        *log.borrow(),
        [vec!["beta".to_owned()], vec!["alpha".to_owned()]]
    );
}

#[test]
fn arrows_stop_at_the_ends_when_wrapping_is_disabled() {
    let log = log();
    let mut runtime = mount(
        SegmentedSelection::single("beta"),
        SegmentedOptions::default().wrap(false),
        Rc::clone(&log),
    );
    let beta = label_id(&runtime, "Beta");
    runtime.focus_node(beta).expect("focus Beta");

    runtime.keydown_node(beta, Key::ArrowRight).expect("end");
    assert_eq!(
        focused_label(&runtime),
        Some("Beta".to_owned()),
        "there is no next enabled segment"
    );
    runtime
        .keydown_node(beta, Key::ArrowLeft)
        .expect("previous");
    assert_eq!(focused_label(&runtime), Some("Alpha".to_owned()));
    let alpha = label_id(&runtime, "Alpha");
    runtime.keydown_node(alpha, Key::ArrowLeft).expect("start");
    assert_eq!(focused_label(&runtime), Some("Alpha".to_owned()));
    assert!(log.borrow().is_empty());
}

#[test]
fn typeahead_moves_focus_and_alt_activates_the_mnemonic() {
    let log = log();
    let mut runtime = mount(
        SegmentedSelection::single("alpha"),
        SegmentedOptions::default().typeahead_timeout(Duration::from_secs(30)),
        Rc::clone(&log),
    );
    let alpha = label_id(&runtime, "Alpha");
    runtime.focus_node(alpha).expect("focus Alpha");

    type_character(&mut runtime, alpha, 'b');
    assert_eq!(focused_label(&runtime), Some("Beta".to_owned()));
    assert!(log.borrow().is_empty(), "typeahead only moves focus");

    let beta = label_id(&runtime, "Beta");
    alt_key(&mut runtime, beta, 'b');
    assert_eq!(*log.borrow(), [vec!["beta".to_owned()]]);
    assert_eq!(focused_label(&runtime), Some("Beta".to_owned()));
}

#[test]
fn rtl_swaps_the_logical_left_and_right_arrows() {
    let log = log();
    let mut runtime = mount(
        SegmentedSelection::single("alpha"),
        SegmentedOptions::default().direction(RovingDirection::Rtl),
        Rc::clone(&log),
    );
    let alpha = label_id(&runtime, "Alpha");
    runtime.focus_node(alpha).expect("focus Alpha");

    runtime.keydown_node(alpha, Key::ArrowLeft).expect("left");
    assert_eq!(
        focused_label(&runtime),
        Some("Beta".to_owned()),
        "Left moves to the next logical segment in RTL"
    );
    let beta = label_id(&runtime, "Beta");
    runtime.keydown_node(beta, Key::ArrowRight).expect("right");
    assert_eq!(focused_label(&runtime), Some("Alpha".to_owned()));
}

#[test]
fn multiple_selection_toggles_and_mirrors_uia_writes() {
    let log = log();
    let mut runtime = mount(
        SegmentedSelection::from(["alpha", "gamma"]),
        SegmentedOptions::default().multiple(true),
        Rc::clone(&log),
    );
    let presenting = snapshot(&runtime);
    let group = only_role(&presenting, Role::Group);
    assert_eq!(
        state(group, SnapshotState::MultiSelectable),
        Some(true),
        "multi-select publishes the container capability"
    );
    assert_eq!(
        state(element(&presenting, "Gamma"), SnapshotState::Selected),
        Some(true),
        "existing selection is not cleared by a disabled item"
    );

    let beta = label_id(&runtime, "Beta");
    click_pointer(&mut runtime, beta, 0);
    assert_eq!(
        *log.borrow(),
        [vec![
            "alpha".to_owned(),
            "gamma".to_owned(),
            "beta".to_owned()
        ]],
        "pointer activation toggles the segment in"
    );
    click_pointer(&mut runtime, beta, 200);
    assert_eq!(
        *log.borrow(),
        [
            vec!["alpha".to_owned(), "gamma".to_owned(), "beta".to_owned()],
            vec!["alpha".to_owned(), "gamma".to_owned()]
        ],
        "a second activation toggles the segment out"
    );

    runtime
        .change_node_with_subject(beta, true, ChangeSubject::Selected)
        .expect("select Beta");
    assert_eq!(
        log.borrow().last(),
        Some(&vec![
            "alpha".to_owned(),
            "gamma".to_owned(),
            "beta".to_owned()
        ])
    );
    runtime
        .change_node_with_subject(beta, false, ChangeSubject::Selected)
        .expect("deselect Beta");
    assert_eq!(
        log.borrow().last(),
        Some(&vec!["alpha".to_owned(), "gamma".to_owned()])
    );
    runtime
        .change_node_with_subject(beta, false, ChangeSubject::Selected)
        .expect("unselected item ignores removal");
    assert_eq!(log.borrow().len(), 4);
}

#[test]
fn controlled_selection_waits_for_the_parent_and_never_feedback_emits() {
    let log = log();
    let holder: Rc<RefCell<Option<Signal<Vec<String>>>>> = Rc::new(RefCell::new(None));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            let holder = Rc::clone(&holder);
            move || {
                let selected = signal(vec!["alpha".to_owned()]);
                *holder.borrow_mut() = Some(selected);
                let on_change = {
                    let log = Rc::clone(&log);
                    move |keys: Vec<String>, _| log.borrow_mut().push(keys)
                };
                view! {
                    <view>
                        <SegmentedControl
                            segments={vec![
                                SegmentEntry::new("alpha", "Alpha"),
                                SegmentEntry::new("beta", "Beta").access_key('b'),
                            ]}
                            selected={selected}
                            label="View"
                            on_change={on_change}
                            options={SegmentedOptions::default()}
                        />
                        <button
                            aria:label="sync-beta"
                            on:click={move || selected.set(vec!["beta".to_owned()])}
                        >"sync"</button>
                    </view>
                }
            }
        })
        .expect("mount");
    let beta = label_id(&runtime, "Beta");

    click_pointer(&mut runtime, beta, 0);
    assert_eq!(*log.borrow(), [vec!["beta".to_owned()]]);
    assert_eq!(
        state(
            element(&snapshot(&runtime), "Beta"),
            SnapshotState::Selected
        ),
        Some(false),
        "the controlled value stays authoritative until the parent writes"
    );

    let sync = label_id(&runtime, "sync-beta");
    runtime.click_node(sync).expect("parent writes");
    assert_eq!(
        state(
            element(&snapshot(&runtime), "Beta"),
            SnapshotState::Selected
        ),
        Some(true)
    );
    assert_eq!(
        *log.borrow(),
        [vec!["beta".to_owned()]],
        "the parent write converges without feeding back a change"
    );

    let alpha = label_id(&runtime, "Alpha");
    click_pointer(&mut runtime, alpha, 200);
    assert_eq!(
        *log.borrow(),
        [vec!["beta".to_owned()], vec!["alpha".to_owned()]],
        "a refused proposal is not re-emitted until the next gesture"
    );
    assert_eq!(
        state(
            element(&snapshot(&runtime), "Beta"),
            SnapshotState::Selected
        ),
        Some(true),
        "a refused proposal does not flip the local value"
    );

    click_pointer(&mut runtime, beta, 400);
    assert_eq!(
        *log.borrow(),
        [vec!["beta".to_owned()], vec!["alpha".to_owned()]],
        "re-activating the parent's current value proposes nothing"
    );
}

#[test]
fn a_single_controlled_parent_writing_multiple_keys_renders_one_selected_item() {
    let holder: Rc<RefCell<Option<Signal<Vec<String>>>>> = Rc::new(RefCell::new(None));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let holder = Rc::clone(&holder);
            move || {
                let selected = signal(vec!["alpha".to_owned()]);
                *holder.borrow_mut() = Some(selected);
                view! {
                    <view>
                        <SegmentedControl
                            segments={vec![
                                SegmentEntry::new("alpha", "Alpha"),
                                SegmentEntry::new("beta", "Beta"),
                            ]}
                            selected={selected}
                            label="View"
                            on_change={|_keys: Vec<String>, _| {}}
                            options={SegmentedOptions::default()}
                        />
                        <button
                            aria:label="sync-both"
                            on:click={move || {
                                selected.set(vec!["alpha".to_owned(), "beta".to_owned()])
                            }}
                        >"both"</button>
                    </view>
                }
            }
        })
        .expect("mount");
    let sync = label_id(&runtime, "sync-both");
    runtime.click_node(sync).expect("parent writes two keys");
    let presenting = snapshot(&runtime);
    assert_eq!(
        state(element(&presenting, "Alpha"), SnapshotState::Selected),
        Some(true)
    );
    assert_eq!(
        state(element(&presenting, "Beta"), SnapshotState::Selected),
        Some(false),
        "a single-selection container never renders two SelectionItems as selected"
    );
}

#[test]
fn an_out_of_range_initial_selection_leaves_no_segment_selected() {
    let runtime = mount(
        SegmentedSelection::single("missing"),
        SegmentedOptions::default(),
        log(),
    );
    let presenting = snapshot(&runtime);
    for label in ["Alpha", "Beta", "Gamma"] {
        assert_eq!(
            state(element(&presenting, label), SnapshotState::Selected),
            Some(false)
        );
    }
    assert_eq!(
        tab_stop(element(&presenting, "Alpha")),
        Some(true),
        "the roving group still exposes one tab stop"
    );
}

#[test]
fn multiple_initial_values_are_rejected_in_single_mode() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! {
                <SegmentedControl
                    segments={vec![
                        SegmentEntry::new("a", "A"),
                        SegmentEntry::new("b", "B"),
                    ]}
                    selected={SegmentedSelection::from(["a", "b"])}
                    label="View"
                    on_change={|_keys: Vec<String>, _| {}}
                    options={SegmentedOptions::default()}
                />
            }
        })
        .expect_err("single selection accepts at most one key");
    assert!(matches!(error, MountError::Setup(_)), "{error:?}");
}

#[test]
fn invalid_entries_are_rejected_at_mount() {
    let invalid = [
        vec![
            SegmentEntry::new("dup", "One"),
            SegmentEntry::new("dup", "Two"),
        ],
        vec![SegmentEntry::new(" ", "Blank key")],
        vec![SegmentEntry::new("key", "   ")],
        vec![SegmentEntry::new("key", "Label").access_key(' ')],
        vec![SegmentEntry::new("key", "Label").icon(" ")],
    ];
    for segments in invalid {
        let mut runtime = Runtime::with_clock(FakeClock::new());
        let error = runtime
            .mount(move || {
                view! {
                    <SegmentedControl
                        segments={segments}
                        selected={SegmentedSelection::none()}
                        label="View"
                        on_change={|_keys: Vec<String>, _| {}}
                        options={SegmentedOptions::default()}
                    />
                }
            })
            .expect_err("invalid segments are rejected");
        assert!(
            matches!(
                error,
                MountError::Component("SegmentedControl") | MountError::Setup(_)
            ),
            "{error:?}"
        );
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! {
                <SegmentedControl
                    segments={vec![SegmentEntry::new("a", "A")]}
                    selected={SegmentedSelection::none()}
                    label="  "
                    on_change={|_keys: Vec<String>, _| {}}
                    options={SegmentedOptions::default()}
                />
            }
        })
        .expect_err("an unnamed group cannot be published");
    assert!(
        matches!(error, MountError::Component("SegmentedControl")),
        "{error:?}"
    );
}

#[test]
fn shift_arrow_still_navigates() {
    let log = log();
    let mut runtime = mount(
        SegmentedSelection::single("alpha"),
        SegmentedOptions::default(),
        Rc::clone(&log),
    );
    let alpha = label_id(&runtime, "Alpha");
    runtime.focus_node(alpha).expect("focus Alpha");
    key_with(
        &mut runtime,
        alpha,
        Key::ArrowRight,
        Modifiers::new(true, false, false, false),
    );
    assert_eq!(focused_label(&runtime), Some("Beta".to_owned()));
    assert!(log.borrow().is_empty());
}

#[test]
fn segmented_change_details_report_reason_source_and_honour_cancel() {
    type DetailLog = Rc<RefCell<Vec<(Vec<String>, ChangeReason, ChangeSource)>>>;
    let seen: DetailLog = Rc::new(RefCell::new(Vec::new()));
    let cancel_next = Rc::new(std::cell::Cell::new(false));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let seen = Rc::clone(&seen);
            let cancel_next = Rc::clone(&cancel_next);
            move || {
                view! {
                    <SegmentedControl
                        segments={vec![
                            SegmentEntry::new("alpha", "Alpha"),
                            SegmentEntry::new("beta", "Beta"),
                        ]}
                        selected={SegmentedSelection::single("alpha")}
                        label="View"
                        on_change={move |keys: Vec<String>, details: ChangeDetails| {
                            seen.borrow_mut()
                                .push((keys, details.reason(), details.source()));
                            if cancel_next.get() {
                                details.cancel();
                            }
                        }}
                        options={SegmentedOptions::default()}
                    />
                }
            }
        })
        .expect("mount segmented");

    let beta = label_id(&runtime, "Beta");
    click_pointer_type(&mut runtime, beta, PointerType::Touch, 0);
    let alpha = label_id(&runtime, "Alpha");
    runtime.focus_node(alpha).expect("focus Alpha");
    key_with(
        &mut runtime,
        alpha,
        Key::Space,
        Modifiers::new(false, false, false, false),
    );
    runtime
        .dispatch_keyup_node(alpha, Key::Space, Code::Space, Modifiers::default())
        .expect("space up");
    runtime
        .change_node_with_subject(beta, true, zenui::view::ChangeSubject::Selected)
        .expect("uia select");

    cancel_next.set(true);
    click_pointer_type(&mut runtime, alpha, PointerType::Mouse, 200);
    assert_eq!(
        *seen.borrow(),
        vec![
            (
                vec!["beta".into()],
                ChangeReason::ItemPress,
                ChangeSource::Touch
            ),
            (
                vec!["alpha".into()],
                ChangeReason::ItemPress,
                ChangeSource::Keyboard
            ),
            (
                vec!["beta".into()],
                ChangeReason::ItemPress,
                ChangeSource::Virtual
            ),
            (
                vec!["alpha".into()],
                ChangeReason::ItemPress,
                ChangeSource::Mouse
            ),
        ]
    );
    let presenting = snapshot(&runtime);
    assert_eq!(
        state(element(&presenting, "Beta"), SnapshotState::Selected),
        Some(true)
    );
    assert_eq!(
        state(element(&presenting, "Alpha"), SnapshotState::Selected),
        Some(false)
    );

    // 受控模式：cancel() 仅阻止本次提案，父级写入仍能收敛。
    let controlled_seen: DetailLog = Rc::new(RefCell::new(Vec::new()));
    let mut controlled_rt = Runtime::with_clock(FakeClock::new());
    controlled_rt
        .mount({
            let seen = Rc::clone(&controlled_seen);
            move || {
                let selected = signal(vec![String::from("alpha")]);
                let write = selected;
                view! {
                    <view>
                        <SegmentedControl
                            segments={vec![
                                SegmentEntry::new("alpha", "Alpha"),
                                SegmentEntry::new("beta", "Beta"),
                            ]}
                            selected={SegmentedSelection::from(selected)}
                            label="View"
                            on_change={move |keys: Vec<String>, details: ChangeDetails| {
                                seen.borrow_mut()
                                    .push((keys, details.reason(), details.source()));
                                details.cancel();
                            }}
                            options={SegmentedOptions::default()}
                        />
                        <button aria:label="Force beta" on:click={move || write.set(vec![String::from("beta")])}>"Force"</button>
                    </view>
                }
            }
        })
        .expect("mount controlled segmented");
    let beta = label_id(&controlled_rt, "Beta");
    click_pointer_type(&mut controlled_rt, beta, PointerType::Pen, 0);
    assert_eq!(
        *controlled_seen.borrow(),
        vec![(
            vec!["beta".into()],
            ChangeReason::ItemPress,
            ChangeSource::Pen
        )]
    );
    assert_eq!(
        state(
            element(&snapshot(&controlled_rt), "Alpha"),
            SnapshotState::Selected
        ),
        Some(true)
    );
    controlled_rt
        .click_label("Force beta")
        .expect("parent sets beta");
    assert_eq!(
        state(
            element(&snapshot(&controlled_rt), "Beta"),
            SnapshotState::Selected
        ),
        Some(true)
    );
}
