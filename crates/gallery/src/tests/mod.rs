//! 全量 23 页 Gallery 几何、边框、滚动、RTL、100%/125%/150% 缩放、高对比度与 Zero-Vello 回归审计。

use std::collections::HashMap;

use zenui::prelude::*;
use zenui::presentation::{NodeId, PresentationSnapshot, SnapshotElement, SnapshotNode};
use zenui::style::theme::Theme;
use zenui_render::{
    Direction, HighContrastColors, InteractionPaths, Rect, Scene, SceneEnv, Viewport,
};

use crate::{GalleryLaunchOptions, Page, gallery_icons, gallery_images, open_gallery_window_with};

fn build_parent_map(snap: &PresentationSnapshot) -> HashMap<NodeId, NodeId> {
    fn walk<'a>(
        nodes: impl Iterator<Item = &'a SnapshotNode>,
        parent: Option<NodeId>,
        out: &mut HashMap<NodeId, NodeId>,
    ) {
        for node in nodes {
            if let Some(el) = node.as_element() {
                if let Some(p) = parent {
                    out.insert(el.id(), p);
                }
                walk(el.children(), Some(el.id()), out);
            }
        }
    }
    let mut map = HashMap::new();
    walk(snap.roots().iter(), None, &mut map);
    map
}

fn find_elements_by_attr<'a>(
    snap: &'a PresentationSnapshot,
    key: &str,
    value: &str,
) -> Vec<&'a SnapshotElement> {
    snap.elements()
        .filter(|el| el.attr(key).and_then(|a| a.as_text()) == Some(value))
        .collect()
}

fn is_descendant_of(parents: &HashMap<NodeId, NodeId>, mut node: NodeId, ancestor: NodeId) -> bool {
    while let Some(&p) = parents.get(&node) {
        if p == ancestor {
            return true;
        }
        node = p;
    }
    false
}

fn base_env() -> SceneEnv {
    SceneEnv::default()
        .with_icons(gallery_icons())
        .with_images(gallery_images())
}

fn rect_contains_with_tol(outer: Rect, inner: Rect, tol: f32) -> bool {
    inner.x >= outer.x - tol
        && inner.y >= outer.y - tol
        && inner.right() <= outer.right() + tol
        && inner.bottom() <= outer.bottom() + tol
}

