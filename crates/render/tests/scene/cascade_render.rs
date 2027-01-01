//! S01 PR 3 端到端级联渲染集成测试：覆盖原始 `style="..."`、`css!` 作用域块、
//! Tailwind 4.3.5 任意值/排列无关/特异性、真实 Taffy `calc()`/`min()`、`display: none`
//! 全管线跳过、`@container` 二次布局、增量 delta 追赶与文本缩放防双倍缩放。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui_demo::{TodoFilter, TodoRow, TodoStore};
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

#[component]
fn IncrementalContainerCard() -> MountResult<MountPlan> {
    css! {
        .wrap {
            container-type: inline-size;
            width: 400px;
        }
        .item {
            width: 50px;
            height: 20px;
            color: #111111;
        }
        @container (width >= 300px) {
            .item {
                width: 180px;
                color: #ff0000;
            }
        }
    }
    let show_extra = signal(false);
    view! {
        <view class="wrap">
            <button aria:label="InsertSibling" on:click={move || show_extra.set(true)}>"Add"</button>
            <view class="item" aria:label="CqParent">
                <text aria:label="CqGrandchild">"Inherited"</text>
            </view>
            <Show when={show_extra}>
                <view aria:label="InsertedSibling" style="width: 10px; height: 10px" />
            </Show>
        </view>
    }
}

#[test]
fn incremental_insert_inside_container_preserves_container_queries_and_descendant_inheritance() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <IncrementalContainerCard /> })
        .expect("mount");
    let mut cache = SceneCache::new();
    let viewport = vp(600.0, 400.0);
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    let u1 = runtime.presentation_update().expect("u1");
    let s1 = Scene::build_cached_with_delta(
        u1.snapshot(),
        u1.delta(),
        viewport,
        &env,
        &paths,
        &mut cache,
    )
    .expect("scene 1");
    let parent_id = u1.snapshot().find_label("CqParent").expect("parent").id();
    let child_id = u1
        .snapshot()
        .find_label("CqGrandchild")
        .expect("grandchild")
        .id();
    assert!((s1.node(parent_id).expect("p1").rect().width - 180.0).abs() < 0.5);
    assert_eq!(
        s1.node(child_id).expect("c1").resolved_style().text_color(),
        Some(Color::Literal([0xff, 0x00, 0x00, 255])),
        "descendant inherits color set by @container query"
    );

    // 触发增量插入，重建 RetainedCascadeTree；@container 尺寸测量与后代继承不得丢失。
    runtime.click_label("InsertSibling").expect("click insert");
    let u2 = runtime.presentation_update().expect("u2");
    assert!(u2.delta().is_some(), "expected incremental delta");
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

    assert!(
        (inc.node(parent_id).expect("p2").rect().width - 180.0).abs() < 0.5,
        "@container width must survive incremental sibling insertion"
    );
    assert_eq!(
        inc.node(child_id)
            .expect("c2")
            .resolved_style()
            .text_color(),
        Some(Color::Literal([0xff, 0x00, 0x00, 255]))
    );
    assert_eq!(
        inc.node(parent_id).expect("p2").rect(),
        full.node(parent_id).expect("fp2").rect()
    );
    assert_eq!(
        inc.node(child_id).expect("c2").resolved_style(),
        full.node(child_id).expect("fc2").resolved_style()
    );
}

#[test]
fn clearing_last_cascade_ancestor_during_removal_resets_descendant_inherited_style() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            let cls = signal("text-[#ff0000]".to_owned());
            let show = signal(true);
            view! {
                <view class={cls} aria:label="CascadeRoot">
                    <text aria:label="PlainChild">"Child"</text>
                    <Show when={show}>
                        <view aria:label="TempNode" />
                    </Show>
                    <button
                        aria:label="ClearBoth"
                        on:click={move || {
                            cls.set(String::new());
                            show.set(false);
                        }}
                    >"Clear"</button>
                </view>
            }
        })
        .expect("mount");

    let mut cache = SceneCache::new();
    let viewport = vp(400.0, 300.0);
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    let u1 = runtime.presentation_update().expect("u1");
    let s1 = Scene::build_cached_with_delta(
        u1.snapshot(),
        u1.delta(),
        viewport,
        &env,
        &paths,
        &mut cache,
    )
    .expect("s1");
    let child_id = u1.snapshot().find_label("PlainChild").expect("child").id();
    assert_eq!(
        s1.node(child_id).expect("c1").resolved_style().text_color(),
        Some(Color::Literal([0xff, 0x00, 0x00, 255]))
    );

    runtime.click_label("ClearBoth").expect("clear");
    let u2 = runtime.presentation_update().expect("u2");
    let inc = Scene::build_cached_with_delta(
        u2.snapshot(),
        u2.delta(),
        viewport,
        &env,
        &paths,
        &mut cache,
    )
    .expect("inc s2");
    let full = Scene::build_with(u2.snapshot(), viewport, &env, &paths).expect("full s2");
    assert_eq!(
        inc.node(child_id)
            .expect("c2")
            .resolved_style()
            .text_color(),
        full.node(child_id)
            .expect("fc2")
            .resolved_style()
            .text_color(),
        "clearing last cascade ancestor alongside removal must reset descendant inherited color"
    );
    assert_ne!(
        inc.node(child_id)
            .expect("c2")
            .resolved_style()
            .text_color(),
        Some(Color::Literal([0xff, 0x00, 0x00, 255]))
    );
}

#[test]
fn cascade_resets_effects_grid_cursor_and_honors_css_direction_for_text_align() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            view! {
                <view>
                    <view
                        aria:label="ResetEffects"
                        class="cursor-pointer animate-spin scale-105 transition"
                        style="cursor: default; animation: none; scale: none; transform: none; transition: none"
                    />
                    <text
                        aria:label="RtlStart"
                        style="text-align: start"
                    >"RTL"</text>
                    <view
                        aria:label="ResetGrid"
                        class="grid grid-cols-2"
                        style="grid-template-columns: none; width: 200px"
                    >
                        <view aria:label="G1" style="height: 20px" />
                        <view aria:label="G2" style="height: 20px" />
                    </view>
                </view>
            }
        })
        .expect("mount");
    let snapshot = runtime.presentation().expect("snapshot");
    let scene = Scene::build(&snapshot, vp(400.0, 300.0)).expect("scene");

    let fx = scene
        .node(snapshot.find_label("ResetEffects").expect("fx").id())
        .expect("fx node");
    assert_eq!(fx.cursor(), zenui::style::Cursor::Default);
    assert_eq!(
        fx.computed_style()
            .effects
            .as_deref()
            .map_or(zenui::style::cascade::BuiltinAnimationVal::None, |e| {
                e.builtin_animation
            }),
        zenui::style::cascade::BuiltinAnimationVal::None
    );
    assert_eq!(
        fx.resolved_style().transform(),
        zenui::style::PaintTransform::IDENTITY
    );
    assert_eq!(fx.resolved_style().transition(), None);

    let rtl_env = SceneEnv::default().with_direction(zenui::style::Direction::Rtl);
    let rtl_scene = Scene::build_with(
        &snapshot,
        vp(400.0, 300.0),
        &rtl_env,
        &InteractionPaths::default(),
    )
    .expect("rtl scene");
    let rtl = rtl_scene
        .node(snapshot.find_label("RtlStart").expect("rtl").id())
        .expect("rtl node");
    assert_eq!(
        rtl.resolved_style().text_align(),
        zenui::style::TextAlign::Right,
        "text-align: start under RTL direction must resolve to Right"
    );

    let g1 = scene
        .node(snapshot.find_label("G1").expect("g1").id())
        .expect("g1");
    let g2 = scene
        .node(snapshot.find_label("G2").expect("g2").id())
        .expect("g2");
    assert!(
        g2.rect().y >= g1.rect().bottom() - 0.5,
        "grid-template-columns: none must reset legacy 2-column grid so items stack vertically"
    );
}

#[test]
fn windowed_for_inside_display_none_does_not_fail_scene_build() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            let store = TodoStore::new();
            let visible = {
                let store = store.clone();
                memo(move || store.rows(TodoFilter::All))
            };
            let seed_store = store.clone();
            let row_store = store.clone();
            view! {
                <view>
                    <button
                        aria:label="seed"
                        on:click={move || {
                            let _ = seed_store.insert_batch(["row-1".to_owned(), "row-2".to_owned()]);
                        }}
                    >"Seed"</button>
                    <view style="display: none">
                        <For
                            each={visible}
                            store={store}
                            key={|row: &TodoRow| row.id}
                            row-height={px(24.0)}
                        >
                            {move |row: RowView<TodoRow>| {
                                let title = row_store.title(row.id()).read_once()?;
                                view! { <text>{once(title)}</text> }
                            }}
                        </For>
                    </view>
                </view>
            }
        })
        .expect("mount");
    runtime.click_label("seed").expect("seed rows");
    let snapshot = runtime.presentation().expect("snapshot");
    assert_eq!(snapshot.row_bands().len(), 1);
    let scene = Scene::build(&snapshot, vp(400.0, 300.0))
        .expect("windowed For inside display: none must not error");
    assert!(scene.row_bands().is_empty());
}

#[test]
fn cascade_transforms_preserve_percentage_order_unclamped_scale_and_transition() {
    use std::time::Duration;

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            let shifted = signal(false);
            view! {
                <view style="width: 400px; height: 400px">
                    <view
                        aria:label="PctBox"
                        style="width: 200px; height: 100px; transform: translateX(50%)"
                    />
                    <view
                        aria:label="RotThenTrans"
                        style="width: 40px; height: 40px; transform: rotate(90deg) translateX(20px)"
                    />
                    <view
                        aria:label="TransThenRot"
                        style="width: 40px; height: 40px; transform: translateX(20px) rotate(90deg)"
                    />
                    <view
                        aria:label="HugeScale"
                        style="width: 10px; height: 10px; transform: scale(100)"
                    />
                    <view
                        aria:label="AnimPct"
                        class={move || {
                            if shifted.get() {
                                "w-[200px] h-[100px] translate-x-[50%] transition-transform duration-200 ease-linear".to_owned()
                            } else {
                                "w-[200px] h-[100px] translate-x-[0px] transition-transform duration-200 ease-linear".to_owned()
                            }
                        }}
                    />
                    <button
                        aria:label="shift"
                        on:click={move || shifted.set(true)}
                    >"Shift"</button>
                </view>
            }
        })
        .expect("mount");

    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let snap1 = runtime.presentation().expect("snap1");
    let scene1 =
        Scene::build_cached(&snap1, vp(400.0, 400.0), &env, &paths, &mut cache).expect("scene1");

    // 1. translateX(50%) on 200x100 shifts paint_bounds.x by +100px (not 0px).
    let pct = scene1
        .node(snap1.find_label("PctBox").expect("PctBox").id())
        .expect("pct");
    let pct_dx = pct.paint_bounds().x - pct.rect().x;
    assert!(
        (pct_dx - 100.0).abs() < 1.5,
        "translateX(50%) on 200px box must shift paint_bounds by +100px, got dx={pct_dx} (rect={:?}, paint={:?})",
        pct.rect(),
        pct.paint_bounds()
    );

    // 2. rotate(90deg) translateX(20px) shifts along +Y, whereas translateX(20px) rotate(90deg) shifts along +X.
    let rt = scene1
        .node(snap1.find_label("RotThenTrans").expect("RotThenTrans").id())
        .expect("rt");
    let tr = scene1
        .node(snap1.find_label("TransThenRot").expect("TransThenRot").id())
        .expect("tr");
    let rt_dx = rt.paint_bounds().x - rt.rect().x;
    let rt_dy = rt.paint_bounds().y - rt.rect().y;
    let tr_dx = tr.paint_bounds().x - tr.rect().x;
    let tr_dy = tr.paint_bounds().y - tr.rect().y;
    assert!(
        rt_dx.abs() < 1.5 && (rt_dy - 20.0).abs() < 1.5,
        "rotate(90deg) translateX(20px) must shift (0, +20), got ({rt_dx}, {rt_dy})"
    );
    assert!(
        (tr_dx - 20.0).abs() < 1.5 && tr_dy.abs() < 1.5,
        "translateX(20px) rotate(90deg) must shift (+20, 0), got ({tr_dx}, {tr_dy})"
    );

    // 3. scale(100) must not be clamped to i16 max (~32.767).
    let huge = scene1
        .node(snap1.find_label("HugeScale").expect("HugeScale").id())
        .expect("huge");
    assert!(
        huge.paint_bounds().width >= 990.0,
        "scale(100) on 10px box must produce ~1000px paint_bounds width, got {:?}",
        huge.paint_bounds()
    );

    // 4. Transition from translateX(0px) -> translateX(50%) at midpoint = +50px.
    let anim_id = snap1.find_label("AnimPct").expect("AnimPct").id();
    let base_rect = scene1.node(anim_id).expect("anim1").rect();
    runtime.click_label("shift").expect("shift");
    let snap2 = runtime.presentation().expect("snap2");
    let _start =
        Scene::build_cached(&snap2, vp(400.0, 400.0), &env, &paths, &mut cache).expect("start");
    cache.advance(Duration::from_millis(100));
    let mid = Scene::build_cached(&snap2, vp(400.0, 400.0), &env, &paths, &mut cache).expect("mid");
    let mid_el = mid.node(anim_id).expect("anim mid");
    let mid_dx = mid_el.paint_bounds().x - base_rect.x;
    assert!(
        (mid_dx - 50.0).abs() < 2.0,
        "midpoint of 0px -> 50% on 200px box must be ~50px, got {mid_dx}"
    );
}

