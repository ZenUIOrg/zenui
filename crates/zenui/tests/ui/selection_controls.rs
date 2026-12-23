//! Checkbox、Switch 与 RadioGroup 的公共组件行为。
//!
//! 组件经 facade 的 `zenui::ui` 挂载；断言只读取已提交快照与焦点投影，
//! 不访问内部 crate。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};

use zenui::prelude::*;
use zenui::ui::{
    ButtonOptions, Checkbox, CheckboxValue, RadioGroup, RadioGroupConfig, RadioItem, Switch,
    SwitchValue, ToggleButton, ToggleControlConfig, TogglePressed,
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
    config: ToggleControlConfig,
) -> MountResult<MountPlan> {
    let checked = signal(false);
    view! {
        <view>
            <Checkbox
                checked={checked}
                label="Remember"
                config={config}
                on_change={move |value: bool, _: ChangeDetails| {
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
fn checkbox_toggles_once_per_pointer_keyboard_and_access_key_activation() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            move || {
                view! {
                    <CheckboxProbe
                        log={log}
                        apply={true}
                        config={ToggleControlConfig::default().access_key('r')}
                    />
                }
            }
        })
        .expect("mount");
    let id = labeled(&runtime.presentation().expect("snapshot"), "Remember").id();
    assert_eq!(checked(&runtime, "Remember"), Some(false));

    runtime.click_node(id).expect("click");
    assert_eq!(*log.borrow(), [true]);
    assert_eq!(checked(&runtime, "Remember"), Some(true));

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
    view! {
        <view>
            <Checkbox
                checked={CheckboxValue::controlled_mixed(checked, indeterminate)}
                label="Select all"
                config={ToggleControlConfig::default()}
                on_change={move |value: bool, _: ChangeDetails| {
                    log.borrow_mut().push(value);
                    checked.set(value);
                    indeterminate.set(false);
                }}
            />
        </view>
    }
}

#[test]
fn a_mixed_checkbox_activates_to_checked_and_clears_the_partial_state() {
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
            .semantics()
            .state(SnapshotState::Checked),
        Some(true),
        "the indicator receives the checked state for its class conditions"
    );
}

#[test]
fn disabled_and_read_only_checkboxes_never_change_state() {
    for config in [
        ToggleControlConfig::default().disabled(true),
        ToggleControlConfig::default().read_only(true),
    ] {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut runtime = Runtime::with_clock(FakeClock::new());
        runtime
            .mount({
                let log = Rc::clone(&log);
                let config = config.clone();
                move || view! { <CheckboxProbe log={log} apply={true} config={config} /> }
            })
            .expect("mount");
        let id = labeled(&runtime.presentation().expect("snapshot"), "Remember").id();

        runtime.click_node(id).expect("click is a no-op");
        runtime
            .keydown_node(id, Key::Space)
            .expect("space is a no-op");
        runtime.change_node(id, true).expect("change is a no-op");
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
                label="Controlled"
                config={ToggleControlConfig::default()}
                on_change={move |value: bool, _: ChangeDetails| {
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

#[component]
fn UncontrolledCheckboxProbe(log: Rc<RefCell<Vec<bool>>>) -> MountResult<MountPlan> {
    view! {
        <view>
            <Checkbox
                checked={false}
                label="Local"
                config={ToggleControlConfig::default()}
                on_change={move |value: bool, _: ChangeDetails| log.borrow_mut().push(value)}
            />
        </view>
    }
}

#[component]
fn UncontrolledMixedCheckboxProbe(log: Rc<RefCell<Vec<bool>>>) -> MountResult<MountPlan> {
    view! {
        <view>
            <Checkbox
                checked={CheckboxValue::mixed()}
                label="Local"
                config={ToggleControlConfig::default()}
                on_change={move |value: bool, _: ChangeDetails| log.borrow_mut().push(value)}
            />
        </view>
    }
}

#[test]
fn an_uncontrolled_checkbox_commits_locally_without_a_parent_signal() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            move || view! { <UncontrolledCheckboxProbe log={log} /> }
        })
        .expect("mount");
    let id = labeled(&runtime.presentation().expect("snapshot"), "Local").id();

    runtime.click_node(id).expect("check");
    assert_eq!(*log.borrow(), [true]);
    assert_eq!(checked(&runtime, "Local"), Some(true));
    runtime.click_node(id).expect("uncheck");
    assert_eq!(*log.borrow(), [true, false]);
    assert_eq!(checked(&runtime, "Local"), Some(false));
}

#[test]
fn an_uncontrolled_mixed_checkbox_starts_partial_and_activates_to_checked() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            move || view! { <UncontrolledMixedCheckboxProbe log={log} /> }
        })
        .expect("mount");
    let snapshot = runtime.presentation().expect("snapshot");
    let element = labeled(&snapshot, "Local");
    assert_eq!(element.checked(), Some(false));
    assert_eq!(
        element.semantics().state(SnapshotState::Indeterminate),
        Some(true)
    );
    let id = element.id();

    runtime.click_node(id).expect("activate");
    assert_eq!(*log.borrow(), [true]);
    let snapshot = runtime.presentation().expect("snapshot");
    let element = labeled(&snapshot, "Local");
    assert_eq!(element.checked(), Some(true));
    assert_eq!(
        element.semantics().state(SnapshotState::Indeterminate),
        Some(false)
    );
}

