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
