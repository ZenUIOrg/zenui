//! 无样式 `Checkbox`、`Switch`、`RadioGroup`、`Toggle` 原语与 `zenui::shadcn` 皮肤的公共行为矩阵。
//!
//! 组件经 facade 的 `zenui::ui` / `zenui::shadcn` 挂载；断言只读取已提交快照与焦点投影，
//! 不访问内部 crate。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui::prelude::*;
use zenui::presentation::SnapshotAttr;
use zenui::shadcn::{
    Checkbox as ShadcnCheckbox, RadioGroup as ShadcnRadioGroup,
    RadioGroupItem as ShadcnRadioGroupItem, Switch as ShadcnSwitch, SwitchSize,
};
use zenui::style::Direction;
use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};
use zenui::ui::{
    BoolChange, Checkbox, CheckboxContext, CheckboxController, CheckboxIndicator, CheckboxValue,
    CheckedState, Radio, RadioGroup, RadioGroupContext, RadioGroupController, RadioIndicator,
    RadioOrientation, Switch, SwitchContext, SwitchController, SwitchThumb, SwitchValue, Toggle,
    ToggleValue,
};

fn labeled<'a>(snapshot: &'a PresentationSnapshot, label: &str) -> &'a SnapshotElement {
    snapshot
        .elements()
        .find(|element| element.label() == Some(label))
        .unwrap_or_else(|| panic!("committed node `{label}`"))
}

fn checked(runtime: &Runtime, label: &str) -> Option<bool> {
    labeled(&runtime.presentation().expect("snapshot"), label).checked()
}

fn first_child(element: &SnapshotElement) -> &SnapshotElement {
    element
        .children()
        .find_map(|child| match child {
            SnapshotNode::Element(element) => Some(element),
            SnapshotNode::Text(_) => None,
        })
        .expect("first child element")
}

fn selected(runtime: &Runtime, label: &str) -> Option<bool> {
    labeled(&runtime.presentation().expect("snapshot"), label)
        .semantics()
        .state(SnapshotState::Selected)
}

#[component]
fn CheckboxProbe(
    log: Rc<RefCell<Vec<bool>>>,
    apply: bool,
    disabled: bool,
    read_only: bool,
) -> MountResult<MountPlan> {
    let checked = signal(false);
    view! {
        <view>
            <Checkbox
                checked={checked}
                aria:label="Remember"
                access-key="r"
                disabled={disabled}
                read_only={read_only}
                on_checked_change={move |value: bool, _: ChangeDetails| {
                    log.borrow_mut().push(value);
                    if apply {
                        checked.set(value);
                    }
                }}
            />
        </view>
    }
}

#[test]
fn checkbox_is_unstyled_and_toggles_once_per_pointer_keyboard_and_access_key() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            move || {
                view! {
                    <CheckboxProbe log={log} apply={true} disabled={false} read_only={false} />
                }
            }
        })
        .expect("mount");
    let snap = runtime.presentation().expect("snapshot");
    let cb = labeled(&snap, "Remember");
    assert!(
        cb.style_set().is_empty(),
        "zenui::ui::Checkbox carries zero default visual styles"
    );
    assert!(cb.semantics().focusable());
    let id = cb.id();
    assert_eq!(checked(&runtime, "Remember"), Some(false));

    runtime.click_node(id).expect("click");
    assert_eq!(*log.borrow(), [true]);
    assert_eq!(checked(&runtime, "Remember"), Some(true));

    // Enter 不切换 Checkbox（WAI-ARIA APG 约束）。
    runtime.keydown_node(id, Key::Enter).expect("enter no-op");
    assert_eq!(*log.borrow(), [true], "Enter must not toggle a checkbox");

    runtime.keydown_node(id, Key::Space).expect("space");
    assert_eq!(*log.borrow(), [true, false]);
    assert_eq!(checked(&runtime, "Remember"), Some(false));

    runtime
        .dispatch_intent(Intent::keydown(
            id,
            Key::Character('r'),
            Modifiers::new(false, false, true, false),
        ))
        .expect("access key");
    assert_eq!(*log.borrow(), [true, false, true]);
    assert_eq!(checked(&runtime, "Remember"), Some(true));

    runtime.change_node(id, false).expect("assistive toggle");
    assert_eq!(*log.borrow(), [true, false, true, false]);
    assert_eq!(checked(&runtime, "Remember"), Some(false));

    runtime
        .dispatch_intent(Intent::keydown_with(
            id,
            Key::Space,
            Code::Other(0),
            Modifiers::new(false, false, false, false),
            true,
        ))
        .expect("auto-repeat");
    assert_eq!(
        *log.borrow(),
        [true, false, true, false],
        "key repeat does not add activations"
    );
}

#[component]
fn MixedCheckboxProbe(log: Rc<RefCell<Vec<bool>>>) -> MountResult<MountPlan> {
    let checked = signal(false);
    let indeterminate = signal(true);
    let ctx = CheckboxContext::with_options(
        CheckboxValue::controlled_indeterminate(checked, indeterminate),
        false,
        false,
        false,
        Some(BoolChange::new(move |value: bool, _: ChangeDetails| {
            log.borrow_mut().push(value);
            checked.set(value);
            indeterminate.set(false);
        })),
    );
    view! {
        <view>
            <Checkbox context={ctx} aria:label="Select all">
                <CheckboxIndicator context={ctx} />
            </Checkbox>
        </view>
    }
}

#[test]
fn a_mixed_checkbox_activates_to_checked_and_updates_indicator_data_attrs() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            move || view! { <MixedCheckboxProbe log={log} /> }
        })
        .expect("mount");
    let snapshot = runtime.presentation().expect("snapshot");
    let element = labeled(&snapshot, "Select all");
    assert_eq!(element.checked(), Some(false));
    assert_eq!(
        element.semantics().state(SnapshotState::Indeterminate),
        Some(true)
    );
    assert_eq!(
        first_child(element)
            .attr("data-indeterminate")
            .and_then(SnapshotAttr::as_bool),
        Some(true)
    );
    let id = element.id();

    runtime.click_node(id).expect("click");
    assert_eq!(*log.borrow(), [true]);
    let snapshot = runtime.presentation().expect("snapshot");
    let element = labeled(&snapshot, "Select all");
    assert_eq!(element.checked(), Some(true));
    assert_eq!(
        element.semantics().state(SnapshotState::Indeterminate),
        Some(false)
    );
    assert_eq!(
        first_child(element)
            .attr("data-checked")
            .and_then(SnapshotAttr::as_bool),
        Some(true),
        "indicator publishes data-checked for styling"
    );
}

#[test]
fn disabled_and_read_only_checkboxes_never_change_state() {
    for (disabled, read_only) in [(true, false), (false, true)] {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut runtime = Runtime::with_clock(FakeClock::new());
        runtime
            .mount({
                let log = Rc::clone(&log);
                move || {
                    view! {
                        <CheckboxProbe log={log} apply={true} disabled={disabled} read_only={read_only} />
                    }
                }
            })
            .expect("mount");
        let id = labeled(&runtime.presentation().expect("snapshot"), "Remember").id();

        let _ = runtime.click_node(id);
        let _ = runtime.keydown_node(id, Key::Space);
        let _ = runtime.change_node(id, true);
        assert!(log.borrow().is_empty());
        assert_eq!(checked(&runtime, "Remember"), Some(false));
    }
}

#[component]
fn ControlledCheckboxProbe(
    log: Rc<RefCell<Vec<bool>>>,
    pending: Rc<Cell<Option<bool>>>,
) -> MountResult<MountPlan> {
    let checked = signal(false);
    let commit_pending = Rc::clone(&pending);
    view! {
        <view>
            <Checkbox
                checked={checked}
                aria:label="Controlled"
                on_checked_change={move |value: bool, _: ChangeDetails| {
                    log.borrow_mut().push(value);
                    pending.set(Some(value));
                }}
            />
            <button
                aria:label="Commit"
                on:click={move || {
                    if let Some(value) = commit_pending.get() {
                        checked.set(value);
                    }
                }}
            >"Commit"</button>
        </view>
    }
}

#[test]
fn an_uncontrolled_checkbox_and_mixed_checkbox_commit_locally() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            move || {
                let log2 = Rc::clone(&log);
                view! {
                    <view>
                        <Checkbox
                            checked={false}
                            aria:label="Local"
                            on_checked_change={move |value: bool, _: ChangeDetails| log.borrow_mut().push(value)}
                        />
                        <Checkbox
                            checked={CheckboxValue::indeterminate()}
                            aria:label="LocalMixed"
                            on_checked_change={move |value: bool, _: ChangeDetails| log2.borrow_mut().push(value)}
                        />
                    </view>
                }
            }
        })
        .expect("mount");

    let local = labeled(&runtime.presentation().expect("snapshot"), "Local").id();
    runtime.click_node(local).expect("check");
    runtime.click_node(local).expect("uncheck");
    assert_eq!(checked(&runtime, "Local"), Some(false));

    let before = runtime.presentation().expect("snapshot");
    let mixed_el = labeled(&before, "LocalMixed");
    assert_eq!(
        mixed_el.semantics().state(SnapshotState::Indeterminate),
        Some(true)
    );
    let mixed = mixed_el.id();
    runtime.click_node(mixed).expect("activate mixed");
    let after = runtime.presentation().expect("snapshot");
    let mixed_el = labeled(&after, "LocalMixed");
    assert_eq!(mixed_el.checked(), Some(true));
    assert_eq!(
        mixed_el.semantics().state(SnapshotState::Indeterminate),
        Some(false)
    );
    assert_eq!(*log.borrow(), [true, false, true]);
}

#[test]
fn a_controlled_checkbox_does_not_commit_locally_or_double_emit() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let pending = Rc::new(Cell::new(None));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            let pending = Rc::clone(&pending);
            move || view! { <ControlledCheckboxProbe log={log} pending={pending} /> }
        })
        .expect("mount");
    let id = labeled(&runtime.presentation().expect("snapshot"), "Controlled").id();

    runtime.click_node(id).expect("proposal");
    runtime.click_node(id).expect("repeat proposal");
    assert_eq!(
        *log.borrow(),
        [true],
        "the unconfirmed proposal is emitted exactly once"
    );
    assert_eq!(checked(&runtime, "Controlled"), Some(false));

    let commit = labeled(&runtime.presentation().expect("snapshot"), "Commit").id();
    runtime.click_node(commit).expect("parent commits");
    assert_eq!(checked(&runtime, "Controlled"), Some(true));
    runtime.click_node(id).expect("reverse proposal");
    assert_eq!(*log.borrow(), [true, false]);
}