#[component]
fn UncontrolledSwitchProbe(log: Rc<RefCell<Vec<bool>>>) -> MountResult<MountPlan> {
    view! {
        <view>
            <Switch
                checked={false}
                label="Local switch"
                config={ToggleControlConfig::default()}
                on_change={move |value: bool, _: ChangeDetails| log.borrow_mut().push(value)}
            />
        </view>
    }
}

#[test]
fn an_uncontrolled_switch_commits_locally() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            move || view! { <UncontrolledSwitchProbe log={log} /> }
        })
        .expect("mount");
    let id = labeled(&runtime.presentation().expect("snapshot"), "Local switch").id();
    runtime.click_node(id).expect("on");
    assert_eq!(*log.borrow(), [true]);
    assert_eq!(checked(&runtime, "Local switch"), Some(true));
}

#[component]
fn UncontrolledRadioProbe(log: Rc<RefCell<Vec<usize>>>) -> MountResult<MountPlan> {
    view! {
        <view>
            <RadioGroup
                items={vec![RadioItem::new("One"), RadioItem::new("Two")]}
                selected={0}
                label="Local group"
                config={RadioGroupConfig::horizontal()}
                on_change={move |index: usize| log.borrow_mut().push(index)}
            />
        </view>
    }
}

#[test]
fn an_uncontrolled_radio_group_commits_locally() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            move || view! { <UncontrolledRadioProbe log={log} /> }
        })
        .expect("mount");
    assert_eq!(selected(&runtime, "One"), Some(true));
    let two = labeled(&runtime.presentation().expect("snapshot"), "Two").id();
    runtime.click_node(two).expect("select two");
    assert_eq!(*log.borrow(), [1]);
    assert_eq!(selected(&runtime, "Two"), Some(true));
    assert_eq!(selected(&runtime, "One"), Some(false));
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
            move || {
                view! { <ControlledCheckboxProbe log={log} pending={pending} /> }
            }
        })
        .expect("mount");
    let id = labeled(&runtime.presentation().expect("snapshot"), "Controlled").id();

    runtime.click_node(id).expect("proposal");
    runtime.click_node(id).expect("the same proposal repeats");
    assert_eq!(
        *log.borrow(),
        [true],
        "the unconfirmed proposal is emitted exactly once"
    );
    assert_eq!(
        checked(&runtime, "Controlled"),
        Some(false),
        "the component never writes the parent-owned signal"
    );

    let commit = labeled(&runtime.presentation().expect("snapshot"), "Commit").id();
    runtime.click_node(commit).expect("parent commits");
    assert_eq!(checked(&runtime, "Controlled"), Some(true));
    runtime.click_node(id).expect("reverse proposal");
    assert_eq!(*log.borrow(), [true, false]);
}