#[test]
fn transition_property_mask_gates_paint_interpolation_and_none_clears_transition() {
    use std::time::Duration;

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let phase = signal(0u8);
            view! {
                <view>
                    <view
                        aria:label="Masked"
                        class={move || match phase.get() {
                            0 => "bg-[#ff0000] opacity-100 transition-opacity duration-200 ease-linear".to_owned(),
                            1 => "bg-[#0000ff] opacity-100 transition-opacity duration-200 ease-linear".to_owned(),
                            _ => "bg-[#00ff00] opacity-0 transition-opacity duration-200 ease-linear".to_owned(),
                        }}
                    />
                    <view
                        aria:label="ClearLegacy"
                        class="transition"
                        style="transition-property: none"
                    />
                    <button aria:label="bg-only" on:click={move || phase.set(1)}>"BgOnly"</button>
                    <button aria:label="both" on:click={move || phase.set(2)}>"Both"</button>
                </view>
            }
        })
        .expect("mount");

    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    let snap0 = runtime.presentation().expect("snap0");
    let masked_id = snap0.find_label("Masked").expect("Masked").id();
    let clear_id = snap0.find_label("ClearLegacy").expect("ClearLegacy").id();
    let scene0 =
        Scene::build_cached(&snap0, vp(300.0, 200.0), &env, &paths, &mut cache).expect("scene0");
    assert_eq!(
        scene0
            .node(clear_id)
            .expect("clear")
            .resolved_style()
            .transition(),
        None,
        "cascade `transition-property: none` must clear legacy transition"
    );

    // Changing only background-color when transition-property is opacity must snap immediately and NOT animate.
    runtime.click_label("bg-only").expect("bg-only");
    let snap1 = runtime.presentation().expect("snap1");
    let scene1 =
        Scene::build_cached(&snap1, vp(300.0, 200.0), &env, &paths, &mut cache).expect("scene1");
    assert!(
        !scene1.is_animating(),
        "changing unlisted property under transition-opacity must not start animation loop"
    );
    assert_eq!(
        scene1
            .node(masked_id)
            .expect("m1")
            .resolved_style()
            .background(),
        Some(Color::Literal([0, 0, 255, 255]))
    );

    // Changing BOTH background-color and opacity: background snaps immediately at t=0 and t=100ms while opacity interpolates.
    runtime.click_label("both").expect("both");
    let snap2 = runtime.presentation().expect("snap2");
    let start =
        Scene::build_cached(&snap2, vp(300.0, 200.0), &env, &paths, &mut cache).expect("start");
    assert!(start.is_animating());
    assert_eq!(
        start
            .node(masked_id)
            .expect("ms")
            .resolved_style()
            .background(),
        Some(Color::Literal([0, 255, 0, 255])),
        "unlisted background-color must snap to target even on start frame t=0"
    );
    assert!(
        (start
            .node(masked_id)
            .expect("ms")
            .resolved_style()
            .opacity()
            - 1.0)
            .abs()
            < 0.01
    );

    cache.advance(Duration::from_millis(100));
    let mid = Scene::build_cached(&snap2, vp(300.0, 200.0), &env, &paths, &mut cache).expect("mid");
    let mid_style = mid.node(masked_id).expect("mm").resolved_style();
    assert_eq!(
        mid_style.background(),
        Some(Color::Literal([0, 255, 0, 255]))
    );
    assert!(
        (mid_style.opacity() - 0.5).abs() < 0.05,
        "listed opacity must interpolate to ~0.5 at midpoint, got {}",
        mid_style.opacity()
    );
}

#[test]
fn position_static_ignores_insets_and_does_not_establish_containing_block() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <view style="position: relative; width: 300px; height: 200px; gap: 0px">
                    <view style="width: 100px; height: 40px" />
                    <view
                        aria:label="StaticBox"
                        style="position: static; top: 30px; left: 50px; width: 60px; height: 20px"
                    >
                        <view
                            aria:label="AbsChild"
                            style="position: absolute; top: 0px; left: 0px; width: 10px; height: 10px"
                        />
                    </view>
                </view>
            }
        })
        .expect("mount");
    let snap = runtime.presentation().expect("snap");
    let scene = Scene::build(&snap, vp(300.0, 200.0)).expect("scene");

    let static_box = scene
        .node(snap.find_label("StaticBox").expect("StaticBox").id())
        .expect("static");
    assert!(
        static_box.rect().x.abs() < 0.5 && (static_box.rect().y - 40.0).abs() < 0.5,
        "position: static must ignore top/left insets, got {:?}",
        static_box.rect()
    );
    let abs_child = scene
        .node(snap.find_label("AbsChild").expect("AbsChild").id())
        .expect("abs");
    assert!(
        abs_child.rect().x.abs() < 0.5 && abs_child.rect().y.abs() < 0.5,
        "position: static must not act as containing block for absolute child, got {:?}",
        abs_child.rect()
    );
}

#[test]
fn percentage_and_calc_border_radius_resolve_elliptically_against_box_size() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <view>
                    <view
                        aria:label="Pct25"
                        style="width: 200px; height: 100px; border-radius: 25%"
                    />
                    <view
                        aria:label="CalcRad"
                        style="width: 200px; height: 100px; border-radius: calc(20% + 4px)"
                    />
                    <view
                        aria:label="CalcZeroAxis"
                        style="width: 200px; height: 20px; border-radius: calc(20% - 10px)"
                    />
                    <view
                        aria:label="Pill"
                        class="w-[200px] h-[100px] rounded-full"
                    />
                </view>
            }
        })
        .expect("mount");
    let snap = runtime.presentation().expect("snap");
    let scene = Scene::build(&snap, vp(400.0, 400.0)).expect("scene");

    let pct25 = scene
        .node(snap.find_label("Pct25").expect("Pct25").id())
        .expect("pct25");
    let (rx, ry) = pct25
        .resolved_style()
        .effective_radii(pct25.rect().width, pct25.rect().height);
    assert!(
        (rx - 50.0).abs() < 0.1 && (ry - 25.0).abs() < 0.1,
        "25% border-radius on 200x100 must resolve to elliptical (50, 25), got ({rx}, {ry})"
    );

    let calc_rad = scene
        .node(snap.find_label("CalcRad").expect("CalcRad").id())
        .expect("calc");
    let (crx, cry) = calc_rad
        .resolved_style()
        .effective_radii(calc_rad.rect().width, calc_rad.rect().height);
    assert!(
        (crx - 44.0).abs() < 0.1 && (cry - 24.0).abs() < 0.1,
        "calc(20% + 4px) on 200x100 must resolve to (44, 24), got ({crx}, {cry})"
    );

    let pill = scene
        .node(snap.find_label("Pill").expect("Pill").id())
        .expect("pill");
    let (prx, pry) = pill
        .resolved_style()
        .effective_radii(pill.rect().width, pill.rect().height);
    assert!(
        (prx - 50.0).abs() < 0.1 && (pry - 50.0).abs() < 0.1,
        "rounded-full must stay circular pill (50, 50), got ({prx}, {pry})"
    );

    let calc_zero = scene
        .node(snap.find_label("CalcZeroAxis").expect("CalcZeroAxis").id())
        .expect("calc_zero");
    assert_eq!(
        calc_zero
            .resolved_style()
            .effective_radii(calc_zero.rect().width, calc_zero.rect().height),
        (0.0, 0.0),
        "calc(20% - 10px) on 200x20 resolves ry <= 0 and must normalize both axes to sharp (0, 0)"
    );
    assert_eq!(
        calc_zero.resolved_style().effective_radii(20.0, 200.0),
        (0.0, 0.0),
        "calc(20% - 10px) on 20x200 resolves rx <= 0 and must normalize both axes to sharp (0, 0)"
    );
}

#[test]
fn overlay_with_windowed_for_under_display_none_succeeds_and_marks_anchor_hidden() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            let store = TodoStore::new();
            let visible = {
                let store = store.clone();
                memo(move || store.rows(TodoFilter::All))
            };
            let seed_store = store.clone();
            let row_store = store.clone();
            view! {
                <view>
                    <button
                        aria:label="seed"
                        on:click={move || {
                            let _ = seed_store.insert_batch(["item-1".to_owned(), "item-2".to_owned()]);
                        }}
                    >"Seed"</button>
                    <view style="display: none">
                        <overlay open={true}>
                            <view aria:label="HiddenAnchor" style="width: 20px; height: 20px" />
                            <For
                                each={visible}
                                store={store}
                                key={|row: &TodoRow| row.id}
                                row-height={px(24.0)}
                            >
                                {move |row: RowView<TodoRow>| {
                                    let title = row_store.title(row.id()).read_once()?;
                                    view! { <text>{once(title)}</text> }
                                }}
                            </For>
                        </overlay>
                    </view>
                </view>
            }
        })
        .expect("mount");
    runtime.click_label("seed").expect("seed");
    let snap = runtime.presentation().expect("snap");
    let scene = Scene::build(&snap, vp(400.0, 300.0))
        .expect("overlay + windowed For under display: none must not fail");
    assert!(scene.row_bands().is_empty());
    let anchor_id = snap.find_label("HiddenAnchor").expect("HiddenAnchor").id();
    assert_eq!(
        scene.anchor_visibility(anchor_id),
        zenui_render::AnchorVisibility::Hidden,
        "element inside display: none overlay must report AnchorVisibility::Hidden"
    );
}

#[component]
fn ReorderAndEmptyProbe(store: TodoStore, text_sig: Signal<String>) -> MountResult<MountPlan> {
    css! {
        .row:first-child { background-color: #ff0000; }
        .row:last-child { background-color: #0000ff; }
        .emptybox:empty { background-color: #00ff00; }
    }
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let row_store = store.clone();
    view! {
        <view>
            <view aria:label="List">
                <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                    {move |row: RowView<TodoRow>| {
                        let title = row_store.title(row.id()).read_once()?;
                        view! {
                            <view class="row" aria:label={once(title.clone())}>
                                <text>{once(title)}</text>
                            </view>
                        }
                    }}
                </For>
            </view>
            <text class="emptybox" aria:label="EmptyBox">{text_sig}</text>
        </view>
    }
}

#[test]
fn incremental_delta_reorders_cascade_children_and_updates_empty_on_text_edit() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let store = TodoStore::new();
            let text_sig = signal("hi".to_owned());
            let probe_store = store.clone();
            let init_store = store.clone();
            let swap_store = store.clone();
            view! {
                <view>
                    <ReorderAndEmptyProbe store={probe_store} text_sig={text_sig} />
                    <button
                        aria:label="init"
                        on:click={move || {
                            let _ = init_store.insert_batch(["RowA".to_owned(), "RowB".to_owned()]);
                        }}
                    >"Init"</button>
                    <button
                        aria:label="swap"
                        on:click={move || {
                            let keys: Vec<_> = swap_store.keys(TodoFilter::All);
                            let _ = swap_store.reorder(&[keys[1], keys[0]]);
                        }}
                    >"Swap"</button>
                    <button
                        aria:label="clear-text"
                        on:click={move || text_sig.set(String::new())}
                    >"Clear"</button>
                </view>
            }
        })
        .expect("mount");

    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    runtime.click_label("init").expect("init");
    let u1 = runtime.presentation_update().expect("u1");
    let s1 =
        Scene::build_cached(u1.snapshot(), vp(300.0, 200.0), &env, &paths, &mut cache).expect("s1");
    let id_a = u1.snapshot().find_label("RowA").expect("RowA").id();
    let id_b = u1.snapshot().find_label("RowB").expect("RowB").id();
    let empty_id = u1.snapshot().find_label("EmptyBox").expect("EmptyBox").id();
    assert_eq!(
        s1.node(id_a).unwrap().resolved_style().background(),
        Some(Color::Literal([255, 0, 0, 255]))
    );
    assert_eq!(
        s1.node(id_b).unwrap().resolved_style().background(),
        Some(Color::Literal([0, 0, 255, 255]))
    );
    assert_eq!(
        s1.node(empty_id).unwrap().resolved_style().background(),
        None
    );

    // Pure reorder [A, B] -> [B, A] with zero inserted/removed keys.
    runtime.click_label("swap").expect("swap");
    let u2 = runtime.presentation_update().expect("u2");
    let delta2 = u2.delta().expect("delta2");
    assert!(delta2.inserted().is_empty() && delta2.removed().is_empty());
    let s2 = Scene::build_cached_with_delta(
        u2.snapshot(),
        Some(delta2),
        vp(300.0, 200.0),
        &env,
        &paths,
        &mut cache,
    )
    .expect("s2");
    assert_eq!(
        s2.node(id_b).unwrap().resolved_style().background(),
        Some(Color::Literal([255, 0, 0, 255])),
        "RowB must now match :first-child after incremental pure reorder"
    );
    assert_eq!(
        s2.node(id_a).unwrap().resolved_style().background(),
        Some(Color::Literal([0, 0, 255, 255])),
        "RowA must now match :last-child after incremental pure reorder"
    );

    // Text mutation "hi" -> "" updates parent :empty via incremental delta.
    runtime.click_label("clear-text").expect("clear-text");
    let u3 = runtime.presentation_update().expect("u3");
    let s3 = Scene::build_cached_with_delta(
        u3.snapshot(),
        u3.delta(),
        vp(300.0, 200.0),
        &env,
        &paths,
        &mut cache,
    )
    .expect("s3");
    assert_eq!(
        s3.node(empty_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0, 255, 0, 255])),
        "clearing direct text child must update parent :empty via incremental delta"
    );
}

#[component]
fn CrossScopeCqChild() -> MountResult<MountPlan> {
    css! {
        .cq-item { width: 50px; height: 20px; }
        @container (width >= 300px) {
            .cq-item { width: 180px; }
        }
    }
    view! { <view class="cq-item" aria:label="CqItem" /> }
}

#[test]
fn cross_component_container_query_and_tailwind_container_ancestor_work() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let wide = signal(true);
            view! {
                <view>
                    <view
                        class={move || {
                            if wide.get() {
                                "[container-type:inline-size] w-[400px]".to_owned()
                            } else {
                                "[container-type:inline-size] w-[200px]".to_owned()
                            }
                        }}
                    >
                        <CrossScopeCqChild />
                    </view>
                    <view class="@container" style:width={once(px(400.0))}>
                        <view
                            aria:label="LegacyCqChild"
                            class="w-[40px] h-[20px] @min-[300px]:w-[160px]"
                        />
                    </view>
                    <button aria:label="shrink" on:click={move || wide.set(false)}>"Shrink"</button>
                </view>
            }
        })
        .expect("mount");

    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    let u1 = runtime.presentation_update().expect("u1");
    let s1 =
        Scene::build_cached(u1.snapshot(), vp(600.0, 300.0), &env, &paths, &mut cache).expect("s1");
    let item_id = u1.snapshot().find_label("CqItem").expect("CqItem").id();
    let legacy_child_id = u1
        .snapshot()
        .find_label("LegacyCqChild")
        .expect("LegacyCqChild")
        .id();
    assert!(
        (s1.node(item_id).unwrap().rect().width - 180.0).abs() < 0.5,
        "cross-component @container must resolve 180px inside 400px host, got {}",
        s1.node(item_id).unwrap().rect().width
    );
    assert!(
        (s1.node(legacy_child_id).unwrap().rect().width - 160.0).abs() < 0.5,
        "legacy `container` ancestor must drive cascade `@container` child, got {}",
        s1.node(legacy_child_id).unwrap().rect().width
    );

    runtime.click_label("shrink").expect("shrink");
    let u2 = runtime.presentation_update().expect("u2");
    let s2 = Scene::build_cached_with_delta(
        u2.snapshot(),
        u2.delta(),
        vp(600.0, 300.0),
        &env,
        &paths,
        &mut cache,
    )
    .expect("s2");
    assert!(
        (s2.node(item_id).unwrap().rect().width - 50.0).abs() < 0.5,
        "shrinking cross-component container to 200px must revert child to 50px, got {}",
        s2.node(item_id).unwrap().rect().width
    );
}