#[test]
fn a_switch_is_unstyled_uses_space_not_enter_and_syncs_thumb() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            move || {
                let on = signal(false);
                let ctx = SwitchContext::with_options(
                    on,
                    false,
                    false,
                    false,
                    Some(BoolChange::new(move |value: bool, _: ChangeDetails| {
                        log.borrow_mut().push(value);
                        on.set(value);
                    })),
                );
                view! {
                    <Switch context={ctx} aria:label="Wi-Fi">
                        <SwitchThumb context={ctx} />
                    </Switch>
                }
            }
        })
        .expect("mount");
    let snapshot = runtime.presentation().expect("snapshot");
    let element = labeled(&snapshot, "Wi-Fi");
    assert_eq!(element.semantics().role(), Some(Role::Switch));
    assert_eq!(element.checked(), Some(false));
    assert!(element.style_set().is_empty());
    let id = element.id();

    runtime.keydown_node(id, Key::Enter).expect("enter no-op");
    assert!(log.borrow().is_empty(), "Enter must not toggle a switch");

    runtime.keydown_node(id, Key::Space).expect("space");
    assert_eq!(*log.borrow(), [true]);
    assert_eq!(checked(&runtime, "Wi-Fi"), Some(true));
    let snapshot = runtime.presentation().expect("snapshot");
    assert_eq!(
        first_child(labeled(&snapshot, "Wi-Fi"))
            .attr("data-checked")
            .and_then(SnapshotAttr::as_bool),
        Some(true),
        "SwitchThumb receives data-checked"
    );

    runtime.click_node(id).expect("click");
    assert_eq!(*log.borrow(), [true, false]);
}

fn mount_radio(
    direction: Direction,
    read_only: bool,
    disabled: bool,
) -> (Runtime, Rc<RefCell<Vec<String>>>) {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            move || {
                let sel = signal(Some(String::from("small")));
                let ctx = RadioGroupContext::builder(sel)
                    .orientation(RadioOrientation::Horizontal)
                    .direction(direction)
                    .read_only(read_only)
                    .disabled(disabled)
                    .on_value_change(move |value: String, _: ChangeDetails| {
                        log.borrow_mut().push(value.clone());
                        sel.set(Some(value));
                    })
                    .build();
                view! {
                    <RadioGroup
                        context={ctx}
                        aria:label="Size"
                    >
                        <Radio context={ctx} value="small" aria:label="Small">
                            <RadioIndicator context={ctx} value="small" />
                        </Radio>
                        <Radio context={ctx} value="medium" disabled={true} aria:label="Medium" />
                        <Radio context={ctx} value="large" access-key="l" aria:label="Large" />
                    </RadioGroup>
                }
            }
        })
        .expect("mount");
    (runtime, log)
}

#[test]
fn radio_roving_skips_disabled_items_publishes_selected_and_data_checked_without_toggle() {
    let (mut runtime, log) = mount_radio(Direction::Ltr, false, false);
    let snapshot = runtime.presentation().expect("snapshot");
    let small_el = labeled(&snapshot, "Small");
    let small = small_el.id();
    assert_eq!(selected(&runtime, "Small"), Some(true));
    assert_eq!(selected(&runtime, "Medium"), Some(false));
    assert_eq!(
        small_el
            .attr("data-checked")
            .and_then(SnapshotAttr::as_bool),
        Some(true)
    );
    assert_eq!(
        small_el.toggle_state(),
        None,
        "radio items must not publish TogglePattern toggle_state"
    );
    assert_eq!(
        small_el.attr("tab-index").and_then(SnapshotAttr::as_bool),
        Some(true)
    );
    assert_eq!(
        labeled(&snapshot, "Large")
            .attr("tab-index")
            .and_then(SnapshotAttr::as_bool),
        Some(false)
    );

    runtime.focus_node(small).expect("focus");
    runtime.keydown_node(small, Key::ArrowRight).expect("right");
    assert_eq!(*log.borrow(), ["large"], "disabled medium item is skipped");
    assert_eq!(selected(&runtime, "Large"), Some(true));
    assert_eq!(selected(&runtime, "Small"), Some(false));
    assert_eq!(
        runtime.focused().and_then(|focus| focus.label),
        Some("Large".to_owned())
    );

    let large = labeled(&runtime.presentation().expect("snapshot"), "Large").id();
    runtime.keydown_node(large, Key::Space).expect("space");
    assert_eq!(
        *log.borrow(),
        ["large"],
        "re-selecting current item emits no duplicate change"
    );
}

#[test]
fn radio_assistive_change_rtl_access_key_read_only_and_disabled() {
    // 1. Assistive change never clears or selects disabled item.
    let (mut runtime, log) = mount_radio(Direction::Ltr, false, false);
    let snapshot = runtime.presentation().expect("snapshot");
    let medium = labeled(&snapshot, "Medium").id();
    let large = labeled(&snapshot, "Large").id();
    runtime.change_node(large, true).expect("select large");
    assert_eq!(*log.borrow(), ["large"]);
    runtime.change_node(large, false).expect("never deselect");
    assert_eq!(*log.borrow(), ["large"]);
    let _ = runtime.change_node(medium, true);
    assert_eq!(*log.borrow(), ["large"]);

    // 2. RTL swaps Left/Right while Home/End stay logical.
    let (mut runtime, log) = mount_radio(Direction::Rtl, false, false);
    let small = labeled(&runtime.presentation().expect("snapshot"), "Small").id();
    runtime.keydown_node(small, Key::ArrowLeft).expect("left");
    assert_eq!(*log.borrow(), ["large"]);
    let large = labeled(&runtime.presentation().expect("snapshot"), "Large").id();
    runtime.keydown_node(large, Key::Home).expect("home");
    assert_eq!(*log.borrow(), ["large", "small"]);

    // 3. Access key selects directly.
    let (mut runtime, log) = mount_radio(Direction::Ltr, false, false);
    let small = labeled(&runtime.presentation().expect("snapshot"), "Small").id();
    runtime
        .dispatch_intent(Intent::keydown(
            small,
            Key::Character('l'),
            Modifiers::new(false, false, true, false),
        ))
        .expect("access key");
    assert_eq!(*log.borrow(), ["large"]);

    // 4. Read-only moves focus without changing selection.
    let (mut runtime, log) = mount_radio(Direction::Ltr, true, false);
    let small = labeled(&runtime.presentation().expect("snapshot"), "Small").id();
    runtime.focus_node(small).expect("focus");
    runtime.keydown_node(small, Key::ArrowRight).expect("right");
    assert!(log.borrow().is_empty());
    assert_eq!(
        runtime.focused().and_then(|focus| focus.label),
        Some("Large".to_owned())
    );
    assert_eq!(selected(&runtime, "Small"), Some(true));

    // 5. Disabled group rejects all interaction.
    let (mut runtime, log) = mount_radio(Direction::Ltr, false, true);
    let snap = runtime.presentation().expect("snapshot");
    let _ = runtime.click_node(labeled(&snap, "Large").id());
    let _ = runtime.keydown_node(labeled(&snap, "Small").id(), Key::ArrowRight);
    assert!(log.borrow().is_empty());
    assert_eq!(selected(&runtime, "Small"), Some(true));
}

#[test]
fn controllers_and_shadcn_selection_skins_work_end_to_end() {
    let cb_ctrl = CheckboxController::new();
    let sw_ctrl = SwitchController::new();
    let rg_ctrl = RadioGroupController::new();
    let observed = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let cb_ctrl = cb_ctrl.clone();
            let sw_ctrl = sw_ctrl.clone();
            let rg_ctrl = rg_ctrl.clone();
            let observed = Rc::clone(&observed);
            move || {
                let radio_ctx = RadioGroupContext::new("a");
                let cb_run = cb_ctrl.clone();
                let sw_run = sw_ctrl.clone();
                let rg_run = rg_ctrl.clone();
                view! {
                    <view>
                        <ShadcnCheckbox
                            aria:label="SkinCheckbox"
                            checked={CheckedState::Indeterminate}
                            controller={cb_ctrl}
                        />
                        <ShadcnSwitch
                            aria:label="SkinSwitch"
                            size={SwitchSize::Sm}
                            checked={false}
                            controller={sw_ctrl}
                        />
                        <ShadcnRadioGroup
                            aria:label="SkinRadioGroup"
                            context={radio_ctx}
                            controller={rg_ctrl}
                        >
                            <ShadcnRadioGroupItem context={radio_ctx} value="a" aria:label="Option A" />
                            <ShadcnRadioGroupItem context={radio_ctx} value="b" aria:label="Option B" />
                        </ShadcnRadioGroup>
                        <button
                            aria:label="DriveSelectionControllers"
                            on:click={move |_| {
                                assert_eq!(cb_run.checked(), Some(CheckedState::Indeterminate));
                                assert!(cb_run.toggle());
                                assert_eq!(cb_run.checked(), Some(CheckedState::Checked));
                                assert!(sw_run.set_checked(true));
                                assert_eq!(sw_run.checked(), Some(true));
                                assert!(rg_run.set_value("b"));
                                assert_eq!(rg_run.value(), Some(String::from("b")));
                                observed.borrow_mut().push((
                                    cb_run.checked(),
                                    sw_run.checked(),
                                    rg_run.value(),
                                ));
                            }}
                        >"Drive"</button>
                    </view>
                }
            }
        })
        .expect("mount");

    assert!(cb_ctrl.is_attached());
    assert!(sw_ctrl.is_attached());
    assert!(rg_ctrl.is_attached());
    runtime
        .click_label("DriveSelectionControllers")
        .expect("drive selection controllers");
    assert_eq!(
        *observed.borrow(),
        vec![(
            Some(CheckedState::Checked),
            Some(true),
            Some(String::from("b"))
        )]
    );

    let snap = runtime.presentation().expect("snapshot");
    let skin_cb = labeled(&snap, "SkinCheckbox");
    assert_eq!(
        skin_cb.attr("data-slot").and_then(SnapshotAttr::as_text),
        Some("checkbox")
    );
    assert!(!skin_cb.style_set().is_empty());
    let skin_sw = labeled(&snap, "SkinSwitch");
    assert_eq!(
        skin_sw.attr("data-slot").and_then(SnapshotAttr::as_text),
        Some("switch")
    );
    assert_eq!(
        skin_sw.attr("data-size").and_then(SnapshotAttr::as_text),
        Some("sm")
    );
    let skin_opt_b = labeled(&snap, "Option B");
    assert_eq!(
        skin_opt_b.attr("data-slot").and_then(SnapshotAttr::as_text),
        Some("radio-group-item")
    );
    assert_eq!(selected(&runtime, "Option B"), Some(true));
}

