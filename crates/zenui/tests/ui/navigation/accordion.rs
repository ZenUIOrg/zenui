//! `Accordion` 的结构、单开/多开、键盘、禁用、受控与 UIA 矩阵。

use std::cell::RefCell;
use std::rc::Rc;

use zenui::prelude::*;
use zenui::style::vocabulary::Role;
use zenui::style::{Condition, Property};
use zenui::ui::{
    Accordion, AccordionExpansion, AccordionItem, AccordionOptions, AccordionPolicy, Collapsible,
    CollapsibleOptions,
};

use super::support::{
    by_role, child_icon_name, click_pointer, label_id, only_role, role_label, snapshot, state,
    texts,
};

type ChangeLog = Rc<RefCell<Vec<Vec<usize>>>>;

fn log() -> ChangeLog {
    Rc::new(RefCell::new(Vec::new()))
}

fn header_options(policy: AccordionPolicy) -> AccordionOptions {
    AccordionOptions::default().policy(policy)
}

fn mount_accordion(
    expanded: AccordionExpansion,
    options: AccordionOptions,
    log: ChangeLog,
) -> Runtime {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let on_change = {
                let log = Rc::clone(&log);
                move |indices: &[usize]| log.borrow_mut().push(indices.to_vec())
            };
            view! {
                <Accordion
                    items={vec![
                        AccordionItem::new("General")
                            .access_key('g')
                            .content(|| -> MountResult<MountPlan> {
                                view! { <text>"general body"</text> }
                            }),
                        AccordionItem::new("Advanced")
                            .content(|| -> MountResult<MountPlan> {
                                view! { <text>"advanced body"</text> }
                            }),
                        AccordionItem::new("Locked")
                            .disabled(true)
                            .content(|| -> MountResult<MountPlan> {
                                view! { <text>"locked body"</text> }
                            }),
                    ]}
                    expanded={expanded}
                    on_change={on_change}
                    options={options}
                />
            }
        })
        .expect("mount");
    runtime
}

#[test]
fn headers_publish_expand_collapse_and_only_open_panels_are_mounted() {
    let mut runtime = mount_accordion(
        AccordionExpansion::default(),
        AccordionOptions::default(),
        log(),
    );
    let presenting = snapshot(&runtime);

    let general = role_label(&presenting, Role::Button, "General");
    assert!(general.semantics().focusable());
    assert!(general.semantics().has_action(SnapshotAction::Click));
    assert!(
        general.semantics().has_action(SnapshotAction::Change),
        "ExpandCollapse writes reach the header through change"
    );
    assert_eq!(state(general, SnapshotState::Expanded), Some(false));
    assert!(by_role(&presenting, Role::Group).is_empty());
    assert!(
        general
            .semantics()
            .relations()
            .and_then(|relations| relations.controls())
            .is_none(),
        "a closed panel has no mounted target"
    );
    assert_eq!(child_icon_name(general).as_deref(), Some("chevron-down"));

    let general_node = general.id();
    click_pointer(&mut runtime, general_node, 0);
    let presenting = snapshot(&runtime);
    let general = role_label(&presenting, Role::Button, "General");
    assert_eq!(state(general, SnapshotState::Expanded), Some(true));
    assert_eq!(child_icon_name(general).as_deref(), Some("chevron-up"));
    let panel = only_role(&presenting, Role::Group);
    assert_eq!(
        panel
            .semantics()
            .relations()
            .and_then(|relations| relations.labelled_by()),
        Some(general.id()),
        "the panel is named by its header"
    );
    assert_eq!(
        general
            .semantics()
            .relations()
            .and_then(|relations| relations.controls()),
        Some(panel.id())
    );
    assert_eq!(texts(panel), vec!["general body"]);
}

#[test]
fn every_header_sits_in_a_heading_with_the_configured_level() {
    for (options, level) in [
        (AccordionOptions::default(), 3),
        (AccordionOptions::default().heading_level(2), 2),
        (AccordionOptions::default().heading_level(9), 6),
    ] {
        let runtime = mount_accordion(AccordionExpansion::default(), options, log());
        let presenting = snapshot(&runtime);
        let headings = by_role(&presenting, Role::Heading);
        assert_eq!(headings.len(), 3, "every header is wrapped in a heading");
        for heading in headings {
            assert_eq!(heading.semantics().level(), Some(level));
            let children: Vec<&SnapshotElement> = heading
                .children()
                .filter_map(|child| match child {
                    SnapshotNode::Element(element) => Some(element),
                    SnapshotNode::Text(_) => None,
                })
                .collect();
            assert_eq!(
                children.len(),
                1,
                "the heading holds only the header button"
            );
            assert_eq!(children[0].semantics().role(), Some(Role::Button));
        }
    }
}

