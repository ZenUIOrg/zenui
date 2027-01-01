//! 选择控件在公共测试宿主上的结构、焦点与辅助功能投影。
//!
//! 用例只经 facade 挂载组件；无障碍树由测试宿主从已提交快照与场景派生。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::shadcn::{Checkbox, RadioGroup, RadioGroupItem, Switch};
use zenui::ui::behavior::kernel::ChangeDetails;
use zenui::ui::{CheckboxValue, RadioGroupContext, RadioOrientation};
use zenui_test::{ControlType, TestApp};

#[component]
fn SelectionControlsProbe() -> MountResult<MountPlan> {
    let checked = signal(false);
    let indeterminate = signal(true);
    let on = signal(false);
    let size = signal(Some(String::from("small")));
    let radio_ctx = RadioGroupContext::builder(size)
        .orientation(RadioOrientation::Horizontal)
        .on_value_change(move |value: String, _: ChangeDetails| size.set(Some(value)))
        .build();
    let desc_ref = element_ref();
    view! {
        <view class="flex flex-col gap-3 p-4">
            <text ref={desc_ref}>"Pick one"</text>
            <Checkbox
                checked={CheckboxValue::controlled_indeterminate(checked, indeterminate)}
                aria:label="Select all"
                access-key="a"
                on_checked_change={move |value: bool, _: ChangeDetails| {
                    checked.set(value);
                    indeterminate.set(false);
                }}
            />
            <Switch
                checked={on}
                aria:label="Wi-Fi"
                on_checked_change={move |value: bool, _: ChangeDetails| on.set(value)}
            />
            <RadioGroup
                context={radio_ctx}
                aria:label="Size"
                described-by={desc_ref}
            >
                <RadioGroupItem context={radio_ctx} value="small" aria:label="Small" />
                <RadioGroupItem
                    context={radio_ctx}
                    value="medium"
                    disabled={true}
                    aria:label="Medium"
                />
                <RadioGroupItem context={radio_ctx} value="large" aria:label="Large" />
            </RadioGroup>
        </view>
    }
}

fn app() -> TestApp {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <SelectionControlsProbe /> }
        })?;
        Ok(())
    })
    .expect("catalog");
    app
}

#[test]
fn selection_controls_publish_toggle_selection_and_group_semantics() {
    let mut app = app();
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    let tree = win.a11y().expect("accessibility");

    let checkbox = tree
        .iter()
        .find(|node| node.name() == "Select all")
        .expect("checkbox");
    assert_eq!(checkbox.control_type(), ControlType::CheckBox);
    assert_eq!(checkbox.toggle_state(), Some(false));
    assert_eq!(
        checkbox.indeterminate(),
        Some(true),
        "the mixed state reaches UIA as the third ToggleState"
    );
    assert_eq!(checkbox.access_key(), Some('a'));
    assert!(checkbox.focusable());

    let switch = tree
        .iter()
        .find(|node| node.name() == "Wi-Fi")
        .expect("switch");
    assert_eq!(
        switch.control_type(),
        ControlType::Button,
        "UIA has no switch control type; the Toggle pattern carries the semantics"
    );
    assert_eq!(switch.toggle_state(), Some(false));

    let group = tree
        .iter()
        .find(|node| node.name() == "Size" && node.control_type() == ControlType::Group)
        .expect("radio group");
    assert_eq!(group.control_type(), ControlType::Group);
    assert!(group.is_selection_container());
    assert_eq!(group.help_text(), Some("Pick one"));
    assert_eq!(group.multi_selectable(), None);

    let small = tree
        .iter()
        .find(|node| node.name() == "Small")
        .expect("small radio");
    assert_eq!(small.control_type(), ControlType::RadioButton);
    assert_eq!(small.selected(), Some(true));
    assert!(small.is_selection_item());
    assert_eq!(
        small.toggle_state(),
        None,
        "radio items must not falsely expose TogglePattern"
    );

    let medium = tree
        .iter()
        .find(|node| node.name() == "Medium")
        .expect("medium radio");
    assert_eq!(medium.selected(), Some(false));
    assert!(
        !medium.enabled(),
        "a disabled member reports itself disabled"
    );
    assert!(!medium.focusable());
}

fn center(win: &mut zenui_test::TestWindow, label: &str) -> (f32, f32) {
    let path = win
        .tree()
        .expect("tree")
        .find_label(label)
        .expect("label")
        .path
        .clone();
    let summary = win.scene_summary().expect("scene");
    let node = summary
        .nodes
        .iter()
        .find(|node| node.path.as_deref() == Some(path.as_str()))
        .expect("scene geometry");
    (
        (node.rect.x as f32 + node.rect.width as f32 / 2.0) / 4.0,
        (node.rect.y as f32 + node.rect.height as f32 / 2.0) / 4.0,
    )
}

#[test]
fn a_pointer_drag_out_of_a_checkbox_does_not_toggle_it() {
    let mut app = app();
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    let (x, y) = center(&mut win, "Select all");
    let viewport = win.scene_summary().expect("scene").viewport;

    win.pointer_down(x, y).expect("press the checkbox");
    win.pointer_move(
        viewport.width as f32 / 4.0 - 2.0,
        viewport.height as f32 / 4.0 - 2.0,
    )
    .expect("drag out");
    win.pointer_up(
        viewport.width as f32 / 4.0 - 2.0,
        viewport.height as f32 / 4.0 - 2.0,
    )
    .expect("release outside");

    let tree = win.a11y().expect("accessibility");
    let checkbox = tree
        .iter()
        .find(|node| node.name() == "Select all")
        .expect("checkbox");
    assert_eq!(
        checkbox.toggle_state(),
        Some(false),
        "a drag that leaves the control does not activate it"
    );
    assert_eq!(checkbox.indeterminate(), Some(true));
}

#[test]
fn component_activation_updates_the_same_accessibility_state() {
    let mut app = app();
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    win.click("Select all").expect("toggle the checkbox");
    {
        let tree = win.a11y().expect("accessibility");
        let checkbox = tree
            .iter()
            .find(|node| node.name() == "Select all")
            .expect("checkbox");
        assert_eq!(checkbox.toggle_state(), Some(true));
        assert_eq!(checkbox.indeterminate(), Some(false));
    }

    win.focus("Small").expect("focus the selected radio");
    win.key(Key::ArrowRight, Modifiers::new(false, false, false, false))
        .expect("move right");
    {
        let tree = win.a11y().expect("accessibility");
        let small = tree
            .iter()
            .find(|node| node.name() == "Small")
            .expect("small radio");
        let large = tree
            .iter()
            .find(|node| node.name() == "Large")
            .expect("large radio");
        assert_eq!(small.selected(), Some(false));
        assert_eq!(large.selected(), Some(true), "the disabled item is skipped");
        assert!(large.focused(), "focus moves with the radio selection");
    }

    let tree = win.tree().expect("structure");
    assert_eq!(
        tree.find_label("Large")
            .and_then(|node| node.attrs.iter().find(|(name, _)| name == "tab-index"))
            .map(|(_, value)| value.as_str()),
        Some("true"),
        "the selected member owns the single tab stop"
    );
    assert_eq!(
        tree.find_label("Small")
            .and_then(|node| node.attrs.iter().find(|(name, _)| name == "tab-index"))
            .map(|(_, value)| value.as_str()),
        Some("false")
    );
}
