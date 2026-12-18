//! S03 场景级集成测试：绘制原语几何与边界、2D 变换合成、伪元素合成盒布局、
//! 命中与 UIA 严格隔离、`PaintCache` 增量 damage、`::placeholder`/`::selection` 与 `@container`。

use zenui::prelude::*;
use zenui_render::{
    DecorationKind, FontAsset, InteractionPaths, PaintCache, Point, PseudoSlot, Scene, SceneCache,
    SceneEnv, TextAssets, Viewport, accessibility,
};

const TUFFY: &[u8] = zenui_test_support::TUFFY;

fn vp(w: f32, h: f32) -> Viewport {
    Viewport::new(w, h, 1.0).expect("viewport")
}

fn tuffy_cache() -> SceneCache {
    let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY));
    SceneCache::with_text_assets(assets).expect("tuffy cache")
}

#[test]
fn pseudo_before_and_after_participate_in_taffy_layout_but_never_hit_test_or_uia() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view
                aria:label="Host"
                class="flex flex-row items-center gap-[4px] p-[8px] before:content-[''] before:w-[20px] before:h-[16px] before:bg-[#ff0000] after:content-['END'] after:px-[4px] after:bg-[#0000ff] after:text-[#ffffff]"
                style="width: 240px; height: 48px"
            >
                <view aria:label="Mid" style="width: 30px; height: 16px" />
            </view>
        }
    })
    .expect("mount");
    let snap = rt.presentation().expect("snap");
    let host_id = snap.find_label("Host").expect("Host").id();
    let mid_id = snap.find_label("Mid").expect("Mid").id();

    let mut cache = tuffy_cache();
    let scene = Scene::build_cached(
        &snap,
        vp(300.0, 100.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");

    // 1. 仅存在 2 个真实场景元素，伪元素绝不进入 `Scene::elements()`。
    assert_eq!(scene.elements().len(), 2);
    assert_eq!(scene.pseudo_elements().len(), 2);

    let before = scene
        .pseudo_element(host_id, PseudoSlot::Before)
        .expect("::before generated");
    let after = scene
        .pseudo_element(host_id, PseudoSlot::After)
        .expect("::after generated");
    let mid_rect = scene.node(mid_id).expect("Mid").rect();

    // 2. 布局顺序：`::before` (x=8, w=20) → gap(4) → `Mid` (x=32, w=30) → gap(4) → `::after` (x=66, w>8)。
    assert_eq!(before.rect().x, 8.0);
    assert_eq!(before.rect().width, 20.0);
    assert_eq!(before.rect().height, 16.0);
    assert_eq!(mid_rect.x, 32.0);
    assert_eq!(after.rect().x, 66.0);
    assert!(
        after.rect().width > 8.0,
        "::after with text 'END' must measure via Parley, got width {}",
        after.rect().width
    );
    assert_eq!(after.text_content(), "END");
    assert!(!after.text().is_empty(), "::after text must be shaped");

    // 3. 指针命中落在 `::before` / `::after` 区域时必须命中源元素 `Host`，绝不产生伪元素命中身份。
    let hit_before = scene.hit_test(Point::new(before.rect().x + 4.0, before.rect().y + 4.0));
    assert_eq!(hit_before, Some(host_id));
    let hit_after = scene.hit_test(Point::new(after.rect().x + 4.0, after.rect().y + 4.0));
    assert_eq!(hit_after, Some(host_id));

    // 4. UIA 辅助功能树严格只包含窗口根 + 2 个真实快照元素，不含任何伪元素。
    let a11y = accessibility::build(&snap, &scene, "pseudo", true);
    assert_eq!(a11y.node_count(), 3);
    assert!(
        a11y.iter()
            .filter_map(|n| n.node_id())
            .all(|id| id == host_id || id == mid_id),
        "UIA tree must never contain ::before/::after"
    );
    assert!(
        a11y.iter().all(|n| !n.name().contains("END")),
        "pseudo-element generated text must not leak into UIA names"
    );
}

#[test]
fn pseudo_content_none_and_unset_do_not_generate_boxes_and_order_reorders_flex_items() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view class="flex flex-col">
                <view
                    aria:label="NoneBox"
                    class="flex flex-row before:content-none before:w-[20px] before:h-[20px] before:bg-[#ff0000]"
                    style="width: 100px; height: 24px"
                >
                    <view aria:label="NoneChild" style="width: 10px; height: 10px" />
                </view>
                <view
                    aria:label="OrderedHost"
                    class="flex flex-row before:content-[''] before:w-[10px] before:h-[10px] before:order-2 after:content-[''] after:w-[10px] after:h-[10px] after:order-1"
                    style="width: 100px; height: 24px"
                >
                    <view aria:label="OrdChild" style="width: 10px; height: 10px; order: 0" />
                </view>
            </view>
        }
    })
    .expect("mount");
    let snap = rt.presentation().expect("snap");
    let none_id = snap.find_label("NoneBox").unwrap().id();
    let none_child_id = snap.find_label("NoneChild").unwrap().id();
    let ord_host_id = snap.find_label("OrderedHost").unwrap().id();
    let ord_child_id = snap.find_label("OrdChild").unwrap().id();

    let scene = Scene::build(&snap, vp(200.0, 100.0)).expect("scene");
    assert!(
        scene.pseudo_element(none_id, PseudoSlot::Before).is_none(),
        "content: none must suppress ::before box generation"
    );
    assert_eq!(scene.node(none_child_id).unwrap().rect().x, 0.0);

    // Flex CSS `order`: OrdChild (0) -> ::after (1) -> ::before (2).
    let child_x = scene.node(ord_child_id).unwrap().rect().x;
    let after_x = scene
        .pseudo_element(ord_host_id, PseudoSlot::After)
        .unwrap()
        .rect()
        .x;
    let before_x = scene
        .pseudo_element(ord_host_id, PseudoSlot::Before)
        .unwrap()
        .rect()
        .x;
    assert_eq!((child_x, after_x, before_x), (0.0, 10.0, 20.0));
}