/// 取消矩阵里的组件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Checkbox,
    Switch,
    Toggle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Owner {
    Uncontrolled,
    Controlled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Input {
    Pointer,
    Keyboard,
    Accessibility,
}

impl Input {
    const fn source(self) -> ChangeSource {
        match self {
            Self::Pointer => ChangeSource::Mouse,
            Self::Keyboard => ChangeSource::Keyboard,
            Self::Accessibility => ChangeSource::Virtual,
        }
    }
}

type Matrix = Rc<RefCell<Vec<(bool, ChangeReason, ChangeSource, bool)>>>;

fn record(seen: &Matrix, cancel: bool) -> impl Fn(bool, ChangeDetails) + 'static {
    let seen = Rc::clone(seen);
    move |value: bool, details: ChangeDetails| {
        if cancel {
            details.cancel();
        }
        seen.borrow_mut().push((
            value,
            details.reason(),
            details.source(),
            details.is_canceled(),
        ));
    }
}

#[component]
fn MatrixCheckbox(
    owner: Owner,
    initial: bool,
    cancel: bool,
    seen: Matrix,
) -> MountResult<MountPlan> {
    let value = signal(initial);
    let checked = match owner {
        Owner::Uncontrolled => CheckboxValue::from(initial),
        Owner::Controlled => CheckboxValue::controlled(value),
    };
    view! {
        <Checkbox
            checked={checked}
            aria:label="Cell"
            on_checked_change={record(&seen, cancel)}
        />
    }
}

#[component]
fn MatrixSwitch(owner: Owner, initial: bool, cancel: bool, seen: Matrix) -> MountResult<MountPlan> {
    let value = signal(initial);
    let checked = match owner {
        Owner::Uncontrolled => SwitchValue::from(initial),
        Owner::Controlled => SwitchValue::from(value),
    };
    view! {
        <Switch
            checked={checked}
            aria:label="Cell"
            on_checked_change={record(&seen, cancel)}
        />
    }
}

#[component]
fn MatrixToggle(owner: Owner, initial: bool, cancel: bool, seen: Matrix) -> MountResult<MountPlan> {
    let value = signal(initial);
    let pressed = match owner {
        Owner::Uncontrolled => ToggleValue::from(initial),
        Owner::Controlled => ToggleValue::from(value),
    };
    view! {
        <Toggle
            aria:label="Cell"
            pressed={pressed}
            on_pressed_change={record(&seen, cancel)}
        />
    }
}

fn mount_matrix(part: Part, owner: Owner, initial: bool, cancel: bool) -> (Runtime, Matrix) {
    let seen: Matrix = Rc::new(RefCell::new(Vec::new()));
    let probe = Rc::clone(&seen);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || match part {
            Part::Checkbox => view! {
                <MatrixCheckbox owner={owner} initial={initial} cancel={cancel} seen={Rc::clone(&probe)} />
            },
            Part::Switch => view! {
                <MatrixSwitch owner={owner} initial={initial} cancel={cancel} seen={Rc::clone(&probe)} />
            },
            Part::Toggle => view! {
                <MatrixToggle owner={owner} initial={initial} cancel={cancel} seen={Rc::clone(&probe)} />
            },
        })
        .expect("mount");
    (runtime, seen)
}

fn committed(runtime: &Runtime, part: Part) -> Option<bool> {
    let snapshot = runtime.presentation().expect("snapshot");
    let element = labeled(&snapshot, "Cell");
    match part {
        Part::Checkbox | Part::Switch => element.checked(),
        Part::Toggle => Some(element.pressed()),
    }
}

fn activate(runtime: &mut Runtime, input: Input, proposed: bool) {
    let node = labeled(&runtime.presentation().expect("snapshot"), "Cell").id();
    match input {
        Input::Pointer => {
            let rect = Rect::new(0.0, 0.0, 40.0, 20.0);
            for kind in [PointerEventKind::Down, PointerEventKind::Up] {
                runtime
                    .dispatch_pointer(
                        PointerInput::new(kind, 1, PointerType::Mouse, Point::new(4.0, 4.0))
                            .with_button(Some(MouseButton::Primary))
                            .with_hit_path(Some(HitPath::new(vec![HitLevel::new(node, rect)]))),
                    )
                    .expect("pointer turn");
            }
        }
        Input::Keyboard => {
            runtime.focus("Cell").expect("focus the control");
            runtime
                .dispatch_intent(Intent::keydown(node, Key::Space, Modifiers::default()))
                .expect("space down");
            runtime
                .dispatch_keyup_node(node, Key::Space, Code::Space, Modifiers::default())
                .expect("space up");
        }
        Input::Accessibility => {
            runtime
                .change_node(node, proposed)
                .expect("accessibility toggle");
        }
    }
}

#[test]
fn every_component_reports_one_reason_and_source_per_activation_in_both_directions() {
    for part in [Part::Checkbox, Part::Switch, Part::Toggle] {
        for owner in [Owner::Uncontrolled, Owner::Controlled] {
            for initial in [false, true] {
                for input in [Input::Pointer, Input::Keyboard, Input::Accessibility] {
                    for cancel in [false, true] {
                        let (mut runtime, seen) = mount_matrix(part, owner, initial, cancel);
                        activate(&mut runtime, input, !initial);
                        assert_eq!(
                            *seen.borrow(),
                            [(!initial, ChangeReason::Press, input.source(), cancel)],
                            "{part:?} {owner:?} initial={initial} {input:?} cancel={cancel}"
                        );
                        let expected = if owner == Owner::Uncontrolled && !cancel {
                            !initial
                        } else {
                            initial
                        };
                        assert_eq!(
                            committed(&runtime, part),
                            Some(expected),
                            "{part:?} {owner:?} initial={initial} {input:?} cancel={cancel}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn a_cancelled_change_is_withdrawn_so_the_same_request_is_asked_again() {
    for part in [Part::Checkbox, Part::Switch, Part::Toggle] {
        for owner in [Owner::Uncontrolled, Owner::Controlled] {
            for initial in [false, true] {
                let (mut runtime, seen) = mount_matrix(part, owner, initial, true);
                for _ in 0..2 {
                    activate(&mut runtime, Input::Keyboard, !initial);
                }
                assert_eq!(seen.borrow().len(), 2);
                assert!(
                    seen.borrow()
                        .iter()
                        .all(|entry| entry.0 == !initial && entry.3)
                );
                assert_eq!(committed(&runtime, part), Some(initial));
            }
        }
    }
}

#[test]
fn polymorphic_button_checkbox_and_switch_do_not_toggle_on_enter() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            let cb_render = PartRenderer::from(|part: PartContext| {
                let root = part.apply_to(zenui::view::element("button", Vec::new(), Vec::new()))?;
                Ok(MountPlan::new(vec![root]))
            });
            let sw_render = PartRenderer::from(|part: PartContext| {
                let root = part.apply_to(zenui::view::element("button", Vec::new(), Vec::new()))?;
                Ok(MountPlan::new(vec![root]))
            });
            view! {
                <view>
                    <Checkbox checked={false} aria:label="PolyCheck" render={cb_render} />
                    <Switch checked={false} aria:label="PolySwitch" render={sw_render} />
                </view>
            }
        })
        .expect("mount");

    let snap = runtime.presentation().expect("snap");
    let cb_id = labeled(&snap, "PolyCheck").id();
    let sw_id = labeled(&snap, "PolySwitch").id();

    runtime.focus_node(cb_id).expect("focus cb");
    runtime.keydown_node(cb_id, Key::Enter).expect("enter cb");
    assert_eq!(
        checked(&runtime, "PolyCheck"),
        Some(false),
        "polymorphic <button> Checkbox must not toggle on Enter"
    );
    runtime.keydown_node(cb_id, Key::Space).expect("space cb");
    assert_eq!(checked(&runtime, "PolyCheck"), Some(true));

    runtime.focus_node(sw_id).expect("focus sw");
    runtime.keydown_node(sw_id, Key::Enter).expect("enter sw");
    assert_eq!(
        checked(&runtime, "PolySwitch"),
        Some(false),
        "polymorphic <button> Switch must not toggle on Enter"
    );
    runtime.keydown_node(sw_id, Key::Space).expect("space sw");
    assert_eq!(checked(&runtime, "PolySwitch"), Some(true));
}

#[derive(Clone, Copy)]
struct BoolSigSlot(Signal<bool>);

impl PartialEq for BoolSigSlot {
    fn eq(&self, _other: &Self) -> bool {
        false
    }
}

#[component]
fn ShortLivedBoolSignals(
    dis_slot: Signal<Option<BoolSigSlot>>,
    ro_slot: Signal<Option<BoolSigSlot>>,
) -> MountResult<MountPlan> {
    let local_dis = signal(false);
    let local_ro = signal(false);
    view! {
        <button
            aria:label="CaptureShortLived"
            on:click={move |_| {
                dis_slot.set(Some(BoolSigSlot(local_dis)));
                ro_slot.set(Some(BoolSigSlot(local_ro)));
            }}
        >"Capture"</button>
    }
}

#[component]
fn StaleSelectionControls(
    dis_slot: Signal<Option<BoolSigSlot>>,
    ro_slot: Signal<Option<BoolSigSlot>>,
) -> MountResult<MountPlan> {
    let stale_dis = dis_slot
        .try_get_once()
        .ok()
        .flatten()
        .expect("dis signal")
        .0;
    let stale_ro = ro_slot.try_get_once().ok().flatten().expect("ro signal").0;
    let radio_ctx = RadioGroupContext::builder("a")
        .disabled(Read::from(stale_dis))
        .read_only(Read::from(stale_ro))
        .build();
    view! {
        <view>
            <Checkbox
                checked={false}
                disabled={Read::from(stale_dis)}
                read_only={Read::from(stale_ro)}
                aria:label="StaleCb"
            />
            <Switch
                checked={false}
                disabled={Read::from(stale_dis)}
                read_only={Read::from(stale_ro)}
                aria:label="StaleSw"
            />
            <RadioGroup context={radio_ctx} aria:label="StaleGroup">
                <Radio context={radio_ctx} value="a" aria:label="StaleRadio" />
            </RadioGroup>
        </view>
    }
}

#[test]
fn disposed_disabled_and_readonly_signals_fail_closed_in_published_semantics() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            let alive = signal(true);
            let dis_slot: Signal<Option<BoolSigSlot>> = signal(None);
            let ro_slot: Signal<Option<BoolSigSlot>> = signal(None);
            let mount_controls = signal(false);
            view! {
                <view>
                    <Show when={move || alive.get()}>
                        <ShortLivedBoolSignals dis_slot={dis_slot} ro_slot={ro_slot} />
                    </Show>
                    <button
                        aria:label="DisposeAndMount"
                        on:click={move |_| {
                            alive.set(false);
                            mount_controls.set(true);
                        }}
                    >"Go"</button>
                    <Show when={move || mount_controls.get()}>
                        <StaleSelectionControls dis_slot={dis_slot} ro_slot={ro_slot} />
                    </Show>
                </view>
            }
        })
        .expect("mount");

    runtime
        .click_label("CaptureShortLived")
        .expect("capture short-lived signals");
    runtime
        .click_label("DisposeAndMount")
        .expect("dispose source and mount controls");
    let snap = runtime.presentation().expect("snap");
    for name in ["StaleCb", "StaleSw", "StaleRadio"] {
        let el = labeled(&snap, name);
        assert!(
            el.disabled(),
            "{name} must publish disabled=true when its dynamic disabled source is disposed"
        );
        assert_eq!(
            el.semantics().state(SnapshotState::ReadOnly),
            Some(true),
            "{name} must publish ReadOnly=true when its dynamic read_only source is disposed"
        );
    }
    let group_el = labeled(&snap, "StaleGroup");
    assert!(group_el.disabled());
    assert_eq!(
        group_el.semantics().state(SnapshotState::ReadOnly),
        Some(true)
    );
}

