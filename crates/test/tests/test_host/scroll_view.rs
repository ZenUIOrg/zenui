//! `ScrollView` 的公共组件场景：逐轴容器、覆盖式滚动条、UIA Scroll、
//! 嵌套显露、RTL、宿主夹取与窗口化 `For` 视口。
//!
//! 滚轮、键盘翻页与滚动条拖动的宿主默认动作在 `zenui-windows` 的容器级
//! 测试里覆盖；本文件证明组件挂载出的就是同一类引擎滚动容器，并覆盖
//! 场景/辅助功能几何、B05 显露与宿主偏移夹取。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::style::Direction;
use zenui::ui::{ScrollView, ScrollViewAxes, ScrollViewOptions, ScrollViewScrollbar};
use zenui::{WindowSpec, view};
use zenui_render::{Point, ScrollAxis, ScrollOffset};
use zenui_test::{ControlType, TestApp};

fn vertical_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view>
            <ScrollView label="Scroller" options={ScrollViewOptions::default().max_height(px(120.0))}>
                <view
                    aria:label="Tall"
                    style:width={once(px(100.0))}
                    style:height={once(px(400.0))}
                />
            </ScrollView>
        </view>
    }
}

fn axes_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view>
            <ScrollView label="Vertical" options={ScrollViewOptions::default().max_height(px(100.0))}>
                <view aria:label="Tall" style:height={once(px(300.0))} />
            </ScrollView>
            <ScrollView
                label="Horizontal"
                options={ScrollViewOptions::default()
                    .axes(ScrollViewAxes::Horizontal)
                    .max_width(px(120.0))}
            >
                <view aria:label="Wide" style:width={once(px(400.0))} style:height={once(px(40.0))} />
            </ScrollView>
            <ScrollView
                label="Both"
                options={ScrollViewOptions::default()
                    .axes(ScrollViewAxes::Both)
                    .width(px(120.0))
                    .max_height(px(100.0))}
            >
                <view aria:label="Large" style:width={once(px(400.0))} style:height={once(px(300.0))} />
            </ScrollView>
        </view>
    }
}

fn bars_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view>
            <ScrollView
                label="Auto"
                options={ScrollViewOptions::default().max_height(px(100.0))}
            >
                <view style:height={once(px(300.0))} />
            </ScrollView>
            <ScrollView
                label="Thin"
                options={ScrollViewOptions::default()
                    .max_height(px(100.0))
                    .scrollbar(ScrollViewScrollbar::Thin)}
            >
                <view style:height={once(px(300.0))} />
            </ScrollView>
            <ScrollView
                label="Hidden"
                options={ScrollViewOptions::default()
                    .max_height(px(100.0))
                    .scrollbar(ScrollViewScrollbar::Hidden)}
            >
                <view style:height={once(px(300.0))} />
            </ScrollView>
        </view>
    }
}

fn nested_window(_: WindowCtx) -> MountResult<MountPlan> {
    let deep = element_ref();
    view! {
        <view>
            <ScrollView
                label="Outer"
                options={ScrollViewOptions::default().height(px(120.0)).width(px(240.0))}
            >
                <view style:height={once(px(300.0))} />
                <ScrollView
                    label="Inner"
                    options={ScrollViewOptions::default().height(px(80.0)).width(px(160.0))}
                >
                    <view style:height={once(px(160.0))} />
                    <button ref={deep} aria:label="Deep" on:click={move || {}}>"Deep"</button>
                    <view style:height={once(px(200.0))} />
                </ScrollView>
            </ScrollView>
            <button
                aria:label="Reveal"
                on:click={move || {
                    let _ = deep.scroll_into_view();
                }}
            >"Reveal"</button>
        </view>
    }
}

fn shrink_window(_: WindowCtx) -> MountResult<MountPlan> {
    let height = signal(px(400.0));
    view! {
        <view>
            <ScrollView label="Scroller" options={ScrollViewOptions::default().max_height(px(120.0))}>
                <view aria:label="Content" style:height={height} />
            </ScrollView>
            <button
                aria:label="Shrink"
                on:click={move || height.set(px(100.0))}
            >"Shrink"</button>
        </view>
    }
}

