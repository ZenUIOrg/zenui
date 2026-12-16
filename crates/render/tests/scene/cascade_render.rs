//! S01 PR 3 端到端级联渲染集成测试：覆盖原始 `style="..."`、`css!` 作用域块、
//! Tailwind 4.3.5 任意值/排列无关/特异性、真实 Taffy `calc()`/`min()`、`display: none`
//! 全管线跳过、`@container` 二次布局、增量 delta 追赶与文本缩放防双倍缩放。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui_render::{InteractionPaths, Point, Scene, SceneCache, SceneEnv, Viewport, accessibility};

fn vp(width: f32, height: f32) -> Viewport {
    Viewport::new(width, height, 1.0).expect("viewport")
}

#[component]
fn ScopedCard() -> MountResult<MountPlan> {
    css! {
        .card {
            background-color: #112233;
            width: 240px;
            padding: 10px;
        }
        .card .label {
            color: #00ff00;
        }
        .card[data-active="true"] .label {
            color: #0000ff;
        }
    }
    view! {
        <view class="card" data:active="true" aria:label="Card">
            <text class="label" aria:label="Label">"Hello"</text>
            <text
                class="label"
                style="color: #ff0000 !important; padding: 12px"
                aria:label="ImportantLabel"
            >"Override"</text>
        </view>
    }
}

#[test]
fn raw_css_vertical_slice_inline_and_scoped_selectors() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime.mount(|| view! { <ScopedCard /> }).expect("mount");
    let snapshot = runtime.presentation().expect("snapshot");
    let scene = Scene::build(&snapshot, vp(600.0, 400.0)).expect("scene");

    let card_id = snapshot.find_label("Card").expect("Card").id();
    let card = scene.node(card_id).expect("card element");
    assert!((card.rect().width - 240.0).abs() < 0.01);
    assert_eq!(
        card.resolved_style().background(),
        Some(Color::Literal([0x11, 0x22, 0x33, 255]))
    );

    let label_id = snapshot.find_label("Label").expect("Label").id();
    let label = scene.node(label_id).expect("label element");
    assert_eq!(
        label.resolved_style().text_color(),
        Some(Color::Literal([0x00, 0x00, 0xff, 255])),
        "attribute + descendant selector matches open data:active"
    );

    let imp_id = snapshot
        .find_label("ImportantLabel")
        .expect("ImportantLabel")
        .id();
    let imp = scene.node(imp_id).expect("important label");
    assert_eq!(
        imp.resolved_style().text_color(),
        Some(Color::Literal([0xff, 0x00, 0x00, 255])),
        "inline !important beats scoped attribute + descendant selector"
    );
}

#[component]
fn ChildSlot() -> MountResult<MountPlan> {
    css! {
        .slot { color: #00ff00; }
    }
    view! {
        <text class="slot" aria:label="SlotRoot">"Child"</text>
    }
}

#[component]
fn ParentHost() -> MountResult<MountPlan> {
    css! {
        .slot { color: #ff0000; }
    }
    view! {
        <view>
            <ChildSlot />
        </view>
    }
}

#[test]
fn parent_and_child_component_scope_tie_break_favors_parent() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime.mount(|| view! { <ParentHost /> }).expect("mount");
    let snapshot = runtime.presentation().expect("snapshot");
    let scene = Scene::build(&snapshot, vp(400.0, 300.0)).expect("scene");

    let root_id = snapshot.find_label("SlotRoot").expect("SlotRoot").id();
    let node = scene.node(root_id).expect("slot node");
    assert_eq!(
        node.resolved_style().text_color(),
        Some(Color::Literal([0xff, 0x00, 0x00, 255])),
        "parent scope sheet wins on equal specificity at child root"
    );
}

#[test]
fn tailwind_v4_arbitrary_values_calc_math_and_permutation_invariance() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <view style="width: 300px">
                    <view aria:label="Arb" class="bg-[#ff0000] p-[7px] w-[100px] h-[50px]" />
                    <view aria:label="LinearCalc" style="width: calc(100% - 20px); height: 24px" />
                    <view aria:label="MathMin" style="width: min(50%, 120px); height: 24px" />
                    <view aria:label="PermA" class="flex p-4 bg-[#123456]">
                        <view style="width: 20px; height: 10px" />
                        <view style="width: 20px; height: 10px" />
                    </view>
                    <view aria:label="PermB" class="bg-[#123456] p-4 flex">
                        <view style="width: 20px; height: 10px" />
                        <view style="width: 20px; height: 10px" />
                    </view>
                </view>
            }
        })
        .expect("mount");
    let snapshot = runtime.presentation().expect("snapshot");
    let scene = Scene::build(&snapshot, vp(600.0, 400.0)).expect("scene");

    let arb = scene
        .node(snapshot.find_label("Arb").expect("Arb").id())
        .expect("arb");
    assert_eq!(
        arb.resolved_style().background(),
        Some(Color::Literal([0xff, 0x00, 0x00, 255]))
    );
    assert!((arb.rect().width - 100.0).abs() < 0.01);
    assert!((arb.rect().height - 50.0).abs() < 0.01);

    let lin = scene
        .node(snapshot.find_label("LinearCalc").expect("LinearCalc").id())
        .expect("lin");
    assert!(
        (lin.rect().width - 280.0).abs() < 0.5,
        "calc(100% - 20px) in 300px parent resolves to 280px, got {}",
        lin.rect().width
    );

    let math_min = scene
        .node(snapshot.find_label("MathMin").expect("MathMin").id())
        .expect("min");
    assert!(
        (math_min.rect().width - 120.0).abs() < 0.5,
        "min(50%, 120px) in 300px parent resolves to 120px, got {}",
        math_min.rect().width
    );

    let perm_a = scene
        .node(snapshot.find_label("PermA").expect("PermA").id())
        .expect("perm_a");
    let perm_b = scene
        .node(snapshot.find_label("PermB").expect("PermB").id())
        .expect("perm_b");
    assert_eq!(perm_a.rect().width, perm_b.rect().width);
    assert_eq!(perm_a.rect().height, perm_b.rect().height);
    assert_eq!(perm_a.resolved_style(), perm_b.resolved_style());
}

