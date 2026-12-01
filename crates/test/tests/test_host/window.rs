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

    let win = app.window(main).expect("main view");
    assert_eq!(win.text("Shared").expect("main label"), "main");
    drop(win);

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
fn a_closed_window_view_is_rejected() {
    let mut app = app_with_counter();
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("live view");
    win.close_now().expect("close");
    drop(win);
    assert!(matches!(app.window(window), Err(TestError::Closed("main"))));
}
