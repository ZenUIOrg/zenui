//! S01 PR 4 增量样式失效、1,000 节点计数器门禁、窗口化逻辑行位、
//! 随机差分对拍与悬停布局两遍收敛集成测试。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui_demo::{TodoFilter, TodoRow, TodoStore};
use zenui_render::{
    HoverConvergence, HoverConvergenceKey, InteractionPaths, Point, Scene, SceneCache, SceneEnv,
    Viewport,
};

fn vp(width: f32, height: f32) -> Viewport {
    Viewport::new(width, height, 1.0).expect("viewport")
}

/// 断言增量构建场景与全量 `Scene::build_with` 在所有元素几何、解析样式与文本 run 上逐节点一致。
fn assert_scene_matches_fresh(
    incremental: &Scene,
    snapshot: &PresentationSnapshot,
    viewport: Viewport,
    env: &SceneEnv,
    paths: &InteractionPaths,
    label: &str,
) {
    let fresh = Scene::build_with(snapshot, viewport, env, paths).expect("fresh oracle scene");
    assert_eq!(
        incremental.elements().len(),
        fresh.elements().len(),
        "{label}: element count mismatch"
    );
    for (inc_el, fresh_el) in incremental.elements().iter().zip(fresh.elements().iter()) {
        assert_eq!(
            inc_el.id(),
            fresh_el.id(),
            "{label}: element id order mismatch"
        );
        assert_eq!(
            inc_el.rect(),
            fresh_el.rect(),
            "{label}: rect mismatch on {:?}",
            inc_el.id()
        );
        assert_eq!(
            inc_el.resolved_style(),
            fresh_el.resolved_style(),
            "{label}: resolved_style mismatch on {:?}",
            inc_el.id()
        );
        assert_eq!(
            inc_el.text().len(),
            fresh_el.text().len(),
            "{label}: text run count mismatch on {:?}",
            inc_el.id()
        );
        for (a, b) in inc_el.text().iter().zip(fresh_el.text().iter()) {
            assert_eq!(
                a.font_size().to_bits(),
                b.font_size().to_bits(),
                "{label}: text run font_size mismatch on {:?}",
                inc_el.id()
            );
            assert_eq!(
                a.baseline().to_bits(),
                b.baseline().to_bits(),
                "{label}: text run baseline mismatch on {:?}",
                inc_el.id()
            );
            assert_eq!(
                a.glyphs().len(),
                b.glyphs().len(),
                "{label}: text run glyph count mismatch on {:?}",
                inc_el.id()
            );
        }
    }
}

/// 沿着 `PresentationSnapshot` 构造从目标节点到根的交互路径（最深节点在前）。
fn path_to_root(snapshot: &PresentationSnapshot, target: Option<NodeId>) -> Vec<NodeId> {
    fn find(node: &SnapshotNode, target: NodeId, out: &mut Vec<NodeId>) -> bool {
        let SnapshotNode::Element(el) = node else {
            return false;
        };
        out.push(el.id());
        if el.id() == target || el.children().any(|c| find(c, target, out)) {
            return true;
        }
        out.pop();
        false
    }
    let Some(target) = target else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if snapshot.roots().iter().any(|r| find(r, target, &mut out)) {
        out.reverse();
        out
    } else {
        Vec::new()
    }
}

#[test]
fn surface_1k_leaf_hover_resolves_constant_styles_and_zero_relayout() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        let store = TodoStore::new();
        let rows = {
            let store = store.clone();
            memo(move || store.rows(TodoFilter::All))
        };
        let seed_store = store.clone();
        view! {
            <view class="flex flex-col">
                <button
                    aria:label="seed"
                    on:click={move || {
                        let _ = seed_store.insert_batch((0..1_000).map(|i| format!("item-{i}")));
                    }}
                >"Seed"</button>
                <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                    {move |row: RowView<TodoRow>| {
                        let label = row.get().title.clone();
                        view! {
                            <view
                                aria:label={once(label)}
                                class="w-[120px] h-[20px] bg-[#111111] hover:bg-[#ff0000]"
                            />
                        }
                    }}
                </For>
            </view>
        }
    })
    .expect("mount");
    app.click_label("seed").expect("seed 1000 items");
    let snapshot = app.presentation().expect("snapshot");
    let item_500 = snapshot.find_label("item-500").expect("item-500").id();
    let item_501 = snapshot.find_label("item-501").expect("item-501").id();

    let viewport = vp(600.0, 600.0);
    let base_env = SceneEnv::default();
    let mut cache = SceneCache::new();
    let s0 = Scene::build_cached(
        &snapshot,
        viewport,
        &base_env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("frame 1");
    assert_eq!(s0.layout_stats().full_rebuilds(), 1);
    assert!(s0.layout_stats().styles_resolved() >= 1_000);

    // 悬停第 500 项：对称差集仅脏节点 500，styles_resolved 必须为 O(1) 且零重排。
    let env_500 = base_env.clone().with_hovered(Some(item_500));
    let paths_500 =
        InteractionPaths::new(path_to_root(&snapshot, Some(item_500)), vec![], vec![], 1);
    let s1 = Scene::build_cached(&snapshot, viewport, &env_500, &paths_500, &mut cache)
        .expect("hover 500");
    assert_eq!(s1.layout_stats().full_rebuilds(), 0);
    assert_eq!(s1.layout_stats().nodes_recomputed(), 0);
    assert_eq!(
        s1.layout_stats().styles_resolved(),
        1,
        "hovering one leaf in a 1,000-node surface must resolve only that leaf"
    );
    assert_eq!(
        s1.node(item_500)
            .expect("500")
            .resolved_style()
            .background(),
        Some(Color::Literal([0xff, 0x00, 0x00, 255]))
    );
    assert_scene_matches_fresh(&s1, &snapshot, viewport, &env_500, &paths_500, "hover 500");

    // 从第 500 项移动到第 501 项：对称差集恰好为两项。
    let env_501 = base_env.clone().with_hovered(Some(item_501));
    let paths_501 =
        InteractionPaths::new(path_to_root(&snapshot, Some(item_501)), vec![], vec![], 2);
    let s2 = Scene::build_cached(&snapshot, viewport, &env_501, &paths_501, &mut cache)
        .expect("hover 501");
    assert_eq!(s2.layout_stats().full_rebuilds(), 0);
    assert_eq!(s2.layout_stats().nodes_recomputed(), 0);
    assert_eq!(
        s2.layout_stats().styles_resolved(),
        2,
        "moving hover between two leaves must resolve exactly 2 nodes"
    );
    assert_scene_matches_fresh(&s2, &snapshot, viewport, &env_501, &paths_501, "hover 501");
}

#[test]
fn surface_1k_group_peer_and_has_invalidate_only_affected_cluster() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        let store = TodoStore::new();
        let rows = {
            let store = store.clone();
            memo(move || store.rows(TodoFilter::All))
        };
        let seed_store = store.clone();
        let row_store = store.clone();
        view! {
            <view class="flex flex-col">
                <button
                    aria:label="seed"
                    on:click={move || {
                        let _ = seed_store.insert_batch((0..200).map(|i| format!("grp-{i}")));
                    }}
                >"Seed"</button>
                <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                    {move |row: RowView<TodoRow>| {
                        let id = row.id();
                        let name = row.get().title.clone();
                        let checked = row_store.completed(id);
                        let toggle_store = row_store.clone();
                        view! {
                            <view
                                aria:label={once(format!("{name}-root"))}
                                class="group flex flex-row bg-[#101010] has-[:checked]:bg-[#004400]"
                            >
                                <checkbox
                                    aria:label={once(format!("{name}-cb"))}
                                    class="peer"
                                    checked={checked}
                                    on:change={move |done: bool| {
                                        let _ = toggle_store.set_completed(id, done);
                                    }}
                                />
                                <view
                                    aria:label={once(format!("{name}-c1"))}
                                    class="w-[20px] h-[20px] bg-[#202020] group-hover:bg-[#ff0000] peer-checked:bg-[#0000ff]"
                                />
                                <view
                                    aria:label={once(format!("{name}-c2"))}
                                    class="w-[20px] h-[20px] bg-[#202020] group-hover:bg-[#00ff00]"
                                />
                                <view
                                    aria:label={once(format!("{name}-c3"))}
                                    class="w-[20px] h-[20px] bg-[#202020] group-hover:bg-[#ffff00]"
                                />
                            </view>
                        }
                    }}
                </For>
            </view>
        }
    })
    .expect("mount");
    app.click_label("seed")
        .expect("seed 200 groups (1000+ nodes)");
    let update0 = app.presentation_update().expect("update0");
    let snap0 = update0.snapshot();
    let grp100_root = snap0.find_label("grp-100-root").expect("grp-100-root").id();
    let grp100_cb = snap0.find_label("grp-100-cb").expect("grp-100-cb").id();
    let grp100_c1 = snap0.find_label("grp-100-c1").expect("grp-100-c1").id();
    let grp100_c2 = snap0.find_label("grp-100-c2").expect("grp-100-c2").id();

    let viewport = vp(600.0, 600.0);
    let base_env = SceneEnv::default();
    let mut cache = SceneCache::new();
    let _ = Scene::build_cached_with_delta(
        snap0,
        update0.delta(),
        viewport,
        &base_env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("frame 1");

    // 1. 悬停 grp-100-root：仅命中该组下 3 个 group-hover 子节点，不波及其他 199 个组。
    let env_hover = base_env.clone().with_hovered(Some(grp100_root));
    let paths_hover =
        InteractionPaths::new(path_to_root(snap0, Some(grp100_root)), vec![], vec![], 1);
    let s_hover = Scene::build_cached(snap0, viewport, &env_hover, &paths_hover, &mut cache)
        .expect("group hover");
    assert_eq!(s_hover.layout_stats().full_rebuilds(), 0);
    assert!(
        s_hover.layout_stats().styles_resolved() <= 4,
        "group-hover in 1 of 200 groups must resolve <= 4 styles, got {}",
        s_hover.layout_stats().styles_resolved()
    );
    assert_eq!(
        s_hover
            .node(grp100_c2)
            .expect("c2")
            .resolved_style()
            .background(),
        Some(Color::Literal([0x00, 0xff, 0x00, 255]))
    );
    assert_scene_matches_fresh(
        &s_hover,
        snap0,
        viewport,
        &env_hover,
        &paths_hover,
        "group-hover",
    );

    // 2. 通过非拓扑 PresentationDelta 勾选 grp-100-cb：同时触发 peer-checked 与祖先 has-[:checked]。
    app.change_node(grp100_cb, true).expect("check grp-100-cb");
    let update1 = app.presentation_update().expect("update1");
    let snap1 = update1.snapshot();
    assert!(
        update1.delta().is_some(),
        "checkbox toggle must produce incremental delta"
    );
    let s_checked = Scene::build_cached_with_delta(
        snap1,
        update1.delta(),
        viewport,
        &base_env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("checked delta");
    assert_eq!(s_checked.layout_stats().full_rebuilds(), 0);
    assert!(
        s_checked.layout_stats().styles_resolved() <= 10,
        "peer-checked + has-[:checked] delta on 1000-node surface must stay sub-O(N), got {}",
        s_checked.layout_stats().styles_resolved()
    );
    assert_eq!(
        s_checked
            .node(grp100_root)
            .expect("root")
            .resolved_style()
            .background(),
        Some(Color::Literal([0x00, 0x44, 0x00, 255])),
        "has-[:checked] updates ancestor"
    );
    assert_eq!(
        s_checked
            .node(grp100_c1)
            .expect("c1")
            .resolved_style()
            .background(),
        Some(Color::Literal([0x00, 0x00, 0xff, 255])),
        "peer-checked updates following sibling"
    );
    assert_scene_matches_fresh(
        &s_checked,
        snap1,
        viewport,
        &base_env,
        &InteractionPaths::default(),
        "peer-checked + has-[:checked]",
    );
}

#[component]
fn StructuralChainSurface() -> MountResult<MountPlan> {
    css! {
        .chain-a:hover > .chain-b > .chain-c {
            background-color: #aa00ff;
        }
        .chain-c {
            width: 80px;
            height: 20px;
            background-color: #222222;
        }
        .bystander {
            width: 40px;
            height: 10px;
            background-color: #333333;
        }
    }
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    view! {
        <view>
            <button
                aria:label="seed"
                on:click={move || {
                    let _ = seed_store.insert_batch((0..500).map(|i| format!("b-{i}")));
                }}
            >"Seed"</button>
            <view class="chain-a" aria:label="ChainA">
                <view class="chain-b" aria:label="ChainB">
                    <view class="chain-c" aria:label="ChainC" />
                </view>
            </view>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |_row: RowView<TodoRow>| view! { <view class="bystander" /> }}
            </For>
        </view>
    }
}

#[test]
fn structural_reverse_deps_and_shared_scope_pruning_on_large_tree() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <StructuralChainSurface /> })
        .expect("mount");
    app.click_label("seed").expect("seed 500 bystanders");
    let snap = app.presentation().expect("snap");
    let a = snap.find_label("ChainA").expect("A").id();
    let c = snap.find_label("ChainC").expect("C").id();

    let viewport = vp(400.0, 400.0);
    let base_env = SceneEnv::default();
    let mut cache = SceneCache::new();
    let _ = Scene::build_cached(
        &snap,
        viewport,
        &base_env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("initial");

    // 悬停 ChainA：经 MatchDepRecorder 反向依赖边仅重算 ChainC，不波及 500 个共享 css! 的 bystander。
    let env_a = base_env.clone().with_hovered(Some(a));
    let paths_a = InteractionPaths::new(path_to_root(&snap, Some(a)), vec![], vec![], 1);
    let s1 = Scene::build_cached(&snap, viewport, &env_a, &paths_a, &mut cache).expect("hover A");
    assert_eq!(s1.layout_stats().full_rebuilds(), 0);
    assert!(
        s1.layout_stats().styles_resolved() <= 4,
        "structural reverse dep on 500+ node shared css! scope must resolve <= 4, got {}",
        s1.layout_stats().styles_resolved()
    );
    assert_eq!(
        s1.node(c).expect("C").resolved_style().background(),
        Some(Color::Literal([0xaa, 0x00, 0xff, 255]))
    );
    assert_scene_matches_fresh(&s1, &snap, viewport, &env_a, &paths_a, "structural chain");
}

