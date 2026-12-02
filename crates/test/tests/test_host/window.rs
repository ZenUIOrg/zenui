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

fn multiline_window(_: WindowCtx) -> MountResult<MountPlan> {
    let value = signal(String::from("hello world"));
    let submits = signal(0_i32);
    view! {
        <view>
            <form on:submit={move |_event: &mut SubmitEvent| submits.set(submits.get() + 1)}>
                <text-input
                    aria:label="Body"
                    value={value}
                    multiline={true}
                    rows={2}
                    on:input={move |next: String| value.set(next)}
                />
                <text-input
                    aria:label="Single"
                    value={once(String::from("one"))}
                />
            </form>
            <text aria:label="Submits">{move || submits.get().to_string()}</text>
        </view>
    }
}

fn caret(win: &mut zenui_test::TestWindow<'_>, label: &str) -> usize {
    win.snapshot()
        .expect("snapshot")
        .find_label(label)
        .expect("input")
        .edit()
        .expect("edit state")
        .caret()
}

fn app_with_multiline() -> TestApp {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), multiline_window)?;
        Ok(())
    })
    .expect("catalog");
    app
}

#[test]
fn test_host_navigates_multiline_visual_lines_and_enter_inserts_a_newline() {
    let mut app = app_with_multiline();
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.focus("Body").expect("focus");

    win.key(Key::End, Modifiers::default()).expect("line end");
    win.key(Key::Enter, Modifiers::default()).expect("newline");
    assert_eq!(
        win.value("Body").expect("value").as_deref(),
        Some("hello world\n")
    );
    assert_eq!(win.text("Submits").expect("submits"), "0");

    win.type_text("Body", "second").expect("typing");
    assert_eq!(
        win.value("Body").expect("value").as_deref(),
        Some("hello world\nsecond")
    );

    win.key(Key::Home, Modifiers::default())
        .expect("line start");
    assert_eq!(caret(&mut win, "Body"), 12, "Home goes to the line start");
    win.key(Key::End, Modifiers::default()).expect("line end");
    assert_eq!(caret(&mut win, "Body"), 18, "End goes to the line end");
    win.key(Key::ArrowUp, Modifiers::default()).expect("up");
    let up = caret(&mut win, "Body");
    assert!((1..12).contains(&up), "Up keeps the visual column: {up}");
    win.key(Key::ArrowDown, Modifiers::default()).expect("down");
    assert_eq!(
        caret(&mut win, "Body"),
        18,
        "Down returns to the same column"
    );

    win.key(Key::Home, Modifiers::new(false, true, false, false))
        .expect("ctrl home");
    win.key(Key::End, Modifiers::new(true, false, false, false))
        .expect("shift end");
    let snapshot = win.snapshot().expect("snapshot");
    let edit = snapshot
        .find_label("Body")
        .and_then(|element| element.edit())
        .expect("edit state");
    assert_eq!(
        edit.selection(),
        Some((0, 11)),
        "Shift+End selects the first visual line"
    );

    // 单行输入的 Enter 仍然提交表单。
    win.focus("Single").expect("focus");
    win.key(Key::Enter, Modifiers::default())
        .expect("single enter");
    assert_eq!(win.text("Submits").expect("submits"), "1");
}

#[test]
fn test_host_shows_masked_password_values_and_blocks_clipboard_copy() {
    fn password_window(_: WindowCtx) -> MountResult<MountPlan> {
        let value = signal(String::from("secret"));
        view! {
            <view>
                <text-input
                    aria:label="Secret"
                    value={value}
                    password={true}
                    on:input={move |next: String| value.set(next)}
                />
            </view>
        }
    }
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), password_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    {
        let mut win = app.window(window).expect("view");
        win.focus("Secret").expect("focus");
        let snapshot = win.snapshot().expect("snapshot");
        let node = snapshot.find_label("Secret").expect("input").id();
        let a11y = win.a11y().expect("accessibility tree");
        let accessible = a11y.node(node).expect("accessible input");
        assert!(accessible.is_password());
        assert_eq!(
            accessible.value(),
            Some("\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}")
        );
        assert!(
            !accessible
                .value()
                .is_some_and(|value| value.contains("secret")),
            "plaintext never reaches accessibility"
        );

        // 全选后复制不写剪贴板。
        win.key(Key::Home, Modifiers::new(false, true, false, false))
            .expect("ctrl home");
        win.key(Key::End, Modifiers::new(true, true, false, false))
            .expect("ctrl shift end");
        win.copy().expect("copy");
    }
    assert_eq!(app.host().clipboard().text(), None);
    {
        let mut win = app.window(window).expect("view");
        win.focus("Secret").expect("focus");
        win.key(Key::Home, Modifiers::new(false, true, false, false))
            .expect("ctrl home");
        win.key(Key::End, Modifiers::new(true, true, false, false))
            .expect("ctrl shift end");
        // 剪切的剪贴板写入失败，不删除文本。
        win.cut().expect("cut is a password no-op");
        assert_eq!(
            win.value("Secret").expect("value").as_deref(),
            Some("secret")
        );
    }
}

