//! 统一指针、捕获、hover、滚轮与 click 合成的 headless 覆盖。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::prelude::*;
use crate::runtime::*;

fn labelled(app: &Runtime, label: &str) -> NodeId {
    app.presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("labelled element `{label}`"))
        .id()
}

fn level(node: NodeId, rect: Rect) -> HitLevel {
    HitLevel::new(node, rect)
}

fn down(
    app: &mut Runtime,
    node: NodeId,
    rect: Rect,
    pointer_type: PointerType,
    id: u32,
) -> TurnReport {
    let input = PointerInput::new(
        PointerEventKind::Down,
        id,
        pointer_type,
        Point::new(rect.x() + 4.0, rect.y() + 6.0),
    )
    .with_button(Some(MouseButton::Primary))
    .with_buttons(PointerButtons::new(true, false, false))
    .with_pressure(0.75)
    .with_hit_path(Some(HitPath::new(vec![level(node, rect)])));
    app.dispatch_pointer(input).expect("pointer down")
}

fn up(
    app: &mut Runtime,
    node: NodeId,
    rect: Rect,
    pointer_type: PointerType,
    id: u32,
) -> TurnReport {
    let input = PointerInput::new(
        PointerEventKind::Up,
        id,
        pointer_type,
        Point::new(rect.x() + 4.0, rect.y() + 6.0),
    )
    .with_button(Some(MouseButton::Primary))
    .with_hit_path(Some(HitPath::new(vec![level(node, rect)])));
    app.dispatch_pointer(input).expect("pointer up")
}

fn moved(app: &mut Runtime, path: Option<HitPath>, x: f32, y: f32) -> TurnReport {
    let input = PointerInput::new(
        PointerEventKind::Move,
        1,
        PointerType::Mouse,
        Point::new(x, y),
    )
    .with_hit_path(path);
    app.dispatch_pointer(input).expect("pointer move")
}

type SeenPointer = (PointerType, u32, f32, Point, Rect, usize);

#[test]
fn mouse_pen_and_touch_share_the_pointer_payload() {
    let seen: Rc<RefCell<Vec<SeenPointer>>> = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&seen);
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(move || {
        let record = Rc::clone(&record);
        view! {
            <view
                aria:label="surface"
                on:pointerdown={move |event: &mut PointerEvent| {
                    record.borrow_mut().push((
                        event.pointer_type(),
                        event.pointer_id(),
                        event.pressure(),
                        event.local_position(),
                        event.target_rect(),
                        event.hit_path().levels().len(),
                    ));
                }}
            >"Surface"</view>
        }
    })
    .expect("mount");
    let node = labelled(&app, "surface");
    let rect = Rect::new(10.0, 20.0, 100.0, 50.0);

    for (pointer_type, id) in [
        (PointerType::Mouse, 1),
        (PointerType::Pen, 7),
        (PointerType::Touch, 9),
    ] {
        let report = down(&mut app, node, rect, pointer_type, id);
        assert!(report.is_ok());
        up(&mut app, node, rect, pointer_type, id);
    }

    let seen = seen.borrow();
    assert_eq!(seen.len(), 3);
    for (index, (pointer_type, id)) in [
        (PointerType::Mouse, 1),
        (PointerType::Pen, 7),
        (PointerType::Touch, 9),
    ]
    .into_iter()
    .enumerate()
    {
        let (seen_type, seen_id, pressure, local, rect_seen, path_len) = seen[index];
        assert_eq!(seen_type, pointer_type);
        assert_eq!(seen_id, id);
        assert!((pressure - 0.75).abs() < f32::EPSILON);
        assert_eq!(
            local,
            Point::new(4.0, 6.0),
            "local position is target-relative"
        );
        assert_eq!(rect_seen, rect);
        assert_eq!(path_len, 1);
    }
}