#[test]
fn ancestor_hover_color_propagates_and_prunes_explicit_override_subtree() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        let store = TodoStore::new();
        let rows = {
            let store = store.clone();
            memo(move || store.rows(TodoFilter::All))
        };
        let seed_store = store.clone();
        view! {
            <view
                aria:label="HoverParent"
                class="text-[#111111] hover:text-[#ff0000]"
            >
                <button
                    aria:label="seed"
                    on:click={move || {
                        let _ = seed_store.insert_batch((0..80).map(|i| format!("ov-{i}")));
                    }}
                >"Seed"</button>
                <text aria:label="InheritedText">"Follows parent"</text>
                <view aria:label="OverrideRoot" class="text-[#0000ff]">
                    <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                        {move |row: RowView<TodoRow>| {
                            let t = row.get().title.clone();
                            view! { <text>{once(t)}</text> }
                        }}
                    </For>
                </view>
            </view>
        }
    })
    .expect("mount");
    app.click_label("seed")
        .expect("seed 80 overridden descendants");
    let snap = app.presentation().expect("snap");
    let parent = snap.find_label("HoverParent").expect("parent").id();
    let inherited_text = snap.find_label("InheritedText").expect("inherited").id();
    let override_root = snap.find_label("OverrideRoot").expect("override").id();

    let viewport = vp(400.0, 400.0);
    let base_env = SceneEnv::default();
    let mut cache = SceneCache::new();
    let _ = Scene::build_cached(
        &snap,
        viewport,
        &base_env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("initial");

    let env_h = base_env.clone().with_hovered(Some(parent));
    let paths_h = InteractionPaths::new(path_to_root(&snap, Some(parent)), vec![], vec![], 1);
    let s1 = Scene::build_cached(&snap, viewport, &env_h, &paths_h, &mut cache).expect("hover");
    assert_eq!(s1.layout_stats().full_rebuilds(), 0);
    assert!(
        s1.layout_stats().styles_resolved() <= 6,
        "explicit color override subtree (80 children) must be pruned, got styles_resolved={}",
        s1.layout_stats().styles_resolved()
    );
    assert_eq!(
        s1.node(inherited_text)
            .expect("inherited")
            .resolved_style()
            .text_color(),
        Some(Color::Literal([0xff, 0x00, 0x00, 255]))
    );
    assert_eq!(
        s1.node(override_root)
            .expect("override")
            .resolved_style()
            .text_color(),
        Some(Color::Literal([0x00, 0x00, 0xff, 255]))
    );
    assert_scene_matches_fresh(
        &s1,
        &snap,
        viewport,
        &env_h,
        &paths_h,
        "inheritance pruning",
    );
}

#[test]
fn parent_non_inherited_explicit_inherit_propagates_without_over_invalidating_siblings() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        let store = TodoStore::new();
        let rows = {
            let store = store.clone();
            memo(move || store.rows(TodoFilter::All))
        };
        let seed_store = store.clone();
        view! {
            <view
                aria:label="BgParent"
                class="bg-[#112233] hover:bg-[#445566]"
            >
                <button
                    aria:label="seed"
                    on:click={move || {
                        let _ = seed_store.insert_batch((0..80).map(|i| format!("sib-{i}")));
                    }}
                >"Seed"</button>
                <view
                    aria:label="BgInheritChild"
                    style="background-color: inherit; width: 40px; height: 20px"
                />
                <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                    {move |_row: RowView<TodoRow>| view! { <view class="w-[10px] h-[10px]" /> }}
                </For>
            </view>
        }
    })
    .expect("mount");
    app.click_label("seed").expect("seed 80 siblings");
    let snap = app.presentation().expect("snap");
    let parent = snap.find_label("BgParent").expect("parent").id();
    let child = snap.find_label("BgInheritChild").expect("child").id();

    let viewport = vp(400.0, 400.0);
    let base_env = SceneEnv::default();
    let mut cache = SceneCache::new();
    let _ = Scene::build_cached(
        &snap,
        viewport,
        &base_env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("initial");

    let env_h = base_env.clone().with_hovered(Some(parent));
    let paths_h = InteractionPaths::new(path_to_root(&snap, Some(parent)), vec![], vec![], 1);
    let s1 = Scene::build_cached(&snap, viewport, &env_h, &paths_h, &mut cache).expect("hover");
    assert_eq!(s1.layout_stats().full_rebuilds(), 0);
    assert_eq!(
        s1.layout_stats().styles_resolved(),
        2,
        "only BgParent and BgInheritChild should resolve; 80 plain siblings must be pruned"
    );
    assert_eq!(
        s1.node(child).expect("child").resolved_style().background(),
        Some(Color::Literal([0x44, 0x55, 0x66, 255]))
    );
    assert_scene_matches_fresh(&s1, &snap, viewport, &env_h, &paths_h, "bg-inherit");
}

#[test]
fn non_topology_delta_dynamic_class_and_data_attr_incremental_cascade() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        let store = TodoStore::new();
        let rows = {
            let store = store.clone();
            memo(move || store.rows(TodoFilter::All))
        };
        let seed_store = store.clone();
        let dyn_cls = signal("w-[60px] h-[20px] bg-[#111111]".to_owned());
        let state = signal("idle".to_owned());
        view! {
            <view>
                <button
                    aria:label="seed"
                    on:click={move || {
                        let _ = seed_store.insert_batch((0..300).map(|i| format!("n-{i}")));
                    }}
                >"Seed"</button>
                <button
                    aria:label="flip-class"
                    on:click={move || dyn_cls.set("w-[120px] h-[20px] bg-[#00cc88]".to_owned())}
                >"FlipClass"</button>
                <button
                    aria:label="flip-data"
                    on:click={move || state.set("active".to_owned())}
                >"FlipData"</button>
                <view aria:label="DynNode" class={dyn_cls} />
                <view
                    aria:label="DataNode"
                    data:mode={state}
                    class="w-[50px] h-[20px] bg-[#222222] data-[mode=active]:bg-[#ffaa00]"
                />
                <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                    {move |_row: RowView<TodoRow>| view! { <view class="w-[10px] h-[10px]" /> }}
                </For>
            </view>
        }
    })
    .expect("mount");
    app.click_label("seed").expect("seed 300 nodes");
    let u0 = app.presentation_update().expect("u0");
    let viewport = vp(400.0, 400.0);
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let mut cache = SceneCache::new();
    let _ = Scene::build_cached_with_delta(
        u0.snapshot(),
        u0.delta(),
        viewport,
        &env,
        &paths,
        &mut cache,
    )
    .expect("initial");

    // 1. 仅修改一个元素的动态 class：不得全量重建，且 styles_resolved 保持 O(1)。
    app.click_label("flip-class").expect("flip class");
    let u1 = app.presentation_update().expect("u1");
    let s1 = Scene::build_cached_with_delta(
        u1.snapshot(),
        u1.delta(),
        viewport,
        &env,
        &paths,
        &mut cache,
    )
    .expect("after class");
    assert_eq!(s1.layout_stats().full_rebuilds(), 0);
    assert!(
        s1.layout_stats().styles_resolved() <= 4,
        "dynamic class delta on 300+ nodes resolved {} styles",
        s1.layout_stats().styles_resolved()
    );
    assert_scene_matches_fresh(&s1, u1.snapshot(), viewport, &env, &paths, "dynamic class");

    // 2. 仅修改一个元素的 data:* 属性：同样增量求值。
    app.click_label("flip-data").expect("flip data");
    let u2 = app.presentation_update().expect("u2");
    let s2 = Scene::build_cached_with_delta(
        u2.snapshot(),
        u2.delta(),
        viewport,
        &env,
        &paths,
        &mut cache,
    )
    .expect("after data");
    assert_eq!(s2.layout_stats().full_rebuilds(), 0);
    assert!(
        s2.layout_stats().styles_resolved() <= 4,
        "data attr delta on 300+ nodes resolved {} styles",
        s2.layout_stats().styles_resolved()
    );
    let data_id = u2.snapshot().find_label("DataNode").expect("DataNode").id();
    assert_eq!(
        s2.node(data_id)
            .expect("DataNode")
            .resolved_style()
            .background(),
        Some(Color::Literal([0xff, 0xaa, 0x00, 255]))
    );
    assert_scene_matches_fresh(&s2, u2.snapshot(), viewport, &env, &paths, "data attr");
}

#[test]
fn windowed_for_logical_sibling_positions_and_gap_isolation_in_scene() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let store = app.setup(TodoStore::new).expect("store");
    let window = app
        .open_window("list", move |_| {
            let rows = {
                let store = store.clone();
                memo(move || store.rows(TodoFilter::All))
            };
            let seed_store = store.clone();
            let store_a = store.clone();
            let store_b = store.clone();
            view! {
                <view class="flex flex-col">
                    <button
                        aria:label="seed"
                        on:click={move || {
                            let _ = seed_store.insert_batch((0..100).map(|i| format!("row-{i}")));
                        }}
                    >"Seed"</button>
                    <view class="gap-0">
                        <For
                            each={rows}
                            store={store_a}
                            key={|row: &TodoRow| row.id}
                            row-height={px(20.0)}
                        >
                            {move |row: RowView<TodoRow>| {
                                let label = row.get().title.clone();
                                view! {
                                    <view
                                        aria:label={once(label)}
                                        class="h-[20px] bg-[#101010] first:bg-[#111111] last:bg-[#222222] odd:text-[#333333] even:text-[#444444]"
                                    />
                                }
                            }}
                        </For>
                    </view>
                    <view class="gap-0">
                        <checkbox aria:label="BeforeBand" class="peer" checked={once(true)} />
                        <For
                            each={rows}
                            store={store_b}
                            key={|row: &TodoRow| row.id}
                            row-height={px(20.0)}
                        >
                            {move |row: RowView<TodoRow>| {
                                let label = format!("g-{}", row.get().title);
                                view! {
                                    <view
                                        aria:label={once(label)}
                                        class="h-[20px] odd:text-[#333333] even:text-[#444444]"
                                    />
                                }
                            }}
                        </For>
                        <view
                            aria:label="AfterBand"
                            class="h-[20px] bg-[#555555] peer-checked:bg-[#ff0000]"
                        />
                    </view>
                </view>
            }
        })
        .expect("open window");
    app.click_label("seed").expect("seed 100 rows");
    let bands: Vec<_> = app
        .presentation_of(window)
        .expect("snap")
        .row_bands()
        .iter()
        .map(|b| b.key())
        .collect();
    assert_eq!(bands.len(), 2);

    // 滚动到 [10..20]：纯列表容器内 row-10 为逻辑 11/100（odd，非 first），row-11 为 12/100（even）；
    // 带前置 BeforeBand 的容器内 g-row-10 为逻辑 12/102（even），且 AfterBand 不得跨未挂载断档命中 peer-checked。
    app.set_row_windows(
        window,
        &[
            (bands[0], RowWindow::new(10, 10)),
            (bands[1], RowWindow::new(10, 10)),
        ],
    )
    .expect("window 10..20");
    let snap_mid = app.presentation_of(window).expect("snap_mid");
    let scene_mid = Scene::build(&snap_mid, vp(400.0, 400.0)).expect("scene_mid");
    let r10 = snap_mid.find_label("row-10").expect("row-10").id();
    let r11 = snap_mid.find_label("row-11").expect("row-11").id();
    let g_r10 = snap_mid.find_label("g-row-10").expect("g-row-10").id();
    let after = snap_mid.find_label("AfterBand").expect("AfterBand").id();
    assert_eq!(
        scene_mid
            .node(r10)
            .expect("r10")
            .resolved_style()
            .background(),
        Some(Color::Literal([0x10, 0x10, 0x10, 255])),
        "row 10 (logical index 11) must NOT match :first-child"
    );
    assert_eq!(
        scene_mid
            .node(r10)
            .expect("r10")
            .resolved_style()
            .text_color(),
        Some(Color::Literal([0x33, 0x33, 0x33, 255])),
        "row 10 (1-based 11 in pure list) must match :nth-child(odd)"
    );
    assert_eq!(
        scene_mid
            .node(r11)
            .expect("r11")
            .resolved_style()
            .text_color(),
        Some(Color::Literal([0x44, 0x44, 0x44, 255])),
        "row 11 (1-based 12 in pure list) must match :nth-child(even)"
    );
    assert_eq!(
        scene_mid
            .node(g_r10)
            .expect("g_r10")
            .resolved_style()
            .text_color(),
        Some(Color::Literal([0x44, 0x44, 0x44, 255])),
        "g-row-10 after 1 leading sibling has logical index 12 (even)"
    );
    assert_eq!(
        scene_mid
            .node(after)
            .expect("after")
            .resolved_style()
            .background(),
        Some(Color::Literal([0x55, 0x55, 0x55, 255])),
        "peer-checked before windowed band must NOT leak across unmounted gap to AfterBand"
    );

    // 滚动到末尾 [90..100]：纯列表容器内 row-99 是逻辑 100/100（even 且 :last-child）。
    app.set_row_window(window, bands[0], 90, 10)
        .expect("window 90..100");
    let snap_end = app.presentation_of(window).expect("snap_end");
    let scene_end = Scene::build(&snap_end, vp(400.0, 400.0)).expect("scene_end");
    let r99 = snap_end.find_label("row-99").expect("row-99").id();
    assert_eq!(
        scene_end
            .node(r99)
            .expect("r99")
            .resolved_style()
            .background(),
        Some(Color::Literal([0x22, 0x22, 0x22, 255])),
        "row 99 (logical 100/100) must match :last-child"
    );
    assert_eq!(
        scene_end
            .node(r99)
            .expect("r99")
            .resolved_style()
            .text_color(),
        Some(Color::Literal([0x44, 0x44, 0x44, 255])),
        "row 99 (logical 100) must match :nth-child(even)"
    );
}

