//! S07 增量发射、O(K) 绘制 diff、空间网格与 `a11y_generation` 确定性验证（ADR-0078）。
//!
//! 覆盖：
//! 1. 1,000+ 节点 `hover_1k` 级联界面上的端到端 O(K) 五项计数与全量 `Scene::build_with` 结构等价；
//! 2. Tier 1A（颜色过渡）与 Tier 1B（`EffectNode.opacity` 区间 `(0, 1)` 原地更新）60fps 增量动画；
//! 3. 全部不可增量路径的安全回退（`opacity` 跨 `0`/`1`、`visibility`、`transform`、继承 `cursor`、
//!    祖先 `text-decoration` 传播、伪元素宿主、大阴影跨 128px 网格边界、焦点与滚动）；
//! 4. 斜体字形外伸与 `text-shadow` 墨迹边界覆盖；
//! 5. `restore_motion_checkpoint` 与 `clear_overlay_animations` 强制清零发射基线。

#![allow(unused_braces)]

use std::time::Duration;

use zenui::prelude::*;
use zenui_demo::{TodoFilter, TodoRow, TodoStore};
use zenui_presentation::{PresentationSnapshot, SnapshotElement, SnapshotNode};
use zenui_render::{
    Damage, InteractionPaths, PaintCache, Rect, Scene, SceneCache, SceneEnv, Viewport,
    accessibility, planned_encode_ops,
};

fn damage_union(damage: &Damage) -> Option<Rect> {
    let mut out: Option<Rect> = None;
    for &r in damage.rects() {
        out = Some(match out {
            None => r,
            Some(acc) => {
                let x = acc.x.min(r.x);
                let y = acc.y.min(r.y);
                let right = acc.right().max(r.right());
                let bottom = acc.bottom().max(r.bottom());
                Rect::new(x, y, right - x, bottom - y)
            }
        });
    }
    out
}

fn path_to_root(snapshot: &PresentationSnapshot, target: NodeId) -> Vec<NodeId> {
    fn find(node: &SnapshotNode, target: NodeId, out: &mut Vec<NodeId>) -> bool {
        let SnapshotNode::Element(el) = node else {
            return false;
        };
        out.push(el.id());
        if el.id() == target || el.children().any(|child| find(child, target, out)) {
            return true;
        }
        out.pop();
        false
    }
    let mut out = Vec::new();
    if snapshot
        .roots()
        .iter()
        .any(|root| find(root, target, &mut out))
    {
        out.reverse();
        out
    } else {
        Vec::new()
    }
}

fn assert_scene_equivalent(
    incremental: &Scene,
    oracle: &Scene,
    snapshot: &PresentationSnapshot,
    label: &str,
) {
    assert_eq!(
        incremental.elements().len(),
        oracle.elements().len(),
        "{label}: element count diverged"
    );
    for (idx, (inc, ora)) in incremental
        .elements()
        .iter()
        .zip(oracle.elements().iter())
        .enumerate()
    {
        assert_eq!(inc.id(), ora.id(), "{label}: element[{idx}] id diverged");
        assert_eq!(
            inc.rect(),
            ora.rect(),
            "{label}: element[{idx}] rect diverged"
        );
        assert_eq!(
            inc.target_visual_bounds(),
            ora.target_visual_bounds(),
            "{label}: element[{idx}] target_visual_bounds diverged"
        );
        assert_eq!(
            inc.content_rect(),
            ora.content_rect(),
            "{label}: element[{idx}] content_rect diverged"
        );
        assert_eq!(
            inc.clip(),
            ora.clip(),
            "{label}: element[{idx}] clip diverged"
        );
        assert_eq!(
            inc.resolved_style(),
            ora.resolved_style(),
            "{label}: element[{idx}] resolved_style diverged"
        );
        assert_eq!(
            inc.text().len(),
            ora.text().len(),
            "{label}: element[{idx}] text run count diverged"
        );
        for (ri, (a, b)) in inc.text().iter().zip(ora.text().iter()).enumerate() {
            assert_eq!(
                a.font().index,
                b.font().index,
                "{label}: element[{idx}].text[{ri}] font index"
            );
            assert_eq!(
                a.font().data.as_ref(),
                b.font().data.as_ref(),
                "{label}: element[{idx}].text[{ri}] font bytes"
            );
            assert_eq!(
                a.font_size(),
                b.font_size(),
                "{label}: element[{idx}].text[{ri}] font_size"
            );
            assert_eq!(
                a.normalized_coords(),
                b.normalized_coords(),
                "{label}: element[{idx}].text[{ri}] normalized_coords"
            );
            assert_eq!(
                a.baseline(),
                b.baseline(),
                "{label}: element[{idx}].text[{ri}] baseline"
            );
            assert_eq!(
                a.glyphs(),
                b.glyphs(),
                "{label}: element[{idx}].text[{ri}] glyphs"
            );
            assert_eq!(
                a.skew_degrees(),
                b.skew_degrees(),
                "{label}: element[{idx}].text[{ri}] skew"
            );
            assert_eq!(
                a.underline_thickness(),
                b.underline_thickness(),
                "{label}: element[{idx}].text[{ri}] underline_thickness"
            );
            assert_eq!(
                a.color_glyph_format(),
                b.color_glyph_format(),
                "{label}: element[{idx}].text[{ri}] color_format"
            );
        }
        assert_eq!(
            inc.visual(),
            ora.visual(),
            "{label}: element[{idx}] visual diverged"
        );
        assert_eq!(
            inc.hovered(),
            ora.hovered(),
            "{label}: element[{idx}] hovered diverged"
        );
        assert_eq!(
            inc.pointer_pressed(),
            ora.pointer_pressed(),
            "{label}: element[{idx}] pointer_pressed diverged"
        );
        assert_eq!(
            inc.cursor(),
            ora.cursor(),
            "{label}: element[{idx}] cursor diverged"
        );
    }
    assert_eq!(
        incremental.scrollbars(),
        oracle.scrollbars(),
        "{label}: scrollbars diverged"
    );
    assert_eq!(
        incremental.scroll_containers().len(),
        oracle.scroll_containers().len(),
        "{label}: scroll_containers count diverged"
    );
    for (i, (a, b)) in incremental
        .scroll_containers()
        .iter()
        .zip(oracle.scroll_containers().iter())
        .enumerate()
    {
        assert_eq!(
            a.scrollbar_width(),
            b.scrollbar_width(),
            "{label}: scroll_containers[{i}] scrollbar_width diverged"
        );
        assert_eq!(
            a.content_width(),
            b.content_width(),
            "{label}: scroll_containers[{i}] content_width diverged"
        );
        assert_eq!(
            a.content_height(),
            b.content_height(),
            "{label}: scroll_containers[{i}] content_height diverged"
        );
        assert_eq!(
            a.max_offset(),
            b.max_offset(),
            "{label}: scroll_containers[{i}] max_offset diverged"
        );
        assert_eq!(
            incremental.scroll_snap_targets(a.node()),
            oracle.scroll_snap_targets(b.node()),
            "{label}: scroll_containers[{i}] snap_targets diverged"
        );
    }
    assert_eq!(
        incremental.scroll_snap_targets(None),
        oracle.scroll_snap_targets(None),
        "{label}: root snap_targets diverged"
    );
    assert_eq!(
        incremental.decorations(),
        oracle.decorations(),
        "{label}: scene decorations diverged"
    );

    let inc_vis: Vec<NodeId> = incremental.visible_elements().map(|e| e.id()).collect();
    let ora_vis: Vec<NodeId> = oracle.visible_elements().map(|e| e.id()).collect();
    assert_eq!(inc_vis, ora_vis, "{label}: visible_elements diverged");

    let inc_a11y = accessibility::build(snapshot, incremental, "test", true);
    let ora_a11y = accessibility::build(snapshot, oracle, "test", true);
    assert_eq!(
        inc_a11y.node_count(),
        ora_a11y.node_count(),
        "{label}: accessibility tree node count diverged"
    );
    for (i, (a, b)) in inc_a11y.iter().zip(ora_a11y.iter()).enumerate() {
        assert_eq!(a.name(), b.name(), "{label}: a11y[{i}] name diverged");
        assert_eq!(a.rect(), b.rect(), "{label}: a11y[{i}] rect diverged");
        assert_eq!(
            a.offscreen(),
            b.offscreen(),
            "{label}: a11y[{i}] offscreen diverged"
        );
        assert_eq!(
            a.focused(),
            b.focused(),
            "{label}: a11y[{i}] focus diverged"
        );
    }
}

