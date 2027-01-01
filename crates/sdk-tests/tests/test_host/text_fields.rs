//! 文本字段族的公共测试宿主投影：场景、辅助功能树与剪贴板边界。
//!
//! 组件关系、值与回调矩阵由 facade 的 UI 用例覆盖；这里只断言真实布局后
//! 的中立辅助功能树：Name/HelpText、required/invalid、密码掩码与
//! IsPassword、数值输入的 Value 面，以及密码复制不写剪贴板。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::presentation::{NodeId, SnapshotAttr};
use zenui::ui::behavior::locale::{Locale, LocaleProvider};
use zenui::ui::{
    Field, FieldContext, FieldOptions, NumberInput, NumberInputOptions, PasswordInput, TextField,
    TextFieldOptions, TextFieldValue,
};
use zenui_render::LiveRegion;
use zenui_test::{ControlType, TestApp, TestWindow};

fn text_field_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view class="flex-col gap-2">
            <TextField
                label="Email"
                value={TextFieldValue::Uncontrolled(String::from("a@b"))}
                on_input={|_next: String| {}}
                options={TextFieldOptions::new()
                    .description("We never share it.")
                    .required(true)
                    .error("Enter an email address")
                    .on_submit(|| {})}
            />
        </view>
    }
}

fn password_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view class="flex-col gap-2">
            <PasswordInput
                label="Password"
                value={TextFieldValue::Uncontrolled(String::from("s3cret"))}
                on_input={|_next: String| {}}
                options={TextFieldOptions::new().description("At least 8 characters.")}
            />
        </view>
    }
}

fn state_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view class="flex-col gap-2">
            <TextField
                label="Locked"
                value={TextFieldValue::Uncontrolled(String::from("read only"))}
                on_input={|_next: String| {}}
                options={TextFieldOptions::new().read_only(true)}
            />
            <TextField
                label="Off"
                value={TextFieldValue::Uncontrolled(String::from("disabled"))}
                on_input={|_next: String| {}}
                options={TextFieldOptions::new().disabled(true)}
            />
        </view>
    }
}

fn number_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view class="flex-col gap-2">
            <NumberInput
                label="Quantity"
                value={1234.5}
                on_change={|_value: Option<f64>| {}}
                options={NumberInputOptions::new()
                    .min(0.0)
                    .max(10_000.0)
                    .step(0.5)
                    .locale(LocaleProvider::new(Locale::ArEg))}
            />
        </view>
    }
}

fn field_window(_: WindowCtx) -> MountResult<MountPlan> {
    let draft = signal(String::new());
    let filled = memo(move || !draft.get().is_empty());
    view! {
        <view class="flex-col gap-2">
            <Field
                label="Search"
                options={FieldOptions::new()
                    .description("Press Enter to search.")
                    .required(true)
                    .filled(filled)
                    .error("Enter a query")
                    .on_submit(|| {})}
                control={move |field: FieldContext| view! {
                    <text-input
                        ref={field.control()}
                        labelled-by={field.label()}
                        described-by={field.description()}
                        required={field.required()}
                        invalid={field.invalid()}
                        read-only={field.read_only()}
                        disabled={field.disabled()}
                        value={draft}
                        on:input={move |next: String| draft.set(next)}
                    />
                }}
            />
        </view>
    }
}

fn input_id(win: &mut TestWindow<'_>) -> NodeId {
    win.snapshot()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "text-input")
        .expect("text input")
        .id()
}

fn focus_at(win: &mut TestWindow<'_>, node: NodeId) {
    let rect = win
        .scene()
        .expect("scene")
        .node(node)
        .expect("scene node")
        .rect();
    win.click_at(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
        .expect("click the input");
}

fn show_window(factory: fn(WindowCtx) -> MountResult<MountPlan>) -> (TestApp, WindowCtx) {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), factory)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    (app, window)
}

#[test]
fn a_text_field_publishes_name_help_required_value_and_validity() {
    let (mut app, window) = show_window(text_field_window);
    let mut win = app.window(window).expect("view");
    let input = input_id(&mut win);
    {
        let a11y = win.a11y().expect("a11y");
        let node = a11y.node(input).expect("control node");
        assert_eq!(node.control_type(), ControlType::Edit);
        assert_eq!(node.name(), "Email", "labelled-by supplies the name");
        assert_eq!(
            node.help_text(),
            Some("We never share it."),
            "described-by supplies HelpText"
        );
        assert!(node.required(), "required maps to IsRequiredForForm");
        assert_eq!(
            node.invalid(),
            Some(false),
            "a filled required field is valid"
        );
        assert_eq!(node.value(), Some("a@b"));
        assert!(
            node.text_geometry().is_some(),
            "text inputs publish the geometry TextPattern reads"
        );
        assert!(!node.is_password());
        assert!(node.enabled());
    }

    focus_at(&mut win, input);
    win.key(Key::Home, Modifiers::default()).expect("home");
    win.key(Key::End, Modifiers::new(true, false, false, false))
        .expect("select all");
    win.key(Key::Backspace, Modifiers::default())
        .expect("clear the field");
    win.key(Key::Enter, Modifiers::default()).expect("enter");
    let a11y = win.a11y().expect("a11y");
    let node = a11y.node(input).expect("control node");
    assert_eq!(
        node.invalid(),
        Some(true),
        "clearing a required field and submitting makes it invalid"
    );
    assert!(
        a11y.iter()
            .any(|node| node.live_region() == Some(LiveRegion::Assertive)
                && node.live_text() == Some("Enter an email address"))
    );

    // 快照仍有明文字段值，但这里没有密码语义。
    let snapshot = win.snapshot().expect("snapshot");
    assert_eq!(
        snapshot
            .node(input)
            .expect("input")
            .attr("password")
            .and_then(SnapshotAttr::as_bool),
        None
    );
}

