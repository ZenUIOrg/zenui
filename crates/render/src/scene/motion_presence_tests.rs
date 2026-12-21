#![allow(unused_braces)]

use super::super::{DisplayPayload, SceneCache};
use super::*;
use zenui::prelude::*;
use zenui_style::Color;

#[test]
fn detached_ghost_inherits_parent_color_font_and_starting_style_clears_paint_visuals() {
    #[component]
    fn GhostInheritAndResetApp() -> MountResult<MountPlan> {
        let open = signal(true);
        css! {
            .parent-theme {
                color: rgb(12, 180, 90);
                font-size: 20px;
            }
            .outer-exit {
                width: 120px;
                height: 60px;
                opacity: 1;
                box-shadow: 0px 8px 16px rgb(0, 0, 0);
                filter: blur(4px);
                transition: opacity 200ms linear, box-shadow 200ms linear, filter 200ms linear;
                @starting-style {
                    box-shadow: none;
                    filter: none;
                }
            }
            .outer-exit[data-ending-style] {
                opacity: 0;
            }
            .inner-exit {
                width: 60px;
                height: 30px;
                opacity: 1;
                transition: opacity 150ms linear;
            }
            .inner-exit[data-ending-style] {
                opacity: 0;
            }
        }
        view! {
            <view style="width: 300px; height: 200px" class="parent-theme">
                <button aria:label="Close" on:click={move || open.set(false)}>"C"</button>
                <Show when={move || open.get()}>
                    <view aria:label="Outer" class="outer-exit">
                        <view aria:label="Inner" class="inner-exit">
                            <text>"GhostText"</text>
                        </view>
                    </view>
                </Show>
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <GhostInheritAndResetApp /> })
        .expect("mount");
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let vp = Viewport::new(300.0, 200.0, 1.0).expect("vp");

    let snap0 = runtime.presentation().expect("snap0");
    let outer_id = snap0.find_label("Outer").unwrap().id();
    let inner_id = snap0.find_label("Inner").unwrap().id();

    // 1. 首帧 `@starting-style` 必须清空目标态 `PaintVisuals` 的 `box_shadows` 与 `filter_ops`。
    let s0 = Scene::build_cached(&snap0, vp, &env, &paths, &mut cache).expect("s0");
    let outer_paint = s0
        .display_list()
        .items
        .iter()
        .find_map(|item| match &item.payload {
            DisplayPayload::Element { element, .. } if element.id == outer_id => Some(element),
            _ => None,
        })
        .expect("outer paint element");
    assert!(
        outer_paint
            .paint_visuals
            .as_deref()
            .and_then(|v| v.box_shadows.as_deref())
            .is_none_or(<[_]>::is_empty),
        "starting-style box-shadow: none must clear PaintVisuals::box_shadows at t=0"
    );
    assert!(
        outer_paint
            .paint_visuals
            .as_deref()
            .and_then(|v| v.filter_ops.as_deref())
            .is_none_or(<[_]>::is_empty),
        "starting-style filter: none must clear PaintVisuals::filter_ops at t=0"
    );

    // 2. 卸载合并幽灵必须保留卸载前父级 `color` 与 `font-size`，且 `Inner` 在展示列表中仅出现一次（无重复幽灵）。
    cache.advance(std::time::Duration::from_millis(220));
    let _ = Scene::build_cached(&snap0, vp, &env, &paths, &mut cache).expect("settled");
    runtime.click_label("Close").expect("close");
    let snap1 = runtime.presentation().expect("snap1");
    let s1 = Scene::build_cached(&snap1, vp, &env, &paths, &mut cache).expect("exit0");
    let inner_ghosts: Vec<_> = s1
        .display_list()
        .items
        .iter()
        .filter_map(|item| match &item.payload {
            DisplayPayload::Element { element, .. } if element.id == inner_id => Some(element),
            _ => None,
        })
        .collect();
    assert_eq!(
        inner_ghosts.len(),
        1,
        "merged nested exiting ghost must emit inner element exactly once"
    );
    assert_eq!(
        inner_ghosts[0].resolved.text_color(),
        Some(Color::Literal([12, 180, 90, 255])),
        "detached exiting ghost must inherit parent text color"
    );
    assert!(
        (inner_ghosts[0].resolved.text_style().size - 20.0).abs() < 0.1,
        "detached exiting ghost must inherit parent font-size"
    );
}

