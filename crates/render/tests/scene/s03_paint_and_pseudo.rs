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

#[test]
fn s03_transform_transitions_decoration_bounds_and_negative_outline_bounds() {
    use std::time::Duration;

    #[component]
    fn MotionAndBoundsApp() -> MountResult<MountPlan> {
        css! {
            .mat-anim {
                width: 40px;
                height: 40px;
                transition-property: transform;
                transition-duration: 200ms;
                transition-timing-function: linear;
                transform: none;
            }
            .mat-anim:hover {
                transform: matrix(2, 0, 0, 2, 40, 20);
            }
            .skew-anim {
                width: 40px;
                height: 40px;
                transition-property: transform;
                transition-duration: 200ms;
                transition-timing-function: linear;
                transform: skewX(0deg);
            }
            .skew-anim:hover {
                transform: skewX(180deg);
            }
        }
        view! {
            <view class="flex flex-col gap-2" style="width: 320px; height: 260px; padding: 20px">
                <view aria:label="MatAnim" class="mat-anim" />
                <view aria:label="SkewAnim" class="skew-anim" />
                <text
                    aria:label="DoubleDec"
                    style="font-size: 20px; text-decoration-line: underline; text-decoration-style: double; text-decoration-thickness: 8px; text-underline-offset: 20px"
                >"Double"</text>
                <text
                    aria:label="WavyDec"
                    style="font-size: 20px; text-decoration-line: underline; text-decoration-style: wavy; text-decoration-thickness: 8px; text-underline-offset: 20px"
                >"Wavy"</text>
                <view
                    aria:label="NegOutline"
                    style="width: 80px; height: 40px; outline-width: 2px; outline-style: solid; outline-offset: -10px"
                />
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <MotionAndBoundsApp /> })
        .expect("mount");
    let snap = app.presentation().expect("snap");
    let vp = vp(320.0, 260.0);
    let mut cache = tuffy_cache();
    let env0 = SceneEnv::default();
    let paths0 = InteractionPaths::default();
    let s0 = Scene::build_cached(&snap, vp, &env0, &paths0, &mut cache).expect("s0");

    // 1. `double` and `wavy` text decorations must be strictly inside `paint_bounds`.
    let double_id = snap.find_label("DoubleDec").unwrap().id();
    let double_el = s0.node(double_id).unwrap();
    let double_dec = s0
        .decorations()
        .iter()
        .find(|d| d.node() == double_id && d.kind() == DecorationKind::Underline)
        .unwrap()
        .rect();
    let h = double_dec.height.max(1.0);
    let painted_double_bottom = double_dec.y + (h * 0.6).max(1.0) * 2.0 + (h * 0.8).max(1.0);
    assert!(
        double_el.paint_bounds().bottom() >= painted_double_bottom,
        "double decoration bottom {painted_double_bottom} exceeds paint_bounds {:?}",
        double_el.paint_bounds()
    );

    let wavy_id = snap.find_label("WavyDec").unwrap().id();
    let wavy_el = s0.node(wavy_id).unwrap();
    let wavy_dec = s0
        .decorations()
        .iter()
        .find(|d| d.node() == wavy_id && d.kind() == DecorationKind::Underline)
        .unwrap()
        .rect();
    let wh = wavy_dec.height.max(1.0);
    let wavy_half = (wh * 1.1).max(1.5) * 0.5 + (wh * 0.85).max(1.0) * 0.5;
    let painted_wavy_bottom = wavy_dec.y + wh * 0.5 + wavy_half;
    assert!(
        wavy_el.paint_bounds().bottom() >= painted_wavy_bottom,
        "wavy decoration bottom {painted_wavy_bottom} exceeds paint_bounds {:?}",
        wavy_el.paint_bounds()
    );

    // 2. Negative `outline-offset` must never shrink `paint_bounds` inside the border box.
    let neg_out = s0
        .node(snap.find_label("NegOutline").unwrap().id())
        .unwrap();
    assert!(
        neg_out.paint_bounds().x <= neg_out.rect().x
            && neg_out.paint_bounds().y <= neg_out.rect().y
            && neg_out.paint_bounds().right() >= neg_out.rect().right()
            && neg_out.paint_bounds().bottom() >= neg_out.rect().bottom(),
        "negative outline-offset must not shrink paint_bounds inside rect: rect={:?} bounds={:?}",
        neg_out.rect(),
        neg_out.paint_bounds()
    );

    // 3. `none -> matrix(2,0,0,2,40,20)` interpolates smoothly at midpoint (not collapsed to identity).
    let mat_id = snap.find_label("MatAnim").unwrap().id();
    let mat_start = s0.node(mat_id).unwrap().paint_bounds();
    let env_hover_mat = SceneEnv::default().with_hovered(Some(mat_id));
    let paths_hover_mat = InteractionPaths::new(vec![mat_id], Vec::new(), Vec::new(), 1);
    let _ = Scene::build_cached(&snap, vp, &env_hover_mat, &paths_hover_mat, &mut cache)
        .expect("start mat transition");
    cache.advance(Duration::from_millis(100));
    let s_mid_mat = Scene::build_cached(&snap, vp, &env_hover_mat, &paths_hover_mat, &mut cache)
        .expect("mid mat transition");
    let mat_mid = s_mid_mat.node(mat_id).unwrap().paint_bounds();
    assert!(
        mat_mid.width > mat_start.width + 10.0 && mat_mid.x > mat_start.x + 5.0,
        "none -> matrix() transition must interpolate at midpoint: start={mat_start:?} mid={mat_mid:?}"
    );

    // 4. `skewX(0deg) -> skewX(180deg)` crossing singular `90deg` at midpoint stays finite & bounded.
    let skew_id = snap.find_label("SkewAnim").unwrap().id();
    let env_hover_skew = SceneEnv::default().with_hovered(Some(skew_id));
    let paths_hover_skew = InteractionPaths::new(vec![skew_id], Vec::new(), Vec::new(), 2);
    let _ = Scene::build_cached(&snap, vp, &env_hover_skew, &paths_hover_skew, &mut cache)
        .expect("start skew transition");
    cache.advance(Duration::from_millis(100));
    let s_mid_skew = Scene::build_cached(&snap, vp, &env_hover_skew, &paths_hover_skew, &mut cache)
        .expect("mid skew transition");
    let sk_mid = s_mid_skew.node(skew_id).unwrap().paint_bounds();
    assert!(
        sk_mid.x.is_finite()
            && sk_mid.y.is_finite()
            && sk_mid.width.is_finite()
            && sk_mid.height.is_finite()
            && sk_mid.width.abs() < 10_000.0
            && sk_mid.height.abs() < 10_000.0,
        "singular skew midpoint must remain finite and bounded: {sk_mid:?}"
    );
}