#[test]
fn radio_group_dynamic_roster_preserves_single_tab_stop_document_order_and_rejects_duplicates() {
    // 1. 动态挂载选中项与置换成员时，观察结算与 deadline tick 均保持唯一 tab stop 且文档序导航正确。
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            let show_first = signal(false);
            let show_b = signal(false);
            let sel = signal(Some(String::from("b")));
            let ctx = RadioGroupContext::builder(sel)
                .orientation(RadioOrientation::Horizontal)
                .on_value_change(move |v: String, _| sel.set(Some(v)))
                .build();
            view! {
                <view>
                    <button aria:label="MountB" on:click={move |_| show_b.set(true)}>"MountB"</button>
                    <button aria:label="MountFirst" on:click={move |_| show_first.set(true)}>"MountFirst"</button>
                    <button aria:label="UnmountB" on:click={move |_| show_b.set(false)}>"UnmountB"</button>
                    <RadioGroup context={ctx} aria:label="DynRadio">
                        <Show when={move || show_first.get()}>
                            <Radio context={ctx} value="first" aria:label="FirstRadio" />
                        </Show>
                        <Radio context={ctx} value="mid" aria:label="MidRadio" />
                        <Show when={move || show_b.get()}>
                            <Radio context={ctx} value="b" aria:label="SelectedB">
                                <RadioIndicator context={ctx} value="b" />
                            </Radio>
                        </Show>
                    </RadioGroup>
                </view>
            }
        })
        .expect("mount");
    let _ = runtime.settle_observations().expect("settle initial");
    let snap = runtime.presentation().expect("snap0");
    assert_eq!(
        labeled(&snap, "MidRadio")
            .attr("tab-index")
            .and_then(SnapshotAttr::as_bool),
        Some(true)
    );

    // 动态挂载已选中成员 "b"：不得留下 MidRadio 与 SelectedB 两个并存 tab stop。
    runtime.click_label("MountB").expect("mount b");
    let _ = runtime.settle_observations().expect("settle mount b");
    let snap = runtime.presentation().expect("snap after mount b");
    assert_eq!(
        labeled(&snap, "MidRadio")
            .attr("tab-index")
            .and_then(SnapshotAttr::as_bool),
        Some(false),
        "MidRadio must yield tab stop when selected SelectedB dynamically mounts"
    );
    assert_eq!(
        labeled(&snap, "SelectedB")
            .attr("tab-index")
            .and_then(SnapshotAttr::as_bool),
        Some(true)
    );

    // 在 MidRadio 之前动态插入 FirstRadio：文档序应为 [FirstRadio, MidRadio, SelectedB]。
    runtime.click_label("MountFirst").expect("mount first");
    let _ = runtime.settle_observations().expect("settle mount first");
    let snap = runtime.presentation().expect("snap after mount first");
    let first_id = labeled(&snap, "FirstRadio").id();
    runtime.focus_node(first_id).expect("focus first");
    runtime
        .keydown_node(first_id, Key::ArrowRight)
        .expect("arrow right from first");
    assert_eq!(
        runtime.focused().and_then(|f| f.label),
        Some(String::from("MidRadio")),
        "ArrowRight from dynamically prepended FirstRadio must move in document order to MidRadio"
    );

    // 动态卸载 SelectedB 时调度修订号应推进，tick 后保留唯一 tab stop。
    let rev_before = runtime.schedule_revision();
    runtime.click_label("UnmountB").expect("unmount b");
    assert!(
        runtime.schedule_revision() > rev_before,
        "unmounting a Radio member must advance schedule_revision via DeadlineRegistration"
    );
    let _ = runtime.dispatch_tick().expect("tick after unmount");
    let snap = runtime.presentation().expect("snap after unmount b");
    let stops: Vec<&str> = ["FirstRadio", "MidRadio"]
        .into_iter()
        .filter(|name| {
            labeled(&snap, name)
                .attr("tab-index")
                .and_then(SnapshotAttr::as_bool)
                == Some(true)
        })
        .collect();
    assert_eq!(
        stops.len(),
        1,
        "exactly one tab stop must remain: {stops:?}"
    );

    // 2. 重复键与空键在挂载期返回 MountError::Component。
    let mut dup_rt = Runtime::with_clock(FakeClock::new());
    let dup_err = dup_rt
        .mount(|| {
            let ctx = RadioGroupContext::new("a");
            view! {
                <RadioGroup context={ctx} aria:label="DupGroup">
                    <Radio context={ctx} value="a" aria:label="A1" />
                    <Radio context={ctx} value="a" aria:label="A2" />
                </RadioGroup>
            }
        })
        .expect_err("duplicate radio keys must be rejected");
    assert!(matches!(dup_err, MountError::Component("Radio")));

    let mut empty_rt = Runtime::with_clock(FakeClock::new());
    let empty_err = empty_rt
        .mount(|| {
            let ctx = RadioGroupContext::new("a");
            view! {
                <RadioGroup context={ctx} aria:label="EmptyGroup">
                    <Radio context={ctx} value="" aria:label="Empty" />
                </RadioGroup>
            }
        })
        .expect_err("empty radio key must be rejected");
    assert!(matches!(empty_err, MountError::Component("Radio")));
}

