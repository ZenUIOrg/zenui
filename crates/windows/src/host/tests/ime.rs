//! IME 与组合：preedit、提交、取消、候选窗和组合期间的按键。

use super::support::*;
use super::*;

#[test]
fn ime_anchors_follow_the_translated_caret_and_clamp_into_the_client_area() {
    let viewport = Viewport::new(900.0, 700.0, 1.5).expect("viewport");
    // Scene caret to client pixels at 150%.
    assert_eq!(
        ime_candidate_point(viewport, Rect::new(96.0, 62.0, 1.0, 19.0)),
        Some(POINT { x: 144, y: 93 })
    );
    // A partially clipped caret stays inside the client area.
    assert_eq!(
        ime_candidate_point(viewport, Rect::new(-0.5, -10.0, 1.0, 19.0)),
        Some(POINT { x: 0, y: 0 })
    );
    assert_eq!(
        ime_candidate_point(viewport, Rect::new(899.5, 695.0, 1.0, 19.0)),
        Some(POINT { x: 1349, y: 1043 })
    );
}

#[test]
fn a_caret_that_leaves_the_viewport_hides_the_candidate() {
    let viewport = Viewport::new(900.0, 700.0, 1.5).expect("viewport");
    // Fully above, below, left and right; the half-open edge itself is outside.
    assert_eq!(
        ime_candidate_point(viewport, Rect::new(96.0, -20.0, 1.0, 19.0)),
        None
    );
    assert_eq!(
        ime_candidate_point(viewport, Rect::new(96.0, 700.0, 1.0, 19.0)),
        None
    );
    assert_eq!(
        ime_candidate_point(viewport, Rect::new(-1.0, 20.0, 1.0, 19.0)),
        None
    );
    assert_eq!(
        ime_candidate_point(viewport, Rect::new(900.0, 20.0, 1.0, 19.0)),
        None
    );
}

#[test]
fn ime_composition_is_scoped_to_the_receiving_window() {
    let mut host = open_two_input_host();
    let main_ctx = host.windows["main"].ctx;
    let second_ctx = host.windows["second"].ctx;
    let main_id = host
        .runtime
        .presentation_of(main_ctx)
        .expect("main snapshot")
        .find_label("main-input")
        .expect("main input")
        .id();
    let second_id = host
        .runtime
        .presentation_of(second_ctx)
        .expect("second snapshot")
        .find_label("second-input")
        .expect("second input")
        .id();
    host.runtime.focus_node(main_id).expect("focus main");
    host.runtime.focus_node(second_id).expect("focus second");

    send_msg_in(
        &mut host,
        "second",
        MSG {
            message: WM_IME_STARTCOMPOSITION,
            ..MSG::default()
        },
    );

    let main = host
        .runtime
        .presentation_of(main_ctx)
        .expect("main snapshot after");
    let second = host
        .runtime
        .presentation_of(second_ctx)
        .expect("second snapshot after");
    assert!(
        main.node(main_id)
            .expect("main input")
            .edit()
            .expect("edit")
            .composition()
            .is_none(),
        "IME messages do not start a composition in another window"
    );
    assert!(
        second
            .node(second_id)
            .expect("second input")
            .edit()
            .expect("edit")
            .composition()
            .is_some(),
        "the receiving HWND starts its own composition"
    );
}

#[test]
fn enter_is_ignored_while_composing() {
    let mut host = open_host();
    host.runtime.focus("Edit Write tests").expect("focus");
    let node = editor_node(&host);
    host.runtime.compose_start_node(node).expect("start");
    host.runtime
        .compose_update_node(node, "ni")
        .expect("update");

    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_RETURN, false, false)
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    assert_eq!(
        snapshot
            .elements()
            .filter(|element| element.tag() == "checkbox")
            .count(),
        2,
        "Enter during composition does not submit"
    );
    assert!(
        snapshot
            .node(node)
            .expect("editor")
            .edit()
            .expect("edit")
            .composition()
            .is_some(),
        "the composition survives"
    );
}

fn composing_host() -> (Host, NodeId) {
    let mut host = open_host();
    host.runtime.focus("Edit Write tests").expect("focus");
    let node = editor_node(&host);
    with_main(&mut host, |host, window| host.ime_start(window));
    (host, node)
}