fn zero_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view>
            <ScrollView label="Scroller" options={ScrollViewOptions::default().height(px(0.0))}>
                <view style:height={once(px(200.0))} />
            </ScrollView>
        </view>
    }
}

fn command_window(_: WindowCtx) -> MountResult<MountPlan> {
    let scroller = element_ref();
    let plain = element_ref();
    view! {
        <view>
            <ScrollView
                label="Scroller"
                options={ScrollViewOptions::default()
                    .max_height(px(120.0))
                    .control(scroller)}
            >
                <view style:height={once(px(400.0))} />
            </ScrollView>
            <view ref={plain} aria:label="Plain" style:height={once(px(16.0))} />
            <button
                aria:label="To bottom"
                on:click={move || {
                    let _ = scroller.scroll_to(0, 10_000);
                }}
            >"To bottom"</button>
            <button
                aria:label="By up"
                on:click={move || {
                    let _ = scroller.scroll_by(0, -40);
                }}
            >"By up"</button>
            <button
                aria:label="To zero"
                on:click={move || {
                    let _ = scroller.scroll_to(0, 0);
                }}
            >"To zero"</button>
            <button
                aria:label="Bad target"
                on:click={move || {
                    let _ = plain.scroll_to(0, 50);
                }}
            >"Bad target"</button>
        </view>
    }
}

fn rows_window(_: WindowCtx) -> MountResult<MountPlan> {
    let store = Store::new();
    let rows = memo(move || store.rows(Filter::All));
    view! {
        <view>
            <ScrollView label="Rows" options={ScrollViewOptions::default().height(px(100.0))}>
                <view class="gap-0">
                    <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                        {move |row: RowView<TodoRow>| view! {
                            <view style:height={once(px(20.0))}>
                                <text>{once(format!("row {}", row.key().raw()))}</text>
                            </view>
                        }}
                    </For>
                </view>
            </ScrollView>
            <button
                aria:label="Seed"
                on:click={move || {
                    let mut transaction = Transaction::new();
                    for _ in 0..200 {
                        transaction = transaction.write(store.insert("row"));
                    }
                    let _ = transaction.finish();
                }}
            >"Seed"</button>
        </view>
    }
}

fn open<F>(factory: F) -> (TestApp, WindowCtx)
where
    F: Fn(WindowCtx) -> MountResult<MountPlan> + 'static,
{
    let mut app = TestApp::new();
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary().sized(320, 240), factory)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    (app, window)
}

fn id_of(win: &mut zenui_test::TestWindow<'_>, label: &str) -> NodeId {
    win.snapshot()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label:?}"))
        .id()
}

#[test]
fn a_vertical_scroll_view_is_a_scrollable_pane_with_one_overlay_bar() {
    let (mut app, window) = open(vertical_window);
    let mut win = app.window(window).expect("view");
    let scroller = id_of(&mut win, "Scroller");
    let tall = id_of(&mut win, "Tall");

    {
        let scene = win.scene().expect("scene");
        let container = scene
            .scroll_container(Some(scroller))
            .expect("the viewport is a scroll container");
        assert!(container.accepts_vertical());
        assert!(!container.accepts_horizontal());
        assert_eq!(container.max_offset(), ScrollOffset::new(0, 280));
        assert_eq!(container.offset(), ScrollOffset::ZERO);
        assert!(
            scene
                .node(scroller)
                .expect("viewport geometry")
                .rect()
                .height
                <= 120.0 + f32::EPSILON
        );
        assert_eq!(
            scene.node(tall).expect("content geometry").rect().height,
            400.0
        );

        let bars: Vec<_> = scene
            .scrollbars()
            .iter()
            .filter(|bar| bar.container() == Some(scroller))
            .collect();
        assert_eq!(bars.len(), 1, "one vertical overlay bar");
        assert_eq!(bars[0].axis(), ScrollAxis::Vertical);
        assert_eq!(bars[0].track().width, 8.0, "theme default thickness");
        assert!(
            bars[0].thumb().height < bars[0].track().height,
            "the thumb is shorter than the track"
        );
        assert_eq!(
            scene.scroll_chain_at(Point::new(40.0, 40.0)),
            vec![Some(scroller), None]
        );
    }

    let a11y = win.a11y().expect("accessibility tree");
    let node = a11y.find_name("Scroller").expect("the named viewport");
    assert_eq!(node.control_type(), ControlType::Pane);
    assert!(node.is_scroll_container(), "UIA ScrollPattern is exposed");
    let geometry = node.scroll_geometry().expect("scroll geometry");
    assert_eq!(geometry.max_offset(), 280);
    assert_eq!(geometry.offset(), 0);
    assert!(geometry.vertically_scrollable());
    assert!(!geometry.horizontally_scrollable());
    assert_eq!(geometry.vertical_scroll_percent(), Some(0.0));
}

