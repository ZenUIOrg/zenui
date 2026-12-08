//! `Tabs` 的结构、指针、键盘、RTL、typeahead、受控与 UIA 矩阵。

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use zenui::prelude::*;
use zenui::presentation::SnapshotOrientation;
use zenui::style::vocabulary::Role;
use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};
use zenui::ui::behavior::roving::RovingDirection;
use zenui::ui::{TabEntry, Tabs, TabsOptions, TabsSelection};

use super::support::{
    alt_key, by_role, click_pointer, click_pointer_type, key_with, label_id, only_role, role_label,
    snapshot, state, tab_stop, texts, type_character,
};

fn mount_three(
    selection: TabsSelection,
    options: TabsOptions,
    log: Rc<RefCell<Vec<usize>>>,
) -> Runtime {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let on_change = {
                let log = Rc::clone(&log);
                move |index: usize, _| log.borrow_mut().push(index)
            };
            view! {
                <Tabs
                    tabs={vec![
                        TabEntry::new("Alpha")
                            .access_key('a')
                            .content(|| -> MountResult<MountPlan> {
                                view! { <text>"alpha body"</text> }
                            }),
                        TabEntry::new("Beta")
                            .content(|| -> MountResult<MountPlan> {
                                view! { <text>"beta body"</text> }
                            }),
                        TabEntry::new("Gamma")
                            .disabled(true)
                            .content(|| -> MountResult<MountPlan> {
                                view! { <text>"gamma body"</text> }
                            }),
                    ]}
                    selected={selection}
                    on_change={on_change}
                    options={options}
                />
            }
        })
        .expect("mount");
    runtime
}

fn log() -> Rc<RefCell<Vec<usize>>> {
    Rc::new(RefCell::new(Vec::new()))
}

#[test]
fn structure_publishes_tablist_tabs_and_only_the_selected_panel() {
    let runtime = mount_three(TabsSelection::from(0usize), TabsOptions::default(), log());
    let presenting = snapshot(&runtime);

    let list = only_role(&presenting, Role::TabList);
    assert_eq!(
        list.semantics().orientation(),
        Some(SnapshotOrientation::Horizontal),
        "the tablist declares its orientation for UIA"
    );

    let alpha = role_label(&presenting, Role::Tab, "Alpha");
    let beta = role_label(&presenting, Role::Tab, "Beta");
    let gamma = role_label(&presenting, Role::Tab, "Gamma");
    assert!(alpha.semantics().focusable());
    assert!(alpha.semantics().has_action(SnapshotAction::Click));
    assert!(
        alpha.semantics().has_action(SnapshotAction::Change),
        "SelectionItem writes reach the tab through change"
    );
    assert!(gamma.disabled(), "the disabled tab stays in the group");

    assert_eq!(state(alpha, SnapshotState::Selected), Some(true));
    assert_eq!(state(beta, SnapshotState::Selected), Some(false));
    assert_eq!(state(gamma, SnapshotState::Selected), Some(false));
    assert_eq!(tab_stop(alpha), Some(true), "the selected tab is the stop");
    assert_eq!(tab_stop(beta), Some(false));
    assert_eq!(tab_stop(gamma), Some(false));

    let panels = by_role(&presenting, Role::TabPanel);
    assert_eq!(panels.len(), 1, "unselected panels are not mounted");
    let panel = panels[0];
    assert_eq!(
        panel
            .semantics()
            .relations()
            .and_then(|relations| relations.labelled_by()),
        Some(alpha.id()),
        "the panel is named by its tab"
    );
    assert_eq!(
        alpha
            .semantics()
            .relations()
            .and_then(|relations| relations.controls()),
        Some(panel.id()),
        "the selected tab controls its panel"
    );
    assert_eq!(texts(panel), vec!["alpha body"]);
    assert!(
        !texts(panel).iter().any(|text| text.contains("beta")),
        "only the current panel content is exposed"
    );
}