#[test]
fn multiple_policy_toggles_items_independently_with_one_change_per_gesture() {
    let log = log();
    let mut runtime = mount_accordion(
        AccordionExpansion::default(),
        header_options(AccordionPolicy::Multiple),
        Rc::clone(&log),
    );
    let general = label_id(&runtime, "General");
    let advanced = label_id(&runtime, "Advanced");

    click_pointer(&mut runtime, general, 0);
    click_pointer(&mut runtime, advanced, 200);
    assert_eq!(*log.borrow(), [vec![0], vec![0, 1]]);
    {
        let presenting = snapshot(&runtime);
        assert_eq!(by_role(&presenting, Role::Group).len(), 2);
    }

    click_pointer(&mut runtime, general, 400);
    assert_eq!(*log.borrow(), [vec![0], vec![0, 1], vec![1]]);
}

#[test]
fn single_policy_reports_the_final_set_once() {
    let log = log();
    let mut runtime = mount_accordion(
        AccordionExpansion::default(),
        header_options(AccordionPolicy::Single),
        Rc::clone(&log),
    );
    let general = label_id(&runtime, "General");
    let advanced = label_id(&runtime, "Advanced");

    click_pointer(&mut runtime, general, 0);
    click_pointer(&mut runtime, advanced, 200);
    assert_eq!(
        *log.borrow(),
        [vec![0], vec![1]],
        "opening the second item closes the first in the same gesture"
    );

    let presenting = snapshot(&runtime);
    assert_eq!(
        state(
            role_label(&presenting, Role::Button, "General"),
            SnapshotState::Expanded
        ),
        Some(false)
    );
    assert_eq!(
        state(
            role_label(&presenting, Role::Button, "Advanced"),
            SnapshotState::Expanded
        ),
        Some(true)
    );
    assert_eq!(
        texts(only_role(&presenting, Role::Group)),
        vec!["advanced body"]
    );
}

#[test]
fn enter_and_space_toggle_the_focused_header_once() {
    let log = log();
    let mut runtime = mount_accordion(
        AccordionExpansion::default(),
        AccordionOptions::default(),
        Rc::clone(&log),
    );
    let general = label_id(&runtime, "General");
    runtime.focus_node(general).expect("focus the header");

    runtime.keydown_node(general, Key::Enter).expect("enter");
    runtime.keydown_node(general, Key::Space).expect("space");
    assert_eq!(*log.borrow(), [vec![0], vec![]]);
    assert_eq!(
        runtime
            .focused()
            .as_ref()
            .and_then(|focus| focus.label.clone()),
        Some("General".to_owned()),
        "keyboard toggling keeps focus on the header"
    );
}

#[test]
fn disabled_items_reject_pointer_keyboard_and_uia_toggles() {
    let log = log();
    let mut runtime = mount_accordion(
        AccordionExpansion::default(),
        AccordionOptions::default(),
        Rc::clone(&log),
    );
    let locked = label_id(&runtime, "Locked");

    let presenting = snapshot(&runtime);
    assert!(role_label(&presenting, Role::Button, "Locked").disabled());
    assert!(runtime.focus_node(locked).is_err());
    click_pointer(&mut runtime, locked, 0);
    runtime.keydown_node(locked, Key::Enter).expect("enter");
    runtime
        .change_node_with_subject(locked, true, ChangeSubject::Expanded)
        .expect("expand");

    assert!(log.borrow().is_empty());
    let presenting = snapshot(&runtime);
    assert_eq!(
        state(
            role_label(&presenting, Role::Button, "Locked"),
            SnapshotState::Expanded
        ),
        Some(false)
    );
    assert!(by_role(&presenting, Role::Group).is_empty());
}