#[test]
fn the_axis_option_selects_the_scrollable_axes_and_bars() {
    let (mut app, window) = open(axes_window);
    let mut win = app.window(window).expect("view");
    let vertical_id = id_of(&mut win, "Vertical");
    let horizontal_id = id_of(&mut win, "Horizontal");
    let both_id = id_of(&mut win, "Both");

    let scene = win.scene().expect("scene");
    let vertical = scene
        .scroll_container(Some(vertical_id))
        .expect("vertical container");
    assert!(vertical.accepts_vertical());
    assert!(!vertical.accepts_horizontal());
    assert_eq!(vertical.max_offset().x(), 0);
    assert!(vertical.max_offset().y() > 0);

    let horizontal = scene
        .scroll_container(Some(horizontal_id))
        .expect("horizontal container");
    assert!(horizontal.accepts_horizontal());
    assert!(!horizontal.accepts_vertical());
    assert!(horizontal.max_offset().x() > 0);
    assert_eq!(horizontal.max_offset().y(), 0);

    let both = scene
        .scroll_container(Some(both_id))
        .expect("two-axis container");
    assert!(both.accepts_horizontal());
    assert!(both.accepts_vertical());
    assert!(both.max_offset().x() > 0);
    assert!(both.max_offset().y() > 0);

    let axes = |container: NodeId| -> Vec<ScrollAxis> {
        scene
            .scrollbars()
            .iter()
            .filter(|bar| bar.container() == Some(container))
            .map(|bar| bar.axis())
            .collect()
    };
    assert_eq!(axes(horizontal_id), vec![ScrollAxis::Horizontal]);
    assert_eq!(axes(vertical_id), vec![ScrollAxis::Vertical]);
    assert_eq!(axes(both_id).len(), 2);
}

#[test]
fn scrollbar_variants_change_geometry_without_disabling_scrolling() {
    let (mut app, window) = open(bars_window);
    let mut win = app.window(window).expect("view");
    let auto = id_of(&mut win, "Auto");
    let thin = id_of(&mut win, "Thin");
    let hidden = id_of(&mut win, "Hidden");

    {
        let scene = win.scene().expect("scene");
        let thickness = |container: NodeId| -> Option<f32> {
            scene
                .scrollbars()
                .iter()
                .find(|bar| bar.container() == Some(container))
                .map(|bar| bar.track().width)
        };
        assert_eq!(thickness(auto), Some(8.0));
        assert_eq!(thickness(thin), Some(4.0));
        assert_eq!(thickness(hidden), None, "the bar is not drawn");
        let hidden_container = scene
            .scroll_container(Some(hidden))
            .expect("hidden bars keep the container");
        assert!(hidden_container.accepts_vertical());
        assert_eq!(hidden_container.max_offset().y(), 200);
    }

    win.scroll_container_to(hidden, ScrollOffset::new(0, 120))
        .expect("scroll a bar-less container");
    let scene = win.scene().expect("scene after scroll");
    assert_eq!(
        scene
            .scroll_container(Some(hidden))
            .expect("container")
            .offset()
            .y(),
        120
    );
    assert!(
        scene
            .scrollbars()
            .iter()
            .all(|bar| bar.container() != Some(hidden)),
        "hidden bars stay hidden after scrolling"
    );
}