#[component]
fn DifferentialOracleFixture() -> MountResult<MountPlan> {
    css! {
        .outer:hover > .mid > .deep {
            background-color: #9900cc;
        }
        .inherited-child {
            background-color: inherit;
        }
    }
    let checked_a = signal(false);
    let checked_b = signal(false);
    let mode = signal("a".to_owned());
    view! {
        <view
            aria:label="Root"
            class="group flex flex-col bg-[#101010] text-[#eeeeee] hover:text-[#ffcc00] has-[:checked]:border-[#00ff00]"
            data:mode={mode}
        >
            <button
                aria:label="ToggleMode"
                on:click={move || {
                    mode.set(if mode.get() == "a" { "b".to_owned() } else { "a".to_owned() });
                }}
            >"Mode"</button>
            <view
                aria:label="Outer"
                class="outer group flex flex-row bg-[#202020] hover:bg-[#303030] active:bg-[#404040] data-[mode=b]:bg-[#505050]"
                data:mode={mode}
            >
                <checkbox
                    aria:label="CbA"
                    class="peer"
                    checked={checked_a}
                    on:change={move |v: bool| checked_a.set(v)}
                />
                <view
                    aria:label="Mid"
                    class="mid flex flex-col bg-[#112233] peer-checked:bg-[#223344] group-hover:w-[140px] w-[100px]"
                >
                    <view aria:label="Deep" class="deep w-[40px] h-[20px] bg-[#010203]" />
                    <view aria:label="InheritedChild" class="inherited-child w-[40px] h-[20px]" />
                    <text aria:label="LeafText">"Oracle"</text>
                </view>
                <view aria:label="OverrideBox" class="text-[#00aaaa]">
                    <checkbox
                        aria:label="CbB"
                        checked={checked_b}
                        on:change={move |v: bool| checked_b.set(v)}
                    />
                    <text aria:label="OverrideText">"Fixed"</text>
                </view>
            </view>
        </view>
    }
}

#[test]
fn randomized_incremental_cascade_matches_fresh_scene_oracle() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <DifferentialOracleFixture /> })
        .expect("mount");
    let viewport = vp(500.0, 400.0);
    let mut cache = SceneCache::new();
    let u0 = app.presentation_update().expect("u0");
    let base_env = SceneEnv::default();
    let mut generation = 0u64;
    let _ = Scene::build_cached_with_delta(
        u0.snapshot(),
        u0.delta(),
        viewport,
        &base_env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("initial");

    let labels = [
        "Root",
        "Outer",
        "CbA",
        "Mid",
        "Deep",
        "InheritedChild",
        "LeafText",
        "OverrideBox",
        "CbB",
        "OverrideText",
    ];
    let mut rng: u64 = 0x5eed_cafe_1234_5678;
    let mut next_u64 = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng
    };

    let mut hovered_idx: Option<usize> = None;
    let mut pressed_idx: Option<usize> = None;
    let mut cb_a = false;
    let mut cb_b = false;

    for step in 0..64usize {
        let op = (next_u64() % 6) as usize;
        let mut had_delta = false;
        match op {
            0 => {
                hovered_idx = Some((next_u64() as usize) % labels.len());
            }
            1 => {
                hovered_idx = None;
            }
            2 => {
                pressed_idx = if next_u64() % 2 == 0 {
                    Some((next_u64() as usize) % labels.len())
                } else {
                    None
                };
            }
            3 => {
                cb_a = !cb_a;
                let id = app.presentation().unwrap().find_label("CbA").unwrap().id();
                app.change_node(id, cb_a).expect("toggle CbA");
                had_delta = true;
            }
            4 => {
                cb_b = !cb_b;
                let id = app.presentation().unwrap().find_label("CbB").unwrap().id();
                app.change_node(id, cb_b).expect("toggle CbB");
                had_delta = true;
            }
            _ => {
                app.click_label("ToggleMode").expect("toggle mode");
                had_delta = true;
            }
        }
        generation += 1;
        let update = app.presentation_update().expect("update");
        let snap = update.snapshot();
        let hovered = hovered_idx.and_then(|i| snap.find_label(labels[i]).map(|e| e.id()));
        let pressed = pressed_idx.and_then(|i| snap.find_label(labels[i]).map(|e| e.id()));
        let env = base_env.clone().with_hovered(hovered).with_pressed(pressed);
        let paths = InteractionPaths::new(
            path_to_root(snap, hovered),
            path_to_root(snap, pressed),
            path_to_root(snap, snap.focus()),
            generation,
        );
        let inc = Scene::build_cached_with_delta(
            snap,
            if had_delta { update.delta() } else { None },
            viewport,
            &env,
            &paths,
            &mut cache,
        )
        .expect("incremental scene");
        assert_eq!(inc.layout_stats().full_rebuilds(), 0);
        assert_scene_matches_fresh(
            &inc,
            snap,
            viewport,
            &env,
            &paths,
            &format!("step={step} op={op}"),
        );
    }
}