#[test]
fn live_disposal_and_poisoned_memo_gates_fail_closed_and_heal_on_selection_controls() {
    // 1. 存活期销毁动态 disabled/read_only 信号：已挂载控件在同一 turn 立即从可交互切为 fail-closed。
    let cb_hits = Rc::new(Cell::new(0_u32));
    let sw_hits = Rc::new(Cell::new(0_u32));
    let mut live_rt = Runtime::with_clock(FakeClock::new());
    live_rt
        .mount({
            let cb_hits = Rc::clone(&cb_hits);
            let sw_hits = Rc::clone(&sw_hits);
            move || {
                let alive = signal(true);
                let mount_controls = signal(false);
                let dis_slot: Signal<Option<BoolSigSlot>> = signal(None);
                let ro_slot: Signal<Option<BoolSigSlot>> = signal(None);
                #[component]
                fn LiveControls(
                    dis_slot: Signal<Option<BoolSigSlot>>,
                    ro_slot: Signal<Option<BoolSigSlot>>,
                    cb_hits: Rc<Cell<u32>>,
                    sw_hits: Rc<Cell<u32>>,
                ) -> MountResult<MountPlan> {
                    let s_dis = dis_slot.try_get_once().ok().flatten().expect("dis").0;
                    let s_ro = ro_slot.try_get_once().ok().flatten().expect("ro").0;
                    let radio_ctx = RadioGroupContext::builder("a")
                        .disabled(Read::from(s_dis))
                        .read_only(Read::from(s_ro))
                        .build();
                    view! {
                        <view>
                            <Checkbox
                                checked={false}
                                disabled={Read::from(s_dis)}
                                read_only={Read::from(s_ro)}
                                on_checked_change={move |_, _| cb_hits.set(cb_hits.get() + 1)}
                                aria:label="LiveCb"
                            />
                            <Switch
                                checked={false}
                                disabled={Read::from(s_dis)}
                                read_only={Read::from(s_ro)}
                                on_checked_change={move |_, _| sw_hits.set(sw_hits.get() + 1)}
                                aria:label="LiveSw"
                            />
                            <RadioGroup context={radio_ctx} aria:label="LiveGroup">
                                <Radio context={radio_ctx} value="a" aria:label="LiveRadio" />
                            </RadioGroup>
                        </view>
                    }
                }
                let live_show = zenui::view::Children::from(move || {
                    let cb = Rc::clone(&cb_hits);
                    let sw = Rc::clone(&sw_hits);
                    Ok(MountPlan::new(vec![zenui::view::show(
                        mount_controls,
                        move || {
                            let cb = Rc::clone(&cb);
                            let sw = Rc::clone(&sw);
                            view! {
                                <LiveControls
                                    dis_slot={dis_slot}
                                    ro_slot={ro_slot}
                                    cb_hits={cb}
                                    sw_hits={sw}
                                />
                            }
                        },
                        None,
                    )]))
                });
                view! {
                    <view>
                        <Show when={move || alive.get()}>
                            <ShortLivedBoolSignals dis_slot={dis_slot} ro_slot={ro_slot} />
                        </Show>
                        <button aria:label="MountWhileAlive" on:click={move |_| mount_controls.set(true)}>"Mount"</button>
                        <button aria:label="KillSource" on:click={move |_| alive.set(false)}>"Kill"</button>
                        {live_show}
                    </view>
                }
            }
        })
        .expect("mount live disposal");

    live_rt.click_label("CaptureShortLived").expect("capture");
    live_rt
        .click_label("MountWhileAlive")
        .expect("mount controls while source alive");
    let before = live_rt.presentation().expect("before kill");
    for name in ["LiveCb", "LiveSw", "LiveRadio"] {
        assert!(!labeled(&before, name).disabled(), "{name} starts enabled");
        assert_ne!(
            labeled(&before, name)
                .semantics()
                .state(SnapshotState::ReadOnly),
            Some(true),
            "{name} starts editable"
        );
    }

    let kill_report = live_rt.click_label("KillSource").expect("kill source");
    assert!(
        kill_report.errors().is_empty(),
        "live disposal errors: {:?}",
        kill_report.errors()
    );
    let after = live_rt.presentation().expect("after kill");
    for name in ["LiveCb", "LiveSw", "LiveRadio"] {
        assert!(
            labeled(&after, name).disabled(),
            "{name} must flip disabled=true in same turn on live source disposal"
        );
        assert_eq!(
            labeled(&after, name)
                .semantics()
                .state(SnapshotState::ReadOnly),
            Some(true),
            "{name} must flip ReadOnly=true in same turn on live source disposal"
        );
    }
    let _ = live_rt.click_label("LiveCb");
    let _ = live_rt.click_label("LiveSw");
    assert_eq!(cb_hits.get(), 0);
    assert_eq!(sw_hits.get(), 0);

    // 2. 毒化 Memo<bool>（直接 Memo 与 Read::from(memo) 两条路径）须失败关闭并在恢复后自动解锁。
    let mut poison_rt = Runtime::with_clock(FakeClock::new());
    poison_rt
        .mount(|| {
            let boom = signal(false);
            let bad_dis = memo(move || {
                if boom.get() {
                    panic!("disabled memo boom");
                }
                false
            });
            let bad_ro = memo(move || {
                if boom.get() {
                    panic!("readonly memo boom");
                }
                false
            });
            let radio_ctx = RadioGroupContext::builder("a")
                .disabled(bad_dis)
                .read_only(Read::from(bad_ro))
                .build();
            view! {
                <view>
                    <button aria:label="BreakMemo" on:click={move |_| boom.set(true)}>"Break"</button>
                    <button aria:label="HealMemo" on:click={move |_| boom.set(false)}>"Heal"</button>
                    <Checkbox checked={false} disabled={bad_dis} read_only={Read::from(bad_ro)} aria:label="PoisonCb" />
                    <Switch checked={false} disabled={Read::from(bad_dis)} read_only={bad_ro} aria:label="PoisonSw" />
                    <RadioGroup context={radio_ctx} aria:label="PoisonGroup">
                        <Radio context={radio_ctx} value="a" aria:label="PoisonRadioA" />
                        <Radio context={radio_ctx} value="b" aria:label="PoisonRadioB" />
                    </RadioGroup>
                </view>
            }
        })
        .expect("mount poisoned memo controls");

    let s0 = poison_rt.presentation().expect("s0");
    assert!(!labeled(&s0, "PoisonCb").disabled());
    assert!(!labeled(&s0, "PoisonSw").disabled());
    assert!(!labeled(&s0, "PoisonRadioA").disabled());

    poison_rt.click_label("BreakMemo").expect("poison memos");
    let s1 = poison_rt.presentation().expect("s1");
    for name in ["PoisonCb", "PoisonSw", "PoisonRadioA"] {
        assert!(
            labeled(&s1, name).disabled(),
            "{name} must fail closed on poisoned Memo"
        );
        assert_eq!(
            labeled(&s1, name)
                .semantics()
                .state(SnapshotState::ReadOnly),
            Some(true),
            "{name} must publish ReadOnly=true on poisoned Memo"
        );
    }
    let _ = poison_rt.click_label("PoisonCb");
    let _ = poison_rt.click_label("PoisonSw");
    assert_eq!(checked(&poison_rt, "PoisonCb"), Some(false));
    assert_eq!(checked(&poison_rt, "PoisonSw"), Some(false));

    // 毒化恢复回相同值 `false`：重新开放交互。
    poison_rt.click_label("HealMemo").expect("heal memos");
    let s2 = poison_rt.presentation().expect("s2");
    for name in ["PoisonCb", "PoisonSw", "PoisonRadioA"] {
        assert!(
            !labeled(&s2, name).disabled(),
            "{name} must recover when memo heals"
        );
    }
    poison_rt
        .click_label("PoisonCb")
        .expect("click recovered cb");
    poison_rt
        .click_label("PoisonSw")
        .expect("click recovered sw");
    assert_eq!(checked(&poison_rt, "PoisonCb"), Some(true));
    assert_eq!(checked(&poison_rt, "PoisonSw"), Some(true));
}

