//! S05 场景级集成测试：`filter` 与 `mix-blend-mode` 的层叠上下文、`position: fixed`/`absolute`
//! 包含块、命中测试与 UIA 边界不变性，以及 `PaintCache` 四向滤镜外扩与混合变更 damage 闭合性。

use zenui::prelude::*;
use zenui::presentation::NodeId;
use zenui_render::{
    Damage, FontAsset, InteractionPaths, PaintCache, Point, Rect, Scene, SceneCache, SceneEnv,
    TextAssets, Viewport,
};

const TUFFY: &[u8] = zenui_test_support::TUFFY;

fn vp(w: f32, h: f32) -> Viewport {
    Viewport::new(w, h, 1.0).expect("viewport")
}

fn tuffy_cache() -> SceneCache {
    let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY));
    SceneCache::with_text_assets(assets).expect("tuffy cache")
}

fn paint_order(scene: &Scene, ids: &[NodeId]) -> Vec<NodeId> {
    scene
        .elements()
        .iter()
        .map(|el| el.id())
        .filter(|id| ids.contains(id))
        .collect()
}

fn damage_covers(damage: &Damage, expected: Rect) -> bool {
    if damage.is_empty() {
        return false;
    }
    if damage.is_full() {
        return true;
    }
    let rects = damage.rects();
    let pts = [
        (expected.x + 0.5, expected.y + 0.5),
        (expected.right() - 0.5, expected.y + 0.5),
        (expected.x + 0.5, expected.bottom() - 0.5),
        (expected.right() - 0.5, expected.bottom() - 0.5),
        (
            expected.x + expected.width * 0.5,
            expected.y + expected.height * 0.5,
        ),
    ];
    pts.iter().all(|&(px, py)| {
        rects
            .iter()
            .any(|r| px >= r.x && px <= r.right() && py >= r.y && py <= r.bottom())
    })
}

#[test]
fn s05_filter_and_mix_blend_stacking_context_and_fixed_cb_contracts() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view style="position: relative; width: 400px; height: 300px">
                // 1. 恒等滤镜 `filter: blur(0px)` 仍须同时建立层叠上下文与 `position: fixed`/`absolute` 包含块。
                <view aria:label="IdentityFilterSc" style="position: absolute; left: 50px; top: 40px; width: 100px; height: 100px; filter: blur(0px)">
                    <view aria:label="IdentityFilterNeg" style="position: relative; z-index: -1; width: 30px; height: 30px" />
                    <view aria:label="IdentityFilterFixed" style="position: fixed; left: 10px; top: 12px; width: 20px; height: 20px" />
                </view>
                // 2. 活跃滤镜 `filter: brightness(1.5)` 建立 `position: fixed` 包含块。
                <view aria:label="ActiveFilterSc" style="position: absolute; left: 200px; top: 60px; width: 100px; height: 100px; filter: brightness(1.5)">
                    <view aria:label="ActiveFilterFixed" style="position: fixed; left: 8px; top: 6px; width: 20px; height: 20px" />
                </view>
                // 3. `mix-blend-mode: multiply` 建立层叠上下文，但绝不建立 `position: fixed` 包含块。
                <view aria:label="BlendSc" style="position: absolute; left: 120px; top: 180px; width: 100px; height: 80px; mix-blend-mode: multiply">
                    <view aria:label="BlendNeg" style="position: relative; z-index: -1; width: 30px; height: 30px" />
                    <view aria:label="BlendFixed" style="position: fixed; left: 5px; top: 7px; width: 20px; height: 20px" />
                </view>
            </view>
        }
    })
    .expect("mount");

    let snap = rt.presentation().expect("snap");
    let scene = Scene::build(&snap, vp(400.0, 300.0)).expect("scene");
    let id = |label: &str| snap.find_label(label).expect(label).id();
    let el = |label: &str| {
        let nid = id(label);
        scene
            .elements()
            .iter()
            .find(|e| e.id() == nid)
            .unwrap_or_else(|| panic!("missing element {label}"))
    };

    assert_eq!(
        paint_order(&scene, &[id("IdentityFilterSc"), id("IdentityFilterNeg")]),
        vec![id("IdentityFilterSc"), id("IdentityFilterNeg")],
        "identity filter: blur(0px) establishes a stacking context trapping z-index: -1"
    );
    assert_eq!(
        paint_order(&scene, &[id("BlendSc"), id("BlendNeg")]),
        vec![id("BlendSc"), id("BlendNeg")],
        "mix-blend-mode: multiply establishes a stacking context trapping z-index: -1"
    );

    let id_fixed = el("IdentityFilterFixed").visual_bounds();
    assert_eq!(
        (id_fixed.x, id_fixed.y),
        (60.0, 52.0),
        "identity filter: blur(0px) must establish position: fixed containing block at (50+10, 40+12)"
    );
    let act_fixed = el("ActiveFilterFixed").visual_bounds();
    assert_eq!(
        (act_fixed.x, act_fixed.y),
        (208.0, 66.0),
        "active filter must establish position: fixed containing block at (200+8, 60+6)"
    );
    let blend_fixed = el("BlendFixed").visual_bounds();
    assert_eq!(
        (blend_fixed.x, blend_fixed.y),
        (5.0, 7.0),
        "mix-blend-mode must NOT establish position: fixed containing block (stays at viewport ICB)"
    );
}