#[test]
fn pressing_the_scrollbar_pages_without_cancelling_a_composition() {
    let mut host = open_host();
    for index in 0..100 {
        host.runtime
            .input("What needs to be done?", &format!("Task {index}"))
            .expect("fill the draft");
        host.runtime.submit("Add task").expect("add a row");
    }
    host.render().expect("render the tall window");
    host.runtime
        .focus("Edit Task 0")
        .expect("focus the row input");
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("Edit Task 0")
        .expect("row input")
        .id();
    let (page, offset, pressed) = with_main(&mut host, |host, window| {
        host.ime_start(window).expect("start the composition");
        host.apply_ime_composition(window, node, request(false, true), None, Some("ni".into()))
            .expect("preedit");
        let scene = window.scene.as_ref().expect("scene");
        let bar = scene.scrollbar().expect("scrollbar");
        let page = ((scene.viewport().height() - 24.0).floor() as i32).max(1);
        let point = Point::new(bar.track().x + 2.0, bar.thumb().bottom() + 30.0);
        let lparam = pointer_lparam(point, scene.viewport().scale());
        host.pointer_pressed(window, lparam)
            .expect("press the track");
        Ok((page, window.scroll_offset, window.pressed))
    });
    assert_eq!(offset, page, "the track click pages by one page");
    assert_eq!(pressed, None, "the scrollbar press is not a content press");
    let snapshot = host.runtime.presentation().expect("snapshot");
    let edit = snapshot.node(node).expect("editor").edit().expect("edit");
    assert_eq!(edit.preedit(), Some("ni"), "the composition survives");
    assert!(
        edit.composition().is_some(),
        "pressing the scrollbar does not cancel the composition"
    );
}

#[test]
fn a_composing_editor_keeps_its_scroll_under_editing_keys() {
    let mut host = open_host();
    for index in 0..100 {
        host.runtime
            .input("What needs to be done?", &format!("Task {index}"))
            .expect("fill the draft");
        host.runtime.submit("Add task").expect("add a row");
    }
    host.render().expect("render the tall window");
    host.runtime
        .focus("Edit Task 0")
        .expect("focus the row input");
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("Edit Task 0")
        .expect("row input")
        .id();
    // 滚到聚焦行恰好在窗口上方一行的 grace 里：编辑键仍不得编辑、显露
    // 或滚动，组合与 caret 保持挂载（ADR-0011 的焦点 grace）。
    let band = host.scene(MAIN).expect("scene").row_bands()[0];
    let away = (band.top() + band.row_height() + 10.0) as i32;
    with_main(&mut host, |host, window| {
        host.ime_start(window).expect("start the composition");
        host.apply_ime_composition(window, node, request(false, true), None, Some("ni".into()))
            .expect("preedit");
        // 组合启动本身请求过显露；只观察按键造成的请求。
        window.reveal_requested = false;
        window.scroll_offset = away;
        for key in [VK_HOME, VK_END, VK_LEFT, VK_RIGHT, VK_BACK, VK_DELETE] {
            host.key_down_with(window, key, false, false)
                .expect("composing editing key");
        }
        assert!(
            !window.reveal_requested,
            "composing editing keys do not request a reveal"
        );
        Ok(())
    });
    host.render().expect("render after the composing keys");
    assert_eq!(
        host.windows[MAIN].scroll_offset, away,
        "composing editing keys do not scroll the window"
    );
    let snapshot = host.runtime.presentation().expect("snapshot");
    let edit = snapshot.node(node).expect("editor").edit().expect("edit");
    assert_eq!(edit.preedit(), Some("ni"), "the composition survives");
    assert!(
        edit.composition().is_some(),
        "composing editing keys do not end the composition"
    );
}

#[test]
fn scrolling_a_focused_composing_row_out_of_the_grace_window_blurs_it() {
    let mut host = open_host();
    for index in 0..100 {
        host.runtime
            .input("What needs to be done?", &format!("Task {index}"))
            .expect("fill the draft");
        host.runtime.submit("Add task").expect("add a row");
    }
    host.render().expect("render the tall window");
    host.runtime
        .focus("Edit Task 0")
        .expect("focus the row input");
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("Edit Task 0")
        .expect("row input")
        .id();
    with_main(&mut host, |host, window| {
        host.ime_start(window).expect("start the composition");
        host.apply_ime_composition(window, node, request(false, true), None, Some("ni".into()))
            .expect("preedit");
        // 开始时请求的显露已经发生；这里只观察滚动后的行为。
        window.reveal_requested = false;
        Ok(())
    });

    // 远距离滚动：目标窗口从列表顶部离开，聚焦行超过一行 grace。
    host.windows
        .get_mut(MAIN)
        .expect("the main window")
        .scroll_offset = 2000;
    host.render().expect("render the far window");
    assert!(
        host.runtime.focused().is_none(),
        "the focused row is blurred before it unmounts"
    );
    let snapshot = host.runtime.presentation().expect("snapshot");
    assert_eq!(snapshot.focus(), None);
    assert!(
        snapshot.node(node).is_none(),
        "the composing row was unmounted by the new window"
    );
}