#[test]
fn hover_convergence_two_pass_oscillation_lock_and_unlock() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        view! {
            <view class="flex flex-col">
                <view
                    aria:label="EscapingBox"
                    class="w-[100px] h-[40px] bg-[#112233] hover:w-[10px] hover:bg-[#ff0000]"
                />
                <view
                    aria:label="StableGrowBox"
                    class="w-[100px] h-[40px] bg-[#223344] hover:w-[160px] hover:bg-[#00ff00]"
                />
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snap");
    let escaping = snap.find_label("EscapingBox").expect("escaping").id();
    let stable_grow = snap.find_label("StableGrowBox").expect("stable").id();
    let viewport = vp(400.0, 200.0);
    let mut cache = SceneCache::new();
    let base_scene = Scene::build_cached(
        &snap,
        viewport,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("base");
    let esc_rect = base_scene.node(escaping).expect("esc rect").rect();
    let esc_pt = Point::new(esc_rect.x + 60.0, esc_rect.y + 20.0);
    let grow_rect = base_scene.node(stable_grow).expect("grow rect").rect();
    let grow_pt = Point::new(grow_rect.x + 20.0, grow_rect.y + 20.0);

    let mut conv = HoverConvergence::new();
    let mut generation = 0u64;

    // 1. 稳定扩展的 hover-changes-layout：1–2 遍收敛，无振荡诊断。
    let key_grow = HoverConvergenceKey::new(grow_pt, snap.revision(), viewport, 0);
    let out_grow = conv
        .resolve_with(
            key_grow,
            Some(stable_grow),
            |cand, _| {
                generation += 1;
                let env = SceneEnv::default().with_hovered(cand);
                let paths =
                    InteractionPaths::new(path_to_root(&snap, cand), vec![], vec![], generation);
                Scene::build_cached(&snap, viewport, &env, &paths, &mut cache)
            },
            |s| s.hit_test(grow_pt),
            |s, id| s.node(id).is_some(),
        )
        .expect("grow converge");
    assert_eq!(out_grow.hovered, Some(stable_grow));
    assert_eq!(out_grow.passes, 1);
    assert!(out_grow.oscillation.is_none());

    // 2. 自收缩逃逸式 hover:w-[10px]：在静止点上触发两遍未收敛（EscapingBox <-> 父容器）-> 锁定并仅发 1 条诊断。
    let root_id = snap.roots()[0].id().expect("root element");
    let key_esc = HoverConvergenceKey::new(esc_pt, snap.revision(), viewport, 0);
    let out_osc = conv
        .resolve_with(
            key_esc,
            Some(escaping),
            |cand, _| {
                generation += 1;
                let env = SceneEnv::default().with_hovered(cand);
                let paths =
                    InteractionPaths::new(path_to_root(&snap, cand), vec![], vec![], generation);
                Scene::build_cached(&snap, viewport, &env, &paths, &mut cache)
            },
            |s| s.hit_test(esc_pt),
            |s, id| s.node(id).is_some(),
        )
        .expect("oscillation lock");
    assert_eq!(out_osc.passes, 2);
    assert_eq!(out_osc.hovered, Some(root_id));
    assert_eq!(
        out_osc
            .scene
            .node(escaping)
            .expect("esc")
            .resolved_style()
            .background(),
        Some(Color::Literal([0x11, 0x22, 0x33, 255])),
        "EscapingBox stays stably unhovered under oscillation lock"
    );
    let diag = out_osc
        .oscillation
        .expect("first oscillation must emit diagnostic");
    assert_eq!(diag.initial_candidate(), Some(escaping));
    assert_eq!(diag.pass1_hit(), Some(root_id));
    assert_eq!(diag.pass2_hit(), Some(escaping));
    assert_eq!(diag.locked_hover(), Some(root_id));
    assert!(conv.is_locked());

    // 3. 同一静止点重复帧：保持锁定，1 遍完成，0 翻转，不重复发诊断。
    let out_repeat = conv
        .resolve_with(
            key_esc,
            Some(escaping),
            |cand, _| {
                generation += 1;
                let env = SceneEnv::default().with_hovered(cand);
                let paths =
                    InteractionPaths::new(path_to_root(&snap, cand), vec![], vec![], generation);
                Scene::build_cached(&snap, viewport, &env, &paths, &mut cache)
            },
            |s| s.hit_test(esc_pt),
            |s, id| s.node(id).is_some(),
        )
        .expect("repeat stationary");
    assert_eq!(out_repeat.passes, 1);
    assert_eq!(out_repeat.hovered, Some(root_id));
    assert!(out_repeat.oscillation.is_none());

    // 4. 指针移动或快照版本前进：自动解锁。
    let key_moved = HoverConvergenceKey::new(grow_pt, snap.revision(), viewport, 0);
    let out_unlocked = conv
        .resolve_with(
            key_moved,
            Some(stable_grow),
            |cand, _| {
                generation += 1;
                let env = SceneEnv::default().with_hovered(cand);
                let paths =
                    InteractionPaths::new(path_to_root(&snap, cand), vec![], vec![], generation);
                Scene::build_cached(&snap, viewport, &env, &paths, &mut cache)
            },
            |s| s.hit_test(grow_pt),
            |s, id| s.node(id).is_some(),
        )
        .expect("unlocked on move");
    assert!(!conv.is_locked());
    assert_eq!(out_unlocked.hovered, Some(stable_grow));
    assert!(out_unlocked.oscillation.is_none());
}

#[component]
fn SelfReentryHoverFixture() -> MountResult<MountPlan> {
    css! {
        .prev:has(+ .target:hover) + .target {
            opacity: 0.5;
        }
    }
    view! {
        <view class="flex flex-col">
            <view class="prev w-[20px] h-[20px]" />
            <view aria:label="CssTarget" class="target w-[20px] h-[20px]" />
            <view aria:label="TwGroup" class="group flex flex-col w-[60px] h-[40px]">
                <view
                    aria:label="TwTarget"
                    class="w-[20px] h-[20px] bg-[#111111] group-has-[:hover]:bg-[#00ff00]"
                />
                <view aria:label="TwOther" class="w-[20px] h-[20px] bg-[#222222]" />
            </view>
        </view>
    }
}

#[test]
fn structural_self_reentry_css_and_tailwind_group_has_hover_matches_fresh_oracle() {
    let mut app = Runtime::new();
    let window = app
        .open_window("self-reentry", |_| view! { <SelfReentryHoverFixture /> })
        .expect("open self-reentry");
    let snap = app.presentation_of(window).expect("snap");
    let css_target = snap.find_label("CssTarget").expect("CssTarget").id();
    let tw_group = snap.find_label("TwGroup").expect("TwGroup").id();
    let tw_target = snap.find_label("TwTarget").expect("TwTarget").id();
    let tw_other = snap.find_label("TwOther").expect("TwOther").id();

    let viewport = vp(300.0, 200.0);
    let mut cache = SceneCache::new();

    // Case A (`CURRENT` css!): Frame 1 unhovered -> Frame 2 hover CssTarget -> Frame 3 unhover.
    let env0 = SceneEnv::default();
    let paths0 = InteractionPaths::new(vec![], vec![], vec![], 1);
    let s0 = Scene::build_cached(&snap, viewport, &env0, &paths0, &mut cache).expect("s0");
    assert_eq!(s0.node(css_target).unwrap().resolved_style().opacity(), 1.0);

    let env1 = SceneEnv::default().with_hovered(Some(css_target));
    let paths1 = InteractionPaths::new(path_to_root(&snap, Some(css_target)), vec![], vec![], 2);
    let s1 = Scene::build_cached(&snap, viewport, &env1, &paths1, &mut cache).expect("s1");
    assert!(s1.layout_stats().styles_resolved() >= 1);
    assert_eq!(s1.node(css_target).unwrap().resolved_style().opacity(), 0.5);
    assert_scene_matches_fresh(
        &s1,
        &snap,
        viewport,
        &env1,
        &paths1,
        "css self-reentry hover",
    );

    let env2 = SceneEnv::default();
    let paths2 = InteractionPaths::new(vec![], vec![], vec![], 3);
    let s2 = Scene::build_cached(&snap, viewport, &env2, &paths2, &mut cache).expect("s2");
    assert_eq!(s2.node(css_target).unwrap().resolved_style().opacity(), 1.0);
    assert_scene_matches_fresh(
        &s2,
        &snap,
        viewport,
        &env2,
        &paths2,
        "css self-reentry unhover",
    );

    // Case B (`CURRENT` Tailwind `group-has-[:hover]:bg-[#00ff00]`):
    // Frame 1 hovers `TwGroup` empty area (`hover_path = [TwGroup]`),
    // Frame 2 moves onto `TwTarget` (`hover_path = [TwTarget, TwGroup]`, diff = `[TwTarget]`),
    // Frame 3 moves back to `TwGroup` empty area.
    let env_g = SceneEnv::default().with_hovered(Some(tw_group));
    let paths_g = InteractionPaths::new(path_to_root(&snap, Some(tw_group)), vec![], vec![], 4);
    let sg = Scene::build_cached(&snap, viewport, &env_g, &paths_g, &mut cache).expect("sg");
    assert_eq!(
        sg.node(tw_target).unwrap().resolved_style().background(),
        Some(Color::Literal([0x11, 0x11, 0x11, 255]))
    );
    assert_scene_matches_fresh(
        &sg,
        &snap,
        viewport,
        &env_g,
        &paths_g,
        "group-has group only",
    );

    let env_t = SceneEnv::default().with_hovered(Some(tw_target));
    let paths_t = InteractionPaths::new(path_to_root(&snap, Some(tw_target)), vec![], vec![], 5);
    let st = Scene::build_cached(&snap, viewport, &env_t, &paths_t, &mut cache).expect("st");
    assert!(
        st.layout_stats().styles_resolved() >= 1,
        "hover moving from TwGroup onto TwTarget must re-resolve TwTarget"
    );
    assert_eq!(
        st.node(tw_target).unwrap().resolved_style().background(),
        Some(Color::Literal([0x00, 0xff, 0x00, 255]))
    );
    assert_eq!(
        st.node(tw_other).unwrap().resolved_style().background(),
        Some(Color::Literal([0x22, 0x22, 0x22, 255]))
    );
    assert_scene_matches_fresh(
        &st,
        &snap,
        viewport,
        &env_t,
        &paths_t,
        "group-has onto target",
    );

    let paths_g2 = InteractionPaths::new(path_to_root(&snap, Some(tw_group)), vec![], vec![], 6);
    let sg2 = Scene::build_cached(&snap, viewport, &env_g, &paths_g2, &mut cache).expect("sg2");
    assert_eq!(
        sg2.node(tw_target).unwrap().resolved_style().background(),
        Some(Color::Literal([0x11, 0x11, 0x11, 255]))
    );
    assert_scene_matches_fresh(
        &sg2,
        &snap,
        viewport,
        &env_g,
        &paths_g2,
        "group-has leave target",
    );
}

#[component]
fn WindowedGhostAndOfTypeFixture(store: TodoStore) -> MountResult<MountPlan> {
    css! {
        .row { background-color: #101010; color: #111111; }
        .row:first-child { background-color: #11aa11; }
        .row:last-child { background-color: #2222cc; }
        .row:nth-child(2) { border-color: #202020; }
        .row:nth-child(55) { border-color: #555555; }
        .row:nth-child(57) { border-color: #575757; }
        .row:nth-child(41) { border-color: #414141; }
        .r54 + .r56 { opacity: 0.25; }
        .r54 ~ .r56 { opacity: 0.25; }
        view.row:first-of-type { color: #aa0000; }
        view.row:last-of-type { color: #00aa00; }
        view.row:nth-of-type(2) { color: #aaaa00; }
        view.row:nth-last-of-type(2) { color: #00aaaa; }
        button.row:first-of-type { color: #aa00aa; }
        button.row:last-of-type { color: #0000aa; }
    }
    let rows = signal(store.rows(TodoFilter::All));
    let saved_a = signal(None::<RowSet>);
    let saved_b = signal(None::<RowSet>);
    let hide_zero = signal(false);
    let mixed_tags = signal(false);
    let visible = memo(move || rows.get());
    let seed100_store = store.clone();
    let freeze_store = store.clone();
    let s1_store = store.clone();
    let s2_store = store.clone();
    let s3_store = store.clone();
    let s10_store = store.clone();
    let use10_store = store.clone();
    view! {
        <view class="flex flex-col">
            <button
                aria:label="seed100"
                on:click={move || {
                    let _ = seed100_store.insert_batch((0..100).map(|i| format!("{i}")));
                }}
            >"seed100"</button>
            <button
                aria:label="freeze_ghosts"
                on:click={move || {
                    let frozen = freeze_store.rows(TodoFilter::All);
                    rows.set(frozen);
                    let ids = freeze_store.ids();
                    let _ = freeze_store.row_store().transaction(|tx| {
                        tx.remove(ids[55])?;
                        tx.remove(ids[95])?;
                        Ok::<_, zenui::model::StoreError>(())
                    });
                }}
            >"freeze_ghosts"</button>
            <button
                aria:label="shift_step1"
                on:click={move || {
                    let ids = s1_store.ids();
                    let _ = s1_store.row_store().transaction(|tx| {
                        for id in ids {
                            tx.remove(id)?;
                        }
                        Ok::<_, zenui::model::StoreError>(())
                    });
                    let _ = s1_store.insert_batch(["g0".to_owned(), "1".to_owned(), "2".to_owned()]);
                }}
            >"shift1"</button>
            <button
                aria:label="shift_step2"
                on:click={move || {
                    saved_a.set(Some(s2_store.rows(TodoFilter::All)));
                    let g0 = s2_store.ids()[0];
                    let _ = s2_store.remove(g0);
                    let _ = s2_store.insert("g3");
                }}
            >"shift2"</button>
            <button
                aria:label="shift_step3"
                on:click={move || {
                    saved_b.set(Some(s3_store.rows(TodoFilter::All)));
                    let g3 = *s3_store.ids().last().unwrap();
                    let _ = s3_store.remove(g3);
                    if let Some(a) = saved_a.get() {
                        rows.set(a);
                    }
                }}
            >"shift3"</button>
            <button
                aria:label="apply_shift_b"
                on:click={move || {
                    if let Some(b) = saved_b.get() {
                        rows.set(b);
                    }
                }}
            >"apply_shift_b"</button>
            <button
                aria:label="seed10"
                on:click={move || {
                    let ids = s10_store.ids();
                    let _ = s10_store.row_store().transaction(|tx| {
                        for id in ids {
                            tx.remove(id)?;
                        }
                        Ok::<_, zenui::model::StoreError>(())
                    });
                    let _ = s10_store.insert_batch((0..10).map(|i| format!("{i}")));
                }}
            >"seed10"</button>
            <button
                aria:label="use_10_var"
                on:click={move || {
                    hide_zero.set(true);
                    mixed_tags.set(false);
                    rows.set(use10_store.rows(TodoFilter::All));
                }}
            >"use_10_var"</button>
            <button
                aria:label="use_10_mixed"
                on:click={move || {
                    hide_zero.set(false);
                    mixed_tags.set(true);
                }}
            >"use_10_mixed"</button>
            <view class="gap-0">
                <For each={visible} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                    {move |row: RowView<TodoRow>| {
                        let title = row.get().title.clone();
                        let label = format!("r-{title}");
                        let cls = match title.as_str() {
                            "54" => "row r54 h-[20px]".to_owned(),
                            "56" => "row r56 h-[20px]".to_owned(),
                            _ => "row h-[20px]".to_owned(),
                        };
                        let is_zero = title == "0";
                        let is_odd = title.parse::<usize>().is_ok_and(|n| n % 2 == 1);
                        let show_zero = memo(move || !hide_zero.get());
                        let show_btn = memo(move || mixed_tags.get());
                        let show_view = memo(move || !mixed_tags.get());
                        if is_zero {
                            view! {
                                <Show when={show_zero}>
                                    <view aria:label={once(label.clone())} class={once(cls.clone())} />
                                </Show>
                            }
                        } else if is_odd {
                            let label_v = label.clone();
                            let cls_v = cls.clone();
                            view! {
                                <Show when={show_btn}>
                                    <button
                                        aria:label={once(label.clone())}
                                        class={once(cls.clone())}
                                        on:click={move || {}}
                                    />
                                </Show>
                                <Show when={show_view}>
                                    <view aria:label={once(label_v.clone())} class={once(cls_v.clone())} />
                                </Show>
                            }
                        } else {
                            view! {
                                <view aria:label={once(label)} class={once(cls)} />
                            }
                        }
                    }}
                </For>
            </view>
        </view>
    }
}

#[test]
fn windowed_for_ghost_rows_shifted_indices_variable_rows_and_honest_of_type() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let store = app.setup(TodoStore::new).expect("store");
    let window = app
        .open_window("ghost-for", move |_| {
            let store = store.clone();
            view! { <WindowedGhostAndOfTypeFixture store={store} /> }
        })
        .expect("open windowed ghost fixture");

    // 1. 静态 RowSet 含 100 行，删除 55 与 95 形成幽灵行断档。
    app.click_label("seed100").expect("seed100");
    app.click_label("freeze_ghosts").expect("freeze_ghosts");
    let band_key = app.presentation_of(window).expect("snap").row_bands()[0].key();

    // 窗口 (50, 10)：row 54 为 :nth-child(55)，row 56 为 :nth-child(57)，且 .r54 + .r56 / .r54 ~ .r56 不穿透断档。
    app.set_row_window(window, band_key, 50, 10)
        .expect("win 50..60");
    let snap50 = app.presentation_of(window).expect("snap50");
    let sc50 = Scene::build(&snap50, vp(300.0, 300.0)).expect("sc50");
    let r54 = snap50.find_label("r-54").expect("r-54").id();
    let r56 = snap50.find_label("r-56").expect("r-56").id();
    assert_eq!(
        sc50.node(r54).unwrap().resolved_style().border_color(),
        Some(Color::Literal([0x55, 0x55, 0x55, 255])),
        "row 54 must match :nth-child(55)"
    );
    assert_eq!(
        sc50.node(r56).unwrap().resolved_style().border_color(),
        Some(Color::Literal([0x57, 0x57, 0x57, 255])),
        "row 56 after deleted ghost row 55 must match :nth-child(57), not compressed 56"
    );
    assert_eq!(
        sc50.node(r56).unwrap().resolved_style().opacity(),
        1.0,
        "deleted ghost row 55 must break sibling chain between r54 and r56"
    );

    // 窗口 (90, 10)：删除 row 95 后，row 99 仍是逻辑 100/100（:last-child 与 view:last-of-type 成立），
    // 且 row 90 不得误报 view:first-of-type。
    app.set_row_window(window, band_key, 90, 10)
        .expect("win 90..100");
    let snap90 = app.presentation_of(window).expect("snap90");
    let sc90 = Scene::build(&snap90, vp(300.0, 300.0)).expect("sc90");
    let r90 = snap90.find_label("r-90").expect("r-90").id();
    let r99 = snap90.find_label("r-99").expect("r-99").id();
    assert_eq!(
        sc90.node(r99).unwrap().resolved_style().background(),
        Some(Color::Literal([0x22, 0x22, 0xcc, 255])),
        "row 99 must match :last-child even with ghost row 95 earlier in window"
    );
    assert_eq!(
        sc90.node(r99).unwrap().resolved_style().text_color(),
        Some(Color::Literal([0x00, 0xaa, 0x00, 255])),
        "row 99 with no gap after it must match view:last-of-type"
    );
    assert_eq!(
        sc90.node(r90).unwrap().resolved_style().text_color(),
        Some(Color::Literal([0x11, 0x11, 0x11, 255])),
        "row 90 after unmounted prefix must NOT leak physical :first-of-type"
    );

    // 窗口 (0, 10)：row 0 匹配 view:first-of-type；row 9 不得外推或泄漏 view:last-of-type。
    app.set_row_window(window, band_key, 0, 10)
        .expect("win 0..10");
    let snap0 = app.presentation_of(window).expect("snap0");
    let sc0 = Scene::build(&snap0, vp(300.0, 300.0)).expect("sc0");
    let r0 = snap0.find_label("r-0").expect("r-0").id();
    let r9 = snap0.find_label("r-9").expect("r-9").id();
    assert_eq!(
        sc0.node(r0).unwrap().resolved_style().text_color(),
        Some(Color::Literal([0xaa, 0x00, 0x00, 255])),
        "row 0 with no leading gap must match view:first-of-type"
    );
    assert_eq!(
        sc0.node(r9).unwrap().resolved_style().text_color(),
        Some(Color::Literal([0x11, 0x11, 0x11, 255])),
        "row 9 before unmounted suffix must NOT match view:last-of-type"
    );

    // 中间窗口 (40, 10)：无任一行匹配 :*-of-type，但 row 40 精确匹配 :nth-child(41)。
    app.set_row_window(window, band_key, 40, 10)
        .expect("win 40..50");
    let snap40 = app.presentation_of(window).expect("snap40");
    let sc40 = Scene::build(&snap40, vp(300.0, 300.0)).expect("sc40");
    let r40 = snap40.find_label("r-40").expect("r-40").id();
    let r49 = snap40.find_label("r-49").expect("r-49").id();
    assert_eq!(
        sc40.node(r40).unwrap().resolved_style().border_color(),
        Some(Color::Literal([0x41, 0x41, 0x41, 255])),
        "row 40 must match :nth-child(41)"
    );
    assert_eq!(
        sc40.node(r40).unwrap().resolved_style().text_color(),
        Some(Color::Literal([0x11, 0x11, 0x11, 255])),
        "middle window row 40 must not match any :*-of-type"
    );
    assert_eq!(
        sc40.node(r49).unwrap().resolved_style().text_color(),
        Some(Color::Literal([0x11, 0x11, 0x11, 255])),
        "middle window row 49 must not match any :*-of-type"
    );

    // 2. 幽灵行平移：[ghost_0, r1, r2] -> [r1, r2, ghost_3]（order/first/total 全不变，仅 row_index 平移）。
    app.click_label("shift_step1").expect("shift1");
    app.click_label("shift_step2").expect("shift2");
    app.click_label("shift_step3").expect("shift3");
    app.set_row_window(window, band_key, 0, 10)
        .expect("win shift a");
    let _ = app.presentation_update_of(window);
    let snap_a = app.presentation_of(window).expect("snap_a");
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let sc_a =
        Scene::build_cached(&snap_a, vp(300.0, 200.0), &env, &paths, &mut cache).expect("sc_a");
    let r1_id = snap_a.find_label("r-1").expect("r-1").id();
    assert_eq!(
        sc_a.node(r1_id).unwrap().resolved_style().border_color(),
        Some(Color::Literal([0x20, 0x20, 0x20, 255])),
        "in [ghost_0, r1, r2], r1 must be :nth-child(2)"
    );
    assert_eq!(
        sc_a.node(r1_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0x10, 0x10, 0x10, 255])),
        "in [ghost_0, r1, r2], r1 must NOT be :first-child"
    );

    app.click_label("apply_shift_b").expect("apply_shift_b");
    let upd_b = app
        .presentation_update_of(window)
        .expect("update after shift");
    assert!(
        upd_b.delta().is_some_and(|d| d.row_bands_changed()),
        "shifted row_index [1,2]->[0,1] with identical order/first/total must set row_bands_changed"
    );
    let sc_b = Scene::build_cached_with_delta(
        upd_b.snapshot(),
        upd_b.delta(),
        vp(300.0, 200.0),
        &env,
        &paths,
        &mut cache,
    )
    .expect("sc_b");
    assert_eq!(
        sc_b.node(r1_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0x11, 0xaa, 0x11, 255])),
        "in [r1, r2, ghost_3], r1 must update to :first-child"
    );
    assert_scene_matches_fresh(
        &sc_b,
        upd_b.snapshot(),
        vp(300.0, 200.0),
        &env,
        &paths,
        "shifted ghost",
    );

    // 3. 零元素行（row 0 为 <Show when={false}/>）：无论全挂载窗口 (0, 10) 还是局部窗口 (1, 1) / (1, 9)，
    //    row 1 恒占逻辑位 2/10（不匹配 :first-child，匹配 :nth-child(2)），row 9 恒匹配 :last-child，
    //    确保滚动离屏绝不翻转行自身的 `:first-child` / `:nth-child` 结果。
    app.click_label("seed10").expect("seed10");
    app.click_label("use_10_var").expect("use_10_var");
    app.set_row_window(window, band_key, 0, 10)
        .expect("win 0..10 var");
    let snap_var_full = app.presentation_of(window).expect("snap_var_full");
    let sc_var_full = Scene::build(&snap_var_full, vp(300.0, 300.0)).expect("sc_var_full");
    let v1_full = snap_var_full.find_label("r-1").expect("r-1").id();
    let v9_full = snap_var_full.find_label("r-9").expect("r-9").id();
    assert_eq!(
        sc_var_full
            .node(v1_full)
            .unwrap()
            .resolved_style()
            .background(),
        Some(Color::Literal([0x10, 0x10, 0x10, 255])),
        "full window (0, 10) with 0-element row 0 must keep row 1 non-first-child (slot 2/10)"
    );
    assert_eq!(
        sc_var_full
            .node(v1_full)
            .unwrap()
            .resolved_style()
            .border_color(),
        Some(Color::Literal([0x20, 0x20, 0x20, 255])),
        "full window (0, 10) with 0-element row 0 must assign row 1 :nth-child(2)"
    );
    assert_eq!(
        sc_var_full
            .node(v9_full)
            .unwrap()
            .resolved_style()
            .background(),
        Some(Color::Literal([0x22, 0x22, 0xcc, 255])),
        "full window (0, 10) must keep row 9 as :last-child (10/10)"
    );

    // 切为局部窗口 (1, 1) 卸载零元素 row 0：row 1 的 `:first-child` / `:nth-child(2)` 与全挂载窗口完全一致。
    app.set_row_window(window, band_key, 1, 1)
        .expect("win 1..2 var");
    let snap_var_part = app.presentation_of(window).expect("snap_var_part");
    let sc_var_part = Scene::build(&snap_var_part, vp(300.0, 300.0)).expect("sc_var_part");
    let v1_part = snap_var_part.find_label("r-1").expect("r-1").id();
    assert_eq!(
        sc_var_part
            .node(v1_part)
            .unwrap()
            .resolved_style()
            .background(),
        sc_var_full
            .node(v1_full)
            .unwrap()
            .resolved_style()
            .background(),
        "partial window (1, 1) must match full window (0, 10) on :first-child for row 1"
    );
    assert_eq!(
        sc_var_part
            .node(v1_part)
            .unwrap()
            .resolved_style()
            .border_color(),
        sc_var_full
            .node(v1_full)
            .unwrap()
            .resolved_style()
            .border_color(),
        "partial window (1, 1) must match full window (0, 10) on :nth-child(2) for row 1"
    );

    // 切回全挂载并启用异构标签（偶 <view> / 奇 <button>），全部 :*-of-type 与真实 DOM 完全一致。
    app.set_row_window(window, band_key, 0, 10)
        .expect("win 0..10 mix");
    app.click_label("use_10_mixed").expect("use_10_mixed");
    let snap_mix = app.presentation_of(window).expect("snap_mix");
    let sc_mix = Scene::build(&snap_mix, vp(300.0, 300.0)).expect("sc_mix");
    let m0 = snap_mix.find_label("r-0").expect("r-0").id();
    let m1 = snap_mix.find_label("r-1").expect("r-1").id();
    let m2 = snap_mix.find_label("r-2").expect("r-2").id();
    let m8 = snap_mix.find_label("r-8").expect("r-8").id();
    let m9 = snap_mix.find_label("r-9").expect("r-9").id();
    assert_eq!(
        sc_mix.node(m0).unwrap().resolved_style().text_color(),
        Some(Color::Literal([0xaa, 0x00, 0x00, 255]))
    );
    assert_eq!(
        sc_mix.node(m1).unwrap().resolved_style().text_color(),
        Some(Color::Literal([0xaa, 0x00, 0xaa, 255]))
    );
    assert_eq!(
        sc_mix.node(m2).unwrap().resolved_style().text_color(),
        Some(Color::Literal([0xaa, 0xaa, 0x00, 255]))
    );
    assert_eq!(
        sc_mix.node(m8).unwrap().resolved_style().text_color(),
        Some(Color::Literal([0x00, 0xaa, 0x00, 255]))
    );
    assert_eq!(
        sc_mix.node(m9).unwrap().resolved_style().text_color(),
        Some(Color::Literal([0x00, 0x00, 0xaa, 255]))
    );
}

#[component]
fn DirectNestedWindowedForFixture(store: TodoStore) -> MountResult<MountPlan> {
    css! {
        .after { opacity: 1.0; background-color: #101010; color: #111111; }
        .after:first-child { opacity: 0.5; }
        .after:last-child { background-color: #2222cc; }
        .after:last-of-type { color: #00aa00; }
        .inner-row { background-color: #303030; }
        .inner-row:first-child { background-color: #aa1111; }
        .inner-row:nth-child(11) { border-color: #11aa11; }
        .i19 + .after { opacity: 0.25; }
        .i19 ~ .after { opacity: 0.25; }
    }
    let outer = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::Active))
    };
    let inner = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::Completed))
    };
    let outer_seed = store.clone();
    let inner_seed = store.clone();
    let inner_for_store = store.clone();
    view! {
        <view class="flex flex-col">
            <button
                aria:label="seed_outer"
                on:click={move || {
                    let _ = outer_seed.insert("outer-0");
                }}
            >"seed_outer"</button>
            <button
                aria:label="seed_inner_100"
                on:click={move || {
                    let inserted = inner_seed
                        .insert_batch((0..100).map(|i| format!("inner-{i}")))
                        .unwrap_or_default();
                    let _ = inner_seed.row_store().transaction(|tx| {
                        for (_id, row) in inserted {
                            tx.update(row, |item| item.completed = true)?;
                        }
                        Ok::<_, zenui::model::StoreError>(())
                    });
                }}
            >"seed_inner_100"</button>
            <view class="gap-0">
                <For each={outer} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                    {move |_row: RowView<TodoRow>| {
                        let inner_store = inner_for_store.clone();
                        view! {
                        <For each={inner} store={inner_store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                            {move |inner_row: RowView<TodoRow>| {
                                let title = inner_row.get().title.clone();
                                let cls = if title == "inner-19" {
                                    "inner-row i19 h-[20px]".to_owned()
                                } else {
                                    "inner-row h-[20px]".to_owned()
                                };
                                view! {
                                    <view aria:label={once(title)} class={once(cls)} />
                                }
                            }}
                        </For>
                        <view aria:label="AfterNested" class="after h-[20px]" />
                    }}}
                </For>
            </view>
        </view>
    }
}

#[test]
fn directly_nested_windowed_for_marks_inner_spacers_synthetic_and_preserves_logical_positions() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let store = app.setup(TodoStore::new).expect("store");
    let window = app
        .open_window("direct-nested-for", move |_| {
            let store = store.clone();
            view! { <DirectNestedWindowedForFixture store={store} /> }
        })
        .expect("open nested fixture");

    // Case 1: 外层 1 行直接透明返回空内层窗口化 For + `.after`（共享同一父容器）。
    // 内层上下 spacer 必须标记为合成占位符，使 `.after` 成为逻辑第 1/1 个子节点并命中 `:first-child`。
    app.click_label("seed_outer").expect("seed_outer");
    let snap_empty = app.presentation_of(window).expect("snap_empty");
    assert_eq!(snap_empty.row_bands().len(), 2);
    let sc_empty = Scene::build(&snap_empty, vp(300.0, 200.0)).expect("sc_empty");
    let after_empty = snap_empty
        .find_label("AfterNested")
        .expect("AfterNested")
        .id();
    assert_eq!(
        sc_empty
            .node(after_empty)
            .unwrap()
            .resolved_style()
            .opacity(),
        0.5,
        "inner empty windowed For spacers must be synthetic so `.after` matches :first-child"
    );
    assert_eq!(
        sc_empty
            .node(after_empty)
            .unwrap()
            .resolved_style()
            .background(),
        Some(Color::Literal([0x22, 0x22, 0xcc, 255])),
        "`.after` must also match :last-child (1/1)"
    );

    // Case 2: 内层写入 100 行并将内层窗口滚到 (10, 10)：
    // inner-10 须为逻辑 11/101（不命中 :first-child，命中 :nth-child(11)），
    // `.after` 须为逻辑 101/101（命中 :last-child 与 :last-of-type），且不得跨未挂载断档命中 `.i19 + .after` / `.i19 ~ .after`。
    app.click_label("seed_inner_100").expect("seed_inner_100");
    let inner_band_key = app.presentation_of(window).expect("snap").row_bands()[1].key();
    app.set_row_window(window, inner_band_key, 10, 10)
        .expect("inner window 10..20");
    let snap_nested = app.presentation_of(window).expect("snap_nested");
    let sc_nested = Scene::build(&snap_nested, vp(300.0, 300.0)).expect("sc_nested");
    let i10 = snap_nested.find_label("inner-10").expect("inner-10").id();
    let after_nested = snap_nested
        .find_label("AfterNested")
        .expect("AfterNested")
        .id();
    assert_eq!(
        sc_nested.node(i10).unwrap().resolved_style().background(),
        Some(Color::Literal([0x30, 0x30, 0x30, 255])),
        "inner-10 (logical 11/101) must NOT match :first-child"
    );
    assert_eq!(
        sc_nested.node(i10).unwrap().resolved_style().border_color(),
        Some(Color::Literal([0x11, 0xaa, 0x11, 255])),
        "inner-10 must match :nth-child(11) using inner band's own logical row_index"
    );
    assert_eq!(
        sc_nested
            .node(after_nested)
            .unwrap()
            .resolved_style()
            .background(),
        Some(Color::Literal([0x22, 0x22, 0xcc, 255])),
        "`.after` after 100-row inner band must match :last-child (101/101)"
    );
    assert_eq!(
        sc_nested
            .node(after_nested)
            .unwrap()
            .resolved_style()
            .text_color(),
        Some(Color::Literal([0x00, 0xaa, 0x00, 255])),
        "`.after` with no gap after it must match :last-of-type"
    );
    assert_eq!(
        sc_nested
            .node(after_nested)
            .unwrap()
            .resolved_style()
            .opacity(),
        1.0,
        "inner band's trailing unmounted rows must break sibling chain between .i19 and .after"
    );
}

#[component]
fn SettledInheritSubtree() -> MountResult<MountPlan> {
    // `P` 与 `C` 共享带 `@container mid` 的 `css!`，而祖先 `.stable` 位于外层且无 `@container` 查询：
    // 第一次布局的 Pass 1 仅刷新 `P`/`C`（不刷新 `.stable`），使 `P` 在 Pass 1 便是非连续起点
    // （`ancestor_resolved_containers` 已为空），从而第二帧仅变更 `P` 底色时 `Inherited::from_parent`
    // 保持相等，唯一依赖 `verify_condition` 提交的 `read_parent_non_inherited = true` 传播到 `C`。
    css! {
        .sib    { flex-shrink: 0; width: 10px; height: 10px; }
        .parent { flex-shrink: 0; width: 20px; height: 20px; background-color: #112233; }
        .sib:focus-visible + .parent { background-color: #445566; }
        .child  { width: 10px; height: 10px; background-color: #112233; }
        @container mid (min-width: 100px) {
            .child { background-color: #112233; }
        }
        @container mid (max-width: 99px) {
            .child { background-color: inherit; }
        }
    }
    view! {
        <button aria:label="S" class="sib" />
        <view aria:label="P" class="parent">
            <view aria:label="C" class="child" />
        </view>
    }
}

#[component]
fn ContainerSettledInheritProbe() -> MountResult<MountPlan> {
    // `.shifter` 作为 `.mid` 的同级弹性项在 Pass 1 从 0px 扩到 150px，把 `.mid` 从 200px 挤压到 50px，
    // 而 `.mid` 与 `.stable` 本身都不挂 `@container` 查询且不在 `.shifter` 子树内：
    // `.stable` 恒定 20px 阻断 `SizeContext` 漂移，同时保持在初始树快照 `T0` 上。
    view! {
        <view class="@container flex flex-row w-[200px] h-[40px]">
            <view class="shrink-0 w-0 h-[20px] @max-[250px]:w-[150px]" />
            <view class="@container/mid flex-1 h-[20px]">
                <view class="@container shrink-0 w-[20px] h-[20px]">
                    <SettledInheritSubtree />
                </view>
            </view>
        </view>
    }
}

#[test]
fn container_fixed_point_verification_commits_settled_read_parent_non_inherited() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = app
        .open_window("cq-settled-inherit", |_| {
            view! { <ContainerSettledInheritProbe /> }
        })
        .expect("open probe");
    app.focus("S").expect("focus sibling trigger");
    let snap = app.presentation_of(window).expect("snap");
    let parent_id = snap.find_label("P").expect("P").id();
    let child_id = snap.find_label("C").expect("C").id();
    let env_idle = SceneEnv::default();
    let paths = InteractionPaths::default();
    let mut cache = SceneCache::new();
    let s1 = Scene::build_cached_with_delta(
        &snap,
        None,
        vp(300.0, 200.0),
        &env_idle,
        &paths,
        &mut cache,
    )
    .expect("initial build");
    assert_eq!(
        s1.node(child_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0x11, 0x22, 0x33, 255]))
    );
    assert_scene_matches_fresh(
        &s1,
        &snap,
        vp(300.0, 200.0),
        &env_idle,
        &paths,
        "settled-inherit-initial",
    );

    // 同一快照下仅开启 `focus_visible`：只有已聚焦兄弟 `S` 翻转 `FOCUS_VISIBLE`（不触及任何祖先态或 delta），
    // `.sib:focus-visible + .parent` 只把 `P` 标脏并改变其非继承底色；
    // 仅当固定点校验阶段已提交收敛后的 `read_parent_non_inherited = true`，增量工作表才会继续重算 `C`。
    let env_fv = SceneEnv::default().with_focus_visible(true);
    let s2 =
        Scene::build_cached_with_delta(&snap, None, vp(300.0, 200.0), &env_fv, &paths, &mut cache)
            .expect("incremental build");
    assert_eq!(
        s2.layout_stats().full_rebuilds(),
        0,
        "must stay on incremental cascade path without full rebuild"
    );
    assert_eq!(
        s2.node(parent_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0x44, 0x55, 0x66, 255]))
    );
    assert_eq!(
        s2.node(child_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0x44, 0x55, 0x66, 255])),
        "child switching from literal to inherit during container settlement must update when parent background changes"
    );
    assert_eq!(
        s2.layout_stats().styles_resolved(),
        2,
        "exact incremental resolve count: only parent + child (no masking container-condition refresh)"
    );
}

#[component]
fn SettledDepsChildProbe() -> MountResult<MountPlan> {
    css! {
        .box   { width: 20px; height: 20px; }
        .flag  { width: 10px; height: 10px; }
        .child { width: 10px; height: 10px; background-color: #112233; }
        @container mid (max-width: 99px) {
            .box:has(.flag:focus-visible) .child { background-color: #aa0000; }
        }
    }
    view! {
        <view aria:label="B" class="box">
            <button aria:label="F" class="flag" />
            <view aria:label="C" class="child" />
        </view>
    }
}

#[component]
fn SettledStableDepsHost() -> MountResult<MountPlan> {
    view! {
        <view class="@container shrink-0 w-[20px] h-[20px]">
            <SettledDepsChildProbe />
        </view>
    }
}

#[component]
fn ContainerSettledDepsProbe() -> MountResult<MountPlan> {
    view! {
        <view class="@container w-[100px] h-[40px]">
            <view class="@container/mid w-[200px] h-[20px] @max-[150px]:w-[50px]">
                <SettledStableDepsHost />
            </view>
        </view>
    }
}

#[test]
fn container_fixed_point_verification_commits_settled_match_deps() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = app
        .open_window("cq-settled-deps", |_| {
            view! { <ContainerSettledDepsProbe /> }
        })
        .expect("open deps probe");
    app.focus("F").expect("focus flag");
    let snap = app.presentation_of(window).expect("snap");
    let child_id = snap.find_label("C").expect("C").id();
    let env_idle = SceneEnv::default();
    let paths = InteractionPaths::default();
    let mut cache = SceneCache::new();
    let s1 = Scene::build_cached_with_delta(
        &snap,
        None,
        vp(300.0, 200.0),
        &env_idle,
        &paths,
        &mut cache,
    )
    .expect("initial build");
    assert_eq!(
        s1.node(child_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0x11, 0x22, 0x33, 255]))
    );
    assert_scene_matches_fresh(
        &s1,
        &snap,
        vp(300.0, 200.0),
        &env_idle,
        &paths,
        "settled-deps-initial",
    );

    // 同一快照下仅开启 `focus_visible`：仅 `F` 翻转 `FOCUS_VISIBLE`（不触及任何祖先态，
    // 最近容器恒为 20px 跳过 `resolve_size_conditions`）；
    // 仅当固定点校验阶段记录并写回了收敛后新激活 `@container mid` 规则内的 `:has()` 依赖边，
    // 增量路径才会把 `.child` 标脏并更新为激活红色。
    let env_fv = SceneEnv::default().with_focus_visible(true);
    let s2 =
        Scene::build_cached_with_delta(&snap, None, vp(300.0, 200.0), &env_fv, &paths, &mut cache)
            .expect("focus-visible build");
    assert_eq!(
        s2.layout_stats().full_rebuilds(),
        0,
        "focus-visible update must stay on incremental cascade path"
    );
    assert_eq!(
        s2.node(child_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0xaa, 0x00, 0x00, 255])),
        "settled container query must commit MatchDepRecorder reverse deps for newly active :has() rule"
    );
    assert_eq!(
        s2.layout_stats().styles_resolved(),
        1,
        "exact incremental resolve count: only child via committed reverse_deps[F]"
    );

    // 关闭 `focus_visible`：反向依赖边持续生效，`.child` 须恢复为初始底色且不触发全量重建。
    let s3 = Scene::build_cached_with_delta(
        &snap,
        None,
        vp(300.0, 200.0),
        &env_idle,
        &paths,
        &mut cache,
    )
    .expect("unfocus-visible build");
    assert_eq!(
        s3.layout_stats().full_rebuilds(),
        0,
        "reset update must stay on incremental cascade path"
    );
    assert_eq!(
        s3.node(child_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0x11, 0x22, 0x33, 255]))
    );
    assert_eq!(s3.layout_stats().styles_resolved(), 1);
    assert_scene_matches_fresh(
        &s3,
        &snap,
        vp(300.0, 200.0),
        &env_idle,
        &paths,
        "settled-deps-reset",
    );
}

#[test]
fn topology_delta_slot_reuse_preserves_reverse_deps_and_relation_rebuild_on_new_axis() {
    use zenui::prelude::*;

    #[component]
    fn AbaAndNewRelAxisView() -> MountResult<MountPlan> {
        css! {
            .a:hover + .b { background-color: #cc2222; }
            .b { background-color: #222222; }
            .group[data-open="true"] .label { color: #00aa44; }
            .label { color: #111111; }
            .pop > .arrow { background-color: #445566; }
        }
        let swap = signal(false);
        let open = signal(false);
        let show_pop = signal(false);
        view! {
            <view>
                <button aria:label="swap_a" on:click={move || swap.set(true)}>"Swap"</button>
                <button aria:label="open_and_pop" on:click={move || {
                    open.set(true);
                    show_pop.set(true);
                }}>"OpenPop"</button>
                <view>
                    <Show when={move || !swap.get()}>
                        <view aria:label="a1" class="a" />
                    </Show>
                    <Show when={move || swap.get()}>
                        <view aria:label="a2" class="a" />
                    </Show>
                    <view aria:label="b" class="b" />
                </view>
                <view
                    aria:label="grp"
                    class="group"
                    data:open={move || if open.get() { "true".to_owned() } else { "false".to_owned() }}
                >
                    <text aria:label="lbl" class="label">"Hello"</text>
                </view>
                <Show when={move || show_pop.get()}>
                    <view class="pop">
                        <view class="arrow" />
                    </view>
                </Show>
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <AbaAndNewRelAxisView /> })
        .expect("mount");

    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let idle = InteractionPaths::default();
    let u1 = app.presentation_update().expect("u1");
    let _s1 =
        Scene::build_cached(u1.snapshot(), vp(300.0, 200.0), &env, &idle, &mut cache).expect("s1");

    // 同一 delta 内移除 a1 并插入 a2（触发 LIFO 槽位复用）：b 仍须保留对 a2 的 reverse_deps。
    app.click_label("swap_a").expect("swap_a");
    let u2 = app.presentation_update().expect("u2");
    let a2_id = u2.snapshot().find_label("a2").expect("a2").id();
    let b_id = u2.snapshot().find_label("b").expect("b").id();
    let _s2 = Scene::build_cached_with_delta(
        u2.snapshot(),
        u2.delta(),
        vp(300.0, 200.0),
        &env,
        &idle,
        &mut cache,
    )
    .expect("s2");

    let hover_a2 = InteractionPaths::new(vec![a2_id], vec![], vec![], 1);
    let s3 = Scene::build_cached_with_delta(
        u2.snapshot(),
        None,
        vp(300.0, 200.0),
        &env,
        &hover_a2,
        &mut cache,
    )
    .expect("s3");
    assert_eq!(
        s3.node(b_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0xcc, 0x22, 0x22, 255])),
        "surviving sibling must retain reverse_deps after ABA slot reuse"
    );
    assert_scene_matches_fresh(
        &s3,
        u2.snapshot(),
        vp(300.0, 200.0),
        &env,
        &hover_a2,
        "aba-hover",
    );

    // 同一 delta 内：幸存父元素改 `data-open="true"` 同时新挂载引入 `.pop > .arrow` 新关系轴。
    app.click_label("open_and_pop").expect("open_and_pop");
    let u4 = app.presentation_update().expect("u4");
    let lbl_id = u4.snapshot().find_label("lbl").expect("lbl").id();
    let s4 = Scene::build_cached_with_delta(
        u4.snapshot(),
        u4.delta(),
        vp(300.0, 200.0),
        &env,
        &idle,
        &mut cache,
    )
    .expect("s4");
    assert_eq!(
        s4.node(lbl_id).unwrap().resolved_style().text_color(),
        Some(Color::Literal([0x00, 0xaa, 0x44, 255])),
        "introducing a new relation axis in the same delta must still invalidate surviving descendants"
    );
    assert_scene_matches_fresh(
        &s4,
        u4.snapshot(),
        vp(300.0, 200.0),
        &env,
        &idle,
        "new-rel-axis",
    );
}

#[test]
fn paint_cache_prepare_honors_set_caret_visible_before_commit() {
    use zenui::prelude::*;
    use zenui_render::PaintCache;

    let mut app = Runtime::new();
    app.mount(|| {
        let val = signal(String::from("abc"));
        view! {
            <text-input aria:label="ed" value={val} on:input={move |e| val.set(e.value().to_owned())} />
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snap");
    let ed = snap.find_label("ed").expect("ed").id();
    app.focus_node(ed).expect("focus");
    let snap = app.presentation().expect("snap2");
    let mut scene = Scene::build(&snap, vp(200.0, 80.0)).expect("scene");
    let mut paint = PaintCache::new();
    let _ = paint.prepare(&scene);
    paint.commit();

    // 模拟呈现跳过（未调用 commit）：先设 caret=false 准备，再设 caret=true 准备，不得返回过期帧。
    scene.set_caret_visible(false);
    let _ = paint.prepare(&scene);
    scene.set_caret_visible(true);
    let stats = paint.prepare(&scene);
    assert!(
        stats.damage().is_empty(),
        "reverting caret back to committed visible=true before commit must yield empty damage"
    );
    scene.set_caret_visible(false);
    let stats2 = paint.prepare(&scene);
    assert!(
        !stats2.damage().is_empty(),
        "flipping caret from committed visible=true to false without commit must produce caret damage"
    );
}

#[test]
fn topology_delta_adjacent_sibling_aba_invalidates_plus_and_has_plus() {
    use zenui::prelude::*;

    #[component]
    fn AdjacentAbaView() -> MountResult<MountPlan> {
        css! {
            .a + .b { background-color: #cc2222; }
            .b { background-color: #222222; }
            .c:has(+ .a) { background-color: #00aa44; }
            .c { background-color: #111111; }
            .other { opacity: 1; }
        }
        let swap = signal(false);
        view! {
            <view>
                <button aria:label="toggle" on:click={move || swap.set(!swap.get())}>"Toggle"</button>
                <view>
                    <view aria:label="c" class="c" />
                    <Show when={move || !swap.get()}>
                        <view aria:label="a_node" class="a" />
                    </Show>
                    <Show when={move || swap.get()}>
                        <view aria:label="other_node" class="other" />
                    </Show>
                    <view aria:label="b" class="b" />
                </view>
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <AdjacentAbaView /> }).expect("mount");

    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let idle = InteractionPaths::default();
    let u1 = app.presentation_update().expect("u1");
    let c_id = u1.snapshot().find_label("c").expect("c").id();
    let b_id = u1.snapshot().find_label("b").expect("b").id();
    let s1 =
        Scene::build_cached(u1.snapshot(), vp(300.0, 200.0), &env, &idle, &mut cache).expect("s1");
    assert_eq!(
        s1.node(b_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0xcc, 0x22, 0x22, 255]))
    );
    assert_eq!(
        s1.node(c_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0x00, 0xaa, 0x44, 255]))
    );

    // 同 delta 移除 `.a` 并插入 `.other`（LIFO 复用同一 CascadeNodeId）：
    // `.b`（受 `.a + .b` 控制）与 `.c`（受 `.c:has(+ .a)` 控制）必须全部按 PresentationKey 变化标脏。
    app.click_label("toggle").expect("toggle to other");
    let u2 = app.presentation_update().expect("u2");
    let s2 = Scene::build_cached_with_delta(
        u2.snapshot(),
        u2.delta(),
        vp(300.0, 200.0),
        &env,
        &idle,
        &mut cache,
    )
    .expect("s2");
    assert_eq!(s2.layout_stats().full_rebuilds(), 0);
    assert!(
        s2.layout_stats().styles_resolved() < s2.elements().len() as u64,
        "adjacent ABA topology delta must stay incremental (resolved={} / total={})",
        s2.layout_stats().styles_resolved(),
        s2.elements().len()
    );
    assert_eq!(
        s2.node(b_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0x22, 0x22, 0x22, 255])),
        ".a + .b must invalidate when adjacent sibling is replaced in the same CascadeNodeId slot"
    );
    assert_eq!(
        s2.node(c_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0x11, 0x11, 0x11, 255])),
        ".c:has(+ .a) must invalidate when adjacent sibling is replaced in the same CascadeNodeId slot"
    );
    assert_scene_matches_fresh(
        &s2,
        u2.snapshot(),
        vp(300.0, 200.0),
        &env,
        &idle,
        "adj-aba-off",
    );

    // 同 delta 切回 `.a`：两边再次恢复激活色。
    app.click_label("toggle").expect("toggle back to a");
    let u3 = app.presentation_update().expect("u3");
    let s3 = Scene::build_cached_with_delta(
        u3.snapshot(),
        u3.delta(),
        vp(300.0, 200.0),
        &env,
        &idle,
        &mut cache,
    )
    .expect("s3");
    assert_eq!(s3.layout_stats().full_rebuilds(), 0);
    assert_eq!(
        s3.node(b_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0xcc, 0x22, 0x22, 255]))
    );
    assert_eq!(
        s3.node(c_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0x00, 0xaa, 0x44, 255]))
    );
    assert_scene_matches_fresh(
        &s3,
        u3.snapshot(),
        vp(300.0, 200.0),
        &env,
        &idle,
        "adj-aba-on",
    );
}

