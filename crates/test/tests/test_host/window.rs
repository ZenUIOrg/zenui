//! 窗口模式、根模式、标签查找与 turn 结算。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::{WindowSpec, view};
use zenui_test::{LookupError, TestApp, TestError};

fn counter_window(cx: WindowCtx) -> MountResult<MountPlan> {
    let _ = cx;
    let count = signal(0);
    view! {
        <view>
            <text aria:label="Count">{move || count.get().to_string()}</text>
            <button
                aria:label="Increment"
                on:click={move |_| count.set(count.get() + 1)}
            >
                "Add"
            </button>
        </view>
    }
}

fn editor_window(_: WindowCtx) -> MountResult<MountPlan> {
    let value = signal(String::from("hello"));
    view! {
        <view>
            <text-input
                aria:label="Editor"
                value={value}
                on:input={move |event: &mut InputEvent| {
                    value.set(event.value().to_owned());
                }}
            />
        </view>
    }
}

fn app_with_editor() -> TestApp {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), editor_window)?;
        Ok(())
    })
    .expect("catalog");
    app
}

fn app_with_counter() -> TestApp {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), counter_window)?;
        Ok(())
    })
    .expect("catalog");
    app
}

#[test]
fn a_headless_root_projects_its_text() {
    let mut app = TestApp::new();
    app.mount_headless(|| view! { <text>"hello"</text> })
        .expect("mount");
    let root = app.root();
    let tree = root.tree().expect("tree");
    assert_eq!(tree.roots[0].text, "hello");
    assert_eq!(tree.roots[0].path, "0");
}

#[test]
fn a_window_click_routes_and_updates_the_projection() {
    let mut app = app_with_counter();
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    assert_eq!(win.text("Count").expect("count"), "0");

    let report = win.click("Increment").expect("click");
    assert!(report.changed(), "the text binding changes the frame");
    assert_eq!(win.text("Count").expect("count"), "1");

    win.click("Increment").expect("click again");
    assert_eq!(win.text("Count").expect("count"), "2");
}

#[test]
fn labels_are_scoped_to_the_requested_window() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <text aria:label="Shared">"main"</text> }
        })?;
        catalog.window(WindowSpec::new("other"), |_| {
            view! { <text aria:label="Shared">"other"</text> }
        })?;
        Ok(())
    })
    .expect("catalog");

    let main = app.show("main").expect("show main");
    let other = app.show("other").expect("show other");

    {
        let win = app.window(main).expect("main view");
        assert_eq!(win.text("Shared").expect("main label"), "main");
    }

    let win = app.window(other).expect("other view");
    assert_eq!(win.text("Shared").expect("other label"), "other");
}

#[test]
fn duplicate_labels_are_ambiguous() {
    let mut app = TestApp::new();
    app.mount_headless(|| {
        view! {
            <view>
                <text aria:label="Same">"a"</text>
                <text aria:label="Same">"b"</text>
            </view>
        }
    })
    .expect("mount");
    let root = app.root();
    let error = root.node("Same").expect_err("ambiguous");
    assert!(matches!(
        error,
        TestError::Lookup(LookupError::Ambiguous { count: 2, .. })
    ));
    assert_eq!(root.nodes("Same").expect("both").len(), 2);
}

#[test]
fn copy_cut_and_paste_use_the_committed_selection() {
    let mut app = app_with_editor();
    let window = app.show("main").expect("show");
    {
        let mut win = app.window(window).expect("view");
        win.focus("Editor").expect("focus");
        win.select("Editor", 1, 4).expect("select");
        win.copy().expect("copy");
    }
    assert_eq!(app.host().clipboard().text(), Some("ell"));

    {
        let mut win = app.window(window).expect("view");
        win.cut().expect("cut");
        assert_eq!(win.value("Editor").expect("value").as_deref(), Some("ho"));
    }
    assert_eq!(app.host().clipboard().text(), Some("ell"));

    app.host_mut().clipboard_mut().set_text(Some("X\nY\tZ"));
    {
        let mut win = app.window(window).expect("view");
        win.select("Editor", 1, 1).expect("collapse");
        win.paste().expect("paste");
        assert_eq!(
            win.value("Editor").expect("value").as_deref(),
            Some("hXYZo")
        );
    }
}

#[test]
fn a_failed_clipboard_write_leaves_the_selection_and_value_unchanged() {
    let mut app = app_with_editor();
    let window = app.show("main").expect("show");
    {
        let mut win = app.window(window).expect("view");
        win.focus("Editor").expect("focus");
        win.select("Editor", 1, 4).expect("select");
    }
    app.host_mut().clipboard_mut().fail_next_write();
    {
        let mut win = app.window(window).expect("view");
        assert!(win.copy().is_err());
    }
    app.host_mut().clipboard_mut().fail_next_write();
    {
        let mut win = app.window(window).expect("view");
        assert!(win.cut().is_err());
        assert_eq!(
            win.value("Editor").expect("value").as_deref(),
            Some("hello")
        );
    }
    assert_eq!(app.host().clipboard().text(), None);
}

#[test]
fn app_commands_are_reached_through_the_test_window() {
    use std::cell::Cell;
    use std::rc::Rc;

    use zenui::CommandSource;

    let hit = Rc::new(Cell::new(false));
    let observed = Rc::clone(&hit);
    let mut app = app_with_counter();
    app.on_app_command("app:act", move |_| observed.set(true))
        .expect("register the app command");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    win.command("app:act", CommandSource::Tray)
        .expect("dispatch the tray command");
    assert!(hit.get(), "the app-level handler ran");
}

#[test]
fn a_closed_window_view_is_rejected() {
    let mut app = app_with_counter();
    let window = app.show("main").expect("show");
    {
        let mut win = app.window(window).expect("live view");
        win.close_now().expect("close");
    }
    assert!(matches!(app.window(window), Err(TestError::Closed("main"))));
}