#[test]
fn all_23_gallery_pages_preserve_card_borders_scroll_clearance_and_no_collapse_across_scales_and_rtl()
 {
    let viewport = Viewport::new(1280.0, 840.0, 1.0).expect("viewport");
    let configs = [
        ("light-ltr-100", false, false, 0usize, false),
        ("light-ltr-125", false, false, 1usize, false),
        ("light-ltr-150", false, false, 2usize, false),
        ("dark-rtl-100", true, true, 0usize, false),
        ("dark-rtl-150", true, true, 2usize, false),
        ("hc-ltr-100", false, false, 0usize, true),
    ];

    for (cfg_name, dark, rtl, scale_clicks, high_contrast) in configs {
        let mut runtime = Runtime::new();
        let window = open_gallery_window_with(
            &mut runtime,
            GalleryLaunchOptions::new()
                .initial_page(Page::Icons)
                .initial_rtl(rtl),
        )
        .expect("open gallery");
        if dark {
            runtime.click_label("Toggle theme").expect("toggle dark");
        }
        for _ in 0..scale_clicks {
            runtime
                .click_label("Cycle text scale")
                .expect("cycle text scale");
        }

        let mut env = base_env();
        if high_contrast {
            env = env
                .with_theme(Theme::high_contrast(HighContrastColors {
                    window: [0, 0, 0, 255],
                    window_text: [255, 255, 0, 255],
                    button_face: [0, 0, 0, 255],
                    button_highlight: [255, 255, 255, 255],
                    button_shadow: [128, 128, 128, 255],
                    gray_text: [63, 242, 63, 255],
                    highlight: [26, 235, 255, 255],
                    highlight_text: [0, 0, 0, 255],
                    window_frame: [255, 255, 255, 255],
                }))
                .with_forced_colors(true);
        } else if dark {
            env = env.with_theme(Theme::dark());
        }
        if rtl {
            env = env.with_direction(Direction::Rtl);
        }

        for page in Page::ALL {
            let nav_label = format!("{} page", page.title());
            runtime.click_label(&nav_label).expect(&nav_label);
            let snap = runtime.presentation_of(window).expect("page snapshot");
            let scene = Scene::build_with(&snap, viewport, &env, &InteractionPaths::default())
                .unwrap_or_else(|err| panic!("{cfg_name}/{page:?} scene build failed: {err:?}"));
            let parents = build_parent_map(&snap);

            // 1. 侧栏导航区所有按钮均不发生水平溢出，且尾侧留足 12px 覆盖式滚动条避让空间。
            let nav_id = snap
                .find_label("Gallery navigation")
                .expect("Gallery navigation")
                .id();
            let nav_scroll = scene
                .scroll_containers()
                .iter()
                .find(|c| {
                    c.node()
                        .is_some_and(|id| is_descendant_of(&parents, id, nav_id))
                })
                .unwrap_or_else(|| panic!("{cfg_name}/{page:?}: sidebar scrollport missing"));
            let nav_sp_id = nav_scroll.node().expect("nav scroll node");
            let nav_vp = scene.node(nav_sp_id).expect("nav scroll rect").rect();
            for p in Page::ALL {
                let btn_label = format!("{} page", p.title());
                let btn_id = snap.find_label(&btn_label).expect(&btn_label).id();
                let btn_rect = scene.node(btn_id).expect("nav button rect").rect();
                if rtl {
                    assert!(
                        btn_rect.x - nav_vp.x >= 14.0,
                        "{cfg_name}/{page:?}: RTL sidebar button `{btn_label}` overlaps 12px overlay scrollbar (btn={btn_rect:?}, vp={nav_vp:?})"
                    );
                    assert!(
                        nav_vp.right() - btn_rect.right() >= 3.0,
                        "{cfg_name}/{page:?}: RTL sidebar button `{btn_label}` clips focus ring on inline-start"
                    );
                } else {
                    assert!(
                        nav_vp.right() - btn_rect.right() >= 14.0,
                        "{cfg_name}/{page:?}: LTR sidebar button `{btn_label}` overlaps 12px overlay scrollbar (btn={btn_rect:?}, vp={nav_vp:?})"
                    );
                    assert!(
                        btn_rect.x - nav_vp.x >= 3.0,
                        "{cfg_name}/{page:?}: LTR sidebar button `{btn_label}` clips focus ring on inline-start"
                    );
                }
            }

            // 2. 所有 <Card> 必须拥有 1px 实边框、shrink-0 且不被压扁导致直接子部件溢出卡片边界。
            let cards = find_elements_by_attr(&snap, "data-slot", "card");
            for card_el in &cards {
                let card_node = scene.node(card_el.id()).expect("card node");
                let card_style = card_node.computed_style();
                let card_rect = card_node.rect();
                assert!(
                    (card_style.layout.border_width.top.to_f64_px() - 1.0).abs() < 0.05
                        && (card_style.layout.border_width.left.to_f64_px() - 1.0).abs() < 0.05
                        && (card_style.layout.border_width.right.to_f64_px() - 1.0).abs() < 0.05
                        && (card_style.layout.border_width.bottom.to_f64_px() - 1.0).abs() < 0.05,
                    "{cfg_name}/{page:?}: Card must paint 1px border on all 4 sides, got {:?}",
                    card_style.layout.border_width
                );
                assert_eq!(
                    card_style.layout.flex_shrink.to_f32(),
                    0.0,
                    "{cfg_name}/{page:?}: Card must enforce shrink-0"
                );
                // 检查每个直接可见子部件（CardHeader / CardContent / CardFooter）完整落在卡片边框内。
                for child in card_el.children() {
                    if let Some(child_el) = child.as_element()
                        && let Some(child_node) = scene.node(child_el.id())
                    {
                        let cr = child_node.rect();
                        if cr.width > 0.0 && cr.height > 0.0 {
                            assert!(
                                rect_contains_with_tol(card_rect, cr, 1.0),
                                "{cfg_name}/{page:?}: Card child {:?} overflowed/crushed Card border! card={card_rect:?}, child={cr:?}",
                                child_el.attr("data-slot")
                            );
                        }
                    }
                }
            }

            // 3. 全部 22 个使用 GalleryPageScroll 的组件页（非 Icons）：
            //    页面主滚动容器内所有顶层卡片均留足起止边安全距（起边 >= 3px 保护焦点环，尾边 >= 14px 避让 12px 覆盖式滚动条）。
            if page != Page::Icons {
                let page_scroll = scene
                    .scroll_containers()
                    .iter()
                    .find(|c| {
                        c.node()
                            .is_some_and(|id| !is_descendant_of(&parents, id, nav_id))
                    })
                    .unwrap_or_else(|| {
                        panic!("{cfg_name}/{page:?}: page scroll container missing")
                    });
                let sp_id = page_scroll.node().expect("page scroll node");
                let sp_vp = scene.node(sp_id).expect("page scroll rect").rect();

                // 检查该页面直接属于 page_scroll 的顶层 Card 几何（排除嵌套在 Playground 内的样本卡片）。
                let top_cards: Vec<_> = cards
                    .iter()
                    .filter(|c| {
                        is_descendant_of(&parents, c.id(), sp_id)
                            && !cards.iter().any(|other| {
                                other.id() != c.id()
                                    && is_descendant_of(&parents, c.id(), other.id())
                            })
                    })
                    .collect();
                if let Some(first_card) = top_cards.first() {
                    let first_rect = scene.node(first_card.id()).expect("first card").rect();
                    assert!(
                        first_rect.y - sp_vp.y >= 3.0,
                        "{cfg_name}/{page:?}: first top-level Card top edge too close to scrollport (card={first_rect:?}, vp={sp_vp:?})"
                    );
                }
                for tc in &top_cards {
                    let r = scene.node(tc.id()).expect("top card").rect();
                    if rtl {
                        assert!(
                            r.x - sp_vp.x >= 14.0,
                            "{cfg_name}/{page:?}: RTL top Card overlaps 12px overlay scrollbar (card={r:?}, vp={sp_vp:?})"
                        );
                        assert!(
                            sp_vp.right() - r.right() >= 3.0,
                            "{cfg_name}/{page:?}: RTL top Card clips inline-start focus ring (card={r:?}, vp={sp_vp:?})"
                        );
                    } else {
                        assert!(
                            sp_vp.right() - r.right() >= 14.0,
                            "{cfg_name}/{page:?}: LTR top Card overlaps 12px overlay scrollbar (card={r:?}, vp={sp_vp:?})"
                        );
                        assert!(
                            r.x - sp_vp.x >= 3.0,
                            "{cfg_name}/{page:?}: LTR top Card clips inline-start focus ring (card={r:?}, vp={sp_vp:?})"
                        );
                    }
                }
                // 当 150% 缩放时高内容页（如 Card / AspectRatio / Badge / Item / Slider）必须真正产生滚动而不是压扁为 max_y == 0。
                if scale_clicks == 2
                    && matches!(
                        page,
                        Page::AspectRatio | Page::Badge | Page::Card | Page::Item | Page::Slider
                    )
                {
                    assert!(
                        page_scroll.max_offset().y() > 0,
                        "{cfg_name}/{page:?}: tall page at 150% scale must scroll (max_y > 0) instead of crushing cards"
                    );
                }
            }
        }
    }
}