#[test]
fn topology_delta_multi_combinator_reverse_deps_survive_slot_reuse() {
    use zenui::prelude::*;

    #[component]
    fn MultiCombAbaView() -> MountResult<MountPlan> {
        css! {
            .a:hover + .b .inner { background-color: #dd3333; }
            .inner { background-color: #333333; }
        }
        let swap = signal(false);
        view! {
            <view>
                <button aria:label="swap" on:click={move || swap.set(true)}>"Swap"</button>
                <view>
                    <Show when={move || !swap.get()}>
                        <view aria:label="a1" class="a" />
                    </Show>
                    <Show when={move || swap.get()}>
                        <view aria:label="a2" class="a" />
                    </Show>
                    <view class="b">
                        <view aria:label="inner" class="inner" />
                    </view>
                </view>
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <MultiCombAbaView /> }).expect("mount");
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let idle = InteractionPaths::default();
    let u1 = app.presentation_update().expect("u1");
    let a1_id = u1.snapshot().find_label("a1").expect("a1").id();
    let inner_id = u1.snapshot().find_label("inner").expect("inner").id();
    let _s1 =
        Scene::build_cached(u1.snapshot(), vp(300.0, 200.0), &env, &idle, &mut cache).expect("s1");

    // 先悬停 a1 确认多组合子反向依赖边生效，再移开。
    let hover_a1 = InteractionPaths::new(vec![a1_id], vec![], vec![], 1);
    let s_hov1 = Scene::build_cached_with_delta(
        u1.snapshot(),
        None,
        vp(300.0, 200.0),
        &env,
        &hover_a1,
        &mut cache,
    )
    .expect("hover a1");
    assert_eq!(
        s_hov1.node(inner_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0xdd, 0x33, 0x33, 255]))
    );
    let _ = Scene::build_cached_with_delta(
        u1.snapshot(),
        None,
        vp(300.0, 200.0),
        &env,
        &idle,
        &mut cache,
    )
    .expect("idle");

    // 同一 delta 移除 a1 并插入 a2（复用 slot）：悬停 a2 后 .inner 仍必须命中反向依赖更新。
    app.click_label("swap").expect("swap");
    let u2 = app.presentation_update().expect("u2");
    let a2_id = u2.snapshot().find_label("a2").expect("a2").id();
    let s2 = Scene::build_cached_with_delta(
        u2.snapshot(),
        u2.delta(),
        vp(300.0, 200.0),
        &env,
        &idle,
        &mut cache,
    )
    .expect("s2");
    assert_eq!(s2.layout_stats().full_rebuilds(), 0);
    assert!(
        s2.layout_stats().styles_resolved() < s2.elements().len() as u64,
        "multi-combinator topology delta must stay incremental (resolved={} / total={})",
        s2.layout_stats().styles_resolved(),
        s2.elements().len()
    );
    let hover_a2 = InteractionPaths::new(vec![a2_id], vec![], vec![], 2);
    let s3 = Scene::build_cached_with_delta(
        u2.snapshot(),
        None,
        vp(300.0, 200.0),
        &env,
        &hover_a2,
        &mut cache,
    )
    .expect("hover a2");
    assert_eq!(s3.layout_stats().full_rebuilds(), 0);
    assert_eq!(
        s3.node(inner_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0xdd, 0x33, 0x33, 255])),
        "multi-combinator reverse_deps must survive LIFO slot reuse"
    );
    assert!(
        s3.layout_stats().styles_resolved() < s3.elements().len() as u64,
        "hover after slot reuse must stay incremental (resolved={} / total={})",
        s3.layout_stats().styles_resolved(),
        s3.elements().len()
    );
    assert_scene_matches_fresh(
        &s3,
        u2.snapshot(),
        vp(300.0, 200.0),
        &env,
        &hover_a2,
        "multi-comb-aba",
    );
}