#[test]
fn radio_group_replacement_swaps_for_reorder_reentrant_disabled_and_indicator_disabled() {
    use zenui::model::{FilterId, FilterSpec, Row, SchemaBuilder, Store as RowStore};

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct RadioRow {
        key: &'static str,
        label: &'static str,
    }
    impl Row for RadioRow {
        type Key = &'static str;
        fn key(&self) -> Self::Key {
            self.key
        }
    }
    const ALL: FilterId = FilterId::new(0);
    struct AllFilter;
    impl FilterSpec<RadioRow> for AllFilter {
        fn id(&self) -> FilterId {
            ALL
        }
        fn watched_fields(&self) -> &'static [zenui::model::FieldId] {
            &[]
        }
        fn matches(&self, _: &RadioRow) -> bool {
            true
        }
    }

    // 1. `<Show>` 同键切换（then/fallback 共用 value="a"）合法成功，
    //    替换分支内部真重复键回滚并保留旧分支，与存活兄弟冲突的动态重复被拒绝。
    let mut swap_rt = Runtime::with_clock(FakeClock::new());
    swap_rt
        .mount(|| {
            let adv = signal(false);
            let bad_swap = signal(false);
            let extra_dup = signal(false);
            let item_dis = signal(false);
            let ctx = RadioGroupContext::new("a");
            let b_disabled = ctx.is_checked("a");
            view! {
                <view>
                    <button aria:label="SwapA" on:click={move |_| adv.set(!adv.get())}>"Swap"</button>
                    <button aria:label="BadSwap" on:click={move |_| bad_swap.set(true)}>"BadSwap"</button>
                    <button aria:label="ExtraDup" on:click={move |_| extra_dup.set(true)}>"ExtraDup"</button>
                    <button aria:label="ToggleItemDis" on:click={move |_| item_dis.set(!item_dis.get())}>"Dis"</button>
                    <RadioGroup context={ctx} aria:label="SwapGroup">
                        <Show
                            when={move || adv.get()}
                            fallback={move || view! { <Radio context={ctx} value="a" aria:label="BasicA" /> }}
                        >
                            <Radio context={ctx} value="a" aria:label="AdvancedA" />
                        </Show>
                        <Show
                            when={move || bad_swap.get()}
                            fallback={move || view! {
                                <Radio context={ctx} value="m" disabled={item_dis} aria:label="MidM">
                                    <RadioIndicator context={ctx} value="m" keep_mounted={true} />
                                </Radio>
                            }}
                        >
                            <view>
                                <Radio context={ctx} value="m" aria:label="DupM1" />
                                <Radio context={ctx} value="m" aria:label="DupM2" />
                            </view>
                        </Show>
                        <Radio context={ctx} value="b" disabled={b_disabled} aria:label="DependentB" />
                        <Show when={move || extra_dup.get()}>
                            <Radio context={ctx} value="a" aria:label="ConflictA" />
                        </Show>
                    </RadioGroup>
                </view>
            }
        })
        .expect("mount radio swap");

    // 验证单项 RadioIndicator data-disabled 跟随 item_dis 变化（false -> true -> false）。
    let ind_disabled = |rt: &Runtime| -> Option<bool> {
        let snap = rt.presentation().expect("snap");
        first_child(labeled(&snap, "MidM"))
            .attr("data-disabled")
            .and_then(SnapshotAttr::as_bool)
    };
    assert_eq!(ind_disabled(&swap_rt), Some(false));
    swap_rt.click_label("ToggleItemDis").expect("disable m");
    assert_eq!(ind_disabled(&swap_rt), Some(true));
    swap_rt.click_label("ToggleItemDis").expect("re-enable m");
    assert_eq!(ind_disabled(&swap_rt), Some(false));

    // `<Show>` then/fallback 同键切换成功（且未因依赖 ctx.is_checked("a") 的 DependentB 触发 BorrowMutError）。
    let swap_report = swap_rt.click_label("SwapA").expect("swap a branch");
    assert!(
        swap_report.errors().is_empty(),
        "valid Show branch swap reusing key must succeed cleanly: {:?}",
        swap_report.errors()
    );
    let snap = swap_rt.presentation().expect("after swap");
    assert!(snap.find_label("AdvancedA").is_some());
    assert!(snap.find_label("BasicA").is_none());
    assert!(
        labeled(&snap, "DependentB").disabled(),
        "DependentB disabled={{ctx.is_checked(\"a\")}} must stay reactive without BorrowMutError"
    );

    // 替换分支内部含两个重复 "m"：拒绝提交并回滚保留旧分支 MidM。
    let bad_report = swap_rt.click_label("BadSwap").expect("bad swap");
    assert!(
        !bad_report.errors().is_empty(),
        "duplicate inside replacement must fail"
    );
    let snap = swap_rt.presentation().expect("after bad swap");
    assert!(
        snap.find_label("MidM").is_some(),
        "old branch MidM must survive rollback"
    );
    assert!(snap.find_label("DupM1").is_none());

    // 与存活兄弟 "a" 冲突的动态重复挂载被拒绝。
    let dup_report = swap_rt.click_label("ExtraDup").expect("extra dup");
    assert!(
        !dup_report.errors().is_empty(),
        "dynamic duplicate sibling must be rejected"
    );
    assert!(
        swap_rt
            .presentation()
            .expect("snap")
            .find_label("ConflictA")
            .is_none()
    );

    // 2. Keyed `<For>` 原子行替换 + 纯重排同一 turn 自动重算唯一 tab stop 与方向键文档序。
    let schema = SchemaBuilder::new()
        .filter(AllFilter)
        .build()
        .expect("schema");
    let store = RowStore::new(schema);
    let (id_a, _) = store
        .insert(RadioRow {
            key: "a",
            label: "RowA",
        })
        .expect("a");
    let (id_b, _) = store
        .insert(RadioRow {
            key: "b",
            label: "RowB",
        })
        .expect("b");
    let (id_c, _) = store
        .insert(RadioRow {
            key: "c",
            label: "RowC",
        })
        .expect("c");

    let mut for_rt = Runtime::with_clock(FakeClock::new());
    for_rt
        .mount({
            let store = store.clone();
            move || {
                let ctx = RadioGroupContext::builder(None::<String>)
                    .orientation(RadioOrientation::Horizontal)
                    .build();
                let rows = store.rows(AllFilter).expect("rows");
                let store_reorder = store.clone();
                let store_replace = store.clone();
                view! {
                    <view>
                        <button aria:label="ReorderCBA" on:click={move |_| {
                            let _ = store_reorder.reorder(&[id_c, id_b, id_a]);
                        }}>"Reorder"</button>
                        <button aria:label="ReplaceB" on:click={move |_| {
                            let _ = store_replace.transaction(|txn| {
                                txn.remove(id_b)?;
                                txn.insert(RadioRow { key: "b", label: "RowBNew" })?;
                                Ok::<(), zenui::model::StoreError>(())
                            });
                        }}>"ReplaceB"</button>
                        <RadioGroup context={ctx} aria:label="ForRadioGroup">
                            <For each={rows} key={|r: &RadioRow| r.key}>
                                {move |row: RowView<RadioRow>| {
                                    let val = row.key();
                                    let lbl = match val {
                                        "a" => "RowA",
                                        "c" => "RowC",
                                        _ => if row.id() == id_b { "RowB" } else { "RowBNew" },
                                    };
                                    view! { <Radio context={ctx} value={val} aria:label={once(lbl.to_owned())} /> }
                                }}
                            </For>
                        </RadioGroup>
                    </view>
                }
            }
        })
        .expect("mount for radio group");

    let _ = for_rt.settle_observations().expect("initial settle");
    let s0 = for_rt.presentation().expect("s0");
    assert_eq!(
        labeled(&s0, "RowA")
            .attr("tab-index")
            .and_then(SnapshotAttr::as_bool),
        Some(true)
    );

    // 纯重排 `[A, B, C] -> [C, B, A]`：同一 turn（不调用 settle_observations）tab stop 立即切到 RowC！
    for_rt.click_label("ReorderCBA").expect("reorder to C B A");
    let s1 = for_rt.presentation().expect("s1");
    assert_eq!(
        labeled(&s1, "RowC")
            .attr("tab-index")
            .and_then(SnapshotAttr::as_bool),
        Some(true),
        "pure keyed For reorder must move RadioGroup tab stop to new first member in same turn"
    );
    assert_eq!(
        labeled(&s1, "RowA")
            .attr("tab-index")
            .and_then(SnapshotAttr::as_bool),
        Some(false)
    );
    let c_id = labeled(&s1, "RowC").id();
    for_rt.focus_node(c_id).expect("focus c");
    for_rt
        .keydown_node(c_id, Key::ArrowRight)
        .expect("arrow right from c");
    assert_eq!(
        for_rt.focused().and_then(|f| f.label),
        Some(String::from("RowB"))
    );

    // 原子 `<For>` 行替换（旧 RowId 删除 + 同 key `"b"` 新 RowId 插入）：无伪造重复键错误。
    let replace_report = for_rt.click_label("ReplaceB").expect("replace b row");
    assert!(
        replace_report.errors().is_empty(),
        "atomic For row replacement reusing radio key must succeed: {:?}",
        replace_report.errors()
    );
    let s2 = for_rt.presentation().expect("s2");
    assert!(s2.find_label("RowBNew").is_some());
    assert!(s2.find_label("RowB").is_none());
}

#[test]
fn polymorphic_button_selection_controls_ignore_modified_enter_and_space_and_preserve_bubble() {
    let bubble_hits = Rc::new(Cell::new(0_u32));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let bubble_hits = Rc::clone(&bubble_hits);
        move || {
            let as_button = || {
                PartRenderer::from(|part: PartContext| {
                    let root = part.apply_to(zenui::view::element("button", Vec::new(), Vec::new()))?;
                    Ok(MountPlan::new(vec![root]))
                })
            };
            let radio_ctx = RadioGroupContext::new("a");
            view! {
                <view on:keydown_bubble={move |_: &mut KeyEvent| bubble_hits.set(bubble_hits.get() + 1)}>
                    <Checkbox checked={false} render={as_button()} aria:label="PolyBtnCb" />
                    <Switch checked={false} render={as_button()} aria:label="PolyBtnSw" />
                    <RadioGroup context={radio_ctx} aria:label="PolyBtnGroup">
                        <Radio context={radio_ctx} value="a" render={as_button()} aria:label="PolyBtnRadioA" />
                        <Radio context={radio_ctx} value="b" render={as_button()} aria:label="PolyBtnRadioB" />
                    </RadioGroup>
                </view>
            }
        }
    })
    .expect("mount polymorphic button controls");

    let snap = rt.presentation().expect("snap");
    let cb_id = labeled(&snap, "PolyBtnCb").id();
    let sw_id = labeled(&snap, "PolyBtnSw").id();
    let rb_id = labeled(&snap, "PolyBtnRadioB").id();

    let ctrl = Modifiers::new(false, true, false, false);
    let alt = Modifiers::new(false, false, true, false);
    let meta = Modifiers::new(false, false, false, true);

    for (target, label) in [
        (cb_id, "PolyBtnCb"),
        (sw_id, "PolyBtnSw"),
        (rb_id, "PolyBtnRadioB"),
    ] {
        rt.focus_node(target).expect("focus");
        for mods in [ctrl, alt, meta] {
            let before_bubbles = bubble_hits.get();
            rt.dispatch_intent(Intent::keydown(target, Key::Enter, mods))
                .expect("modified enter");
            assert!(
                bubble_hits.get() > before_bubbles,
                "{label} must preserve shortcut bubbling on modified Enter"
            );
        }
        let before_bubbles = bubble_hits.get();
        rt.dispatch_intent(Intent::keydown(target, Key::Space, ctrl))
            .expect("ctrl+space down");
        rt.dispatch_intent(Intent::keyup(target, Key::Space, ctrl))
            .expect("ctrl+space up");
        assert!(
            bubble_hits.get() > before_bubbles,
            "{label} must preserve shortcut bubbling on Ctrl+Space"
        );
    }

    assert_eq!(
        checked(&rt, "PolyBtnCb"),
        Some(false),
        "Checkbox must not toggle on modified Enter/Space"
    );
    assert_eq!(
        checked(&rt, "PolyBtnSw"),
        Some(false),
        "Switch must not toggle on modified Enter/Space"
    );
    assert_eq!(
        selected(&rt, "PolyBtnRadioB"),
        Some(false),
        "Radio must not select on modified Enter/Space"
    );
}