#[component]
fn SwitchProbe(log: Rc<RefCell<Vec<bool>>>) -> MountResult<MountPlan> {
    let on = signal(false);
    view! {
        <view>
            <Switch
                checked={on}
                label="Wi-Fi"
                config={ToggleControlConfig::default()}
                on_change={move |value: bool, _: ChangeDetails| {
                    log.borrow_mut().push(value);
                    on.set(value);
                }}
            />
        </view>
    }
}

#[test]
fn a_switch_uses_the_same_activation_but_keeps_switch_semantics() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            move || view! { <SwitchProbe log={log} /> }
        })
        .expect("mount");
    let snapshot = runtime.presentation().expect("snapshot");
    let element = labeled(&snapshot, "Wi-Fi");
    assert_eq!(element.semantics().role(), Some(Role::Switch));
    assert_eq!(element.checked(), Some(false));
    let id = element.id();

    runtime.keydown_node(id, Key::Space).expect("space");
    assert_eq!(*log.borrow(), [true]);
    assert_eq!(checked(&runtime, "Wi-Fi"), Some(true));
    let snapshot = runtime.presentation().expect("snapshot");
    assert_eq!(
        first_child(labeled(&snapshot, "Wi-Fi"))
            .semantics()
            .state(SnapshotState::Checked),
        Some(true),
        "the visual track receives the checked state for its class conditions"
    );

    runtime.click_node(id).expect("click");
    assert_eq!(*log.borrow(), [true, false]);
}

#[component]
fn RadioProbe(log: Rc<RefCell<Vec<usize>>>, config: RadioGroupConfig) -> MountResult<MountPlan> {
    let selected = signal(Some(0));
    view! {
        <view>
            <RadioGroup
                items={vec![
                    RadioItem::new("Small"),
                    RadioItem::new("Medium").disabled(true),
                    RadioItem::new("Large").access_key('l'),
                ]}
                selected={selected}
                label="Size"
                config={config.clone().description("Pick one")}
                on_change={move |index: usize| {
                    log.borrow_mut().push(index);
                    selected.set(Some(index));
                }}
            />
        </view>
    }
}

fn mount_radio(config: RadioGroupConfig) -> (Runtime, Rc<RefCell<Vec<usize>>>) {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            move || view! { <RadioProbe log={log} config={config} /> }
        })
        .expect("mount");
    (runtime, log)
}

#[test]
fn radio_roving_skips_disabled_items_and_keeps_one_selection() {
    let (mut runtime, log) = mount_radio(RadioGroupConfig::horizontal());
    let snapshot = runtime.presentation().expect("snapshot");
    let small = labeled(&snapshot, "Small").id();
    assert_eq!(selected(&runtime, "Small"), Some(true));
    assert_eq!(selected(&runtime, "Medium"), Some(false));
    assert_eq!(
        labeled(&snapshot, "Small")
            .attr("tab-index")
            .and_then(SnapshotAttr::as_bool),
        Some(true),
        "exactly the selected member is in the natural tab order"
    );
    assert_eq!(
        labeled(&snapshot, "Large")
            .attr("tab-index")
            .and_then(SnapshotAttr::as_bool),
        Some(false)
    );

    runtime.focus_node(small).expect("focus");
    runtime.keydown_node(small, Key::ArrowRight).expect("right");
    assert_eq!(*log.borrow(), [2], "the disabled medium item is skipped");
    assert_eq!(selected(&runtime, "Large"), Some(true));
    assert_eq!(selected(&runtime, "Small"), Some(false));
    assert_eq!(
        runtime.focused().and_then(|focus| focus.label),
        Some("Large".to_owned()),
        "focus follows the selection"
    );

    let large = labeled(&runtime.presentation().expect("snapshot"), "Large").id();
    runtime.keydown_node(large, Key::Space).expect("space");
    assert_eq!(
        *log.borrow(),
        [2],
        "re-selecting the current item keeps the single selection without a second event"
    );
}