#[test]
fn s05_filter_outset_does_not_alter_layout_hit_test_or_uia_bounds() {
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view aria:label="Root" style="position: relative; width: 300px; height: 200px">
                <view
                    aria:label="Shadowed"
                    style="position: absolute; left: 50px; top: 50px; width: 40px; height: 40px; background: rgb(255, 0, 0); filter: drop-shadow(40px 20px 10px rgb(0, 0, 0))"
                />
            </view>
        }
    })
    .expect("mount");

    let snap = rt.presentation().expect("snap");
    let scene = Scene::build(&snap, vp(300.0, 200.0)).expect("scene");
    let shadowed_id = snap.find_label("Shadowed").expect("Shadowed").id();
    let shadowed = scene
        .elements()
        .iter()
        .find(|e| e.id() == shadowed_id)
        .expect("scene element");

    assert_eq!(shadowed.rect(), Rect::new(50.0, 50.0, 40.0, 40.0));
    assert_eq!(shadowed.uia_bounds(), Rect::new(50.0, 50.0, 40.0, 40.0));

    assert_eq!(
        scene.hit_test(Point::new(70.0, 70.0)),
        Some(shadowed_id),
        "box interior hits normally"
    );
    assert_ne!(
        scene.hit_test(Point::new(110.0, 80.0)),
        Some(shadowed_id),
        "filter drop-shadow outset must not expand hit-test bounds"
    );
}

