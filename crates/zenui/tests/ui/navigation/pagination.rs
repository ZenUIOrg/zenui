//! `Pagination` 的结构、页面数学、边界、受控、紧凑模式与 UIA 矩阵。

use std::cell::RefCell;
use std::rc::Rc;

use zenui::prelude::*;
use zenui::presentation::{PresentationSnapshot, SnapshotElement, SnapshotOrientation};
use zenui::style::Property;
use zenui::style::vocabulary::Role;
use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};
use zenui::ui::{Pagination, PaginationCurrent, PaginationOptions};

use super::support::{click_pointer, label_id, only_role, snapshot, state, texts};

type Log = Rc<RefCell<Vec<usize>>>;

fn log() -> Log {
    Rc::new(RefCell::new(Vec::new()))
}

fn element<'a>(snapshot: &'a PresentationSnapshot, label: &str) -> &'a SnapshotElement {
    snapshot
        .find_label(label)
        .unwrap_or_else(|| panic!("labelled element `{label}`"))
}

fn mount(
    current: impl Into<PaginationCurrent>,
    total_pages: usize,
    options: PaginationOptions,
    log: Log,
) -> Runtime {
    let current = current.into();
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let on_change = {
                let log = Rc::clone(&log);
                move |page: usize, _details: ChangeDetails| log.borrow_mut().push(page)
            };
            view! {
                <Pagination
                    current={current}
                    total_pages={total_pages}
                    label="Results"
                    on_change={on_change}
                    options={options}
                />
            }
        })
        .expect("mount");
    runtime
}

/// 记录每次导航的目标页、原因与来源。
type Seen = Rc<RefCell<Vec<(usize, ChangeReason, ChangeSource)>>>;

fn mount_details(
    current: impl Into<PaginationCurrent>,
    total_pages: usize,
    options: PaginationOptions,
    seen: Seen,
    cancel: bool,
) -> Runtime {
    let current = current.into();
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let on_change = {
                let seen = Rc::clone(&seen);
                move |page: usize, details: ChangeDetails| {
                    seen.borrow_mut()
                        .push((page, details.reason(), details.source()));
                    if cancel {
                        details.cancel();
                    }
                }
            };
            view! {
                <Pagination
                    current={current}
                    total_pages={total_pages}
                    label="Results"
                    on_change={on_change}
                    options={options}
                />
            }
        })
        .expect("mount");
    runtime
}

#[test]
fn every_pagination_part_reports_its_own_reason() {
    let seen: Seen = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = mount_details(
        3_usize,
        5,
        PaginationOptions::default(),
        Rc::clone(&seen),
        false,
    );
    for (label, page, reason) in [
        ("Next page", 4_usize, ChangeReason::NextPress),
        ("Previous page", 3, ChangeReason::PreviousPress),
        ("First page", 1, ChangeReason::FirstPress),
        ("Last page", 5, ChangeReason::LastPress),
        ("3", 3, ChangeReason::ItemPress),
    ] {
        let node = label_id(&runtime, label);
        click_pointer(&mut runtime, node, 0);
        assert_eq!(
            seen.borrow().last().copied(),
            Some((page, reason, ChangeSource::Mouse)),
            "part `{label}`"
        );
    }
    assert_eq!(seen.borrow().len(), 5);
}

#[test]
fn a_cancelled_navigation_does_not_commit_the_uncontrolled_page() {
    let seen: Seen = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = mount_details(
        3_usize,
        5,
        PaginationOptions::default(),
        Rc::clone(&seen),
        true,
    );
    let four = label_id(&runtime, "4");
    click_pointer(&mut runtime, four, 0);
    // 取消后当前页仍是 3：下一页是 4，而不是 5。
    let next = label_id(&runtime, "Next page");
    click_pointer(&mut runtime, next, 200);
    assert_eq!(
        *seen.borrow(),
        [
            (4, ChangeReason::ItemPress, ChangeSource::Mouse),
            (4, ChangeReason::NextPress, ChangeSource::Mouse),
        ]
    );
}