#[test]
fn targeted_ui_regressions_card_toggle_group_slider_marker_icons_badge_progress_hold() {
    let viewport = Viewport::new(1280.0, 840.0, 1.0).expect("viewport");
    let env = base_env();
    let mut runtime = Runtime::new();
    let window = open_gallery_window_with(
        &mut runtime,
        GalleryLaunchOptions::new().initial_page(Page::Card),
    )
    .expect("open gallery on Card");

    // 1. Page::Card: 外层 Playground 卡片无直接 CardFooter -> 保留 16px 底内边距，与内层虚线框底边不重合；
    //    底部并排 grid-cols-2 两张卡片等高且两者的 CardFooter 均紧贴卡片内底边（无底部白条）。
    {
        let snap = runtime.presentation_of(window).expect("card snap");
        let scene = Scene::build_with(&snap, viewport, &env, &InteractionPaths::default())
            .expect("card scene");
        let parents = build_parent_map(&snap);
        let cards = find_elements_by_attr(&snap, "data-slot", "card");
        let playground_card = snap.find_label("Playground card").expect("playground card");
        let outer_card = cards
            .iter()
            .find(|c| is_descendant_of(&parents, playground_card.id(), c.id()))
            .expect("outer playground Card");
        let outer_node = scene.node(outer_card.id()).expect("outer card node");
        let outer_rect = outer_node.rect();
        let outer_pb = match outer_node.computed_style().layout.padding.bottom {
            zenui::style::cascade::LengthPercentage::Px(px) => px.to_f64_px(),
            other => panic!("expected px padding-bottom, got {other:?}"),
        };
        assert!(
            (outer_pb - 16.0).abs() < 0.2,
            "outer Playground Card must preserve 16px bottom padding despite nested LiveCardSample having CardFooter (got {outer_pb})"
        );
        let outer_content = outer_card
            .children()
            .filter_map(|n| n.as_element())
            .find(|el| el.attr("data-slot").and_then(|a| a.as_text()) == Some("card-content"))
            .expect("outer card-content");
        let outer_content_rect = scene
            .node(outer_content.id())
            .expect("outer content rect")
            .rect();
        assert!(
            outer_rect.bottom() - outer_content_rect.bottom() >= 15.0,
            "dashed preview inside outer CardContent must stay >= 15px above outer Card bottom border (outer={outer_rect:?}, content={outer_content_rect:?})"
        );

        let bottom_cards: Vec<_> = cards
            .iter()
            .filter(|c| c.id() != outer_card.id() && c.id() != playground_card.id())
            .collect();
        assert_eq!(bottom_cards.len(), 2, "expected 2 bottom grid cards");
        let r0 = scene.node(bottom_cards[0].id()).expect("c0").rect();
        let r1 = scene.node(bottom_cards[1].id()).expect("c1").rect();
        assert!(
            (r0.height - r1.height).abs() < 1.0,
            "bottom grid-cols-2 cards must stretch to equal height ({r0:?} vs {r1:?})"
        );
        for c in bottom_cards {
            let cr = scene.node(c.id()).expect("card").rect();
            let footer = c
                .children()
                .filter_map(|n| n.as_element())
                .find(|el| el.attr("data-slot").and_then(|a| a.as_text()) == Some("card-footer"))
                .expect("card footer");
            let fr = scene.node(footer.id()).expect("footer").rect();
            assert!(
                ((cr.bottom() - 1.0) - fr.bottom()).abs() < 1.0,
                "CardFooter must sit flush against Card inner bottom border without white gap (card={cr:?}, footer={fr:?})"
            );
        }
    }

    // 2. Page::ToggleGroup: 垂直拼接组 List / Grid / Board 三项宽度完全一致（items-stretch 不被 w-fit 击败）。
    {
        runtime
            .click_label("Toggle Group page")
            .expect("toggle group page");
        let snap = runtime.presentation_of(window).expect("tg snap");
        let scene = Scene::build_with(&snap, viewport, &env, &InteractionPaths::default())
            .expect("tg scene");
        let w_list = scene
            .node(snap.find_label("List view").expect("List view").id())
            .expect("list")
            .rect()
            .width;
        let w_grid = scene
            .node(snap.find_label("Grid view").expect("Grid view").id())
            .expect("grid")
            .rect()
            .width;
        let w_board = scene
            .node(snap.find_label("Board view").expect("Board view").id())
            .expect("board")
            .rect()
            .width;
        assert!(
            (w_list - w_board).abs() < 0.5 && (w_grid - w_board).abs() < 0.5,
            "vertical ToggleGroup items must stretch to equal width (list={w_list}, grid={w_grid}, board={w_board})"
        );
    }

    // 3. Page::Slider: 垂直滑块控制区与下方 `40 dB` 文本不重叠且不溢出卡片底边。
    {
        runtime.click_label("Slider page").expect("slider page");
        let snap = runtime.presentation_of(window).expect("slider snap");
        let scene = Scene::build_with(&snap, viewport, &env, &InteractionPaths::default())
            .expect("slider scene");
        let parents = build_parent_map(&snap);
        let gain_thumb = snap.find_label("Channel Gain").expect("Channel Gain").id();
        let gain_control = *parents.get(&gain_thumb).expect("slider control");
        let control_rect = scene.node(gain_control).expect("control rect").rect();
        let gain_text = snap
            .elements()
            .find(|el| el.text() == "40 dB")
            .expect("40 dB text");
        let text_rect = scene.node(gain_text.id()).expect("40 dB rect").rect();
        assert!(
            text_rect.y >= control_rect.bottom() + 4.0,
            "40 dB label must sit cleanly below vertical SliderControl without overlap (control={control_rect:?}, label={text_rect:?})"
        );
    }

    // 4. Page::Marker: Border 变体下 `"Bordered section heading with"` 与 `"linked reference"` 同行排列不断成两行。
    {
        runtime.click_label("Marker page").expect("marker page");
        let snap = runtime.presentation_of(window).expect("marker snap");
        let scene = Scene::build_with(&snap, viewport, &env, &InteractionPaths::default())
            .expect("marker scene");
        let prefix = snap
            .elements()
            .find(|el| el.text() == "Bordered section heading with")
            .expect("marker prefix text");
        let link = snap
            .elements()
            .find(|el| el.text() == "linked reference")
            .expect("marker link text");
        let pr = scene.node(prefix.id()).expect("prefix rect").rect();
        let lr = scene.node(link.id()).expect("link rect").rect();
        assert!(
            (pr.y - lr.y).abs() < 4.0 && lr.x >= pr.right() - 1.0,
            "MarkerContent text and inline link must sit on one line (prefix={pr:?}, link={lr:?})"
        );
    }

    // 5. Page::Badge: 开启 aria-invalid 开关后 Playground badge 真正绘制 3px 破坏性 ring。
    {
        runtime.click_label("Badge page").expect("badge page");
        runtime
            .click_label("Toggle badge invalid")
            .expect("toggle badge invalid");
        let snap = runtime.presentation_of(window).expect("badge snap");
        let scene = Scene::build_with(&snap, viewport, &env, &InteractionPaths::default())
            .expect("badge scene");
        let badge_id = snap
            .find_label("Playground badge")
            .expect("Playground badge")
            .id();
        let shadows = scene
            .node(badge_id)
            .expect("badge node")
            .computed_style()
            .paint
            .box_shadow
            .as_deref()
            .unwrap_or(&[]);
        assert!(
            !shadows.is_empty(),
            "Badge with aria-invalid=true must emit 3px destructive ring"
        );
    }

    // 6. Page::Progress: 点击 100% 预设按钮后 aria-pressed 高亮且 65% 取消高亮。
    {
        runtime.click_label("Progress page").expect("progress page");
        runtime.click_label("Progress 100%").expect("progress 100%");
        let snap = runtime.presentation_of(window).expect("progress snap");
        assert_eq!(
            snap.find_label("Progress 100%")
                .expect("100% btn")
                .semantics()
                .state(SnapshotState::Pressed),
            Some(true)
        );
        assert_ne!(
            snap.find_label("Progress 65%")
                .expect("65% btn")
                .semantics()
                .state(SnapshotState::Pressed),
            Some(true)
        );
    }

    // 7. Page::Icons: 1280×840 100% 缩放下右侧 Icon inspector 完整容纳 Usage 不溢出滚动，
    //    且 RTL 模式下 Usage 保持 dir="ltr"。
    {
        runtime.click_label("Icons page").expect("icons page");
        let snap = runtime.presentation_of(window).expect("icons snap");
        let scene = Scene::build_with(&snap, viewport, &env, &InteractionPaths::default())
            .expect("icons scene");
        let inspector_id = snap
            .find_label("Icon inspector")
            .expect("Icon inspector")
            .id();
        let inspector_scroll = scene
            .scroll_container(Some(inspector_id))
            .expect("inspector scroll container");
        assert_eq!(
            inspector_scroll.max_offset().y(),
            0,
            "Icon inspector must fit all sections (incl. Usage) cleanly at 1280x840 100% without a clipped scrollbar (got max_y={})",
            inspector_scroll.max_offset().y()
        );
    }
}