#[component]
fn PseudoAndDataStateProbe() -> MountResult<MountPlan> {
    css! {
        .p:enabled { background-color: #110000; }
        .p:read-write { border-color: #220000; }
        .p:optional { outline-color: #330000; }
        .p:valid { color: #440000; }
        .p:read-only { opacity: 0.75; }
        .ds[data-state="open"] { background-color: #123456; }
        .ds[data-state="custom"] { background-color: #654321; }
    }
    view! {
        <view>
            <view class="p" aria:label="PlainView" />
            <text-input class="p" aria:label="EditableInput" />
            <view class="ds" expanded={once(true)} aria:label="ProjectedOpen" />
            <view
                class="ds"
                expanded={once(true)}
                data:state="custom"
                aria:label="ExplicitCustom"
            />
        </view>
    }
}

#[test]
fn pseudo_state_gating_and_semantic_data_state_projection() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <PseudoAndDataStateProbe /> })
        .expect("mount");
    let snap = runtime.presentation().expect("snap");
    let scene = Scene::build(&snap, vp(400.0, 300.0)).expect("scene");

    let plain = scene
        .node(snap.find_label("PlainView").expect("PlainView").id())
        .expect("plain")
        .resolved_style();
    assert_eq!(
        plain.background(),
        None,
        "plain <view> must not match :enabled"
    );
    assert_eq!(
        plain.border_color(),
        None,
        "plain <view> must not match :read-write"
    );
    assert_eq!(
        plain.outline_color(),
        None,
        "plain <view> must not match :optional"
    );
    assert_eq!(
        plain.text_color(),
        None,
        "plain <view> must not match :valid"
    );
    assert!(
        (plain.opacity() - 0.75).abs() < 0.01,
        "non-editable <view> must match :read-only"
    );

    let input = scene
        .node(
            snap.find_label("EditableInput")
                .expect("EditableInput")
                .id(),
        )
        .expect("input")
        .resolved_style();
    assert_eq!(input.background(), Some(Color::Literal([0x11, 0, 0, 255])));
    assert_eq!(
        input.border_color(),
        Some(Color::Literal([0x22, 0, 0, 255]))
    );
    assert_eq!(
        input.outline_color(),
        Some(Color::Literal([0x33, 0, 0, 255]))
    );
    assert_eq!(input.text_color(), Some(Color::Literal([0x44, 0, 0, 255])));
    assert!((input.opacity() - 1.0).abs() < 0.01);

    let open = scene
        .node(
            snap.find_label("ProjectedOpen")
                .expect("ProjectedOpen")
                .id(),
        )
        .expect("open")
        .resolved_style();
    assert_eq!(
        open.background(),
        Some(Color::Literal([0x12, 0x34, 0x56, 255])),
        "expanded=true must project data-state=\"open\""
    );

    let custom = scene
        .node(
            snap.find_label("ExplicitCustom")
                .expect("ExplicitCustom")
                .id(),
        )
        .expect("custom")
        .resolved_style();
    assert_eq!(
        custom.background(),
        Some(Color::Literal([0x65, 0x43, 0x21, 255])),
        "explicit data:state=\"custom\" must override semantic projection"
    );
}

#[test]
fn decompose_2d_negative_det_with_skew_and_mid_transition_retarget_are_continuous() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            let cls = signal("[transform:scale(-1,2)_rotate(45deg)]".to_owned());
            view! {
                <view style="align-items: flex-start">
                    <button
                        aria:label="Step1"
                        on:click={move || cls.set("[transform:translateX(0px)]".to_owned())}
                    >"1"</button>
                    <button
                        aria:label="Step2"
                        on:click={move || cls.set("[transform:scale(2)]".to_owned())}
                    >"2"</button>
                    <view
                        aria:label="Reflected"
                        class={cls}
                        style="width: 100px; height: 100px; transition-property: transform; transition-duration: 200ms; transition-timing-function: linear"
                    />
                </view>
            }
        })
        .expect("mount");

    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let snap0 = runtime.presentation().expect("snap0");
    let s0 = Scene::build_cached(&snap0, vp(500.0, 500.0), &env, &paths, &mut cache).expect("s0");
    let id = snap0.find_label("Reflected").expect("Reflected").id();
    let b0 = s0.node(id).expect("n0").paint_bounds();

    // Trigger mismatched op-list transition (forces decompose_2d fallback at progress = 0.0).
    runtime.click_label("Step1").expect("step1");
    let snap1 = runtime.presentation().expect("snap1");
    let s1 = Scene::build_cached(&snap1, vp(500.0, 500.0), &env, &paths, &mut cache).expect("s1");
    let b1 = s1.node(id).expect("n1").paint_bounds();
    assert!(
        (b1.width - b0.width).abs() < 1.5 && (b1.height - b0.height).abs() < 1.5,
        "reflected skewed transform at t=0 must match Frame 0 AABB continuously: b0={b0:?} b1={b1:?}"
    );

    // Advance mid-flight (t=100ms) and retarget to a third mismatched op (`scale(2)`): must stay continuous at retarget frame!
    cache.advance(std::time::Duration::from_millis(100));
    let s_mid =
        Scene::build_cached(&snap1, vp(500.0, 500.0), &env, &paths, &mut cache).expect("s_mid");
    let b_mid = s_mid.node(id).expect("n_mid").paint_bounds();

    runtime.click_label("Step2").expect("step2");
    let snap2 = runtime.presentation().expect("snap2");
    let s_retarget = Scene::build_cached(&snap2, vp(500.0, 500.0), &env, &paths, &mut cache)
        .expect("s_retarget");
    let b_retarget = s_retarget.node(id).expect("n_retarget").paint_bounds();
    assert!(
        (b_retarget.width - b_mid.width).abs() < 2.0
            && (b_retarget.height - b_mid.height).abs() < 2.0,
        "mid-transition retarget to mismatched op must stay continuous: mid={b_mid:?} retarget={b_retarget:?}"
    );
}

#[test]
fn ancestor_display_none_hides_overlay_without_exit_animation_and_anchor_visibility_consistent() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            let hide = signal(false);
            view! {
                <view>
                    <button aria:label="Hide" on:click={move || hide.set(true)}>"Hide"</button>
                    <view class={move || if hide.get() { "hidden".to_owned() } else { "flex".to_owned() }}>
                        <overlay
                            open={true}
                            style="transition-property: opacity; transition-duration: 200ms"
                        >
                            <view style="width: 20px; height: 20px" />
                        </overlay>
                    </view>
                </view>
            }
        })
        .expect("mount");
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    let s0 = Scene::build_cached(
        &runtime.presentation().expect("p0"),
        vp(400.0, 300.0),
        &env,
        &paths,
        &mut cache,
    )
    .expect("s0");
    assert!(!s0.is_animating());

    runtime.click_label("Hide").expect("hide");
    let s1 = Scene::build_cached(
        &runtime.presentation().expect("p1"),
        vp(400.0, 300.0),
        &env,
        &paths,
        &mut cache,
    )
    .expect("s1");
    assert!(
        !s1.is_animating(),
        "ancestor display:none must hide overlay immediately without starting exit animation"
    );
    assert!(
        s1.exiting_overlay_roots().is_empty(),
        "ancestor display:none must not report exiting_overlay_roots"
    );

    // Overlay-free scene with display: none must still report AnchorVisibility::Hidden consistently.
    let mut rt2 = Runtime::with_clock(FakeClock::new());
    rt2.mount(|| {
        view! {
            <view style="display: none">
                <view aria:label="HiddenNoOverlay" style="width: 20px; height: 20px" />
            </view>
        }
    })
    .expect("mount2");
    let snap2 = rt2.presentation().expect("snap2");
    let scene2 = Scene::build(&snap2, vp(300.0, 200.0)).expect("scene2");
    let hidden_id = snap2
        .find_label("HiddenNoOverlay")
        .expect("HiddenNoOverlay")
        .id();
    assert_eq!(
        scene2.anchor_visibility(hidden_id),
        zenui_render::AnchorVisibility::Hidden
    );
}

#[component]
fn ContainerTransformCycleProbe() -> MountResult<MountPlan> {
    css! {
        .wrap { display: flex; flex-direction: column; container-type: inline-size; align-items: flex-start; }
        .driver { width: 150px; height: 20px; }
        @container (width >= 100px) { .driver { width: 300px; } }
        .target { width: 100px; height: 20px; }
        @container (width >= 250px) { .target { transform: translateX(50%); } }
    }
    view! {
        <view style="display: flex; flex-direction: column; align-items: flex-start">
            <view class="wrap">
                <view class="driver" />
                <view class="target" aria:label="Target" />
            </view>
        </view>
    }
}

#[component]
fn ContainerCursorCycleProbe() -> MountResult<MountPlan> {
    css! {
        .wrap { display: flex; flex-direction: column; container-type: inline-size; align-items: flex-start; }
        .driver { width: 150px; height: 20px; }
        @container (width >= 100px) { .driver { width: 300px; } }
        .target { width: 100px; height: 20px; }
        @container (width >= 250px) { .target { cursor: pointer; } }
    }
    view! {
        <view style="display: flex; flex-direction: column; align-items: flex-start">
            <view class="wrap">
                <view class="driver" />
                <view class="target" aria:label="CursorTarget" />
            </view>
        </view>
    }
}

#[test]
fn container_query_verifies_cascade_transform_and_cursor_fixpoint_mismatch() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <ContainerTransformCycleProbe /> })
        .expect("mount");
    let snap = runtime.presentation().expect("snap");
    let err = Scene::build(&snap, vp(600.0, 400.0))
        .expect_err("unstable @container CascadeTransform must fail fixpoint check");
    assert!(
        matches!(err, zenui_render::SceneError::SizeConditionCycle { .. }),
        "expected SizeConditionCycle, got {err:?}"
    );

    let mut rt_cursor = Runtime::with_clock(FakeClock::new());
    rt_cursor
        .mount(|| view! { <ContainerCursorCycleProbe /> })
        .expect("mount cursor");
    let snap_cursor = rt_cursor.presentation().expect("snap cursor");
    let err_cursor = Scene::build(&snap_cursor, vp(600.0, 400.0))
        .expect_err("unstable @container cursor must fail fixpoint check");
    assert!(
        matches!(
            err_cursor,
            zenui_render::SceneError::SizeConditionCycle { .. }
        ),
        "expected SizeConditionCycle for cursor, got {err_cursor:?}"
    );
}

#[test]
fn long_transition_duration_large_bezier_overshoot_and_custom_spin_duration_are_unclamped() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            let op = signal("opacity-0".to_owned());
            view! {
                <view>
                    <button
                        aria:label="FadeIn"
                        on:click={move || op.set("opacity-100".to_owned())}
                    >"FadeIn"</button>
                    <view
                        aria:label="LongTrans"
                        class={op}
                        style="transition-property: opacity; transition-duration: 120s; transition-timing-function: cubic-bezier(0, 100, 1, 100)"
                    />
                    <view
                        aria:label="SlowSpin"
                        style="--animate-spin: spin 3s linear infinite; animation: var(--animate-spin); width: 40px; height: 40px"
                    />
                </view>
            }
        })
        .expect("mount");

    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let snap0 = runtime.presentation().expect("snap0");
    let s0 = Scene::build_cached(&snap0, vp(300.0, 200.0), &env, &paths, &mut cache).expect("s0");
    let lt_id = snap0.find_label("LongTrans").expect("LongTrans").id();
    let spin_id = snap0.find_label("SlowSpin").expect("SlowSpin").id();

    let tr = s0
        .node(lt_id)
        .expect("lt")
        .resolved_style()
        .transition()
        .expect("transition");
    assert_eq!(tr.duration_millis(), 120_000);
    let (_, y1, _, y2) = tr.easing_points();
    assert!((y1 - 100.0).abs() < 1e-2 && (y2 - 100.0).abs() < 1e-2);

    // At 1s of a 3s linear spin, rotation is 120° (not 360°/0° of a hardcoded 1s spin).
    cache.advance(std::time::Duration::from_millis(1000));
    runtime.click_label("FadeIn").expect("fade in");
    let snap1 = runtime.presentation().expect("snap1");
    let s1 = Scene::build_cached(&snap1, vp(300.0, 200.0), &env, &paths, &mut cache).expect("s1");
    let spin_pb_0 = s0.node(spin_id).expect("sp0").paint_bounds();
    let spin_pb_1 = s1.node(spin_id).expect("sp1").paint_bounds();
    // 40×40 square rotated by 120° expands its AABB to ~40*(cos30+sin30) ≈ 54.64px (vs 40px at 0°/360°).
    assert!(
        spin_pb_1.width > spin_pb_0.width + 10.0,
        "3s spin at t=1s must rotate 120° (AABB expands), b0={spin_pb_0:?} b1={spin_pb_1:?}"
    );
    // Advance 90s into 120s transition: still animating (would have finished at 65.535s if clamped to u16).
    cache.advance(std::time::Duration::from_millis(90_000));
    let s2 = Scene::build_cached(&snap1, vp(300.0, 200.0), &env, &paths, &mut cache).expect("s2");
    assert!(s2.is_animating());
}