fn selected(snapshot: &PresentationSnapshot, label: &str) -> Option<bool> {
    state(element(snapshot, label), SnapshotState::Selected)
}

#[test]
fn structure_publishes_a_named_group_and_a_selected_current_page() {
    let runtime = mount(3_usize, 5, PaginationOptions::default(), log());
    let presenting = snapshot(&runtime);

    let group = only_role(&presenting, Role::Group);
    assert_eq!(group.label(), Some("Results"));
    assert_eq!(
        group.semantics().orientation(),
        Some(SnapshotOrientation::Horizontal)
    );
    for page in 1..=5usize {
        let button = element(&presenting, &page.to_string());
        assert!(button.semantics().focusable());
        assert!(button.semantics().has_action(SnapshotAction::Click));
        assert_eq!(
            selected(&presenting, &page.to_string()),
            Some(page == 3),
            "only the current page is selected"
        );
    }
    for label in ["First page", "Previous page", "Next page", "Last page"] {
        let control = element(&presenting, label);
        assert!(control.semantics().focusable(), "{label} is in tab order");
        assert!(!control.disabled());
    }
}

#[test]
fn bounds_disable_first_previous_next_and_last_without_removing_them() {
    let mut runtime = mount(1_usize, 5, PaginationOptions::default(), log());
    let presenting = snapshot(&runtime);
    assert!(element(&presenting, "First page").disabled());
    assert!(element(&presenting, "Previous page").disabled());
    assert!(!element(&presenting, "Next page").disabled());
    assert!(!element(&presenting, "Last page").disabled());
    let previous = label_id(&runtime, "Previous page");
    assert!(runtime.focus_node(previous).is_err());

    runtime = mount(5_usize, 5, PaginationOptions::default(), log());
    let presenting = snapshot(&runtime);
    assert!(!element(&presenting, "First page").disabled());
    assert!(!element(&presenting, "Previous page").disabled());
    assert!(element(&presenting, "Next page").disabled());
    assert!(element(&presenting, "Last page").disabled());
}

#[test]
fn page_controls_navigate_once_and_respect_the_bounds() {
    let log = log();
    let mut runtime = mount(3_usize, 5, PaginationOptions::default(), Rc::clone(&log));

    let four = label_id(&runtime, "4");
    click_pointer(&mut runtime, four, 0);
    assert_eq!(*log.borrow(), [4]);
    assert_eq!(selected(&snapshot(&runtime), "4"), Some(true));
    assert_eq!(selected(&snapshot(&runtime), "3"), Some(false));

    click_pointer(&mut runtime, four, 200);
    assert_eq!(*log.borrow(), [4], "clicking the current page is inert");

    let next = label_id(&runtime, "Next page");
    click_pointer(&mut runtime, next, 400);
    assert_eq!(*log.borrow(), [4, 5]);
    let last = label_id(&runtime, "Last page");
    assert!(
        runtime.focus_node(last).is_err(),
        "Last is disabled on the last page"
    );
    click_pointer(&mut runtime, last, 600);
    assert_eq!(*log.borrow(), [4, 5], "a disabled bound control is inert");

    let previous = label_id(&runtime, "Previous page");
    click_pointer(&mut runtime, previous, 800);
    assert_eq!(*log.borrow(), [4, 5, 4]);
    let first = label_id(&runtime, "First page");
    click_pointer(&mut runtime, first, 1000);
    assert_eq!(*log.borrow(), [4, 5, 4, 1]);
    assert_eq!(selected(&snapshot(&runtime), "1"), Some(true));
}

#[test]
fn uia_selection_item_writes_navigate_like_a_pointer_click() {
    let log = log();
    let mut runtime = mount(3_usize, 5, PaginationOptions::default(), Rc::clone(&log));
    let four = label_id(&runtime, "4");
    runtime
        .change_node_with_subject(four, true, ChangeSubject::Selected)
        .expect("UIA select page 4");
    assert_eq!(*log.borrow(), [4]);
    assert_eq!(selected(&snapshot(&runtime), "4"), Some(true));
    let current = label_id(&runtime, "4");
    runtime
        .change_node_with_subject(current, false, ChangeSubject::Selected)
        .expect("removal is inert");
    assert_eq!(
        *log.borrow(),
        [4],
        "pagination always keeps a current page; removal proposes nothing"
    );
}