#[test]
fn display_none_skips_layout_emit_hit_test_and_accessibility() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <view style="padding: 0px; gap: 0px">
                    <view aria:label="HiddenBox" style="display: none; width: 200px; height: 100px">
                        <button aria:label="HiddenBtn">"Nope"</button>
                    </view>
                    <view aria:label="VisibleSibling" style="width: 120px; height: 40px" />
                </view>
            }
        })
        .expect("mount");
    let snapshot = runtime.presentation().expect("snapshot");
    let scene = Scene::build(&snapshot, vp(400.0, 300.0)).expect("scene");

    let hidden_box_id = snapshot.find_label("HiddenBox").expect("HiddenBox").id();
    let hidden_btn_id = snapshot.find_label("HiddenBtn").expect("HiddenBtn").id();
    let sibling_id = snapshot
        .find_label("VisibleSibling")
        .expect("VisibleSibling")
        .id();

    assert!(
        scene.node(hidden_box_id).is_none(),
        "display:none not emitted"
    );
    assert!(
        scene.node(hidden_btn_id).is_none(),
        "descendant of display:none not emitted"
    );
    let sibling = scene.node(sibling_id).expect("visible sibling");
    assert!(
        sibling.rect().y.abs() < 0.01,
        "sibling collapses to y=0 when hidden sibling takes no space, got {}",
        sibling.rect().y
    );
    assert_eq!(scene.hit_test(Point::new(10.0, 10.0)), Some(sibling_id));

    let a11y = accessibility::build(&snapshot, &scene, "test", true);
    assert!(a11y.node(hidden_box_id).is_none());
    assert!(a11y.node(hidden_btn_id).is_none());
    assert!(a11y.node(sibling_id).is_some());
}

#[component]
fn ResponsiveContainerCard(wide: bool) -> MountResult<MountPlan> {
    css! {
        .wrap {
            container-type: inline-size;
        }
        .item {
            width: 50px;
            height: 20px;
        }
        @container (width >= 300px) {
            .item {
                width: 180px;
            }
        }
    }
    let width = if wide { px(400.0) } else { px(200.0) };
    view! {
        <view class="wrap" style:width={once(width)}>
            <view class="item" aria:label="CqItem" />
        </view>
    }
}

#[test]
fn cascade_container_query_two_pass_resolves_measured_width() {
    for (wide, expected) in [(true, 180.0_f32), (false, 50.0_f32)] {
        let mut runtime = Runtime::with_clock(FakeClock::new());
        runtime
            .mount(move || view! { <ResponsiveContainerCard wide={wide} /> })
            .expect("mount");
        let snapshot = runtime.presentation().expect("snapshot");
        let scene = Scene::build(&snapshot, vp(600.0, 400.0)).expect("scene");
        let item_id = snapshot.find_label("CqItem").expect("CqItem").id();
        let item = scene.node(item_id).expect("cq item");
        assert!(
            (item.rect().width - expected).abs() < 0.5,
            "wide={wide}: expected width {expected}, got {}",
            item.rect().width
        );
    }
}