#[test]
fn mixed_px_and_percent_border_radius_transition_interpolates_smoothly() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            let rad = signal("rounded-[10px]".to_owned());
            view! {
                <view style="align-items: flex-start">
                    <button
                        aria:label="ToPct"
                        on:click={move || rad.set("rounded-[25%]".to_owned())}
                    >"ToPct"</button>
                    <view
                        aria:label="MixRad"
                        class={rad}
                        style="width: 200px; height: 200px; transition-property: border-radius; transition-duration: 200ms; transition-timing-function: linear"
                    />
                </view>
            }
        })
        .expect("mount");

    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let snap0 = runtime.presentation().expect("snap0");
    let _ = Scene::build_cached(&snap0, vp(300.0, 300.0), &env, &paths, &mut cache).expect("s0");
    let id = snap0.find_label("MixRad").expect("MixRad").id();

    runtime.click_label("ToPct").expect("to pct");
    let snap1 = runtime.presentation().expect("snap1");
    let s_start =
        Scene::build_cached(&snap1, vp(300.0, 300.0), &env, &paths, &mut cache).expect("s_start");
    let (rx0, ry0) = s_start
        .node(id)
        .expect("n0")
        .resolved_style()
        .effective_radii(200.0, 200.0);
    assert!(
        (rx0 - 10.0).abs() < 0.5 && (ry0 - 10.0).abs() < 0.5,
        "at t=0 radius must stay 10px, got ({rx0}, {ry0})"
    );

    cache.advance(std::time::Duration::from_millis(100));
    let s_mid =
        Scene::build_cached(&snap1, vp(300.0, 300.0), &env, &paths, &mut cache).expect("s_mid");
    let (rx_mid, ry_mid) = s_mid
        .node(id)
        .expect("n_mid")
        .resolved_style()
        .effective_radii(200.0, 200.0);
    assert!(
        (rx_mid - 30.0).abs() < 0.5 && (ry_mid - 30.0).abs() < 0.5,
        "at t=100ms midpoint between 10px and 25%(50px) must be 30px, got ({rx_mid}, {ry_mid})"
    );
}

#[test]
fn offscreen_element_translated_into_viewport_is_visible_and_shapes_text_and_text_input() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <view style="position: relative; width: 400px; height: 300px">
                    <text
                        aria:label="TranslatedText"
                        style="position: absolute; left: -120px; top: 10px; width: 100px; height: 30px; transform: translateX(200px); background-color: red"
                    >"VisibleAfterTranslate"</text>
                    <text-input
                        aria:label="TranslatedInput"
                        value={once("hello".to_owned())}
                        style="position: absolute; left: -120px; top: 60px; width: 100px; height: 30px; transform: translateX(200px)"
                    />
                </view>
            }
        })
        .expect("mount");
    let snap = runtime.presentation().expect("snap");
    let scene = Scene::build(&snap, vp(400.0, 300.0)).expect("scene");

    let text_id = snap
        .find_label("TranslatedText")
        .expect("TranslatedText")
        .id();
    let input_id = snap
        .find_label("TranslatedInput")
        .expect("TranslatedInput")
        .id();

    let visible_ids: Vec<_> = scene.visible_elements().map(|e| e.id()).collect();
    assert!(
        visible_ids.contains(&text_id),
        "offscreen text translated into viewport must be in scene.visible_elements()"
    );
    assert!(
        visible_ids.contains(&input_id),
        "offscreen text-input translated into viewport must be in scene.visible_elements()"
    );
    assert!(
        !scene.node(text_id).expect("text").text().is_empty(),
        "offscreen text translated into viewport must still shape text runs"
    );
    assert!(
        !scene.node(input_id).expect("input").text().is_empty(),
        "offscreen text-input translated into viewport must still shape input text runs"
    );
}

#[component]
fn FormAndRangePseudoProbe() -> MountResult<MountPlan> {
    css! {
        .f:enabled { background-color: #110000; }
        .x:optional { background-color: #220000; }
        .x:required { background-color: #440000; }
        .x:valid { border-color: #330000; }
        .x:invalid { border-color: #550000; }
        .r:in-range { background-color: #00aa00; }
        .r:out-of-range { background-color: #aa0000; }
    }
    view! {
        <view>
            <form class="f" aria:label="PlainForm" />
            <view class="x" required={false} invalid={false} aria:label="NonFieldView" />
            <view class="x" required={true} invalid={true} aria:label="NonFieldTrue" />
            <view class="r" role="slider" value="5" value-min="0" value-max="10" aria:label="InRangeSlider" />
            <view class="r" role="slider" value="15" value-min="0" value-max="10" aria:label="OutRangeSlider" />
            <view class="r" role="meter" value="5" value-min="0" value-max="10" aria:label="MeterView" />
            <view class="r" role="progressbar" value="5" value-min="0" value-max="10" aria:label="ProgressView" />
            <view class="r" value="5" value-min="0" value-max="10" aria:label="PlainValueView" />
        </view>
    }
}

#[test]
fn in_range_form_gating_base_components_tokens_and_cascade_deactivation() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <FormAndRangePseudoProbe /> })
        .expect("mount");
    let snap = runtime.presentation().expect("snap");
    let scene = Scene::build(&snap, vp(300.0, 200.0)).expect("scene");

    assert_eq!(
        scene
            .node(snap.find_label("PlainForm").expect("PlainForm").id())
            .expect("form")
            .resolved_style()
            .background(),
        None,
        "<form> must not match :enabled"
    );
    let nf = scene
        .node(snap.find_label("NonFieldView").expect("NonFieldView").id())
        .expect("nf")
        .resolved_style();
    assert_eq!(
        nf.background(),
        None,
        "non-field required=false must not match :optional"
    );
    assert_eq!(
        nf.border_color(),
        None,
        "non-field invalid=false must not match :valid"
    );
    let nf_true = scene
        .node(snap.find_label("NonFieldTrue").expect("NonFieldTrue").id())
        .expect("nf_true")
        .resolved_style();
    assert_eq!(
        nf_true.background(),
        None,
        "non-field required=true must not match :required"
    );
    assert_eq!(
        nf_true.border_color(),
        None,
        "non-field invalid=true must not match :invalid"
    );
    for non_range in ["MeterView", "ProgressView", "PlainValueView"] {
        assert_eq!(
            scene
                .node(snap.find_label(non_range).expect(non_range).id())
                .expect(non_range)
                .resolved_style()
                .background(),
            None,
            "{non_range} must not match :in-range or :out-of-range"
        );
    }
    assert_eq!(
        scene
            .node(
                snap.find_label("InRangeSlider")
                    .expect("InRangeSlider")
                    .id()
            )
            .expect("in")
            .resolved_style()
            .background(),
        Some(Color::Literal([0, 0xaa, 0, 255]))
    );
    assert_eq!(
        scene
            .node(
                snap.find_label("OutRangeSlider")
                    .expect("OutRangeSlider")
                    .id()
            )
            .expect("out")
            .resolved_style()
            .background(),
        Some(Color::Literal([0xaa, 0, 0, 255]))
    );

    // Recipe compiled class sheet in `Origin::Components` (via `PartContext::sheet`) must match its own tokens!
    let compiled = zenui_style::cascade::CompiledSheet::parse_css(
        ".recipe-box { background-color: #112233; }",
        zenui_style::cascade::CapabilityMatrix::CURRENT,
    )
    .expect("compile recipe");
    let recipe_sheet =
        zenui_style::cascade::Sheet::try_intern_compiled_class(&["recipe-box"], compiled)
            .expect("intern recipe");
    let mut rt_part = Runtime::with_clock(FakeClock::new());
    rt_part
        .mount(move || {
            let node = zenui::view::element(
                "view",
                vec![zenui::view::semantic_label("RecipeBox")],
                Vec::new(),
            );
            let ctx = zenui::view::PartContext::new().sheet(recipe_sheet);
            Ok(MountPlan::new(vec![ctx.apply_to(node)?]))
        })
        .expect("mount part");
    let snap_part = rt_part.presentation().expect("snap part");
    let scene_part = Scene::build(&snap_part, vp(200.0, 100.0)).expect("scene part");
    assert_eq!(
        scene_part
            .node(snap_part.find_label("RecipeBox").expect("RecipeBox").id())
            .expect("rb")
            .resolved_style()
            .background(),
        Some(Color::Literal([0x11, 0x22, 0x33, 255])),
        "compiled class sheet in PartContext::sheet (Origin::Components) must match its own tokens"
    );

    // Clearing the last dynamic cascade class via incremental delta must deactivate RetainedCascadeTree
    // and match a fresh Scene::build without stale cached cascade styles.
    let mut rt_deact = Runtime::with_clock(FakeClock::new());
    rt_deact
        .mount(|| {
            let cls = signal("bg-[#445566]".to_owned());
            view! {
                <view>
                    <button
                        aria:label="ClearClass"
                        on:click={move || cls.set(String::new())}
                    >"Clear"</button>
                    <view aria:label="ToggleBox" class={cls} />
                </view>
            }
        })
        .expect("mount deact");
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let u0 = rt_deact.presentation_update().expect("u0");
    let box_id = u0
        .snapshot()
        .find_label("ToggleBox")
        .expect("ToggleBox")
        .id();
    let s0 = Scene::build_cached_with_delta(
        u0.snapshot(),
        u0.delta(),
        vp(200.0, 100.0),
        &env,
        &paths,
        &mut cache,
    )
    .expect("s0");
    assert_eq!(
        s0.node(box_id).expect("b0").resolved_style().background(),
        Some(Color::Literal([0x44, 0x55, 0x66, 255]))
    );

    rt_deact.click_label("ClearClass").expect("clear");
    let u1 = rt_deact.presentation_update().expect("u1");
    let s1 = Scene::build_cached_with_delta(
        u1.snapshot(),
        u1.delta(),
        vp(200.0, 100.0),
        &env,
        &paths,
        &mut cache,
    )
    .expect("s1");
    let s1_fresh = Scene::build(u1.snapshot(), vp(200.0, 100.0)).expect("s1_fresh");
    assert_eq!(
        s1.node(box_id).expect("b1").resolved_style().background(),
        None,
        "clearing the last cascade class must clear cached background"
    );
    assert_eq!(
        s1.node(box_id).expect("b1").resolved_style().background(),
        s1_fresh
            .node(box_id)
            .expect("b1f")
            .resolved_style()
            .background(),
        "deactivated incremental scene must match fresh Scene::build"
    );

    // Static and dynamic class splitting must share the same Unicode whitespace tokenizer.
    let mut rt_ws = Runtime::with_clock(FakeClock::new());
    rt_ws
        .mount(|| {
            let dyn_cls = signal("bg-[#223344]\u{3000}opacity-50".to_owned());
            view! {
                <view>
                    <view aria:label="StaticWs" class="bg-[#223344]　opacity-50" />
                    <view aria:label="DynamicWs" class={dyn_cls} />
                </view>
            }
        })
        .expect("mount ws");
    let snap_ws = rt_ws.presentation().expect("snap ws");
    let scene_ws = Scene::build(&snap_ws, vp(200.0, 100.0)).expect("scene ws");
    let st_ws = scene_ws
        .node(snap_ws.find_label("StaticWs").expect("StaticWs").id())
        .expect("st_ws")
        .resolved_style();
    let dy_ws = scene_ws
        .node(snap_ws.find_label("DynamicWs").expect("DynamicWs").id())
        .expect("dy_ws")
        .resolved_style();
    assert_eq!(
        st_ws.background(),
        Some(Color::Literal([0x22, 0x33, 0x44, 255]))
    );
    assert_eq!(dy_ws.background(), st_ws.background());
    assert!((st_ws.opacity() - 0.5).abs() < 0.01 && (dy_ws.opacity() - 0.5).abs() < 0.01);
}

#[test]
fn iacvt_display_keeps_s01_flex_and_theme_radius_full_none_parity() {
    use zenui_style::theme::Theme;
    use zenui_style::token::{RadiusToken, RadiusValue, TokenId, TokenValue};

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <view>
                    <view
                        aria:label="IacvtDisplayBox"
                        style="display: var(--missing); gap: 10px; width: 200px"
                    >
                        <view aria:label="IacvtC1" style="width: 40px; height: 20px" />
                        <view aria:label="IacvtC2" style="width: 40px; height: 20px" />
                    </view>
                    <view class="rounded-full w-20 h-20" aria:label="LegacyFull" />
                    <view class="rounded-full bg-[#ffffff] w-20 h-20" aria:label="CascadeFull" />
                    <view class="rounded-none w-20 h-20" aria:label="LegacyNone" />
                    <view class="rounded-none bg-[#ffffff] w-20 h-20" aria:label="CascadeNone" />
                </view>
            }
        })
        .expect("mount");
    let snap = runtime.presentation().expect("snap");
    let mut theme = Theme::light();
    theme
        .set(
            TokenId::Radius(RadiusToken::Full),
            TokenValue::Radius(RadiusValue::Points(12)),
        )
        .expect("set full");
    theme
        .set(
            TokenId::Radius(RadiusToken::None),
            TokenValue::Radius(RadiusValue::Points(3)),
        )
        .expect("set none");
    let env = SceneEnv::default().with_theme(theme);
    let scene = Scene::build_with(&snap, vp(400.0, 400.0), &env, &InteractionPaths::default())
        .expect("scene");

    // IACVT `display: var(--missing)` resets to `display: block` under S02 (so flex `gap` does not apply).
    let c1 = scene
        .node(snap.find_label("IacvtC1").unwrap().id())
        .unwrap()
        .rect();
    let c2 = scene
        .node(snap.find_label("IacvtC2").unwrap().id())
        .unwrap()
        .rect();
    assert!(
        (c2.y - c1.bottom()).abs() < 0.5,
        "IACVT display must reset to block (no flex gap), got c1={c1:?}, c2={c2:?}"
    );

    let (lf_rx, lf_ry) = scene
        .node(snap.find_label("LegacyFull").unwrap().id())
        .unwrap()
        .resolved_style()
        .effective_radii(80.0, 80.0);
    let (cf_rx, cf_ry) = scene
        .node(snap.find_label("CascadeFull").unwrap().id())
        .unwrap()
        .resolved_style()
        .effective_radii(80.0, 80.0);
    assert!((lf_rx - 12.0).abs() < 0.1 && (lf_ry - 12.0).abs() < 0.1);
    assert!(
        (cf_rx - 12.0).abs() < 0.1 && (cf_ry - 12.0).abs() < 0.1,
        "cascade rounded-full must honor Theme RadiusToken::Full override (12px), got ({cf_rx}, {cf_ry})"
    );

    let (ln_rx, ln_ry) = scene
        .node(snap.find_label("LegacyNone").unwrap().id())
        .unwrap()
        .resolved_style()
        .effective_radii(80.0, 80.0);
    let (cn_rx, cn_ry) = scene
        .node(snap.find_label("CascadeNone").unwrap().id())
        .unwrap()
        .resolved_style()
        .effective_radii(80.0, 80.0);
    assert!((ln_rx - 3.0).abs() < 0.1 && (ln_ry - 3.0).abs() < 0.1);
    assert!(
        (cn_rx - 3.0).abs() < 0.1 && (cn_ry - 3.0).abs() < 0.1,
        "cascade rounded-none must honor Theme RadiusToken::None override (3px), got ({cn_rx}, {cn_ry})"
    );
}

#[test]
fn singular_transform_and_overshoot_bezier_transitions_stay_continuous_and_clamp_overlay_opacity() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            let singular_cls = signal("[transform:rotate(45deg)_scale(0,2)]".to_owned());
            let overshoot_cls = signal("[transform:translateX(0px)]".to_owned());
            let overlay_open = signal(false);
            view! {
                <view style="position: relative; width: 300px; height: 300px">
                    <button aria:label="SingularToTx" on:click={move || singular_cls.set("[transform:translateX(10px)]".to_owned())}>"S1"</button>
                    <button aria:label="SingularToTy" on:click={move || singular_cls.set("[transform:translateY(20px)]".to_owned())}>"S2"</button>
                    <button aria:label="OvershootGo" on:click={move || overshoot_cls.set("[transform:translateX(100px)]".to_owned())}>"O1"</button>
                    <button aria:label="OvershootBack" on:click={move || overshoot_cls.set("[transform:translateX(0px)]".to_owned())}>"O2"</button>
                    <button aria:label="ToggleOverlay" on:click={move || overlay_open.set(!overlay_open.get())}>"Ov"</button>
                    <view
                        aria:label="SingularBox"
                        class={singular_cls}
                        style="position: absolute; left: 50px; top: 50px; width: 100px; height: 100px; transition-property: transform; transition-duration: 200ms; transition-timing-function: linear"
                    />
                    <view
                        aria:label="OvershootBox"
                        class={overshoot_cls}
                        style="position: absolute; left: 0px; top: 0px; width: 40px; height: 40px; transition-property: transform; transition-duration: 200ms; transition-timing-function: cubic-bezier(0.34, 1.56, 0.64, 1)"
                    />
                    <overlay
                        aria:label="SpringOverlay"
                        open={overlay_open}
                        style="width: 60px; height: 40px; background-color: #224466; transition-property: opacity; transition-duration: 200ms; transition-timing-function: cubic-bezier(0.34, 1.56, 0.64, 1)"
                    />
                </view>
            }
        })
        .expect("mount");

    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let snap0 = runtime.presentation().expect("snap0");
    let sing_id = snap0.find_label("SingularBox").unwrap().id();
    let over_id = snap0.find_label("OvershootBox").unwrap().id();
    let ov_id = snap0.find_label("SpringOverlay").unwrap().id();

    let s0 = Scene::build_cached(&snap0, vp(300.0, 300.0), &env, &paths, &mut cache).expect("s0");
    let sing_b0 = s0.node(sing_id).unwrap().paint_bounds();

    // 1. Singular `rotate(45deg) scale(0, 2)` -> `translateX(10px)`: must stay continuous at t=0 and mid-flight retarget.
    runtime.click_label("SingularToTx").expect("to tx");
    let snap1 = runtime.presentation().expect("snap1");
    let s1 = Scene::build_cached(&snap1, vp(300.0, 300.0), &env, &paths, &mut cache).expect("s1");
    let sing_b1 = s1.node(sing_id).unwrap().paint_bounds();
    assert!(
        (sing_b1.width - sing_b0.width).abs() < 0.5
            && (sing_b1.height - sing_b0.height).abs() < 0.5,
        "singular transform must not jump at t=0: before={sing_b0:?}, frame0={sing_b1:?}"
    );
    cache.advance(std::time::Duration::from_millis(50));
    runtime.click_label("SingularToTy").expect("retarget ty");
    let snap1b = runtime.presentation().expect("snap1b");
    let s1b =
        Scene::build_cached(&snap1b, vp(300.0, 300.0), &env, &paths, &mut cache).expect("s1b");
    let sing_b1b = s1b.node(sing_id).unwrap().paint_bounds();
    assert!(
        (sing_b1b.width - sing_b0.width).abs() < 0.5
            && (sing_b1b.height - sing_b0.height).abs() < 0.5,
        "singular transform retarget at progress<0.5 must preserve nullspace matrix: before={sing_b0:?}, retarget={sing_b1b:?}"
    );

    // 2. Overshoot cubic-bezier(0.34, 1.56, 0.64, 1) must overshoot >100px at t=120ms and retarget continuously.
    runtime.click_label("OvershootGo").expect("overshoot go");
    let snap2 = runtime.presentation().expect("snap2");
    Scene::build_cached(&snap2, vp(300.0, 300.0), &env, &paths, &mut cache).expect("s2_start");
    cache.advance(std::time::Duration::from_millis(120));
    let s2_mid =
        Scene::build_cached(&snap2, vp(300.0, 300.0), &env, &paths, &mut cache).expect("s2_mid");
    let ov_x_mid = s2_mid.node(over_id).unwrap().paint_bounds().x;
    assert!(
        ov_x_mid > 100.5,
        "overshoot cubic-bezier must overshoot past 100px at t=120ms, got x={ov_x_mid}"
    );
    runtime
        .click_label("OvershootBack")
        .expect("overshoot back");
    let snap2b = runtime.presentation().expect("snap2b");
    let s2_retarget =
        Scene::build_cached(&snap2b, vp(300.0, 300.0), &env, &paths, &mut cache).expect("s2_ret");
    let ov_x_ret = s2_retarget.node(over_id).unwrap().paint_bounds().x;
    assert!(
        (ov_x_ret - ov_x_mid).abs() < 0.5,
        "retargeting mid-overshoot must remain continuous: before={ov_x_mid}, retarget={ov_x_ret}"
    );

    // 3. Overlay enter/exit with overshoot easing must clamp opacity strictly to [0.0, 1.0].
    runtime.click_label("ToggleOverlay").expect("open ov");
    let snap3 = runtime.presentation().expect("snap3");
    Scene::build_cached(&snap3, vp(300.0, 300.0), &env, &paths, &mut cache).expect("ov_open0");
    cache.advance(std::time::Duration::from_millis(120));
    let s3_enter =
        Scene::build_cached(&snap3, vp(300.0, 300.0), &env, &paths, &mut cache).expect("ov_enter");
    let enter_op = s3_enter.node(ov_id).unwrap().resolved_style().opacity();
    assert!(
        (0.0..=1.0).contains(&enter_op),
        "entering overlay opacity must be clamped to [0, 1], got {enter_op}"
    );
    cache.advance(std::time::Duration::from_millis(200));
    Scene::build_cached(&snap3, vp(300.0, 300.0), &env, &paths, &mut cache).expect("ov_settled");
    runtime.click_label("ToggleOverlay").expect("close ov");
    let snap4 = runtime.presentation().expect("snap4");
    Scene::build_cached(&snap4, vp(300.0, 300.0), &env, &paths, &mut cache).expect("ov_close0");
    cache.advance(std::time::Duration::from_millis(120));
    let s4_exit =
        Scene::build_cached(&snap4, vp(300.0, 300.0), &env, &paths, &mut cache).expect("ov_exit");
    assert!(s4_exit.exiting_overlay_roots().contains(&ov_id));
    let mut pc = zenui_render::PaintCache::new();
    let _ = pc.prepare(&s4_exit);
    pc.commit();
}