#[test]
fn pointer_activation_selects_once_focuses_and_swaps_the_panel() {
    let log = log();
    let mut runtime = mount_three(
        TabsSelection::from(0usize),
        TabsOptions::default(),
        Rc::clone(&log),
    );
    let beta = label_id(&runtime, "Beta");
    let gamma = label_id(&runtime, "Gamma");

    click_pointer(&mut runtime, beta, 0);
    assert_eq!(*log.borrow(), [1], "one click is one selection proposal");
    assert_eq!(
        runtime
            .focused()
            .as_ref()
            .and_then(|focus| focus.label.clone()),
        Some("Beta".to_owned()),
        "the pressed tab receives focus"
    );
    let presenting = snapshot(&runtime);
    let beta_element = role_label(&presenting, Role::Tab, "Beta");
    assert_eq!(state(beta_element, SnapshotState::Selected), Some(true));
    assert_eq!(tab_stop(beta_element), Some(true));
    assert_eq!(
        texts(only_role(&presenting, Role::TabPanel)),
        vec!["beta body"]
    );

    click_pointer(&mut runtime, beta, 200);
    assert_eq!(
        *log.borrow(),
        [1],
        "re-selecting the current tab is not a new selection"
    );

    click_pointer(&mut runtime, gamma, 400);
    assert_eq!(*log.borrow(), [1], "a disabled tab rejects pointer input");
    assert!(
        runtime.focus_node(gamma).is_err(),
        "a disabled tab cannot take programmatic focus"
    );
}

#[test]
fn automatic_arrows_home_and_end_move_focus_and_selection_together() {
    let log = log();
    let mut runtime = mount_three(
        TabsSelection::from(0usize),
        TabsOptions::default(),
        Rc::clone(&log),
    );
    let alpha = label_id(&runtime, "Alpha");
    let beta = label_id(&runtime, "Beta");
    runtime.focus_node(alpha).expect("focus Alpha");

    runtime.keydown_node(alpha, Key::ArrowRight).expect("right");
    assert_eq!(*log.borrow(), [1]);
    assert_eq!(
        runtime
            .focused()
            .as_ref()
            .and_then(|focus| focus.label.clone()),
        Some("Beta".to_owned())
    );

    runtime.keydown_node(beta, Key::ArrowRight).expect("wrap");
    assert_eq!(
        *log.borrow(),
        [1, 0],
        "Gamma is disabled and skipped; the group wraps to Alpha"
    );

    runtime.keydown_node(alpha, Key::End).expect("end");
    assert_eq!(
        *log.borrow(),
        [1, 0, 1],
        "End stops at the last enabled tab"
    );

    runtime.keydown_node(beta, Key::Home).expect("home");
    assert_eq!(*log.borrow(), [1, 0, 1, 0]);

    let presenting = snapshot(&runtime);
    assert_eq!(
        state(
            role_label(&presenting, Role::Tab, "Alpha"),
            SnapshotState::Selected
        ),
        Some(true)
    );
}

#[test]
fn manual_activation_moves_focus_without_selecting_until_enter_or_space() {
    let log = log();
    let mut runtime = mount_three(
        TabsSelection::from(0usize),
        TabsOptions::default().manual(),
        Rc::clone(&log),
    );
    let alpha = label_id(&runtime, "Alpha");
    let beta = label_id(&runtime, "Beta");
    runtime.focus_node(alpha).expect("focus Alpha");

    runtime.keydown_node(alpha, Key::ArrowRight).expect("right");
    assert!(log.borrow().is_empty(), "navigation alone proposes nothing");
    let presenting = snapshot(&runtime);
    assert_eq!(
        state(
            role_label(&presenting, Role::Tab, "Alpha"),
            SnapshotState::Selected
        ),
        Some(true),
        "selection stays on the selected tab in manual mode"
    );
    assert_eq!(
        tab_stop(role_label(&presenting, Role::Tab, "Beta")),
        Some(true),
        "the tab stop follows focus"
    );

    runtime.keydown_node(beta, Key::Enter).expect("enter");
    assert_eq!(*log.borrow(), [1], "Enter activates the focused tab");

    runtime.keydown_node(beta, Key::Home).expect("home");
    assert_eq!(*log.borrow(), [1]);
    runtime.keydown_node(alpha, Key::Space).expect("space");
    assert_eq!(*log.borrow(), [1, 0], "Space activates the focused tab");
}