#[test]
fn keyboard_enter_and_space_activate_page_buttons() {
    let log = log();
    let mut runtime = mount(3_usize, 5, PaginationOptions::default(), Rc::clone(&log));
    let two = label_id(&runtime, "2");
    runtime.focus_node(two).expect("focus 2");
    runtime.keydown_node(two, Key::Enter).expect("enter");
    assert_eq!(*log.borrow(), [2]);
    let three = label_id(&runtime, "3");
    runtime.focus_node(three).expect("focus 3");
    runtime.keydown_node(three, Key::Space).expect("space");
    assert_eq!(*log.borrow(), [2, 3]);
}

#[test]
fn controlled_values_wait_for_the_parent_and_clamp_on_read() {
    let log = log();
    let holder: Rc<RefCell<Option<Signal<usize>>>> = Rc::new(RefCell::new(None));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            let holder = Rc::clone(&holder);
            move || {
                let page = signal(2_usize);
                *holder.borrow_mut() = Some(page);
                let on_change = {
                    let log = Rc::clone(&log);
                    move |next: usize, _details: ChangeDetails| log.borrow_mut().push(next)
                };
                view! {
                    <view>
                        <Pagination
                            current={page}
                            total_pages={5usize}
                            label="Results"
                            on_change={on_change}
                            options={PaginationOptions::default()}
                        />
                        <button
                            aria:label="sync-four"
                            on:click={move || page.set(4)}
                        >"sync"</button>
                        <button
                            aria:label="sync-zero"
                            on:click={move || page.set(0)}
                        >"zero"</button>
                    </view>
                }
            }
        })
        .expect("mount");
    let four = label_id(&runtime, "4");
    click_pointer(&mut runtime, four, 0);
    assert_eq!(*log.borrow(), [4]);
    assert_eq!(
        selected(&snapshot(&runtime), "2"),
        Some(true),
        "the controlled page stays authoritative until the parent writes"
    );

    let sync = label_id(&runtime, "sync-four");
    runtime.click_node(sync).expect("parent writes");
    assert_eq!(selected(&snapshot(&runtime), "4"), Some(true));
    assert_eq!(
        *log.borrow(),
        [4],
        "the parent write converges without feeding back a change"
    );

    let zero = label_id(&runtime, "sync-zero");
    runtime.click_node(zero).expect("out of range write");
    assert_eq!(
        selected(&snapshot(&runtime), "1"),
        Some(true),
        "an out-of-range controlled page is displayed clamped"
    );
}

#[test]
fn uncontrolled_pages_are_clamped_and_zero_pages_render_one_page() {
    let runtime = mount(0_usize, 5, PaginationOptions::default(), log());
    assert_eq!(selected(&snapshot(&runtime), "1"), Some(true));
    let runtime = mount(99_usize, 5, PaginationOptions::default(), log());
    assert_eq!(selected(&snapshot(&runtime), "5"), Some(true));

    let runtime = mount(9_usize, 0, PaginationOptions::default(), log());
    let presenting = snapshot(&runtime);
    assert_eq!(selected(&presenting, "1"), Some(true));
    assert!(
        presenting.find_label("2").is_none(),
        "zero pages never render a second page button"
    );
}