#[test]
fn captured_target_receives_move_and_up_outside_its_own_hit_path() {
    let moves = Rc::new(Cell::new(0));
    let ups = Rc::new(Cell::new(0));
    let outside_moves = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let moves = Rc::clone(&moves);
        let ups = Rc::clone(&ups);
        let outside_moves = Rc::clone(&outside_moves);
        move || {
            let target = element_ref();
            let down_capture = target;
            view! {
                <view>
                    <view
                        ref={target}
                        aria:label="capture-row"
                        on:pointerdown={move |_event: &mut PointerEvent| {
                            let _ = down_capture.capture_pointer();
                        }}
                        on:pointermove={move |_event: &mut PointerEvent| {
                            moves.set(moves.get() + 1);
                        }}
                        on:pointerup={move |_event: &mut PointerEvent| {
                            ups.set(ups.get() + 1);
                        }}
                    >"Row"</view>
                    <view
                        aria:label="elsewhere"
                        on:pointermove={move |_event: &mut PointerEvent| {
                            outside_moves.set(outside_moves.get() + 1);
                        }}
                    >"Elsewhere"</view>
                </view>
            }
        }
    })
    .expect("mount");
    let row = labelled(&app, "capture-row");
    let elsewhere = labelled(&app, "elsewhere");
    let row_rect = Rect::new(0.0, 0.0, 100.0, 40.0);
    let other_rect = Rect::new(0.0, 40.0, 100.0, 40.0);

    down(&mut app, row, row_rect, PointerType::Mouse, 1);
    // 移到另一个元素上：捕获目标继续接收 move，普通目标不接收。
    moved(
        &mut app,
        Some(HitPath::new(vec![level(elsewhere, other_rect)])),
        20.0,
        60.0,
    );
    assert_eq!(moves.get(), 1);
    assert_eq!(outside_moves.get(), 0);
    // 捕获期间 up 仍路由到捕获目标；随后捕获自动释放。
    up(&mut app, elsewhere, other_rect, PointerType::Mouse, 1);
    assert_eq!(ups.get(), 1);
    moved(
        &mut app,
        Some(HitPath::new(vec![level(elsewhere, other_rect)])),
        20.0,
        60.0,
    );
    assert_eq!(moves.get(), 1);
    assert_eq!(outside_moves.get(), 1, "capture is released after up");
}

#[test]
fn hover_enter_and_leave_follow_the_hit_path() {
    let events: Rc<RefCell<Vec<(&'static str, u32)>>> = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let events = Rc::clone(&events);
        move || {
            let enter = Rc::clone(&events);
            let leave = Rc::clone(&events);
            view! {
                <view
                    aria:label="row"
                    on:pointerenter={move |event: &mut PointerEvent| {
                        enter.borrow_mut().push(("enter", event.target().slot()));
                    }}
                    on:pointerleave={move |event: &mut PointerEvent| {
                        leave.borrow_mut().push(("leave", event.target().slot()));
                    }}
                >"Row"</view>
            }
        }
    })
    .expect("mount");
    let row = labelled(&app, "row");
    let rect = Rect::new(0.0, 0.0, 100.0, 40.0);
    let path = HitPath::new(vec![level(row, rect)]);

    moved(&mut app, Some(path.clone()), 4.0, 4.0);
    moved(&mut app, Some(path), 5.0, 5.0);
    assert_eq!(
        events.borrow().len(),
        1,
        "staying on the same path emits nothing"
    );
    moved(&mut app, Some(HitPath::new(vec![])), 200.0, 200.0);
    let events = events.borrow();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].0, "enter");
    assert_eq!(events[1].0, "leave");
    assert_eq!(events[0].1, row.slot());
}

#[test]
fn wheel_routes_to_the_hit_target_and_consumption_blocks_the_default() {
    let deltas = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let deltas = Rc::clone(&deltas);
        move || {
            let deltas = Rc::clone(&deltas);
            view! {
                <view
                    aria:label="scroller"
                    on:wheel={move |event: &mut WheelEvent| {
                        deltas.borrow_mut().push(event.delta().y());
                        event.consume();
                    }}
                >"Scroller"</view>
            }
        }
    })
    .expect("mount");
    let node = labelled(&app, "scroller");
    let rect = Rect::new(0.0, 0.0, 100.0, 100.0);
    let report = app
        .dispatch_wheel(
            WheelInput::new(WheelDelta::new(0.0, 1.0), Point::new(10.0, 10.0))
                .with_hit_path(Some(HitPath::new(vec![level(node, rect)]))),
        )
        .expect("wheel");
    assert!(report.outcome().consumed());
    assert_eq!(deltas.borrow().as_slice(), [1.0]);
}