#[test]
fn conditional_overlay_exit_is_suppressed_when_ancestor_becomes_display_none() {
    for simultaneous in [true, false] {
        let mut runtime = Runtime::with_clock(FakeClock::new());
        runtime
            .mount(move || {
                let show_overlay = signal(true);
                let host_cls = signal("flex".to_owned());
                view! {
                    <view>
                        <button aria:label="UnmountOverlay" on:click={move || show_overlay.set(false)}>"U"</button>
                        <button aria:label="HideHost" on:click={move || host_cls.set("hidden".to_owned())}>"H"</button>
                        <button
                            aria:label="UnmountAndHide"
                            on:click={move || {
                                show_overlay.set(false);
                                host_cls.set("hidden".to_owned());
                            }}
                        >"UH"</button>
                        <view aria:label="OverlayHost" class={host_cls} style="width: 200px; height: 200px">
                            <Show when={show_overlay}>
                                <overlay
                                    aria:label="CondOverlay"
                                    open={true}
                                    style="width: 80px; height: 40px; background-color: #123456; transition-property: opacity; transition-duration: 200ms"
                                />
                            </Show>
                        </view>
                    </view>
                }
            })
            .expect("mount");

        let mut cache = SceneCache::new();
        let env = SceneEnv::default();
        let paths = InteractionPaths::default();
        let u0 = runtime.presentation_update().expect("u0");
        let ov_id = u0.snapshot().find_label("CondOverlay").unwrap().id();
        Scene::build_cached_with_delta(
            u0.snapshot(),
            u0.delta(),
            vp(300.0, 300.0),
            &env,
            &paths,
            &mut cache,
        )
        .expect("s0");

        if simultaneous {
            runtime.click_label("UnmountAndHide").expect("uh");
            let u1 = runtime.presentation_update().expect("u1");
            let s1 = Scene::build_cached_with_delta(
                u1.snapshot(),
                u1.delta(),
                vp(300.0, 300.0),
                &env,
                &paths,
                &mut cache,
            )
            .expect("s1");
            assert!(
                s1.exiting_overlay_roots().is_empty(),
                "simultaneous unmount + ancestor display:none must not start overlay exit"
            );
            assert!(
                !s1.is_animating(),
                "simultaneous unmount + ancestor display:none must not animate"
            );
            assert!(
                s1.exited_overlay_roots().contains(&ov_id),
                "simultaneous unmount + ancestor display:none must report exited overlay root"
            );
        } else {
            runtime.click_label("UnmountOverlay").expect("unmount");
            let u1 = runtime.presentation_update().expect("u1");
            let s1 = Scene::build_cached_with_delta(
                u1.snapshot(),
                u1.delta(),
                vp(300.0, 300.0),
                &env,
                &paths,
                &mut cache,
            )
            .expect("s1");
            assert!(
                s1.exiting_overlay_roots().contains(&ov_id),
                "unmounting overlay while ancestor is visible must start exit"
            );

            cache.advance(std::time::Duration::from_millis(50));
            runtime.click_label("HideHost").expect("hide host");
            let u2 = runtime.presentation_update().expect("u2");
            let s2 = Scene::build_cached_with_delta(
                u2.snapshot(),
                u2.delta(),
                vp(300.0, 300.0),
                &env,
                &paths,
                &mut cache,
            )
            .expect("s2");
            assert!(
                s2.exiting_overlay_roots().is_empty(),
                "hiding ancestor mid-exit must immediately cancel ongoing overlay exit"
            );
            assert!(
                !s2.is_animating(),
                "hiding ancestor mid-exit must stop animating"
            );
            assert!(
                s2.exited_overlay_roots().contains(&ov_id),
                "hiding ancestor mid-exit must report exited overlay root"
            );
        }
    }
}

#[test]
fn transformed_overflow_hidden_clips_in_world_space_and_zero_font_size_preserves_zero() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <view style="position: relative; width: 200px; height: 200px">
                    <view
                        aria:label="TransformedClipParent"
                        style="position: absolute; left: 1000px; top: 0px; width: 100px; height: 100px; transform: translateX(-1000px); overflow: hidden"
                    >
                        <view
                            aria:label="ClippedInnerRed"
                            style="width: 100px; height: 100px; background-color: #ff0000"
                        />
                        <view
                            aria:label="ClippedOutOfBounds"
                            style="position: absolute; left: 150px; top: 0px; width: 40px; height: 40px; background-color: #0000ff"
                        />
                    </view>
                    <text
                        aria:label="ZeroFontText"
                        style="font-size: 0px; line-height: 0"
                    >"Zero"</text>
                    <view
                        aria:label="SpinDurOnly"
                        class="animate-spin"
                        style="--animate-spin: spin 500ms linear infinite; animation: var(--animate-spin); width: 20px; height: 20px"
                    />
                </view>
            }
        })
        .expect("mount");
    let snap = runtime.presentation().expect("snap");
    let scene = Scene::build(&snap, vp(200.0, 200.0)).expect("scene");

    let parent_id = snap.find_label("TransformedClipParent").unwrap().id();
    let inner_id = snap.find_label("ClippedInnerRed").unwrap().id();
    let outside_id = snap.find_label("ClippedOutOfBounds").unwrap().id();
    let visible_ids: Vec<_> = scene.visible_elements().map(|e| e.id()).collect();
    assert!(visible_ids.contains(&parent_id));
    assert!(
        visible_ids.contains(&inner_id),
        "child inside transformed overflow:hidden shifted into viewport must be visible"
    );
    assert!(
        !visible_ids.contains(&outside_id),
        "child outside transformed overflow:hidden bounds must remain culled"
    );
    let mut paint_cache = zenui_render::PaintCache::new();
    let paint_stats = paint_cache.prepare(&scene);
    assert!(
        paint_stats.damage_area() > 0,
        "transformed clipped child shifted into viewport must produce non-empty paint damage"
    );
    paint_cache.commit();

    let zero_style = scene
        .node(snap.find_label("ZeroFontText").unwrap().id())
        .unwrap()
        .resolved_style();
    assert_eq!(zero_style.font_size(), 0.0);
    assert_eq!(zero_style.line_height(), 0.0);

    // Verify `animate-spin` + inline `animation-duration: 500ms` preserves linear easing (quarter turn = 90deg at 125ms).
    let spin_id = snap.find_label("SpinDurOnly").unwrap().id();
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    Scene::build_cached(&snap, vp(200.0, 200.0), &env, &paths, &mut cache).expect("spin0");
    cache.advance(std::time::Duration::from_millis(125));
    let s_quarter =
        Scene::build_cached(&snap, vp(200.0, 200.0), &env, &paths, &mut cache).expect("spin125");
    let pb = s_quarter.node(spin_id).unwrap().paint_bounds();
    // At exactly 90deg (linear) a 20x20 square still has a 20x20 axis-aligned AABB (unlike ease's ~28x28 at ~38deg).
    assert!(
        (pb.width - 20.0).abs() < 2.5 && (pb.height - 20.0).abs() < 2.5,
        "animate-spin with duration-only override must stay linear (90deg at quarter period), got AABB {pb:?}"
    );
}