#[test]
fn current_color_transitions_partial_borders_pseudo_inherit_and_detached_nth_child() {
    use std::time::Duration;
    use zenui_style::cascade::BorderStyleVal;

    use super::super::paint_visuals::{DynamicColorOverride, IconPaint};

    #[component]
    fn PaintAndGhostApp() -> MountResult<MountPlan> {
        let active = signal(false);
        let show_mid = signal(true);
        css! {
            @keyframes deco-kf {
                from { text-decoration-color: rgb(255, 0, 0); }
                to { text-decoration-color: rgb(0, 255, 0); }
            }
            .cc-link {
                color: rgb(0, 0, 255);
                text-decoration-line: underline;
                text-decoration-color: currentColor;
                caret-color: currentColor;
                accent-color: currentColor;
                fill: currentColor;
                stroke: color-mix(in srgb, currentColor 50%, rgb(255, 255, 255));
                transition: text-decoration-color 200ms linear 50ms,
                            caret-color 200ms linear 50ms,
                            accent-color 200ms linear 50ms,
                            fill 200ms linear 50ms,
                            stroke 200ms linear 50ms;
                @starting-style {
                    text-decoration-color: rgb(255, 0, 0);
                    caret-color: rgb(255, 0, 0);
                    accent-color: rgb(255, 0, 0);
                    fill: rgb(255, 0, 0);
                    stroke: rgb(255, 0, 0);
                }
            }
            .kf-deco {
                color: rgb(0, 0, 255);
                text-decoration-line: underline;
                animation: deco-kf 200ms linear;
            }
            .grad-cc {
                width: 60px;
                height: 30px;
                color: rgb(255, 0, 0);
                background-image: linear-gradient(currentColor, rgb(255, 255, 255));
                transition: color 200ms linear;
            }
            .grad-cc[data-active="true"] {
                color: rgb(0, 0, 255);
            }
            .partial-style {
                width: 60px;
                height: 30px;
                border-width: 2px;
                border-style: dashed;
                border-top-style: solid;
                transition: border-top-style 200ms linear allow-discrete;
            }
            .partial-style[data-active="true"] {
                border-top-style: dotted;
            }
            .btn-all-color {
                border-width: 2px;
                border-color: rgb(0, 255, 0);
                border-top-color: rgb(255, 0, 0);
                transition: border-top-color 200ms linear;
            }
            .btn-all-color[data-active="true"] {
                border-top-color: rgb(0, 0, 255);
            }
            .btn-top-only {
                border-top-color: rgb(255, 0, 0);
                transition: border-top-color 200ms linear;
            }
            .btn-top-only[data-active="true"] {
                border-top-color: rgb(0, 0, 255);
            }
            .inherit-input {
                width: 140px;
                height: 32px;
                color: rgb(255, 0, 0);
                font-size: 16px;
                transition: color 200ms linear, font-size 200ms linear;
            }
            .inherit-input[data-active="true"] {
                color: rgb(0, 0, 255);
                font-size: 32px;
            }
            .inherit-input::placeholder {
                color: inherit;
                opacity: 0.8;
            }
            .inherit-input::selection {
                color: inherit;
                background-color: rgb(17, 34, 51);
            }
            .ph-italic-input {
                width: 140px;
                height: 36px;
                font-size: 16px;
                transition: font-size 200ms linear;
            }
            .ph-italic-input[data-active="true"] {
                font-size: 32px;
            }
            .ph-italic-input::placeholder {
                font-style: italic;
                font-weight: 700;
            }
            .sel-bg-inherit {
                width: 140px;
                height: 32px;
                background-color: rgb(255, 0, 0);
            }
            .sel-bg-inherit::selection {
                background-color: inherit;
            }
            .ghost-row {
                width: 60px;
                height: 20px;
                opacity: 1;
                background-color: rgb(100, 100, 100);
                transition: opacity 200ms linear;
            }
            .ghost-row:first-child { background-color: rgb(255, 0, 0); }
            .ghost-row:last-child { background-color: rgb(0, 255, 0); }
            .ghost-row:only-child { opacity: 0.1; }
            .ghost-row:nth-child(2n) { background-color: rgb(0, 0, 255); }
            .ghost-row[data-ending-style] { opacity: 0; }
        }
        view! {
            <view style="width: 400px; height: 400px">
                <button aria:label="Act" on:click={move || active.set(true)}>"A"</button>
                <button aria:label="DropMid" on:click={move || show_mid.set(false)}>"D"</button>
                <view aria:label="CcLink" class="cc-link" />
                <view aria:label="KfDeco" class="kf-deco" />
                <view aria:label="GradCc" class="grad-cc" data:active={move || active.get().to_string()} />
                <view aria:label="PartialStyle" class="partial-style" data:active={move || active.get().to_string()} />
                <button aria:label="BtnAll" class="btn-all-color" data:active={move || active.get().to_string()}>"B1"</button>
                <button aria:label="BtnTop" class="btn-top-only" data:active={move || active.get().to_string()}>"B2"</button>
                <text-input aria:label="InheritInput" class="inherit-input" data:active={move || active.get().to_string()} placeholder="ph" value="" />
                <text-input aria:label="PhItalicInput" class="ph-italic-input" data:active={move || active.get().to_string()} placeholder="ph" value="" />
                <text-input aria:label="SelBgInherit" class="sel-bg-inherit" value="hello" />
                <view>
                    <view aria:label="Item1" class="ghost-row" />
                    <Show when={move || show_mid.get()}>
                        <view aria:label="Item2" class="ghost-row" />
                    </Show>
                    <view aria:label="Item3" class="ghost-row" />
                </view>
            </view>
        }
    }

    fn find_paint(scene: &Scene, id: NodeId) -> &super::super::PaintElement {
        scene
            .display_list()
            .items
            .iter()
            .find_map(|item| match &item.payload {
                DisplayPayload::Element { element, .. } if element.id == id => {
                    Some(element.as_ref())
                }
                _ => None,
            })
            .expect("paint element")
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <PaintAndGhostApp /> })
        .expect("mount");
    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let vp = Viewport::new(400.0, 400.0, 1.0).expect("vp");

    let snap0 = runtime.presentation().expect("snap0");
    let cc_id = snap0.find_label("CcLink").unwrap().id();
    let kf_id = snap0.find_label("KfDeco").unwrap().id();
    let grad_id = snap0.find_label("GradCc").unwrap().id();
    let pstyle_id = snap0.find_label("PartialStyle").unwrap().id();
    let btn_all_id = snap0.find_label("BtnAll").unwrap().id();
    let btn_top_id = snap0.find_label("BtnTop").unwrap().id();
    let inherit_in_id = snap0.find_label("InheritInput").unwrap().id();
    let ph_italic_id = snap0.find_label("PhItalicInput").unwrap().id();
    let sel_bg_id = snap0.find_label("SelBgInherit").unwrap().id();
    let item2_id = snap0.find_label("Item2").unwrap().id();

    // t=0ms (50ms delay 期)：`CcLink` 全部 5 项须为具体红字面色；`KfDeco` 须为具体红而非 Inherit/CurrentColor。
    let s0 = Scene::build_cached(&snap0, vp, &env, &paths, &mut cache).expect("s0");
    let cc0 = find_paint(&s0, cc_id)
        .paint_visuals
        .as_deref()
        .expect("cc0 pv");
    let red = Color::Literal([255, 0, 0, 255]);
    assert_eq!(
        cc0.text_decoration_color,
        DynamicColorOverride::Literal(red)
    );
    assert_eq!(cc0.caret_color, DynamicColorOverride::Literal(red));
    assert_eq!(cc0.accent_color, DynamicColorOverride::Literal(red));
    assert_eq!(cc0.fill, IconPaint::Color(red));
    assert_eq!(cc0.stroke, IconPaint::Color(red));
    let kf0 = find_paint(&s0, kf_id)
        .paint_visuals
        .as_deref()
        .expect("kf0 pv");
    assert_eq!(
        kf0.text_decoration_color,
        DynamicColorOverride::Literal(red)
    );

    // t=150ms（delay 后 50% 插值中点）：仍须保持具体插值字面色（非 CurrentColor / Inherit / Expr）。
    cache.advance(Duration::from_millis(150));
    let s150 = Scene::build_cached(&snap0, vp, &env, &paths, &mut cache).expect("s150");
    let cc150 = find_paint(&s150, cc_id)
        .paint_visuals
        .as_deref()
        .expect("cc150 pv");
    assert!(matches!(
        cc150.text_decoration_color,
        DynamicColorOverride::Literal(Color::Literal([r, _, b, 255])) if r > 40 && r < 220 && b > 40 && b < 220
    ));
    assert!(matches!(
        cc150.caret_color,
        DynamicColorOverride::Literal(_)
    ));
    assert!(matches!(
        cc150.accent_color,
        DynamicColorOverride::Literal(_)
    ));
    assert!(matches!(cc150.fill, IconPaint::Color(_)));
    assert!(matches!(cc150.stroke, IconPaint::Color(_)));

    // t=300ms（稳态）：恢复符号化 `CurrentColor` / `InheritText` / `Expr`。
    cache.advance(Duration::from_millis(150));
    let s300 = Scene::build_cached(&snap0, vp, &env, &paths, &mut cache).expect("s300");
    let cc300 = find_paint(&s300, cc_id)
        .paint_visuals
        .as_deref()
        .expect("cc300 pv");
    assert!(matches!(
        cc300.text_decoration_color,
        DynamicColorOverride::Inherit | DynamicColorOverride::CurrentColor
    ));
    assert_eq!(cc300.caret_color, DynamicColorOverride::CurrentColor);
    assert_eq!(cc300.accent_color, DynamicColorOverride::CurrentColor);
    assert_eq!(cc300.fill, IconPaint::InheritText);
    assert!(matches!(cc300.stroke, IconPaint::Expr(_)));

    // 触发 active 动画并在 50ms（25%，离散属性保持 `from`）与 100ms（50%）及 250ms（终态）核对真实插值与覆写。
    let grad_before = find_paint(&s300, grad_id)
        .paint_visuals
        .as_deref()
        .and_then(|v| v.bg_layers.clone())
        .expect("grad before");
    runtime.click_label("Act").expect("act");
    let snap1 = runtime.presentation().expect("snap1");
    let _ = Scene::build_cached(&snap1, vp, &env, &paths, &mut cache).expect("a0");
    cache.advance(Duration::from_millis(50));
    let s_qtr = Scene::build_cached(&snap1, vp, &env, &paths, &mut cache).expect("a50");

    // 单边 `border-top-style` 在 t=0.25（仍持 `from: solid`）时绝不得覆写其余三边的 `Dashed`。
    let ps_50 = find_paint(&s_qtr, pstyle_id)
        .paint_visuals
        .as_deref()
        .and_then(|v| v.border_styles)
        .expect("partial border_styles at 25%");
    assert_eq!(ps_50[0], BorderStyleVal::Solid);
    assert_eq!(ps_50[1], BorderStyleVal::Dashed);
    assert_eq!(ps_50[2], BorderStyleVal::Dashed);
    assert_eq!(ps_50[3], BorderStyleVal::Dashed);

    cache.advance(Duration::from_millis(50));
    let s_mid = Scene::build_cached(&snap1, vp, &env, &paths, &mut cache).expect("amid");

    // `background-image: linear-gradient(currentColor, ...)` 在 50% 时须既不同于起点红也不同于终态蓝。
    let grad_mid = find_paint(&s_mid, grad_id)
        .paint_visuals
        .as_deref()
        .and_then(|v| v.bg_layers.clone())
        .expect("grad mid");

    // `<button>` 单边 `border-top-color` 动画保留其余三边显式绿；未设三边时保持 `None`（调色板边框）。
    let btn_all_mid = find_paint(&s_mid, btn_all_id)
        .paint_visuals
        .as_deref()
        .and_then(|v| v.border_colors)
        .expect("btn all border_colors");
    let green = Some(Color::Literal([0, 255, 0, 255]));
    assert_eq!(btn_all_mid[1], green);
    assert_eq!(btn_all_mid[2], green);
    assert_eq!(btn_all_mid[3], green);
    let bt_mid = find_paint(&s_mid, btn_top_id)
        .paint_visuals
        .as_deref()
        .and_then(|v| v.border_colors)
        .expect("btn top border_colors");
    assert!(matches!(
        bt_mid[0],
        Some(Color::Literal([r, _, b, 255])) if r > 40 && r < 220 && b > 40 && b < 220
    ));
    assert_eq!(bt_mid[1], None);
    assert_eq!(bt_mid[2], None);
    assert_eq!(bt_mid[3], None);

    // `::placeholder`/`::selection` `color: inherit` 保持 `None` 随动画动态跟随；
    // 部分排版覆写（`font-style: italic; font-weight: 700`）不得冻结源控件动画中的 `font-size`。
    let inherit_pv = find_paint(&s_mid, inherit_in_id)
        .paint_visuals
        .as_deref()
        .expect("inherit pv");
    let ph = inherit_pv.placeholder_visual.as_ref().expect("ph visual");
    assert_eq!(
        ph.color, None,
        "::placeholder color: inherit must stay None"
    );
    assert_eq!(
        ph.text_style, None,
        "::placeholder without typography overrides must stay None to follow animated font-size"
    );
    let ph_italic_el = find_paint(&s_mid, ph_italic_id);
    let ph_italic_ts = super::super::pseudo::effective_input_text_style(
        true,
        ph_italic_el.resolved,
        ph_italic_el.paint_visuals.as_deref(),
    );
    assert_eq!(ph_italic_ts.weight, 700);
    assert_eq!(
        ph_italic_ts.font_style,
        zenui_style::cascade::FontStyleVal::Italic
    );
    assert!(
        (ph_italic_ts.size - 24.0).abs() < 1.5,
        "::placeholder partial font-style/weight override must inherit animated owner font-size (~24px), got {}",
        ph_italic_ts.size
    );
    let sel = inherit_pv.selection_visual.as_ref().expect("sel visual");
    assert_eq!(sel.color, None, "::selection color: inherit must stay None");
    assert_eq!(
        sel.background_color,
        Some(DynamicColorOverride::Literal(Color::Literal([
            17, 34, 51, 255
        ])))
    );
    let sel_bg = find_paint(&s_mid, sel_bg_id)
        .paint_visuals
        .as_deref()
        .and_then(|v| v.selection_visual.as_ref())
        .expect("sel bg inherit");
    assert_eq!(
        sel_bg.background_color,
        Some(DynamicColorOverride::Literal(red)),
        "::selection background-color: inherit must keep owner's red background"
    );

    // 推进至稳态并验证 `grad_mid` 确实位于起点红与终态蓝之间（排除目标态短路重言式断言）。
    cache.advance(Duration::from_millis(150));
    let s_end = Scene::build_cached(&snap1, vp, &env, &paths, &mut cache).expect("aend");
    let grad_target = find_paint(&s_end, grad_id)
        .paint_visuals
        .as_deref()
        .and_then(|v| v.bg_layers.clone())
        .expect("grad target");
    assert_ne!(grad_mid, grad_before);
    assert_ne!(
        grad_mid, grad_target,
        "midpoint currentColor gradient must differ from settled target gradient"
    );

    // 卸载列表第 2 项时，脱离幽灵保留卸载前 `:nth-child(2n)`（蓝），不误匹配 `:first-child`/`:last-child`/`:only-child`。
    runtime.click_label("DropMid").expect("drop mid");
    let snap2 = runtime.presentation().expect("snap2");
    let _ = Scene::build_cached(&snap2, vp, &env, &paths, &mut cache).expect("drop0");
    cache.advance(Duration::from_millis(50));
    let s_ghost = Scene::build_cached(&snap2, vp, &env, &paths, &mut cache).expect("drop50");
    let ghost2 = find_paint(&s_ghost, item2_id);
    assert_eq!(
        ghost2.resolved.background(),
        Some(Color::Literal([0, 0, 255, 255])),
        "exiting item #2 ghost must keep :nth-child(2n) blue and never match :first-child/:last-child"
    );
    assert!(
        ghost2.resolved.opacity() > 0.5,
        "exiting item #2 ghost must not jump to :only-child opacity 0.1, got {}",
        ghost2.resolved.opacity()
    );
}