#[test]
fn s07_tier1a_hover_1k_strict_ok_and_exact_equivalence() {
    const GROUPS: usize = 200;
    let mut app = Runtime::new();
    let store = app.setup(TodoStore::new).expect("store");
    let window = app
        .open_window("main", move |_| {
            let store = store.clone();
            let visible = {
                let store = store.clone();
                memo(move || store.rows(TodoFilter::All))
            };
            let seed_store = store.clone();
            view! {
                <view class="flex flex-col">
                    <button
                        aria:label="seed"
                        on:click={move || {
                            let _ = seed_store.insert_batch((0..GROUPS).map(|index| format!("g-{index}")));
                        }}
                    >"Seed"</button>
                    <For each={visible} store={store} key={|row: &TodoRow| row.id}>
                        {move |row: RowView<TodoRow>| {
                            let name = row.get().title.clone();
                            view! {
                                <view
                                    aria:label={once(format!("{name}-root"))}
                                    class="group flex flex-row bg-[#101010]"
                                >
                                    <view
                                        aria:label={once(format!("{name}-leaf"))}
                                        class="w-[24px] h-[16px] bg-[#202020] hover:bg-[#ff0000]"
                                    />
                                    <view class="w-[24px] h-[16px] bg-[#202020] group-hover:bg-[#00ff00]" />
                                    <view class="w-[24px] h-[16px] bg-[#202020] group-hover:bg-[#0000ff]" />
                                    <view class="w-[24px] h-[16px] bg-[#202020] group-hover:bg-[#ffff00]" />
                                </view>
                            }
                        }}
                    </For>
                </view>
            }
        })
        .expect("open window");
    app.click_label("seed").expect("seed");
    let snapshot = app.presentation_of(window).expect("snapshot");
    let leaf_a = snapshot
        .find_label("g-10-leaf")
        .map(SnapshotElement::id)
        .expect("leaf_a");
    let leaf_b = snapshot
        .find_label("g-11-leaf")
        .map(SnapshotElement::id)
        .expect("leaf_b");
    let group_c = snapshot
        .find_label("g-12-root")
        .map(SnapshotElement::id)
        .expect("group_c");

    let viewport = Viewport::new(900.0, 700.0, 1.0).expect("viewport");
    let mut cache = SceneCache::new();
    let mut paint = PaintCache::new();

    // 首帧冷启动构建基线。
    let base_env = SceneEnv::default();
    let base_paths = InteractionPaths::default();
    let base_scene = Scene::build_cached(&snapshot, viewport, &base_env, &base_paths, &mut cache)
        .expect("base scene");
    let base_a11y_gen = base_scene.a11y_generation();
    assert_ne!(
        base_a11y_gen, 0,
        "baseline scene must carry nonzero a11y_generation"
    );
    let _ = paint.prepare(&base_scene);
    paint.commit();

    let sequence: [(Option<NodeId>, Vec<NodeId>, &str); 5] = [
        (
            Some(leaf_a),
            path_to_root(&snapshot, leaf_a),
            "hover leaf_a",
        ),
        (
            Some(leaf_b),
            path_to_root(&snapshot, leaf_b),
            "hover leaf_b",
        ),
        (
            Some(group_c),
            path_to_root(&snapshot, group_c),
            "hover group_c",
        ),
        (None, Vec::new(), "unhover"),
        (
            Some(leaf_a),
            path_to_root(&snapshot, leaf_a),
            "re-hover leaf_a",
        ),
    ];

    for (step, (hovered, path, label)) in sequence.into_iter().enumerate() {
        let env = SceneEnv::default().with_hovered(hovered);
        let paths = InteractionPaths::new(path, Vec::new(), Vec::new(), (step + 1) as u64);
        let inc_scene =
            Scene::build_cached(&snapshot, viewport, &env, &paths, &mut cache).expect(label);
        let layout_stats = inc_scene.layout_stats();
        let paint_stats = paint.prepare(&inc_scene);
        let (ops_encoded, partial) = planned_encode_ops(&inc_scene, &paint, viewport.scale());
        paint.commit();

        assert_eq!(
            layout_stats.nodes_recomputed(),
            0,
            "{label}: hover must not relayout"
        );
        assert_eq!(
            layout_stats.full_rebuilds(),
            0,
            "{label}: hover must not full-rebuild"
        );
        assert!(
            layout_stats.styles_resolved() <= 12,
            "{label}: styles_resolved={} > 12",
            layout_stats.styles_resolved()
        );
        assert!(
            layout_stats.nodes_emitted() <= 12,
            "{label}: nodes_emitted={} > 12",
            layout_stats.nodes_emitted()
        );
        assert!(
            paint_stats.records_compared() <= 12,
            "{label}: records_compared={} > 12",
            paint_stats.records_compared()
        );
        assert!(
            partial,
            "{label}: local hover must plan damage-closed partial encode"
        );
        assert!(ops_encoded <= 32, "{label}: ops_encoded={ops_encoded} > 32");
        assert_eq!(
            inc_scene.a11y_generation(),
            base_a11y_gen,
            "{label}: paint-only hover must not bump a11y_generation"
        );

        // 与全新无缓存全量场景逐字段对拍。
        let oracle = Scene::build_with(&snapshot, viewport, &env, &paths).expect("oracle");
        assert_scene_equivalent(&inc_scene, &oracle, &snapshot, label);
    }
}