#[test]
fn pseudo_hover_toggle_updates_incrementally_with_tight_paint_cache_damage_and_fresh_parity() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view class="flex flex-col gap-[8px]">
                <view aria:label="Unrelated" style="width: 120px; height: 24px; background-color: #222222" />
                <view
                    aria:label="HoverTarget"
                    class="flex flex-row hover:before:content-['!'] hover:before:w-[16px] hover:before:h-[16px] hover:before:bg-[#ff0000]"
                    style="width: 120px; height: 24px"
                >
                    <view aria:label="Inner" style="width: 20px; height: 16px" />
                </view>
            </view>
        }
    })
    .expect("mount");
    let snap = rt.presentation().expect("snap");
    let target_id = snap.find_label("HoverTarget").unwrap().id();
    let inner_id = snap.find_label("Inner").unwrap().id();
    let unrelated_id = snap.find_label("Unrelated").unwrap().id();

    let mut cache = tuffy_cache();
    let mut paint_cache = PaintCache::new();
    let env_idle = SceneEnv::default();
    let paths_idle = InteractionPaths::default();

    let s0 = Scene::build_cached(&snap, vp(200.0, 100.0), &env_idle, &paths_idle, &mut cache)
        .expect("idle scene");
    assert!(s0.pseudo_element(target_id, PseudoSlot::Before).is_none());
    assert_eq!(s0.node(inner_id).unwrap().rect().x, 0.0);
    let _ = paint_cache.prepare(&s0);
    paint_cache.commit();

    // Hover on HoverTarget: `::before` appears incrementally without full rebuild!
    let env_hover = SceneEnv::default().with_hovered(Some(target_id));
    let paths_hover = InteractionPaths::new(vec![target_id], Vec::new(), Vec::new(), 1);
    let s1 = Scene::build_cached(
        &snap,
        vp(200.0, 100.0),
        &env_hover,
        &paths_hover,
        &mut cache,
    )
    .expect("hover scene");
    assert_eq!(s1.layout_stats().full_rebuilds(), 0);
    let before = s1
        .pseudo_element(target_id, PseudoSlot::Before)
        .expect("::before appears on hover");
    assert_eq!(before.rect().width, 16.0);
    assert_eq!(s1.node(inner_id).unwrap().rect().x, 16.0);

    let stats_hover = paint_cache.prepare(&s1);
    assert!(
        !stats_hover.full_rebuild(),
        "pseudo-element appearance must use incremental PaintKey diff, not full rebuild"
    );
    assert!(
        stats_hover.elements_rebuilt() <= 3,
        "only HoverTarget, ::before, and shifted Inner should rebuild, got {}",
        stats_hover.elements_rebuilt()
    );
    let unrelated_rect = s1.node(unrelated_id).unwrap().rect();
    assert!(
        !stats_hover.damage().intersects(unrelated_rect),
        "damage must stay local to HoverTarget/::before and not touch Unrelated"
    );
    paint_cache.commit();

    // Compare incremental hover scene with fresh build.
    let mut fresh_cache = tuffy_cache();
    let s1_fresh = Scene::build_cached(
        &snap,
        vp(200.0, 100.0),
        &env_hover,
        &paths_hover,
        &mut fresh_cache,
    )
    .expect("fresh hover");
    assert_eq!(
        s1.pseudo_element(target_id, PseudoSlot::Before)
            .unwrap()
            .rect(),
        s1_fresh
            .pseudo_element(target_id, PseudoSlot::Before)
            .unwrap()
            .rect()
    );
    assert_eq!(
        s1.node(inner_id).unwrap().rect(),
        s1_fresh.node(inner_id).unwrap().rect()
    );

    // Unhover: `::before` disappears cleanly and Inner returns to x=0.
    let paths_unhover = InteractionPaths::new(Vec::new(), Vec::new(), Vec::new(), 2);
    let s2 = Scene::build_cached(
        &snap,
        vp(200.0, 100.0),
        &env_idle,
        &paths_unhover,
        &mut cache,
    )
    .expect("unhover scene");
    assert_eq!(s2.layout_stats().full_rebuilds(), 0);
    assert!(s2.pseudo_element(target_id, PseudoSlot::Before).is_none());
    assert_eq!(s2.node(inner_id).unwrap().rect().x, 0.0);
    let stats_unhover = paint_cache.prepare(&s2);
    assert!(!stats_unhover.full_rebuild());
    assert!(
        stats_unhover.damage().intersects(before.rect()),
        "disappearing ::before must include its previous rect in damage"
    );
}