#[test]
fn a_reference_reveals_a_target_across_nested_scroll_views() {
    let (mut app, window) = open(nested_window);
    let mut win = app.window(window).expect("view");
    let outer = id_of(&mut win, "Outer");
    let inner = id_of(&mut win, "Inner");
    let deep = id_of(&mut win, "Deep");

    win.click("Reveal").expect("reveal click");

    let scene = win.scene().expect("scene after reveal");
    let inner_container = scene
        .scroll_container(Some(inner))
        .expect("the inner ScrollView container");
    let outer_container = scene
        .scroll_container(Some(outer))
        .expect("the outer ScrollView container");
    assert!(
        inner_container.offset().y() > 0,
        "the inner ScrollView reveals the target"
    );
    assert!(
        outer_container.offset().y() > 0,
        "the outer ScrollView reveals the inner viewport"
    );
    assert_eq!(scene.scroll_offset(), 0, "the window root does not scroll");
    let rect = scene.node(deep).expect("deep geometry").rect();
    let padding = inner_container.padding_box();
    assert!(
        rect.y >= padding.y && rect.bottom() <= padding.bottom(),
        "the target is visible inside the inner viewport"
    );
    let chain = scene.scroll_chain_for_node(deep);
    assert!(
        chain.contains(&Some(inner)) && chain.contains(&Some(outer)),
        "the target's chain includes both viewports: {chain:?}"
    );
    let stable = (inner_container.offset(), outer_container.offset());

    win.click("Reveal")
        .expect("reveal an already visible target");
    let scene = win.scene().expect("scene after the repeated reveal");
    assert_eq!(
        (
            scene.scroll_container(Some(inner)).expect("inner").offset(),
            scene.scroll_container(Some(outer)).expect("outer").offset(),
        ),
        stable,
        "revealing an already visible target does not move the viewports"
    );
}

#[test]
fn a_vertical_scroll_view_mirrors_its_bar_in_rtl() {
    let (mut app, window) = open(vertical_window);
    app.host_mut().set_direction(Direction::Rtl);
    let mut win = app.window(window).expect("view");
    let scroller = id_of(&mut win, "Scroller");

    {
        let scene = win.scene().expect("scene");
        let container = scene
            .scroll_container(Some(scroller))
            .expect("the viewport is a scroll container");
        assert!(container.accepts_vertical());
        assert_eq!(container.max_offset().y(), 280);
        let bar = scene
            .scrollbars()
            .iter()
            .find(|bar| bar.container() == Some(scroller))
            .expect("vertical bar");
        assert_eq!(bar.axis(), ScrollAxis::Vertical);
        assert_eq!(
            bar.track().x,
            4.0,
            "the RTL vertical track sits on the inline-end (left) edge"
        );
    }

    win.scroll_container_to(scroller, ScrollOffset::new(0, 120))
        .expect("scroll the viewport");
    let scene = win.scene().expect("scene after scroll");
    let container = scene
        .scroll_container(Some(scroller))
        .expect("the viewport is a scroll container");
    assert_eq!(container.offset().y(), 120);
    let a11y = win.a11y().expect("accessibility tree");
    let geometry = a11y
        .find_name("Scroller")
        .expect("the viewport")
        .scroll_geometry()
        .expect("scroll geometry");
    assert_eq!(geometry.offset(), 120);
    assert!(
        geometry
            .vertical_scroll_percent()
            .is_some_and(|percent| percent > 0.0),
        "the UIA percentage follows the committed offset"
    );
}

#[test]
fn shrinking_content_reclamps_the_host_owned_offset() {
    let (mut app, window) = open(shrink_window);
    let mut win = app.window(window).expect("view");
    let scroller = id_of(&mut win, "Scroller");

    {
        let scene = win.scene().expect("scene");
        let container = scene.scroll_container(Some(scroller)).expect("container");
        assert_eq!(container.max_offset().y(), 280);
    }
    win.scroll_container_to(scroller, ScrollOffset::new(0, 280))
        .expect("scroll to the bottom");
    {
        let scene = win.scene().expect("scene after scroll");
        assert_eq!(
            scene
                .scroll_container(Some(scroller))
                .expect("container")
                .offset()
                .y(),
            280
        );
    }

    win.click("Shrink").expect("shrink the content");
    let scene = win.scene().expect("scene after shrink");
    let container = scene
        .scroll_container(Some(scroller))
        .expect("the viewport still clips");
    assert_eq!(container.max_offset().y(), 0, "content no longer overflows");
    assert_eq!(
        container.offset().y(),
        0,
        "the host offset reconverges to the new range"
    );
    assert!(
        scene
            .scrollbars()
            .iter()
            .all(|bar| bar.container() != Some(scroller)),
        "the overlay bar disappears with the overflow"
    );
    let a11y = win.a11y().expect("accessibility tree");
    assert!(
        a11y.find_name("Scroller")
            .expect("the viewport")
            .scroll_geometry()
            .is_none(),
        "UIA stops advertising ScrollPattern when nothing scrolls"
    );
}

