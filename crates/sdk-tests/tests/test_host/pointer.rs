//! 统一指针、捕获、hover 与滚轮在公共测试宿主上的覆盖。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui::prelude::*;
use zenui::{WindowSpec, view};
use zenui_test::{TestApp, TestWindow};

fn center(win: &mut TestWindow<'_>, label: &str) -> (f32, f32) {
    let id = win
        .snapshot()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("labelled element `{label}`"))
        .id();
    let scene = win.scene().expect("scene");
    let rect = scene.node(id).expect("scene element").rect();
    (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

#[test]
fn mouse_pen_and_touch_share_pointer_events_and_click_synthesis() {
    let seen: Rc<RefCell<Vec<(PointerType, u32)>>> = Rc::new(RefCell::new(Vec::new()));
    let clicks = Rc::new(Cell::new(0));
    let mut app = TestApp::new();
    let record = Rc::clone(&seen);
    let click_count = Rc::clone(&clicks);
    app.declare_windows(move |catalog| {
        let record = Rc::clone(&record);
        let click_count = Rc::clone(&click_count);
        catalog.window(
            WindowSpec::new("main").primary().sized(320, 240),
            move |_| {
                let record = Rc::clone(&record);
                let click_count = Rc::clone(&click_count);
                view! {
                    <view
                        aria:label="target"
                        style:height={once(px(80.0))}
                        on:pointerdown={move |event: &mut PointerEvent| {
                            record.borrow_mut().push((event.pointer_type(), event.pointer_id()));
                        }}
                        on:click={move |_event: &mut ClickEvent| {
                            click_count.set(click_count.get() + 1);
                        }}
                    >"Target"</view>
                }
            },
        )?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    let (x, y) = center(&mut win, "target");

    win.pointer_down_as(PointerType::Mouse, 1, x, y)
        .expect("mouse down");
    win.pointer_up_as(PointerType::Mouse, 1, x, y)
        .expect("mouse up");
    win.pointer_down_as(PointerType::Pen, 5, x, y)
        .expect("pen down");
    win.pointer_up_as(PointerType::Pen, 5, x, y)
        .expect("pen up");
    win.pointer_down_as(PointerType::Touch, 9, x, y)
        .expect("touch down");
    win.pointer_up_as(PointerType::Touch, 9, x, y)
        .expect("touch up");

    assert_eq!(
        seen.borrow().as_slice(),
        [
            (PointerType::Mouse, 1),
            (PointerType::Pen, 5),
            (PointerType::Touch, 9)
        ]
    );
    assert_eq!(clicks.get(), 3, "primary contact synthesizes a click");
}

#[test]
fn capture_keeps_moves_on_the_captured_element() {
    let captured_moves = Rc::new(Cell::new(0));
    let other_moves = Rc::new(Cell::new(0));
    let mut app = TestApp::new();
    let captured = Rc::clone(&captured_moves);
    let other = Rc::clone(&other_moves);
    app.declare_windows(move |catalog| {
        let captured = Rc::clone(&captured);
        let other = Rc::clone(&other);
        catalog.window(
            WindowSpec::new("main").primary().sized(320, 240),
            move |_| {
                let captured = Rc::clone(&captured);
                let other = Rc::clone(&other);
                let target = element_ref();
                let down_capture = target;
                view! {
                    <view>
                        <view
                            ref={target}
                            aria:label="capture-row"
                            style:height={once(px(60.0))}
                            on:pointerdown={move |_event: &mut PointerEvent| {
                                let _ = down_capture.capture_pointer();
                            }}
                            on:pointermove={move |_event: &mut PointerEvent| {
                                captured.set(captured.get() + 1);
                            }}
                        >"Row"</view>
                        <view
                            aria:label="elsewhere"
                            style:height={once(px(60.0))}
                            on:pointermove={move |_event: &mut PointerEvent| {
                                other.set(other.get() + 1);
                            }}
                        >"Elsewhere"</view>
                    </view>
                }
            },
        )?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    let (row_x, row_y) = center(&mut win, "capture-row");
    let (other_x, other_y) = center(&mut win, "elsewhere");

    win.pointer_down(row_x, row_y).expect("down");
    win.pointer_move(other_x, other_y).expect("move");
    assert_eq!(captured_moves.get(), 1);
    assert_eq!(other_moves.get(), 0);
    win.pointer_up(other_x, other_y).expect("up");
    win.pointer_move(other_x, other_y).expect("move after up");
    assert_eq!(captured_moves.get(), 1, "capture is released after up");
    assert_eq!(other_moves.get(), 1);
}

#[test]
fn hover_enter_leave_and_wheel_route_through_the_hit_path() {
    let log: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let mut app = TestApp::new();
    let first_log = Rc::clone(&log);
    let second_log = Rc::clone(&log);
    app.declare_windows(move |catalog| {
        let first = Rc::clone(&first_log);
        let second = Rc::clone(&second_log);
        catalog.window(
            WindowSpec::new("main").primary().sized(320, 240),
            move |_| {
                let enter = Rc::clone(&first);
                let leave = Rc::clone(&first);
                let wheel = Rc::clone(&second);
                view! {
                    <view>
                        <view
                            aria:label="row"
                            style:height={once(px(60.0))}
                            on:pointerenter={move |_event: &mut PointerEvent| {
                                enter.borrow_mut().push(String::from("enter"));
                            }}
                            on:pointerleave={move |_event: &mut PointerEvent| {
                                leave.borrow_mut().push(String::from("leave"));
                            }}
                            on:wheel={move |event: &mut WheelEvent| {
                                wheel.borrow_mut().push(format!("wheel:{}", event.delta().y()));
                                event.consume();
                            }}
                        >"Row"</view>
                        <view aria:label="blank" style:height={once(px(60.0))}>"Blank"</view>
                    </view>
                }
            },
        )?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    let (row_x, row_y) = center(&mut win, "row");
    let (blank_x, blank_y) = center(&mut win, "blank");

    win.pointer_move(row_x, row_y).expect("enter");
    win.wheel(row_x, row_y, 1.0).expect("wheel");
    win.pointer_move(blank_x, blank_y).expect("leave");
    assert_eq!(
        log.borrow().as_slice(),
        ["enter", "wheel:1", "leave"],
        "hover and wheel follow the committed hit path"
    );
}

#[test]
fn release_outside_the_pressed_target_does_not_click() {
    let clicks = Rc::new(Cell::new(0));
    let mut app = TestApp::new();
    let click_count = Rc::clone(&clicks);
    app.declare_windows(move |catalog| {
        let click_count = Rc::clone(&click_count);
        catalog.window(WindowSpec::new("main").primary().sized(320, 240), move |_| {
            let click_count = Rc::clone(&click_count);
            view! {
                <view>
                    <view
                        aria:label="target"
                        style:height={once(px(60.0))}
                        on:click={move |_event: &mut ClickEvent| {
                            click_count.set(click_count.get() + 1);
                        }}
                    >"Target"</view>
                    <view aria:label="elsewhere" style:height={once(px(60.0))}>"Elsewhere"</view>
                </view>
            }
        })?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    let (target_x, target_y) = center(&mut win, "target");
    let (other_x, other_y) = center(&mut win, "elsewhere");

    win.pointer_down(target_x, target_y).expect("down");
    win.pointer_up(other_x, other_y).expect("up");
    assert_eq!(clicks.get(), 0, "release moved off the pressed target");
}