#[test]
fn uia_expand_collapse_writes_use_the_change_action() {
    let log = log();
    let mut runtime = mount_accordion(
        AccordionExpansion::default(),
        AccordionOptions::default(),
        Rc::clone(&log),
    );
    let general = label_id(&runtime, "General");

    runtime
        .change_node_with_subject(general, true, ChangeSubject::Expanded)
        .expect("expand");
    assert_eq!(*log.borrow(), [vec![0]]);
    let presenting = snapshot(&runtime);
    assert_eq!(by_role(&presenting, Role::Group).len(), 1);

    runtime
        .change_node_with_subject(general, true, ChangeSubject::Expanded)
        .expect("expand again");
    assert_eq!(*log.borrow(), [vec![0]], "an idempotent write is a no-op");

    runtime
        .change_node_with_subject(general, false, ChangeSubject::Expanded)
        .expect("collapse");
    assert_eq!(*log.borrow(), [vec![0], vec![]]);

    runtime
        .change_node_with_subject(general, true, ChangeSubject::Selected)
        .expect("a foreign state subject is ignored");
    assert_eq!(*log.borrow(), [vec![0], vec![]]);
}

#[test]
fn controlled_expansion_converges_after_the_parent_write_without_feedback() {
    let log = log();
    let holder: Rc<RefCell<Option<Signal<Vec<usize>>>>> = Rc::new(RefCell::new(None));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            let holder = Rc::clone(&holder);
            move || {
                let expanded = signal(Vec::<usize>::new());
                *holder.borrow_mut() = Some(expanded);
                let on_change = {
                    let log = Rc::clone(&log);
                    move |indices: &[usize]| log.borrow_mut().push(indices.to_vec())
                };
                view! {
                    <view>
                        <Accordion
                            items={vec![
                                AccordionItem::new("General").content(|| -> MountResult<MountPlan> {
                                    view! { <text>"general body"</text> }
                                }),
                                AccordionItem::new("Advanced").content(|| -> MountResult<MountPlan> {
                                    view! { <text>"advanced body"</text> }
                                }),
                            ]}
                            expanded={expanded}
                            on_change={on_change}
                            options={AccordionOptions::default()}
                        />
                        <button
                            aria:label="open-general"
                            on:click={move || expanded.set(vec![0])}
                        >"open"</button>
                        <button
                            aria:label="close-all"
                            on:click={move || expanded.set(Vec::new())}
                        >"close"</button>
                    </view>
                }
            }
        })
        .expect("mount");
    let general = label_id(&runtime, "General");

    click_pointer(&mut runtime, general, 0);
    assert_eq!(*log.borrow(), [vec![0]], "one gesture emits one proposal");
    {
        let presenting = snapshot(&runtime);
        assert_eq!(
            state(
                role_label(&presenting, Role::Button, "General"),
                SnapshotState::Expanded
            ),
            Some(false),
            "the controlled value stays authoritative until the parent writes"
        );
        assert!(by_role(&presenting, Role::Group).is_empty());
    }

    let open = label_id(&runtime, "open-general");
    runtime.click_node(open).expect("parent opens General");
    {
        let presenting = snapshot(&runtime);
        assert_eq!(
            state(
                role_label(&presenting, Role::Button, "General"),
                SnapshotState::Expanded
            ),
            Some(true)
        );
        assert_eq!(
            texts(only_role(&presenting, Role::Group)),
            vec!["general body"]
        );
    }
    assert_eq!(*log.borrow(), [vec![0]], "the write does not feed back");

    click_pointer(&mut runtime, general, 200);
    assert_eq!(*log.borrow(), [vec![0], vec![]]);
    {
        let presenting = snapshot(&runtime);
        assert_eq!(
            state(
                role_label(&presenting, Role::Button, "General"),
                SnapshotState::Expanded
            ),
            Some(true),
            "a refused collapse proposal does not flip the local value"
        );
    }

    let close = label_id(&runtime, "close-all");
    runtime.click_node(close).expect("parent closes all");
    let presenting = snapshot(&runtime);
    assert_eq!(
        state(
            role_label(&presenting, Role::Button, "General"),
            SnapshotState::Expanded
        ),
        Some(false)
    );
    assert!(by_role(&presenting, Role::Group).is_empty());
    assert_eq!(*log.borrow(), [vec![0], vec![]]);
}