#[test]
fn the_window_folds_middle_pages_around_the_current_page() {
    let runtime = mount(20_usize, 40, PaginationOptions::default(), log());
    let presenting = snapshot(&runtime);
    for visible in ["1", "19", "20", "21", "40"] {
        assert!(
            presenting.find_label(visible).is_some(),
            "page {visible} is visible"
        );
    }
    for hidden in ["2", "18", "22", "39"] {
        assert!(
            presenting.find_label(hidden).is_none(),
            "page {hidden} is folded away"
        );
    }
    assert_eq!(
        runtime.texts().iter().filter(|text| *text == "…").count(),
        2,
        "both sides fold into an ellipsis"
    );

    let runtime = mount(3_usize, 40, PaginationOptions::default(), log());
    let presenting = snapshot(&runtime);
    for visible in ["1", "2", "3", "4", "40"] {
        assert!(presenting.find_label(visible).is_some());
    }
    assert_eq!(
        runtime.texts().iter().filter(|text| *text == "…").count(),
        1,
        "the single folded page on the near side is shown on the far side only"
    );
}

#[test]
fn compact_mode_replaces_the_page_row_with_a_summary() {
    let log = log();
    let mut runtime = mount(
        3_usize,
        10,
        PaginationOptions::default().compact(true),
        Rc::clone(&log),
    );
    assert!(
        runtime
            .presentation()
            .expect("snapshot")
            .find_label("1")
            .is_none()
    );
    assert!(
        runtime.texts().iter().any(|text| text == "Page 3 of 10"),
        "the compact summary reports the clamped page"
    );
    let next = label_id(&runtime, "Next page");
    click_pointer(&mut runtime, next, 0);
    assert_eq!(*log.borrow(), [4]);
    assert!(
        runtime.texts().iter().any(|text| text == "Page 4 of 10"),
        "the summary follows the committed page"
    );
    let first = label_id(&runtime, "First page");
    click_pointer(&mut runtime, first, 200);
    assert_eq!(*log.borrow(), [4, 1]);
}

#[test]
fn a_disabled_pagination_rejects_pointer_and_focus() {
    let log = log();
    let mut runtime = mount(
        3_usize,
        5,
        PaginationOptions::default().disabled(true),
        Rc::clone(&log),
    );
    let four = label_id(&runtime, "4");
    click_pointer(&mut runtime, four, 0);
    assert!(log.borrow().is_empty());
    assert!(runtime.focus_node(four).is_err());
    let presenting = snapshot(&runtime);
    assert!(element(&presenting, "4").disabled());
    assert!(element(&presenting, "Next page").disabled());
    assert_eq!(
        selected(&presenting, "3"),
        Some(true),
        "the committed page stays visible while disabled"
    );
}

#[test]
fn directional_icons_mirror_in_rtl() {
    let runtime = mount(3_usize, 5, PaginationOptions::default(), log());
    let presenting = snapshot(&runtime);
    let mirrored = presenting
        .elements()
        .filter(|element| element.tag() == "icon")
        .filter(|element| {
            element
                .styles()
                .iter()
                .any(|declaration| declaration.property() == Property::MirrorInRtl)
        })
        .count();
    assert_eq!(
        mirrored, 6,
        "first/last carry two mirrored chevrons and previous/next one"
    );
}

#[test]
fn page_slot_structure_keeps_buttons_as_direct_selection_items() {
    let runtime = mount(3_usize, 5, PaginationOptions::default(), log());
    let presenting = snapshot(&runtime);
    let group = only_role(&presenting, Role::Group);
    let direct: Vec<&SnapshotElement> = group
        .children()
        .filter_map(|child| child.as_element())
        .filter(|element| state(element, SnapshotState::Selected).is_some())
        .collect();
    assert_eq!(
        direct.len(),
        5,
        "every page button is a direct child; Show branches stay transparent"
    );
    assert_eq!(texts(group).iter().filter(|text| *text == "3").count(), 1);
}

#[test]
fn an_unnamed_pagination_is_rejected_at_mount() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! {
                <Pagination
                    current={1_usize}
                    total_pages={5usize}
                    label="  "
                    on_change={|_page: usize, _details: ChangeDetails| {}}
                    options={PaginationOptions::default()}
                />
            }
        })
        .expect_err("an unnamed pagination cannot be published");
    assert!(
        matches!(error, MountError::Component("Pagination")),
        "{error:?}"
    );
}