#[test]
fn nested_overlay_ghost_emission_true_root_and_live_inline_pseudos() {
    use std::time::Duration;
    use zenui::presentation::{
        Appearance, NodeId, PresentationSnapshot, SnapshotAttr, SnapshotElement, SnapshotNode,
        SnapshotSemantics, SnapshotValue,
    };
    use zenui_presentation::NodeRef;
    use zenui_style::cascade::{
        CapabilityMatrix, CompiledSheet, Compose, ComposeInput, Sheet, SheetRef,
    };
    use zenui_style::{StyleList, TextAlign};

    use super::super::paint_visuals::DynamicColorOverride;
    use crate::layout::geometry::Viewport;
    use crate::scene::{InteractionPaths, Scene, SceneEnv};

    #[component]
    fn NestedAndPseudoApp() -> MountResult<MountPlan> {
        let outer_open = signal(true);
        let inner_open = signal(true);
        let dlg_open = signal(true);
        let auto_pop_open = signal(true);
        let show_view = signal(true);
        let on = signal(false);
        let inner_anchor = element_ref();
        css! {
            .dlg-ov {
                display: flex; align-items: center; justify-content: center;
                opacity: 1; transition: opacity 200ms linear;
            }
            .dlg-ov[data-ending-style] { opacity: 0; }
            .auto-pop { opacity: 1; transition: opacity 200ms linear; }
            .auto-pop[data-ending-style] { opacity: 0; }
            .outer-ov {
                position: absolute; left: 10px; top: 10px; width: 90px; height: 40px;
                background-color: rgb(220, 40, 40); opacity: 1; transition: opacity 100ms linear;
            }
            .outer-ov[data-ending-style] { opacity: 0; }
            .inner-ov {
                position: absolute; left: 120px; top: 80px; width: 70px; height: 30px;
                background-color: rgb(40, 80, 220); opacity: 1; transition: opacity 300ms linear;
            }
            .inner-ov[data-ending-style] { opacity: 0; }
            .outer-view {
                width: 80px; height: 40px; background-color: rgb(200, 120, 0); opacity: 1;
                transition: opacity 100ms linear;
            }
            .outer-view[data-ending-style] { opacity: 0; }
            .plain-ov { position: absolute; left: 150px; top: 120px; width: 60px; height: 30px; }
            .inner-view {
                width: 50px; height: 20px; background-color: rgb(0, 180, 90); opacity: 1;
                transition: opacity 200ms linear;
            }
            .inner-view[data-ending-style] { opacity: 0; }
            .ph-lh {
                width: 140px; font-size: 16px; line-height: 20px; letter-spacing: 2px;
                transition: line-height 200ms linear, letter-spacing 200ms linear;
            }
            .ph-lh[data-on="true"] { line-height: 40px; letter-spacing: 10px; }
            .ph-lh::placeholder { font-size: 12px; }
            .ph-rel { width: 140px; font-size: 16px; transition: font-size 200ms linear; }
            .ph-rel[data-on="true"] { font-size: 32px; }
            .ph-em::placeholder { font-size: 120%; }
            .ph-pct::placeholder { font-size: 75%; }
            .ph-lh-em::placeholder { line-height: 150%; }
            .ph-dir {
                width: 140px; text-align: start;
                transition: text-align 200ms linear allow-discrete;
            }
            .ph-dir[data-on="true"] { text-align: end; }
            .ph-dir::placeholder { direction: rtl; }
            .ph-cc {
                width: 140px; color: rgb(255, 0, 0); background-color: rgb(255, 0, 0);
                transition: color 200ms linear, background-color 200ms linear;
            }
            .ph-cc[data-on="true"] { color: rgb(0, 0, 255); background-color: rgb(0, 0, 255); }
            .ph-cc::placeholder { color: color-mix(in srgb, currentColor 50%, rgb(255, 255, 255)); }
            .ph-cc::selection { background-color: inherit; }
        }
        view! {
            <view style="position: relative; width: 320px; height: 600px">
                <button aria:label="CloseInner" on:click={move || inner_open.set(false)}>"ci"</button>
                <button aria:label="CloseOuter" on:click={move || outer_open.set(false)}>"co"</button>
                <button aria:label="CloseFrameAndPop" on:click={move || { dlg_open.set(false); auto_pop_open.set(false); }}>"cfp"</button>
                <button aria:label="OpenBoth" on:click={move || { outer_open.set(true); inner_open.set(true); }}>"ob"</button>
                <button aria:label="DropView" on:click={move || show_view.set(false)}>"dv"</button>
                <button aria:label="ToggleOn" on:click={move || on.set(true)}>"on"</button>
                <view ref={inner_anchor} style="position: absolute; left: 140px; top: 80px; width: 20px; height: 20px" />
                <overlay aria:label="OuterOv" open={outer_open} class="outer-ov">
                    <overlay aria:label="InnerOv" open={inner_open} anchor={inner_anchor} anchor-facts="none" side="bottom" align="start" class="inner-ov" />
                </overlay>
                <overlay aria:label="DlgOv" frame="window" open={dlg_open} class="dlg-ov">
                    <view aria:label="DlgModal" style="width: 100px; height: 40px; background-color: rgb(255, 0, 0)" />
                </overlay>
                <overlay aria:label="AutoPopOv" open={auto_pop_open} anchor={inner_anchor} anchor-facts="none" side="bottom" align="start" class="auto-pop">
                    <view style="width: 60px; height: 30px; background-color: rgb(0, 128, 255)" />
                </overlay>
                <Show when={move || show_view.get()}>
                    <view aria:label="OuterView" class="outer-view">
                        <overlay aria:label="PlainOv" open={true} class="plain-ov">
                            <view aria:label="InnerView" class="inner-view" />
                        </overlay>
                    </view>
                </Show>
                <text-input aria:label="PhLh" class="ph-lh" data:on={move || on.get().to_string()} placeholder="lh" value="" />
                <text-input aria:label="PhEm" class="ph-rel ph-em" data:on={move || on.get().to_string()} placeholder="em" value="" />
                <text-input aria:label="PhPct" class="ph-rel ph-pct" data:on={move || on.get().to_string()} placeholder="pct" value="" />
                <text-input aria:label="PhLhEm" class="ph-rel ph-lh-em" data:on={move || on.get().to_string()} placeholder="lem" value="" />
                <text-input aria:label="PhDir" class="ph-dir" data:on={move || on.get().to_string()} placeholder="dir" value="" />
                <text-input aria:label="PhCc" class="ph-cc" data:on={move || on.get().to_string()} placeholder="cc" value="" />
            </view>
        }
    }

    fn items_for(scene: &Scene, id: NodeId) -> Vec<(usize, &super::super::PaintElement)> {
        scene
            .display_list()
            .items
            .iter()
            .enumerate()
            .filter_map(|(idx, item)| match &item.payload {
                DisplayPayload::Element { element, .. } if element.id == id => {
                    Some((idx, element.as_ref()))
                }
                _ => None,
            })
            .collect()
    }
    let world_pos_of = |scene: &Scene, id: NodeId| -> (f32, f32) {
        let (item, pe) = scene
            .display_list()
            .items
            .iter()
            .find_map(|it| match &it.payload {
                DisplayPayload::Element { element, .. } if element.id == id => {
                    Some((it, element.as_ref()))
                }
                _ => None,
            })
            .expect("item");
        let mat = scene.property_trees.transforms.get(item.transform_id).world;
        let shifted = crate::layout::geometry::Rect::new(
            pe.rect.x + item.local_offset.x,
            pe.rect.y + item.local_offset.y,
            pe.rect.width,
            pe.rect.height,
        );
        let mapped = mat.map_rect(shifted);
        (mapped.x, mapped.y)
    };
    let world_x_of = |scene: &Scene, id: NodeId| -> f32 { world_pos_of(scene, id).0 };

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <NestedAndPseudoApp /> })
        .expect("mount");
    let vp = Viewport::new(320.0, 600.0, 1.0).unwrap();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let mut cache = SceneCache::new();
    let snap0 = runtime.presentation().expect("snap0");
    let outer_id = snap0.find_label("OuterOv").unwrap().id();
    let inner_id = snap0.find_label("InnerOv").unwrap().id();
    let dlg_id = snap0.find_label("DlgOv").unwrap().id();
    let dlg_modal_id = snap0.find_label("DlgModal").unwrap().id();
    let auto_pop_id = snap0.find_label("AutoPopOv").unwrap().id();
    let outer_view_id = snap0.find_label("OuterView").unwrap().id();
    let inner_view_id = snap0.find_label("InnerView").unwrap().id();
    let ph_lh_id = snap0.find_label("PhLh").unwrap().id();
    let ph_em_id = snap0.find_label("PhEm").unwrap().id();
    let ph_pct_id = snap0.find_label("PhPct").unwrap().id();
    let ph_lh_em_id = snap0.find_label("PhLhEm").unwrap().id();
    let ph_dir_id = snap0.find_label("PhDir").unwrap().id();
    let ph_cc_id = snap0.find_label("PhCc").unwrap().id();
    let _ = Scene::build_cached(&snap0, vp, &env, &paths, &mut cache).expect("b0");

    // A1. 关闭嵌套 InnerOv 后再关闭 OuterOv：OuterOv 必须实际发射幽灵绘制项（而非误选 post-order 首项），
    //     且 t=200ms 时 OuterOv 已退场、InnerOv 仍存活绘制中段透明度。
    runtime.click_label("CloseInner").expect("ci");
    let snap_ci = runtime.presentation().expect("snap_ci");
    let _ = Scene::build_cached(&snap_ci, vp, &env, &paths, &mut cache).expect("ci0");
    cache.advance(Duration::from_millis(50));
    runtime.click_label("CloseOuter").expect("co");
    let snap_co = runtime.presentation().expect("snap_co");
    let _ = Scene::build_cached(&snap_co, vp, &env, &paths, &mut cache).expect("co0");
    cache.advance(Duration::from_millis(30));
    let s80 = Scene::build_cached(&snap_co, vp, &env, &paths, &mut cache).expect("s80");
    let o80 = items_for(&s80, outer_id);
    let i80 = items_for(&s80, inner_id);
    assert_eq!(o80.len(), 1, "exiting OuterOv must emit 1 ghost paint item");
    assert!(o80[0].1.resolved.opacity() > 0.2 && o80[0].1.resolved.opacity() < 0.9);
    assert_eq!(i80.len(), 1, "exiting InnerOv must emit 1 ghost paint item");
    assert!(i80[0].1.resolved.opacity() > 0.5 && i80[0].1.resolved.opacity() < 0.9);
    assert!(
        i80[0].0 > o80[0].0,
        "cross-frame nested overlay exit must preserve child-above-parent stacking order (outer={}, inner={})",
        o80[0].0,
        i80[0].0
    );

    cache.advance(Duration::from_millis(80)); // t=160ms
    let s160 = Scene::build_cached(&snap_co, vp, &env, &paths, &mut cache).expect("s160");
    assert!(s160.exited_overlay_roots().contains(&outer_id));
    assert!(items_for(&s160, outer_id).is_empty());
    cache.advance(Duration::from_millis(40)); // t=200ms (strictly between 160ms and 300ms)
    let s200 = Scene::build_cached(&snap_co, vp, &env, &paths, &mut cache).expect("s200");
    assert!(s200.exiting_overlay_roots().contains(&inner_id));
    assert!(!s200.exited_overlay_roots().contains(&inner_id));
    let i200 = items_for(&s200, inner_id);
    assert_eq!(
        i200.len(),
        1,
        "InnerOv ghost must remain painted at t=200ms"
    );
    assert!(i200[0].1.resolved.opacity() > 0.15 && i200[0].1.resolved.opacity() < 0.55);
    cache.advance(Duration::from_millis(140)); // t=340ms
    let s340 = Scene::build_cached(&snap_co, vp, &env, &paths, &mut cache).expect("s340");
    assert!(s340.exited_overlay_roots().contains(&inner_id));
    assert!(items_for(&s340, inner_id).is_empty());

    // A2. 同帧关闭含开放子 `<overlay>` 的外层 `<overlay>`：两者均作为独立顶层幽灵绘制、保持叠加层序与原视口坐标。
    runtime.click_label("OpenBoth").expect("ob");
    let snap_ob = runtime.presentation().expect("snap_ob");
    let s_ob = Scene::build_cached(&snap_ob, vp, &env, &paths, &mut cache).expect("ob0");
    let live_inner_x = s_ob.node(inner_id).unwrap().rect().x;
    assert!(
        live_inner_x >= 130.0,
        "live inner overlay must be anchored near x=140, got {live_inner_x}"
    );
    cache.advance(Duration::from_millis(20));
    runtime.click_label("CloseOuter").expect("co2");
    let snap_co2 = runtime.presentation().expect("snap_co2");
    let _ = Scene::build_cached(&snap_co2, vp, &env, &paths, &mut cache).expect("co2_0");
    cache.advance(Duration::from_millis(50));
    let s_both = Scene::build_cached(&snap_co2, vp, &env, &paths, &mut cache).expect("sboth");
    let ob_items = items_for(&s_both, outer_id);
    let ib_items = items_for(&s_both, inner_id);
    assert_eq!(ob_items.len(), 1);
    assert_eq!(ib_items.len(), 1);
    assert!(
        ib_items[0].0 > ob_items[0].0,
        "open nested overlay ghost must stack after outer overlay ghost"
    );
    let ghost_inner_x = world_x_of(&s_both, inner_id);
    assert!(
        (ghost_inner_x - live_inner_x).abs() < 1.0,
        "open nested overlay ghost must keep its live viewport origin {live_inner_x}, got {ghost_inner_x}"
    );

    // A5. `frame="window"` 模态背板与内容自适应宽度 `<overlay>` 退出幽灵保持与实时叠加层一致的尺寸和 `window_frame_overlay` 标志。
    runtime.click_label("CloseFrameAndPop").expect("cfp");
    let snap_cfp = runtime.presentation().expect("snap_cfp");
    let _ = Scene::build_cached(&snap_cfp, vp, &env, &paths, &mut cache).expect("cfp0");
    cache.advance(Duration::from_millis(50));
    let s_cfp = Scene::build_cached(&snap_cfp, vp, &env, &paths, &mut cache).expect("cfp50");
    let dlg_items = items_for(&s_cfp, dlg_id);
    assert_eq!(
        dlg_items.len(),
        1,
        "window-frame overlay ghost must emit 1 item"
    );
    assert!(
        dlg_items[0].1.window_frame_overlay,
        "window-frame overlay ghost must mark window_frame_overlay=true"
    );
    assert!(
        (dlg_items[0].1.rect.width - 320.0).abs() < 0.5
            && (dlg_items[0].1.rect.height - 600.0).abs() < 0.5,
        "window-frame overlay ghost must preserve full viewport 320x600 size, got {:?}",
        dlg_items[0].1.rect
    );
    let modal_y = world_pos_of(&s_cfp, dlg_modal_id).1;
    assert!(
        (modal_y - 280.0).abs() < 1.0,
        "centered modal child inside window-frame ghost must stay vertically centered at y=280, got {modal_y}"
    );
    let pop_items = items_for(&s_cfp, auto_pop_id);
    assert_eq!(
        pop_items.len(),
        1,
        "auto-width anchored overlay ghost must emit 1 item"
    );
    assert!(
        (pop_items[0].1.rect.width - 60.0).abs() < 0.5
            && (pop_items[0].1.rect.height - 30.0).abs() < 0.5,
        "auto-width anchored overlay ghost must shrink-wrap to 60x30 (not full viewport 320px), got {:?}",
        pop_items[0].1.rect
    );

    // A3. 退出 `<view>` 内含普通 `<overlay>` 包裹的退出 `<view>`：内层 `<view>` 不得被吞并丢绘。
    runtime.click_label("DropView").expect("dv");
    let snap_dv = runtime.presentation().expect("snap_dv");
    let _ = Scene::build_cached(&snap_dv, vp, &env, &paths, &mut cache).expect("dv0");
    cache.advance(Duration::from_millis(50));
    let s_dv = Scene::build_cached(&snap_dv, vp, &env, &paths, &mut cache).expect("dv50");
    assert_eq!(items_for(&s_dv, outer_view_id).len(), 1);
    assert_eq!(
        items_for(&s_dv, inner_view_id).len(),
        1,
        "exit view behind a plain overlay must emit its own ghost item"
    );

    // A4. 真实文档 `:root` 节点退出幽灵保留 `:root` 匹配语义。
    let root_sheet = CompiledSheet::parse_css(
        "view[data-kind=\"root-ghost\"] { width: 60px; height: 30px; background-color: rgb(255, 0, 0); opacity: 1; \
            transition: opacity 200ms linear; } \
         :root[data-kind=\"root-ghost\"] { background-color: rgb(0, 200, 100); } \
         view[data-kind=\"root-ghost\"][data-ending-style] { opacity: 0; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("root sheet");
    let root_sref = SheetRef::new(Sheet::try_intern_compiled(root_sheet).expect("intern root"));
    let mut root_compose = ComposeInput::new();
    root_compose.push_scope(root_sref);
    let root_styles = Compose::run(root_compose).expect("compose root");
    let mut root_cache = SceneCache::new();
    let root_a_id = NodeId::mint(1, NodeRef::new(910, 1).expect("ref a"));
    let root_b_id = NodeId::mint(1, NodeRef::new(911, 1).expect("ref b"));
    let make_root = |id: NodeId, rev: u64| {
        let el = SnapshotElement::new(
            id,
            "view",
            vec![SnapshotAttr::new(
                "data-kind",
                SnapshotValue::Text("root-ghost".into()),
            )],
            StyleList::default(),
            None,
            SnapshotSemantics::default(),
            Vec::new(),
        )
        .with_style_set(root_styles);
        PresentationSnapshot::new(
            vec![SnapshotNode::Element(el)],
            None,
            Appearance::Light,
            Vec::new(),
            rev,
        )
    };
    let snap_ra = make_root(root_a_id, 1);
    let snap_rb = make_root(root_b_id, 2);
    let _ = Scene::build_cached(&snap_ra, vp, &env, &paths, &mut root_cache).expect("ra0");
    root_cache.advance(Duration::from_millis(20));
    let _ = Scene::build_cached(&snap_rb, vp, &env, &paths, &mut root_cache).expect("rb0");
    root_cache.advance(Duration::from_millis(50));
    let s_rg = Scene::build_cached(&snap_rb, vp, &env, &paths, &mut root_cache).expect("rg50");
    let rg_items = items_for(&s_rg, root_a_id);
    assert_eq!(rg_items.len(), 1, "true :root ghost must be emitted");
    assert_eq!(
        rg_items[0].1.resolved.background(),
        Some(Color::Literal([0, 200, 100, 255])),
        "true :root Presence ghost must retain :root selector match"
    );
    assert!(rg_items[0].1.resolved.opacity() > 0.5 && rg_items[0].1.resolved.opacity() < 0.9);

    // C. `::placeholder` / `::selection` 实时继承源元素动画态（固定 px lh/ls、em/% 字号、direction+text-align、currentColor/inherit）。
    runtime.click_label("ToggleOn").expect("on");
    let snap_on = runtime.presentation().expect("snap_on");
    let _ = Scene::build_cached(&snap_on, vp, &env, &paths, &mut cache).expect("on0");
    cache.advance(Duration::from_millis(50)); // t=25%
    let s_on25 = Scene::build_cached(&snap_on, vp, &env, &paths, &mut cache).expect("on25");
    let dir25 = items_for(&s_on25, ph_dir_id)[0].1;
    let ts_dir25 = super::super::pseudo::effective_input_text_style(
        true,
        dir25.resolved,
        dir25.paint_visuals.as_deref(),
    );
    assert_eq!(
        ts_dir25.align,
        TextAlign::Right,
        "direction: rtl placeholder must follow owner's animated start->end at t=25%"
    );

    cache.advance(Duration::from_millis(50)); // t=50%
    let s_on50 = Scene::build_cached(&snap_on, vp, &env, &paths, &mut cache).expect("on50");
    let get_ph_ts = |id: NodeId| {
        let pe = items_for(&s_on50, id)[0].1;
        super::super::pseudo::effective_input_text_style(
            true,
            pe.resolved,
            pe.paint_visuals.as_deref(),
        )
    };
    let ts_lh = get_ph_ts(ph_lh_id);
    assert!((ts_lh.size - 12.0).abs() < 0.1);
    assert!(
        (ts_lh.line_height * ts_lh.size - 30.0).abs() < 1.0,
        "inherited animated px line-height must track 30px at t=50%, got {}",
        ts_lh.line_height * ts_lh.size
    );
    let ls_px = ts_lh.letter_spacing.resolve(ts_lh.size);
    assert!(
        (ls_px - 6.0).abs() < 0.5,
        "inherited animated px letter-spacing must track 6px at t=50%, got {ls_px}"
    );
    let ts_em = get_ph_ts(ph_em_id);
    assert!(
        (ts_em.size - 28.8).abs() < 1.0,
        "120% placeholder font-size must track live 24px*1.2=28.8px (not 38.4px), got {}",
        ts_em.size
    );
    let ts_pct = get_ph_ts(ph_pct_id);
    assert!(
        (ts_pct.size - 18.0).abs() < 0.8,
        "75% placeholder font-size must track live 24px*0.75=18px, got {}",
        ts_pct.size
    );
    let ts_lem = get_ph_ts(ph_lh_em_id);
    assert!((ts_lem.size - 24.0).abs() < 1.0);
    assert!(
        (ts_lem.line_height * ts_lem.size - 36.0).abs() < 1.5,
        "150% placeholder line-height must track live 36px (not 48px), got {}",
        ts_lem.line_height * ts_lem.size
    );

    // C2. 真实 `em` 单位（`font-size: 1.2em`、`line-height: 1.5em`、`letter-spacing: 0.1em`）实时跟踪源元素 `font-size` 动画。
    let em_sheet = CompiledSheet::parse_css(
        "text-input { width: 140px; font-size: 16px; transition: font-size 200ms linear; } \
         text-input[data-on=\"true\"] { font-size: 32px; } \
         text-input[data-kind=\"em-fs\"]::placeholder { font-size: 1.2em; } \
         text-input[data-kind=\"em-lh\"]::placeholder { line-height: 1.5em; letter-spacing: 0.1em; }",
        CapabilityMatrix::CURRENT,
    )
    .expect("em sheet");
    let em_sref = SheetRef::new(Sheet::try_intern_compiled(em_sheet).expect("intern em"));
    let mut em_compose = ComposeInput::new();
    em_compose.push_scope(em_sref);
    let em_styles = Compose::run(em_compose).expect("compose em");
    let em_root_id = NodeId::mint(1, NodeRef::new(920, 1).expect("em root"));
    let em_fs_id = NodeId::mint(1, NodeRef::new(921, 1).expect("em fs"));
    let em_lh_id = NodeId::mint(1, NodeRef::new(922, 1).expect("em lh"));
    let make_em_snap = |on_flag: bool, rev: u64| {
        let mk_in = |id: NodeId, kind: &str| {
            let mut attrs = vec![
                SnapshotAttr::new("data-kind", SnapshotValue::Text(kind.into())),
                SnapshotAttr::new("placeholder", SnapshotValue::Text("ph".into())),
                SnapshotAttr::new("value", SnapshotValue::Text(String::new())),
            ];
            if on_flag {
                attrs.push(SnapshotAttr::new(
                    "data-on",
                    SnapshotValue::Text("true".into()),
                ));
            }
            SnapshotElement::new(
                id,
                "text-input",
                attrs,
                StyleList::default(),
                None,
                SnapshotSemantics::default(),
                Vec::new(),
            )
            .with_style_set(em_styles)
        };
        let root = SnapshotElement::new(
            em_root_id,
            "view",
            Vec::new(),
            StyleList::default(),
            None,
            SnapshotSemantics::default(),
            vec![
                SnapshotNode::Element(mk_in(em_fs_id, "em-fs")),
                SnapshotNode::Element(mk_in(em_lh_id, "em-lh")),
            ],
        )
        .with_style_set(em_styles);
        PresentationSnapshot::new(
            vec![SnapshotNode::Element(root)],
            None,
            Appearance::Light,
            Vec::new(),
            rev,
        )
    };
    let mut em_cache = SceneCache::new();
    let em_s0 = make_em_snap(false, 1);
    let em_s1 = make_em_snap(true, 2);
    let _ = Scene::build_cached(&em_s0, vp, &env, &paths, &mut em_cache).expect("em0");
    let _ = Scene::build_cached(&em_s1, vp, &env, &paths, &mut em_cache).expect("em1");
    em_cache.advance(Duration::from_millis(100)); // t=50%
    let s_em50 = Scene::build_cached(&em_s1, vp, &env, &paths, &mut em_cache).expect("em50");
    let em_fs_pe = items_for(&s_em50, em_fs_id)[0].1;
    let em_fs_ts = super::super::pseudo::effective_input_text_style(
        true,
        em_fs_pe.resolved,
        em_fs_pe.paint_visuals.as_deref(),
    );
    assert!(
        (em_fs_ts.size - 28.8).abs() < 1.0,
        "1.2em placeholder font-size must track live 24px*1.2=28.8px (not 38.4px), got {}",
        em_fs_ts.size
    );
    let em_lh_pe = items_for(&s_em50, em_lh_id)[0].1;
    let em_lh_ts = super::super::pseudo::effective_input_text_style(
        true,
        em_lh_pe.resolved,
        em_lh_pe.paint_visuals.as_deref(),
    );
    assert!(
        (em_lh_ts.line_height * em_lh_ts.size - 36.0).abs() < 1.5,
        "1.5em placeholder line-height must track live 36px, got {}",
        em_lh_ts.line_height * em_lh_ts.size
    );
    let em_ls_px = em_lh_ts.letter_spacing.resolve(em_lh_ts.size);
    assert!(
        (em_ls_px - 2.4).abs() < 0.4,
        "0.1em placeholder letter-spacing must track live 2.4px, got {em_ls_px}"
    );
    let cc_pv = items_for(&s_on50, ph_cc_id)[0]
        .1
        .paint_visuals
        .as_deref()
        .expect("cc pv");
    let red = Color::Literal([255, 0, 0, 255]);
    let blue = Color::Literal([0, 0, 255, 255]);
    let red_mix = Color::Literal([255, 128, 128, 255]);
    let blue_mix = Color::Literal([128, 128, 255, 255]);
    let ph_col = cc_pv
        .placeholder_visual
        .as_ref()
        .and_then(|p| p.color)
        .expect("ph color-mix(currentColor)");
    assert!(
        ph_col != red_mix && ph_col != blue_mix && ph_col != red && ph_col != blue,
        "placeholder color-mix(currentColor) must track live animated color, got {ph_col:?}"
    );
    let sel_bg = cc_pv
        .selection_visual
        .as_ref()
        .and_then(|s| s.background_color.as_ref())
        .expect("sel bg inherit");
    assert!(
        *sel_bg != DynamicColorOverride::Literal(red)
            && *sel_bg != DynamicColorOverride::Literal(blue),
        "selection background-color: inherit must track live animated bg, got {sel_bg:?}"
    );

    cache.advance(Duration::from_millis(50)); // t=75%
    let s_on75 = Scene::build_cached(&snap_on, vp, &env, &paths, &mut cache).expect("on75");
    let dir75 = items_for(&s_on75, ph_dir_id)[0].1;
    let ts_dir75 = super::super::pseudo::effective_input_text_style(
        true,
        dir75.resolved,
        dir75.paint_visuals.as_deref(),
    );
    assert_eq!(
        ts_dir75.align,
        TextAlign::Left,
        "direction: rtl placeholder must flip to Left at t=75%"
    );
}