#[test]
fn arrows_stop_at_the_ends_when_wrapping_is_disabled() {
    let log = log();
    let mut runtime = mount_three(
        TabsSelection::from(1usize),
        TabsOptions::default().wrap(false),
        Rc::clone(&log),
    );
    let alpha = label_id(&runtime, "Alpha");
    let beta = label_id(&runtime, "Beta");
    runtime.focus_node(beta).expect("focus Beta");

    runtime
        .keydown_node(beta, Key::ArrowRight)
        .expect("end of group");
    assert!(
        log.borrow().is_empty(),
        "there is no next tab after the last enabled one"
    );
    assert_eq!(
        runtime
            .focused()
            .as_ref()
            .and_then(|focus| focus.label.clone()),
        Some("Beta".to_owned()),
        "focus stays on the last tab"
    );

    runtime
        .keydown_node(beta, Key::ArrowLeft)
        .expect("previous");
    assert_eq!(*log.borrow(), [0]);
    runtime
        .keydown_node(alpha, Key::ArrowLeft)
        .expect("start of group");
    assert_eq!(
        *log.borrow(),
        [0],
        "there is no previous tab before the first"
    );
}

#[test]
fn a_memo_selection_stays_controlled_and_reactive() {
    let log = log();
    let holder: Rc<RefCell<Option<Signal<Option<usize>>>>> = Rc::new(RefCell::new(None));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            let holder = Rc::clone(&holder);
            move || {
                let base = signal(Some(0usize));
                let selected = memo(move || base.get());
                *holder.borrow_mut() = Some(base);
                let on_change = {
                    let log = Rc::clone(&log);
                    move |index: usize, _| log.borrow_mut().push(index)
                };
                view! {
                    <view>
                        <Tabs
                            tabs={vec![
                                TabEntry::new("Alpha").content(|| -> MountResult<MountPlan> {
                                    view! { <text>"alpha body"</text> }
                                }),
                                TabEntry::new("Beta").content(|| -> MountResult<MountPlan> {
                                    view! { <text>"beta body"</text> }
                                }),
                            ]}
                            selected={selected}
                            on_change={on_change}
                            options={TabsOptions::default()}
                        />
                        <button
                            aria:label="sync-one"
                            on:click={move || base.set(Some(1))}
                        >"sync"</button>
                    </view>
                }
            }
        })
        .expect("mount");
    let beta = label_id(&runtime, "Beta");

    click_pointer(&mut runtime, beta, 0);
    assert_eq!(*log.borrow(), [1]);
    assert_eq!(
        state(
            role_label(&snapshot(&runtime), Role::Tab, "Beta"),
            SnapshotState::Selected
        ),
        Some(false),
        "a memo selection is still authoritative"
    );

    let sync = label_id(&runtime, "sync-one");
    runtime.click_node(sync).expect("parent writes");
    assert_eq!(
        state(
            role_label(&snapshot(&runtime), Role::Tab, "Beta"),
            SnapshotState::Selected
        ),
        Some(true),
        "the derived memo follows the parent signal"
    );
    assert_eq!(*log.borrow(), [1]);
}

#[test]
fn rtl_swaps_the_logical_left_and_right_arrows() {
    let log = log();
    let mut runtime = mount_three(
        TabsSelection::from(0usize),
        TabsOptions::default().direction(RovingDirection::Rtl),
        Rc::clone(&log),
    );
    let alpha = label_id(&runtime, "Alpha");
    let beta = label_id(&runtime, "Beta");
    runtime.focus_node(alpha).expect("focus Alpha");

    runtime.keydown_node(alpha, Key::ArrowLeft).expect("left");
    assert_eq!(
        *log.borrow(),
        [1],
        "Left moves to the next logical tab in RTL"
    );

    runtime.keydown_node(beta, Key::ArrowRight).expect("right");
    assert_eq!(
        *log.borrow(),
        [1, 0],
        "Right moves to the previous logical tab in RTL"
    );
}