#[test]
fn a_zero_size_viewport_does_not_emit_degenerate_scrollbars() {
    let (mut app, window) = open(zero_window);
    let mut win = app.window(window).expect("view");
    let scroller = id_of(&mut win, "Scroller");
    let scene = win.scene().expect("scene");
    let container = scene
        .scroll_container(Some(scroller))
        .expect("the container still exists");
    assert_eq!(container.padding_box().height, 0.0);
    assert_eq!(container.max_offset().y(), 200);
    assert!(
        scene
            .scrollbars()
            .iter()
            .all(|bar| bar.container() != Some(scroller)),
        "a zero-height track has no bar"
    );
}

#[test]
fn a_control_reference_applies_clamped_scroll_commands() {
    let (mut app, window) = open(command_window);
    let mut win = app.window(window).expect("view");
    let scroller = id_of(&mut win, "Scroller");

    win.click("Bad target")
        .expect("a non-container target is silent");
    {
        let scene = win.scene().expect("scene after the ignored command");
        assert_eq!(
            scene
                .scroll_container(Some(scroller))
                .expect("container")
                .offset()
                .y(),
            0,
            "commands on non-container targets do not move the viewport"
        );
    }

    win.click("To bottom").expect("scroll to the bottom");
    {
        let scene = win.scene().expect("scene after To");
        let container = scene
            .scroll_container(Some(scroller))
            .expect("the viewport is a scroll container");
        assert_eq!(
            container.offset().y(),
            280,
            "an out-of-range destination clamps to the content range"
        );
    }
    win.click("To bottom").expect("repeat the same destination");
    {
        let scene = win.scene().expect("scene after the repeat");
        assert_eq!(
            scene
                .scroll_container(Some(scroller))
                .expect("container")
                .offset()
                .y(),
            280,
            "repeating a clamped destination is idempotent"
        );
    }
    let a11y = win.a11y().expect("accessibility tree");
    let geometry = a11y
        .find_name("Scroller")
        .expect("the viewport")
        .scroll_geometry()
        .expect("scroll geometry");
    assert_eq!(geometry.vertical_scroll_percent(), Some(100.0));

    win.click("By up").expect("scroll by a negative delta");
    let scene = win.scene().expect("scene after By");
    assert_eq!(
        scene
            .scroll_container(Some(scroller))
            .expect("container")
            .offset()
            .y(),
        240
    );

    win.click("By up")
        .expect("scroll by another negative delta");
    win.click("By up")
        .expect("scroll by a third negative delta");
    let scene = win.scene().expect("scene after three deltas");
    assert_eq!(
        scene
            .scroll_container(Some(scroller))
            .expect("container")
            .offset()
            .y(),
        160
    );

    win.click("To zero").expect("scroll back to the top");
    let scene = win.scene().expect("scene after To zero");
    assert_eq!(
        scene
            .scroll_container(Some(scroller))
            .expect("container")
            .offset()
            .y(),
        0
    );
}

#[test]
fn windowed_rows_mount_against_the_scroll_view_viewport() {
    let (mut app, window) = open(rows_window);
    let mut win = app.window(window).expect("view");
    let scroller = id_of(&mut win, "Rows");
    win.click("Seed").expect("seed two hundred rows");

    let (band_key, first, containers) = {
        let scene = win.scene().expect("scene after seeding");
        let band = scene
            .row_bands()
            .iter()
            .find(|band| band.container() == Some(scroller))
            .expect("the band belongs to the ScrollView viewport");
        let key = band.key();
        let (first, count) = scene
            .row_window_for(*band)
            .expect("the viewport resolves a row window");
        assert_eq!(first, 0);
        assert!(count > 0 && count <= 8, "a bounded mounted window: {count}");
        (key, first, scene.scroll_containers().len())
    };
    assert_eq!(first, 0);
    assert!(
        containers >= 2,
        "the window root and the ScrollView container are both scroll containers"
    );

    win.scroll_container_to(scroller, ScrollOffset::new(0, 600))
        .expect("scroll the viewport");
    let scene = win.scene().expect("scene after scrolling");
    assert_eq!(
        scene
            .scroll_container(Some(scroller))
            .expect("container")
            .offset()
            .y(),
        600
    );
    let band = scene
        .row_bands()
        .iter()
        .find(|band| band.key() == band_key)
        .expect("the band survived");
    let (first, count) = scene.row_window_for(*band).expect("the moved window");
    assert_eq!(first, 30, "600 logical points at a 20-point row pitch");
    assert!(count > 0);
}