#[test]
fn radio_assistive_change_selects_only_enabled_members_and_never_clears() {
    let (mut runtime, log) = mount_radio(RadioGroupConfig::horizontal());
    let snapshot = runtime.presentation().expect("snapshot");
    let medium = labeled(&snapshot, "Medium").id();
    let large = labeled(&snapshot, "Large").id();

    runtime.change_node(large, true).expect("select large");
    assert_eq!(*log.borrow(), [2]);
    assert_eq!(selected(&runtime, "Large"), Some(true));

    runtime
        .change_node(large, false)
        .expect("a radio cannot be deselected");
    assert_eq!(*log.borrow(), [2]);
    assert_eq!(selected(&runtime, "Large"), Some(true));

    runtime
        .change_node(medium, true)
        .expect("the disabled member is skipped");
    assert_eq!(*log.borrow(), [2]);
    assert_eq!(selected(&runtime, "Large"), Some(true));
}

#[test]
fn radio_rtl_swaps_horizontal_arrows_but_home_and_end_stay_logical() {
    let (mut runtime, log) = mount_radio(
        RadioGroupConfig::horizontal().direction(zenui::ui::behavior::roving::RovingDirection::Rtl),
    );
    let small = labeled(&runtime.presentation().expect("snapshot"), "Small").id();
    runtime.keydown_node(small, Key::ArrowLeft).expect("left");
    assert_eq!(*log.borrow(), [2], "Left is forward in RTL");

    let large = labeled(&runtime.presentation().expect("snapshot"), "Large").id();
    runtime.keydown_node(large, Key::Home).expect("home");
    assert_eq!(*log.borrow(), [2, 0]);
}

#[test]
fn radio_access_key_selects_without_pointer_input() {
    let (mut runtime, log) = mount_radio(RadioGroupConfig::horizontal());
    let small = labeled(&runtime.presentation().expect("snapshot"), "Small").id();
    runtime
        .dispatch_intent(Intent::keydown(
            small,
            Key::Character('l'),
            Modifiers::new(false, false, true, false),
        ))
        .expect("access key");
    assert_eq!(*log.borrow(), [2]);
    assert_eq!(
        runtime.focused().and_then(|focus| focus.label),
        Some("Large".to_owned())
    );
}

#[component]
fn ControlledRadioProbe(
    log: Rc<RefCell<Vec<usize>>>,
    pending: Rc<Cell<Option<usize>>>,
) -> MountResult<MountPlan> {
    let selected = signal(Some(0));
    let commit_pending = Rc::clone(&pending);
    view! {
        <view>
            <RadioGroup
                items={vec![RadioItem::new("One"), RadioItem::new("Two")]}
                selected={selected}
                label="Controlled group"
                config={RadioGroupConfig::horizontal()}
                on_change={move |index: usize| {
                    log.borrow_mut().push(index);
                    pending.set(Some(index));
                }}
            />
            <button
                aria:label="Commit choice"
                on:click={move || {
                    if let Some(index) = commit_pending.get() {
                        selected.set(Some(index));
                    }
                }}
            >"Commit"</button>
        </view>
    }
}

#[test]
fn a_controlled_radio_group_waits_for_the_parent_and_does_not_double_emit() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let pending = Rc::new(Cell::new(None));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let log = Rc::clone(&log);
            let pending = Rc::clone(&pending);
            move || view! { <ControlledRadioProbe log={log} pending={pending} /> }
        })
        .expect("mount");
    let two = labeled(&runtime.presentation().expect("snapshot"), "Two").id();

    runtime.click_node(two).expect("proposal");
    runtime.click_node(two).expect("the same proposal repeats");
    assert_eq!(
        *log.borrow(),
        [1],
        "the unconfirmed proposal is emitted once"
    );
    assert_eq!(
        selected(&runtime, "One"),
        Some(true),
        "the component never writes the parent-owned selection"
    );

    let commit = labeled(&runtime.presentation().expect("snapshot"), "Commit choice").id();
    runtime.click_node(commit).expect("parent commits");
    assert_eq!(selected(&runtime, "Two"), Some(true));
    let one = labeled(&runtime.presentation().expect("snapshot"), "One").id();
    runtime.click_node(one).expect("reverse proposal");
    assert_eq!(*log.borrow(), [1, 0]);
}