#[test]
fn typeahead_matches_labels_and_alt_activates_the_declared_mnemonic() {
    let log = log();
    let mut runtime = mount_three(
        TabsSelection::from(0usize),
        TabsOptions::default().typeahead_timeout(Duration::from_secs(30)),
        Rc::clone(&log),
    );
    let alpha = label_id(&runtime, "Alpha");
    let beta = label_id(&runtime, "Beta");
    runtime.focus_node(alpha).expect("focus Alpha");

    type_character(&mut runtime, alpha, 'b');
    assert_eq!(*log.borrow(), [1], "typeahead moves and selects Beta");
    assert_eq!(
        runtime
            .focused()
            .as_ref()
            .and_then(|focus| focus.label.clone()),
        Some("Beta".to_owned())
    );

    alt_key(&mut runtime, beta, 'a');
    assert_eq!(
        *log.borrow(),
        [1, 0],
        "Alt+A reaches Alpha's access key and selects it once"
    );
    assert_eq!(
        runtime
            .focused()
            .as_ref()
            .and_then(|focus| focus.label.clone()),
        Some("Alpha".to_owned())
    );
}

#[test]
fn controlled_selection_waits_for_the_parent_and_never_feedback_emits() {
    let log = log();
    let holder: Rc<RefCell<Option<Signal<Option<usize>>>>> = Rc::new(RefCell::new(None));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            let holder = Rc::clone(&holder);
            move || {
                let selected = signal(Some(0usize));
                *holder.borrow_mut() = Some(selected);
                let on_change = {
                    let log = Rc::clone(&log);
                    move |index: usize, _| log.borrow_mut().push(index)
                };
                view! {
                    <view>
                        <Tabs
                            tabs={vec![
                                TabEntry::new("Alpha").content(|| -> MountResult<MountPlan> {
                                    view! { <text>"alpha body"</text> }
                                }),
                                TabEntry::new("Beta").content(|| -> MountResult<MountPlan> {
                                    view! { <text>"beta body"</text> }
                                }),
                            ]}
                            selected={selected}
                            on_change={on_change}
                            options={TabsOptions::default()}
                        />
                        <button
                            aria:label="sync-one"
                            on:click={move || selected.set(Some(1))}
                        >"sync"</button>
                    </view>
                }
            }
        })
        .expect("mount");
    let alpha = label_id(&runtime, "Alpha");
    let beta = label_id(&runtime, "Beta");

    click_pointer(&mut runtime, beta, 0);
    assert_eq!(*log.borrow(), [1], "one gesture emits one proposal");
    {
        let presenting = snapshot(&runtime);
        assert_eq!(
            state(
                role_label(&presenting, Role::Tab, "Beta"),
                SnapshotState::Selected
            ),
            Some(false),
            "the controlled value stays authoritative until the parent writes"
        );
        assert_eq!(
            texts(only_role(&presenting, Role::TabPanel)),
            vec!["alpha body"]
        );
    }

    let sync = label_id(&runtime, "sync-one");
    runtime.click_node(sync).expect("parent writes the value");
    {
        let presenting = snapshot(&runtime);
        assert_eq!(
            state(
                role_label(&presenting, Role::Tab, "Beta"),
                SnapshotState::Selected
            ),
            Some(true)
        );
        assert_eq!(
            texts(only_role(&presenting, Role::TabPanel)),
            vec!["beta body"]
        );
    }
    assert_eq!(
        *log.borrow(),
        [1],
        "the parent write converges without feeding back a change"
    );

    click_pointer(&mut runtime, beta, 200);
    assert_eq!(
        *log.borrow(),
        [1],
        "re-activating the already-selected tab proposes nothing"
    );

    click_pointer(&mut runtime, alpha, 400);
    assert_eq!(
        *log.borrow(),
        [1, 0],
        "a refused proposal is not re-emitted"
    );
    let presenting = snapshot(&runtime);
    assert_eq!(
        state(
            role_label(&presenting, Role::Tab, "Beta"),
            SnapshotState::Selected
        ),
        Some(true),
        "a refused proposal does not flip the local value"
    );
}