fn scroll_extensions_window(_: WindowCtx) -> MountResult<MountPlan> {
    let scroller = element_ref();
    let slide2 = element_ref();
    view! {
        <view>
            <view
                ref={scroller}
                aria:label="SnapSmooth"
                class="w-[200px] h-[160px] overflow-y-auto snap-y snap-mandatory scroll-smooth scroll-p-4 overscroll-contain scrollbar-thumb-[#ff0000] scrollbar-track-[#0000ff]"
            >
                <view class="w-[180px] h-[160px] snap-start scroll-m-2" />
                <view class="w-[180px] h-[160px] snap-start scroll-m-2" />
                <view ref={slide2} aria:label="Slide2" class="w-[180px] h-[160px] snap-start scroll-m-2" />
            </view>
            <button
                aria:label="StepBy"
                on:click={move || {
                    let _ = scroller.scroll_by(0, 40);
                }}
            >"StepBy"</button>
            <button
                aria:label="RevealSlide2"
                on:click={move || {
                    let _ = slide2.scroll_into_view();
                }}
            >"RevealSlide2"</button>
        </view>
    }
}

#[test]
fn tailwind_scroll_snap_and_smooth_scroll_advance_via_test_app_motion() {
    use std::time::Duration;
    use zenui_host::SystemPreferences;

    let (mut app, window) = open(scroll_extensions_window);
    let scroller = {
        let mut win = app.window(window).expect("view");
        id_of(&mut win, "SnapSmooth")
    };

    // Click triggers `scroll_by(0, 40)` on `snap-y snap-mandatory scroll-smooth`.
    // Target slide 1 sits at y=160, scroll-m-2 (-8px) & scroll-p-4 (16px) -> snap target = 160 - 8 - 16 = 136.
    app.window(window)
        .expect("view")
        .click("StepBy")
        .expect("click");
    let start_y = app
        .window(window)
        .expect("view")
        .scene()
        .expect("scene")
        .scroll_container(Some(scroller))
        .expect("container")
        .offset()
        .y();
    assert_eq!(
        start_y, 0,
        "smooth scroll begins from current offset before advancing motion"
    );

    let mid_y = app
        .window(window)
        .expect("view")
        .advance_motion(Duration::from_millis(80))
        .expect("mid scene")
        .scroll_container(Some(scroller))
        .expect("container")
        .offset()
        .y();
    assert!(
        mid_y > 0 && mid_y < 136,
        "advance_motion progresses smooth scroll deterministically: {mid_y}"
    );

    let end_y = app
        .window(window)
        .expect("view")
        .advance_motion(Duration::from_millis(400))
        .expect("end scene")
        .scroll_container(Some(scroller))
        .expect("container")
        .offset()
        .y();
    assert_eq!(
        end_y, 136,
        "smooth scroll lands on exact mandatory snap target"
    );

    // Under reduced_motion, `scroll_into_view` lands immediately without waiting for advance_motion.
    app.host_mut()
        .set_preferences(SystemPreferences::default().with_reduced_motion(true));
    app.window(window)
        .expect("view")
        .click("RevealSlide2")
        .expect("reveal");
    let final_y = app
        .window(window)
        .expect("view")
        .scene()
        .expect("scene")
        .scroll_container(Some(scroller))
        .expect("container")
        .offset()
        .y();
    // Slide 2 starts at y=320, scroll-m-2 (-8px) & scroll-p-4 (16px) -> snap target = 296.
    assert_eq!(
        final_y, 296,
        "reduced_motion lands scroll_into_view immediately at snap target"
    );
}
