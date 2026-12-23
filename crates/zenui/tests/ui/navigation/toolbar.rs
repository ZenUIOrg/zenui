//! `Toolbar` 的分组、roving/顺序焦点、激活、RTL 与 UIA 矩阵。

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;
use zenui::ui::behavior::kernel::ChangeDetails;

use zenui::prelude::*;
use zenui::presentation::{PresentationSnapshot, SnapshotElement, SnapshotOrientation};
use zenui::style::vocabulary::Role;
use zenui::ui::behavior::roving::RovingDirection;
use zenui::ui::{
    ActionOptions, Toolbar, ToolbarButton, ToolbarGroup, ToolbarIconButton, ToolbarItem,
    ToolbarOptions, ToolbarToggleButton,
};

use super::support::{
    alt_key, by_role, click_pointer, key_with, label_id, only_role, role_label, snapshot, state,
    tab_stop, type_character,
};

type Log = Rc<RefCell<Vec<String>>>;

fn log() -> Log {
    Rc::new(RefCell::new(Vec::new()))
}

fn element<'a>(snapshot: &'a PresentationSnapshot, label: &str) -> &'a SnapshotElement {
    snapshot
        .find_label(label)
        .unwrap_or_else(|| panic!("labelled element `{label}`"))
}

fn mount(options: ToolbarOptions, log: Log) -> Runtime {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let bold = {
                let log = Rc::clone(&log);
                move || log.borrow_mut().push("bold".to_owned())
            };
            let italic = {
                let log = Rc::clone(&log);
                move || log.borrow_mut().push("italic".to_owned())
            };
            let underline = {
                let log = Rc::clone(&log);
                move || log.borrow_mut().push("underline".to_owned())
            };
            let center = {
                let log = Rc::clone(&log);
                move || log.borrow_mut().push("center".to_owned())
            };
            let pin = {
                let log = Rc::clone(&log);
                move |pressed: bool, _: ChangeDetails| {
                    log.borrow_mut().push(format!("pin:{pressed}"));
                }
            };
            view! {
                <Toolbar
                    groups={vec![
                        ToolbarGroup::labeled(
                            "Format",
                            vec![
                                ToolbarButton::new("Bold", bold)
                                    .options(ActionOptions::default().access_key('b')),
                                ToolbarButton::new("Italic", italic),
                                ToolbarButton::new("Underline", underline).disabled(true),
                            ],
                        ),
                        ToolbarGroup::labeled(
                            "Align",
                            vec![
                                ToolbarItem::from(ToolbarIconButton::new("Center", "menu", center)),
                                ToolbarItem::from(ToolbarToggleButton::new("Pin", false, pin)),
                            ],
                        ),
                    ]}
                    label="Editor"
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
fn structure_publishes_toolbar_groups_separators_and_one_tab_stop() {
    let mut runtime = mount(ToolbarOptions::default(), log());
    let presenting = snapshot(&runtime);

    let toolbar = only_role(&presenting, Role::Toolbar);
    assert_eq!(toolbar.label(), Some("Editor"));
    assert_eq!(
        toolbar.semantics().orientation(),
        Some(SnapshotOrientation::Horizontal)
    );
    assert_eq!(by_role(&presenting, Role::Group).len(), 2);
    assert!(
        !role_label(&presenting, Role::Group, "Format")
            .semantics()
            .focusable()
    );
    let separator = only_role(&presenting, Role::Separator);
    assert_eq!(
        separator.semantics().orientation(),
        Some(SnapshotOrientation::Vertical)
    );

    let bold = element(&presenting, "Bold");
    let italic = element(&presenting, "Italic");
    let underline = element(&presenting, "Underline");
    let center = element(&presenting, "Center");
    let pin = element(&presenting, "Pin");
    assert!(bold.semantics().has_action(SnapshotAction::Click));
    assert!(pin.semantics().has_action(SnapshotAction::Change));
    assert_eq!(state(pin, SnapshotState::Pressed), Some(false));
    assert_eq!(
        tab_stop(bold),
        Some(true),
        "the first enabled member is the stop"
    );
    for member in [italic, underline, center, pin] {
        assert_eq!(tab_stop(member), Some(false));
    }
    assert!(underline.disabled());
    assert!(
        runtime.focus_node(underline.id()).is_err(),
        "a disabled member cannot take focus"
    );
}

#[test]
fn roving_arrows_skip_disabled_members_and_never_activate() {
    let log = log();
    let mut runtime = mount(ToolbarOptions::default(), Rc::clone(&log));
    let bold = label_id(&runtime, "Bold");
    runtime.focus_node(bold).expect("focus Bold");

    runtime.keydown_node(bold, Key::ArrowRight).expect("right");
    assert_eq!(focused_label(&runtime), Some("Italic".to_owned()));
    runtime.keydown_node(bold, Key::ArrowRight).expect("skip");
    assert_eq!(
        focused_label(&runtime),
        Some("Center".to_owned()),
        "Underline is disabled and skipped"
    );
    runtime.keydown_node(bold, Key::ArrowRight).expect("next");
    assert_eq!(focused_label(&runtime), Some("Pin".to_owned()));
    runtime.keydown_node(bold, Key::ArrowRight).expect("wrap");
    assert_eq!(focused_label(&runtime), Some("Bold".to_owned()));
    runtime.keydown_node(bold, Key::End).expect("end");
    assert_eq!(focused_label(&runtime), Some("Pin".to_owned()));
    runtime.keydown_node(bold, Key::Home).expect("home");
    assert_eq!(focused_label(&runtime), Some("Bold".to_owned()));
    assert!(
        log.borrow().is_empty(),
        "navigation never activates a member"
    );
}

#[test]
fn enter_space_pointer_and_mnemonic_activate_exactly_once() {
    let log = log();
    let mut runtime = mount(ToolbarOptions::default(), Rc::clone(&log));
    let bold = label_id(&runtime, "Bold");
    let italic = label_id(&runtime, "Italic");
    let underline = label_id(&runtime, "Underline");

    click_pointer(&mut runtime, bold, 0);
    assert_eq!(*log.borrow(), ["bold"]);
    assert_eq!(focused_label(&runtime), Some("Bold".to_owned()));

    runtime.focus_node(italic).expect("focus Italic");
    runtime.keydown_node(italic, Key::Enter).expect("enter");
    assert_eq!(*log.borrow(), ["bold", "italic"]);
    runtime
        .keydown_node(italic, Key::Space)
        .expect("space down");
    runtime
        .dispatch_keyup_node(italic, Key::Space, Code::Space, Modifiers::default())
        .expect("space up");
    assert_eq!(*log.borrow(), ["bold", "italic", "italic"]);

    click_pointer(&mut runtime, underline, 200);
    assert_eq!(*log.borrow(), ["bold", "italic", "italic"]);
    assert_eq!(
        focused_label(&runtime),
        Some("Italic".to_owned()),
        "a disabled member cannot take focus on press"
    );

    runtime
        .keydown_node(italic, Key::ArrowRight)
        .expect("drive");
    assert_eq!(*log.borrow(), ["bold", "italic", "italic"]);

    alt_key(&mut runtime, italic, 'b');
    assert_eq!(
        *log.borrow(),
        ["bold", "italic", "italic", "bold"],
        "the declared mnemonic activates its member once"
    );
}

#[test]
fn a_toolbar_toggle_keeps_the_action_toggle_model() {
    let log = log();
    let mut runtime = mount(ToolbarOptions::default(), Rc::clone(&log));
    let pin = label_id(&runtime, "Pin");

    click_pointer(&mut runtime, pin, 0);
    assert_eq!(*log.borrow(), ["pin:true"]);
    assert_eq!(
        state(element(&snapshot(&runtime), "Pin"), SnapshotState::Pressed),
        Some(true)
    );
    click_pointer(&mut runtime, pin, 200);
    assert_eq!(*log.borrow(), ["pin:true", "pin:false"]);

    runtime
        .change_node_with_subject(pin, true, ChangeSubject::Toggle)
        .expect("UIA toggle");
    assert_eq!(*log.borrow(), ["pin:true", "pin:false", "pin:true"]);
    assert_eq!(
        state(element(&snapshot(&runtime), "Pin"), SnapshotState::Pressed),
        Some(true)
    );
}

#[test]
fn sequential_focus_keeps_natural_tab_order_and_does_not_navigate() {
    let log = log();
    let mut runtime = mount(ToolbarOptions::default().sequential(), Rc::clone(&log));
    let presenting = snapshot(&runtime);
    for label in ["Bold", "Italic", "Center", "Pin"] {
        assert!(
            element(&presenting, label).attr("tab-index").is_none(),
            "sequential members keep their natural focusability"
        );
    }

    let bold = label_id(&runtime, "Bold");
    runtime.focus_node(bold).expect("focus Bold");
    runtime.keydown_node(bold, Key::ArrowRight).expect("right");
    assert_eq!(
        focused_label(&runtime),
        Some("Bold".to_owned()),
        "sequential toolbars do not install roving navigation"
    );
    assert!(log.borrow().is_empty());
}

#[test]
fn rtl_swaps_the_logical_left_and_right_arrows() {
    let mut runtime = mount(
        ToolbarOptions::default().direction(RovingDirection::Rtl),
        log(),
    );
    let bold = label_id(&runtime, "Bold");
    runtime.focus_node(bold).expect("focus Bold");
    runtime.keydown_node(bold, Key::ArrowLeft).expect("left");
    assert_eq!(focused_label(&runtime), Some("Italic".to_owned()));
    runtime.keydown_node(bold, Key::ArrowRight).expect("right");
    assert_eq!(focused_label(&runtime), Some("Bold".to_owned()));
}

#[test]
fn typeahead_matches_member_labels_across_groups() {
    let mut runtime = mount(
        ToolbarOptions::default().typeahead_timeout(Duration::ZERO),
        log(),
    );
    let bold = label_id(&runtime, "Bold");
    runtime.focus_node(bold).expect("focus Bold");
    type_character(&mut runtime, bold, 'i');
    assert_eq!(focused_label(&runtime), Some("Italic".to_owned()));
    type_character(&mut runtime, bold, 'p');
    assert_eq!(focused_label(&runtime), Some("Pin".to_owned()));
}

#[test]
fn arrows_stop_at_the_ends_when_wrapping_is_disabled() {
    let mut runtime = mount(
        ToolbarOptions::default()
            .wrap(false)
            .direction(RovingDirection::Ltr),
        log(),
    );
    let pin = label_id(&runtime, "Pin");
    runtime.focus_node(pin).expect("focus Pin");
    runtime.keydown_node(pin, Key::ArrowRight).expect("end");
    assert_eq!(focused_label(&runtime), Some("Pin".to_owned()));
    let bold = label_id(&runtime, "Bold");
    runtime.focus_node(bold).expect("focus Bold");
    runtime.keydown_node(bold, Key::ArrowLeft).expect("start");
    assert_eq!(focused_label(&runtime), Some("Bold".to_owned()));
}

#[test]
fn invalid_toolbars_are_rejected_at_mount() {
    let cases: Vec<Box<dyn Fn() -> MountResult<MountPlan>>> = vec![
        Box::new(|| {
            view! {
                <Toolbar
                    groups={vec![]}
                    label="  "
                    options={ToolbarOptions::default()}
                />
            }
        }),
        Box::new(|| {
            view! {
                <Toolbar
                    groups={vec![ToolbarGroup::new(vec![ToolbarButton::new("  ", || {})])]}
                    label="Editor"
                    options={ToolbarOptions::default()}
                />
            }
        }),
        Box::new(|| {
            view! {
                <Toolbar
                    groups={vec![ToolbarGroup::new(vec![ToolbarIconButton::new("Close", " ", || {})])]}
                    label="Editor"
                    options={ToolbarOptions::default()}
                />
            }
        }),
        Box::new(|| {
            view! {
                <Toolbar
                    groups={vec![ToolbarGroup::new(vec![
                        ToolbarButton::new("Bold", || {}).options(ActionOptions::default().access_key(' ')),
                    ])]}
                    label="Editor"
                    options={ToolbarOptions::default()}
                />
            }
        }),
        Box::new(|| {
            view! {
                <Toolbar
                    groups={vec![ToolbarGroup::labeled("  ", vec![ToolbarButton::new("Bold", || {})])]}
                    label="Editor"
                    options={ToolbarOptions::default()}
                />
            }
        }),
    ];
    for case in cases {
        let mut runtime = Runtime::with_clock(FakeClock::new());
        let error = runtime
            .mount(case)
            .expect_err("invalid toolbar is rejected");
        assert!(
            matches!(error, MountError::Component("Toolbar")),
            "{error:?}"
        );
    }
}

#[test]
fn shift_arrow_still_navigates() {
    let mut runtime = mount(ToolbarOptions::default(), log());
    let bold = label_id(&runtime, "Bold");
    runtime.focus_node(bold).expect("focus Bold");
    key_with(
        &mut runtime,
        bold,
        Key::ArrowRight,
        Modifiers::new(true, false, false, false),
    );
    assert_eq!(focused_label(&runtime), Some("Italic".to_owned()));
}