#[test]
fn windowed_for_empty_transitions_invalidate_non_has_structural_dependents() {
    use zenui::prelude::*;

    #[component]
    fn WindowedEmptyView() -> MountResult<MountPlan> {
        css! {
            .list:empty + .banner { background-color: #00aa44; }
            .banner { background-color: #111111; }
        }
        let store = TodoStore::new();
        let rows = {
            let store = store.clone();
            memo(move || store.rows(TodoFilter::All))
        };
        let add_store = store.clone();
        let clear_store = store.clone();
        view! {
            <view>
                <button aria:label="add" on:click={move || -> Result<(), WriteError> {
                    add_store.insert("item-1")?;
                    Ok(())
                }}>"Add"</button>
                <button aria:label="clear" on:click={move || -> Result<(), WriteError> {
                    if let Some(first) = clear_store.ids().into_iter().next() {
                        clear_store.remove(first)?;
                    }
                    Ok(())
                }}>"Clear"</button>
                <view aria:label="list" class="list">
                    <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                        {move |_row: RowView<TodoRow>| view! { <text>"row"</text> }}
                    </For>
                </view>
                <view aria:label="banner" class="banner" />
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <WindowedEmptyView /> })
        .expect("mount");

    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let idle = InteractionPaths::default();
    let u0 = app.presentation_update().expect("u0");
    let banner_id = u0.snapshot().find_label("banner").expect("banner").id();
    let s0 =
        Scene::build_cached(u0.snapshot(), vp(300.0, 200.0), &env, &idle, &mut cache).expect("s0");
    assert_eq!(
        s0.node(banner_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0x00, 0xaa, 0x44, 255])),
        "0-row windowed For with synthetic spacers must match .list:empty + .banner"
    );

    // 0 -> 1 行：合成 spacer 仍存在，但非 spacer 子元素从 0 变为 1，必须唤醒 `.list:empty + .banner`。
    app.click_label("add").expect("add row");
    let u1 = app.presentation_update().expect("u1");
    let s1 = Scene::build_cached_with_delta(
        u1.snapshot(),
        u1.delta(),
        vp(300.0, 200.0),
        &env,
        &idle,
        &mut cache,
    )
    .expect("s1");
    assert_eq!(s1.layout_stats().full_rebuilds(), 0);
    assert_eq!(
        s1.node(banner_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0x11, 0x11, 0x11, 255])),
        "0 -> 1 windowed For row must invalidate .list:empty + .banner"
    );
    assert_scene_matches_fresh(
        &s1,
        u1.snapshot(),
        vp(300.0, 200.0),
        &env,
        &idle,
        "win-empty-0-to-1",
    );

    // 1 -> 0 行：删除最后一行回到仅剩合成 spacer，`.list:empty + .banner` 必须重新生效。
    app.click_label("clear").expect("clear row");
    let u2 = app.presentation_update().expect("u2");
    let s2 = Scene::build_cached_with_delta(
        u2.snapshot(),
        u2.delta(),
        vp(300.0, 200.0),
        &env,
        &idle,
        &mut cache,
    )
    .expect("s2");
    assert_eq!(s2.layout_stats().full_rebuilds(), 0);
    assert_eq!(
        s2.node(banner_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0x00, 0xaa, 0x44, 255])),
        "1 -> 0 windowed For row must re-activate .list:empty + .banner"
    );
    assert_scene_matches_fresh(
        &s2,
        u2.snapshot(),
        vp(300.0, 200.0),
        &env,
        &idle,
        "win-empty-1-to-0",
    );
}