#[test]
fn overlay_exit_ghost_preserves_placement_caps_transform_origin_and_fixed_cb() {
    use std::time::Duration;
    use zenui_presentation::SnapshotElement;

    fn find_label<'a>(snap: &'a PresentationSnapshot, label: &str) -> Option<&'a SnapshotElement> {
        snap.elements()
            .find(|el| el.semantics().label() == Some(label))
    }

    fn world_rect_of(scene: &Scene, id: NodeId) -> crate::layout::geometry::Rect {
        let (item, pe) = scene
            .display_list()
            .items
            .iter()
            .find_map(|it| match &it.payload {
                DisplayPayload::Element { element, .. } if element.id == id => {
                    Some((it, element.as_ref()))
                }
                _ => None,
            })
            .expect("paint item");
        let mat = scene.property_trees.transforms.get(item.transform_id).world;
        let shifted = crate::layout::geometry::Rect::new(
            pe.rect.x + item.local_offset.x,
            pe.rect.y + item.local_offset.y,
            pe.rect.width,
            pe.rect.height,
        );
        mat.map_rect(shifted)
    }

    #[component]
    fn OverlayParityApp() -> MountResult<MountPlan> {
        let open_caps = signal(true);
        let open_scale = signal(true);
        let open_fixed = signal(true);
        css! {
            .clamp-pop {
                width: 100px; height: 150px; display: flex;
                align-items: center; justify-content: center;
                opacity: 1; transition: opacity 200ms linear;
                background-color: rgb(255, 0, 0);
            }
            .clamp-pop[data-ending-style] { opacity: 0; }
            .flip-pop {
                opacity: 1; transition: opacity 200ms linear;
                background-color: rgb(0, 255, 0);
            }
            .flip-pop[data-ending-style] { opacity: 0; }
            .wide-pop {
                opacity: 1; transition: opacity 200ms linear;
                background-color: rgb(0, 0, 255);
            }
            .wide-pop[data-ending-style] { opacity: 0; }
            .scale-pop {
                width: 100px; height: 40px; opacity: 1; transform: scale(1);
                transition: opacity 200ms linear, transform 200ms linear;
                background-color: rgb(120, 40, 200);
            }
            @starting-style { .scale-pop { opacity: 0; transform: scale(0.5); } }
            .scale-pop[data-ending-style] { opacity: 0; transform: scale(0.5); }
            .tr-win {
                transform: translateY(0px); opacity: 1;
                transition: transform 200ms linear, opacity 200ms linear;
            }
            .tr-win[data-ending-style] { transform: translateY(100px); opacity: 0; }
            .plain-anchored {
                width: 80px; height: 40px; opacity: 1;
                transition: opacity 200ms linear;
                background-color: rgb(40, 120, 40);
            }
            .plain-anchored[data-ending-style] { opacity: 0; }
        }
        view! {
            <view style="position: relative; width: 320px; height: 400px">
                <button aria:label="ToggleCaps" on:click={move || open_caps.set(!open_caps.get())}>"c"</button>
                <button aria:label="ToggleScale" on:click={move || open_scale.set(!open_scale.get())}>"s"</button>
                <button aria:label="ToggleFixed" on:click={move || open_fixed.set(!open_fixed.get())}>"f"</button>
                // 1. collision="clamp" 主轴余量截断（320x400 视口，anchor-y=300 => available_main=92px < 150px）
                <overlay aria:label="ClampOv" open={open_caps} anchor-x="160" anchor-y="300"
                         side="bottom" align="start" collision="clamp" class="clamp-pop">
                    <view aria:label="ClampChild" style="width: 40px; height: 20px; background-color: rgb(255, 255, 0)" />
                </overlay>
                // 2. collision="flip" 翻转至上侧后仍受上侧余量截断（anchor-y=250 => top available_main=242px < 300px）
                <overlay aria:label="FlipOv" open={open_caps} anchor-x="20" anchor-y="250"
                         side="bottom" align="start" collision="flip" class="flip-pop">
                    <view style="width: 120px; height: 300px" />
                </overlay>
                // 3. 无锚点静浮层：宽度受 viewport - 2 * collision_padding = 304px 截断
                <overlay aria:label="StaticWideOv" open={open_caps} class="wide-pop">
                    <view style="width: 400px; height: 20px" />
                </overlay>
                // 4. collision="none" 锚定浮层：不截断，保持 400px
                <overlay aria:label="IgnoreWideOv" open={open_caps} anchor-x="0" anchor-y="10"
                         side="bottom" align="start" collision="none" class="wide-pop">
                    <view style="width: 400px; height: 20px" />
                </overlay>
                // 5. 锚定缩放浮层：变换原点必须锁定在 (0, 0)（底边起点），退场与入场中途关闭均不瞬移
                <overlay aria:label="ScaleOv" open={open_scale} anchor-x="140" anchor-y="100"
                         side="bottom" align="start" class="scale-pop" />
                // 6a. 带 transform 的 window-frame 退出浮层：`position: fixed` 子元素必须跟随 translateY 移动
                <overlay aria:label="TrWinOv" frame="window" open={open_fixed} class="tr-win">
                    <view aria:label="TrFixedChild"
                          style="position: fixed; left: 10px; top: 20px; width: 30px; height: 30px; background-color: rgb(255, 0, 255)" />
                </overlay>
                // 6b. 无 transform 的锚定退出浮层：`position: fixed` 子元素必须仍锚定于视口 (10, 20)，不被浮层原点偏移
                <overlay aria:label="PlainAnchoredOv" open={open_fixed} anchor-x="100" anchor-y="120"
                         side="bottom" align="start" class="plain-anchored">
                    <view aria:label="PlainFixedChild"
                          style="position: fixed; left: 10px; top: 20px; width: 30px; height: 30px; background-color: rgb(0, 255, 255)" />
                </overlay>
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <OverlayParityApp /> })
        .expect("mount");
    let vp = Viewport::new(320.0, 400.0, 1.0).unwrap();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let mut cache = SceneCache::new();

    let snap0 = runtime.presentation().expect("snap0");
    let clamp_id = find_label(&snap0, "ClampOv").unwrap().id();
    let clamp_child_id = find_label(&snap0, "ClampChild").unwrap().id();
    let flip_id = find_label(&snap0, "FlipOv").unwrap().id();
    let static_wide_id = find_label(&snap0, "StaticWideOv").unwrap().id();
    let ignore_wide_id = find_label(&snap0, "IgnoreWideOv").unwrap().id();
    let scale_id = find_label(&snap0, "ScaleOv").unwrap().id();
    let tr_fixed_id = find_label(&snap0, "TrFixedChild").unwrap().id();
    let plain_fixed_id = find_label(&snap0, "PlainFixedChild").unwrap().id();

    let s_live0 = Scene::build_cached(&snap0, vp, &env, &paths, &mut cache).expect("live0");
    // 先记录存活态各测量截断结果与居中子项坐标
    let live_clamp_r = s_live0.node(clamp_id).unwrap().rect();
    let live_clamp_child_y = world_rect_of(&s_live0, clamp_child_id).y;
    let live_flip_r = s_live0.node(flip_id).unwrap().rect();
    let live_static_w = s_live0.node(static_wide_id).unwrap().rect().width;
    let live_ignore_w = s_live0.node(ignore_wide_id).unwrap().rect().width;
    assert!((live_clamp_r.height - 92.0).abs() < 0.5, "{live_clamp_r:?}");
    assert!((live_flip_r.height - 242.0).abs() < 0.5, "{live_flip_r:?}");
    assert!((live_static_w - 304.0).abs() < 0.5, "{live_static_w}");
    assert!((live_ignore_w - 400.0).abs() < 0.5, "{live_ignore_w}");
    assert!((world_rect_of(&s_live0, tr_fixed_id).y - 20.0).abs() < 0.5);
    assert!((world_rect_of(&s_live0, plain_fixed_id).x - 10.0).abs() < 0.5);
    assert!((world_rect_of(&s_live0, plain_fixed_id).y - 20.0).abs() < 0.5);

    // A. ScaleOv 入场 t=100ms（50% -> scale(0.75)）：锚定左上角 (140, 100)，尺寸 75x30；
    //    此时中途关闭，首帧幽灵必须保持完全相同的 (140, 100, 75, 30) 绝不向中心瞬移 (+12.5, +5.0)。
    cache.advance(Duration::from_millis(100));
    let s_enter50 = Scene::build_cached(&snap0, vp, &env, &paths, &mut cache).expect("e50");
    let enter_scale_r = world_rect_of(&s_enter50, scale_id);
    assert!(
        (enter_scale_r.x - 140.0).abs() < 0.5
            && (enter_scale_r.y - 100.0).abs() < 0.5
            && (enter_scale_r.width - 75.0).abs() < 0.5
            && (enter_scale_r.height - 30.0).abs() < 0.5,
        "live scale enter at 50% must pivot at (0,0) -> (140,100,75,30), got {enter_scale_r:?}"
    );
    runtime.click_label("ToggleScale").expect("close scale");
    let snap_cs = runtime.presentation().expect("snap_cs");
    let s_cs0 = Scene::build_cached(&snap_cs, vp, &env, &paths, &mut cache).expect("cs0");
    let ghost_scale_r0 = world_rect_of(&s_cs0, scale_id);
    assert!(
        (ghost_scale_r0.x - 140.0).abs() < 0.5
            && (ghost_scale_r0.y - 100.0).abs() < 0.5
            && (ghost_scale_r0.width - 75.0).abs() < 0.5
            && (ghost_scale_r0.height - 30.0).abs() < 0.5,
        "mid-enter close must not teleport transform_origin away from (140,100), got {ghost_scale_r0:?}"
    );

    // 推进至 ScaleOv 退场结束并重新完整打开，再验证完整退场中段 t=50% 原点仍在 (140, 100)。
    cache.advance(Duration::from_millis(150));
    let _ = Scene::build_cached(&snap_cs, vp, &env, &paths, &mut cache).expect("cs_done");
    runtime.click_label("ToggleScale").expect("reopen scale");
    let snap_rs = runtime.presentation().expect("snap_rs");
    let _ = Scene::build_cached(&snap_rs, vp, &env, &paths, &mut cache).expect("rs0");
    cache.advance(Duration::from_millis(250));
    let _ = Scene::build_cached(&snap_rs, vp, &env, &paths, &mut cache).expect("rs_done");

    // B. 同时关闭 Caps / Scale / Fixed 全部浮层并在 t=100ms（50%）校验退出幽灵全部几何。
    runtime.click_label("ToggleCaps").expect("close caps");
    runtime.click_label("ToggleScale").expect("close scale2");
    runtime.click_label("ToggleFixed").expect("close fixed");
    let snap_all_off = runtime.presentation().expect("snap_all_off");
    let _ = Scene::build_cached(&snap_all_off, vp, &env, &paths, &mut cache).expect("off0");
    cache.advance(Duration::from_millis(100));
    let s_off50 = Scene::build_cached(&snap_all_off, vp, &env, &paths, &mut cache).expect("off50");

    // 1) collision="clamp" ghost 高度保持 92px（不跳回 150px），居中子项 y 与存活态完全一致
    let ghost_clamp_r = world_rect_of(&s_off50, clamp_id);
    let ghost_clamp_child_y = world_rect_of(&s_off50, clamp_child_id).y;
    assert!(
        (ghost_clamp_r.height - 92.0).abs() < 0.5,
        "clamped overlay ghost must keep 92px height (not 150px), got {ghost_clamp_r:?}"
    );
    assert!(
        (ghost_clamp_child_y - live_clamp_child_y).abs() < 0.5,
        "clamped overlay flex-centered child must not jump on exit (live={live_clamp_child_y}, ghost={ghost_clamp_child_y})"
    );
    // 2) collision="flip" ghost 高度保持 242px（不跳回 300px 覆盖锚点）
    let ghost_flip_r = world_rect_of(&s_off50, flip_id);
    assert!(
        (ghost_flip_r.height - 242.0).abs() < 0.5,
        "flipped tight overlay ghost must keep 242px height (not 300px), got {ghost_flip_r:?}"
    );
    // 3) 无锚点静浮层保持 304px（不溢出至 320px）
    let ghost_static_r = world_rect_of(&s_off50, static_wide_id);
    assert!(
        (ghost_static_r.width - 304.0).abs() < 0.5,
        "unanchored wide overlay ghost must keep 304px padded width, got {ghost_static_r:?}"
    );
    // 4) collision="none" 锚定浮层保持 400px（不被强制截断至 320px）
    let ghost_ignore_r = world_rect_of(&s_off50, ignore_wide_id);
    assert!(
        (ghost_ignore_r.width - 400.0).abs() < 0.5,
        "collision=none anchored overlay ghost must keep uncapped 400px width, got {ghost_ignore_r:?}"
    );
    // 5) 完整退场 t=50% 缩放原点仍在 (140, 100)
    let ghost_scale_r50 = world_rect_of(&s_off50, scale_id);
    assert!(
        (ghost_scale_r50.x - 140.0).abs() < 0.5
            && (ghost_scale_r50.y - 100.0).abs() < 0.5
            && (ghost_scale_r50.width - 75.0).abs() < 0.5
            && (ghost_scale_r50.height - 30.0).abs() < 0.5,
        "exit scale at 50% must pivot at anchor edge (140,100), got {ghost_scale_r50:?}"
    );
    // 6a) 带 transform 的退出浮层：`position: fixed` 子元素必须跟随 translateY(50px) 移至 y=70
    let ghost_tr_fixed_r = world_rect_of(&s_off50, tr_fixed_id);
    assert!(
        (ghost_tr_fixed_r.x - 10.0).abs() < 0.5 && (ghost_tr_fixed_r.y - 70.0).abs() < 0.5,
        "position:fixed child inside transforming exiting overlay must move with translateY(50) to y=70, got {ghost_tr_fixed_r:?}"
    );
    // 6b) 无 transform 的锚定退出浮层：`position: fixed` 子元素必须留在视口 (10, 20)，不被原点 (100, 120) 平移
    let ghost_plain_fixed_r = world_rect_of(&s_off50, plain_fixed_id);
    assert!(
        (ghost_plain_fixed_r.x - 10.0).abs() < 0.5 && (ghost_plain_fixed_r.y - 20.0).abs() < 0.5,
        "position:fixed child inside non-transforming anchored overlay must stay at viewport (10,20), got {ghost_plain_fixed_r:?}"
    );
}