#[test]
fn a_read_only_radio_group_moves_focus_without_changing_selection() {
    let (mut runtime, log) = mount_radio(RadioGroupConfig::horizontal().read_only(true));
    let small = labeled(&runtime.presentation().expect("snapshot"), "Small").id();
    runtime.focus_node(small).expect("focus");
    runtime.keydown_node(small, Key::ArrowRight).expect("right");
    assert!(log.borrow().is_empty(), "read-only never changes selection");
    assert_eq!(
        runtime.focused().and_then(|focus| focus.label),
        Some("Large".to_owned()),
        "focus still moves"
    );
    assert_eq!(selected(&runtime, "Small"), Some(true));
    assert_eq!(selected(&runtime, "Large"), Some(false));
}

#[test]
fn a_disabled_group_rejects_pointer_and_keyboard_selection() {
    let (mut runtime, log) = mount_radio(RadioGroupConfig::horizontal().disabled(true));
    let snapshot = runtime.presentation().expect("snapshot");
    let small = labeled(&snapshot, "Small").id();
    let large = labeled(&snapshot, "Large").id();
    runtime.click_node(large).expect("click is a no-op");
    runtime
        .keydown_node(small, Key::ArrowRight)
        .expect("key is a no-op");
    assert!(log.borrow().is_empty());
    assert_eq!(selected(&runtime, "Small"), Some(true));
}

#[component]
fn DetailsProbe(seen: Seen, cancel: bool) -> MountResult<MountPlan> {
    view! {
        <view>
            <Checkbox
                checked={false}
                label="Detail"
                config={ToggleControlConfig::default()}
                on_change={move |value: bool, details: ChangeDetails| {
                    seen.borrow_mut().push((value, details.reason(), details.source()));
                    if cancel {
                        details.cancel();
                    }
                }}
            />
        </view>
    }
}

/// 一次回调收到的目标值、原因与来源。
type Seen = Rc<RefCell<Vec<(bool, ChangeReason, ChangeSource)>>>;

fn mount_details(cancel: bool) -> (Runtime, Seen) {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let seen = seen.clone();
            move || view! { <DetailsProbe seen={seen} cancel={cancel} /> }
        })
        .expect("mount");
    (runtime, seen)
}

#[test]
fn a_pointer_click_reports_press_from_the_pointer_kind_that_produced_it() {
    for (kind, expected) in [
        (PointerType::Mouse, ChangeSource::Mouse),
        (PointerType::Touch, ChangeSource::Touch),
        (PointerType::Pen, ChangeSource::Pen),
    ] {
        let (mut runtime, seen) = mount_details(false);
        let node = labeled(&runtime.presentation().expect("snapshot"), "Detail").id();
        let rect = Rect::new(0.0, 0.0, 40.0, 20.0);
        for event_kind in [PointerEventKind::Down, PointerEventKind::Up] {
            runtime
                .dispatch_pointer(
                    PointerInput::new(event_kind, 1, kind, Point::new(4.0, 4.0))
                        .with_button(Some(MouseButton::Primary))
                        .with_hit_path(Some(HitPath::new(vec![HitLevel::new(node, rect)]))),
                )
                .expect("pointer turn");
        }
        assert_eq!(
            *seen.borrow(),
            [(true, ChangeReason::Press, expected)],
            "{kind:?}"
        );
    }
}

#[test]
fn a_keyboard_activation_reports_press_from_the_keyboard() {
    let (mut runtime, seen) = mount_details(false);
    let node = labeled(&runtime.presentation().expect("snapshot"), "Detail").id();
    runtime.focus("Detail").expect("focus the checkbox");
    runtime
        .dispatch_intent(Intent::keydown(node, Key::Space, Modifiers::default()))
        .expect("space activates");
    assert_eq!(
        *seen.borrow(),
        [(true, ChangeReason::Press, ChangeSource::Keyboard)]
    );
}