#[test]
fn test_host_enforces_max_length_and_read_only() {
    fn limited_window(_: WindowCtx) -> MountResult<MountPlan> {
        let limited = signal(String::from("ab"));
        let locked = signal(String::from("fixed"));
        view! {
            <view>
                <text-input
                    aria:label="Limited"
                    value={limited}
                    max-length={4}
                    on:input={move |next: String| limited.set(next)}
                />
                <text-input
                    aria:label="Locked"
                    value={locked}
                    read-only={true}
                    on:input={move |next: String| locked.set(next)}
                />
            </view>
        }
    }
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), limited_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    win.focus("Limited").expect("focus");
    win.key(Key::End, Modifiers::default())
        .expect("caret at the end");
    win.type_text("Limited", "wxyz").expect("typing");
    assert_eq!(
        win.value("Limited").expect("value").as_deref(),
        Some("abwx")
    );
    win.type_text("Limited", "q").expect("no room");
    assert_eq!(
        win.value("Limited").expect("value").as_deref(),
        Some("abwx")
    );

    win.focus("Locked").expect("focus");
    assert!(win.type_text("Locked", "x").is_err());
    assert_eq!(
        win.value("Locked").expect("value").as_deref(),
        Some("fixed")
    );
}

/// 词交互探针：一个包含拉丁与 CJK 词的输入，供真实场景几何驱动点击与按键。
fn word_window(_: WindowCtx) -> MountResult<MountPlan> {
    let value = signal(String::from("alpha beta 你好世界"));
    view! {
        <view>
            <text-input
                aria:label="Words"
                value={value}
                on:input={move |next: String| value.set(next)}
            />
        </view>
    }
}

fn edit_state(
    win: &mut zenui_test::TestWindow<'_>,
    label: &str,
) -> (usize, Option<(usize, usize)>) {
    let snapshot = win.snapshot().expect("snapshot");
    let edit = snapshot
        .find_label(label)
        .expect("the labelled input")
        .edit()
        .expect("edit state");
    (edit.caret(), edit.selection())
}

#[test]
fn test_host_word_navigation_multi_click_and_drag_use_the_scene() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), word_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    win.focus("Words").expect("focus");

    // 双击选词：caret 几何来自场景，词边界来自分词语料。
    win.select("Words", 4, 4).expect("caret inside alpha");
    let caret = win.scene_summary().expect("scene").caret.expect("caret");
    let point_x = caret.x as f32 / 4.0 + 0.5;
    let point_y = (caret.y + caret.height / 2) as f32 / 4.0;
    win.click_at(point_x, point_y).expect("first click");
    win.click_at(point_x, point_y).expect("double click");
    assert_eq!(edit_state(&mut win, "Words").1, Some((0, 5)));

    // Ctrl+Left 从词尾回到词首；Ctrl+Right 跨过空白落到下一个词尾。
    win.key(Key::ArrowLeft, Modifiers::new(false, true, false, false))
        .expect("ctrl left");
    assert_eq!(edit_state(&mut win, "Words").0, 0);
    win.key(Key::ArrowRight, Modifiers::new(false, true, false, false))
        .expect("ctrl right");
    assert_eq!(edit_state(&mut win, "Words").0, 5);

    // CJK 词边界：从“世界”中间回到“你好”开头。
    win.select("Words", 13, 13).expect("caret inside 世界");
    win.key(Key::ArrowLeft, Modifiers::new(false, true, false, false))
        .expect("ctrl left cjk");
    assert_eq!(edit_state(&mut win, "Words").0, 11);
    win.key(Key::ArrowRight, Modifiers::new(false, true, false, false))
        .expect("ctrl right cjk");
    assert_eq!(edit_state(&mut win, "Words").0, 13);

    // Ctrl+Backspace 删除整个词。
    win.select("Words", 5, 5).expect("caret at the word end");
    win.key(Key::Backspace, Modifiers::new(false, true, false, false))
        .expect("ctrl backspace");
    assert_eq!(
        win.value("Words").expect("value").as_deref(),
        Some(" beta 你好世界")
    );
    assert_eq!(edit_state(&mut win, "Words").0, 0);
}