#[component]
fn LifoInheritProbe() -> MountResult<MountPlan> {
    css! {
        .p-host {
            cursor: pointer;
            display: flex;
        }
        .p-host[data-grab="true"] {
            cursor: grab;
        }
        .c-inherit {
            cursor: inherit;
            display: inherit;
        }
        .c-inherit[data-dim="true"] {
            opacity: 0.5;
        }
    }
    let show_d1 = signal(true);
    let show_d2 = signal(true);
    let show_parent = signal(false);
    let show_child = signal(false);
    let parent_grab = signal(false);
    let child_dim = signal(false);
    view! {
        <view>
            <button aria:label="MountParent" on:click={move || { show_d2.set(false); show_parent.set(true); }}>"P"</button>
            <button aria:label="MountChild" on:click={move || { show_d1.set(false); show_child.set(true); }}>"C"</button>
            <button
                aria:label="UpdateBoth"
                on:click={move || {
                    parent_grab.set(true);
                    child_dim.set(true);
                }}
            >"U"</button>
            <Show when={show_d1}>
                <view aria:label="Dummy1" />
            </Show>
            <Show when={show_d2}>
                <view aria:label="Dummy2" />
            </Show>
            <Show when={show_parent}>
                <view
                    aria:label="InheritParent"
                    class="p-host"
                    data:grab={memo(move || if parent_grab.get() { "true".to_owned() } else { "false".to_owned() })}
                >
                    <Show when={show_child}>
                        <view
                            aria:label="InheritChild"
                            class="c-inherit"
                            data:dim={memo(move || if child_dim.get() { "true".to_owned() } else { "false".to_owned() })}
                        />
                    </Show>
                </view>
            </Show>
        </view>
    }
}

#[test]
fn incremental_cascade_delta_with_lifo_slot_reuse_resolves_parent_before_child_for_inherit() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <LifoInheritProbe /> })
        .expect("mount");

    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let u0 = runtime.presentation_update().expect("u0");
    Scene::build_cached_with_delta(
        u0.snapshot(),
        u0.delta(),
        vp(300.0, 200.0),
        &env,
        &paths,
        &mut cache,
    )
    .expect("s0");

    runtime.click_label("MountParent").expect("mount parent");
    let u1 = runtime.presentation_update().expect("u1");
    Scene::build_cached_with_delta(
        u1.snapshot(),
        u1.delta(),
        vp(300.0, 200.0),
        &env,
        &paths,
        &mut cache,
    )
    .expect("s1");

    // Variant A: insert Child with `cursor: inherit; display: inherit` under Parent (reusing earlier slot!).
    runtime.click_label("MountChild").expect("mount child");
    let u2 = runtime.presentation_update().expect("u2");
    let parent_el = u2.snapshot().find_label("InheritParent").unwrap();
    let child_el = u2.snapshot().find_label("InheritChild").unwrap();
    assert!(
        child_el.key() < parent_el.key(),
        "LIFO slot reuse must assign child.key() ({:?}) < parent.key() ({:?})",
        child_el.key(),
        parent_el.key()
    );
    let s2 = Scene::build_cached_with_delta(
        u2.snapshot(),
        u2.delta(),
        vp(300.0, 200.0),
        &env,
        &paths,
        &mut cache,
    )
    .expect("s2 incremental insert must succeed");
    let s2_fresh = Scene::build(u2.snapshot(), vp(300.0, 200.0)).expect("s2_fresh");
    assert_eq!(
        s2.node(child_el.id()).unwrap().cursor(),
        zenui_style::Cursor::Pointer
    );
    assert_eq!(
        s2.node(child_el.id()).unwrap().cursor(),
        s2_fresh.node(child_el.id()).unwrap().cursor()
    );

    // Variant B: simultaneously update Parent and Child when child.key() < parent.key().
    runtime.click_label("UpdateBoth").expect("update both");
    let u3 = runtime.presentation_update().expect("u3");
    let s3 = Scene::build_cached_with_delta(
        u3.snapshot(),
        u3.delta(),
        vp(300.0, 200.0),
        &env,
        &paths,
        &mut cache,
    )
    .expect("s3 incremental update must succeed");
    let s3_fresh = Scene::build(u3.snapshot(), vp(300.0, 200.0)).expect("s3_fresh");
    assert_eq!(
        s3.node(child_el.id()).unwrap().cursor(),
        zenui_style::Cursor::Grab
    );
    assert_eq!(
        s3.node(child_el.id()).unwrap().cursor(),
        s3_fresh.node(child_el.id()).unwrap().cursor()
    );
    assert!((s3.node(child_el.id()).unwrap().resolved_style().opacity() - 0.5).abs() < 0.01);
}

#[component]
fn ImplicitCurrentColorProbe() -> MountResult<MountPlan> {
    view! {
        <view style="width: 200px; height: 200px">
            <view aria:label="TwBorder" class="text-red-500 border" />
            <view aria:label="CssOutline" style="outline-width: 1px; outline-style: solid; color: rgb(220, 38, 38)" />
        </view>
    }
}

#[test]
fn cascade_implicit_current_color_populates_border_and_outline() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <ImplicitCurrentColorProbe /> })
        .expect("mount");
    let snap = runtime.presentation().expect("snap");
    let scene = Scene::build(&snap, vp(300.0, 300.0)).expect("scene");

    let tw_border = scene
        .node(snap.find_label("TwBorder").unwrap().id())
        .unwrap()
        .resolved_style();
    assert!(tw_border.text_color().is_some());
    assert_eq!(
        tw_border.border_color(),
        tw_border.text_color(),
        "class=\"text-red-500 border\" must resolve implicit border-color to currentColor"
    );

    let css_outline = scene
        .node(snap.find_label("CssOutline").unwrap().id())
        .unwrap()
        .resolved_style();
    assert_eq!(
        css_outline.outline_color(),
        Some(Color::Literal([220, 38, 38, 255])),
        "cascade outline without explicit outline-color must resolve to currentColor"
    );
}

#[component]
fn RevertPropagationAndMultilineProbe() -> MountResult<MountPlan> {
    css! {
        view[data-rev-imp] {
            background-color: revert-layer !important;
        }
    }
    view! {
        <view style="width: 300px; height: 300px; color: rgb(10, 20, 30)">
            <view aria:label="CompImpRevertBg" class="bg-destructive" data:rev-imp="" />
            <view aria:label="RevertedColorParent" class="text-destructive" style="color: revert">
                <view aria:label="ImplicitColorChild" />
                <view aria:label="ExplicitInheritColorChild" style="color: inherit" />
            </view>
            <text-input aria:label="PlainMultiline" multiline={true} rows={4} />
            <text-input aria:label="RevertedHeightMultiline" multiline={true} rows={4} class="h-20" style="height: revert" />
        </view>
    }
}

#[test]
fn components_important_revert_layer_reverted_parent_color_and_multiline_revert_height() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime.set_appearance(Appearance::Dark).expect("dark");
    runtime
        .mount(|| view! { <RevertPropagationAndMultilineProbe /> })
        .expect("mount");
    let snap = runtime.presentation().expect("snap");
    let scene = Scene::build(&snap, vp(400.0, 400.0)).expect("scene");

    let rev_bg = scene
        .node(snap.find_label("CompImpRevertBg").unwrap().id())
        .unwrap()
        .resolved_style();
    assert_eq!(
        rev_bg.background(),
        None,
        "Components !important revert-layer must revert bg-destructive to transparent initial background"
    );

    let parent_c = scene
        .node(snap.find_label("RevertedColorParent").unwrap().id())
        .unwrap()
        .resolved_style()
        .text_color();
    let implicit_c = scene
        .node(snap.find_label("ImplicitColorChild").unwrap().id())
        .unwrap()
        .resolved_style()
        .text_color();
    let explicit_c = scene
        .node(snap.find_label("ExplicitInheritColorChild").unwrap().id())
        .unwrap()
        .resolved_style()
        .text_color();
    assert!(parent_c.is_some());
    assert_eq!(
        implicit_c, explicit_c,
        "child implicitly inheriting parent's reverted color must match explicit color: inherit"
    );
    assert_eq!(implicit_c, parent_c);

    let plain_ml = scene
        .node(snap.find_label("PlainMultiline").unwrap().id())
        .unwrap()
        .rect()
        .height;
    let rev_ml = scene
        .node(snap.find_label("RevertedHeightMultiline").unwrap().id())
        .unwrap()
        .rect()
        .height;
    assert!(
        (plain_ml - rev_ml).abs() < 0.01,
        "reverted legacy h-20 on multiline TextInput must restore default rows height ({plain_ml}), got {rev_ml}"
    );
}

#[component]
fn SizeConditionErrorRecoveryProbe() -> MountResult<MountPlan> {
    css! {
        .cq-host {
            container-type: inline-size;
            width: 400px;
            height: 100px;
        }
        @container (min-width: 100px) {
            .cq-first {
                width: 200px;
                height: 20px;
            }
            .cq-second[data-boom="true"] {
                --d0: 12345678901234567890123456789012;
                --d1: var(--d0) var(--d0);
                --d2: var(--d1) var(--d1);
                --d3: var(--d2) var(--d2);
                --d4: var(--d3) var(--d3);
                --d5: var(--d4) var(--d4);
                --d6: var(--d5) var(--d5);
                --d7: var(--d6) var(--d6);
                --d8: var(--d7) var(--d7);
                --d9: var(--d8) var(--d8);
                --d10: var(--d9) var(--d9);
                --d11: var(--d10) var(--d10);
                --d12: var(--d11) var(--d11);
                color: var(--d12);
            }
        }
    }
    let boom = signal(true);
    view! {
        <view class="cq-host">
            <view aria:label="CqFirst" class="cq-first" />
            <view
                aria:label="CqSecond"
                class="cq-second"
                data:boom={memo(move || if boom.get() { "true".to_owned() } else { "false".to_owned() })}
            />
            <button aria:label="FixBoom" on:click={move || boom.set(false)}>"Fix"</button>
        </view>
    }
}

#[test]
fn scene_cache_recovers_cleanly_after_try_apply_fallback_and_size_condition_errors() {
    use zenui_presentation::{
        NodeId, NodeRef, PresentationDelta, PresentationSnapshot, SnapshotAttr, SnapshotElement,
        SnapshotNode, SnapshotSemantics, SnapshotValue,
    };

    let mk_id = |slot: u32| NodeId::mint(1, NodeRef::new(slot, 1).expect("nonzero gen"));

    // 路径 A：`try_apply` 移除被删节点后因 tag 变化回退 `Ok(None)`，随后全量重建失败；
    // 缓存必须被清空，后续重绘 `S1` 不得丢失已删节点。
    let mut cache_a = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let el_a = SnapshotElement::new(
        mk_id(2),
        "view",
        Vec::new(),
        None,
        SnapshotSemantics::default(),
        Vec::new(),
    );
    let el_b_v1 = SnapshotElement::new(
        mk_id(3),
        "view",
        Vec::new(),
        None,
        SnapshotSemantics::default(),
        Vec::new(),
    );
    let root_v1 = SnapshotElement::new(
        mk_id(1),
        "view",
        Vec::new(),
        None,
        SnapshotSemantics::default(),
        vec![SnapshotNode::Element(el_a), SnapshotNode::Element(el_b_v1)],
    );
    let snap1 = PresentationSnapshot::new(
        vec![SnapshotNode::Element(root_v1)],
        None,
        Appearance::Light,
        Vec::new(),
        1,
    );

    let s1 =
        Scene::build_cached_with_delta(&snap1, None, vp(300.0, 200.0), &env, &paths, &mut cache_a)
            .expect("s1");
    assert!(s1.node(mk_id(2)).is_some());

    let el_b_v2_bad = SnapshotElement::new(
        mk_id(3),
        "button",
        vec![SnapshotAttr::new(
            "slide-from",
            SnapshotValue::Text(String::from("bogus")),
        )],
        None,
        SnapshotSemantics::default(),
        Vec::new(),
    );
    let root_v2 = SnapshotElement::new(
        mk_id(1),
        "view",
        Vec::new(),
        None,
        SnapshotSemantics::default(),
        vec![SnapshotNode::Element(el_b_v2_bad)],
    );
    let snap2 = PresentationSnapshot::new(
        vec![SnapshotNode::Element(root_v2)],
        None,
        Appearance::Light,
        Vec::new(),
        2,
    );
    let delta12 = PresentationDelta::between(&snap1, &snap2).expect("contiguous delta");
    assert!(
        Scene::build_cached_with_delta(
            &snap2,
            Some(&delta12),
            vp(300.0, 200.0),
            &env,
            &paths,
            &mut cache_a,
        )
        .is_err(),
        "invalid S2 must fail full rebuild after try_apply Ok(None)"
    );
    let s1_again =
        Scene::build_cached_with_delta(&snap1, None, vp(300.0, 200.0), &env, &paths, &mut cache_a)
            .expect("s1 rebuild after failed fallback");
    assert!(
        s1_again.node(mk_id(2)).is_some(),
        "cache must not retain post-removal corrupted RetainedLayout after Ok(None) fallback failure"
    );

    // 路径 B：`resolve_size_conditions` 中途失败后必须丢弃半更新缓存，修复后 `CqFirst` 宽度正确为 200px。
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <SizeConditionErrorRecoveryProbe /> })
        .expect("mount cq");
    let mut cache_b = SceneCache::new();
    let u0 = runtime.presentation_update().expect("u0");
    assert!(
        Scene::build_cached_with_delta(
            u0.snapshot(),
            u0.delta(),
            vp(500.0, 300.0),
            &env,
            &paths,
            &mut cache_b,
        )
        .is_err(),
        "mid-loop @container expansion overflow must fail resolve_size_conditions"
    );
    runtime.click_label("FixBoom").expect("fix boom");
    let u1 = runtime.presentation_update().expect("u1");
    let recovered = Scene::build_cached_with_delta(
        u1.snapshot(),
        u1.delta(),
        vp(500.0, 300.0),
        &env,
        &paths,
        &mut cache_b,
    )
    .expect("recovered scene after fixing @container error");
    let cq_first = recovered
        .node(u1.snapshot().find_label("CqFirst").unwrap().id())
        .unwrap();
    assert!(
        (cq_first.rect().width - 200.0).abs() < 0.01,
        "CqFirst must be laid out at 200px after cache discard, got {}",
        cq_first.rect().width
    );
}

