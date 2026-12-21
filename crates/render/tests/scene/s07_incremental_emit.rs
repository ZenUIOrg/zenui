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
    }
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
    let store = app.setup(Store::new).expect("store");
    let window = app
        .open_window("main", move |_| {
            let visible = memo(move || store.rows(Filter::All));
            view! {
                <view class="flex flex-col">
                    <button
                        aria:label="seed"
                        on:click={move || {
                            let mut tx = Transaction::new();
                            for index in 0..GROUPS {
                                tx = tx.write(store.insert(format!("g-{index}")));
                            }
                            let _ = tx.finish();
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
    let store = app.setup(Store::new).expect("store");
    let window = app
        .open_window("main", move |_| {
            let visible = memo(move || store.rows(Filter::All));
            view! {
                <view class="flex flex-col p-[8px] gap-[4px]">
                    <button
                        aria:label="seed"
                        on:click={move || {
                            let mut tx = Transaction::new();
                            for i in 0..80 {
                                tx = tx.write(store.insert(format!("r-{i}")));
                            }
                            let _ = tx.finish();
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