#[test]
fn selection_controls_show_swap_rollback_initial_show_tab_stop_reentrant_cb_and_cached_reads() {
    use zenui::ui::StringChange;

    // 1. `<Show>` 分支替换与失败拟议回滚不得解除 Checkbox/Switch/RadioGroup 控制器绑定或破坏宿主同步。
    type EventSnapshot = (CheckedState, bool, Option<String>);
    let cb_ctrl = CheckboxController::new();
    let sw_ctrl = SwitchController::new();
    let rg_ctrl = RadioGroupController::new();
    let read_from_event: Rc<RefCell<Vec<EventSnapshot>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let cb_ctrl = cb_ctrl.clone();
        let sw_ctrl = sw_ctrl.clone();
        let rg_ctrl = rg_ctrl.clone();
        let read_from_event = Rc::clone(&read_from_event);
        move || {
            let swap = signal(false);
            let trigger_fail = signal(false);
            let show_a = signal(false);
            let cb_ctx = CheckboxContext::new(false);
            let sw_ctx = SwitchContext::new(false);
            let rg_ctx = RadioGroupContext::new(None::<String>);
            let (cb1, cb2, cb3) = (cb_ctrl.clone(), cb_ctrl.clone(), cb_ctrl.clone());
            let (sw1, sw2, sw3) = (sw_ctrl.clone(), sw_ctrl.clone(), sw_ctrl.clone());
            let (rg1, rg2, rg3) = (rg_ctrl.clone(), rg_ctrl.clone(), rg_ctrl.clone());
            let swap_show = zenui::view::Children::from(move || {
                let (cb1, sw1, rg1) = (cb1.clone(), sw1.clone(), rg1.clone());
                let (cb2, sw2, rg2) = (cb2.clone(), sw2.clone(), rg2.clone());
                Ok(MountPlan::new(vec![zenui::view::show(
                    swap,
                    move || {
                        let (c, s, r) = (cb2.clone(), sw2.clone(), rg2.clone());
                        view! {
                            <view>
                                <Checkbox context={cb_ctx} controller={c} aria:label="CbNew" />
                                <Switch context={sw_ctx} controller={s} aria:label="SwNew" />
                                <RadioGroup context={rg_ctx} controller={r} aria:label="RgNew">
                                    <Radio context={rg_ctx} value="a" aria:label="NewA" />
                                    <Radio context={rg_ctx} value="b" aria:label="NewB" />
                                </RadioGroup>
                            </view>
                        }
                    },
                    Some(zenui::view::ChildrenFactory::from(move || {
                        let (c, s, r) = (cb1.clone(), sw1.clone(), rg1.clone());
                        view! {
                            <view>
                                <Checkbox context={cb_ctx} controller={c} aria:label="CbOld" />
                                <Switch context={sw_ctx} controller={s} aria:label="SwOld" />
                                <RadioGroup context={rg_ctx} controller={r} aria:label="RgOld">
                                    <Show when={move || show_a.get()}>
                                        <Radio context={rg_ctx} value="a" aria:label="OldA" />
                                    </Show>
                                    <Show when={move || true}>
                                        <Radio context={rg_ctx} value="b" aria:label="OldB" />
                                    </Show>
                                </RadioGroup>
                            </view>
                        }
                    })),
                )]))
            });
            let fail_show = zenui::view::Children::from(move || {
                let (cb3, sw3, rg3) = (cb3.clone(), sw3.clone(), rg3.clone());
                Ok(MountPlan::new(vec![zenui::view::show(
                    trigger_fail,
                    move || {
                        let (c, s, r) = (cb3.clone(), sw3.clone(), rg3.clone());
                        view! {
                            <view>
                                <Checkbox context={cb_ctx} controller={c} aria:label="CbFail" />
                                <Switch context={sw_ctx} controller={s} aria:label="SwFail" />
                                <RadioGroup context={rg_ctx} controller={r} aria:label="RgFail">
                                    <Radio context={rg_ctx} value="" aria:label="InvalidEmptyRadio" />
                                </RadioGroup>
                            </view>
                        }
                    },
                    None,
                )]))
            });
            let reads = Rc::clone(&read_from_event);
            view! {
                <view>
                    <button aria:label="DoSwap" on:click={move |_| swap.set(true)}>"Swap"</button>
                    <button aria:label="DoFail" on:click={move |_| trigger_fail.set(!trigger_fail.get())}>"Fail"</button>
                    <button aria:label="ShowA" on:click={move |_| show_a.set(true)}>"ShowA"</button>
                    <button
                        aria:label="ReadCachedInEvent"
                        on:click={move |_| {
                            // 事件阶段调用无参 Read 访问器不得触发 CreationError，且读到真实最新值。
                            let s = cb_ctx.state().read_once().unwrap();
                            let w = sw_ctx.checked().read_once().unwrap();
                            let r = rg_ctx.value().read_once().unwrap();
                            reads.borrow_mut().push((s, w, r));
                        }}
                    >"ReadCached"</button>
                    {swap_show}
                    {fail_show}
                    <button
                        aria:label="DriveControllers"
                        on:click={move |_| {
                            assert!(cb_ctrl.is_attached());
                            assert!(sw_ctrl.is_attached());
                            assert!(rg_ctrl.is_attached());
                            assert!(cb_ctrl.toggle());
                            assert!(sw_ctrl.toggle());
                            assert!(rg_ctrl.set_value("b"));
                        }}
                    >"Drive"</button>
                </view>
            }
        }
    })
    .expect("mount");

    // 1a. 初始 `<Show when={true}>` 子节点 `OldB` 订阅 `core.root.track_subtree_structure()`；
    // 同 turn 展开前置 `ShowA` 后绝不能留下双 tab stop（`OldA` 与 `OldB` 同时 `tab-index=true`）。
    rt.click_label("ShowA").expect("show a");
    let snap_ab = rt.presentation().expect("snap ab");
    assert_eq!(
        labeled(&snap_ab, "OldA")
            .attr("tab-index")
            .and_then(SnapshotAttr::as_bool),
        Some(true),
        "OldA should take sole tab stop in the same turn"
    );
    assert_eq!(
        labeled(&snap_ab, "OldB")
            .attr("tab-index")
            .and_then(SnapshotAttr::as_bool),
        Some(false),
        "OldB under initial Show(true) must lose tab stop in the same turn (no dual tab stop)"
    );

    // 1b. `<Show>` 替换分支后三个控制器仍保持绑定，失败拟议分支回滚后亦不解除绑定。
    let swap_rep = rt.click_label("DoSwap").expect("swap");
    assert!(swap_rep.errors().is_empty(), "{:?}", swap_rep.errors());
    assert!(cb_ctrl.is_attached() && sw_ctrl.is_attached() && rg_ctrl.is_attached());

    let fail_rep = rt.click_label("DoFail").expect("fail speculative");
    assert!(!fail_rep.errors().is_empty());
    assert!(
        cb_ctrl.is_attached() && sw_ctrl.is_attached() && rg_ctrl.is_attached(),
        "failed speculative branch rollback must not detach surviving controllers"
    );
    // 关闭失败的拟议分支，使后续 Drive/Read 回合能干净验证零 CreationError。
    let _ = rt.click_label("DoFail").expect("clear speculative fail");

    let drive_rep = rt.click_label("DriveControllers").expect("drive");
    assert!(drive_rep.errors().is_empty(), "{:?}", drive_rep.errors());
    let read_rep = rt.click_label("ReadCachedInEvent").expect("read cached");
    assert!(
        read_rep.errors().is_empty(),
        "calling cached Context::state/checked/value inside event handler must not produce CreationError: {:?}",
        read_rep.errors()
    );
    assert_eq!(
        *read_from_event.borrow(),
        vec![(CheckedState::Checked, true, Some(String::from("b")))]
    );

    // 2. 重入共享回调（BoolChange / StringChange）fail-closed：内部调用返回 false 且不静默提交。
    let cb_b = CheckboxController::new();
    let sw_b = SwitchController::new();
    let rg_b = RadioGroupController::new();
    let nested_results: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(Vec::new()));
    let mut reent_rt = Runtime::with_clock(FakeClock::new());
    reent_rt
        .mount({
            let cb_b = cb_b.clone();
            let sw_b = sw_b.clone();
            let rg_b = rg_b.clone();
            let nested_results = Rc::clone(&nested_results);
            move || {
                let shared_cb = BoolChange::new({
                    let cb_b = cb_b.clone();
                    let res = Rc::clone(&nested_results);
                    move |_, _| {
                        res.borrow_mut().push(cb_b.set_checked(CheckedState::Checked));
                    }
                });
                let shared_sw = BoolChange::new({
                    let sw_b = sw_b.clone();
                    let res = Rc::clone(&nested_results);
                    move |_, _| {
                        res.borrow_mut().push(sw_b.set_checked(true));
                    }
                });
                let shared_rg = StringChange::new({
                    let rg_b = rg_b.clone();
                    let res = Rc::clone(&nested_results);
                    move |_, _| {
                        res.borrow_mut().push(rg_b.set_value("y"));
                    }
                });
                let rg_ctx_a = RadioGroupContext::builder("x")
                    .on_value_change(shared_rg.clone())
                    .build();
                let rg_ctx_b = RadioGroupContext::builder("x")
                    .on_value_change(shared_rg)
                    .build();
                let shared_cb_a = shared_cb.clone();
                let shared_sw_a = shared_sw.clone();
                view! {
                    <view>
                        <Checkbox checked={false} on_checked_change={shared_cb_a} aria:label="ReentCbA" />
                        <Checkbox checked={false} controller={cb_b} on_checked_change={shared_cb} aria:label="ReentCbB" />
                        <Switch checked={false} on_checked_change={shared_sw_a} aria:label="ReentSwA" />
                        <Switch checked={false} controller={sw_b} on_checked_change={shared_sw} aria:label="ReentSwB" />
                        <RadioGroup context={rg_ctx_a} aria:label="ReentRgA">
                            <Radio context={rg_ctx_a} value="x" aria:label="ReentRgAX" />
                            <Radio context={rg_ctx_a} value="y" aria:label="ReentRgAY" />
                        </RadioGroup>
                        <RadioGroup context={rg_ctx_b} controller={rg_b} aria:label="ReentRgB">
                            <Radio context={rg_ctx_b} value="x" aria:label="ReentRgBX" />
                            <Radio context={rg_ctx_b} value="y" aria:label="ReentRgBY" />
                        </RadioGroup>
                    </view>
                }
            }
        })
        .expect("mount reentrant");

    reent_rt.click_label("ReentCbA").expect("click cb a");
    reent_rt.click_label("ReentSwA").expect("click sw a");
    reent_rt.click_label("ReentRgAY").expect("click rg ay");
    assert_eq!(
        *nested_results.borrow(),
        vec![false, false, false],
        "reentrant shared callbacks must fail closed and refuse to commit"
    );
    assert_eq!(checked(&reent_rt, "ReentCbB"), Some(false));
    assert_eq!(checked(&reent_rt, "ReentSwB"), Some(false));
    assert_eq!(selected(&reent_rt, "ReentRgBY"), Some(false));
}