#[test]
fn a_password_field_reports_is_password_and_never_leaks_plaintext() {
    let (mut app, window) = show_window(password_window);
    app.host_mut().clipboard_mut().set_text(Some("pasted"));
    {
        let mut win = app.window(window).expect("view");
        let input = input_id(&mut win);
        {
            let a11y = win.a11y().expect("a11y");
            let node = a11y.node(input).expect("control node");
            assert!(node.is_password(), "UIA IsPassword is true");
            let value = node.value().expect("masked value");
            assert_eq!(value.chars().count(), "s3cret".chars().count());
            assert!(value.chars().all(|character| character == '•'));
            assert!(
                !value.contains("s3cret"),
                "the accessibility value never contains plaintext"
            );
            assert_eq!(node.name(), "Password");
        }

        focus_at(&mut win, input);
        // 粘贴是普通本地编辑；已提交值仍是明文，但辅助功能值继续掩码。
        win.paste().expect("paste");
        let snapshot = win.snapshot().expect("snapshot");
        assert_eq!(
            snapshot.node(input).expect("input").text_value(),
            Some("s3cretpasted")
        );
        {
            let a11y = win.a11y().expect("a11y");
            let value = a11y
                .node(input)
                .expect("control node")
                .value()
                .expect("value");
            assert!(value.chars().all(|character| character == '•'));
            assert!(!value.contains("pasted"));
        }

        // 全选后复制：密码模式下复制是无声无操作。
        win.key(Key::Home, Modifiers::default()).expect("home");
        win.key(Key::End, Modifiers::new(true, false, false, false))
            .expect("shift+end");
        win.copy().expect("copy");
    }
    assert_eq!(
        app.host().clipboard().text(),
        Some("pasted"),
        "password copy never writes plaintext to the clipboard"
    );
}

#[test]
fn read_only_and_disabled_text_fields_publish_uia_state() {
    let (mut app, window) = show_window(state_window);
    let mut win = app.window(window).expect("view");
    let snapshot = win.snapshot().expect("snapshot");
    let ids: Vec<NodeId> = snapshot
        .elements()
        .filter(|element| element.tag() == "text-input")
        .map(|element| element.id())
        .collect();
    assert_eq!(ids.len(), 2);
    let a11y = win.a11y().expect("a11y");
    let readonly = a11y.node(ids[0]).expect("read-only node");
    assert_eq!(readonly.name(), "Locked");
    assert!(readonly.is_read_only());
    assert!(readonly.enabled());
    let disabled = a11y.node(ids[1]).expect("disabled node");
    assert_eq!(disabled.name(), "Off");
    assert!(!disabled.enabled());
    assert!(!disabled.is_read_only());
}

#[test]
fn a_number_input_publishes_its_localized_value_without_a_range_pattern() {
    let (mut app, window) = show_window(number_window);
    let mut win = app.window(window).expect("view");
    let input = input_id(&mut win);
    let a11y = win.a11y().expect("a11y");
    let node = a11y.node(input).expect("control node");
    assert_eq!(node.control_type(), ControlType::Edit);
    assert_eq!(node.name(), "Quantity");
    assert_eq!(
        node.help_text(),
        None,
        "an empty description publishes no HelpText"
    );
    assert_eq!(node.value(), Some("١٬٢٣٤٫٥"));
    assert_eq!(
        node.range_value(),
        None,
        "text inputs keep Value/TextPattern as their single value surface"
    );
}

#[test]
fn an_arbitrary_field_control_gets_the_same_uia_relations() {
    let (mut app, window) = show_window(field_window);
    let mut win = app.window(window).expect("view");
    let input = input_id(&mut win);
    {
        let a11y = win.a11y().expect("a11y");
        let node = a11y.node(input).expect("control node");
        assert_eq!(node.name(), "Search");
        assert_eq!(node.help_text(), Some("Press Enter to search."));
        assert!(node.required());
        assert_eq!(node.invalid(), Some(false));
    }
    focus_at(&mut win, input);
    win.key(Key::Enter, Modifiers::default()).expect("enter");
    let a11y = win.a11y().expect("a11y");
    let node = a11y.node(input).expect("control node");
    assert_eq!(node.invalid(), Some(true));
    assert!(
        a11y.iter()
            .any(|node| node.live_region() == Some(LiveRegion::Assertive)
                && node.live_text() == Some("Enter a query"))
    );
}