#[test]
fn a_memo_expansion_stays_controlled_and_reactive() {
    let log = log();
    let holder: Rc<RefCell<Option<Signal<Vec<usize>>>>> = Rc::new(RefCell::new(None));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            let holder = Rc::clone(&holder);
            move || {
                let base = signal(Vec::<usize>::new());
                let expanded = memo(move || base.get());
                *holder.borrow_mut() = Some(base);
                let on_change = {
                    let log = Rc::clone(&log);
                    move |indices: &[usize]| log.borrow_mut().push(indices.to_vec())
                };
                view! {
                    <view>
                        <Accordion
                            items={vec![
                                AccordionItem::new("General").content(|| -> MountResult<MountPlan> {
                                    view! { <text>"general body"</text> }
                                }),
                                AccordionItem::new("Advanced").content(|| -> MountResult<MountPlan> {
                                    view! { <text>"advanced body"</text> }
                                }),
                            ]}
                            expanded={expanded}
                            on_change={on_change}
                            options={AccordionOptions::default()}
                        />
                        <button
                            aria:label="open-general"
                            on:click={move || base.set(vec![0])}
                        >"open"</button>
                    </view>
                }
            }
        })
        .expect("mount");
    let general = label_id(&runtime, "General");

    click_pointer(&mut runtime, general, 0);
    assert_eq!(*log.borrow(), [vec![0]]);
    assert!(by_role(&snapshot(&runtime), Role::Group).is_empty());

    let open = label_id(&runtime, "open-general");
    runtime.click_node(open).expect("parent opens General");
    let presenting = snapshot(&runtime);
    assert_eq!(
        state(
            role_label(&presenting, Role::Button, "General"),
            SnapshotState::Expanded
        ),
        Some(true),
        "the derived memo follows the parent signal"
    );
    assert_eq!(*log.borrow(), [vec![0]]);
}

#[test]
fn an_initial_uncontrolled_expansion_renders_its_panel() {
    let runtime = mount_accordion(
        AccordionExpansion::from(vec![1usize]),
        AccordionOptions::default(),
        log(),
    );
    let presenting = snapshot(&runtime);
    assert_eq!(
        state(
            role_label(&presenting, Role::Button, "Advanced"),
            SnapshotState::Expanded
        ),
        Some(true)
    );
    assert_eq!(
        texts(only_role(&presenting, Role::Group)),
        vec!["advanced body"]
    );
}

#[test]
fn single_policy_normalizes_conflicting_initial_values_to_the_first_item() {
    let runtime = mount_accordion(
        AccordionExpansion::from(vec![1usize, 0usize]),
        header_options(AccordionPolicy::Single),
        log(),
    );
    let presenting = snapshot(&runtime);
    assert_eq!(
        state(
            role_label(&presenting, Role::Button, "General"),
            SnapshotState::Expanded
        ),
        Some(true)
    );
    assert_eq!(
        state(
            role_label(&presenting, Role::Button, "Advanced"),
            SnapshotState::Expanded
        ),
        Some(false)
    );
}

#[test]
fn expansion_uses_motion_token_paint_and_a_real_chevron_name() {
    let log = log();
    let mut runtime = mount_accordion(
        AccordionExpansion::default(),
        AccordionOptions::default(),
        Rc::clone(&log),
    );
    let general = label_id(&runtime, "General");
    click_pointer(&mut runtime, general, 0);

    let presenting = snapshot(&runtime);
    let header = role_label(&presenting, Role::Button, "General");
    assert!(
        header
            .styles()
            .iter()
            .any(|declaration| declaration.property() == Property::Transition),
        "the header animates its state paint through the motion tokens"
    );
    assert!(
        header
            .styles()
            .iter()
            .any(|declaration| declaration.condition() == Condition::OPEN
                && declaration.property() == Property::Background),
        "the open state is a paint-only class variant"
    );
    let panel = only_role(&presenting, Role::Group);
    assert!(
        panel
            .styles()
            .iter()
            .any(|declaration| declaration.property() == Property::Transition),
        "panel paint changes use the same motion contract"
    );
}

#[test]
fn blank_labels_and_mnemonics_are_rejected_at_mount() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let actual = runtime
        .mount(|| {
            view! {
                <Collapsible
                    label="  "
                    open={false}
                    on_change={|_: bool| {}}
                    options={CollapsibleOptions::default()}
                    content={|| -> MountResult<MountPlan> { view! { <text>"body"</text> } }}
                />
            }
        })
        .expect_err("a blank trigger name is rejected");
    assert_eq!(actual, MountError::Component("Collapsible"));

    let mut runtime = Runtime::with_clock(FakeClock::new());
    let actual = runtime
        .mount(|| {
            view! {
                <Accordion
                    items={vec![AccordionItem::new("").access_key(' ')]}
                    expanded={AccordionExpansion::default()}
                    on_change={|_: &[usize]| {}}
                    options={AccordionOptions::default()}
                />
            }
        })
        .expect_err("a blank accordion item is rejected");
    assert_eq!(actual, MountError::Component("Accordion"));
}