#[test]
fn release_in_the_same_target_synthesizes_click_and_double_click() {
    let clicks = Rc::new(RefCell::new(Vec::new()));
    let doubles = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let clicks = Rc::clone(&clicks);
        let doubles = Rc::clone(&doubles);
        move || {
            let clicks = Rc::clone(&clicks);
            let doubles = Rc::clone(&doubles);
            view! {
                <view
                    aria:label="target"
                    on:click={move |event: &mut ClickEvent| {
                        clicks.borrow_mut().push(event.click_count());
                    }}
                    on:dblclick={move |_event: &mut ClickEvent| {
                        doubles.set(doubles.get() + 1);
                    }}
                >"Target"</view>
            }
        }
    })
    .expect("mount");
    let node = labelled(&app, "target");
    let rect = Rect::new(0.0, 0.0, 100.0, 40.0);

    down(&mut app, node, rect, PointerType::Mouse, 1);
    up(&mut app, node, rect, PointerType::Mouse, 1);
    assert_eq!(clicks.borrow().as_slice(), [1]);

    down(&mut app, node, rect, PointerType::Mouse, 1);
    up(&mut app, node, rect, PointerType::Mouse, 1);
    assert_eq!(clicks.borrow().as_slice(), [1, 2]);
    assert_eq!(doubles.get(), 1);
}

#[test]
fn a_synthesized_click_carries_the_pointer_kind_of_its_sequence() {
    let kinds = Rc::new(RefCell::new(Vec::new()));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let kinds = Rc::clone(&kinds);
        move || {
            let kinds = Rc::clone(&kinds);
            view! {
                <view
                    aria:label="target"
                    on:click={move |event: &mut ClickEvent| {
                        kinds.borrow_mut().push(event.pointer_type());
                    }}
                >"Target"</view>
            }
        }
    })
    .expect("mount");
    let node = labelled(&app, "target");
    let rect = Rect::new(0.0, 0.0, 100.0, 40.0);

    for (id, kind) in [
        (1, PointerType::Mouse),
        (2, PointerType::Touch),
        (3, PointerType::Pen),
    ] {
        down(&mut app, node, rect, kind, id);
        up(&mut app, node, rect, kind, id);
    }
    app.dispatch_intent(Intent::click(node))
        .expect("a click with no pointer sequence behind it");

    assert_eq!(
        kinds.borrow().as_slice(),
        [
            Some(PointerType::Mouse),
            Some(PointerType::Touch),
            Some(PointerType::Pen),
            None,
        ]
    );
}

#[test]
fn consuming_pointer_down_suppresses_click_synthesis() {
    let clicks = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let clicks = Rc::clone(&clicks);
        move || {
            let clicks = Rc::clone(&clicks);
            view! {
                <view
                    aria:label="target"
                    on:pointerdown={move |event: &mut PointerEvent| {
                        event.prevent_default();
                    }}
                    on:click={move |_event: &mut ClickEvent| {
                        clicks.set(clicks.get() + 1);
                    }}
                >"Target"</view>
            }
        }
    })
    .expect("mount");
    let node = labelled(&app, "target");
    let rect = Rect::new(0.0, 0.0, 100.0, 40.0);
    down(&mut app, node, rect, PointerType::Mouse, 1);
    up(&mut app, node, rect, PointerType::Mouse, 1);
    assert_eq!(clicks.get(), 0);
}

#[test]
fn disabled_subtrees_receive_no_pointer_events_and_release_hover() {
    let downs = Rc::new(Cell::new(0));
    let enters = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let downs = Rc::clone(&downs);
        let enters = Rc::clone(&enters);
        move || {
            let downs = Rc::clone(&downs);
            let enters = Rc::clone(&enters);
            view! {
                <view
                    aria:label="row"
                    on:pointerdown={move |_event: &mut PointerEvent| {
                        downs.set(downs.get() + 1);
                    }}
                    on:pointerenter={move |_event: &mut PointerEvent| {
                        enters.set(enters.get() + 1);
                    }}
                >
                    <button aria:label="off" disabled={once(true)}>"Off"</button>
                </view>
            }
        }
    })
    .expect("mount");
    let off = labelled(&app, "off");
    let rect = Rect::new(0.0, 0.0, 80.0, 30.0);
    down(&mut app, off, rect, PointerType::Mouse, 1);
    up(&mut app, off, rect, PointerType::Mouse, 1);
    assert_eq!(downs.get(), 0, "disabled deepest target suppresses down");
    assert_eq!(enters.get(), 0, "disabled subtree never becomes hover");
}