#[test]
fn incremental_viewport_resize_matches_fresh_across_media_units_fixed_cb_and_containers() {
    use zenui::prelude::*;

    #[component]
    fn VpPropBox() -> MountResult<MountPlan> {
        css! {
            @property --vp-pad {
                syntax: "<length>";
                inherits: true;
                initial-value: 1vw;
            }
            .vp-prop {
                padding-left: var(--vp-pad);
                height: 20px;
                background-color: #123456;
            }
        }
        view! { <view aria:label="vp-prop-box" class="vp-prop" /> }
    }

    #[component]
    fn ResizeOracleView() -> MountResult<MountPlan> {
        css! {
            .shell {
                display: flex;
                flex-direction: row;
                width: 100%;
                min-height: 100%;
            }
            .sidebar {
                width: 200px;
                flex-shrink: 0;
                container-type: inline-size;
                background-color: #111111;
            }
            .sidebar-badge {
                width: 80px;
                height: 24px;
                background-color: #222222;
            }
            @container (min-width: 180px) {
                .sidebar-badge {
                    background-color: #336699;
                }
            }
            .fixed-toast {
                position: fixed;
                right: 12px;
                bottom: 16px;
                width: 120px;
                height: 36px;
                background-color: #aa2244;
            }
            .main {
                flex-grow: 1;
                container-type: inline-size;
                padding: 16px;
                --dyn-gap: 2vw;
            }
            .static-card {
                width: 100%;
                height: 40px;
                background-color: #444444;
            }
            .media-banner {
                width: 100%;
                height: 32px;
                background-color: #555555;
            }
            @media (min-width: 768px) {
                .media-banner {
                    background-color: #00aa44;
                    height: 48px;
                }
            }
            @media (min-height: 620px) {
                .media-banner {
                    border-width: 2px;
                    border-color: #ffffff;
                }
            }
            @media (orientation: portrait) {
                .static-card {
                    border-width: 3px;
                    border-color: #ffaa00;
                }
            }
            .vw-box {
                width: calc(50% + var(--dyn-gap));
                height: 10vh;
                background-color: #2288cc;
            }
            .fluid-cq {
                height: 28px;
                background-color: #666666;
            }
            @container (min-width: 500px) {
                .fluid-cq {
                    background-color: #9933cc;
                }
            }
        }
        view! {
            <view class="shell">
                <view aria:label="sidebar" class="sidebar">
                    <view aria:label="sidebar-badge" class="sidebar-badge" />
                    <view aria:label="fixed-toast" class="fixed-toast" />
                </view>
                <view aria:label="main" class="main">
                    <view aria:label="static-card" class="static-card" />
                    <view aria:label="media-banner" class="media-banner" />
                    <view aria:label="vw-box" class="vw-box" />
                    <VpPropBox />
                    <view aria:label="fluid-cq" class="fluid-cq" />
                </view>
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <ResizeOracleView /> }).expect("mount");
    let u0 = app.presentation_update().expect("u0");
    let snap = u0.snapshot();
    let toast_id = snap.find_label("fixed-toast").expect("toast").id();
    let banner_id = snap.find_label("media-banner").expect("banner").id();
    let vw_id = snap.find_label("vw-box").expect("vw").id();
    let cq_id = snap.find_label("fluid-cq").expect("cq").id();

    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let idle = InteractionPaths::default();

    // 初始帧（700×600，1.0x，横屏，< 768px，main 宽 500 - 32 = 468px < 500px）
    let s0 = Scene::build_cached(snap, vp(700.0, 600.0), &env, &idle, &mut cache).expect("s0");
    assert_eq!(s0.layout_stats().full_rebuilds(), 1);
    assert_eq!(
        s0.node(banner_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0x55, 0x55, 0x55, 255]))
    );

    // 1. 同侧微小宽度变化（700 -> 720）：未跨任何 @media 断点，仅 vw-box 重解析，fixed-toast 随新视口右移。
    let s1 = Scene::build_cached(snap, vp(720.0, 600.0), &env, &idle, &mut cache).expect("s1");
    assert_eq!(s1.layout_stats().full_rebuilds(), 0);
    assert!(
        s1.layout_stats().styles_resolved() < snap.elements().count() as u64,
        "steady-state width resize must only re-resolve vw-dependent elements, saw {}",
        s1.layout_stats().styles_resolved()
    );
    assert!(
        (s1.node(toast_id).unwrap().rect().right() - (720.0 - 12.0)).abs() < 1.0,
        "position: fixed inside fixed-width sidebar must follow viewport width"
    );
    assert_scene_matches_fresh(&s1, snap, vp(720.0, 600.0), &env, &idle, "vp-720x600");

    // 2. 跨越 @media (min-width: 768px) 与 @container (min-width: 500px) 断点（720 -> 768 -> 769 -> 767）
    for (w, h, scale, tag) in [
        (767.0, 600.0, 1.0, "vp-767x600"),
        (768.0, 600.0, 1.0, "vp-768x600"),
        (769.0, 600.0, 1.0, "vp-769x600"),
        (767.0, 600.0, 1.0, "vp-767-back"),
        (820.0, 600.0, 1.0, "vp-820-cq"),
        (820.0, 600.0, 2.0, "vp-dpr-2x"),
        (820.0, 600.0, 1.0, "vp-dpr-1x"),
        (500.0, 800.0, 1.0, "vp-portrait"),
        (900.0, 640.0, 1.0, "vp-landscape"),
    ] {
        let next_vp = Viewport::new(w, h, scale).expect("vp");
        let sc = Scene::build_cached(snap, next_vp, &env, &idle, &mut cache).expect(tag);
        assert_eq!(sc.layout_stats().full_rebuilds(), 0, "{tag}");
        assert_scene_matches_fresh(&sc, snap, next_vp, &env, &idle, tag);
    }

    // 3. 验证最终 900×640 下各动态节点状态与几何严格正确。
    let s_final =
        Scene::build_cached(snap, vp(900.0, 640.0), &env, &idle, &mut cache).expect("final");
    assert_eq!(
        s_final
            .node(banner_id)
            .unwrap()
            .resolved_style()
            .background(),
        Some(Color::Literal([0x00, 0xaa, 0x44, 255]))
    );
    assert_eq!(
        s_final.node(cq_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0x99, 0x33, 0xcc, 255]))
    );
    assert!((s_final.node(vw_id).unwrap().rect().height - 64.0).abs() < 1.0);
    assert!((s_final.node(toast_id).unwrap().rect().right() - (900.0 - 12.0)).abs() < 1.0);
    assert!((s_final.node(toast_id).unwrap().rect().bottom() - (640.0 - 16.0)).abs() < 1.0);

    // 4. 200 步连续拖拽（含 `calc(50% + 2vw)`），验证 `CalcArena` 在线紧凑回收全程零全量重建。
    for step in 0..200 {
        let w = 780.0 + (step as f32) * 1.5;
        let h = 580.0 + ((step % 40) as f32);
        let drag_vp = vp(w, h);
        let sc = Scene::build_cached(snap, drag_vp, &env, &idle, &mut cache).expect("drag");
        assert_eq!(
            sc.layout_stats().full_rebuilds(),
            0,
            "step {step} must never trigger full rebuild"
        );
    }
    let last_vp = vp(780.0 + 199.0 * 1.5, 580.0 + 39.0);
    let sc_last = Scene::build_cached(snap, last_vp, &env, &idle, &mut cache).expect("last");
    assert_scene_matches_fresh(&sc_last, snap, last_vp, &env, &idle, "after-200-step-drag");
}