#[test]
fn non_overlay_exit_ghost_uses_real_viewport_for_culling_fixed_descendants_and_media_vw() {
    use std::time::Duration;
    use zenui_presentation::SnapshotElement;

    fn find_label<'a>(snap: &'a PresentationSnapshot, label: &str) -> &'a SnapshotElement {
        snap.elements()
            .find(|el| el.semantics().label() == Some(label))
            .expect(label)
    }

    fn world_rect_opt(scene: &Scene, id: NodeId) -> Option<crate::layout::geometry::Rect> {
        let (item, pe) = scene
            .display_list()
            .items
            .iter()
            .find_map(|it| match &it.payload {
                DisplayPayload::Element { element, .. } if element.id == id => {
                    Some((it, element.as_ref()))
                }
                _ => None,
            })?;
        let mat = scene.property_trees.transforms.get(item.transform_id).world;
        let shifted = crate::layout::geometry::Rect::new(
            pe.rect.x + item.local_offset.x,
            pe.rect.y + item.local_offset.y,
            pe.rect.width,
            pe.rect.height,
        );
        Some(mat.map_rect(shifted))
    }

    #[component]
    fn NonOverlayViewportApp() -> MountResult<MountPlan> {
        let show = signal(true);
        css! {
            .slide-up {
                width: 100px; height: 40px; opacity: 1; transform: translateY(0px);
                transition: transform 200ms linear, opacity 200ms linear;
                background-color: rgb(255, 0, 0);
            }
            .slide-up[data-ending-style] { transform: translateY(-60px); opacity: 0; }
            .slide-over {
                width: 60px; height: 30px; opacity: 1; transform: translateX(0px);
                transition: transform 200ms linear, opacity 200ms linear;
                background-color: rgb(255, 128, 0);
            }
            .slide-over[data-ending-style] { transform: translateX(160px); opacity: 0; }
            .card-fixed {
                width: 80px; height: 40px; opacity: 1; transition: opacity 200ms linear;
                background-color: rgb(0, 180, 0);
            }
            .card-fixed[data-ending-style] { opacity: 0; }
            .tr-card {
                width: 80px; height: 40px; opacity: 1; transform: translateY(0px);
                transition: transform 200ms linear, opacity 200ms linear;
                background-color: rgb(0, 140, 180);
            }
            .tr-card[data-ending-style] { transform: translateY(80px); opacity: 0; }
            .vw-exit {
                width: 50vw; height: 30px; opacity: 1; transition: opacity 200ms linear;
                background-color: rgb(0, 0, 255);
            }
            @media (min-width: 300px) {
                .vw-exit[data-ending-style] { opacity: 0; }
            }
            .tr-host {
                position: absolute; left: 100px; top: 120px; width: 100px; height: 60px;
                transform: translateX(0px);
            }
            .fixed-root {
                position: fixed; left: 10px; top: 20px; width: 40px; height: 30px;
                opacity: 1; transition: opacity 200ms linear;
                background-color: rgb(200, 0, 200);
            }
            .fixed-root[data-ending-style] { opacity: 0; }
        }
        view! {
            <view style="position: relative; width: 320px; height: 400px">
                <button aria:label="HideAll" on:click={move || show.set(false)}>"h"</button>
                <view style="width: 320px; height: 180px" />
                <Show when={show}>
                    <view aria:label="SlideUp" class="slide-up" />
                    <view aria:label="CardFixed" class="card-fixed">
                        <view aria:label="CardFixedChild"
                              style="position: fixed; left: 10px; top: 20px; width: 30px; height: 30px; background-color: rgb(255, 0, 255)" />
                        <view aria:label="CardFixedRight"
                              style="position: fixed; right: 10px; top: 20px; width: 30px; height: 30px; background-color: rgb(0, 255, 255)" />
                    </view>
                    <view aria:label="TrCard" class="tr-card">
                        <view aria:label="TrCardFixed"
                              style="position: fixed; left: 10px; top: 20px; width: 20px; height: 20px; background-color: rgb(255, 255, 0)" />
                    </view>
                </Show>
                <view style="width: 100px; height: 60px">
                    <Show when={show}>
                        <view aria:label="VwExit" class="vw-exit" />
                        <view aria:label="SlideOver" class="slide-over" />
                    </Show>
                </view>
                <view class="tr-host">
                    <Show when={show}>
                        <view aria:label="FixedRoot" class="fixed-root" />
                    </Show>
                </view>
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <NonOverlayViewportApp /> })
        .expect("mount");
    let vp = Viewport::new(320.0, 400.0, 1.0).unwrap();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let mut cache = SceneCache::new();
    let snap0 = runtime.presentation().expect("snap0");
    let slide_up_id = find_label(&snap0, "SlideUp").id();
    let card_fixed_child = find_label(&snap0, "CardFixedChild").id();
    let card_fixed_right = find_label(&snap0, "CardFixedRight").id();
    let tr_card_id = find_label(&snap0, "TrCard").id();
    let tr_card_fixed = find_label(&snap0, "TrCardFixed").id();
    let vw_exit_id = find_label(&snap0, "VwExit").id();
    let slide_over_id = find_label(&snap0, "SlideOver").id();
    let fixed_root_id = find_label(&snap0, "FixedRoot").id();

    let s0 = Scene::build_cached(&snap0, vp, &env, &paths, &mut cache).expect("s0");
    let live_slide_y = s0.node(slide_up_id).unwrap().rect().y;
    let live_tr_y = s0.node(tr_card_id).unwrap().rect().y;
    let live_fixed_root = world_rect_opt(&s0, fixed_root_id).expect("live fixed root");
    assert!((live_fixed_root.x - 110.0).abs() < 0.5 && (live_fixed_root.y - 140.0).abs() < 0.5);

    runtime.click_label("HideAll").expect("hide");
    let snap1 = runtime.presentation().expect("snap1");
    let _ = Scene::build_cached(&snap1, vp, &env, &paths, &mut cache).expect("hide0");
    cache.advance(Duration::from_millis(100)); // t=50%
    let s50 = Scene::build_cached(&snap1, vp, &env, &paths, &mut cache).expect("s50");

    // 1) 无变换退出容器的 position:fixed 后代留在真实视口坐标，且 right:10px 按 320px 视口而非窄父容器计算
    let cf_r = world_rect_opt(&s50, card_fixed_child).expect("cf child");
    assert!(
        (cf_r.x - 10.0).abs() < 0.5 && (cf_r.y - 20.0).abs() < 0.5,
        "{cf_r:?}"
    );
    let cfr_r = world_rect_opt(&s50, card_fixed_right).expect("cf right");
    assert!(
        (cfr_r.x - 280.0).abs() < 0.5 && (cfr_r.y - 20.0).abs() < 0.5,
        "{cfr_r:?}"
    );
    // 2) 带 transform 的退出容器内 position:fixed 后代跟随容器平移 +40px
    let trf_r = world_rect_opt(&s50, tr_card_fixed).expect("tr fixed");
    assert!(
        (trf_r.y - (live_tr_y + 40.0 + 20.0)).abs() < 0.5,
        "{trf_r:?}"
    );
    // 3) 窄父容器 (100x60) 内的 50vw + @media(min-width: 300px) 保持 160px 且继续退场不提前中止
    let vw_r = world_rect_opt(&s50, vw_exit_id).expect("vw ghost alive at t=50%");
    assert!(
        (vw_r.width - 160.0).abs() < 0.5,
        "50vw must stay 160px (not 50px), got {vw_r:?}"
    );
    // 4) 位于变换祖先内的 position:fixed 幽灵根保持原世界坐标 (110, 140) 不跳回 (10, 20)
    let fr_r = world_rect_opt(&s50, fixed_root_id).expect("fixed root ghost");
    assert!(
        (fr_r.x - 110.0).abs() < 0.5 && (fr_r.y - 140.0).abs() < 0.5,
        "{fr_r:?}"
    );

    cache.advance(Duration::from_millis(50)); // t=75% (translateY=-45px, translateX=+120px)
    let s75 = Scene::build_cached(&snap1, vp, &env, &paths, &mut cache).expect("s75");
    // 5) 向上滑出 translateY=-45px（完整越过本地 y=0）与向右滑出窄父容器（x=+120px > pw=100）均不得提前被剔除
    let su_r = world_rect_opt(&s75, slide_up_id).expect("slide-up must not be culled at t=75%");
    assert!((su_r.y - (live_slide_y - 45.0)).abs() < 0.5, "{su_r:?}");
    let so_r = world_rect_opt(&s75, slide_over_id)
        .expect("slide-over past narrow parent must not be culled");
    assert!((so_r.x - 120.0).abs() < 0.5, "{so_r:?}");
}