#[test]
fn explicit_release_clears_capture_for_the_window() {
    let moves = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let moves = Rc::clone(&moves);
        move |catalog| {
            let moves = Rc::clone(&moves);
            catalog.window(
                WindowSpec::new("main").primary().sized(320, 240),
                move |_| {
                    let moves = Rc::clone(&moves);
                    let target = element_ref();
                    let down_capture = target;
                    view! {
                        <view
                            aria:label="surface"
                            on:pointerdown={move |_event: &mut PointerEvent| {
                                let _ = down_capture.capture_pointer();
                            }}
                            on:pointermove={move |_event: &mut PointerEvent| {
                                moves.set(moves.get() + 1);
                            }}
                        >"Surface"</view>
                    }
                },
            )?;
            Ok(())
        }
    })
    .expect("declare");
    let window = app.show("main").expect("show");
    let snapshot = app.presentation_of(window).expect("snapshot");
    let node = snapshot.find_label("surface").expect("surface").id();
    let rect = Rect::new(0.0, 0.0, 100.0, 100.0);
    let target = WindowTarget::new(window.runtime_id(), window.activation_id());

    app.dispatch_pointer(
        PointerInput::new(
            PointerEventKind::Down,
            4,
            PointerType::Mouse,
            Point::new(5.0, 5.0),
        )
        .with_button(Some(MouseButton::Primary))
        .with_buttons(PointerButtons::new(true, false, false))
        .with_hit_path(Some(HitPath::new(vec![level(node, rect)])))
        .with_window(target),
    )
    .expect("down");
    app.release_pointer_capture_of(window)
        .expect("release capture");
    app.dispatch_pointer(
        PointerInput::new(
            PointerEventKind::Move,
            4,
            PointerType::Mouse,
            Point::new(5.0, 5.0),
        )
        .with_hit_path(Some(HitPath::new(vec![])))
        .with_window(target),
    )
    .expect("move");
    assert_eq!(moves.get(), 0, "release ends the capture route");
}

#[test]
fn hiding_the_window_releases_capture_and_hover() {
    let moves = Rc::new(Cell::new(0));
    let enters = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let moves = Rc::clone(&moves);
        let enters = Rc::clone(&enters);
        move |catalog| {
            let moves = Rc::clone(&moves);
            let enters = Rc::clone(&enters);
            catalog.window(
                WindowSpec::new("main").primary().sized(320, 240),
                move |_| {
                    let moves = Rc::clone(&moves);
                    let enters = Rc::clone(&enters);
                    let target = element_ref();
                    let down_capture = target;
                    view! {
                        <view
                            aria:label="surface"
                            on:pointerdown={move |_event: &mut PointerEvent| {
                                let _ = down_capture.capture_pointer();
                            }}
                            on:pointermove={move |_event: &mut PointerEvent| {
                                moves.set(moves.get() + 1);
                            }}
                            on:pointerenter={move |_event: &mut PointerEvent| {
                                enters.set(enters.get() + 1);
                            }}
                        >"Surface"</view>
                    }
                },
            )?;
            Ok(())
        }
    })
    .expect("declare");
    let window = app.show("main").expect("show");
    let snapshot = app.presentation_of(window).expect("snapshot");
    let node = snapshot.find_label("surface").expect("surface").id();
    let rect = Rect::new(0.0, 0.0, 100.0, 100.0);
    let target = WindowTarget::new(window.runtime_id(), window.activation_id());

    app.dispatch_pointer(
        PointerInput::new(
            PointerEventKind::Down,
            1,
            PointerType::Mouse,
            Point::new(5.0, 5.0),
        )
        .with_button(Some(MouseButton::Primary))
        .with_buttons(PointerButtons::new(true, false, false))
        .with_hit_path(Some(HitPath::new(vec![level(node, rect)])))
        .with_window(target),
    )
    .expect("down");
    let enters_before = enters.get();
    assert_eq!(
        enters_before, 1,
        "the press established hover on the surface"
    );
    app.hide(window).expect("hide");
    app.show("main").expect("show again");

    // 重新显示后捕获已经释放：没有进入事件（hover 已清空），移动只按普通
    // 命中路径派发；这里指针在窗口外，因此两边都不运行。
    let new_window = app.show("main").expect("show");
    let target = WindowTarget::new(new_window.runtime_id(), new_window.activation_id());
    app.dispatch_pointer(
        PointerInput::new(
            PointerEventKind::Move,
            1,
            PointerType::Mouse,
            Point::new(500.0, 500.0),
        )
        .with_hit_path(Some(HitPath::new(vec![])))
        .with_window(target),
    )
    .expect("move");
    assert_eq!(
        moves.get(),
        0,
        "the captured target no longer receives moves"
    );
    assert_eq!(
        enters.get(),
        enters_before,
        "hiding cleared the hover path and the empty move adds no enter"
    );
}