#[test]
fn pure_static_page_resize_resolves_zero_styles_and_dpr_only_skips_layout() {
    use zenui::prelude::*;

    #[component]
    fn StaticPage() -> MountResult<MountPlan> {
        css! {
            .wrap { display: flex; flex-direction: column; padding: 12px; gap: 8px; }
            .row { display: flex; flex-direction: row; gap: 8px; }
            .card { flex-grow: 1; height: 48px; background-color: #20242c; }
        }
        view! {
            <view class="wrap">
                <view class="row">
                    <view aria:label="c1" class="card"><text>"Hello"</text></view>
                    <view aria:label="c2" class="card"><text>"World"</text></view>
                </view>
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <StaticPage /> }).expect("mount");
    let u0 = app.presentation_update().expect("u0");
    let snap = u0.snapshot();
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let idle = InteractionPaths::default();

    let _ = Scene::build_cached(snap, vp(800.0, 600.0), &env, &idle, &mut cache).expect("init");
    let resized =
        Scene::build_cached(snap, vp(960.0, 640.0), &env, &idle, &mut cache).expect("resize");
    assert_eq!(resized.layout_stats().full_rebuilds(), 0);
    assert_eq!(
        resized.layout_stats().styles_resolved(),
        0,
        "page without @media or viewport units must resolve 0 styles on resize"
    );
    assert_scene_matches_fresh(
        &resized,
        snap,
        vp(960.0, 640.0),
        &env,
        &idle,
        "static-resize",
    );

    let dpr_only_vp = Viewport::new(960.0, 640.0, 2.0).expect("dpr");
    let dpr_only =
        Scene::build_cached(snap, dpr_only_vp, &env, &idle, &mut cache).expect("dpr-only");
    assert_eq!(dpr_only.layout_stats().full_rebuilds(), 0);
    assert_eq!(dpr_only.layout_stats().styles_resolved(), 0);
    assert_eq!(dpr_only.layout_stats().nodes_recomputed(), 0);
    assert_scene_matches_fresh(&dpr_only, snap, dpr_only_vp, &env, &idle, "dpr-only");
}

#[test]
fn incremental_viewport_resize_handles_non_root_cb_oof_replaced_image_container_hysteresis_and_drag_over()
 {
    use zenui::prelude::*;

    // 1. 非根包含块托管 OOF 后代 + 无缓存 `<image>` 替换叶（fixed 与 vw）+ `@media (aspect-ratio)` 零视口。
    #[component]
    fn NonRootCbAndImageView() -> MountResult<MountPlan> {
        css! {
            .rel-cb { position: relative; width: 100%; height: 120px; }
            .fixed-wrap { width: 200px; height: 100px; }
            .abs-child { position: absolute; right: 10px; top: 10px; width: 50px; height: 20px; background-color: #112233; }
            .img-row { width: 200px; height: 40px; display: flex; flex-direction: row; }
            .vw-img { width: 10vw; height: 20px; }
            .fixed-img { position: fixed; right: 12px; bottom: 16px; width: 24px; height: 24px; }
            .ratio-box { width: 40px; height: 20px; background-color: #333333; }
            @media (orientation: landscape) { .ratio-box { background-color: #00ff00; } }
        }
        view! {
            <view class="flex flex-col">
                <view aria:label="rel-cb" class="rel-cb">
                    <view class="fixed-wrap">
                        <view class="fixed-wrap">
                            <view aria:label="abs-child" class="abs-child" />
                        </view>
                    </view>
                </view>
                <view class="fixed-wrap">
                    <view class="img-row">
                        <image aria:label="vw-img" class="vw-img" />
                        <view aria:label="img-sib" class="w-[40px] h-[20px]" />
                    </view>
                </view>
                <view class="fixed-wrap">
                    <view class="fixed-wrap">
                        <image aria:label="fixed-img" class="fixed-img" />
                    </view>
                </view>
                <view aria:label="ratio-box" class="ratio-box" />
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <NonRootCbAndImageView /> })
        .expect("mount");
    let u0 = app.presentation_update().expect("u0");
    let snap = u0.snapshot();
    let abs_id = snap.find_label("abs-child").expect("abs").id();
    let vw_img_id = snap.find_label("vw-img").expect("vw-img").id();
    let sib_id = snap.find_label("img-sib").expect("img-sib").id();
    let fixed_img_id = snap.find_label("fixed-img").expect("fixed-img").id();
    let ratio_id = snap.find_label("ratio-box").expect("ratio").id();

    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let idle = InteractionPaths::default();

    let _ = Scene::build_cached(snap, vp(700.0, 600.0), &env, &idle, &mut cache).expect("700");
    let s900 = Scene::build_cached(snap, vp(900.0, 600.0), &env, &idle, &mut cache).expect("900");
    assert_eq!(s900.layout_stats().full_rebuilds(), 0);
    assert!(
        (s900.node(abs_id).unwrap().rect().x - 840.0).abs() < 1.0,
        "non-root CB hoisted abs child must move to x=840, got {:?}",
        s900.node(abs_id).unwrap().rect()
    );
    assert!(
        (s900.node(vw_img_id).unwrap().rect().width - 90.0).abs() < 1.0
            && (s900.node(sib_id).unwrap().rect().x - 90.0).abs() < 1.0,
        "replaced <image> with 10vw must dirty parent container cache"
    );
    assert!(
        (s900.node(fixed_img_id).unwrap().rect().right() - (900.0 - 12.0)).abs() < 1.0,
        "fixed <image> inside fixed-size wrapper must follow viewport"
    );
    assert_scene_matches_fresh(
        &s900,
        snap,
        vp(900.0, 600.0),
        &env,
        &idle,
        "non-root-cb-900",
    );

    // 零视口 -> 竖屏 -> 零视口 -> 横屏：验证 `@media (min-aspect-ratio: 1/1)` 全程与预言机等价。
    for (w, h, tag) in [
        (0.0, 0.0, "ar-0x0"),
        (0.0, 100.0, "ar-0x100"),
        (0.0, 0.0, "ar-back-0x0"),
        (800.0, 600.0, "ar-800x600"),
    ] {
        let sc = Scene::build_cached(snap, vp(w, h), &env, &idle, &mut cache).expect(tag);
        assert_eq!(sc.layout_stats().full_rebuilds(), 0, "{tag}");
        assert_scene_matches_fresh(&sc, snap, vp(w, h), &env, &idle, tag);
    }
    assert_eq!(
        Scene::build_cached(snap, vp(0.0, 100.0), &env, &idle, &mut cache)
            .expect("0x100")
            .node(ratio_id)
            .unwrap()
            .resolved_style()
            .background(),
        Some(Color::Literal([0x33, 0x33, 0x33, 255]))
    );

    // 2. 无关系选择器、无 `@media` 的纯 `vw` 驱动内容定宽 `@container` 滞回对拍
    //    （直接覆盖 `TreeRelationFacts == None` 路径，且验证同表无关兄弟不被唤醒）。
    #[component]
    fn RelationFreeVwContainerHysteresisView() -> MountResult<MountPlan> {
        css! {
            .outer { display: flex; flex-direction: column; }
            .cq-box { container-type: inline-size; align-self: flex-start; }
            .driver { width: 25vw; height: 10px; }
            .hyst-child { width: 100px; height: 20px; background-color: #111111; }
            .unrelated-a { width: 40px; height: 10px; }
            .unrelated-b { width: 40px; height: 10px; }
            .unrelated-c { width: 40px; height: 10px; }
            @container (min-width: 150px) { .hyst-child { width: 200px; background-color: #00ff00; } }
        }
        view! {
            <view class="outer">
                <view aria:label="cq-box" class="cq-box">
                    <view aria:label="driver" class="driver" />
                    <view aria:label="hyst-child" class="hyst-child" />
                </view>
                <view class="unrelated-a" />
                <view class="unrelated-b" />
                <view class="unrelated-c" />
            </view>
        }
    }

    let mut app2 = Runtime::new();
    app2.mount(|| view! { <RelationFreeVwContainerHysteresisView /> })
        .expect("mount2");
    let u2 = app2.presentation_update().expect("u2");
    let snap2 = u2.snapshot();
    let hyst_id = snap2.find_label("hyst-child").expect("hyst").id();
    let cq_box_id = snap2.find_label("cq-box").expect("cq-box").id();

    let mut cache2 = SceneCache::new();
    let s_wide =
        Scene::build_cached(snap2, vp(800.0, 600.0), &env, &idle, &mut cache2).expect("wide");
    assert_scene_matches_fresh(&s_wide, snap2, vp(800.0, 600.0), &env, &idle, "hyst-wide");
    assert!((s_wide.node(hyst_id).unwrap().rect().width - 200.0).abs() < 1.0);
    assert_eq!(
        s_wide.node(hyst_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0x00, 0xff, 0x00, 255]))
    );

    // 缩回 400×600（driver = 25vw = 100px < 150px）：不得滞回在 200px 绿色态，且同表无关兄弟跳过重求值。
    let s_narrow =
        Scene::build_cached(snap2, vp(400.0, 600.0), &env, &idle, &mut cache2).expect("narrow");
    assert_eq!(s_narrow.layout_stats().full_rebuilds(), 0);
    assert!(
        s_narrow.layout_stats().styles_resolved() < snap2.elements().count() as u64,
        "unrelated siblings in same css! sheet must not be woken on container resize, saw {}",
        s_narrow.layout_stats().styles_resolved()
    );
    assert_scene_matches_fresh(
        &s_narrow,
        snap2,
        vp(400.0, 600.0),
        &env,
        &idle,
        "hyst-narrow-400",
    );
    assert!((s_narrow.node(cq_box_id).unwrap().rect().width - 100.0).abs() < 1.0);
    assert!((s_narrow.node(hyst_id).unwrap().rect().width - 100.0).abs() < 1.0);
    assert_eq!(
        s_narrow
            .node(hyst_id)
            .unwrap()
            .resolved_style()
            .background(),
        Some(Color::Literal([0x11, 0x11, 0x11, 255]))
    );

    // 3. 同一无关系选择器树在纯 DPR 变化与重新放大回 800×600 时仍保持零全量重建与预言机等价。
    let vp_400_2x = Viewport::new(400.0, 600.0, 2.0).expect("400-2x");
    let s_dpr = Scene::build_cached(snap2, vp_400_2x, &env, &idle, &mut cache2).expect("dpr-2x");
    assert_eq!(s_dpr.layout_stats().full_rebuilds(), 0);
    assert_eq!(s_dpr.layout_stats().styles_resolved(), 0);
    assert_scene_matches_fresh(&s_dpr, snap2, vp_400_2x, &env, &idle, "hyst-dpr-2x");

    let s_wide_again =
        Scene::build_cached(snap2, vp(800.0, 600.0), &env, &idle, &mut cache2).expect("wide-2");
    assert_eq!(s_wide_again.layout_stats().full_rebuilds(), 0);
    assert_scene_matches_fresh(
        &s_wide_again,
        snap2,
        vp(800.0, 600.0),
        &env,
        &idle,
        "hyst-wide-again",
    );
    assert!((s_wide_again.node(hyst_id).unwrap().rect().width - 200.0).abs() < 1.0);
    assert_eq!(
        s_wide_again
            .node(hyst_id)
            .unwrap()
            .resolved_style()
            .background(),
        Some(Color::Literal([0x00, 0xff, 0x00, 255]))
    );

    // 4. 运行时动态注入属性 `[data-drag-over]` 门控的 `@container` 规则在建树时属性尚未存在，
    //    随后经 `sync_interaction_incremental` 注入并缩放视口时不得滞回在旧容器宽度。
    #[component]
    fn DragOverContainerHysteresisView() -> MountResult<MountPlan> {
        css! {
            .outer { display: flex; flex-direction: column; }
            .cq-box { container-type: inline-size; align-self: flex-start; }
            .driver { width: 25vw; height: 10px; }
            .drop-zone { width: 100px; height: 20px; background-color: #111111; }
            @container (min-width: 150px) {
                .drop-zone[data-drag-over] { width: 200px; background-color: #00ff00; }
            }
        }
        view! {
            <view class="outer">
                <view aria:label="cq-box" class="cq-box">
                    <view aria:label="driver" class="driver" />
                    <view aria:label="drop-zone" class="drop-zone" />
                </view>
            </view>
        }
    }

    let mut app3 = Runtime::new();
    app3.mount(|| view! { <DragOverContainerHysteresisView /> })
        .expect("mount3");
    let u3 = app3.presentation_update().expect("u3");
    let snap3 = u3.snapshot();
    let drop_id = snap3.find_label("drop-zone").expect("drop").id();
    let cq3_id = snap3.find_label("cq-box").expect("cq3").id();
    let drag_env = SceneEnv::default().with_drag_over(Some(drop_id));

    let mut cache3 = SceneCache::new();
    // 帧 1：无拖拽态建树（此时 `data-drag-over` 缺席）。
    let d1 = Scene::build_cached(snap3, vp(800.0, 600.0), &env, &idle, &mut cache3).expect("d1");
    assert!((d1.node(drop_id).unwrap().rect().width - 100.0).abs() < 1.0);
    // 帧 2：拖拽进入，原地注入 `data-drag-over` 并命中 `@container (min-width: 150px)`。
    let d2 =
        Scene::build_cached(snap3, vp(800.0, 600.0), &drag_env, &idle, &mut cache3).expect("d2");
    assert_eq!(d2.layout_stats().full_rebuilds(), 0);
    assert!((d2.node(drop_id).unwrap().rect().width - 200.0).abs() < 1.0);
    assert_eq!(
        d2.node(drop_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0x00, 0xff, 0x00, 255]))
    );
    assert_scene_matches_fresh(
        &d2,
        snap3,
        vp(800.0, 600.0),
        &drag_env,
        &idle,
        "drag-cq-wide",
    );
    // 帧 3：保持拖拽态并将视口缩至 400×600（driver = 100px < 150px），必须退回 100px 基准态。
    let d3 =
        Scene::build_cached(snap3, vp(400.0, 600.0), &drag_env, &idle, &mut cache3).expect("d3");
    assert_eq!(d3.layout_stats().full_rebuilds(), 0);
    assert!((d3.node(cq3_id).unwrap().rect().width - 100.0).abs() < 1.0);
    assert!((d3.node(drop_id).unwrap().rect().width - 100.0).abs() < 1.0);
    assert_eq!(
        d3.node(drop_id).unwrap().resolved_style().background(),
        Some(Color::Literal([0x11, 0x11, 0x11, 255]))
    );
    assert_scene_matches_fresh(
        &d3,
        snap3,
        vp(400.0, 600.0),
        &drag_env,
        &idle,
        "drag-cq-narrow",
    );
    // 帧 4：再放大回 800×600，重新激活 200px 绿色态并与预言机一致。
    let d4 =
        Scene::build_cached(snap3, vp(800.0, 600.0), &drag_env, &idle, &mut cache3).expect("d4");
    assert_eq!(d4.layout_stats().full_rebuilds(), 0);
    assert!((d4.node(drop_id).unwrap().rect().width - 200.0).abs() < 1.0);
    assert_scene_matches_fresh(
        &d4,
        snap3,
        vp(800.0, 600.0),
        &drag_env,
        &idle,
        "drag-cq-wide-again",
    );
}