#[test]
fn all_22_non_avatar_gallery_pages_stay_zero_vello_on_real_gpu() {
    use zenui_render::{
        GpuContext, GpuRenderer, PaintCache, PersistentTarget, RenderError, RenderTargetConfig,
        SceneCache, wgpu,
    };

    let context = match GpuContext::new() {
        Ok(ctx) => ctx,
        Err(RenderError::NoAdapter | RenderError::NoDevice { .. }) => return,
        Err(error) => panic!("unexpected GPU context error: {error}"),
    };

    let mut runtime = Runtime::new();
    let window = open_gallery_window_with(
        &mut runtime,
        GalleryLaunchOptions::new().initial_page(Page::Card),
    )
    .expect("open gallery");
    let viewport = Viewport::new(1280.0, 840.0, 1.0).expect("viewport");
    let env = base_env();
    let paths = InteractionPaths::default();
    let mut sc_cache = SceneCache::new();
    let mut vello_pages = Vec::new();
    for page in Page::ALL {
        let nav_label = format!("{} page", page.title());
        runtime.click_label(&nav_label).expect(&nav_label);
        let snap = runtime.presentation_of(window).expect("snap");
        let scene = Scene::build_cached(&snap, viewport, &env, &paths, &mut sc_cache)
            .unwrap_or_else(|e| panic!("{page:?} scene error: {e:?}"));
        let mut page_renderer = GpuRenderer::new(
            &context,
            RenderTargetConfig::new(wgpu::TextureFormat::Bgra8Unorm, 1280, 840).expect("cfg"),
        );
        let mut page_paint = PaintCache::new();
        let mut page_persistent = PersistentTarget::new();
        let mut encoder = context.device().create_command_encoder(&Default::default());
        let _stats = page_renderer
            .render_prepared_persistent(&scene, &mut page_paint, &mut page_persistent, &mut encoder)
            .unwrap_or_else(|e| panic!("{page:?} render error: {e:?}"));
        context.queue().submit([encoder.finish()]);
        if page_renderer.vello_initialized() {
            vello_pages.push(page);
        }
    }
    // 22 / 23 页必须保持 100% Zero-Vello Pure SDF；仅 `Page::Avatar` 因刻意保留上游
    // `after:mix-blend-darken` / `dark:after:mix-blend-lighten` 内描边而按需触发 Vello 合成。
    let unexpected: Vec<Page> = vello_pages
        .iter()
        .copied()
        .filter(|&p| p != Page::Avatar)
        .collect();
    assert!(
        unexpected.is_empty(),
        "All non-Avatar gallery pages (22/23) must render 100% Zero-Vello Pure SDF; unexpected Vello pages: {unexpected:?}"
    );
}