#[test]
fn uia_selection_item_writes_go_through_the_change_action() {
    let log = log();
    let mut runtime = mount_three(
        TabsSelection::from(0usize),
        TabsOptions::default(),
        Rc::clone(&log),
    );
    let beta = label_id(&runtime, "Beta");

    runtime
        .change_node_with_subject(beta, true, ChangeSubject::Selected)
        .expect("select Beta");
    assert_eq!(*log.borrow(), [1]);
    let presenting = snapshot(&runtime);
    assert_eq!(
        state(
            role_label(&presenting, Role::Tab, "Beta"),
            SnapshotState::Selected
        ),
        Some(true)
    );

    runtime
        .change_node_with_subject(beta, false, ChangeSubject::Selected)
        .expect("remove from selection");
    assert_eq!(
        *log.borrow(),
        [1],
        "a single-selection tab ignores removal instead of toggling"
    );
}

#[test]
fn an_out_of_range_initial_selection_leaves_no_tab_selected() {
    let runtime = mount_three(TabsSelection::from(9usize), TabsOptions::default(), log());
    let presenting = snapshot(&runtime);
    for label in ["Alpha", "Beta", "Gamma"] {
        assert_eq!(
            state(
                role_label(&presenting, Role::Tab, label),
                SnapshotState::Selected
            ),
            Some(false)
        );
    }
    assert_eq!(
        tab_stop(role_label(&presenting, Role::Tab, "Alpha")),
        Some(true),
        "the roving group still exposes one tab stop"
    );
    assert!(by_role(&presenting, Role::TabPanel).is_empty());
}

#[test]
fn unnamed_tabs_and_blank_mnemonics_are_rejected_at_mount() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! {
                <Tabs
                    tabs={vec![TabEntry::new("  ")]}
                    selected={TabsSelection::none()}
                    on_change={|_: usize, _| {}}
                    options={TabsOptions::default()}
                />
            }
        })
        .expect_err("an unnamed tab cannot be published");
    assert!(matches!(error, MountError::Component("Tabs")), "{error:?}");

    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! {
                <Tabs
                    tabs={vec![TabEntry::new("Alpha").access_key(' ')]}
                    selected={TabsSelection::none()}
                    on_change={|_: usize, _| {}}
                    options={TabsOptions::default()}
                />
            }
        })
        .expect_err("whitespace is not an activatable mnemonic");
    assert!(matches!(error, MountError::Component("Tabs")), "{error:?}");
}

