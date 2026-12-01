//! 场景、命中与滚动行窗口。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::{Runtime, WindowSpec, view};
use zenui_demo::open_todo_window;
use zenui_test::{ControlType, TestApp};

fn counter_window(_: WindowCtx) -> MountResult<MountPlan> {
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

#[test]
fn a_scene_projects_quantized_geometry_and_hit_tests_clicks() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), counter_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    let summary = win.scene_summary().expect("scene");
    assert_eq!(summary.viewport.width, 3600, "900 logical px at quarter px");
    assert_eq!(summary.viewport.height, 2800);
    assert!(summary.nodes.iter().any(|node| node.tag == "button"));
    assert!(summary.nodes.iter().all(|node| node.path.is_some()));
    let text = summary.to_text();
    assert!(text.starts_with("viewport 3600x2800\n"));
    assert!(text.lines().any(|line| line.contains("tag=button")));
    assert!(!text.contains("NodeId"));

    let button = summary
        .nodes
        .iter()
        .find(|node| node.tag == "button")
        .expect("button geometry");
    let x = (button.rect.x as f32 + button.rect.width as f32 / 2.0) / 4.0;
    let y = (button.rect.y as f32 + button.rect.height as f32 / 2.0) / 4.0;
    win.click_at(x, y).expect("click at the button");
    assert_eq!(win.text("Count").expect("count"), "1");
}

#[test]
fn the_accessibility_tree_uses_names_and_control_types() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), counter_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    let tree = win.a11y().expect("accessibility tree");
    assert_eq!(tree.root().name(), "main");
    let button = tree.find_name("Increment").expect("the button");
    assert_eq!(button.control_type(), ControlType::Button);
    assert!(button.enabled());
    assert!(button.focusable());
    assert!(!button.offscreen());

    let count = tree.find_name("Count").expect("the count text");
    assert_eq!(count.control_type(), ControlType::Text);
    assert_eq!(count.name(), "Count");
}

fn role_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view role="main" aria:label="Roles">
            <view role="dialog" aria:label="Dialog" />
            <view role="tree" aria:label="Tree">
                <view role="treeitem" aria:label="Tree item" />
            </view>
            <view role="tablist" aria:label="Tabs">
                <view role="tab" aria:label="Tab one" />
            </view>
            <view role="table" aria:label="Table">
                <view role="row" aria:label="Row one">
                    <view role="cell" aria:label="Cell one" />
                </view>
            </view>
            <view role="menu" aria:label="Menu">
                <view role="menuitem" aria:label="Menu item" />
            </view>
            <view role="progressbar" aria:label="Progress" />
            <view role="slider" aria:label="Volume" />
            <view role="separator" aria:label="Separator" />
            <view role="status" aria:label="Status" />
            <view role="alert" aria:label="Alert" />
            <view role="image" aria:label="Logo" />
            <view role="link" aria:label="Docs" />
            <view role="combobox" aria:label="Combo" />
            <view role="radio" aria:label="Radio" />
            <view role="switch" aria:label="Switch" />
            <view role="tooltip" aria:label="Tip" />
            <view role="scrollview" aria:label="Scroller" />
        </view>
    }
}

#[test]
fn the_accessibility_tree_maps_typed_roles_to_control_types() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), role_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    let tree = win.a11y().expect("accessibility tree");
    for (name, expected) in [
        ("Roles", ControlType::Group),
        ("Dialog", ControlType::Pane),
        ("Tree", ControlType::Tree),
        ("Tree item", ControlType::TreeItem),
        ("Tabs", ControlType::Tab),
        ("Tab one", ControlType::TabItem),
        ("Table", ControlType::Table),
        ("Row one", ControlType::DataItem),
        ("Cell one", ControlType::DataItem),
        ("Menu", ControlType::Menu),
        ("Menu item", ControlType::MenuItem),
        ("Progress", ControlType::ProgressBar),
        ("Volume", ControlType::Slider),
        ("Separator", ControlType::Separator),
        ("Status", ControlType::StatusBar),
        ("Alert", ControlType::Pane),
        ("Logo", ControlType::Image),
        ("Docs", ControlType::Hyperlink),
        ("Combo", ControlType::ComboBox),
        ("Radio", ControlType::RadioButton),
        ("Switch", ControlType::Button),
        ("Tip", ControlType::ToolTip),
        ("Scroller", ControlType::Pane),
    ] {
        assert_eq!(
            tree.find_name(name).map(|node| node.control_type()),
            Some(expected),
            "{name}"
        );
    }
}

#[test]
fn scrolling_moves_the_windowed_for_row_band() {
    let mut runtime = Runtime::new();
    open_todo_window(&mut runtime).expect("open the todo window");
    for index in 0..100 {
        runtime
            .input("What needs to be done?", &format!("Task {index}"))
            .expect("draft");
        runtime.submit("Add task").expect("add");
    }
    let window = runtime
        .windows()
        .into_iter()
        .find(|info| info.window.key() == "main")
        .expect("main window")
        .window;
    let mut app = TestApp::with_runtime(runtime);
    let mut win = app.window(window).expect("view");

    let before = win.scene_summary().expect("first scene");
    let band = before.bands.first().expect("the todo list is windowed");
    assert_eq!(band.first_row, 0);
    assert!(band.total_rows >= 100);
    let mounted_before = before.nodes.len();

    win.scroll_to(600).expect("scroll");
    let after = win.scene_summary().expect("second scene");
    let band = after.bands.first().expect("band after scrolling");
    assert!(after.scroll > 0);
    assert!(band.first_row > 0, "the mounted window moved down");
    assert!(
        after.nodes.len() <= mounted_before,
        "scrolling does not mount more than the visible window"
    );
}