#[test]
fn foreign_pointer_move_preserves_capture_hover_and_foreign_cancel_preserves_pan_gesture() {
    let leaves_a = Rc::new(Cell::new(0usize));
    let enters_b = Rc::new(Cell::new(0usize));
    let pan_cancels = Rc::new(Cell::new(0usize));
    let pan_moves = Rc::new(Cell::new(0usize));
    let mut app = Runtime::with_clock(FakeClock::new());
    let lost_cap = Rc::new(Cell::new(0usize));
    let lost_cap_h = Rc::clone(&lost_cap);
    app.mount({
        let leaves_a = Rc::clone(&leaves_a);
        let enters_b = Rc::clone(&enters_b);
        let pan_cancels = Rc::clone(&pan_cancels);
        let pan_moves = Rc::clone(&pan_moves);
        move || {
            let leaves_a = Rc::clone(&leaves_a);
            let enters_b = Rc::clone(&enters_b);
            let pan_cancels = Rc::clone(&pan_cancels);
            let pan_moves = Rc::clone(&pan_moves);
            let lost_cap_h = Rc::clone(&lost_cap_h);
            let target_a = element_ref();
            let down_cap = target_a;
            let up_rel = target_a;
            view! {
                <view>
                    <view
                        ref={target_a}
                        aria:label="box-a"
                        on:pointerdown={move |_event: &mut PointerEvent| {
                            let _ = down_cap.capture_pointer();
                        }}
                        on:pointerup={move |_event: &mut PointerEvent| {
                            let _ = up_rel.release_pointer();
                        }}
                        on:lostpointercapture={move |_event: &mut PointerEvent| {
                            lost_cap_h.set(lost_cap_h.get() + 1);
                        }}
                        on:pointerleave={move |_event: &mut PointerEvent| {
                            leaves_a.set(leaves_a.get() + 1);
                        }}
                        on:panmove={move |_event: &mut GestureEvent| {
                            pan_moves.set(pan_moves.get() + 1);
                        }}
                        on:pancancel={move |_event: &mut GestureEvent| {
                            pan_cancels.set(pan_cancels.get() + 1);
                        }}
                    >"A"</view>
                    <view
                        aria:label="box-b"
                        on:pointerenter={move |_event: &mut PointerEvent| {
                            enters_b.set(enters_b.get() + 1);
                        }}
                    >"B"</view>
                </view>
            }
        }
    })
    .expect("mount");
    let a = labelled(&app, "box-a");
    let b = labelled(&app, "box-b");
    let rect_a = Rect::new(0.0, 0.0, 100.0, 60.0);
    let rect_b = Rect::new(0.0, 80.0, 100.0, 60.0);

    // 指针 1 按下 box-a 并捕获，同时拖过阈值激活 pan 手势。
    down(&mut app, a, rect_a, PointerType::Mouse, 1);
    app.dispatch_pointer(
        PointerInput::new(
            PointerEventKind::Move,
            1,
            PointerType::Mouse,
            Point::new(40.0, 20.0),
        )
        .with_buttons(PointerButtons::new(true, false, false))
        .with_hit_path(Some(HitPath::new(vec![level(a, rect_a)]))),
    )
    .expect("pan start");

    // 异指针 2（无论 primary=true/false）在 box-a 按下/抬起：不得覆盖或释放指针 1 的捕获。
    for primary in [false, true] {
        app.dispatch_pointer(
            PointerInput::new(
                PointerEventKind::Down,
                2,
                PointerType::Touch,
                Point::new(10.0, 10.0),
            )
            .with_primary(primary)
            .with_hit_path(Some(HitPath::new(vec![level(a, rect_a)]))),
        )
        .expect("foreign down on cap");
        app.dispatch_pointer(
            PointerInput::new(
                PointerEventKind::Up,
                2,
                PointerType::Touch,
                Point::new(10.0, 10.0),
            )
            .with_primary(primary)
            .with_hit_path(Some(HitPath::new(vec![level(a, rect_a)]))),
        )
        .expect("foreign up on cap");
    }
    assert_eq!(
        lost_cap.get(),
        0,
        "foreign pointer down/up must not steal or release capture"
    );

    // 异指针 2（哪怕 primary=true）移动到 box-b：捕获期间不得触发 box-a leave 或 box-b enter。
    app.dispatch_pointer(
        PointerInput::new(
            PointerEventKind::Move,
            2,
            PointerType::Touch,
            Point::new(20.0, 100.0),
        )
        .with_primary(true)
        .with_hit_path(Some(HitPath::new(vec![level(b, rect_b)]))),
    )
    .expect("foreign move");
    assert_eq!(
        leaves_a.get(),
        0,
        "foreign move must not fire leave during tree capture"
    );
    assert_eq!(
        enters_b.get(),
        0,
        "foreign move must not fire enter during tree capture"
    );

    // 异指针 2 取消不得打断指针 1 正在进行的 pan 会话。
    app.dispatch_pointer(
        PointerInput::new(
            PointerEventKind::Cancel,
            2,
            PointerType::Touch,
            Point::new(20.0, 100.0),
        )
        .with_primary(false)
        .with_hit_path(Some(HitPath::new(vec![level(b, rect_b)]))),
    )
    .expect("foreign cancel");
    assert_eq!(
        pan_cancels.get(),
        0,
        "foreign pointer cancel must not emit PanCancel"
    );

    app.dispatch_pointer(
        PointerInput::new(
            PointerEventKind::Move,
            1,
            PointerType::Mouse,
            Point::new(60.0, 20.0),
        )
        .with_buttons(PointerButtons::new(true, false, false))
        .with_hit_path(Some(HitPath::new(vec![level(a, rect_a)]))),
    )
    .expect("pan continues");
    assert!(
        pan_moves.get() >= 1,
        "pointer 1 pan gesture must continue after foreign cancel"
    );
}