#[test]
fn radio_group_for_prepend_same_turn_tab_stop_and_cyclic_disabled_gate_recovery() {
    use zenui::Memo;
    use zenui::model::{FilterId, FilterSpec, Row, SchemaBuilder, Store as RowStore};

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct RadioRow {
        key: &'static str,
    }
    impl Row for RadioRow {
        type Key = &'static str;
        fn key(&self) -> Self::Key {
            self.key
        }
    }
    const ALL: FilterId = FilterId::new(0);
    struct AllFilter;
    impl FilterSpec<RadioRow> for AllFilter {
        fn id(&self) -> FilterId {
            ALL
        }
        fn watched_fields(&self) -> &'static [zenui::model::FieldId] {
            &[]
        }
        fn matches(&self, _: &RadioRow) -> bool {
            true
        }
    }

    // 1. `<RadioGroup>` 内 `<For>` 在单次事务中前置插入新行 `[X, A, B]`：
    //    同一 turn 内 `RowX` 立即获得唯一 `tab-index=true`，旧首项 `RowA` 立刻降为 `false`。
    let schema = SchemaBuilder::new()
        .filter(AllFilter)
        .build()
        .expect("schema");
    let store = RowStore::new(schema);
    let (id_a, _) = store.insert(RadioRow { key: "a" }).expect("insert a");
    let (id_b, _) = store.insert(RadioRow { key: "b" }).expect("insert b");

    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let store = store.clone();
        move || {
            let ctx = RadioGroupContext::new(None::<String>);
            let rows = store.rows(AllFilter).expect("rows");
            let store_prepend = store.clone();
            view! {
                <view>
                    <button
                        aria:label="PrependX"
                        on:click={move |_| {
                            let _ = store_prepend.transaction(|txn| {
                                let id_x = txn.insert(RadioRow { key: "x" })?;
                                txn.reorder(&[id_x, id_a, id_b])?;
                                Ok::<(), zenui::model::StoreError>(())
                            });
                        }}
                    >"Prepend"</button>
                    <RadioGroup context={ctx} aria:label="PrependRadioGroup">
                        <For each={rows} key={|r: &RadioRow| r.key}>
                            {move |row: RowView<RadioRow>| {
                                let k = row.key();
                                let label = format!("Row{}", k.to_ascii_uppercase());
                                view! { <Radio context={ctx} value={k} aria:label={once(label)} /> }
                            }}
                        </For>
                    </RadioGroup>
                </view>
            }
        }
    })
    .expect("mount prepend radio group");

    let s0 = rt.presentation().expect("s0");
    assert_eq!(
        labeled(&s0, "RowA")
            .attr("tab-index")
            .and_then(SnapshotAttr::as_bool),
        Some(true)
    );
    assert_eq!(
        labeled(&s0, "RowB")
            .attr("tab-index")
            .and_then(SnapshotAttr::as_bool),
        Some(false)
    );

    let rep = rt.click_label("PrependX").expect("prepend x");
    assert!(rep.errors().is_empty(), "{:?}", rep.errors());
    let s1 = rt.presentation().expect("s1");
    assert_eq!(
        labeled(&s1, "RowX")
            .attr("tab-index")
            .and_then(SnapshotAttr::as_bool),
        Some(true),
        "prepended For row must immediately own RadioGroup tab-index in the same turn"
    );
    assert_eq!(
        labeled(&s1, "RowA")
            .attr("tab-index")
            .and_then(SnapshotAttr::as_bool),
        Some(false),
        "previous first For row must release tab-index in the same turn"
    );
    assert_eq!(
        labeled(&s1, "RowB")
            .attr("tab-index")
            .and_then(SnapshotAttr::as_bool),
        Some(false)
    );

    // 2. Checkbox 绑定会瞬态成环的 `disabled` memo：成环时 fail-closed 禁用，解除成环后自动恢复可交互。
    let mut gate_rt = Runtime::with_clock(FakeClock::new());
    gate_rt
        .mount(|| {
            let cyclic = signal(false);
            let self_slot: Rc<RefCell<Option<Memo<bool>>>> = Rc::new(RefCell::new(None));
            let dis = {
                let self_slot = Rc::clone(&self_slot);
                memo(move || {
                    if cyclic.get() {
                        self_slot.borrow().expect("self").get()
                    } else {
                        false
                    }
                })
            };
            *self_slot.borrow_mut() = Some(dis);
            view! {
                <view>
                    <button aria:label="BreakGate" on:click={move |_| cyclic.set(true)}>"Break"</button>
                    <button aria:label="HealGate" on:click={move |_| cyclic.set(false)}>"Heal"</button>
                    <Checkbox checked={false} disabled={dis} aria:label="CyclicGateCb" />
                </view>
            }
        })
        .expect("mount cyclic disabled checkbox");

    assert!(!labeled(&gate_rt.presentation().expect("g0"), "CyclicGateCb").disabled());
    gate_rt.click_label("BreakGate").expect("break gate");
    assert!(
        labeled(&gate_rt.presentation().expect("g1"), "CyclicGateCb").disabled(),
        "cyclic disabled memo must fail closed"
    );
    gate_rt.click_label("CyclicGateCb").expect("blocked click");
    assert_eq!(checked(&gate_rt, "CyclicGateCb"), Some(false));

    gate_rt.click_label("HealGate").expect("heal gate");
    assert!(
        !labeled(&gate_rt.presentation().expect("g2"), "CyclicGateCb").disabled(),
        "Checkbox disabled gate must automatically recover after transient upstream cycle resolves"
    );
    gate_rt
        .click_label("CyclicGateCb")
        .expect("click after recovery");
    assert_eq!(checked(&gate_rt, "CyclicGateCb"), Some(true));
}

#[test]
fn self_disabling_callbacks_keep_clean_turns_and_radio_is_checked_works_in_event() {
    use zenui::ui::{RadioValue, StringChange};

    // 1. Checkbox 与 RadioGroup 在激活回调中立即禁用自身/整组时，排队中的焦点命令静默丢弃、零 TurnError。
    // 2. 在事件处理器内调用 `RadioGroupContext::is_checked`（含已注册与未注册键）零 CreationError 且返回准确值。
    let event_checks: Rc<RefCell<Vec<(bool, bool, bool)>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let event_checks = Rc::clone(&event_checks);
        move || {
            let cb_checked = signal(false);
            let cb_dis = signal(false);
            let rg_val = signal(Some(String::from("a")));
            let rg_dis = signal(false);
            let rg_ctx = RadioGroupContext::builder(RadioValue::controlled(rg_val))
                .disabled(rg_dis)
                .on_value_change(StringChange::new(move |next, _| {
                    rg_val.set(Some(next));
                    rg_dis.set(true);
                }))
                .build();
            let checks = Rc::clone(&event_checks);
            view! {
                <view>
                    <Checkbox
                        checked={CheckboxValue::controlled(cb_checked)}
                        disabled={cb_dis}
                        on_checked_change={BoolChange::new(move |next, _| {
                            cb_checked.set(next);
                            cb_dis.set(true);
                        })}
                        aria:label="SelfDisCb"
                    />
                    <RadioGroup context={rg_ctx} aria:label="SelfDisRg">
                        <Radio context={rg_ctx} value="a" aria:label="SelfDisA" />
                        <Radio context={rg_ctx} value="b" aria:label="SelfDisB" />
                    </RadioGroup>
                    <button
                        aria:label="CheckInEvent"
                        on:click={move |_| {
                            let a = rg_ctx.is_checked("a").read_once().unwrap();
                            let b = rg_ctx.is_checked("b").read_once().unwrap();
                            let ghost = rg_ctx.is_checked("ghost").read_once().unwrap();
                            checks.borrow_mut().push((a, b, ghost));
                        }}
                    >"CheckInEvent"</button>
                </view>
            }
        }
    })
    .expect("mount self disabling");

    let chk_rep0 = rt.click_label("CheckInEvent").expect("check in event 0");
    assert!(
        chk_rep0.errors().is_empty(),
        "RadioGroupContext::is_checked in event handler must not record CreationError: {:?}",
        chk_rep0.errors()
    );

    let cb_rep = rt
        .click_label("SelfDisCb")
        .expect("click self-disabling cb");
    assert!(
        cb_rep.errors().is_empty(),
        "self-disabling Checkbox on_checked_change must not emit HandlerFailed on queued focus: {:?}",
        cb_rep.errors()
    );
    assert_eq!(checked(&rt, "SelfDisCb"), Some(true));
    assert!(labeled(&rt.presentation().expect("snap"), "SelfDisCb").disabled());

    let a_id = labeled(&rt.presentation().expect("snap"), "SelfDisA").id();
    rt.focus_node(a_id).expect("focus radio a");
    let nav_rep = rt
        .keydown_node(a_id, Key::ArrowRight)
        .expect("arrow right self-disabling radio group");
    assert!(
        nav_rep.errors().is_empty(),
        "self-disabling RadioGroup arrow navigation must not emit HandlerFailed on queued focus: {:?}",
        nav_rep.errors()
    );
    assert_eq!(selected(&rt, "SelfDisB"), Some(true));
    assert!(labeled(&rt.presentation().expect("snap"), "SelfDisB").disabled());

    let chk_rep1 = rt.click_label("CheckInEvent").expect("check in event 1");
    assert!(chk_rep1.errors().is_empty(), "{:?}", chk_rep1.errors());
    assert_eq!(
        *event_checks.borrow(),
        vec![(true, false, false), (false, true, false)]
    );

    // 3. `<RadioGroup>` 内动态周转 40 个唯一键：`is_checked` 派生 memo 归属成员 owner，
    //    卸载后全部回收，`live_memos` 严格回到基线，零泄漏。
    let mut churn_rt = Runtime::with_clock(FakeClock::new());
    churn_rt
        .mount(|| {
            let key = signal(String::from("k0"));
            let show_item = signal(true);
            let ctx = RadioGroupContext::new(None::<String>);
            let dynamic_radio = zenui::view::Children::from(move || {
                Ok(MountPlan::new(vec![zenui::view::show(
                    show_item,
                    move || {
                        let k = key.try_get_once().unwrap_or_default();
                        view! { <Radio context={ctx} value={k} aria:label="ChurnRadio" /> }
                    },
                    None,
                )]))
            });
            let next_idx = Rc::new(Cell::new(1_u32));
            view! {
                <view>
                    <button
                        aria:label="HideChurn"
                        on:click={move |_| show_item.set(false)}
                    >"Hide"</button>
                    <button
                        aria:label="ShowNextChurn"
                        on:click={move |_| {
                            let i = next_idx.get();
                            next_idx.set(i + 1);
                            key.set(format!("k{i}"));
                            show_item.set(true);
                        }}
                    >"ShowNext"</button>
                    <RadioGroup context={ctx} aria:label="ChurnRg">
                        {dynamic_radio}
                    </RadioGroup>
                </view>
            }
        })
        .expect("mount radio churn");

    let base_memos = churn_rt.memory_report().live_memos;
    for _ in 0..40 {
        churn_rt.click_label("HideChurn").expect("hide");
        churn_rt.click_label("ShowNextChurn").expect("show next");
    }
    let after_memos = churn_rt.memory_report().live_memos;
    assert_eq!(
        after_memos, base_memos,
        "churning Radio items must not leak is_checked memos onto group owner (base={base_memos}, after={after_memos})"
    );
}
