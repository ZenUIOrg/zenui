//! `Textarea` 的公共测试宿主投影：真实布局后的多行文档、内部滚动与 UIA。
//!
//! 组件关系、回调与受控结算由 facade 的 UI 用例覆盖；这里只断言已提交
//! 快照、场景与中立辅助功能树：多行 Text/Scroll 几何、视觉行键盘导航、
//! caret 显露目标，以及 Name/HelpText/required/invalid/只读/禁用。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::presentation::NodeId;
use zenui::ui::{Textarea, TextareaOptions, TextareaValue};
use zenui_render::LiveRegion;
use zenui_test::{ControlType, TestApp, TestWindow};

const NOTES: &str = "line1\nline2\nline3\nline4\nline5\nline6\nline7\nline8";

fn textarea_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view class="flex-col gap-2 p-4">
            <Textarea
                label="Notes"
                value={TextareaValue::Uncontrolled(String::from(NOTES))}
                on_input={|_next: String| {}}
                options={TextareaOptions::new()
                    .rows(2)
                    .description("Shared with the team.")}
            />
        </view>
    }
}

fn state_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view class="flex-col gap-2 p-4">
            <Textarea
                label="Locked"
                value={TextareaValue::Uncontrolled(String::from(NOTES))}
                on_input={|_next: String| {}}
                options={TextareaOptions::new().rows(2).read_only(true)}
            />
            <Textarea
                label="Off"
                value={TextareaValue::Uncontrolled(String::from("disabled\nvalue"))}
                on_input={|_next: String| {}}
                options={TextareaOptions::new().rows(2).disabled(true)}
            />
            <Textarea
                label="Rejected"
                value={TextareaValue::Uncontrolled(String::new())}
                on_input={|_next: String| {}}
                options={TextareaOptions::new()
                    .rows(2)
                    .required(true)
                    .invalid(true)
                    .description("Required for the archive.")
                    .error("Write a note")}
            />
        </view>
    }
}

fn show_window(factory: fn(WindowCtx) -> MountResult<MountPlan>) -> (TestApp, WindowCtx) {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary().sized(420, 360), factory)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    (app, window)
}

fn control_id(win: &mut TestWindow<'_>, name: &str) -> NodeId {
    win.a11y()
        .expect("a11y")
        .iter()
        .find(|node| node.control_type() == ControlType::Edit && node.name() == name)
        .and_then(zenui_render::AccessibleNode::node_id)
        .unwrap_or_else(|| panic!("no Edit control named {name}"))
}