#[test]
fn cascade_grid_outline_and_text_scale_are_consumed_without_double_scaling() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <view>
                    <view
                        aria:label="Grid"
                        style="display: grid; grid-template-columns: repeat(2, 1fr); column-gap: 10px; width: 210px"
                    >
                        <view aria:label="CellA" style="height: 30px" />
                        <view aria:label="CellB" style="height: 30px" />
                    </view>
                    <view
                        aria:label="OutlineOn"
                        style="width: 40px; height: 20px; outline: 2px solid #ff0000; outline-offset: 3px"
                    />
                    <view
                        aria:label="OutlineOff"
                        style="width: 40px; height: 20px; outline-width: 4px; outline-style: none"
                    />
                    <text aria:label="ScaledText" style="font-size: 20px">"Scaled"</text>
                </view>
            }
        })
        .expect("mount");
    let snapshot = runtime.presentation().expect("snapshot");
    let env = SceneEnv::default().with_text_scale_percent(150);
    let scene = Scene::build_with(
        &snapshot,
        vp(600.0, 400.0),
        &env,
        &InteractionPaths::default(),
    )
    .expect("scene");

    let cell_a = scene
        .node(snapshot.find_label("CellA").expect("CellA").id())
        .expect("cell_a");
    let cell_b = scene
        .node(snapshot.find_label("CellB").expect("CellB").id())
        .expect("cell_b");
    assert!((cell_a.rect().width - 100.0).abs() < 0.5);
    assert!((cell_b.rect().width - 100.0).abs() < 0.5);
    assert!((cell_b.rect().x - (cell_a.rect().right() + 10.0)).abs() < 0.5);

    let outline_on = scene
        .node(snapshot.find_label("OutlineOn").expect("OutlineOn").id())
        .expect("outline_on");
    assert!((outline_on.resolved_style().outline_width() - 2.0).abs() < 0.01);
    assert!((outline_on.resolved_style().outline_offset() - 3.0).abs() < 0.01);
    assert_eq!(
        outline_on.resolved_style().outline_color(),
        Some(Color::Literal([0xff, 0x00, 0x00, 255]))
    );

    let outline_off = scene
        .node(snapshot.find_label("OutlineOff").expect("OutlineOff").id())
        .expect("outline_off");
    assert_eq!(outline_off.resolved_style().outline_width(), 0.0);

    let scaled = scene
        .node(snapshot.find_label("ScaledText").expect("ScaledText").id())
        .expect("scaled");
    assert!(
        (scaled.resolved_style().font_size() - 30.0).abs() < 0.01,
        "20px * 150% must scale once to 30px, got {}",
        scaled.resolved_style().font_size()
    );
}

#[component]
fn ReactiveBox() -> MountResult<MountPlan> {
    css! {
        .box { background-color: #111111; }
        .box[data-state="open"] { background-color: #00aa00; }
    }
    let open = signal(false);
    let width = signal(px(80.0));
    view! {
        <view>
            <button
                aria:label="Toggle"
                on:click={move || {
                    open.set(true);
                    width.set(px(160.0));
                }}
            >"Toggle"</button>
            <view
                class="box"
                aria:label="Box"
                data:state={|| if open.get() { "open".to_owned() } else { "closed".to_owned() }}
                style:width={width}
                style:height={once(px(30.0))}
            />
        </view>
    }
}

#[test]
fn incremental_delta_matches_full_build_for_dynamic_style_and_open_data() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime.mount(|| view! { <ReactiveBox /> }).expect("mount");
    let mut cache = SceneCache::new();
    let viewport = vp(400.0, 300.0);
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    let u1 = runtime.presentation_update().expect("update 1");
    let s1 = Scene::build_cached_with_delta(
        u1.snapshot(),
        u1.delta(),
        viewport,
        &env,
        &paths,
        &mut cache,
    )
    .expect("scene 1");
    let box_id = u1.snapshot().find_label("Box").expect("Box").id();
    assert!((s1.node(box_id).expect("box 1").rect().width - 80.0).abs() < 0.01);
    assert_eq!(
        s1.node(box_id)
            .expect("box 1")
            .resolved_style()
            .background(),
        Some(Color::Literal([0x11, 0x11, 0x11, 255]))
    );

    runtime.click_label("Toggle").expect("click toggle");
    let u2 = runtime.presentation_update().expect("update 2");
    let inc = Scene::build_cached_with_delta(
        u2.snapshot(),
        u2.delta(),
        viewport,
        &env,
        &paths,
        &mut cache,
    )
    .expect("incremental scene 2");
    let full = Scene::build_with(u2.snapshot(), viewport, &env, &paths).expect("full scene 2");

    let inc_box = inc.node(box_id).expect("inc box");
    let full_box = full.node(box_id).expect("full box");
    assert!((inc_box.rect().width - 160.0).abs() < 0.01);
    assert_eq!(inc_box.rect(), full_box.rect());
    assert_eq!(
        inc_box.resolved_style().background(),
        Some(Color::Literal([0x00, 0xaa, 0x00, 255]))
    );
    assert_eq!(inc_box.resolved_style(), full_box.resolved_style());
}