/// 让 `key_with` 的导入在只使用辅助函数的用例里保持有意义。
#[test]
fn shift_arrow_still_navigates() {
    let log = log();
    let mut runtime = mount_three(
        TabsSelection::from(0usize),
        TabsOptions::default(),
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
    assert_eq!(
        *log.borrow(),
        [1],
        "Shift does not disable horizontal navigation"
    );
}

#[test]
fn tabs_change_details_report_reason_source_and_honour_cancel() {
    type DetailLog = Rc<RefCell<Vec<(usize, ChangeReason, ChangeSource)>>>;
    let seen: DetailLog = Rc::new(RefCell::new(Vec::new()));
    let cancel_next = Rc::new(std::cell::Cell::new(false));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let seen = Rc::clone(&seen);
            let cancel_next = Rc::clone(&cancel_next);
            move || {
                let on_change = {
                    let seen = Rc::clone(&seen);
                    let cancel_next = Rc::clone(&cancel_next);
                    move |index: usize, details: ChangeDetails| {
                        seen.borrow_mut()
                            .push((index, details.reason(), details.source()));
                        if cancel_next.get() {
                            details.cancel();
                        }
                    }
                };
                view! {
                    <Tabs
                        tabs={vec![
                            TabEntry::new("Alpha").content(|| -> MountResult<MountPlan> {
                                view! { <text>"alpha body"</text> }
                            }),
                            TabEntry::new("Beta").content(|| -> MountResult<MountPlan> {
                                view! { <text>"beta body"</text> }
                            }),
                        ]}
                        selected={TabsSelection::from(0usize)}
                        on_change={on_change}
                        options={TabsOptions::default()}
                    />
                }
            }
        })
        .expect("mount tabs");

    // 1. 触控点击触发 ItemPress + Touch。
    let beta = label_id(&runtime, "Beta");
    click_pointer_type(&mut runtime, beta, PointerType::Touch, 0);
    // 2. 键盘方向键触发 ListNavigation + Keyboard。
    key_with(
        &mut runtime,
        beta,
        Key::ArrowLeft,
        Modifiers::new(false, false, false, false),
    );
    // 3. UIA change_node_with_subject(Selected) 触发 ItemPress + Virtual。
    runtime
        .change_node_with_subject(beta, true, zenui::view::ChangeSubject::Selected)
        .expect("uia select");
    // 4. 非受控 cancel() 阻止提交，保留当前选中项与面板。
    cancel_next.set(true);
    let alpha = label_id(&runtime, "Alpha");
    click_pointer_type(&mut runtime, alpha, PointerType::Mouse, 200);
    assert_eq!(
        *seen.borrow(),
        vec![
            (1, ChangeReason::ItemPress, ChangeSource::Touch),
            (0, ChangeReason::ListNavigation, ChangeSource::Keyboard),
            (1, ChangeReason::ItemPress, ChangeSource::Virtual),
            (0, ChangeReason::ItemPress, ChangeSource::Mouse),
        ]
    );
    let presenting = snapshot(&runtime);
    assert_eq!(
        state(
            role_label(&presenting, Role::Tab, "Beta"),
            SnapshotState::Selected
        ),
        Some(true),
        "canceled change must keep the previous tab selected"
    );
    assert_eq!(
        texts(only_role(&presenting, Role::TabPanel)),
        vec!["beta body"]
    );

    // 受控模式：cancel() 阻止本次提案，但不阻碍父级后续写入收敛。
    let controlled_seen: DetailLog = Rc::new(RefCell::new(Vec::new()));
    let mut controlled_rt = Runtime::with_clock(FakeClock::new());
    controlled_rt
        .mount({
            let seen = Rc::clone(&controlled_seen);
            move || {
                let selected = signal(Some(0usize));
                let write = selected;
                view! {
                    <view>
                        <Tabs
                            tabs={vec![
                                TabEntry::new("Alpha").content(|| -> MountResult<MountPlan> {
                                    view! { <text>"alpha body"</text> }
                                }),
                                TabEntry::new("Beta").content(|| -> MountResult<MountPlan> {
                                    view! { <text>"beta body"</text> }
                                }),
                            ]}
                            selected={TabsSelection::Controlled(selected)}
                            on_change={move |index: usize, details: ChangeDetails| {
                                seen.borrow_mut()
                                    .push((index, details.reason(), details.source()));
                                details.cancel();
                            }}
                            options={TabsOptions::default()}
                        />
                        <button aria:label="Force beta" on:click={move || write.set(Some(1))}>"Force"</button>
                    </view>
                }
            }
        })
        .expect("mount controlled tabs");
    let beta = label_id(&controlled_rt, "Beta");
    click_pointer_type(&mut controlled_rt, beta, PointerType::Pen, 0);
    assert_eq!(
        *controlled_seen.borrow(),
        vec![(1, ChangeReason::ItemPress, ChangeSource::Pen)]
    );
    assert_eq!(
        state(
            role_label(&snapshot(&controlled_rt), Role::Tab, "Alpha"),
            SnapshotState::Selected
        ),
        Some(true)
    );
    controlled_rt
        .click_label("Force beta")
        .expect("parent sets beta");
    assert_eq!(
        state(
            role_label(&snapshot(&controlled_rt), Role::Tab, "Beta"),
            SnapshotState::Selected
        ),
        Some(true)
    );
}