#[component]
fn CancellingTransformVisibilityProbe() -> MountResult<MountPlan> {
    view! {
        <view style="width: 100px; height: 100px; transform: translateX(200px); overflow: hidden">
            <view style="position: absolute; left: 200px; top: 0px; width: 100px; height: 100px; transform: translateX(-200px)">
                <view aria:label="CancelledDescendant" style="width: 100px; height: 100px; background-color: #ff0000">
                    <text aria:label="CancelledText">"Visible"</text>
                </view>
            </view>
        </view>
    }
}

#[test]
fn cancelling_ancestor_transforms_preserve_non_transformed_descendant_and_text_visibility() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <CancellingTransformVisibilityProbe /> })
        .expect("mount");
    let snap = runtime.presentation().expect("snap");
    let scene = Scene::build(&snap, vp(400.0, 200.0)).expect("scene");

    let desc_id = snap.find_label("CancelledDescendant").unwrap().id();
    let text_id = snap.find_label("CancelledText").unwrap().id();
    assert!(
        scene.visible_elements().any(|n| n.id() == desc_id),
        "non-transformed descendant under cancelling ancestor transforms must stay visible"
    );
    let text_node = scene.node(text_id).expect("text node");
    assert!(
        scene.visible_elements().any(|n| n.id() == text_id),
        "text container under cancelling ancestor transforms must stay visible"
    );
    assert!(
        !text_node.text().is_empty(),
        "text leaf under cancelling ancestor transforms must not be skipped during shaping"
    );
}

