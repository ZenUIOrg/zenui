//! S04 公共测试宿主回归：旋转/缩放后的交互组件（Slider、ResizableSplit、DragReorder）
//! 与 `user-select: none | all | text` 选择约束。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;

use zenui::prelude::*;
use zenui::style::px;
use zenui::ui::{
    DragReorder, DragReorderOptions, ReorderItem, ResizableSplit, Slider, SliderOptions,
    SplitOptions,
};
use zenui_test::TestApp;

fn test_app_with(
    factory: impl Fn(WindowCtx) -> MountResult<MountPlan> + 'static,
) -> (TestApp, WindowCtx) {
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
fn s04_rotated_slider_drag_maps_local_track_coordinates() {
    let recorded = Rc::new(RefCell::new(Vec::<f64>::new()));
    let sink = Rc::clone(&recorded);
    let (mut app, window) = test_app_with(move |_| {
        let sink = Rc::clone(&sink);
        view! {
            <view style="position: relative; width: 400px; height: 400px">
                <view style="position: absolute; left: 100px; top: 180px; width: 200px; height: 40px; transform: rotate(90deg)">
                    <Slider
                        label="RotatedVolume"
                        value={0.0}
                        min={0.0}
                        max={100.0}
                        step={1.0}
                        on_change={move |value: f64, _| sink.borrow_mut().push(value)}
                        on_change_end={|_value: f64, _| {}}
                        options={SliderOptions::default()}
                    />
                </view>
            </view>
        }
    });
    let mut win = app.window(window).expect("window");
    let track_id = {
        let snap = win.snapshot().expect("snap");
        let thumb_id = snap.find_label("RotatedVolume").expect("thumb").id();
        let scene = win.scene().expect("scene");
        scene
            .node(thumb_id)
            .expect("thumb el")
            .parent()
            .expect("track")
    };
    let (start_pt, mid_pt, end_pt) = {
        let scene = win.scene().expect("scene");
        let track = scene.node(track_id).expect("track el");
        let (w, h) = track.local_size();
        (
            track.local_to_scene(zenui_render::Point::new(w * 0.25, h * 0.5)),
            track.local_to_scene(zenui_render::Point::new(w * 0.5, h * 0.5)),
            track.local_to_scene(zenui_render::Point::new(w * 0.75, h * 0.5)),
        )
    };
    // 验证确实是旋转 90°（沿屏幕 Y 轴而非 X 轴推进）。
    assert!(
        (end_pt.y - start_pt.y).abs() >= 79.0 && (end_pt.x - start_pt.x).abs() < 2.0,
        "rotated slider track must span vertically in scene coordinates: {start_pt:?} -> {end_pt:?}"
    );
    win.pointer_down(start_pt.x, start_pt.y).expect("down");
    win.pointer_move(mid_pt.x, mid_pt.y).expect("move mid");
    win.pointer_move(end_pt.x, end_pt.y).expect("move end");
    win.pointer_up(end_pt.x, end_pt.y).expect("up");

    let values = recorded.borrow();
    assert!(
        values.len() >= 3,
        "rotated slider drag must record value updates: {values:?}"
    );
    assert!(
        (values[0] - 25.0).abs() <= 2.0
            && (values[values.len() - 2] - 50.0).abs() <= 2.0
            && (*values.last().unwrap() - 75.0).abs() <= 2.0,
        "rotated slider values must track local 25% -> 50% -> 75%: {values:?}"
    );
}

#[test]
fn s04_rotated_resizable_split_and_drag_reorder_map_local_deltas() {
    let split_ratio = Rc::new(RefCell::new(0.5_f32));
    let split_sink = Rc::clone(&split_ratio);
    let reorder_out = Rc::new(RefCell::new(vec![
        "a".to_owned(),
        "b".to_owned(),
        "c".to_owned(),
    ]));
    let reorder_sink = Rc::clone(&reorder_out);

    let (mut app, window) = test_app_with(move |_| {
        let split_sink = Rc::clone(&split_sink);
        let reorder_sink = Rc::clone(&reorder_sink);
        let ratio = signal(0.5_f32);
        let order = signal(vec!["a".to_owned(), "b".to_owned(), "c".to_owned()]);
        let selected = signal(None::<String>);
        view! {
            <view style="position: relative; width: 600px; height: 500px">
                <view style="position: absolute; left: 40px; top: 100px; width: 200px; height: 100px; transform: rotate(90deg)">
                    <ResizableSplit
                        label="RotSplit"
                        ratio={ratio}
                        start={|| view! { <view style="width: 100%; height: 100%" /> }}
                        end={|| view! { <view style="width: 100%; height: 100%" /> }}
                        on_change={move |next: f32| {
                            ratio.set(next);
                            *split_sink.borrow_mut() = next;
                        }}
                        on_change_end={|_next: f32| {}}
                        options={SplitOptions::new().height(px(100.0))}
                    />
                </view>
                <view style="position: absolute; left: 320px; top: 120px; width: 160px; height: 180px; transform: rotate(90deg)">
                    <DragReorder
                        items={vec![
                            ReorderItem::new("a", "Alpha"),
                            ReorderItem::new("b", "Beta"),
                            ReorderItem::new("c", "Gamma"),
                        ]}
                        order={order}
                        selected={selected}
                        label="RotList"
                        on_reorder={move |next: Vec<String>, _| {
                            order.set(next.clone());
                            *reorder_sink.borrow_mut() = next;
                        }}
                        on_select={move |key: Option<String>, _| selected.set(key)}
                        options={DragReorderOptions::new().row_height(40.0).handle(false)}
                    />
                </view>
            </view>
        }
    });
    let mut win = app.window(window).expect("window");

    // 1. 旋转 90° 的水平分栏：沿屏幕 +Y 拖动 40px（对应本地 +X 40px / 200px = +0.20）。
    let (sep_start, sep_end) = {
        let snap = win.snapshot().expect("snap");
        let sep_id = snap.find_label("RotSplit").expect("separator").id();
        let scene = win.scene().expect("scene");
        let sep = scene.node(sep_id).expect("sep el");
        let (w, h) = sep.local_size();
        let p0 = sep.local_to_scene(zenui_render::Point::new(w * 0.5, h * 0.5));
        // 顺时针旋转 90° 后本地 +X 沿屏幕 +Y。
        let p1 = zenui_render::Point::new(p0.x, p0.y + 40.0);
        (p0, p1)
    };
    win.pointer_down(sep_start.x, sep_start.y)
        .expect("split down");
    win.pointer_move(sep_start.x, sep_start.y + 10.0)
        .expect("split move 1");
    win.pointer_move(sep_end.x, sep_end.y)
        .expect("split move 2");
    win.pointer_up(sep_end.x, sep_end.y).expect("split up");
    assert!(
        (*split_ratio.borrow() - 0.70).abs() <= 0.06,
        "rotated split ratio must advance from 0.50 to ~0.70, got {}",
        *split_ratio.borrow()
    );

    // 2. 旋转 90° 的垂直重排列表：顺时针旋转 90° 后本地 +Y 沿屏幕 -X。
    // 将第一行 "Alpha" 沿屏幕 -X 拖动 80px（2 行高度）重排到末尾。
    let (row_start, row_end) = {
        let snap = win.snapshot().expect("snap");
        let row_id = snap.find_label("Alpha").expect("Alpha row").id();
        let scene = win.scene().expect("scene");
        let row = scene.node(row_id).expect("row el");
        let (w, h) = row.local_size();
        let p0 = row.local_to_scene(zenui_render::Point::new(w * 0.5, h * 0.5));
        let p1 = zenui_render::Point::new(p0.x - 80.0, p0.y);
        (p0, p1)
    };
    win.pointer_down(row_start.x, row_start.y)
        .expect("row down");
    win.pointer_move(row_start.x - 16.0, row_start.y)
        .expect("row move 1");
    win.pointer_move(row_end.x, row_end.y).expect("row move 2");
    win.pointer_up(row_end.x, row_end.y).expect("row up");
    assert_eq!(
        *reorder_out.borrow(),
        vec!["b".to_owned(), "c".to_owned(), "a".to_owned()],
        "rotated DragReorder must move Alpha to the end along rotated local Y axis"
    );
}

#[test]
fn s04_user_select_none_all_and_text_override_in_test_host() {
    let (mut app, window) = test_app_with(|_| {
        view! {
            <view style="display: flex; flex-direction: column; gap: 8px; padding: 8px; width: 320px">
                <text-input
                    aria:label="NoSelect"
                    value="hello world"
                    style="width: 240px; height: 32px; user-select: none"
                />
                <text-input
                    aria:label="AllSelect"
                    value="select me"
                    style="width: 240px; height: 32px; user-select: all"
                />
                <view style="user-select: none">
                    <text-input
                        aria:label="TextOverride"
                        value="override"
                        style="width: 240px; height: 32px; user-select: text"
                    />
                </view>
            </view>
        }
    });
    let mut win = app.window(window).expect("window");

    // 1. `user-select: none`：`Shift+ArrowRight` 与 `Shift+Click` 不产生选区，仍允许移动光标。
    let (nx, ny) = {
        let snap = win.snapshot().expect("snap");
        let id = snap.find_label("NoSelect").unwrap().id();
        let rect = win
            .scene()
            .expect("scene")
            .node(id)
            .unwrap()
            .visual_bounds();
        (rect.x + 12.0, rect.y + rect.height / 2.0)
    };
    win.click_at(nx, ny).expect("click NoSelect");
    win.key(Key::Home, Modifiers::default()).expect("home");
    win.key(Key::ArrowRight, Modifiers::new(true, false, false, false))
        .expect("shift right");
    win.click_at_with(nx + 60.0, ny, Modifiers::new(true, false, false, false))
        .expect("shift click");
    let no_sel_snap = win.snapshot().expect("snap");
    let no_sel_edit = no_sel_snap
        .find_label("NoSelect")
        .unwrap()
        .edit()
        .expect("edit");
    assert!(
        no_sel_edit.selection().is_none_or(|(a, b)| a == b),
        "user-select: none blocks Shift+Arrow and Shift+Click selection: {:?}",
        no_sel_edit.selection()
    );

    // 2. `user-select: all`：单击与连续双击文本输入均保持全选 `(0, 9)`，不会收缩为单词选区。
    let (ax, ay) = {
        let snap = win.snapshot().expect("snap");
        let id = snap.find_label("AllSelect").unwrap().id();
        let rect = win
            .scene()
            .expect("scene")
            .node(id)
            .unwrap()
            .visual_bounds();
        (rect.x + 20.0, rect.y + rect.height / 2.0)
    };
    win.click_at(ax, ay).expect("click AllSelect");
    let all_sel_snap = win.snapshot().expect("snap");
    let all_sel_edit = all_sel_snap
        .find_label("AllSelect")
        .unwrap()
        .edit()
        .expect("edit");
    assert_eq!(
        all_sel_edit.selection(),
        Some((0, 9)),
        "user-select: all selects full value on single primary click"
    );
    win.click_at(ax, ay).expect("double click AllSelect");
    let dbl_sel_snap = win.snapshot().expect("snap");
    let dbl_sel_edit = dbl_sel_snap
        .find_label("AllSelect")
        .unwrap()
        .edit()
        .expect("edit");
    assert_eq!(
        dbl_sel_edit.selection(),
        Some((0, 9)),
        "rapid second click on user-select: all must keep full selection"
    );

    // 3. 祖先 `user-select: none` 被后代 `user-select: text` 覆写后恢复正常 Shift+Arrow 选择。
    win.focus("TextOverride").expect("focus TextOverride");
    win.key(Key::Home, Modifiers::default()).expect("home");
    win.key(Key::ArrowRight, Modifiers::new(true, false, false, false))
        .expect("shift right");
    let ov_snap = win.snapshot().expect("snap");
    let ov_edit = ov_snap
        .find_label("TextOverride")
        .unwrap()
        .edit()
        .expect("edit");
    assert_eq!(
        ov_edit.selection(),
        Some((0, 1)),
        "user-select: text overrides inherited user-select: none"
    );
}