#[test]
fn tabs_automatic_activation_focus_origin_distinguishes_keyboard_a11y_and_programmatic() {
    type DetailLog = Rc<RefCell<Vec<(usize, ChangeReason, ChangeSource)>>>;
    let seen: DetailLog = Rc::new(RefCell::new(Vec::new()));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let seen = Rc::clone(&seen);
        move || {
            view! {
                <view>
                    <button aria:label="Before">"Before"</button>
                    <Tabs
                        tabs={vec![
                            TabEntry::new("Alpha").content(|| -> MountResult<MountPlan> {
                                view! { <text>"alpha"</text> }
                            }),
                            TabEntry::new("Beta").content(|| -> MountResult<MountPlan> {
                                view! { <text>"beta"</text> }
                            }),
                        ]}
                        selected={TabsSelection::from(0usize)}
                        on_change={move |index: usize, details: ChangeDetails| {
                            seen.borrow_mut()
                                .push((index, details.reason(), details.source()));
                        }}
                        options={TabsOptions::default()}
                    />
                </view>
            }
        }
    })
    .expect("mount tabs");

    let alpha = label_id(&rt, "Alpha");
    let beta = label_id(&rt, "Beta");

    // 1. 辅助技术直接聚焦到 Beta -> FocusOrigin::Accessibility -> Virtual。
    rt.focus_node_with_origin(beta, FocusOrigin::Accessibility)
        .expect("a11y focus beta");

    // 2. 程序化直接聚焦到 Alpha -> FocusOrigin::Programmatic -> Programmatic。
    rt.focus_node(alpha).expect("programmatic focus alpha");

    // 3. 键盘方向键（触发键盘焦点转移）-> Keyboard。
    rt.keydown_node(alpha, Key::ArrowRight)
        .expect("arrow right to beta");

    assert_eq!(
        *seen.borrow(),
        vec![
            (1, ChangeReason::FocusIn, ChangeSource::Virtual),
            (0, ChangeReason::FocusIn, ChangeSource::Programmatic),
            (1, ChangeReason::ListNavigation, ChangeSource::Keyboard),
        ]
    );
}

#[test]
fn canceled_manual_tabs_pointer_click_keeps_focus_and_roving_tab_stop_aligned() {
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount(move || {
        view! {
            <Tabs
                tabs={vec![
                    TabEntry::new("Alpha").content(|| -> MountResult<MountPlan> {
                        view! { <text>"alpha body"</text> }
                    }),
                    TabEntry::new("Beta").content(|| -> MountResult<MountPlan> {
                        view! { <text>"beta body"</text> }
                    }),
                ]}
                selected={TabsSelection::from(0usize)}
                on_change={move |_index: usize, details: ChangeDetails| {
                    details.cancel();
                }}
                options={TabsOptions::default().manual()}
            />
        }
    })
    .expect("mount manual tabs");

    let alpha = label_id(&rt, "Alpha");
    let beta = label_id(&rt, "Beta");
    rt.focus_node(alpha).expect("focus Alpha");

    // 模拟宿主先在指针按下时聚焦 Beta，再派发点击；回调取消选择后：
    // 选中态保留在 Alpha，真实焦点在 Beta，且 roving tab stop（tab-index=0）必须与真实焦点保持一致在 Beta。
    rt.focus_node_with_origin(beta, FocusOrigin::Pointer(Some(PointerType::Mouse)))
        .expect("pointer focus Beta");
    click_pointer_type(&mut rt, beta, PointerType::Mouse, 100);

    let snap = snapshot(&rt);
    assert_eq!(snap.focus(), Some(beta), "real focus must stay on Beta");
    assert_eq!(
        state(
            role_label(&snap, Role::Tab, "Alpha"),
            SnapshotState::Selected
        ),
        Some(true),
        "canceled selection must stay on Alpha"
    );
    assert_eq!(
        state(
            role_label(&snap, Role::Tab, "Beta"),
            SnapshotState::Selected
        ),
        Some(false)
    );
    assert_eq!(
        tab_stop(role_label(&snap, Role::Tab, "Beta")),
        Some(true),
        "roving tab stop must stay aligned with focused tab Beta after cancel"
    );
    assert_eq!(
        tab_stop(role_label(&snap, Role::Tab, "Alpha")),
        Some(false),
        "non-focused tab Alpha must not steal tab-index=0 while Beta holds real focus"
    );
}