#[test]
fn an_accessibility_toggle_reports_press_from_a_virtual_source() {
    let (mut runtime, seen) = mount_details(false);
    runtime
        .change_node(
            labeled(&runtime.presentation().expect("snapshot"), "Detail").id(),
            true,
        )
        .expect("an accessibility toggle");
    assert_eq!(
        *seen.borrow(),
        [(true, ChangeReason::Press, ChangeSource::Virtual)]
    );
}

#[test]
fn cancelling_leaves_an_uncontrolled_checkbox_unchecked() {
    let (mut runtime, seen) = mount_details(true);
    let node = labeled(&runtime.presentation().expect("snapshot"), "Detail").id();
    runtime.focus("Detail").expect("focus the checkbox");
    runtime
        .dispatch_intent(Intent::keydown(node, Key::Space, Modifiers::default()))
        .expect("space activates");
    assert_eq!(seen.borrow().len(), 1, "the callback still runs once");
    assert_eq!(
        checked(&runtime, "Detail"),
        Some(false),
        "a cancelled change does not commit"
    );
}

#[test]
fn a_cancelled_change_can_be_asked_for_again() {
    let (mut runtime, seen) = mount_details(true);
    let node = labeled(&runtime.presentation().expect("snapshot"), "Detail").id();
    runtime.focus("Detail").expect("focus the checkbox");
    for _ in 0..2 {
        runtime
            .dispatch_intent(Intent::keydown(node, Key::Space, Modifiers::default()))
            .expect("space activates");
    }
    assert_eq!(
        seen.borrow().len(),
        2,
        "a cancelled proposal is withdrawn, so the same request is asked again"
    );
}

#[component]
fn SwitchDetailsProbe(seen: Seen) -> MountResult<MountPlan> {
    view! {
        <view>
            <Switch
                checked={false}
                label="SwitchDetail"
                config={ToggleControlConfig::default()}
                on_change={move |value: bool, details: ChangeDetails| {
                    seen.borrow_mut().push((value, details.reason(), details.source()));
                }}
            />
        </view>
    }
}

#[test]
fn a_switch_keyboard_activation_reports_press_from_the_keyboard() {
    let seen: Seen = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let seen = seen.clone();
            move || view! { <SwitchDetailsProbe seen={seen} /> }
        })
        .expect("mount");
    let node = labeled(&runtime.presentation().expect("snapshot"), "SwitchDetail").id();
    runtime.focus("SwitchDetail").expect("focus the switch");
    runtime
        .dispatch_intent(Intent::keydown(node, Key::Space, Modifiers::default()))
        .expect("space activates");
    assert_eq!(
        *seen.borrow(),
        [(true, ChangeReason::Press, ChangeSource::Keyboard)]
    );
}

#[component]
fn ControlledCancelProbe(seen: Seen) -> MountResult<MountPlan> {
    let value = signal(false);
    view! {
        <view>
            <Checkbox
                checked={CheckboxValue::controlled(value)}
                label="ControlledDetail"
                config={ToggleControlConfig::default()}
                on_change={move |next: bool, details: ChangeDetails| {
                    seen.borrow_mut().push((next, details.reason(), details.source()));
                    details.cancel();
                }}
            />
        </view>
    }
}

#[test]
fn cancelling_a_controlled_proposal_withdraws_it_and_the_request_can_repeat() {
    let seen: Seen = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let seen = seen.clone();
            move || view! { <ControlledCancelProbe seen={seen} /> }
        })
        .expect("mount");
    let node = labeled(
        &runtime.presentation().expect("snapshot"),
        "ControlledDetail",
    )
    .id();
    runtime
        .focus("ControlledDetail")
        .expect("focus the checkbox");
    for _ in 0..2 {
        runtime
            .dispatch_intent(Intent::keydown(node, Key::Space, Modifiers::default()))
            .expect("space activates");
    }
    assert_eq!(
        seen.borrow().len(),
        2,
        "a cancelled controlled proposal is withdrawn, so the same request is asked again"
    );
    assert_eq!(
        checked(&runtime, "ControlledDetail"),
        Some(false),
        "the parent never wrote the value, so the controlled checkbox stays off"
    );
}