#[test]
fn s05_paint_cache_damage_covers_filter_outsets_rotated_shadows_and_dynamic_fixed_cb() {
    #[component]
    fn S05DamageApp() -> MountResult<MountPlan> {
        css! {
            .f-none { filter: none; }
            .f-shadow { filter: drop-shadow(30px 15px 4px rgb(0, 0, 0)); }
            .f-rot-shadow { transform: rotate(90deg); filter: drop-shadow(30px 0px 0px rgb(0, 0, 0)); }
            .f-blend { mix-blend-mode: difference; }
            .f-bg-blend {
                background-color: rgb(255, 0, 0);
                background-image: linear-gradient(rgb(0, 255, 0), rgb(0, 255, 0));
                background-blend-mode: screen;
            }
            .off-none { filter: none; }
            .off-shadow { filter: drop-shadow(70px 0px 0px rgb(255, 0, 0)); }
        }
        let mode = signal(0_u8);
        let box_cls = memo(move || match mode.get() {
            0 => "f-none".to_owned(),
            1 => "f-shadow".to_owned(),
            2 => "f-rot-shadow".to_owned(),
            3 => "f-blend".to_owned(),
            _ => "f-bg-blend".to_owned(),
        });
        let off_cls = memo(move || {
            if mode.get() == 1 {
                "off-shadow".to_owned()
            } else {
                "off-none".to_owned()
            }
        });
        view! {
            <view style="position: relative; width: 300px; height: 220px">
                <button
                    aria:label="Step"
                    style="position: absolute; left: 240px; top: 190px; width: 40px; height: 24px"
                    on:click={move || mode.set(mode.get() + 1)}
                >"S"</button>
                <view
                    aria:label="Box"
                    class={box_cls}
                    style="position: absolute; left: 50px; top: 50px; width: 40px; height: 40px; background: rgb(255, 0, 0)"
                >
                    <view aria:label="FixedChild" style="position: fixed; left: 10px; top: 10px; width: 10px; height: 10px" />
                </view>
                <view
                    aria:label="Offscreen"
                    class={off_cls}
                    style="position: absolute; left: -40px; top: 140px; width: 30px; height: 30px; background: rgb(0, 0, 255)"
                />
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <S05DamageApp /> }).expect("mount");
    let step_id = rt.presentation().unwrap().find_label("Step").unwrap().id();
    let fixed_id = rt
        .presentation()
        .unwrap()
        .find_label("FixedChild")
        .unwrap()
        .id();

    let mut cache = tuffy_cache();
    let mut paint = PaintCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    let build = |rt: &mut Runtime, cache: &mut SceneCache| {
        let update = rt.presentation_update().expect("presentation_update");
        Scene::build_cached_with_delta(
            update.snapshot(),
            update.delta(),
            vp(300.0, 220.0),
            &env,
            &paths,
            cache,
        )
        .expect("scene")
    };

    // Frame 0: filter: none -> FixedChild 落在视口 (10, 10)。
    let sc0 = build(&mut rt, &mut cache);
    paint.prepare(&sc0);
    paint.commit();
    let fixed0 = sc0.node(fixed_id).expect("FixedChild").visual_bounds();
    assert_eq!((fixed0.x, fixed0.y), (10.0, 10.0));

    // Frame 0 -> 1: 开启 `drop-shadow(30px 15px 4px)` 与离屏元素投射阴影，
    // damage 必须同时覆盖主盒阴影 (80..120, 65..105) 与离屏投射阴影 (1..59, 140..170)，且 FixedChild 切入 Box 包含块 (60, 60)！
    rt.click_node(step_id).expect("step 1");
    let sc1 = build(&mut rt, &mut cache);
    let st1 = paint.prepare(&sc1);
    assert!(
        damage_covers(st1.damage(), Rect::new(80.0, 65.0, 40.0, 40.0)),
        "damage must cover newly added drop-shadow outset, got {:?}",
        st1.damage()
    );
    assert!(
        damage_covers(st1.damage(), Rect::new(1.0, 140.0, 58.0, 30.0)),
        "damage must cover offscreen element's drop-shadow entering viewport, got {:?}",
        st1.damage()
    );
    paint.commit();
    let fixed1 = sc1.node(fixed_id).expect("FixedChild").visual_bounds();
    assert_eq!(
        (fixed1.x, fixed1.y),
        (60.0, 60.0),
        "dynamically adding filter must invalidate layout and anchor fixed child to filtered ancestor"
    );

    // Frame 1 -> 2: 旋转 90° + `drop-shadow(30px 0 0)` 向下投射阴影 (50..90, 90..120)。
    rt.click_node(step_id).expect("step 2");
    let sc2 = build(&mut rt, &mut cache);
    let st2 = paint.prepare(&sc2);
    assert!(
        damage_covers(st2.damage(), Rect::new(50.0, 90.0, 40.0, 30.0)),
        "damage must cover rotated downward drop-shadow region, got {:?}",
        st2.damage()
    );
    paint.commit();

    // Frame 2 -> 3: 切到 `mix-blend-mode: difference`（去掉 filter 与 transform），FixedChild 回到视口 (10, 10) 且旧阴影区全部标脏。
    rt.click_node(step_id).expect("step 3");
    let sc3 = build(&mut rt, &mut cache);
    let st3 = paint.prepare(&sc3);
    assert!(
        damage_covers(st3.damage(), Rect::new(50.0, 50.0, 40.0, 70.0)),
        "removing rotated filter must mark old shadow bounds dirty, got {:?}",
        st3.damage()
    );
    paint.commit();
    let fixed3 = sc3.node(fixed_id).expect("FixedChild").visual_bounds();
    assert_eq!(
        (fixed3.x, fixed3.y),
        (10.0, 10.0),
        "removing filter must release fixed containing block back to viewport ICB"
    );

    // Frame 3 -> 4: 切到 `background-blend-mode: screen`，元素区域标脏。
    rt.click_node(step_id).expect("step 4");
    let sc4 = build(&mut rt, &mut cache);
    let st4 = paint.prepare(&sc4);
    assert!(
        damage_covers(st4.damage(), Rect::new(50.0, 50.0, 40.0, 40.0)),
        "changing mix-blend-mode / background-blend-mode must produce damage, got {:?}",
        st4.damage()
    );
    paint.commit();
}