#[test]
fn s07_tier1b_opacity_and_color_transition_60fps_incremental() {
    let mut app = Runtime::new();
    let store = app.setup(TodoStore::new).expect("store");
    let window = app
        .open_window("main", move |_| {
            let store = store.clone();
            let visible = {
                let store = store.clone();
                memo(move || store.rows(TodoFilter::All))
            };
            let seed_store = store.clone();
            view! {
                <view class="flex flex-col p-[8px] gap-[4px]">
                    <button
                        aria:label="seed"
                        on:click={move || {
                            let _ = seed_store.insert_batch((0..80).map(|i| format!("r-{i}")));
                        }}
                    >"Seed"</button>
                    <view
                        aria:label="color-anim"
                        class="w-[80px] h-[24px] bg-[#202020] hover:bg-[#ff0000]"
                        style="transition: background-color 200ms linear"
                    />
                    <view
                        aria:label="opacity-anim"
                        class="w-[80px] h-[24px] bg-[#1040c0] opacity-[0.4] hover:opacity-[0.8]"
                        style="transition: opacity 200ms linear"
                    >
                        <text>"Opacity child"</text>
                    </view>
                    <For each={visible} store={store} key={|row: &TodoRow| row.id}>
                        {move |row: RowView<TodoRow>| {
                            view! { <view class="w-[60px] h-[12px] bg-[#303030]"><text>{once(row.get().title.clone())}</text></view> }
                        }}
                    </For>
                </view>
            }
        })
        .expect("open window");
    app.click_label("seed").expect("seed");
    let snapshot = app.presentation_of(window).expect("snapshot");
    let color_node = snapshot
        .find_label("color-anim")
        .map(SnapshotElement::id)
        .expect("color-anim");
    let opacity_node = snapshot
        .find_label("opacity-anim")
        .map(SnapshotElement::id)
        .expect("opacity-anim");

    let viewport = Viewport::new(400.0, 600.0, 1.0).expect("viewport");
    let mut cache = SceneCache::new();
    let mut paint = PaintCache::new();

    // 首帧建立基线。
    let s0 = Scene::build_cached(
        &snapshot,
        viewport,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("s0");
    let base_a11y = s0.a11y_generation();
    let _ = paint.prepare(&s0);
    paint.commit();

    // 1. 悬停颜色过渡节点，逐帧推进 60fps 过渡：每帧均为 Tier 1A O(K) 增量发射。
    let color_env = SceneEnv::default().with_hovered(Some(color_node));
    let color_paths = InteractionPaths::new(
        path_to_root(&snapshot, color_node),
        Vec::new(),
        Vec::new(),
        1,
    );
    let mut prev_bg = s0
        .node(color_node)
        .expect("c")
        .resolved_style()
        .background();
    let mut saw_in_flight_color = false;
    for frame_idx in 0..8 {
        if frame_idx > 0 {
            cache.advance(Duration::from_millis(25));
        }
        let sc = Scene::build_cached(&snapshot, viewport, &color_env, &color_paths, &mut cache)
            .expect("color frame");
        let stats = sc.layout_stats();
        let pstats = paint.prepare(&sc);
        let (ops, partial) = planned_encode_ops(&sc, &paint, 1.0);
        paint.commit();

        assert!(
            stats.nodes_emitted() <= 4,
            "color transition frame {frame_idx}: nodes_emitted={} > 4",
            stats.nodes_emitted()
        );
        assert!(
            pstats.records_compared() <= 4,
            "color transition frame {frame_idx}: records_compared={} > 4",
            pstats.records_compared()
        );
        assert!(
            partial && ops <= 16,
            "frame {frame_idx}: partial={partial} ops={ops}"
        );
        assert_eq!(sc.a11y_generation(), base_a11y);

        let cur_bg = sc
            .node(color_node)
            .expect("c")
            .resolved_style()
            .background();
        if frame_idx > 0 && cur_bg != prev_bg {
            saw_in_flight_color = true;
        }
        prev_bg = cur_bg;
    }
    assert!(
        saw_in_flight_color,
        "color transition must animate in-flight"
    );

    // 2. 悬停透明度过渡节点（0.4 -> 0.8，严格停留在 (0, 1) 内）：每帧均为 Tier 1B O(K) 原地 EffectNode.opacity 更新。
    let op_env = SceneEnv::default().with_hovered(Some(opacity_node));
    let op_paths = InteractionPaths::new(
        path_to_root(&snapshot, opacity_node),
        Vec::new(),
        Vec::new(),
        2,
    );
    let mut prev_op = 0.4_f32;
    let mut saw_in_flight_opacity = false;
    for frame_idx in 0..8 {
        if frame_idx > 0 {
            cache.advance(Duration::from_millis(25));
        }
        let sc = Scene::build_cached(&snapshot, viewport, &op_env, &op_paths, &mut cache)
            .expect("opacity frame");
        let stats = sc.layout_stats();
        let pstats = paint.prepare(&sc);
        let (ops, partial) = planned_encode_ops(&sc, &paint, 1.0);
        paint.commit();

        assert!(
            stats.nodes_emitted() <= 4,
            "opacity transition frame {frame_idx}: nodes_emitted={} > 4",
            stats.nodes_emitted()
        );
        assert!(
            pstats.records_compared() <= 4,
            "opacity transition frame {frame_idx}: records_compared={} > 4",
            pstats.records_compared()
        );
        assert!(
            partial && ops <= 20,
            "frame {frame_idx}: partial={partial} ops={ops}"
        );
        assert_eq!(sc.a11y_generation(), base_a11y);

        let cur_op = sc.node(opacity_node).expect("o").resolved_style().opacity();
        if frame_idx > 0 && (cur_op - prev_op).abs() > 1e-3 {
            saw_in_flight_opacity = true;
        }
        prev_op = cur_op;
    }
    assert!(
        saw_in_flight_opacity,
        "opacity transition must animate smoothly via Tier 1B"
    );
}

#[test]
fn s07_tier1_fallbacks_preserve_exact_semantics_and_a11y_generation() {
    let mut app = Runtime::new();
    let window = app
        .open_window("main", |_| {
            view! {
                <view class="flex flex-col p-[8px] gap-[8px]">
                    <view
                        aria:label="op-cross-one"
                        class="w-[60px] h-[20px] bg-[#204080] hover:opacity-[0.5]"
                    />
                    <view
                        aria:label="op-cross-zero"
                        class="w-[60px] h-[20px] bg-[#208040] opacity-[0.5] hover:opacity-[0]"
                    />
                    <view
                        aria:label="vis-toggle"
                        class="w-[60px] h-[20px] bg-[#804020] hover:invisible"
                    />
                    <view
                        aria:label="transform-hover"
                        class="w-[60px] h-[20px] bg-[#802080] hover:translate-x-[12px]"
                    />
                    <view
                        aria:label="cursor-parent"
                        class="w-[100px] h-[24px] bg-[#303030] hover:cursor-pointer"
                    >
                        <text aria:label="cursor-child">"Child"</text>
                    </view>
                    <view
                        aria:label="deco-parent"
                        class="w-[100px] h-[24px] bg-[#303030] hover:underline"
                    >
                        <text aria:label="deco-child">"Underline"</text>
                    </view>
                    <view
                        aria:label="pseudo-owner"
                        class="w-[80px] h-[24px] bg-[#303030] before:content-['*'] hover:bg-[#ff0000]"
                    />
                    <view
                        aria:label="big-shadow"
                        class="w-[40px] h-[20px] bg-[#404040] hover:shadow-[0_0_40px_20px_#ff0000]"
                    />
                    <text-input aria:label="inp" value={once(String::from("abc"))} />
                    <view class="w-[100px] h-[400px]" />
                </view>
            }
        })
        .expect("open window");
    app.refresh().expect("refresh");
    let snapshot = app.presentation_of(window).expect("snapshot");
    let viewport = Viewport::new(400.0, 500.0, 1.0).expect("viewport");
    let mut cache = SceneCache::new();
    let mut paint = PaintCache::new();

    let base = Scene::build_cached(
        &snapshot,
        viewport,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("base");
    let mut last_a11y_gen = base.a11y_generation();
    let _ = paint.prepare(&base);
    paint.commit();

    let cases: [(&str, bool); 8] = [
        ("op-cross-one", false),
        ("op-cross-zero", false),
        ("vis-toggle", true),
        ("transform-hover", true),
        ("cursor-parent", false),
        ("deco-parent", false),
        ("pseudo-owner", false),
        ("big-shadow", false),
    ];

    let mut path_gen = 1_u64;
    for (label, must_bump_a11y) in cases {
        let id = snapshot
            .find_label(label)
            .map(SnapshotElement::id)
            .expect(label);
        let env = SceneEnv::default().with_hovered(Some(id));
        let paths = InteractionPaths::new(
            path_to_root(&snapshot, id),
            Vec::new(),
            Vec::new(),
            path_gen,
        );
        path_gen += 1;

        let sc = Scene::build_cached(&snapshot, viewport, &env, &paths, &mut cache).expect(label);
        let pstats = paint.prepare(&sc);
        paint.commit();
        let oracle = Scene::build_with(&snapshot, viewport, &env, &paths).expect("oracle");
        assert_scene_equivalent(&sc, &oracle, &snapshot, label);

        if must_bump_a11y {
            assert_ne!(
                sc.a11y_generation(),
                last_a11y_gen,
                "{label}: a11y-affecting hover must bump a11y_generation"
            );
        }
        if label == "big-shadow" {
            let shadow_rect = sc.node(id).expect("shadow").rect();
            let dmg = damage_union(pstats.damage()).expect("big shadow damage");
            assert!(
                dmg.width > shadow_rect.width + 60.0 && dmg.height > shadow_rect.height + 60.0,
                "big-shadow damage {dmg:?} must cover full expanded shadow bounds beyond {shadow_rect:?}"
            );
        }

        // 恢复悬停为空，验证还原帧同样与全量 oracle 严格等价。
        let reset_paths = InteractionPaths::new(Vec::new(), Vec::new(), Vec::new(), path_gen);
        path_gen += 1;
        let reset = Scene::build_cached(
            &snapshot,
            viewport,
            &SceneEnv::default(),
            &reset_paths,
            &mut cache,
        )
        .expect("reset");
        let _ = paint.prepare(&reset);
        paint.commit();
        let reset_oracle =
            Scene::build_with(&snapshot, viewport, &SceneEnv::default(), &reset_paths)
                .expect("reset oracle");
        assert_scene_equivalent(&reset, &reset_oracle, &snapshot, &format!("{label} reset"));
        last_a11y_gen = reset.a11y_generation();
    }

    // 滚动变化必须递增 a11y_generation。
    let scroll_env = SceneEnv::default().with_scroll_offset(10);
    let scrolled = Scene::build_cached(
        &snapshot,
        viewport,
        &scroll_env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scroll");
    assert_ne!(
        scrolled.a11y_generation(),
        last_a11y_gen,
        "scroll offset change must bump a11y_generation"
    );
    last_a11y_gen = scrolled.a11y_generation();

    // 焦点变化（snapshot revision 变化）必须递增 a11y_generation。
    app.focus("inp").expect("focus inp");
    let focused_snap = app.presentation_of(window).expect("focused snap");
    let focused = Scene::build_cached(
        &focused_snap,
        viewport,
        &scroll_env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("focused");
    assert_ne!(
        focused.a11y_generation(),
        last_a11y_gen,
        "focus change must bump a11y_generation"
    );
}

#[test]
fn s07_italic_overhang_and_text_shadow_damage_cover_ink() {
    let mut app = Runtime::new();
    let window = app
        .open_window("main", |_| {
            view! {
                <view class="flex flex-row p-[48px] bg-[#ffffff]">
                    <text
                        aria:label="italic-text"
                        class="italic text-[32px] text-[#000000] hover:text-[#ff0000]"
                        style="text-shadow: 0 0 8px #0000ff"
                    >"fffWWW"</text>
                </view>
            }
        })
        .expect("open window");
    app.refresh().expect("refresh");
    let snapshot = app.presentation_of(window).expect("snapshot");
    let id = snapshot
        .find_label("italic-text")
        .map(SnapshotElement::id)
        .expect("italic-text");

    let viewport = Viewport::new(300.0, 160.0, 1.0).expect("viewport");
    let mut cache = SceneCache::new();
    let mut paint = PaintCache::new();

    let base = Scene::build_cached(
        &snapshot,
        viewport,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("base");
    let _ = paint.prepare(&base);
    paint.commit();

    let env = SceneEnv::default().with_hovered(Some(id));
    let paths = InteractionPaths::new(path_to_root(&snapshot, id), Vec::new(), Vec::new(), 1);
    let hovered =
        Scene::build_cached(&snapshot, viewport, &env, &paths, &mut cache).expect("hover");
    let stats = paint.prepare(&hovered);
    let rect = hovered.node(id).expect("node").rect();
    let dmg = damage_union(stats.damage()).expect("italic damage");
    // 斜体 32px 外伸 + 8px 模糊文本阴影（另含半字号外伸）必须显著超出 border_rect。
    assert!(
        dmg.x < rect.x - 16.0 && dmg.right() > rect.right() + 16.0,
        "damage {dmg:?} must cover italic overhang and text-shadow blur around {rect:?}"
    );
}

#[test]
fn s07_checkpoint_restore_and_overlay_clear_drop_stale_emit_baseline() {
    let mut app = Runtime::new();
    let window = app
        .open_window("main", |_| {
            view! {
                <view class="p-[8px]">
                    <view
                        aria:label="box"
                        class="w-[60px] h-[24px] bg-[#202020] hover:bg-[#ff0000]"
                        style="transition: background-color 200ms linear"
                    />
                </view>
            }
        })
        .expect("open window");
    app.refresh().expect("refresh");
    let snapshot = app.presentation_of(window).expect("snapshot");
    let id = snapshot
        .find_label("box")
        .map(SnapshotElement::id)
        .expect("box");
    let viewport = Viewport::new(200.0, 100.0, 1.0).expect("viewport");
    let mut cache = SceneCache::new();

    let _ = Scene::build_cached(
        &snapshot,
        viewport,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("base");
    let checkpoint = cache.motion_checkpoint();

    let env = SceneEnv::default().with_hovered(Some(id));
    let paths = InteractionPaths::new(path_to_root(&snapshot, id), Vec::new(), Vec::new(), 1);
    let _ = Scene::build_cached(&snapshot, viewport, &env, &paths, &mut cache).expect("hover");
    cache.advance(Duration::from_millis(50));
    let mid = Scene::build_cached(&snapshot, viewport, &env, &paths, &mut cache).expect("mid");
    assert!(mid.layout_stats().nodes_emitted() <= 2);

    // 恢复检查点后必须清空发射基线，不能复用中间态增量快照。
    cache.restore_motion_checkpoint(checkpoint);
    let restored = Scene::build_cached(
        &snapshot,
        viewport,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("restored");
    let oracle = Scene::build_with(
        &snapshot,
        viewport,
        &SceneEnv::default(),
        &InteractionPaths::default(),
    )
    .expect("oracle");
    assert_scene_equivalent(&restored, &oracle, &snapshot, "after checkpoint restore");

    // 清理 overlay 动画后同样必须清空发射基线。
    cache.clear_overlay_animations();
    let cleared = Scene::build_cached(&snapshot, viewport, &env, &paths, &mut cache)
        .expect("after clear_overlay_animations");
    assert_eq!(
        cleared.layout_stats().nodes_emitted(),
        cleared.elements().len() as u64,
        "clearing overlay animations must force a clean full emit baseline"
    );
}

#[test]
fn s07_path_only_hover_and_press_match_full_build() {
    let mut app = Runtime::new();
    let window = app
        .open_window("main", |_| {
            view! {
                <view class="flex flex-row gap-[8px] p-[8px] bg-[#ffffff]">
                    <button aria:label="btn-a" class="px-[10px] py-[4px]">"A"</button>
                    <button aria:label="btn-b" class="px-[10px] py-[4px]">"B"</button>
                </view>
            }
        })
        .expect("open window");
    app.refresh().expect("refresh");
    let snapshot = app.presentation_of(window).expect("snapshot");
    let id_a = snapshot
        .find_label("btn-a")
        .map(SnapshotElement::id)
        .expect("btn-a");
    let id_b = snapshot
        .find_label("btn-b")
        .map(SnapshotElement::id)
        .expect("btn-b");

    let viewport = Viewport::new(240.0, 80.0, 1.0).expect("viewport");
    let mut cache = SceneCache::new();
    let mut paint = PaintCache::new();

    // 基线：无 hover / press。
    let base = Scene::build_cached(
        &snapshot,
        viewport,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("base");
    let _ = paint.prepare(&base);
    paint.commit();

    // 仅通过 InteractionPaths 悬停 btn-a（SceneEnv::hovered 为 None），必须更新 hovered 与 damage。
    let paths_a = InteractionPaths::new(path_to_root(&snapshot, id_a), Vec::new(), Vec::new(), 1);
    let inc_a = Scene::build_cached(
        &snapshot,
        viewport,
        &SceneEnv::default(),
        &paths_a,
        &mut cache,
    )
    .expect("inc_a");
    let ora_a =
        Scene::build_with(&snapshot, viewport, &SceneEnv::default(), &paths_a).expect("ora_a");
    assert!(inc_a.node(id_a).expect("a").hovered());
    assert!(inc_a.layout_stats().nodes_emitted() <= 2);
    let st_a = paint.prepare(&inc_a);
    assert!(
        !st_a.damage().is_empty(),
        "path-only hover must produce non-empty damage for built-in button fill"
    );
    paint.commit();
    assert_scene_equivalent(&inc_a, &ora_a, &snapshot, "path-only hover btn-a");

    // SceneEnv 固定指向 btn-a，但 InteractionPaths 切换到 press btn-b（路径优先于 env）。
    let env_fixed = SceneEnv::default().with_hovered(Some(id_a));
    let paths_b = InteractionPaths::new(
        path_to_root(&snapshot, id_b),
        path_to_root(&snapshot, id_b),
        Vec::new(),
        2,
    );
    let inc_b =
        Scene::build_cached(&snapshot, viewport, &env_fixed, &paths_b, &mut cache).expect("inc_b");
    let ora_b = Scene::build_with(&snapshot, viewport, &env_fixed, &paths_b).expect("ora_b");
    assert!(!inc_b.node(id_a).expect("a").hovered());
    assert!(inc_b.node(id_b).expect("b").hovered());
    assert!(inc_b.node(id_b).expect("b").pointer_pressed());
    assert!(inc_b.layout_stats().nodes_emitted() <= 2);
    let st_b = paint.prepare(&inc_b);
    assert!(!st_b.damage().is_empty());
    paint.commit();
    assert_scene_equivalent(&inc_b, &ora_b, &snapshot, "paths override env btn-b");

    // 离开路径后恢复空闲态。
    let paths_empty = InteractionPaths::new(Vec::new(), Vec::new(), Vec::new(), 3);
    let inc_clear = Scene::build_cached(
        &snapshot,
        viewport,
        &SceneEnv::default(),
        &paths_empty,
        &mut cache,
    )
    .expect("inc_clear");
    let ora_clear =
        Scene::build_with(&snapshot, viewport, &SceneEnv::default(), &paths_empty).expect("ora");
    assert!(!inc_clear.node(id_b).expect("b").hovered());
    assert!(!inc_clear.node(id_b).expect("b").pointer_pressed());
    assert_scene_equivalent(&inc_clear, &ora_clear, &snapshot, "path-only unhover");
}

#[test]
fn s07_overflow_rounded_full_scrollbar_width_offscreen_shadow_and_focused_hover() {
    use zenui_render::Point;

    // 1. overflow-hidden 容器在 hover 上切换 rounded-full / rounded-[50%] 必须重建 ClipTree 并保持命中等价。
    {
        let mut app = Runtime::new();
        let window = app
            .open_window("main", |_| {
                view! {
                    <view
                        aria:label="clip-box"
                        class="w-[80px] h-[80px] overflow-hidden hover:rounded-[50%] bg-[#ffffff]"
                    >
                        <view aria:label="inner" class="w-[80px] h-[80px] bg-[#ff0000]" />
                    </view>
                }
            })
            .expect("open window");
        app.refresh().expect("refresh");
        let snapshot = app.presentation_of(window).expect("snapshot");
        let box_id = snapshot
            .find_label("clip-box")
            .map(SnapshotElement::id)
            .expect("clip-box");
        let viewport = Viewport::new(120.0, 120.0, 1.0).expect("viewport");
        let mut cache = SceneCache::new();

        let _ = Scene::build_cached(
            &snapshot,
            viewport,
            &SceneEnv::default(),
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("base");

        let env = SceneEnv::default().with_hovered(Some(box_id));
        let paths =
            InteractionPaths::new(path_to_root(&snapshot, box_id), Vec::new(), Vec::new(), 1);
        let inc =
            Scene::build_cached(&snapshot, viewport, &env, &paths, &mut cache).expect("hover");
        let ora = Scene::build_with(&snapshot, viewport, &env, &paths).expect("oracle");
        assert_eq!(
            inc.hit_test(Point::new(2.0, 2.0)),
            ora.hit_test(Point::new(2.0, 2.0)),
            "corner hit-test must reflect updated rounded-[50%] ClipTree"
        );
        assert_eq!(
            inc.hit_test(Point::new(2.0, 2.0)),
            Some(box_id),
            "rounded-[50%] clips the red child out of corner (2, 2)"
        );
        assert_scene_equivalent(&inc, &ora, &snapshot, "overflow hover rounded-[50%]");
    }

    // 2. hover 切换 scrollbar-width: none 必须更新 Scene::scrollbars / scrollbar_at / scroll_container。
    {
        let mut app = Runtime::new();
        let window = app
            .open_window("main", |_| {
                view! {
                    <view
                        aria:label="scroller"
                        class="w-[100px] h-[60px] overflow-y-auto hover:scrollbar-none"
                    >
                        <view class="w-[100px] h-[200px] bg-[#eeeeee]" />
                    </view>
                }
            })
            .expect("open window");
        app.refresh().expect("refresh");
        let snapshot = app.presentation_of(window).expect("snapshot");
        let scroller_id = snapshot
            .find_label("scroller")
            .map(SnapshotElement::id)
            .expect("scroller");
        let viewport = Viewport::new(120.0, 120.0, 1.0).expect("viewport");
        let mut cache = SceneCache::new();

        let base = Scene::build_cached(
            &snapshot,
            viewport,
            &SceneEnv::default(),
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("base");
        assert_eq!(base.scrollbars().len(), 1);

        let env = SceneEnv::default().with_hovered(Some(scroller_id));
        let paths = InteractionPaths::new(
            path_to_root(&snapshot, scroller_id),
            Vec::new(),
            Vec::new(),
            1,
        );
        let inc =
            Scene::build_cached(&snapshot, viewport, &env, &paths, &mut cache).expect("hover");
        let ora = Scene::build_with(&snapshot, viewport, &env, &paths).expect("oracle");
        assert_eq!(inc.scrollbars().len(), 0);
        assert_eq!(
            inc.scroll_container(Some(scroller_id))
                .expect("sc")
                .scrollbar_width(),
            0.0
        );
        assert_scene_equivalent(&inc, &ora, &snapshot, "hover scrollbar-none");
    }

    // 3. 离屏 <text> 在 group-hover 下获得无模糊 text-shadow 投影进视口，必须回退全量并完成整形。
    {
        #[component]
        fn OffscreenShadowGroup() -> MountResult<MountPlan> {
            css! {
                .shadow-group:hover .offscreen-label {
                    text-shadow: 0px 35px 0px #ff0000;
                }
            }
            view! {
                <view aria:label="grp" class="shadow-group relative w-[200px] h-[100px] bg-[#ffffff]">
                    <text
                        aria:label="offscreen-txt"
                        class="offscreen-label absolute left-[10px] top-[-25px] text-[16px]"
                    >"Shadow"</text>
                    <view aria:label="trigger" class="absolute left-[10px] top-[50px] w-[40px] h-[20px]" />
                </view>
            }
        }
        let mut app = Runtime::new();
        let window = app
            .open_window("main", |_| view! { <OffscreenShadowGroup /> })
            .expect("open window");
        app.refresh().expect("refresh");
        let snapshot = app.presentation_of(window).expect("snapshot");
        let trig_id = snapshot
            .find_label("trigger")
            .map(SnapshotElement::id)
            .expect("trigger");
        let txt_id = snapshot
            .find_label("offscreen-txt")
            .map(SnapshotElement::id)
            .expect("offscreen-txt");
        let viewport = Viewport::new(200.0, 100.0, 1.0).expect("viewport");
        let mut cache = SceneCache::new();

        let base = Scene::build_cached(
            &snapshot,
            viewport,
            &SceneEnv::default(),
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("base");
        assert!(base.node(txt_id).expect("txt").text().is_empty());

        let env = SceneEnv::default().with_hovered(Some(trig_id));
        let paths =
            InteractionPaths::new(path_to_root(&snapshot, trig_id), Vec::new(), Vec::new(), 1);
        let inc =
            Scene::build_cached(&snapshot, viewport, &env, &paths, &mut cache).expect("hover");
        let ora = Scene::build_with(&snapshot, viewport, &env, &paths).expect("oracle");
        assert!(
            !inc.node(txt_id).expect("txt").text().is_empty(),
            "offscreen text gaining visible text-shadow on hover must be shaped"
        );
        assert_scene_equivalent(&inc, &ora, &snapshot, "offscreen text-shadow reveal");
    }

    // 4. 输入框聚焦状态下悬停无关按钮，仍应走 O(K) 增量发射而非被焦点装饰拖入全量回退。
    {
        let mut app = Runtime::new();
        let window = app
            .open_window("main", |_| {
                view! {
                    <view class="flex flex-col gap-[4px] p-[8px] bg-[#ffffff]">
                        <text-input aria:label="editor" value="hello" class="w-[120px] h-[24px]" />
                        <view aria:label="btn" class="w-[80px] h-[24px] bg-[#202020] hover:bg-[#ff0000]" />
                        <view class="w-[80px] h-[10px]" />
                        <view class="w-[80px] h-[10px]" />
                        <view class="w-[80px] h-[10px]" />
                        <view class="w-[80px] h-[10px]" />
                    </view>
                }
            })
            .expect("open window");
        app.refresh().expect("refresh");
        let snap0 = app.presentation_of(window).expect("snap0");
        let input_id = snap0
            .find_label("editor")
            .map(SnapshotElement::id)
            .expect("editor");
        let btn_id = snap0
            .find_label("btn")
            .map(SnapshotElement::id)
            .expect("btn");
        app.focus_node(input_id).expect("focus");
        app.refresh().expect("refresh focused");
        let snapshot = app.presentation_of(window).expect("snapshot");

        let viewport = Viewport::new(200.0, 200.0, 1.0).expect("viewport");
        let mut cache = SceneCache::new();
        let _ = Scene::build_cached(
            &snapshot,
            viewport,
            &SceneEnv::default(),
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("base");

        let env = SceneEnv::default().with_hovered(Some(btn_id));
        let paths =
            InteractionPaths::new(path_to_root(&snapshot, btn_id), Vec::new(), Vec::new(), 1);
        let inc =
            Scene::build_cached(&snapshot, viewport, &env, &paths, &mut cache).expect("hover");
        let ora = Scene::build_with(&snapshot, viewport, &env, &paths).expect("oracle");
        assert_eq!(
            inc.layout_stats().nodes_emitted(),
            1,
            "unchanged focused text-input must not enter dirty_tnodes on sibling hover, emitted {}",
            inc.layout_stats().nodes_emitted()
        );
        assert_scene_equivalent(&inc, &ora, &snapshot, "hover while text-input focused");
    }
}

#[test]
fn decorative_spinning_icon_skips_relayout_and_keeps_a11y_generation_stable() {
    use std::time::Duration;

    // 1. 纯装饰旋转图标（如 Button pending 态的 `loader-2 animate-spin`）：
    //    稳态帧不得反复触发布局重算，且旋转外接框变化不得递增 `a11y_generation`。
    let mut app = Runtime::new();
    let window = app
        .open_window("main", |_| {
            view! {
                <view class="flex flex-row gap-[8px] p-[16px] bg-[#ffffff]">
                    <button aria:label="Save" class="flex w-fit items-center gap-[8px] px-[12px] h-[36px]">
                        <icon glyph={zenui_icons_lucide::LOADER_2} class="w-[16px] h-[16px] animate-spin" />
                        <text>"Saving"</text>
                    </button>
                    <view class="w-[80px] h-[36px] bg-[#eeeeee]" />
                </view>
            }
        })
        .expect("open window");
    app.refresh().expect("refresh");
    let snapshot = app.presentation_of(window).expect("snapshot");
    let viewport = Viewport::new(320.0, 120.0, 1.0).expect("viewport");
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let mut cache = SceneCache::new();

    let s0 = Scene::build_cached(&snapshot, viewport, &env, &paths, &mut cache).expect("frame 0");
    assert!(s0.is_animating(), "animate-spin must mark scene animating");
    let base_a11y = s0.a11y_generation();

    for step in 1..=5 {
        cache.advance(Duration::from_millis(125));
        let sc =
            Scene::build_cached(&snapshot, viewport, &env, &paths, &mut cache).expect("spin frame");
        assert!(sc.is_animating());
        assert_eq!(
            sc.a11y_generation(),
            base_a11y,
            "frame {step}: decorative spinning icon must not bump a11y_generation"
        );
        if step >= 2 {
            assert_eq!(
                sc.layout_stats().nodes_recomputed(),
                0,
                "frame {step}: childless spinning icon must not recompute Taffy layout"
            );
            assert_eq!(
                sc.layout_stats().full_rebuilds(),
                0,
                "frame {step}: childless spinning icon must not trigger full rebuild"
            );
        }
    }

    // 2. 带可访问名称的非装饰旋转图标：旋转外接框变化对无障碍树可见，必须递增 `a11y_generation`。
    let mut app2 = Runtime::new();
    let window2 = app2
        .open_window("main", |_| {
            view! {
                <view class="flex flex-row p-[16px] bg-[#ffffff]">
                    <icon glyph={zenui_icons_lucide::LOADER_2} aria:label="Loading" class="w-[16px] h-[16px] animate-spin" />
                </view>
            }
        })
        .expect("open window 2");
    app2.refresh().expect("refresh 2");
    let snap2 = app2.presentation_of(window2).expect("snap2");
    let mut cache2 = SceneCache::new();
    let b0 = Scene::build_cached(&snap2, viewport, &env, &paths, &mut cache2).expect("b0");
    cache2.advance(Duration::from_millis(125));
    let b1 = Scene::build_cached(&snap2, viewport, &env, &paths, &mut cache2).expect("b1");
    assert_ne!(
        b1.a11y_generation(),
        b0.a11y_generation(),
        "labeled non-decorative spinning icon changes accessible uia_bounds and must bump a11y_generation"
    );
}

#[test]
fn s07_tier1c_spinning_leaf_incremental_emit_shrink_damage_and_oracle_parity() {
    let mut app = Runtime::new();
    let window = app
        .open_window("main", |_| {
            view! {
                <view class="flex flex-col gap-[8px] p-[16px] bg-[#ffffff]">
                    <view class="flex flex-row items-center gap-[8px]">
                        <icon glyph={zenui_icons_lucide::LOADER_2} class="w-[16px] h-[16px] animate-spin" />
                        <text>"Loading..."</text>
                    </view>
                    <view class="flex flex-row flex-wrap gap-[4px]">
                        <view class="w-[24px] h-[24px] bg-[#eeeeee]" />
                        <view class="w-[24px] h-[24px] bg-[#eeeeee]" />
                        <view class="w-[24px] h-[24px] bg-[#eeeeee]" />
                        <view class="w-[24px] h-[24px] bg-[#eeeeee]" />
                        <view class="w-[24px] h-[24px] bg-[#eeeeee]" />
                        <view class="w-[24px] h-[24px] bg-[#eeeeee]" />
                        <view class="w-[24px] h-[24px] bg-[#eeeeee]" />
                        <view class="w-[24px] h-[24px] bg-[#eeeeee]" />
                        <view class="w-[24px] h-[24px] bg-[#eeeeee]" />
                        <view class="w-[24px] h-[24px] bg-[#eeeeee]" />
                    </view>
                </view>
            }
        })
        .expect("open window");
    app.refresh().expect("refresh");
    let snapshot = app.presentation_of(window).expect("snapshot");
    let viewport = Viewport::new(400.0, 200.0, 1.0).expect("viewport");
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    let mut cache = SceneCache::new();
    let mut paint = PaintCache::new();
    let s0 = Scene::build_cached(&snapshot, viewport, &env, &paths, &mut cache).expect("frame 0");
    let _ = paint.prepare(&s0);
    paint.commit();
    let base_a11y = s0.a11y_generation();

    // 45° (grow) -> 90° (shrink!) -> 135° (grow) -> 180° (shrink!) -> 225° (grow)
    for step in 1..=5 {
        cache.advance(Duration::from_millis(125));
        let inc =
            Scene::build_cached(&snapshot, viewport, &env, &paths, &mut cache).expect("spin frame");
        let st = paint.prepare(&inc);
        paint.commit();

        assert_eq!(
            inc.a11y_generation(),
            base_a11y,
            "step {step}: decorative spinning icon must not bump a11y_generation"
        );
        if step >= 2 {
            assert_eq!(
                inc.layout_stats().full_rebuilds(),
                0,
                "step {step}: Tier 1C leaf spin must not trigger full rebuild"
            );
            assert_eq!(
                inc.layout_stats().nodes_recomputed(),
                0,
                "step {step}: Tier 1C leaf spin must not recompute layout"
            );
            assert_eq!(
                inc.layout_stats().nodes_emitted(),
                1,
                "step {step}: Tier 1C leaf spin must emit only the 1 spinning icon, got {}",
                inc.layout_stats().nodes_emitted()
            );
            assert!(
                !st.full_rebuild(),
                "step {step}: PaintCache must stay incremental"
            );
            assert_eq!(
                st.records_compared(),
                1,
                "step {step}: PaintCache must compare only 1 patched item"
            );
            let dmg = damage_union(st.damage()).expect("spinning icon must emit local damage");
            assert!(
                dmg.width < 80.0 && dmg.height < 80.0,
                "step {step}: damage must stay tightly local around the 16x16 icon, got {dmg:?}"
            );
        }

        // 与无增量发射基线的同时间戳独立场景做逐元素几何对比。
        let mut oracle_cache = SceneCache::new();
        let _ = Scene::build_cached(&snapshot, viewport, &env, &paths, &mut oracle_cache)
            .expect("oracle 0");
        oracle_cache.advance(Duration::from_millis(125 * step));
        let ora = Scene::build_cached(&snapshot, viewport, &env, &paths, &mut oracle_cache)
            .expect("oracle frame");
        assert_scene_equivalent(&inc, &ora, &snapshot, &format!("tier1c spin step {step}"));
        for (idx, (a, b)) in inc.elements().iter().zip(ora.elements().iter()).enumerate() {
            assert_eq!(
                a.world_transform_components(),
                b.world_transform_components(),
                "step {step}: element[{idx}] world_transform diverged"
            );
            assert_eq!(
                a.inv_world_transform_components(),
                b.inv_world_transform_components(),
                "step {step}: element[{idx}] inv_world_transform diverged"
            );
            assert_eq!(
                a.visual_bounds(),
                b.visual_bounds(),
                "step {step}: element[{idx}] visual_bounds diverged"
            );
            assert_eq!(
                a.uia_bounds(),
                b.uia_bounds(),
                "step {step}: element[{idx}] uia_bounds diverged"
            );
            assert_eq!(
                a.paint_bounds(),
                b.paint_bounds(),
                "step {step}: element[{idx}] paint_bounds diverged"
            );
        }
    }

    // 带子元素的旋转容器必须安全回退全量发射（子元素受变换影响），且与预言机一致。
    let mut app_parent = Runtime::new();
    let win_parent = app_parent
        .open_window("main", |_| {
            view! {
                <view class="flex flex-row p-[16px] bg-[#ffffff]">
                    <view class="w-[32px] h-[32px] animate-spin bg-[#111111]">
                        <view class="w-[8px] h-[8px] bg-[#ff0000]" />
                    </view>
                </view>
            }
        })
        .expect("open parent");
    app_parent.refresh().expect("refresh parent");
    let snap_parent = app_parent.presentation_of(win_parent).expect("snap parent");
    let mut cache_parent = SceneCache::new();
    let _ = Scene::build_cached(&snap_parent, viewport, &env, &paths, &mut cache_parent)
        .expect("parent 0");
    cache_parent.advance(Duration::from_millis(125));
    let _ = Scene::build_cached(&snap_parent, viewport, &env, &paths, &mut cache_parent)
        .expect("parent 1");
    cache_parent.advance(Duration::from_millis(125));
    let p2 = Scene::build_cached(&snap_parent, viewport, &env, &paths, &mut cache_parent)
        .expect("parent 2");
    assert_eq!(
        p2.layout_stats().nodes_emitted(),
        p2.elements().len() as u64,
        "spinning parent with children must fall back to full emit"
    );

    // 紧贴滚动容器底缘（含容器带 `-translate-y-[20px]` 偏移）的旋转叶节点会改变容器正向视觉溢出，
    // 在 step >= 2（已拥有独立 TransformNode/EffectNode 的稳态旋转帧）仍必须安全回退全量发射。
    for (tag, translated) in [
        ("scroll-edge-plain", false),
        ("scroll-edge-translated", true),
    ] {
        let mut app_scroll = Runtime::new();
        let win_scroll = app_scroll
            .open_window("main", move |_| {
                if translated {
                    view! {
                        <view class="flex flex-col bg-[#ffffff]">
                            <view class="h-[60px]" />
                            <view aria:label="scroller" class="w-[100px] h-[60px] overflow-y-auto -translate-y-[20px] bg-[#ffffff]">
                                <view class="h-[44px]" />
                                <view aria:label="edge-spin" class="w-[24px] h-[24px] animate-spin bg-[#222222]" />
                            </view>
                        </view>
                    }
                } else {
                    view! {
                        <view aria:label="scroller" class="w-[100px] h-[60px] overflow-y-auto bg-[#ffffff]">
                            <view class="h-[44px]" />
                            <view aria:label="edge-spin" class="w-[24px] h-[24px] animate-spin bg-[#222222]" />
                        </view>
                    }
                }
            })
            .expect("open scroller");
        app_scroll.refresh().expect("refresh scroller");
        let snap_scroll = app_scroll
            .presentation_of(win_scroll)
            .expect("snap scroller");
        let mut cache_scroll = SceneCache::new();
        let _ = Scene::build_cached(&snap_scroll, viewport, &env, &paths, &mut cache_scroll)
            .expect("scroll 0");
        for step in 1..=3 {
            cache_scroll.advance(Duration::from_millis(125));
            let inc_s =
                Scene::build_cached(&snap_scroll, viewport, &env, &paths, &mut cache_scroll)
                    .expect("scroll step");
            let mut ora_scroll_cache = SceneCache::new();
            let _ =
                Scene::build_cached(&snap_scroll, viewport, &env, &paths, &mut ora_scroll_cache)
                    .expect("ora 0");
            ora_scroll_cache.advance(Duration::from_millis(125 * step));
            let ora_s =
                Scene::build_cached(&snap_scroll, viewport, &env, &paths, &mut ora_scroll_cache)
                    .expect("ora step");
            if step >= 2 {
                assert_eq!(
                    inc_s.layout_stats().nodes_emitted(),
                    inc_s.elements().len() as u64,
                    "{tag} step {step}: scroll-edge spin must fall back to full emit"
                );
            }
            assert_scene_equivalent(&inc_s, &ora_s, &snap_scroll, &format!("{tag} step {step}"));
        }
    }

    // `scroll-snap-align` 旋转叶节点在 step >= 2 必须回退全量以刷新 `Scene::scroll_snap_targets`。
    {
        let mut app_snap = Runtime::new();
        let win_snap = app_snap
            .open_window("main", |_| {
                view! {
                    <view aria:label="snap-scroller" class="w-[200px] h-[200px] overflow-y-auto snap-y snap-mandatory bg-[#ffffff]">
                        <view class="h-[20px]" />
                        <view aria:label="snap-spin" class="w-[40px] h-[40px] snap-start animate-spin bg-[#222222]" />
                        <view class="h-[300px]" />
                    </view>
                }
            })
            .expect("open snap");
        app_snap.refresh().expect("refresh snap");
        let snap_s = app_snap.presentation_of(win_snap).expect("snap_s");
        let mut cache_snap = SceneCache::new();
        let _ = Scene::build_cached(&snap_s, viewport, &env, &paths, &mut cache_snap).expect("0");
        for step in 1..=3 {
            cache_snap.advance(Duration::from_millis(125));
            let inc_sn = Scene::build_cached(&snap_s, viewport, &env, &paths, &mut cache_snap)
                .expect("snap step");
            let mut ora_snap_cache = SceneCache::new();
            let _ = Scene::build_cached(&snap_s, viewport, &env, &paths, &mut ora_snap_cache)
                .expect("ora 0");
            ora_snap_cache.advance(Duration::from_millis(125 * step));
            let ora_sn = Scene::build_cached(&snap_s, viewport, &env, &paths, &mut ora_snap_cache)
                .expect("ora step");
            if step >= 2 {
                assert_eq!(
                    inc_sn.layout_stats().nodes_emitted(),
                    inc_sn.elements().len() as u64,
                    "snap-start leaf spin step {step} must fall back to full emit"
                );
            }
            assert_scene_equivalent(&inc_sn, &ora_sn, &snap_s, &format!("snap-spin step {step}"));
        }
    }

    // `transform-origin` 过渡启动帧（当前采样原点仍为旧值但目标原点已变）必须更新 `target_visual_bounds`。
    {
        #[component]
        fn OriginShiftLeaf() -> MountResult<MountPlan> {
            css! {
                .leaf {
                    width: 40px;
                    height: 40px;
                    transform: rotate(45deg);
                    transform-origin: 0px 0px;
                    transition-property: transform-origin;
                    transition-duration: 200ms;
                    transition-delay: 100ms;
                    background-color: #222222;
                }
                .leaf:hover {
                    transform-origin: 40px 40px;
                }
            }
            view! {
                <view class="p-[40px] bg-[#ffffff]">
                    <view aria:label="origin-leaf" class="leaf" />
                </view>
            }
        }
        let mut app_o = Runtime::new();
        let win_o = app_o
            .open_window("main", |_| view! { <OriginShiftLeaf /> })
            .expect("open origin");
        app_o.refresh().expect("refresh origin");
        let snap_o = app_o.presentation_of(win_o).expect("snap origin");
        let leaf_id = snap_o.find_label("origin-leaf").expect("leaf").id();
        let mut cache_o = SceneCache::new();
        let base_o = Scene::build_cached(&snap_o, viewport, &env, &paths, &mut cache_o)
            .expect("origin base");
        let env_h = SceneEnv::default().with_hovered(Some(leaf_id));
        let paths_h =
            InteractionPaths::new(path_to_root(&snap_o, leaf_id), Vec::new(), Vec::new(), 1);
        let inc_o = Scene::build_cached(&snap_o, viewport, &env_h, &paths_h, &mut cache_o)
            .expect("origin hover");
        let ora_target =
            Scene::build_with(&snap_o, viewport, &env_h, &paths_h).expect("origin target oracle");
        assert_eq!(
            inc_o.layout_stats().nodes_emitted(),
            inc_o.elements().len() as u64,
            "transform-origin transition start frame must fall back to full emit so target_visual_bounds updates"
        );
        assert_eq!(
            inc_o.node(leaf_id).unwrap().visual_bounds(),
            base_o.node(leaf_id).unwrap().visual_bounds(),
            "during transition-delay, current visual_bounds stays at 0px 0px origin"
        );
        assert_ne!(
            base_o.node(leaf_id).unwrap().target_visual_bounds(),
            ora_target.node(leaf_id).unwrap().target_visual_bounds(),
            "hovering must shift target_visual_bounds"
        );
        assert_eq!(
            inc_o.node(leaf_id).unwrap().target_visual_bounds(),
            ora_target.node(leaf_id).unwrap().target_visual_bounds(),
            "incremental frame must publish updated 40px 40px target_visual_bounds"
        );
    }
}