/// 取消矩阵里的组件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Checkbox,
    Switch,
    ToggleButton,
}

/// 取消矩阵里的所有权。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Owner {
    Uncontrolled,
    Controlled,
}

/// 取消矩阵里的输入通道。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Input {
    Pointer,
    Keyboard,
    Accessibility,
}

impl Input {
    /// 这个通道在共享词表里的来源。
    const fn source(self) -> ChangeSource {
        match self {
            Self::Pointer => ChangeSource::Mouse,
            Self::Keyboard => ChangeSource::Keyboard,
            Self::Accessibility => ChangeSource::Virtual,
        }
    }
}

/// 一次回调收到的目标值、原因、来源，以及回调返回时是否已取消。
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
        <view>
            <Checkbox
                checked={checked}
                label="Cell"
                config={ToggleControlConfig::default()}
                on_change={record(&seen, cancel)}
            />
        </view>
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
        <view>
            <Switch
                checked={checked}
                label="Cell"
                config={ToggleControlConfig::default()}
                on_change={record(&seen, cancel)}
            />
        </view>
    }
}

#[component]
fn MatrixToggle(owner: Owner, initial: bool, cancel: bool, seen: Matrix) -> MountResult<MountPlan> {
    let value = signal(initial);
    let pressed = match owner {
        Owner::Uncontrolled => TogglePressed::from(initial),
        Owner::Controlled => TogglePressed::from(value),
    };
    view! {
        <view>
            <ToggleButton
                label="Cell"
                pressed={pressed}
                on_change={record(&seen, cancel)}
                options={ButtonOptions::default()}
            />
        </view>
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
            Part::ToggleButton => view! {
                <MatrixToggle owner={owner} initial={initial} cancel={cancel} seen={Rc::clone(&probe)} />
            },
        })
        .expect("mount");
    (runtime, seen)
}

/// 已提交的值；切换按钮发布 `pressed`，复选框与开关发布 `checked`。
fn committed(runtime: &Runtime, part: Part) -> Option<bool> {
    let snapshot = runtime.presentation().expect("snapshot");
    let element = labeled(&snapshot, "Cell");
    match part {
        Part::Checkbox | Part::Switch => element.checked(),
        Part::ToggleButton => Some(element.pressed()),
    }
}

/// 经指定通道激活一次；辅助技术通道显式提出 `proposed`。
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
    for part in [Part::Checkbox, Part::Switch, Part::ToggleButton] {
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
                        // 未取消的非受控变化提交；取消或受控都不提交本地值。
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
    for part in [Part::Checkbox, Part::Switch, Part::ToggleButton] {
        for owner in [Owner::Uncontrolled, Owner::Controlled] {
            for initial in [false, true] {
                let (mut runtime, seen) = mount_matrix(part, owner, initial, true);
                for _ in 0..2 {
                    activate(&mut runtime, Input::Keyboard, !initial);
                }
                assert_eq!(
                    seen.borrow().len(),
                    2,
                    "{part:?} {owner:?} initial={initial}"
                );
                assert!(
                    seen.borrow()
                        .iter()
                        .all(|entry| entry.0 == !initial && entry.3),
                    "{part:?} {owner:?} initial={initial}"
                );
                assert_eq!(committed(&runtime, part), Some(initial));
            }
        }
    }
}

#[test]
fn the_group_exposes_its_label_and_description() {
    let (runtime, _log) = mount_radio(RadioGroupConfig::horizontal());
    let snapshot = runtime.presentation().expect("snapshot");
    let group = snapshot
        .elements()
        .find(|element| element.semantics().role() == Some(Role::RadioGroup))
        .expect("radiogroup");
    let semantics = group.semantics();
    let relations = semantics.relations().expect("group relations");
    let label = relations.labelled_by().expect("label relation");
    assert_eq!(
        snapshot.node(label).expect("label element").text(),
        "Size",
        "the visible group label supplies the accessible name"
    );
    let description = relations.described_by().expect("description relation");
    assert_eq!(
        snapshot
            .node(description)
            .expect("description element")
            .text(),
        "Pick one"
    );
}