#[test]
fn ime_flags_recognize_the_composition_string() {
    assert_eq!(ime_request(0), request(false, false));
    assert_eq!(ime_request(GCS_COMPSTR.0), request(false, true));
}

#[test]
fn ime_flags_recognize_the_result_string() {
    assert_eq!(ime_request(GCS_RESULTSTR.0), request(true, false));
    assert_eq!(
        ime_request(GCS_COMPSTR.0 | GCS_RESULTSTR.0),
        request(true, true)
    );
}

#[test]
fn ime_update_shows_preedit_without_writing_the_model() {
    let (mut host, node) = composing_host();
    with_main(&mut host, |host, window| {
        host.apply_ime_composition(window, node, request(false, true), None, Some("ni".into()))
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot.node(node).expect("editor");
    assert_eq!(element.text_value(), Some("Write tests"));
    let edit = element.edit().expect("edit");
    assert_eq!(edit.preedit(), Some("ni"));
    assert!(edit.composition().is_some());
}

#[test]
fn a_wm_char_commits_the_active_composition() {
    let (mut host, node) = composing_host();
    with_main(&mut host, |host, window| {
        host.apply_ime_composition(
            window,
            node,
            request(false, true),
            None,
            Some("zhong".into()),
        )
    });
    with_main(&mut host, |host, window| {
        host.char_typed(window, WPARAM(u32::from('中') as usize), LPARAM(0))
    });

    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot.node(node).expect("editor");
    assert_eq!(element.text_value(), Some("Write tests中"));
    let edit = element.edit().expect("edit");
    assert_eq!(edit.composition(), None);
    assert_eq!(edit.preedit(), None);
}

#[test]
fn ime_commit_inserts_the_result() {
    let (mut host, node) = composing_host();
    with_main(&mut host, |host, window| {
        host.apply_ime_composition(window, node, request(true, false), Some("你".into()), None)
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot.node(node).expect("editor");
    assert_eq!(element.text_value(), Some("Write tests你"));
    assert!(element.edit().expect("edit").composition().is_none());
}

#[test]
fn ime_commit_then_update_starts_the_next_composition() {
    let (mut host, node) = composing_host();
    with_main(&mut host, |host, window| {
        host.apply_ime_composition(
            window,
            node,
            request(true, true),
            Some("你".into()),
            Some("ni".into()),
        )
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot.node(node).expect("editor");
    assert!(element.text_value().expect("value").ends_with('你'));
    let edit = element.edit().expect("edit");
    assert_eq!(edit.preedit(), Some("ni"));
    assert!(edit.composition().is_some());
}

#[test]
fn an_empty_result_cancels_the_composition() {
    let (mut host, node) = composing_host();
    with_main(&mut host, |host, window| {
        host.apply_ime_composition(window, node, request(true, false), None, None)
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot.node(node).expect("editor");
    assert_eq!(element.text_value(), Some("Write tests"));
    assert!(element.edit().expect("edit").composition().is_none());
}

#[test]
fn escape_cancels_composition_without_writing_the_model() {
    let (mut host, node) = composing_host();
    host.runtime
        .compose_update_node(node, "ni")
        .expect("preedit");

    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_ESCAPE, false, false)
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot.node(node).expect("editor");
    assert_eq!(element.text_value(), Some("Write tests"));
    assert!(
        element.edit().expect("edit").composition().is_none(),
        "Escape ends the composition"
    );
}

#[test]
fn an_ime_consumed_key_cancels_a_local_composition() {
    let (mut host, node) = composing_host();
    host.runtime
        .compose_update_node(node, "ni")
        .expect("preedit");

    // 没有真实 IME 上下文时 OS 组合串为空；本地仍在组合，按 Escape 的
    // 静默结束路径补一次取消。
    with_main(&mut host, |host, window| {
        host.key_down(window, WPARAM(VK_PROCESSKEY.0 as usize), LPARAM(0))
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot.node(node).expect("editor");
    assert_eq!(element.text_value(), Some("Write tests"));
    assert!(
        element.edit().expect("edit").composition().is_none(),
        "a local composition without an OS string is cancelled"
    );
}

#[test]
fn wm_killfocus_cancels_composition() {
    let (mut host, node) = composing_host();
    host.runtime
        .compose_update_node(node, "ni")
        .expect("preedit");
    let message = MSG {
        message: WM_KILLFOCUS,
        ..MSG::default()
    };
    send_msg(&mut host, message);
    assert!(
        !host.windows[MAIN].close_requested,
        "focus loss does not close the window"
    );
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot.node(node).expect("editor");
    assert_eq!(element.text_value(), Some("Write tests"));
    assert!(element.edit().expect("edit").composition().is_none());
}

#[test]
fn ime_without_focus_is_a_no_op() {
    let mut host = open_host();
    with_main(&mut host, |host, window| host.ime_start(window));
    with_main(&mut host, |host, window| {
        host.ime_composition(window, LPARAM(GCS_COMPSTR.0 as isize))
    });
    with_main(&mut host, |host, window| host.ime_cancel(window));
}

#[test]
fn ime_message_routing_starts_and_ends_composition() {
    let mut host = open_host();
    host.runtime.focus("Edit Write tests").expect("focus");
    let node = editor_node(&host);

    let start = MSG {
        message: WM_IME_STARTCOMPOSITION,
        ..MSG::default()
    };
    send_msg(&mut host, start);
    let snapshot = host.runtime.presentation().expect("snapshot");
    assert!(
        snapshot
            .node(node)
            .expect("editor")
            .edit()
            .expect("edit")
            .composition()
            .is_some(),
        "WM_IME_STARTCOMPOSITION starts the composition"
    );

    let end = MSG {
        message: WM_IME_ENDCOMPOSITION,
        ..MSG::default()
    };
    send_msg(&mut host, end);
    let snapshot = host.runtime.presentation().expect("snapshot");
    assert!(
        snapshot
            .node(node)
            .expect("editor")
            .edit()
            .expect("edit")
            .composition()
            .is_none(),
        "WM_IME_ENDCOMPOSITION cancels the composition"
    );
}

#[test]
fn ime_composition_without_an_os_string_keeps_an_empty_composition() {
    let mut host = open_host();
    host.runtime.focus("Edit Write tests").expect("focus");
    let node = editor_node(&host);
    let message = MSG {
        message: WM_IME_COMPOSITION,
        lParam: LPARAM(GCS_COMPSTR.0 as isize),
        ..MSG::default()
    };
    send_msg(&mut host, message);
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot.node(node).expect("editor");
    assert_eq!(element.text_value(), Some("Write tests"));
    assert!(
        element.edit().expect("edit").composition().is_some(),
        "the update path starts a composition even with an empty string"
    );
}

#[test]
fn ime_char_is_ignored_to_avoid_double_commits() {
    let mut host = open_host();
    host.runtime.focus("Edit Write tests").expect("focus");
    let node = editor_node(&host);
    let message = MSG {
        message: WM_IME_CHAR,
        wParam: WPARAM('X' as usize),
        ..MSG::default()
    };
    send_msg(&mut host, message);
    let snapshot = host.runtime.presentation().expect("snapshot");
    assert_eq!(
        snapshot.node(node).expect("editor").text_value(),
        Some("Write tests"),
        "WM_IME_CHAR does not insert a second copy"
    );
}

#[test]
fn a_window_action_keeps_synchronous_messages_out_of_the_host() {
    let mut host = open_host();
    host.render().expect("render");
    let hwnd = host.hwnd(MAIN).expect("a live window");
    {
        let _pointer = HostPointer::install(&mut host as *mut Host);
        host.with_window(MAIN, |host, window| {
            // 真实 IME 会在 ImmGetCompositionStringW / ImmSetCompositionWindow
            // 内同步送出 WM_IME_NOTIFY 等消息；动作正在借用宿主，窗口过程
            // 不得再次借出，否则会把取出的窗口当成已关闭。
            // 安全：SendMessageW 在调用线程同步调用窗口过程；外层不读取宿主。
            unsafe {
                SendMessageW(hwnd, WM_IME_COMPOSITION, None, None);
            }
            host.without_routing(Some(window.hwnd()), |_| unsafe {
                SendMessageW(hwnd, WM_IME_COMPOSITION, None, None);
            });
            // 内层动作结束后外层仍然借用宿主；路由必须保持关闭。
            // 安全：同上。
            unsafe {
                SendMessageW(hwnd, WM_IME_COMPOSITION, None, None);
            }
            Ok(())
        })
        .expect("the action finishes");
    }
    assert!(
        host.deferred_error.is_none(),
        "a synchronous IME message borrowed the host twice: {:?}",
        host.deferred_error
    );
}

/// 外部 reset 探针：编辑器的值来自应用 Signal，任务交付时写入新值。
fn external_reset_host(reset: &'static str) -> (Host, NodeId) {
    let mut runtime = Runtime::new();
    let field = runtime
        .setup(|| signal(String::from("old")))
        .expect("application setup");
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), move |_| {
                view! {
                    <text-input
                        aria:label="Field"
                        value={field}
                        on:input={move |value: String| field.set(value)}
                    />
                }
            })?;
            Ok(())
        })
        .expect("catalog");
    let task = runtime
        .spawn_task(runtime.task_scope(), move |_| String::from(reset))
        .expect("spawn the reset task");
    runtime
        .task_done(task, move |value| {
            field.set(value);
            Ok(())
        })
        .expect("reset continuation");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.runtime.focus("Field").expect("focus");
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("Field")
        .expect("field")
        .id();
    (host, node)
}

#[test]
fn an_external_reset_during_composition_cancels_the_os_composition() {
    let (mut host, node) = external_reset_host("external");
    with_main(&mut host, |host, window| {
        host.ime_start(window)?;
        host.apply_ime_composition(window, node, request(false, true), None, Some("ni".into()))
    });
    with_main(&mut host, |_, window| {
        window.os_composition = Some(true);
        Ok(())
    });

    host.runtime.wait_for_tasks();
    host.deliver_tasks().expect("deliver the external reset");

    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot.node(node).expect("field");
    assert_eq!(element.text_value(), Some("external"));
    let edit = element.edit().expect("edit");
    assert_eq!(edit.preedit(), None, "the reset cancelled the preedit");
    assert_eq!(edit.caret(), 8, "the caret moves to the end");
    assert_eq!(edit.selection(), None);
    let notifications = with_main(&mut host, |_, window| Ok(window.ime_cancel_notifications));
    assert_eq!(
        notifications, 1,
        "the host tells the OS IME to drop its composition string"
    );
}

#[test]
fn a_normal_composition_survives_an_unrelated_task_delivery() {
    let mut runtime = Runtime::new();
    let (field, status) = runtime
        .setup(|| (signal(String::from("old")), signal(String::from("idle"))))
        .expect("application setup");
    runtime
        .declare_windows(move |catalog| {
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 240), move |_| {
                let shown = memo(move || status.get());
                view! {
                    <view>
                        <text aria:label="status">{shown}</text>
                        <text-input
                            aria:label="Field"
                            value={field}
                            on:input={move |value: String| field.set(value)}
                        />
                    </view>
                }
            })?;
            Ok(())
        })
        .expect("catalog");
    let task = runtime
        .spawn_task(runtime.task_scope(), |_| String::from("done"))
        .expect("spawn the status task");
    runtime
        .task_done(task, move |value| {
            status.set(value);
            Ok(())
        })
        .expect("status continuation");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open host");
    host.runtime.focus("Field").expect("focus");
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("Field")
        .expect("field")
        .id();
    with_main(&mut host, |host, window| {
        host.ime_start(window)?;
        host.apply_ime_composition(window, node, request(false, true), None, Some("ni".into()))
    });
    with_main(&mut host, |_, window| {
        window.os_composition = Some(true);
        Ok(())
    });

    host.runtime.wait_for_tasks();
    host.deliver_tasks().expect("deliver the status");

    let snapshot = host.runtime.presentation().expect("snapshot");
    assert_eq!(
        snapshot.find_label("status").expect("label").text(),
        "done",
        "the unrelated delivery repainted the window"
    );
    let edit = snapshot.node(node).expect("field").edit().expect("edit");
    assert_eq!(edit.preedit(), Some("ni"), "the composition survives");
    assert!(edit.composition().is_some());
    let notifications = with_main(&mut host, |_, window| Ok(window.ime_cancel_notifications));
    assert_eq!(notifications, 0, "the OS IME keeps its composition");
}

#[test]
fn tab_cancels_the_composition_before_moving_focus() {
    let (mut host, node) = composing_host();
    host.runtime
        .compose_update_node(node, "ni")
        .expect("preedit");
    with_main(&mut host, |host, window| {
        host.key_down_with(window, VK_TAB, false, false)
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    let element = snapshot.node(node).expect("editor");
    assert_eq!(element.text_value(), Some("Write tests"));
    assert!(element.edit().expect("edit").composition().is_none());
}

#[test]
fn pointer_input_cancels_the_composition() {
    let (mut host, node) = composing_host();
    host.runtime
        .compose_update_node(node, "ni")
        .expect("preedit");
    with_main(&mut host, |host, window| {
        host.pointer_pressed(window, LPARAM(0))
    });
    let snapshot = host.runtime.presentation().expect("snapshot");
    assert!(
        snapshot
            .node(node)
            .expect("editor")
            .edit()
            .expect("edit")
            .composition()
            .is_none()
    );
}

#[test]
fn suspending_a_parent_cancels_its_ime_composition() {
    let mut host = open_confirm_host();
    let node = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("draft")
        .expect("draft input")
        .id();
    host.runtime.focus_node(node).expect("focus the draft");
    host.runtime.compose_start_node(node).expect("start");
    host.runtime
        .compose_update_node(node, "ni")
        .expect("update");

    send_msg(
        &mut host,
        MSG {
            message: WM_CLOSE,
            ..Default::default()
        },
    );
    let main = host.windows[MAIN].ctx;
    let snapshot = host.runtime.presentation_of(main).expect("snapshot");
    assert!(
        snapshot
            .node(node)
            .expect("draft")
            .edit()
            .expect("edit")
            .composition()
            .is_none(),
        "suspending the parent cancels the pending composition"
    );
    assert!(!host.windows[MAIN].enabled);
}

#[component]
fn HostCompositionFlushWindow(runs: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let open = signal(false);
    let when = memo(move || open.get());
    let draft = signal(String::new());
    view! {
        <view>
            <text-input
                aria:label="editor"
                value={draft}
                on:compositionend={move |_event: &mut CompositionEvent| -> Result<(), HandlerError> {
                    open.set(true);
                    Err(HandlerError::new("composition refused"))
                }}
            />
            <button aria:label="ok" on:click={move || runs.set(runs.get() + 1)}>"OK"</button>
            <Show when={when}><HostFlushBomb /></Show>
        </view>
    }
}

#[test]
fn a_composition_commit_flush_failure_is_a_diagnostic_and_the_loop_continues() {
    let runs = Rc::new(Cell::new(0));
    let mut runtime = Runtime::new();
    let run_count = Rc::clone(&runs);
    runtime
        .declare_windows(move |catalog| {
            let runs = Rc::clone(&run_count);
            catalog.window(WindowSpec::new(MAIN).primary().sized(320, 200), move |_| {
                let runs = Rc::clone(&runs);
                view! { <HostCompositionFlushWindow runs={runs} /> }
            })?;
            Ok(())
        })
        .expect("declare the composition flush window");
    let mut host = Host::open(runtime, HostConfig::hidden()).expect("open the host");
    host.render().expect("render the first frame");
    host.runtime.focus("editor").expect("focus the editor");
    let editor = host
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("editor")
        .expect("editor")
        .id();
    host.runtime
        .compose_start_node(editor)
        .expect("start the composition");
    host.runtime
        .compose_update_node(editor, "ni")
        .expect("update the preedit");

    let failure = dispatch_msg_in(
        &mut host,
        MAIN,
        MSG {
            message: WM_CHAR,
            wParam: WPARAM('你' as u32 as usize),
            lParam: LPARAM(0),
            ..Default::default()
        },
    );
    assert!(
        failure.is_none(),
        "the composition flush failure cannot end the message loop: {failure:?}"
    );
    let diagnostics = host.take_diagnostics();
    assert!(
        diagnostics
            .iter()
            .filter_map(HostDiagnostic::note)
            .any(|message| message.contains("composition refused")),
        "the composition handler failure is surfaced: {diagnostics:?}"
    );
    assert!(
        diagnostics
            .iter()
            .filter_map(HostDiagnostic::note)
            .any(|message| message.contains("focus flush boom")),
        "the end-of-turn flush failure is surfaced: {diagnostics:?}"
    );

    let failure = click_label_in_result(&mut host, MAIN, "ok");
    assert!(
        failure.is_none(),
        "the next click is processed: {failure:?}"
    );
    assert_eq!(runs.get(), 1, "the next message reaches its handler");
    assert!(host.hwnd(MAIN).is_some(), "the window stays alive");
}