#[test]
fn pointer_down_replaces_capture_by_pointer_id_for_secondary_blank_and_foreign_sequences() {
    let lost_a = Rc::new(Cell::new(0usize));
    let lost_b = Rc::new(Cell::new(0usize));
    let moves_a = Rc::new(Cell::new(0usize));
    let moves_b = Rc::new(Cell::new(0usize));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let lost_a = Rc::clone(&lost_a);
        let lost_b = Rc::clone(&lost_b);
        let moves_a = Rc::clone(&moves_a);
        let moves_b = Rc::clone(&moves_b);
        move || {
            let lost_a = Rc::clone(&lost_a);
            let lost_b = Rc::clone(&lost_b);
            let moves_a = Rc::clone(&moves_a);
            let moves_b = Rc::clone(&moves_b);
            let ref_a = element_ref();
            let ref_b = element_ref();
            let cap_a = ref_a;
            let cap_b = ref_b;
            view! {
                <view>
                    <view
                        ref={ref_a}
                        aria:label="box-a"
                        on:pointerdown={move |event: &mut PointerEvent| {
                            if event.button() == Some(MouseButton::Secondary)
                                || event.pointer_id() == 3
                            {
                                let _ = cap_a.capture_pointer();
                            }
                        }}
                        on:pointermove={move |_event: &mut PointerEvent| {
                            moves_a.set(moves_a.get() + 1);
                        }}
                        on:lostpointercapture={move |_event: &mut PointerEvent| {
                            lost_a.set(lost_a.get() + 1);
                        }}
                    >"A"</view>
                    <view
                        ref={ref_b}
                        aria:label="box-b"
                        on:pointerdown={move |event: &mut PointerEvent| {
                            if event.pointer_id() == 2 {
                                let _ = cap_b.capture_pointer();
                            }
                        }}
                        on:pointermove={move |_event: &mut PointerEvent| {
                            moves_b.set(moves_b.get() + 1);
                        }}
                        on:lostpointercapture={move |_event: &mut PointerEvent| {
                            lost_b.set(lost_b.get() + 1);
                        }}
                    >"B"</view>
                </view>
            }
        }
    })
    .expect("mount");
    let a = labelled(&app, "box-a");
    let b = labelled(&app, "box-b");
    let rect_a = Rect::new(0.0, 0.0, 100.0, 60.0);
    let rect_b = Rect::new(0.0, 80.0, 100.0, 60.0);

    // 1. 次键按下在 box-a 建立捕获（无 PointerSequence），同指针主键再按下 box-b 必须释放旧捕获并正常路由到 box-b。
    app.dispatch_pointer(
        PointerInput::new(
            PointerEventKind::Down,
            1,
            PointerType::Mouse,
            Point::new(10.0, 10.0),
        )
        .with_button(Some(MouseButton::Secondary))
        .with_buttons(PointerButtons::new(false, true, false))
        .with_hit_path(Some(HitPath::new(vec![level(a, rect_a)]))),
    )
    .expect("secondary down on a");
    down(&mut app, b, rect_b, PointerType::Mouse, 1);
    assert_eq!(
        lost_a.get(),
        1,
        "same-pointer primary down must fire lostpointercapture on prior secondary capture"
    );
    app.dispatch_pointer(
        PointerInput::new(
            PointerEventKind::Move,
            1,
            PointerType::Mouse,
            Point::new(15.0, 90.0),
        )
        .with_buttons(PointerButtons::new(true, false, false))
        .with_hit_path(Some(HitPath::new(vec![level(b, rect_b)]))),
    )
    .expect("move on b");
    assert_eq!(
        moves_a.get(),
        0,
        "stale secondary capture must not hijack moves"
    );
    assert_eq!(moves_b.get(), 1, "move must route to box-b");
    up(&mut app, b, rect_b, PointerType::Mouse, 1);

    // 2. 指针 1 已有 sequence（无捕获），指针 2 在 box-b 建立捕获；指针 1 再次按下 box-a 不得逐出指针 2 的捕获。
    down(&mut app, a, rect_a, PointerType::Mouse, 1);
    down(&mut app, b, rect_b, PointerType::Touch, 2);
    down(&mut app, a, rect_a, PointerType::Mouse, 1);
    assert_eq!(
        lost_b.get(),
        0,
        "same-sequence down by pointer 1 must never evict pointer 2's capture"
    );
    up(&mut app, b, rect_b, PointerType::Touch, 2);
    assert_eq!(lost_b.get(), 1, "pointer 2's own up releases its capture");
    up(&mut app, a, rect_a, PointerType::Mouse, 1);

    // 3. 指针 3 在 box-a 建立捕获后，同指针按下空白区域（hit_path 为空）必须释放旧捕获并派发 lostpointercapture。
    down(&mut app, a, rect_a, PointerType::Mouse, 3);
    app.dispatch_pointer(
        PointerInput::new(
            PointerEventKind::Down,
            3,
            PointerType::Mouse,
            Point::new(200.0, 200.0),
        )
        .with_button(Some(MouseButton::Primary))
        .with_buttons(PointerButtons::new(true, false, false))
        .with_hit_path(Some(HitPath::new(vec![]))),
    )
    .expect("blank down by pointer 3");
    assert_eq!(
        lost_a.get(),
        2,
        "same-pointer blank-space down must clear stale capture and fire lostpointercapture"
    );
}
