//! `Form`、`FilePicker` 与 `DropZone` 在公共测试宿主上的辅助功能投影。
//!
//! 组件关系、值、提交与拖放分区由 facade 的 UI 用例覆盖；这里只断言真实
//! 布局后的中立辅助功能树：组的 Name、字段的 Name/HelpText/required/
//! invalid、实时区域与按钮控制类型。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::presentation::{NodeId, PresentationSnapshot};
use zenui::ui::{
    DropZone, DropZoneController, DropZoneOptions, FilePicker, FilePickerController,
    FilePickerOptions, Form, FormController, FormOptions, TextField, TextFieldOptions,
    TextFieldValue,
};
use zenui::{WindowSpec, view};
use zenui_render::LiveRegion;
use zenui_test::{ControlType, TestApp};

fn input_nodes(snapshot: &PresentationSnapshot) -> Vec<NodeId> {
    snapshot
        .elements()
        .filter(|element| element.tag() == "text-input")
        .map(|element| element.id())
        .collect()
}

fn form_window(_: WindowCtx) -> MountResult<MountPlan> {
    let controller = FormController::new(
        FormOptions::new()
            .summary("Fix the highlighted fields")
            .on_submit(|_fields: &[String]| {}),
    )?;
    let email = controller.field("email");
    let name = controller.field("name");
    let email_value = signal(String::new());
    let name_value = signal(String::new());
    view! {
        <Form label="Account" controller={controller}>
            <TextField
                label="Email"
                value={TextFieldValue::Controlled(email_value)}
                on_input={move |next: String| email_value.set(next)}
                options={TextFieldOptions::new()
                    .required(true)
                    .description("We never share it.")
                    .error("Enter an email address")
                    .form_field(email)}
            />
            <TextField
                label="Display name"
                value={TextFieldValue::Controlled(name_value)}
                on_input={move |next: String| name_value.set(next)}
                options={TextFieldOptions::new()
                    .required(true)
                    .error("Enter a name")
                    .form_field(name)}
            />
        </Form>
    }
}

fn file_window(_: WindowCtx) -> MountResult<MountPlan> {
    let picker = FilePickerController::new(
        FilePickerOptions::open_files()
            .titled("Choose files")
            .filter("Text files", ["txt", "md"]),
    )?;
    let zone = DropZoneController::new(DropZoneOptions::new().accept_extensions(["txt", "md"]))?;
    view! {
        <view>
            <FilePicker label="Pick files" controller={picker} />
            <DropZone
                label="Drop notes"
                description="Text files only."
                controller={zone}
            />
        </view>
    }
}

fn show_window(factory: fn(WindowCtx) -> MountResult<MountPlan>) -> (TestApp, WindowCtx) {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), factory)?;
        Ok(())
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    (app, window)
}

#[test]
fn the_form_group_and_its_fields_expose_group_name_required_and_invalid() {
    let (mut app, window) = show_window(form_window);
    let mut win = app.window(window).expect("view");
    let (form, email, name) = {
        let snapshot = win.snapshot().expect("snapshot");
        let form = snapshot
            .elements()
            .find(|element| element.tag() == "form")
            .expect("form")
            .id();
        let inputs = input_nodes(&snapshot);
        assert_eq!(inputs.len(), 2, "two text fields");
        (form, inputs[0], inputs[1])
    };

    {
        let a11y = win.a11y().expect("accessibility tree");
        let form = a11y.node(form).expect("form group");
        assert_eq!(form.control_type(), ControlType::Group);
        assert_eq!(form.name(), "Account");
        assert_eq!(form.invalid(), Some(false), "a fresh form is valid");
        let email = a11y.node(email).expect("email field");
        assert_eq!(email.control_type(), ControlType::Edit);
        assert_eq!(email.name(), "Email", "the label supplies the name");
        assert_eq!(
            email.help_text(),
            Some("We never share it."),
            "the description supplies HelpText"
        );
        assert!(email.required(), "required maps to IsRequiredForForm");
        assert_eq!(email.invalid(), Some(false));
        let name = a11y.node(name).expect("name field");
        assert_eq!(name.name(), "Display name");
    }

    win.click("Submit").expect("submit the empty form");

    let a11y = win.a11y().expect("updated accessibility tree");
    let form = a11y.node(form).expect("form group");
    assert_eq!(
        form.invalid(),
        Some(true),
        "a rejected submit marks the group invalid"
    );
    for (id, label) in [(email, "Email"), (name, "Display name")] {
        let field = a11y.node(id).expect("field");
        assert_eq!(field.name(), label);
        assert_eq!(
            field.invalid(),
            Some(true),
            "{label}: the submit attempt makes the empty required field invalid"
        );
    }
    let alert = a11y
        .iter()
        .find(|node| {
            node.live_region() == Some(LiveRegion::Assertive)
                && node.live_text() == Some("Enter an email address")
        })
        .expect("the field error is an assertive live region");
    assert_eq!(alert.control_type(), ControlType::Pane);
    let summary = a11y
        .iter()
        .find(|node| {
            node.live_region() == Some(LiveRegion::Polite)
                && node
                    .live_text()
                    .is_some_and(|text| text.starts_with("Fix the highlighted fields: "))
        })
        .expect("the form summary is a polite live region");
    assert_eq!(
        summary.live_text(),
        Some("Fix the highlighted fields: Email, Display name")
    );
}

#[test]
fn the_file_picker_trigger_and_result_states_reach_the_accessibility_tree() {
    let (mut app, window) = show_window(file_window);
    let mut win = app.window(window).expect("view");
    {
        let a11y = win.a11y().expect("accessibility tree");
        let trigger = a11y.find_name("Pick files").expect("picker trigger");
        assert_eq!(trigger.control_type(), ControlType::Button);
        assert!(
            a11y.iter()
                .all(|node| node.live_region() != Some(LiveRegion::Polite)),
            "no status region before the first request"
        );
    }
    win.click("Pick files").expect("activate the picker");
    let a11y = win.a11y().expect("updated accessibility tree");
    let status = a11y
        .iter()
        .find(|node| node.live_region() == Some(LiveRegion::Polite))
        .expect("the failure state is a polite status region")
        .live_text()
        .expect("status text")
        .to_owned();
    assert!(
        status.contains("no file dialog presenter"),
        "unexpected status text: {status}"
    );
}

#[test]
fn the_drop_zone_projects_a_named_group_with_help_text() {
    let (mut app, window) = show_window(file_window);
    let mut win = app.window(window).expect("view");
    let a11y = win.a11y().expect("accessibility tree");
    let zone = a11y.find_name("Drop notes").expect("drop zone group");
    assert_eq!(zone.control_type(), ControlType::Group);
    assert_eq!(
        zone.help_text(),
        Some("Text files only."),
        "the description supplies HelpText"
    );
}