fn focus_control(win: &mut TestWindow<'_>, node: NodeId) {
    let rect = win
        .scene()
        .expect("scene")
        .node(node)
        .expect("scene node")
        .rect();
    win.click_at(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
        .expect("click the textarea");
}

fn caret(win: &TestWindow<'_>, node: NodeId) -> usize {
    win.snapshot()
        .expect("snapshot")
        .node(node)
        .and_then(|element| element.edit())
        .expect("edit state")
        .caret()
}

fn selection(win: &TestWindow<'_>, node: NodeId) -> Option<(usize, usize)> {
    win.snapshot()
        .expect("snapshot")
        .node(node)
        .and_then(|element| element.edit())
        .expect("edit state")
        .selection()
}

#[test]
fn a_textarea_publishes_multiline_value_text_and_scroll_geometry() {
    let (mut app, window) = show_window(textarea_window);
    let mut win = app.window(window).expect("view");
    let input = control_id(&mut win, "Notes");

    {
        let scene = win.scene().expect("scene");
        let container = scene
            .scroll_container(Some(input))
            .copied()
            .expect("the textarea owns a scroll container");
        assert!(
            container.content_height() > container.padding_box().height,
            "eight lines overflow the two-row box"
        );
        assert!(container.max_offset().y() > 0);
        let element = scene.node(input).expect("scene node");
        assert!(
            element.rect().height < container.content_height(),
            "the box stays at rows height instead of growing"
        );
    }

    let a11y = win.a11y().expect("a11y");
    let node = a11y.node(input).expect("control node");
    assert_eq!(node.control_type(), ControlType::Edit);
    assert_eq!(node.name(), "Notes", "labelled-by supplies the name");
    assert_eq!(
        node.help_text(),
        Some("Shared with the team."),
        "described-by supplies HelpText"
    );
    assert_eq!(
        node.value(),
        Some(NOTES),
        "the multiline document keeps its newlines"
    );
    assert!(
        node.text_geometry().is_some(),
        "the multiline editor publishes caret geometry for TextPattern"
    );
    let scroll = node
        .scroll_geometry()
        .expect("overflowing text publishes scroll geometry");
    assert!(scroll.vertically_scrollable());
    assert!(
        node.is_scroll_container(),
        "the internal viewport exposes the Scroll pattern surface"
    );
    assert!(node.enabled());
    assert!(!node.is_read_only());
}

#[test]
fn keyboard_navigation_moves_by_visual_line_and_reveals_the_caret_in_its_viewport() {
    let (mut app, window) = show_window(textarea_window);
    let mut win = app.window(window).expect("view");
    let input = control_id(&mut win, "Notes");
    focus_control(&mut win, input);
    // 点击位置取决于布局；先回到文档起点，后面的视觉行断言才确定。
    win.key(Key::Home, Modifiers::new(false, true, false, false))
        .expect("ctrl home");

    // Home/End 只到视觉行端点；Down 保持视觉列；Page 键跳到上下页。
    win.key(Key::Home, Modifiers::default())
        .expect("line start");
    assert_eq!(caret(&win, input), 0);
    win.key(Key::End, Modifiers::default()).expect("line end");
    assert_eq!(caret(&win, input), 5);
    win.key(Key::ArrowDown, Modifiers::default())
        .expect("down a line");
    assert_eq!(caret(&win, input), 11, "second line end keeps the column");
    win.key(Key::PageDown, Modifiers::default())
        .expect("page down");
    let paged = caret(&win, input);
    assert!(paged > 11, "PageDown moves past the second line");
    assert!(paged <= NOTES.chars().count());
    win.key(Key::PageUp, Modifiers::default()).expect("page up");
    assert!(caret(&win, input) < paged, "PageUp moves back");

    // Shift 扩展跨行选择；Ctrl+Home/End 落到文档端点。
    win.key(Key::Home, Modifiers::new(false, true, false, false))
        .expect("ctrl home");
    assert_eq!(caret(&win, input), 0);
    win.key(Key::End, Modifiers::new(true, false, false, false))
        .expect("shift end");
    assert_eq!(
        selection(&win, input),
        Some((0, 5)),
        "Shift+End selects the first visual line"
    );
    win.key(Key::End, Modifiers::new(false, true, false, false))
        .expect("ctrl end");
    assert_eq!(
        caret(&win, input),
        NOTES.chars().count(),
        "Ctrl+End reaches the document end"
    );

    // 最后一行在视口下方：显露计算只指向编辑器自己的容器。
    let (changes, max_before) = {
        let scene = win.scene().expect("scene");
        let container = scene
            .scroll_container(Some(input))
            .copied()
            .expect("container");
        (
            scene.scroll_offsets_to_reveal(input),
            container.max_offset().y(),
        )
    };
    let own = changes
        .iter()
        .find(|(container, _)| *container == Some(input))
        .expect("the editor's own viewport scrolls");
    assert!(own.1.y() > 0, "the document end is revealed downwards");
    assert!(
        changes
            .iter()
            .all(|(container, _)| *container == Some(input)),
        "the editor absorbs the whole reveal"
    );

    // 继续输入让内容变长：同一容器仍是 caret 的显露目标。
    win.key(Key::Enter, Modifiers::default())
        .expect("newline at the end");
    let (changes, max_after) = {
        let scene = win.scene().expect("scene");
        let container = scene
            .scroll_container(Some(input))
            .copied()
            .expect("container");
        (
            scene.scroll_offsets_to_reveal(input),
            container.max_offset().y(),
        )
    };
    assert!(
        max_after > max_before,
        "the new line grows the internal content"
    );
    assert!(
        changes
            .iter()
            .any(|(container, offset)| { *container == Some(input) && offset.y() > 0 }),
        "typing below the viewport keeps revealing the caret"
    );
    let value = win
        .snapshot()
        .expect("snapshot")
        .node(input)
        .and_then(|element| element.text_value())
        .map(str::to_owned);
    assert_eq!(
        value,
        Some(format!("{NOTES}\n")),
        "the newline reaches the committed document"
    );
}

#[test]
fn read_only_disabled_and_invalid_textareas_publish_uia_state() {
    let (mut app, window) = show_window(state_window);
    let mut win = app.window(window).expect("view");

    let locked = control_id(&mut win, "Locked");
    let off = control_id(&mut win, "Off");
    let rejected = control_id(&mut win, "Rejected");

    {
        let a11y = win.a11y().expect("a11y");
        let node = a11y.node(locked).expect("read-only node");
        assert!(node.is_read_only());
        assert!(node.enabled());
        assert_eq!(node.value(), Some(NOTES));
        assert!(
            node.is_scroll_container(),
            "read-only multiline content keeps its Scroll pattern"
        );

        let node = a11y.node(off).expect("disabled node");
        assert!(!node.enabled());
        assert!(!node.is_read_only());

        let node = a11y.node(rejected).expect("invalid node");
        assert!(node.required());
        assert_eq!(node.invalid(), Some(true));
        assert_eq!(node.help_text(), Some("Required for the archive."));
        assert_eq!(node.value(), Some(""));
        assert!(
            a11y.iter().any(|node| {
                node.live_region() == Some(LiveRegion::Assertive)
                    && node.live_text() == Some("Write a note")
            }),
            "the invalid field mounts its error live region"
        );
    }

    // 只读仍可选择与复制；禁用不接受焦点。
    focus_control(&mut win, locked);
    win.key(Key::Home, Modifiers::new(false, true, false, false))
        .expect("ctrl home");
    win.key(Key::End, Modifiers::new(true, false, false, false))
        .expect("shift end");
    assert_eq!(
        selection(&win, locked),
        Some((0, 5)),
        "read-only keeps selection"
    );
    win.copy().expect("copy the read-only selection");
    focus_control(&mut win, off);
    assert_ne!(
        win.snapshot().expect("snapshot").focus(),
        Some(off),
        "a disabled textarea never takes focus"
    );
    assert_eq!(
        app.host().clipboard().text(),
        Some("line1"),
        "read-only multiline copy keeps its selected line"
    );
}