#[test]
fn s03_transform_box_finite_chain_offscreen_ink_wavy_bounds_and_pseudo_text_isolation() {
    use zenui::style::{BorderStyle, TextAlign, TextDecoration, TextOverflow, parse_class_literal};

    #[component]
    fn CompNoBorderChild() -> MountResult<MountPlan> {
        let legacy_border =
            zenui::view::ClassList::from_vec(parse_class_literal("border").expect("border"));
        css! {
            view {
                border-style: none;
            }
        }
        view! {
            <view
                aria:label="CompNoBorderLegacyBorder"
                class={legacy_border}
                style="width: 60px; height: 30px"
            />
        }
    }

    #[component]
    fn TransformAndPseudoScene() -> MountResult<MountPlan> {
        let legacy_rounded =
            zenui::view::ClassList::from_vec(parse_class_literal("rounded-lg").expect("rounded"));
        css! {
            .pseudo-host {
                direction: rtl;
                text-overflow: ellipsis;
                -webkit-line-clamp: 1;
                text-decoration-line: underline;
                width: 160px;
            }
            .pseudo-host::before {
                content: "Line1\nLine2";
                direction: ltr;
                width: 120px;
            }
        }
        view! {
            <view class="relative flex flex-col gap-2" style="width: 320px; height: 260px">
                <view
                    aria:label="ContentBoxTranslate"
                    style="box-sizing: border-box; width: 100px; height: 60px; padding: 10px; border: 5px solid #000000; transform-box: content-box; transform: translateX(50%)"
                />
                <view style="transform: scale(1000)">
                    <view style="transform: scale(1000)">
                        <view style="transform: scale(1000)">
                            <view style="transform: scale(1000)">
                                <view style="transform: scale(1000)">
                                    <view style="transform: scale(1000)">
                                        <view style="transform: scale(1000)">
                                            <view style="transform: scale(1000)">
                                                <view style="transform: scale(1000)">
                                                    <view style="transform: scale(1000)">
                                                        <view style="transform: scale(1000)">
                                                            <view aria:label="OverflowScaleLeaf" style="width: 10px; height: 10px; transform: scale(1000)" />
                                                        </view>
                                                    </view>
                                                </view>
                                            </view>
                                        </view>
                                    </view>
                                </view>
                            </view>
                        </view>
                    </view>
                </view>
                <view
                    aria:label="OffscreenShadowBox"
                    style="position: absolute; left: -80px; top: 10px; width: 40px; height: 20px; box-shadow: 60px 0 0 #ff0000"
                />
                <text
                    aria:label="WavyHoriz"
                    style="font-size: 20px; text-decoration-line: underline; text-decoration-style: wavy; text-decoration-thickness: 8px"
                >"Wave"</text>
                <view aria:label="PseudoHost" class="pseudo-host" />
                <text aria:label="NormalText" style="font-size: 24px; font-style: normal">"Hello"</text>
                <text aria:label="ObliqueText" style="font-size: 24px; font-style: oblique 25deg">"Hello"</text>
                <view
                    aria:label="SameCornerLegacyRadius"
                    class={legacy_rounded}
                    style="width: 60px; height: 30px; border-top-right-radius: 10px"
                />
                <CompNoBorderChild />
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <TransformAndPseudoScene /> })
        .expect("mount");
    let snap = rt.presentation().expect("snap");
    let mut cache = tuffy_cache();
    let scene = Scene::build_cached(
        &snap,
        vp(320.0, 260.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");

    // 1. `transform-box: content-box` resolves `translateX(50%)` against 70px content box (+35px), not 100px (+50px).
    let cb = scene
        .node(snap.find_label("ContentBoxTranslate").unwrap().id())
        .unwrap();
    let expected_left = cb.rect().x + 35.0;
    assert!(
        (cb.paint_bounds().x - (expected_left - 1.0)).abs() <= 1.5,
        "content-box translateX(50%) must shift by 35px, not 50px: rect={:?} bounds={:?}",
        cb.rect(),
        cb.paint_bounds()
    );

    // 2. 12 nested `scale(1000)` transforms saturate cleanly without NaN/Inf.
    let ov_scale = scene
        .node(snap.find_label("OverflowScaleLeaf").unwrap().id())
        .unwrap()
        .paint_bounds();
    assert!(
        ov_scale.x.is_finite()
            && ov_scale.y.is_finite()
            && ov_scale.width.is_finite()
            && ov_scale.height.is_finite(),
        "nested scale overflow must stay finite: {ov_scale:?}"
    );

    // 3. Offscreen box with onscreen shadow is excluded from `visible_elements()` (hit/rect exact)
    //    but IS included in `PaintCache` (paint_visible).
    let off_id = snap.find_label("OffscreenShadowBox").unwrap().id();
    assert!(
        !scene.visible_elements().any(|el| el.id() == off_id),
        "offscreen element rect must stay excluded from visible_elements()"
    );
    let mut pc = PaintCache::new();
    let stats = pc.prepare(&scene);
    assert!(
        stats.elements_rebuilt() >= scene.visible_elements().count() as u64 + 2,
        "paint records must include both ::before and OffscreenShadowBox beyond visible_elements()"
    );

    // 4. Wavy text decoration `paint_bounds` covers horizontal stroke cap overhang on both ends.
    let wavy_id = snap.find_label("WavyHoriz").unwrap().id();
    let wavy_el = scene.node(wavy_id).unwrap();
    let wavy_dec = scene
        .decorations()
        .iter()
        .find(|d| d.node() == wavy_id && d.kind() == DecorationKind::Underline)
        .unwrap()
        .rect();
    let wavy_pad_x = (wavy_dec.height.max(1.0) * 0.85).max(1.0) * 0.5;
    assert!(
        wavy_el.paint_bounds().x <= wavy_dec.x - wavy_pad_x
            && wavy_el.paint_bounds().right() >= wavy_dec.right() + wavy_pad_x,
        "wavy decoration horizontal overhang must be covered by paint_bounds: dec={wavy_dec:?} bounds={:?}",
        wavy_el.paint_bounds()
    );

    // 5. `::before` does not inherit non-inherited `line_clamp`/`text_overflow`/`decoration`
    //    and re-resolves logical `text-align: start` under its own `direction: ltr`.
    let host_id = snap.find_label("PseudoHost").unwrap().id();
    let before = scene
        .pseudo_element(host_id, PseudoSlot::Before)
        .expect("::before");
    let br = before.resolved_style();
    assert_eq!(br.line_clamp(), None);
    assert_eq!(br.text_overflow(), TextOverflow::Clip);
    assert_eq!(br.text_decoration(), TextDecoration::None);
    assert_eq!(
        br.text_align(),
        TextAlign::Left,
        "::before with direction: ltr must flip logical start alignment to Left"
    );

    // 6. `font-style: oblique 25deg` propagates `skew_degrees` onto `TextRun` and widens `paint_bounds`.
    let norm_el = scene
        .node(snap.find_label("NormalText").unwrap().id())
        .unwrap();
    let obl_el = scene
        .node(snap.find_label("ObliqueText").unwrap().id())
        .unwrap();
    assert!(
        obl_el.text().iter().any(|r| r.skew_degrees() > 20.0),
        "oblique 25deg must set TextRun::skew_degrees"
    );
    assert!(
        obl_el.paint_bounds().width > norm_el.paint_bounds().width + 5.0,
        "oblique skew must widen paint_bounds: norm={:?} obl={:?}",
        norm_el.paint_bounds(),
        obl_el.paint_bounds()
    );

    // 7. Legacy `rounded-lg` (10px) + single-corner `border-top-right-radius: 10px` keeps 10px (not wiped to 0).
    let same_rad = scene
        .node(snap.find_label("SameCornerLegacyRadius").unwrap().id())
        .unwrap()
        .resolved_style();
    assert!(
        (same_rad.radius() - 10.0).abs() <= 0.1,
        "equal-value single-corner override must preserve 10px radius, got {}",
        same_rad.radius()
    );

    // 8. Legacy `border` stays `Solid` even alongside `Origin::Components` `border-style: none`.
    let comp_border = scene
        .node(snap.find_label("CompNoBorderLegacyBorder").unwrap().id())
        .unwrap()
        .resolved_style();
    assert_eq!(comp_border.border_style(), BorderStyle::Solid);
}

#[test]
fn border_radius_10000px_and_rounded_full() {
    #[component]
    fn LargePillRadiusScene() -> MountResult<MountPlan> {
        view! {
            <view style="width: 400px; height: 200px; display: flex; flex-direction: row">
                <view aria:label="Rad10k" style="width: 100px; height: 100px; border-radius: 10000px" />
                <view aria:label="RadFull" class="rounded-full" style="width: 100px; height: 100px" />
                <view aria:label="RadLegacy9999" style="width: 200px; height: 100px; border-radius: 9999px" />
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <LargePillRadiusScene /> })
        .expect("mount");
    let snap = app.presentation().expect("snap");
    let mut cache = SceneCache::new();
    let scene = Scene::build_cached(
        &snap,
        Viewport::new(400.0, 200.0, 1.0).expect("vp"),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");

    let r10k = scene
        .node(snap.find_label("Rad10k").unwrap().id())
        .unwrap()
        .resolved_style();
    assert!(
        !r10k.is_radius_full() && (r10k.radius() - 10_000.0).abs() < 0.1,
        "border-radius: 10000px must not be coerced to radius_full, got full={} radius={}",
        r10k.is_radius_full(),
        r10k.radius()
    );
    let eff_30k = r10k.effective_radii(30_000.0, 30_000.0);
    assert!(
        (eff_30k.0 - 10_000.0).abs() < 0.1 && (eff_30k.1 - 10_000.0).abs() < 0.1,
        "10000px radius on 30000x30000 box must resolve to (10000, 10000), got {eff_30k:?}"
    );

    let rfull = scene
        .node(snap.find_label("RadFull").unwrap().id())
        .unwrap()
        .resolved_style();
    assert!(
        rfull.is_radius_full(),
        "Tailwind rounded-full (calc(infinity * 1px)) must remain radius_full"
    );

    let r9999 = scene
        .node(snap.find_label("RadLegacy9999").unwrap().id())
        .unwrap()
        .resolved_style();
    let eff_pill = r9999.effective_radii(200.0, 100.0);
    assert!(
        (eff_pill.0 - 50.0).abs() < 0.1 && (eff_pill.1 - 50.0).abs() < 0.1,
        "legacy border-radius: 9999px on 200x100 must still clamp to pill (50, 50), got {eff_pill:?}"
    );
}

#[test]
fn zero_subpixel_decoration_thickness_and_selection_bounds() {
    #[component]
    fn ZeroSubpixelDecorationScene() -> MountResult<MountPlan> {
        view! {
            <view style="width: 400px; height: 240px; display: flex; flex-direction: column; gap: 12px; padding: 8px">
                <text
                    aria:label="DecZero"
                    class="underline decoration-0"
                    style="font-size: 16px; text-underline-offset: 24px"
                >
                    "Hello"
                </text>
                <text
                    aria:label="DecPlain"
                    style="font-size: 16px"
                >
                    "Hello"
                </text>
                <text
                    aria:label="DecHalf"
                    style="font-size: 16px; text-decoration-line: underline; text-decoration-thickness: 0.5px"
                >
                    "Hello"
                </text>
                <text-input
                    aria:label="SelEffects"
                    value="AAAA"
                    class="selection:text-shadow-[0px_24px_0px_#ff0000] selection:underline selection:underline-offset-[20px] selection:decoration-2"
                    style="width: 120px; height: 32px; font-size: 16px"
                />
                <text-input
                    aria:label="SelPlain"
                    value="AAAA"
                    style="width: 120px; height: 32px; font-size: 16px"
                />
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <ZeroSubpixelDecorationScene /> })
        .expect("mount");
    rt.focus("SelEffects").expect("focus SelEffects");
    let sel_id = rt
        .presentation()
        .expect("pre-snap")
        .find_label("SelEffects")
        .unwrap()
        .id();
    rt.select_all_node(sel_id).expect("select all");
    let snap = rt.presentation().expect("snap");
    let mut cache = tuffy_cache();
    let scene = Scene::build_cached(
        &snap,
        vp(400.0, 240.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");

    // 1. `text-decoration-thickness: 0px` (`decoration-0`) emits 0 underline decorations and does NOT inflate paint_bounds.
    let dec_zero_id = snap.find_label("DecZero").unwrap().id();
    let dec_zero = scene.node(dec_zero_id).unwrap();
    let dec_plain = scene
        .node(snap.find_label("DecPlain").unwrap().id())
        .unwrap();
    assert!(
        scene
            .decorations()
            .iter()
            .all(|d| !(d.node() == dec_zero_id && d.kind() == DecorationKind::Underline)),
        "text-decoration-thickness: 0px must emit zero underline decorations"
    );
    assert!(
        (dec_zero.paint_bounds().height - dec_plain.paint_bounds().height).abs() < 0.1,
        "text-decoration-thickness: 0px must not expand paint_bounds for text-underline-offset (zero={:?} plain={:?})",
        dec_zero.paint_bounds(),
        dec_plain.paint_bounds()
    );

    // 2. `text-decoration-thickness: 0.5px` preserves exact 0.5px height (not clamped to 1.0px).
    let dec_half_id = snap.find_label("DecHalf").unwrap().id();
    let half_rect = scene
        .decorations()
        .iter()
        .find(|d| d.node() == dec_half_id && d.kind() == DecorationKind::Underline)
        .expect("0.5px underline")
        .rect();
    assert!(
        (half_rect.height - 0.5).abs() < 1e-4,
        "text-decoration-thickness: 0.5px must preserve exact 0.5px height, got {}",
        half_rect.height
    );

    // 3. `::selection { text-shadow; text-decoration-*; }` expands paint_bounds to cover selection shadow & underline.
    let sel_fx = scene.node(sel_id).unwrap();
    let sel_plain = scene
        .node(snap.find_label("SelPlain").unwrap().id())
        .unwrap();
    assert!(
        sel_fx.paint_bounds().bottom() - sel_fx.rect().bottom()
            > sel_plain.paint_bounds().bottom() - sel_plain.rect().bottom() + 6.0,
        "::selection text-shadow/underline must expand paint_bounds downward (fx={:?}/{:?} plain={:?}/{:?})",
        sel_fx.rect(),
        sel_fx.paint_bounds(),
        sel_plain.rect(),
        sel_plain.paint_bounds()
    );
}

#[test]
fn selection_zero_thickness_bounds_and_webkit_box_orient_layout() {
    #[component]
    fn SelectionZeroThicknessScene() -> MountResult<MountPlan> {
        view! {
            <view style="width: 400px; height: 400px; display: flex; flex-direction: column; gap: 12px">
                <text-input
                    aria:label="SelFromZero"
                    value="AAAA"
                    class="underline decoration-0 selection:decoration-6 selection:underline-offset-[20px]"
                    style="width: 120px; height: 32px; font-size: 16px"
                />
                <text-input
                    aria:label="SelPlain"
                    value="AAAA"
                    style="width: 120px; height: 32px; font-size: 16px"
                />
                <view
                    aria:label="BoxHoriz"
                    style="width: 160px; display: -webkit-box; -webkit-box-orient: horizontal"
                >
                    <view aria:label="H0" style="width: 40px; height: 20px" />
                    <view aria:label="H1" style="width: 40px; height: 20px" />
                </view>
                <view
                    aria:label="BoxVert"
                    style="width: 160px; display: -webkit-box; -webkit-box-orient: vertical"
                >
                    <view aria:label="V0" style="width: 40px; height: 20px" />
                    <view aria:label="V1" style="width: 40px; height: 20px" />
                </view>
                <text
                    aria:label="ClampHoriz"
                    style="width: 60px; font-size: 14px; display: -webkit-box; -webkit-box-orient: horizontal; -webkit-line-clamp: 1; overflow: hidden"
                >
                    "one two three four five six seven eight"
                </text>
                <text
                    aria:label="ClampVert"
                    style="width: 60px; font-size: 14px; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 1; overflow: hidden"
                >
                    "one two three four five six seven eight"
                </text>
                <text
                    aria:label="TwClamp2"
                    class="line-clamp-2"
                    style="width: 60px; font-size: 14px"
                >
                    "one two three four five six seven eight"
                </text>
                <text
                    aria:label="TwClampNone"
                    class="line-clamp-2 line-clamp-none"
                    style="width: 60px; font-size: 14px"
                >
                    "one two three four five six seven eight"
                </text>
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <SelectionZeroThicknessScene /> })
        .expect("mount");
    let sel_id = rt
        .presentation()
        .expect("pre")
        .find_label("SelFromZero")
        .unwrap()
        .id();
    rt.select_all_node(sel_id).expect("select all");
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

    // 1. Base `underline decoration-0` + `::selection { decoration-6; underline-offset-[20px] }` expands paint_bounds
    //    down to `baseline + 20 + 6` (extending >= 9px below the 32px input box; previously 0px when base thickness == 0).
    let sel_zero = scene.node(sel_id).unwrap();
    let sel_plain = scene
        .node(snap.find_label("SelPlain").unwrap().id())
        .unwrap();
    let sel_base = sel_zero.text()[0].baseline();
    let delta_bottom = (sel_zero.paint_bounds().bottom() - sel_zero.rect().bottom())
        - (sel_plain.paint_bounds().bottom() - sel_plain.rect().bottom());
    assert!(
        sel_zero.paint_bounds().bottom() >= sel_base + 25.5 && delta_bottom >= 9.0,
        "base decoration-0 + ::selection thickness=6px offset=20px must cover baseline+26 ({}) and expand paint_bounds.bottom() by >= 9px (got pb={} delta={delta_bottom})",
        sel_base + 26.0,
        sel_zero.paint_bounds().bottom()
    );

    // 2. `-webkit-box-orient: horizontal` lays out children side-by-side; `vertical` stacks vertically.
    let h0 = scene
        .node(snap.find_label("H0").unwrap().id())
        .unwrap()
        .rect();
    let h1 = scene
        .node(snap.find_label("H1").unwrap().id())
        .unwrap()
        .rect();
    assert!(
        (h1.x - h0.right()).abs() < 0.1 && (h1.y - h0.y).abs() < 0.1,
        "horizontal -webkit-box must lay out children side-by-side: h0={h0:?} h1={h1:?}"
    );
    let v0 = scene
        .node(snap.find_label("V0").unwrap().id())
        .unwrap()
        .rect();
    let v1 = scene
        .node(snap.find_label("V1").unwrap().id())
        .unwrap()
        .rect();
    assert!(
        (v1.x - v0.x).abs() < 0.1 && (v1.y - v0.bottom()).abs() < 0.1,
        "vertical -webkit-box must stack children vertically: v0={v0:?} v1={v1:?}"
    );

    // 3. `-webkit-box-orient: horizontal` suppresses `-webkit-line-clamp`, while `vertical` & Tailwind `line-clamp-2` clamp,
    //    and Tailwind `line-clamp-none` restores full multi-line height.
    let ch = scene
        .node(snap.find_label("ClampHoriz").unwrap().id())
        .unwrap();
    let cv = scene
        .node(snap.find_label("ClampVert").unwrap().id())
        .unwrap();
    assert!(
        ch.text().len() > cv.text().len() && cv.text().len() == 1,
        "horizontal -webkit-box must suppress line-clamp while vertical clamps to 1 line: horiz={} vert={}",
        ch.text().len(),
        cv.text().len()
    );
    let tw2 = scene
        .node(snap.find_label("TwClamp2").unwrap().id())
        .unwrap();
    let twn = scene
        .node(snap.find_label("TwClampNone").unwrap().id())
        .unwrap();
    assert!(
        tw2.text().len() == 2 && twn.text().len() > 2,
        "Tailwind line-clamp-2 must clamp to 2 lines and line-clamp-none must unclamp: clamp2={} none={}",
        tw2.text().len(),
        twn.text().len()
    );
}

#[test]
fn webkit_box_adr0074_coexistence() {
    use zenui::style::parse_class_literal;
    use zenui::view::ClassList;

    fn legacy_class(s: &'static str) -> ClassList {
        ClassList::from_vec(parse_class_literal(s).expect(s))
    }

    #[component]
    fn CoexistScene() -> MountResult<MountPlan> {
        let legacy_bare_flex_col = legacy_class("flex-col");
        let legacy_flex_col = legacy_class("flex flex-col");
        let legacy_grid = legacy_class("grid grid-cols-2");
        let legacy_col_for_inline = legacy_class("flex-col");
        let legacy_clamp2 = legacy_class("line-clamp-2");
        css! {
            view[data-wb="horiz"],
            text[data-wb="horiz"] {
                display: -webkit-box;
                -webkit-box-orient: horizontal;
            }
        }
        view! {
            <view style="width: 300px; height: 420px; display: flex; flex-direction: column; gap: 8px">
                // 1. Bare legacy `ClassList("flex-col")` (NO `Property::Display`) MUST beat component `-webkit-box-orient: horizontal`.
                <view aria:label="LegacyBareFlexCol" data:wb="horiz" class={legacy_bare_flex_col} style="width: 160px">
                    <view aria:label="BFC0" style="width: 40px; height: 20px" />
                    <view aria:label="BFC1" style="width: 40px; height: 20px" />
                </view>
                // 2. Legacy `ClassList("flex flex-col")` beats component `display: -webkit-box; -webkit-box-orient: horizontal`.
                <view aria:label="LegacyFlexCol" data:wb="horiz" class={legacy_flex_col} style="width: 160px">
                    <view aria:label="FC0" style="width: 40px; height: 20px" />
                    <view aria:label="FC1" style="width: 40px; height: 20px" />
                </view>
                // 3. Legacy `ClassList("grid grid-cols-2")` is not clobbered to Flex by component `-webkit-box`.
                <view aria:label="LegacyGrid" data:wb="horiz" class={legacy_grid} style="width: 120px">
                    <view aria:label="G0" style="height: 20px" />
                    <view aria:label="G1" style="height: 20px" />
                    <view aria:label="G2" style="height: 20px" />
                </view>
                // 4. Inline `flex-direction: column-reverse` beats legacy `ClassList("flex-col")` even with component `-webkit-box`.
                <view
                    aria:label="InlineColRev"
                    data:wb="horiz"
                    class={legacy_col_for_inline}
                    style="width: 160px; flex-direction: column-reverse"
                >
                    <view aria:label="CR0" style="width: 40px; height: 20px" />
                    <view aria:label="CR1" style="width: 40px; height: 20px" />
                </view>
                // 5. Bare legacy `ClassList("line-clamp-2")` (NO `Property::Display`) MUST stay clamped at 2 lines over component `-webkit-box-orient: horizontal`.
                <text
                    aria:label="LegacyClamp2"
                    data:wb="horiz"
                    class={legacy_clamp2}
                    style="width: 60px; font-size: 14px"
                >
                    "one two three four five six seven eight"
                </text>
                // 6. Pure CSS `display: -webkit-box; -webkit-box-orient: horizontal` + `flex-direction: column` (no legacy ClassList)
                //    stays horizontal per Chromium `-webkit-box` semantics.
                <view
                    aria:label="PureCssWebkitBox"
                    data:wb="horiz"
                    style="width: 160px; flex-direction: column"
                >
                    <view aria:label="PC0" style="width: 40px; height: 20px" />
                    <view aria:label="PC1" style="width: 40px; height: 20px" />
                </view>
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <CoexistScene /> }).expect("mount");
    let snap = rt.presentation().expect("snap");
    for label in [
        "LegacyBareFlexCol",
        "LegacyFlexCol",
        "LegacyGrid",
        "InlineColRev",
        "LegacyClamp2",
    ] {
        assert!(
            !snap.find_label(label).unwrap().styles().is_empty(),
            "{label} must carry real legacy ClassList declarations so ADR-0074 coexistence is exercised"
        );
    }
    let mut cache = tuffy_cache();
    let scene = Scene::build_cached(
        &snap,
        vp(300.0, 420.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");

    // 1. LegacyBareFlexCol: BFC1 sits BELOW BFC0!
    let bfc0 = scene
        .node(snap.find_label("BFC0").unwrap().id())
        .unwrap()
        .rect();
    let bfc1 = scene
        .node(snap.find_label("BFC1").unwrap().id())
        .unwrap()
        .rect();
    assert!(
        (bfc1.x - bfc0.x).abs() < 0.1 && (bfc1.y - bfc0.bottom()).abs() < 0.1,
        "bare legacy `flex-col` must not be clobbered by component `-webkit-box-orient: horizontal`: bfc0={bfc0:?} bfc1={bfc1:?}"
    );

    // 2. LegacyFlexCol: FC1 sits BELOW FC0!
    let fc0 = scene
        .node(snap.find_label("FC0").unwrap().id())
        .unwrap()
        .rect();
    let fc1 = scene
        .node(snap.find_label("FC1").unwrap().id())
        .unwrap()
        .rect();
    assert!(
        (fc1.x - fc0.x).abs() < 0.1 && (fc1.y - fc0.bottom()).abs() < 0.1,
        "legacy `flex flex-col` must beat component `-webkit-box`: fc0={fc0:?} fc1={fc1:?}"
    );

    // 3. LegacyGrid: 2-column grid layout preserved.
    let g0 = scene
        .node(snap.find_label("G0").unwrap().id())
        .unwrap()
        .rect();
    let g1 = scene
        .node(snap.find_label("G1").unwrap().id())
        .unwrap()
        .rect();
    let g2 = scene
        .node(snap.find_label("G2").unwrap().id())
        .unwrap()
        .rect();
    assert!(
        (g0.width - 60.0).abs() < 0.5
            && (g1.x - g0.right()).abs() < 0.5
            && (g2.y - g0.bottom()).abs() < 0.5
            && (g2.x - g0.x).abs() < 0.5,
        "legacy `grid grid-cols-2` must not be clobbered by component `-webkit-box`: g0={g0:?} g1={g1:?} g2={g2:?}"
    );

    // 4. InlineColRev: CR0 sits BELOW CR1 (inline beats legacy `flex-col`).
    let cr0 = scene
        .node(snap.find_label("CR0").unwrap().id())
        .unwrap()
        .rect();
    let cr1 = scene
        .node(snap.find_label("CR1").unwrap().id())
        .unwrap()
        .rect();
    assert!(
        (cr0.x - cr1.x).abs() < 0.1 && (cr0.y - cr1.bottom()).abs() < 0.1,
        "inline `flex-direction: column-reverse` must beat legacy `flex-col` & component `-webkit-box`: cr0={cr0:?} cr1={cr1:?}"
    );

    // 5. LegacyClamp2: stays clamped to 2 lines over component `-webkit-box-orient: horizontal`.
    let lc2 = scene
        .node(snap.find_label("LegacyClamp2").unwrap().id())
        .unwrap();
    assert_eq!(
        lc2.text().len(),
        2,
        "bare legacy `line-clamp-2` must stay clamped to 2 lines over component `-webkit-box-orient: horizontal`, got {}",
        lc2.text().len()
    );

    // 6. PureCssWebkitBox: PC1 sits to the RIGHT of PC0 (pure CSS `-webkit-box-orient` governs).
    let pc0 = scene
        .node(snap.find_label("PC0").unwrap().id())
        .unwrap()
        .rect();
    let pc1 = scene
        .node(snap.find_label("PC1").unwrap().id())
        .unwrap()
        .rect();
    assert!(
        (pc1.x - pc0.right()).abs() < 0.1 && (pc1.y - pc0.y).abs() < 0.1,
        "pure CSS horizontal `-webkit-box` must lay out children horizontally even with `flex-direction: column`: pc0={pc0:?} pc1={pc1:?}"
    );
}

#[test]
fn dark_theme_current_color_and_from_font_thickness() {
    use zenui::style::theme::Theme;
    use zenui::style::token::ColorToken;

    #[component]
    fn DarkAndFromFontScene() -> MountResult<MountPlan> {
        css! {
            .ff-ph::placeholder {
                text-decoration-line: underline;
                text-decoration-thickness: from-font;
            }
            .ff-sel::selection {
                text-decoration-line: underline;
                text-decoration-thickness: from-font;
                text-underline-offset: 80px;
            }
            .auto-sel::selection {
                text-decoration-line: underline;
                text-decoration-thickness: auto;
                text-underline-offset: 80px;
            }
        }
        view! {
            <view style="width: 400px; height: 420px; display: flex; flex-direction: column; gap: 8px">
                <text
                    aria:label="DarkCurrentColor"
                    style="font-size: 16px; border: 2px solid currentColor; outline: 2px solid currentColor; box-shadow: 0px 2px 0px currentColor; text-shadow: 0px 2px 0px currentColor; text-decoration: underline; text-decoration-color: color-mix(in srgb, currentColor 50%, #ff0000); background-image: linear-gradient(currentColor, currentColor)"
                >
                    "Dark"
                </text>
                <text
                    aria:label="AutoThick"
                    style="font-size: 36px; text-decoration-line: underline; text-decoration-thickness: auto"
                >
                    "AAAA"
                </text>
                <text
                    aria:label="FromFontThick"
                    style="font-size: 36px; text-decoration-line: underline; text-decoration-thickness: from-font"
                >
                    "AAAA"
                </text>
                <text-input
                    aria:label="FromFontPlaceholder"
                    value=""
                    placeholder="AAAA"
                    class="ff-ph"
                    style="width: 140px; height: 52px; font-size: 36px"
                />
                <text-input
                    aria:label="FromFontSelection"
                    value="AAAA"
                    class="ff-sel"
                    style="width: 140px; height: 52px; flex-grow: 0; font-size: 36px"
                />
                <text-input
                    aria:label="AutoSelection"
                    value="AAAA"
                    class="auto-sel"
                    style="width: 140px; height: 52px; flex-grow: 0; font-size: 36px"
                />
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <DarkAndFromFontScene /> })
        .expect("mount");
    let pre = rt.presentation().expect("pre");
    let sel_id = pre.find_label("FromFontSelection").unwrap().id();
    let auto_sel_id = pre.find_label("AutoSelection").unwrap().id();
    rt.select_all_node(sel_id).expect("select all ff");
    rt.select_all_node(auto_sel_id).expect("select all auto");
    let snap = rt.presentation().expect("snap");

    // 1. Dark theme foreground `[250, 250, 250, 255]` propagates into border, outline, box-shadow, and text-shadow.
    let dark_theme = Theme::dark();
    let dark_fg = dark_theme.color(ColorToken::Foreground).expect("dark fg");
    let dark_env = SceneEnv::default().with_theme(dark_theme);
    let mut cache = tuffy_cache();
    let scene = Scene::build_cached(
        &snap,
        vp(400.0, 420.0),
        &dark_env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("dark scene");

    let dark_id = snap.find_label("DarkCurrentColor").unwrap().id();
    let dark_node = scene.node(dark_id).unwrap();
    assert_eq!(
        dark_node.resolved_style().border_color(),
        Some(zenui::style::Color::Literal(dark_fg)),
        "dark-theme border-color: currentColor must use Theme::dark() Foreground"
    );
    assert_eq!(
        dark_node.resolved_style().outline_color(),
        Some(zenui::style::Color::Literal(dark_fg)),
        "dark-theme outline-color: currentColor must use Theme::dark() Foreground"
    );
    assert_eq!(
        dark_node
            .resolved_style()
            .shadow()
            .expect("box-shadow")
            .color(),
        dark_fg,
        "dark-theme box-shadow: currentColor must use Theme::dark() Foreground"
    );
    // High-contrast theme foreground syncs identically (both Light and Dark appearance, dark & white HC).
    let hc_dark = Theme::high_contrast(zenui_render::HighContrastColors {
        window: [0, 0, 0, 255],
        window_text: [255, 255, 0, 255],
        button_face: [0, 0, 0, 255],
        button_highlight: [255, 255, 255, 255],
        button_shadow: [128, 128, 128, 255],
        gray_text: [63, 242, 63, 255],
        highlight: [26, 235, 255, 255],
        highlight_text: [0, 0, 0, 255],
        window_frame: [255, 255, 255, 255],
    });
    let hc_fg = hc_dark.color(ColorToken::Foreground).expect("hc fg");
    let hc_env = SceneEnv::default().with_theme(hc_dark.clone());
    let hc_scene = Scene::build_cached(
        &snap,
        vp(400.0, 320.0),
        &hc_env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("hc scene");
    assert_eq!(
        hc_scene
            .node(dark_id)
            .unwrap()
            .resolved_style()
            .border_color(),
        Some(zenui::style::Color::Literal(hc_fg)),
        "high-contrast border-color: currentColor must use Theme::high_contrast() Foreground"
    );

    // 2. `text-decoration-thickness: from-font` on Tuffy at 36px uses Tuffy's real font underline metric
    //    (strictly different from `auto` `36 * 0.08 = 2.88px`) on base and `::placeholder`.
    let auto_id = snap.find_label("AutoThick").unwrap().id();
    let ff_id = snap.find_label("FromFontThick").unwrap().id();
    let ff_ph_id = snap.find_label("FromFontPlaceholder").unwrap().id();

    let ul_height = |id| -> f32 {
        scene
            .decorations()
            .iter()
            .find(|d| d.node() == id && d.kind() == DecorationKind::Underline)
            .expect("underline decoration")
            .rect()
            .height
    };
    let auto_h = ul_height(auto_id);
    let ff_h = ul_height(ff_id);
    let ff_ph_h = ul_height(ff_ph_id);
    let run_font_ul = scene.node(ff_id).unwrap().text()[0].underline_thickness();
    assert!(
        run_font_ul > 0.0 && (auto_h - 36.0 * 0.08).abs() < 1e-3,
        "expected Tuffy underline_thickness > 0 and auto=2.88px, got font={run_font_ul} auto={auto_h}"
    );
    assert!(
        (ff_h - run_font_ul).abs() < 1e-4 && (ff_h - auto_h).abs() > 0.5,
        "from-font base underline must match Tuffy metric ({run_font_ul}) and differ from auto ({auto_h}), got {ff_h}"
    );
    assert!(
        (ff_ph_h - run_font_ul).abs() < 1e-4,
        "from-font ::placeholder underline must match Tuffy metric ({run_font_ul}), got {ff_ph_h}"
    );
    // Non-vacuous `::selection { text-decoration-thickness: from-font }` check:
    // with `text-underline-offset: 80px` (> `font-size: 36px` glyph extent & box height),
    // `paint_bounds.bottom() - baseline` directly equals `80 + thickness + 1px damage margin`,
    // so `from-font` matches `run_font_ul` and `auto - from-font` matches `auto_h - run_font_ul`.
    let ff_sel_node = scene.node(sel_id).unwrap();
    let auto_sel_node = scene.node(auto_sel_id).unwrap();
    let ff_overhang = ff_sel_node.paint_bounds().bottom() - ff_sel_node.text()[0].baseline();
    let auto_overhang = auto_sel_node.paint_bounds().bottom() - auto_sel_node.text()[0].baseline();
    let expected_diff = auto_h - run_font_ul;
    assert!(
        (ff_overhang - (80.0 + run_font_ul + 1.0)).abs() < 0.05
            && ((auto_overhang - ff_overhang) - expected_diff).abs() < 0.05,
        "selection from-font vs auto paint_bounds overhang must match 80+from-font+1 and delta={expected_diff} (auto={auto_overhang}, ff={ff_overhang})"
    );
}

#[test]
fn theme_foreground_appearance_matrix_and_selection_from_font_bounds() {
    use zenui::style::theme::{Theme, ThemeMode};
    use zenui::style::token::{ColorToken, TOKENS, TokenId, TokenValue};
    use zenui_presentation::Appearance;

    #[component]
    fn MatrixScene() -> MountResult<MountPlan> {
        css! {
            .sel-ff::selection {
                text-decoration-line: underline;
                text-decoration-thickness: from-font;
                text-underline-offset: 80px;
            }
            .sel-thick::selection {
                text-decoration-line: underline;
                text-decoration-thickness: 12px;
                text-underline-offset: 80px;
            }
        }
        view! {
            <view style="width: 400px; height: 320px; display: flex; flex-direction: column; gap: 8px">
                <text
                    aria:label="RootBorder"
                    style="width: 140px; height: 24px; border: 2px solid currentColor; outline: 2px solid currentColor; box-shadow: 0 0 0 2px currentColor"
                >
                    "Hello"
                </text>
                <view
                    aria:label="DarkSchemeChild"
                    style="width: 80px; height: 20px; color-scheme: dark; background-color: Canvas; color: CanvasText"
                />
                <view
                    aria:label="LightSchemeChild"
                    style="width: 80px; height: 20px; color-scheme: light; background-color: Canvas; color: CanvasText"
                />
                <text-input
                    aria:label="SelFromFont"
                    class="sel-ff"
                    value="AAAA"
                    style="width: 160px; height: 48px; flex-grow: 0; font-family: Tuffy; font-size: 36px"
                />
                <text-input
                    aria:label="SelThick12"
                    class="sel-thick"
                    value="AAAA"
                    style="width: 160px; height: 48px; flex-grow: 0; font-family: Tuffy; font-size: 36px"
                />
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.set_appearance(Appearance::Dark).expect("dark app");
    rt.mount(|| view! { <MatrixScene /> }).expect("mount");
    let snap0 = rt.presentation().expect("snap0");
    let sel_ff_id = snap0.find_label("SelFromFont").unwrap().id();
    let sel_12_id = snap0.find_label("SelThick12").unwrap().id();
    rt.select_all_node(sel_ff_id).expect("sel ff");
    rt.select_all_node(sel_12_id).expect("sel 12");
    let dark_snap = rt.presentation().expect("dark snap");
    rt.set_appearance(Appearance::Light).expect("light app");
    let light_snap = rt.presentation().expect("light snap");

    let root_id = dark_snap.find_label("RootBorder").unwrap().id();
    let dark_child_id = dark_snap.find_label("DarkSchemeChild").unwrap().id();
    let light_child_id = dark_snap.find_label("LightSchemeChild").unwrap().id();
    let mut cache = tuffy_cache();

    // 1. `Appearance::Dark` + High Contrast Dark (`window_text = yellow`):
    //    `border`, `outline`, `box-shadow` ALL use yellow (NOT white!).
    let hc_dark = Theme::high_contrast(zenui_render::HighContrastColors {
        window: [0, 0, 0, 255],
        window_text: [255, 255, 0, 255],
        button_face: [0, 0, 0, 255],
        button_highlight: [255, 255, 255, 255],
        button_shadow: [128, 128, 128, 255],
        gray_text: [63, 242, 63, 255],
        highlight: [26, 235, 255, 255],
        highlight_text: [0, 0, 0, 255],
        window_frame: [255, 255, 255, 255],
    });
    let sc_hc_dark = Scene::build_cached(
        &dark_snap,
        vp(400.0, 320.0),
        &SceneEnv::default().with_theme(hc_dark),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("hc dark scene");
    let hc_yellow = zenui::style::Color::Literal([255, 255, 0, 255]);
    assert_eq!(
        sc_hc_dark
            .node(root_id)
            .unwrap()
            .resolved_style()
            .border_color(),
        Some(hc_yellow)
    );
    assert_eq!(
        sc_hc_dark
            .node(root_id)
            .unwrap()
            .resolved_style()
            .outline_color(),
        Some(hc_yellow)
    );
    assert_eq!(
        sc_hc_dark
            .node(root_id)
            .unwrap()
            .resolved_style()
            .shadow()
            .unwrap()
            .color(),
        [255, 255, 0, 255]
    );

    // 2. `Appearance::Dark` + High Contrast White (`window_text = black`):
    //    ALL `currentColor` consumers stay black (NOT white-on-white!).
    let hc_white = Theme::high_contrast(zenui_render::HighContrastColors {
        window: [255, 255, 255, 255],
        window_text: [0, 0, 0, 255],
        button_face: [255, 255, 255, 255],
        button_highlight: [0, 0, 0, 255],
        button_shadow: [128, 128, 128, 255],
        gray_text: [96, 96, 96, 255],
        highlight: [55, 0, 110, 255],
        highlight_text: [255, 255, 255, 255],
        window_frame: [0, 0, 0, 255],
    });
    let sc_hc_white = Scene::build_cached(
        &dark_snap,
        vp(400.0, 320.0),
        &SceneEnv::default().with_theme(hc_white),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("hc white scene");
    assert_eq!(
        sc_hc_white
            .node(root_id)
            .unwrap()
            .resolved_style()
            .border_color(),
        Some(zenui::style::Color::Literal([0, 0, 0, 255]))
    );

    // 3. `Appearance::Dark` + `Theme::empty()` custom theme (`ThemeMode::Custom`, `Foreground = [10, 200, 30, 255]`):
    let seed_light = Theme::light();
    let mut custom_empty = Theme::empty();
    for descriptor in TOKENS {
        custom_empty
            .set(
                descriptor.id(),
                seed_light.get(descriptor.id()).expect("light token"),
            )
            .expect("seed base token");
    }
    custom_empty
        .set(
            TokenId::Color(ColorToken::Foreground),
            TokenValue::Color([10, 200, 30, 255]),
        )
        .expect("set fg");
    assert_eq!(custom_empty.mode(), ThemeMode::Custom);
    let sc_empty = Scene::build_cached(
        &dark_snap,
        vp(400.0, 320.0),
        &SceneEnv::default().with_theme(custom_empty),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("empty custom scene");
    assert_eq!(
        sc_empty
            .node(root_id)
            .unwrap()
            .resolved_style()
            .border_color(),
        Some(zenui::style::Color::Literal([10, 200, 30, 255]))
    );

    // 4. Custom light theme (`Foreground = [30, 40, 50, 255]`) + child `color-scheme: dark`:
    //    root uses `[30,40,50,255]`, child switches to dark `Canvas` (`[18,18,18,255]`) & `CanvasText` (white).
    let mut custom_light = Theme::light();
    custom_light
        .set(
            TokenId::Color(ColorToken::Foreground),
            TokenValue::Color([30, 40, 50, 255]),
        )
        .expect("set light fg");
    let sc_cl = Scene::build_cached(
        &light_snap,
        vp(400.0, 320.0),
        &SceneEnv::default().with_theme(custom_light),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("custom light scene");
    assert_eq!(
        sc_cl.node(root_id).unwrap().resolved_style().border_color(),
        Some(zenui::style::Color::Literal([30, 40, 50, 255]))
    );
    assert_eq!(
        sc_cl
            .node(dark_child_id)
            .unwrap()
            .resolved_style()
            .background(),
        Some(zenui::style::Color::Literal([18, 18, 18, 255]))
    );
    assert_eq!(
        sc_cl
            .node(dark_child_id)
            .unwrap()
            .resolved_style()
            .text_color(),
        Some(zenui::style::Color::Literal([255, 255, 255, 255]))
    );

    // 5. `Theme::dark()` + child `color-scheme: light`: child switches back to light `Canvas` & `CanvasText`.
    let sc_dk = Scene::build_cached(
        &dark_snap,
        vp(400.0, 320.0),
        &SceneEnv::default().with_theme(Theme::dark()),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("dark theme scene");
    assert_eq!(
        sc_dk
            .node(light_child_id)
            .unwrap()
            .resolved_style()
            .background(),
        Some(zenui::style::Color::Literal([255, 255, 255, 255]))
    );
    assert_eq!(
        sc_dk
            .node(light_child_id)
            .unwrap()
            .resolved_style()
            .text_color(),
        Some(zenui::style::Color::Literal([0, 0, 0, 255]))
    );

    // 6. Non-vacuous `::selection { text-decoration-thickness: from-font }` vs `12px` `paint_bounds` delta:
    let ff_node = sc_dk.node(sel_ff_id).unwrap();
    let t12_node = sc_dk.node(sel_12_id).unwrap();
    let ff_ul = ff_node.text()[0].underline_thickness();
    let ff_delta = ff_node.paint_bounds().bottom() - ff_node.text()[0].baseline();
    let t12_delta = t12_node.paint_bounds().bottom() - t12_node.text()[0].baseline();
    assert!(
        (ff_delta - (80.0 + ff_ul + 1.0)).abs() < 0.05
            && ((t12_delta - ff_delta) - (12.0 - ff_ul)).abs() < 0.05,
        "selection from-font vs 12px paint_bounds overhang must differ by 12 - {ff_ul}, got ff={ff_delta} t12={t12_delta}"
    );
}

#[test]
fn legacy_class_list_projection_for_pseudo_elements_and_child_inherit() {
    use zenui::style::theme::Theme;
    use zenui::style::token::ColorToken;
    use zenui::style::{TextAlign, TextDecoration, parse_class_literal};
    use zenui::view::ClassList;

    fn legacy_cls(s: &'static str) -> ClassList {
        ClassList::from_vec(parse_class_literal(s).expect(s))
    }

    #[component]
    fn LegacyProjectionScene() -> MountResult<MountPlan> {
        css! {
            text::before {
                content: "P";
                text-decoration-line: inherit;
                background-color: inherit;
                border-top-color: inherit;
            }
        }
        let host_cls =
            legacy_cls("underline font-bold bg-danger border-2 border-accent rounded-lg");
        let inline_override_cls = legacy_cls("underline");
        let isolate_parent_cls = legacy_cls("font-bold text-center bg-danger");
        view! {
            <view style="display: flex; flex-direction: column; width: 320px; gap: 8px">
                <text aria:label="LegacyPseudoHost" class={host_cls}>"Host"</text>
                <text
                    aria:label="InlineOverrideHost"
                    class={inline_override_cls}
                    style="text-decoration-line: none"
                >"NoUl"</text>
                <view aria:label="IsolateParent" class={isolate_parent_cls}>
                    <text aria:label="PlainChild">"Child"</text>
                    <view aria:label="ExplicitInheritChild" style="background-color: inherit; width: 20px; height: 20px" />
                </view>
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <LegacyProjectionScene /> })
        .expect("mount legacy projection");
    let snap = rt.presentation().expect("snap");
    let mut cache = SceneCache::new();
    let sc = Scene::build_cached(
        &snap,
        vp(400.0, 320.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");

    let light = Theme::light();
    let danger_rgba = light.color(ColorToken::Destructive).expect("danger");
    let accent_rgba = light.color(ColorToken::Primary).expect("accent");

    // 1. 宿主仅由旧 `ClassList` 声明 `underline font-bold bg-danger border-2 border-accent`：
    //    `::before` 既能通过 `inherit` 继承非继承属性，又能隐式继承 `font-bold`。
    let host_id = snap.find_label("LegacyPseudoHost").unwrap().id();
    let before = sc
        .pseudo_element(host_id, PseudoSlot::Before)
        .expect("LegacyPseudoHost ::before");
    assert_eq!(
        before.resolved_style().text_decoration(),
        TextDecoration::Underline
    );
    assert_eq!(before.resolved_style().font_weight(), 700);
    assert_eq!(
        before.resolved_style().background(),
        Some(zenui::style::Color::Literal(danger_rgba))
    );
    assert_eq!(
        before.resolved_style().border_color(),
        Some(zenui::style::Color::Literal(accent_rgba))
    );

    // 2. ADR-0074 优先级：内联 `text-decoration-line: none` 击败旧 `underline`，`::before` 继承 `None`。
    let ov_id = snap.find_label("InlineOverrideHost").unwrap().id();
    let ov_before = sc
        .pseudo_element(ov_id, PseudoSlot::Before)
        .expect("InlineOverrideHost ::before");
    assert_eq!(
        ov_before.resolved_style().text_decoration(),
        TextDecoration::None
    );

    // 3. S01 旧类非继承隔离：普通子元素 `<text>` 不隐式继承父级旧 `font-bold`/`text-center`，
    //    而显式声明 `background-color: inherit` 的子元素正确读取父级 `bg-danger`。
    let plain_id = snap.find_label("PlainChild").unwrap().id();
    let plain_st = sc.node(plain_id).unwrap().resolved_style();
    assert_ne!(
        plain_st.font_weight(),
        700,
        "plain child must not implicitly inherit legacy ClassList font-bold"
    );
    assert_ne!(
        plain_st.text_align(),
        TextAlign::Center,
        "plain child must not implicitly inherit legacy ClassList text-center"
    );
    let exp_id = snap.find_label("ExplicitInheritChild").unwrap().id();
    assert_eq!(
        sc.node(exp_id).unwrap().resolved_style().background(),
        Some(zenui::style::Color::Literal(danger_rgba)),
        "explicit background-color: inherit must read parent legacy ClassList bg-danger"
    );
}