#[test]
fn frame2_container_font_size_change_and_container_removal_never_use_stale_facts() {
    use zenui_presentation::{
        NodeRef, PresentationSnapshot, SnapshotAttr, SnapshotSemantics, SnapshotValue,
    };
    use zenui_style::cascade::{
        CapabilityMatrix, CompiledSheet, Compose, ComposeInput, InlineDecl, Sheet, SheetRef,
    };

    let nid = |slot: u32| NodeId::mint(1, NodeRef::new(slot, 1).expect("nonzero gen"));
    let child_sheet = CompiledSheet::parse_css(
        "@container (min-width: 20em) { view[data-cq] { opacity: 0.5; } }",
        CapabilityMatrix::CURRENT,
    )
    .expect("cq");
    let mut compose = ComposeInput::new();
    compose.push_scope(SheetRef::new(
        Sheet::try_intern_compiled(child_sheet).expect("intern"),
    ));
    let child_ss = Compose::run(compose).expect("compose");

    let build_snap = |rev: u64, host_classes: &'static str| {
        let child = SnapshotElement::new(
            nid(2),
            "view",
            vec![SnapshotAttr::new(
                "data-cq",
                SnapshotValue::Text(String::new()),
            )],
            None,
            SnapshotSemantics::default(),
            Vec::new(),
        )
        .with_style_set(child_ss)
        .with_inline_decls(
            InlineDecl::parse_css("width: 20px; height: 20px", CapabilityMatrix::CURRENT)
                .expect("child size"),
        );
        let host = SnapshotElement::new(
            nid(1),
            "view",
            Vec::new(),
            None,
            SnapshotSemantics::default(),
            vec![SnapshotNode::Element(child)],
        )
        .with_style_set(crate::tw_fixture::style_set(host_classes))
        .with_inline_decls(
            InlineDecl::parse_css("width: 360px; height: 80px", CapabilityMatrix::CURRENT)
                .expect("host size"),
        );
        PresentationSnapshot::new(
            vec![SnapshotNode::Element(host)],
            None,
            Appearance::Light,
            Vec::new(),
            rev,
        )
    };

    let mut cache = SceneCache::new();
    let env = SceneEnv::default();

    // Frame 1: `@container text-2xl` (24px) => `20em = 480px > 360px` -> 未命中 (`1.0`)。
    let snap1 = build_snap(1, "@container text-2xl");
    let scene1 = Scene::build_cached(
        &snap1,
        vp(400.0, 200.0),
        &env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("frame 1");
    assert_eq!(scene1.node(nid(2)).unwrap().resolved_style().opacity(), 1.0);

    // Frame 2: 切至 `@container text-sm` (14px) => `20em <= 280px <= 360px` -> 立刻命中 (`0.5`)，无陈旧 24px 污染。
    let snap2 = build_snap(2, "@container text-sm");
    let delta12 = PresentationDelta::between(&snap1, &snap2).expect("font-size delta");
    let scene2 = Scene::build_cached_with_delta(
        &snap2,
        Some(&delta12),
        vp(400.0, 200.0),
        &env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("frame 2");
    assert_eq!(scene2.layout_stats().full_rebuilds(), 0);
    assert_eq!(
        scene2.node(nid(2)).unwrap().resolved_style().opacity(),
        0.5,
        "frame 2 font-size shrink must immediately match 20em without stale Frame 1 metrics"
    );

    // Frame 3: 移除 `container` 类 -> 立刻失配 (`1.0`)，无陈旧 `container_type` 残留。
    let snap3 = build_snap(3, "text-sm");
    let delta23 = PresentationDelta::between(&snap2, &snap3).expect("container removal delta");
    let scene3 = Scene::build_cached_with_delta(
        &snap3,
        Some(&delta23),
        vp(400.0, 200.0),
        &env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("frame 3");
    assert_eq!(scene3.layout_stats().full_rebuilds(), 0);
    assert_eq!(
        scene3.node(nid(2)).unwrap().resolved_style().opacity(),
        1.0,
        "frame 3 container removal must immediately clear derived container_type"
    );
}

#[test]
fn nested_container_font_size_update_in_second_layout_pass_and_cached_refresh() {
    use zenui_presentation::{
        NodeRef, PresentationSnapshot, SnapshotAttr, SnapshotSemantics, SnapshotValue,
    };
    use zenui_style::cascade::{
        CapabilityMatrix, CompiledSheet, Compose, ComposeInput, InlineDecl, Sheet, SheetRef,
    };

    let nid = |slot: u32| NodeId::mint(1, NodeRef::new(slot, 1).expect("nonzero gen"));
    let make_ss = |css: &str| {
        let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::CURRENT).expect("css");
        let mut compose = ComposeInput::new();
        compose.push_scope(SheetRef::new(
            Sheet::try_intern_compiled(sheet).expect("intern"),
        ));
        Compose::run(compose).expect("compose")
    };

    let middle_ss = make_ss(
        "view { container-type: inline-size; }
         @container (min-width: 400px) { view[data-mid] { font-size: 24px; } }
         @media (prefers-color-scheme: dark) {
             @container (min-width: 400px) { view[data-mid] { font-size: 16px; } }
         }",
    );
    let inner_ss = make_ss(
        "@container (min-width: 10em) { view[data-in] { background-color: #00aa00; } }
         @container (min-width: 15em) { view[data-in] { background-color: #aa0000; } }",
    );

    let build_snap = |rev: u64, appearance: Appearance| {
        let inner = SnapshotElement::new(
            nid(3),
            "view",
            vec![SnapshotAttr::new(
                "data-in",
                SnapshotValue::Text(String::new()),
            )],
            None,
            SnapshotSemantics::default(),
            Vec::new(),
        )
        .with_style_set(inner_ss)
        .with_inline_decls(
            InlineDecl::parse_css("width: 20px; height: 20px", CapabilityMatrix::CURRENT)
                .expect("inner"),
        );
        let middle = SnapshotElement::new(
            nid(2),
            "view",
            vec![SnapshotAttr::new(
                "data-mid",
                SnapshotValue::Text(String::new()),
            )],
            None,
            SnapshotSemantics::default(),
            vec![SnapshotNode::Element(inner)],
        )
        .with_style_set(middle_ss)
        .with_inline_decls(
            InlineDecl::parse_css("width: 300px; height: 60px", CapabilityMatrix::CURRENT)
                .expect("middle"),
        );
        let outer = SnapshotElement::new(
            nid(1),
            "view",
            Vec::new(),
            None,
            SnapshotSemantics::default(),
            vec![SnapshotNode::Element(middle)],
        )
        .with_inline_decls(
            InlineDecl::parse_css(
                "container-type: inline-size; width: 500px; height: 100px",
                CapabilityMatrix::CURRENT,
            )
            .expect("outer"),
        );
        PresentationSnapshot::new(
            vec![SnapshotNode::Element(outer)],
            None,
            appearance,
            Vec::new(),
            rev,
        )
    };

    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let snap1 = build_snap(1, Appearance::Light);
    let scene1 = Scene::build_cached(
        &snap1,
        vp(600.0, 200.0),
        &env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("nested frame 1");
    assert_eq!(
        scene1.node(nid(3)).unwrap().resolved_style().background(),
        Some(Color::Literal([0x00, 0xaa, 0x00, 255])),
        "inner container query must observe middle container's Pass-2 updated 24px font-size"
    );

    // Frame 2 切换至深色模式：中间容器在 `@container (min-width: 400px)` 内字号由 24px 降为 16px，
    // 内层 `15em = 240px <= 300px` 必须立刻翻转命中 `#aa0000`（且保持增量刷新零全量重建）。
    let snap2 = build_snap(2, Appearance::Dark);
    let delta = PresentationDelta::between(&snap1, &snap2).expect("nested dark delta");
    let scene2 = Scene::build_cached_with_delta(
        &snap2,
        Some(&delta),
        vp(600.0, 200.0),
        &env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("nested frame 2");
    assert_eq!(scene2.layout_stats().full_rebuilds(), 0);
    assert_eq!(
        scene2.node(nid(3)).unwrap().resolved_style().background(),
        Some(Color::Literal([0xaa, 0x00, 0x00, 255])),
        "nested container query must observe Frame 2 middle font-size flip to 16px"
    );
}

#[test]
fn escaped_container_names_match_and_avoid_false_positives_across_cached_refresh() {
    use zenui_presentation::{
        NodeRef, PresentationSnapshot, SnapshotAttr, SnapshotSemantics, SnapshotValue,
    };
    use zenui_style::cascade::{
        CapabilityMatrix, CompiledSheet, Compose, ComposeInput, InlineDecl, Sheet, SheetRef,
    };

    let nid = |slot: u32| NodeId::mint(1, NodeRef::new(slot, 1).expect("nonzero gen"));
    let make_ss = |css: &str| {
        let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::CURRENT).expect("css");
        let mut compose = ComposeInput::new();
        compose.push_scope(SheetRef::new(
            Sheet::try_intern_compiled(sheet).expect("intern"),
        ));
        Compose::run(compose).expect("compose")
    };

    for (host_decl, child_css, label) in [
        (
            r"container-type: inline-size; container-name: \31 card; width: 300px; height: 100px",
            r"@container \31 card (min-width: 200px) { view[data-cq] { opacity: 0.5; } }
              @container card (min-width: 200px) { view[data-cq] { z-index: 9; } }",
            r"hex-escaped \31 card",
        ),
        (
            r"container-type: inline-size; container-name: Foo\ Bar; width: 300px; height: 100px",
            r"@container Foo\ Bar (min-width: 200px) { view[data-cq] { opacity: 0.5; } }
              @container Bar (min-width: 200px) { view[data-cq] { z-index: 9; } }",
            r"space-escaped Foo\ Bar",
        ),
        (
            r"container-type: inline-size; container-name: foo \31 card; width: 300px; height: 100px",
            r"@container foo (min-width: 200px) { view[data-cq] { opacity: 0.5; } }
              @container \31 card (min-width: 200px) { view[data-cq] { background-color: rgb(12, 34, 56); } }
              @container card (min-width: 200px) { view[data-cq] { z-index: 9; } }",
            r"multi-name mixed foo \31 card",
        ),
    ] {
        let child_ss = make_ss(child_css);
        let host_decls = InlineDecl::parse_css(host_decl, CapabilityMatrix::CURRENT).expect("host");
        let renamed_decls = InlineDecl::parse_css(
            "container-type: inline-size; container-name: renamed; width: 300px; height: 100px",
            CapabilityMatrix::CURRENT,
        )
        .expect("renamed host");
        let build_snap = |rev: u64, appearance: Appearance, decls: &[InlineDecl]| {
            let child = SnapshotElement::new(
                nid(2),
                "view",
                vec![SnapshotAttr::new(
                    "data-cq",
                    SnapshotValue::Text(String::new()),
                )],
                None,
                SnapshotSemantics::default(),
                Vec::new(),
            )
            .with_style_set(child_ss)
            .with_inline_decls(
                InlineDecl::parse_css("width: 20px; height: 20px", CapabilityMatrix::CURRENT)
                    .expect("child"),
            );
            let host = SnapshotElement::new(
                nid(1),
                "view",
                Vec::new(),
                None,
                SnapshotSemantics::default(),
                vec![SnapshotNode::Element(child)],
            )
            .with_inline_decls(decls.to_vec());
            PresentationSnapshot::new(
                vec![SnapshotNode::Element(host)],
                None,
                appearance,
                Vec::new(),
                rev,
            )
        };

        let mut cache = SceneCache::new();
        let env = SceneEnv::default();
        let snap1 = build_snap(1, Appearance::Light, &host_decls);
        let scene1 = Scene::build_cached(
            &snap1,
            vp(400.0, 200.0),
            &env,
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("frame 1");
        let n1 = scene1.node(nid(2)).unwrap().resolved_style();
        assert_eq!(
            n1.opacity(),
            0.5,
            "{label}: frame 1 exact escaped name must match"
        );
        assert_eq!(
            n1.z_index(),
            None,
            "{label}: frame 1 split suffix must not false-positive"
        );
        if label.starts_with("multi-name") {
            assert_eq!(
                n1.background(),
                Some(zenui::style::Color::Literal([12, 34, 56, 255])),
                "{label}: frame 1 second escaped name must also match"
            );
        }

        let snap2 = build_snap(2, Appearance::Dark, &host_decls);
        let delta = PresentationDelta::between(&snap1, &snap2).expect("appearance delta");
        let scene2 = Scene::build_cached_with_delta(
            &snap2,
            Some(&delta),
            vp(400.0, 200.0),
            &env,
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("frame 2");
        assert_eq!(scene2.layout_stats().full_rebuilds(), 0);
        let n2 = scene2.node(nid(2)).unwrap().resolved_style();
        assert_eq!(
            n2.opacity(),
            0.5,
            "{label}: frame 2 exact escaped name must match"
        );
        assert_eq!(
            n2.z_index(),
            None,
            "{label}: frame 2 split suffix must not false-positive"
        );
        if label.starts_with("multi-name") {
            assert_eq!(
                n2.background(),
                Some(zenui::style::Color::Literal([12, 34, 56, 255])),
                "{label}: frame 2 second escaped name must also match"
            );
        }

        // Frame 3：修改容器名称后，保留刷新必须同步失效旧具名命中。
        let snap3 = build_snap(3, Appearance::Dark, &renamed_decls);
        let delta3 = PresentationDelta::between(&snap2, &snap3).expect("rename delta");
        let scene3 = Scene::build_cached_with_delta(
            &snap3,
            Some(&delta3),
            vp(400.0, 200.0),
            &env,
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("frame 3");
        assert_eq!(scene3.layout_stats().full_rebuilds(), 0);
        let n3 = scene3.node(nid(2)).unwrap().resolved_style();
        assert_eq!(
            n3.opacity(),
            1.0,
            "{label}: frame 3 renamed container must clear previous match"
        );
        assert_eq!(
            n3.background(),
            None,
            "{label}: frame 3 renamed container must clear second-name match"
        );
    }
}

#[test]
fn incomplete_custom_theme_reports_missing_style_token_for_new_engine_classes() {
    use zenui::style::theme::Theme;
    use zenui::style::token::{ColorToken, TokenId, TokenValue};
    use zenui_render::SceneError;

    let mut theme = Theme::empty();
    for descriptor in ColorToken::tokens() {
        if descriptor.id() != TokenId::Color(ColorToken::Success) {
            theme
                .set(descriptor.id(), TokenValue::Color([1, 2, 3, 255]))
                .expect("set color token");
        }
    }
    let env = SceneEnv::default().with_theme(theme);

    // 1. 动态新引擎 `bg-success`、`bg-success/50` 与原始 `style="background-color: var(--color-success)"`
    //    以及子节点消费缺失语义色时，均必须返回显式 `SceneError::MissingStyleToken(ColorToken::Success)`。
    {
        let mut app = Runtime::new();
        app.mount(|| view! { <view aria:label="dyn" class={once("bg-success")} /> })
            .expect("mount");
        let snap = app.presentation().expect("snap");
        let node = snap.find_label("dyn").expect("dyn").id();
        assert_eq!(
            Scene::build_with(&snap, vp(400.0, 300.0), &env, &InteractionPaths::default())
                .unwrap_err(),
            SceneError::MissingStyleToken {
                node,
                token: TokenId::Color(ColorToken::Success),
            }
        );
    }
    {
        let mut app = Runtime::new();
        app.mount(|| view! { <view aria:label="alpha" class={once("bg-success/50")} /> })
            .expect("mount");
        let snap = app.presentation().expect("snap");
        let node = snap.find_label("alpha").expect("alpha").id();
        assert_eq!(
            Scene::build_with(&snap, vp(400.0, 300.0), &env, &InteractionPaths::default())
                .unwrap_err(),
            SceneError::MissingStyleToken {
                node,
                token: TokenId::Color(ColorToken::Success),
            }
        );
    }
    {
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view aria:label="parent">
                    <view aria:label="child" style="background-color: var(--color-success)" />
                </view>
            }
        })
        .expect("mount");
        let snap = app.presentation().expect("snap");
        let child = snap.find_label("child").expect("child").id();
        assert_eq!(
            Scene::build_with(&snap, vp(400.0, 300.0), &env, &InteractionPaths::default())
                .unwrap_err(),
            SceneError::MissingStyleToken {
                node: child,
                token: TokenId::Color(ColorToken::Success),
            }
        );
    }

    // 2. 条件规则未激活不报错；悬停激活后报 `MissingStyleToken`。
    {
        let mut app = Runtime::new();
        app.mount(|| view! { <view aria:label="cond" class={once("hover:bg-success")} /> })
            .expect("mount");
        let snap = app.presentation().expect("snap");
        let node = snap.find_label("cond").expect("cond").id();
        assert!(
            Scene::build_with(&snap, vp(400.0, 300.0), &env, &InteractionPaths::default()).is_ok(),
            "inactive hover:bg-success must not fail"
        );
        let hovered = InteractionPaths::new(vec![node], Vec::new(), Vec::new(), 1);
        assert_eq!(
            Scene::build_with(&snap, vp(400.0, 300.0), &env, &hovered).unwrap_err(),
            SceneError::MissingStyleToken {
                node,
                token: TokenId::Color(ColorToken::Success),
            }
        );
    }

    // 3. 负控：同一不完整主题下，作者覆写 `--color-success`、带回退 `var(--color-success, ...)`、
    //    以及普通未定义作者变量 `var(--missing-author-only)`（标准 CSS IACVT）均正常构建。
    {
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view>
                    <view
                        aria:label="override"
                        style="--color-success: rgb(11, 22, 33)"
                        class={once("bg-success")}
                    />
                    <view
                        aria:label="fallback"
                        style="background-color: var(--color-success, rgb(9, 80, 120))"
                    />
                    <view
                        aria:label="iacvt"
                        style="background-color: var(--missing-author-only)"
                    />
                </view>
            }
        })
        .expect("mount");
        let snap = app.presentation().expect("snap");
        let scene = Scene::build_with(&snap, vp(400.0, 300.0), &env, &InteractionPaths::default())
            .expect("author override, var() fallback, and author IACVT must all succeed");
        let ov = snap.find_label("override").unwrap().id();
        let fb = snap.find_label("fallback").unwrap().id();
        let ia = snap.find_label("iacvt").unwrap().id();
        assert_eq!(
            scene.node(ov).unwrap().resolved_style().background(),
            Some(zenui::style::Color::Literal([11, 22, 33, 255]))
        );
        assert_eq!(
            scene.node(fb).unwrap().resolved_style().background(),
            Some(zenui::style::Color::Literal([9, 80, 120, 255]))
        );
        assert_eq!(
            scene.node(ia).unwrap().resolved_style().background(),
            Some(zenui::style::Color::Literal([0, 0, 0, 0]))
        );
    }

    // 4. 静态宏路径新引擎 `class="bg-success/50"`、类型化 inline `style:background={Color::Token(Success)}`、
    //    以及父级 `style="--color-success: revert-layer"` 下子节点消费均必须报 `MissingStyleToken(Success)`，
    //    而父级显式 `style="--color-success: initial"` 保留作者 IACVT。
    {
        let mut app = Runtime::new();
        app.mount(|| view! { <view aria:label="static_alpha" class="bg-success/50" /> })
            .expect("mount");
        let snap = app.presentation().expect("snap");
        let node = snap.find_label("static_alpha").unwrap().id();
        assert_eq!(
            Scene::build_with(&snap, vp(400.0, 300.0), &env, &InteractionPaths::default())
                .unwrap_err(),
            SceneError::MissingStyleToken {
                node,
                token: TokenId::Color(ColorToken::Success),
            }
        );
    }
    {
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view
                    aria:label="typed_inline"
                    class="p-[7px]"
                    style:background={once(zenui::style::Color::Token(ColorToken::Success))}
                />
            }
        })
        .expect("mount");
        let snap = app.presentation().expect("snap");
        let node = snap.find_label("typed_inline").unwrap().id();
        assert_eq!(
            Scene::build_with(&snap, vp(400.0, 300.0), &env, &InteractionPaths::default())
                .unwrap_err(),
            SceneError::MissingStyleToken {
                node,
                token: TokenId::Color(ColorToken::Success),
            }
        );
    }
    {
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view aria:label="rev_parent" style="--color-success: revert-layer">
                    <view aria:label="rev_child" class={once("bg-success")} />
                </view>
            }
        })
        .expect("mount");
        let snap = app.presentation().expect("snap");
        let child = snap.find_label("rev_child").unwrap().id();
        assert_eq!(
            Scene::build_with(&snap, vp(400.0, 300.0), &env, &InteractionPaths::default())
                .unwrap_err(),
            SceneError::MissingStyleToken {
                node: child,
                token: TokenId::Color(ColorToken::Success),
            }
        );
    }
    {
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view aria:label="init_parent" style="--color-success: initial">
                    <view aria:label="init_child" class={once("bg-success")} />
                </view>
            }
        })
        .expect("mount");
        let snap = app.presentation().expect("snap");
        let scene = Scene::build_with(&snap, vp(400.0, 300.0), &env, &InteractionPaths::default())
            .expect("explicit parent initial preserves IACVT");
        let child = snap.find_label("init_child").unwrap().id();
        assert_eq!(
            scene.node(child).unwrap().resolved_style().background(),
            Some(zenui::style::Color::Literal([0, 0, 0, 0]))
        );
    }

    // 5. 主题投影 `--shadow-sm` 引用缺失 `ColorToken::Shadow` 时，父→子→孙继承链（含 fast_inherited_only
    //    与非 fast 本地变量路径）都必须报 `MissingStyleToken(Shadow)`，且局部覆写/回退/根覆写均正常通过。
    {
        use zenui::style::token::{ShadowToken, ShadowValue};

        let mut shadow_theme = Theme::empty();
        for descriptor in ColorToken::tokens() {
            if descriptor.id() != TokenId::Color(ColorToken::Shadow) {
                shadow_theme
                    .set(descriptor.id(), TokenValue::Color([1, 2, 3, 255]))
                    .expect("set color");
            }
        }
        shadow_theme
            .set(
                TokenId::Shadow(ShadowToken::Small),
                TokenValue::Shadow(ShadowValue::new(0, 1, 2, 0, ColorToken::Shadow)),
            )
            .expect("set shadow.sm");
        let shadow_env = SceneEnv::default().with_theme(shadow_theme);

        // 5a. 孙节点（经过无声明父节点 fast_inherited_only 透传）消费 `var(--shadow-sm)`。
        let mut app = Runtime::new();
        app.mount(|| {
            view! {
                <view aria:label="root">
                    <view aria:label="mid">
                        <view aria:label="leaf" style="box-shadow: var(--shadow-sm)" />
                    </view>
                </view>
            }
        })
        .expect("mount");
        let snap = app.presentation().expect("snap");
        let leaf = snap.find_label("leaf").unwrap().id();
        assert_eq!(
            Scene::build_with(
                &snap,
                vp(400.0, 300.0),
                &shadow_env,
                &InteractionPaths::default()
            )
            .unwrap_err(),
            SceneError::MissingStyleToken {
                node: leaf,
                token: TokenId::Color(ColorToken::Shadow),
            }
        );

        // 5b. 子节点含本地自定义属性（非 fast_inherited_only）消费 `var(--shadow-sm)`。
        let mut app2 = Runtime::new();
        app2.mount(|| {
            view! {
                <view aria:label="root2">
                    <view
                        aria:label="child2"
                        style="--x: var(--shadow-sm); box-shadow: var(--x)"
                    />
                </view>
            }
        })
        .expect("mount");
        let snap2 = app2.presentation().expect("snap2");
        let child2 = snap2.find_label("child2").unwrap().id();
        assert_eq!(
            Scene::build_with(
                &snap2,
                vp(400.0, 300.0),
                &shadow_env,
                &InteractionPaths::default()
            )
            .unwrap_err(),
            SceneError::MissingStyleToken {
                node: child2,
                token: TokenId::Color(ColorToken::Shadow),
            }
        );

        // 5c. 负控：子节点覆写 `--shadow-sm`、`var(--shadow-sm, fallback)`、以及根覆写 `--color-shadow` 均通过。
        let mut app3 = Runtime::new();
        app3.mount(|| {
            view! {
                <view aria:label="root3">
                    <view
                        aria:label="ov_shadow"
                        style="--shadow-sm: 0px 2px 4px 0px rgb(10, 20, 30); box-shadow: var(--shadow-sm)"
                    />
                    <view
                        aria:label="fb_shadow"
                        style="box-shadow: var(--shadow-sm, 0px 2px 4px 0px rgb(40, 50, 60))"
                    />
                </view>
            }
        })
        .expect("mount");
        let snap3 = app3.presentation().expect("snap3");
        let scene3 = Scene::build_with(
            &snap3,
            vp(400.0, 300.0),
            &shadow_env,
            &InteractionPaths::default(),
        )
        .expect("override and fallback shadow must succeed");
        let ov3 = snap3.find_label("ov_shadow").unwrap().id();
        let fb3 = snap3.find_label("fb_shadow").unwrap().id();
        assert_eq!(
            scene3
                .node(ov3)
                .unwrap()
                .resolved_style()
                .shadow()
                .map(|s| s.color()),
            Some([10, 20, 30, 255])
        );
        assert_eq!(
            scene3
                .node(fb3)
                .unwrap()
                .resolved_style()
                .shadow()
                .map(|s| s.color()),
            Some([40, 50, 60, 255])
        );

        let mut app4 = Runtime::new();
        app4.mount(|| {
            view! {
                <view aria:label="root4" style="--color-shadow: rgb(70, 80, 90)">
                    <view aria:label="child4" style="box-shadow: var(--shadow-sm)" />
                </view>
            }
        })
        .expect("mount");
        let snap4 = app4.presentation().expect("snap4");
        let scene4 = Scene::build_with(
            &snap4,
            vp(400.0, 300.0),
            &shadow_env,
            &InteractionPaths::default(),
        )
        .expect("root --color-shadow override must satisfy inherited --shadow-sm");
        let child4 = snap4.find_label("child4").unwrap().id();
        assert_eq!(
            scene4
                .node(child4)
                .unwrap()
                .resolved_style()
                .shadow()
                .map(|s| s.color()),
            Some([70, 80, 90, 255])
        );
    }
}