#[test]
fn container_query_activates_pseudo_element_box_on_pass_two() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view class="@container" style="width: 480px; height: 60px">
                <view
                    aria:label="Card"
                    class="flex flex-row @sm:before:content-['WIDE'] @sm:before:w-[48px] @sm:before:h-[20px] @sm:before:bg-[#00ff00]"
                    style="width: 200px; height: 30px"
                >
                    <view aria:label="Body" style="width: 40px; height: 20px" />
                </view>
            </view>
        }
    })
    .expect("mount");
    let snap = rt.presentation().expect("snap");
    let card_id = snap.find_label("Card").unwrap().id();
    let body_id = snap.find_label("Body").unwrap().id();

    let scene = Scene::build(&snap, vp(500.0, 100.0)).expect("scene");
    let before = scene
        .pseudo_element(card_id, PseudoSlot::Before)
        .expect("@sm (24rem = 384px) container query must generate ::before on pass 2");
    assert_eq!(before.rect().width, 48.0);
    assert_eq!(before.text_content(), "WIDE");
    assert_eq!(scene.node(body_id).unwrap().rect().x, 48.0);
}

#[test]
fn s03_paint_bounds_cover_multi_layer_shadows_text_shadow_overline_and_2d_skew_matrix() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view class="p-[40px] flex flex-col gap-[20px]">
                <view
                    aria:label="ShadowCard"
                    style="width: 60px; height: 40px; box-shadow: inset 0 4px 10px #000000, 12px 16px 6px 4px #ff0000"
                />
                <view
                    aria:label="SkewCard"
                    style="width: 60px; height: 40px; transform: skewX(45deg); transform-origin: 0px 0px"
                />
                <view
                    aria:label="MatrixCard"
                    style="width: 40px; height: 40px; transform: matrix(2, 0, 0, 1, 10, 5); transform-origin: 0px 0px"
                />
                <text
                    aria:label="DecorText"
                    style="text-decoration-line: underline overline; text-shadow: 8px 6px 4px #0000ff"
                >"Hello"</text>
            </view>
        }
    })
    .expect("mount");
    let snap = rt.presentation().expect("snap");
    let mut cache = tuffy_cache();
    let scene = Scene::build_cached(
        &snap,
        vp(400.0, 400.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");

    // 1. Multi-layer shadow expands paint_bounds for the outer shadow (offset 12,16 + spread 4 + 2*blur 12).
    let shadow_el = scene
        .node(snap.find_label("ShadowCard").unwrap().id())
        .unwrap();
    let s_rect = shadow_el.rect();
    let s_bounds = shadow_el.paint_bounds();
    assert!(
        s_bounds.right() >= s_rect.right() + 12.0 + 4.0 + 12.0,
        "outer shadow must expand right paint_bounds: rect={s_rect:?} bounds={s_bounds:?}"
    );
    assert!(
        s_bounds.bottom() >= s_rect.bottom() + 16.0 + 4.0 + 12.0,
        "outer shadow must expand bottom paint_bounds: rect={s_rect:?} bounds={s_bounds:?}"
    );

    // 2. `skewX(45deg)` with `transform-origin: 0 0` shifts bottom corners right by height (40px).
    let skew_el = scene
        .node(snap.find_label("SkewCard").unwrap().id())
        .unwrap();
    let sk_rect = skew_el.rect();
    let sk_bounds = skew_el.paint_bounds();
    assert!(
        sk_bounds.right() >= sk_rect.right() + 39.0,
        "skewX(45deg) must widen paint_bounds by ~height: rect={sk_rect:?} bounds={sk_bounds:?}"
    );

    // 3. `matrix(2, 0, 0, 1, 10, 5)` doubles width (40 -> 80) and shifts x by +10.
    let mat_el = scene
        .node(snap.find_label("MatrixCard").unwrap().id())
        .unwrap();
    let m_rect = mat_el.rect();
    let m_bounds = mat_el.paint_bounds();
    assert!(
        m_bounds.width >= 80.0 && m_bounds.x >= m_rect.x + 8.0,
        "matrix(2,0,0,1,10,5) must scale & translate paint_bounds: rect={m_rect:?} bounds={m_bounds:?}"
    );

    // 4. `underline overline` emits both Underline and Overline scene decorations.
    let decor_id = snap.find_label("DecorText").unwrap().id();
    let kinds: Vec<DecorationKind> = scene
        .decorations()
        .iter()
        .filter(|d| d.node() == decor_id)
        .map(|d| d.kind())
        .collect();
    assert!(kinds.contains(&DecorationKind::Underline));
    assert!(kinds.contains(&DecorationKind::Overline));
}