#[test]
fn s05_paint_cache_damage_covers_overflow_clipped_nested_filters_and_caret_blink() {
    #[component]
    fn S05ClippedNestedCaretApp() -> MountResult<MountPlan> {
        css! {
            .bg-a { background: rgb(255, 0, 0); }
            .bg-b { background: rgb(0, 0, 255); }
        }
        let toggled = signal(false);
        let cls = memo(move || {
            if toggled.get() {
                "bg-b".to_owned()
            } else {
                "bg-a".to_owned()
            }
        });
        view! {
            <view style="position: relative; width: 300px; height: 220px">
                <button
                    aria:label="Toggle"
                    style="position: absolute; left: 240px; top: 185px; width: 40px; height: 24px"
                    on:click={move || toggled.set(!toggled.get())}
                >"T"</button>
                // 1. 位于祖先 `overflow: hidden` 外的滤镜子元素，借 `+40px` drop-shadow 投射进 `(60..80, 20..40)`。
                <view style="position: absolute; left: 50px; top: 10px; width: 100px; height: 60px; overflow: hidden">
                    <view
                        class={cls}
                        style="position: absolute; left: -30px; top: 10px; width: 20px; height: 20px; filter: drop-shadow(40px 0px 0px rgb(0, 255, 0))"
                    />
                </view>
                // 2. 位于视口外（`left: -35px`）的内层滤镜子元素，经外层 `+40px` drop-shadow 投射进 `(0..21, 84..116)`。
                <view style="position: absolute; left: 0px; top: 80px; width: 200px; height: 60px; filter: drop-shadow(40px 0px 0px rgb(0, 255, 0))">
                    <view
                        class={cls}
                        style="position: absolute; left: -35px; top: 10px; width: 10px; height: 20px; filter: blur(2px)"
                    />
                </view>
                // 3. 聚焦态滤镜 `<text-input>`，光标闪烁时须同时标脏光标本体与 `+40px` 阴影区。
                <text-input
                    aria:label="FilteredInput"
                    value="A"
                    style="position: absolute; left: 30px; top: 150px; width: 120px; height: 28px; padding: 4px; filter: drop-shadow(40px 0px 0px rgb(255, 0, 0))"
                />
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <S05ClippedNestedCaretApp /> })
        .expect("mount");
    let snap0 = rt.presentation().expect("snap0");
    let toggle_id = snap0.find_label("Toggle").expect("Toggle").id();
    let input_id = snap0
        .find_label("FilteredInput")
        .expect("FilteredInput")
        .id();
    rt.focus("FilteredInput").expect("focus input");

    let mut cache = tuffy_cache();
    let mut paint = PaintCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    let build = |rt: &mut Runtime, cache: &mut SceneCache| {
        let update = rt.presentation_update().expect("presentation_update");
        Scene::build_cached_with_delta(
            update.snapshot(),
            update.delta(),
            vp(300.0, 220.0),
            &env,
            &paths,
            cache,
        )
        .expect("scene")
    };

    let sc0 = build(&mut rt, &mut cache);
    paint.prepare(&sc0);
    paint.commit();

    // 变更 1：切换离屏与祖先 overflow 外滤镜子元素样式 -> 两处阴影投射区均须产生非空 damage。
    rt.click_node(toggle_id).expect("toggle");
    let sc1 = build(&mut rt, &mut cache);
    let st1 = paint.prepare(&sc1);
    assert!(
        damage_covers(st1.damage(), Rect::new(62.0, 22.0, 16.0, 16.0)),
        "damage must cover shadow cast into ancestor overflow: hidden clip, got {:?}",
        st1.damage()
    );
    assert!(
        damage_covers(st1.damage(), Rect::new(2.0, 88.0, 16.0, 24.0)),
        "damage must cover nested offscreen child filter shadow entering viewport, got {:?}",
        st1.damage()
    );
    paint.commit();

    // 变更 2：仅闪烁聚焦态滤镜 `<text-input>` 光标（无 DOM/样式变更）-> damage 须同时覆盖光标与其 +40px 阴影。
    rt.focus("FilteredInput").expect("refocus input");
    let mut sc2 = build(&mut rt, &mut cache);
    sc2.set_caret_visible(true);
    paint.prepare(&sc2);
    paint.commit();

    let caret_box = sc2
        .decorations()
        .iter()
        .find(|d| d.node() == input_id && d.kind() == zenui_render::DecorationKind::Caret)
        .expect("focused input must emit caret decoration")
        .rect();
    let mut sc3 = build(&mut rt, &mut cache);
    sc3.set_caret_visible(false);
    let st_blink = paint.prepare(&sc3);
    assert!(
        !st_blink.full_rebuild(),
        "caret blink must use incremental damage, not full rebuild"
    );
    let shadow_caret = Rect::new(
        caret_box.x + 40.0,
        caret_box.y,
        caret_box.width.max(1.0),
        caret_box.height.max(1.0),
    );
    assert!(
        damage_covers(st_blink.damage(), shadow_caret),
        "caret blink damage must cover filtered +40px drop-shadow {:?}, got {:?}",
        shadow_caret,
        st_blink.damage()
    );
}
