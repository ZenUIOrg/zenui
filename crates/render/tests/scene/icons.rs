#![allow(unused_braces)]

//! 验收：`icon` 叶节点的编译期字形、布局、绘制输入、RTL 自动镜像与 `mirror={false}`、注册表覆盖与辅助功能语义。

use zenui::prelude::*;
use zenui::style::theme::Theme;
use zenui::style::token::ColorToken;
use zenui::style::vocabulary::Role;
use zenui_presentation::{
    NodeRef, PresentationDelta, PresentationSnapshot, SnapshotAction, SnapshotActions,
    SnapshotAttr, SnapshotSemantics, SnapshotValue,
};
use zenui_render::{
    IconCommand, IconElement, IconFlags, IconGlyph, IconPath, IconRegistry, IconShape,
    InteractionPaths, PaintCache, Point as ScenePoint, ResolvedIconGlyph, Scene, SceneCache,
    SceneEnv, SceneError, Viewport, Visual, accessibility,
};

fn viewport() -> Viewport {
    Viewport::new(400.0, 300.0, 1.0).expect("viewport")
}

fn node(slot: u32) -> NodeId {
    NodeId::mint(1, NodeRef::new(slot, 1).expect("a nonzero generation"))
}

fn classes(text: &'static str) -> StyleSet {
    crate::tw_fixture::style_set(text)
}

fn element(
    slot: u32,
    tag: &'static str,
    attrs: Vec<SnapshotAttr>,
    styles: StyleSet,
    semantics: SnapshotSemantics,
    children: Vec<SnapshotNode>,
) -> SnapshotNode {
    SnapshotNode::Element(
        SnapshotElement::new(node(slot), tag, attrs, None, semantics, children)
            .with_style_set(styles),
    )
}

fn name_attr(name: &str) -> SnapshotAttr {
    SnapshotAttr::new("name", SnapshotValue::text(name.to_owned()))
}

fn glyph_attr(glyph: IconGlyph) -> SnapshotAttr {
    SnapshotAttr::new("glyph", SnapshotValue::Icon(glyph))
}

fn icon(
    slot: u32,
    name: Option<&str>,
    styles: StyleSet,
    semantics: SnapshotSemantics,
) -> SnapshotNode {
    let attrs = name.map(name_attr).into_iter().collect();
    element(slot, "icon", attrs, styles, semantics, Vec::new())
}

fn glyph_icon(
    slot: u32,
    glyph: IconGlyph,
    styles: StyleSet,
    semantics: SnapshotSemantics,
) -> SnapshotNode {
    element(
        slot,
        "icon",
        vec![glyph_attr(glyph)],
        styles,
        semantics,
        Vec::new(),
    )
}

fn view(children: Vec<SnapshotNode>) -> SnapshotNode {
    element(
        1,
        "view",
        Vec::new(),
        StyleSet::EMPTY,
        SnapshotSemantics::default(),
        children,
    )
}

fn snapshot(revision: u64, roots: Vec<SnapshotNode>) -> PresentationSnapshot {
    PresentationSnapshot::new(roots, None, Appearance::Light, Vec::new(), revision)
}

fn build(snapshot: &PresentationSnapshot, env: &SceneEnv) -> Result<Scene, SceneError> {
    Scene::build_with(snapshot, viewport(), env, &InteractionPaths::default())
}

fn scene_icon(scene: &Scene, slot: u32) -> &IconElement {
    scene
        .node(node(slot))
        .expect("scene element")
        .icon()
        .expect("icon placement")
}

#[test]
fn compiled_lucide_icons_emit_visible_glyphs() {
    let samples = [
        zenui::icons::ARROW_DOWN,
        zenui::icons::CHECK,
        zenui::icons::CHEVRON_LEFT,
        zenui::icons::CHEVRON_RIGHT,
        zenui::icons::CIRCLE_CHECK,
        zenui::icons::INFO,
        zenui::icons::LOADER_2,
        zenui::icons::PANEL_LEFT,
        zenui::icons::SEARCH,
        zenui::icons::STAR,
        zenui::icons::TRIANGLE_ALERT,
        zenui::icons::X,
    ];
    for glyph in samples {
        let snapshot = snapshot(
            1,
            vec![view(vec![glyph_icon(
                2,
                glyph,
                StyleSet::EMPTY,
                SnapshotSemantics::default(),
            )])],
        );
        let scene = build(&snapshot, &SceneEnv::default()).expect("icon scene");
        let element = scene.node(node(2)).expect("icon element");
        assert_eq!(element.visual(), Visual::Icon, "{glyph:?}");
        let placement = element.icon().expect("icon placement");
        assert_eq!(placement.rect().width, 16.0, "{glyph:?}");
        assert_eq!(placement.rect().height, 16.0, "{glyph:?}");
        assert!(!placement.glyph().is_empty(), "{glyph:?}");
        assert!(
            scene.hit_test(ScenePoint::new(8.0, 8.0)) == Some(node(2)),
            "{glyph:?} participates in hit testing"
        );
    }
}

#[test]
fn icons_take_tokenized_size_and_text_color() {
    let snapshot = snapshot(
        1,
        vec![view(vec![
            glyph_icon(
                2,
                zenui::icons::CHECK,
                classes("w-6 h-6 text-muted-foreground"),
                SnapshotSemantics::default(),
            ),
            glyph_icon(
                3,
                zenui::icons::X,
                StyleSet::EMPTY,
                SnapshotSemantics::default(),
            ),
        ])],
    );
    let scene = build(&snapshot, &SceneEnv::default()).expect("icon scene");
    let sized = scene.node(node(2)).expect("sized icon");
    assert_eq!(sized.rect().width, 24.0);
    assert_eq!(sized.rect().height, 24.0);
    assert_eq!(
        sized.resolved_style().text_color(),
        Some(Color::Literal(
            Theme::light()
                .color(ColorToken::MutedForeground)
                .expect("the light theme covers the muted foreground")
        )),
        "text-muted resolves through the theme"
    );
    let default = scene.node(node(3)).expect("default icon");
    assert_eq!(default.rect().width, 16.0);
    assert_eq!(default.resolved_style().text_color(), None);
}

#[test]
fn icon_stroke_uses_border_width_tokens_and_defaults_to_two_design_units() {
    let snapshot = snapshot(
        1,
        vec![view(vec![
            glyph_icon(
                2,
                zenui::icons::CHECK,
                classes("stroke-2 w-4 h-4"),
                SnapshotSemantics::default(),
            ),
            glyph_icon(
                3,
                zenui::icons::X,
                StyleSet::EMPTY,
                SnapshotSemantics::default(),
            ),
            glyph_icon(
                4,
                zenui::icons::MINUS,
                classes("stroke-0"),
                SnapshotSemantics::default(),
            ),
        ])],
    );
    let scene = build(&snapshot, &SceneEnv::default()).expect("icon scene");
    assert_eq!(scene_icon(&scene, 2).stroke(), 2.0);
    assert_eq!(scene_icon(&scene, 2).stroke_width(), 2.0 * 16.0 / 24.0);
    assert_eq!(scene_icon(&scene, 3).stroke(), 2.0, "the default stroke");
    assert_eq!(scene_icon(&scene, 4).stroke(), 0.0);
}

#[test]
fn custom_registry_entries_resolve_by_stable_name_and_shadow_named_glyphs() {
    let custom = IconShape::new([IconPath::filled([
        IconCommand::move_to(3.0, 3.0),
        IconCommand::line_to(21.0, 3.0),
        IconCommand::line_to(12.0, 21.0),
        IconCommand::Close,
    ])]);
    let shadow = IconShape::new([IconPath::stroked([IconCommand::move_to(1.0, 1.0)])]);
    let registry = IconRegistry::new()
        .with("app-mark", custom.clone())
        .with("check", shadow.clone());
    let env = SceneEnv::default().with_icons(registry);
    let snapshot = snapshot(
        1,
        vec![view(vec![
            icon(
                2,
                Some("app-mark"),
                StyleSet::EMPTY,
                SnapshotSemantics::default(),
            ),
            glyph_icon(
                3,
                zenui::icons::CHECK,
                StyleSet::EMPTY,
                SnapshotSemantics::default(),
            ),
            glyph_icon(
                4,
                zenui::icons::STAR,
                StyleSet::EMPTY,
                SnapshotSemantics::default(),
            ),
        ])],
    );
    let scene = build(&snapshot, &env).expect("registered icons resolve");
    assert_eq!(
        scene_icon(&scene, 2).glyph(),
        &ResolvedIconGlyph::from(custom)
    );
    assert_eq!(
        scene_icon(&scene, 3).glyph(),
        &ResolvedIconGlyph::from(shadow)
    );
    assert_eq!(
        scene_icon(&scene, 4).glyph(),
        &ResolvedIconGlyph::Static(zenui::icons::STAR),
        "unshadowed compiled glyphs remain resolvable"
    );

    let mut cache = SceneCache::new();
    let first = Scene::build_cached(
        &snapshot,
        viewport(),
        &env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("first build");
    let second = Scene::build_cached(
        &snapshot,
        viewport(),
        &env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("registry identity keeps the retained build");
    assert_eq!(
        second.layout_stats().full_rebuilds(),
        0,
        "the registry is stable across builds"
    );
    assert_eq!(
        scene_icon(&first, 2).glyph(),
        scene_icon(&second, 2).glyph()
    );
}

#[test]
fn missing_and_unknown_icon_names_are_explicit_errors() {
    let missing = snapshot(
        1,
        vec![view(vec![icon(
            2,
            None,
            StyleSet::EMPTY,
            SnapshotSemantics::default(),
        )])],
    );
    assert_eq!(
        build(&missing, &SceneEnv::default()).expect_err("missing name"),
        SceneError::MissingIconName { node: node(2) }
    );

    let empty = snapshot(
        1,
        vec![view(vec![icon(
            2,
            Some(""),
            StyleSet::EMPTY,
            SnapshotSemantics::default(),
        )])],
    );
    assert_eq!(
        build(&empty, &SceneEnv::default()).expect_err("empty name"),
        SceneError::MissingIconName { node: node(2) }
    );

    let unknown = snapshot(
        1,
        vec![view(vec![icon(
            2,
            Some("app-missing"),
            StyleSet::EMPTY,
            SnapshotSemantics::default(),
        )])],
    );
    assert_eq!(
        build(&unknown, &SceneEnv::default()).expect_err("unknown name"),
        SceneError::UnknownIcon {
            node: node(2),
            name: String::from("app-missing"),
        }
    );

    let child = snapshot(
        1,
        vec![view(vec![element(
            2,
            "icon",
            vec![glyph_attr(zenui::icons::CHECK)],
            StyleSet::EMPTY,
            SnapshotSemantics::default(),
            vec![element(
                3,
                "view",
                Vec::new(),
                StyleSet::EMPTY,
                SnapshotSemantics::default(),
                Vec::new(),
            )],
        )])],
    );
    assert!(
        matches!(
            build(&child, &SceneEnv::default()).expect_err("children"),
            SceneError::UnsupportedContent { .. }
        ),
        "icon is a leaf intrinsic"
    );
}

#[test]
fn decorative_icons_stay_out_of_the_accessibility_tree() {
    let mut actions = SnapshotActions::default();
    actions.insert(SnapshotAction::Click);
    let snapshot = snapshot(
        1,
        vec![view(vec![
            glyph_icon(
                2,
                zenui::icons::X,
                StyleSet::EMPTY,
                SnapshotSemantics::default(),
            ),
            glyph_icon(
                3,
                zenui::icons::SEARCH,
                StyleSet::EMPTY,
                SnapshotSemantics::default().with_label("Search"),
            ),
            glyph_icon(
                4,
                zenui::icons::PLUS,
                StyleSet::EMPTY,
                SnapshotSemantics::default().with_role(Role::Button),
            ),
            glyph_icon(
                5,
                zenui::icons::MENU,
                StyleSet::EMPTY,
                SnapshotSemantics::new(false, actions),
            ),
        ])],
    );
    let scene = build(&snapshot, &SceneEnv::default()).expect("icon scene");
    let tree = accessibility::build(&snapshot, &scene, "Icons", true);
    assert!(tree.node(node(2)).is_none(), "a decorative icon is skipped");
    let labeled = tree.node(node(3)).expect("labeled icon");
    assert_eq!(labeled.control_type(), zenui_render::ControlType::Image);
    assert_eq!(labeled.name(), "Search");
    assert_eq!(
        tree.node(node(4)).expect("role icon").control_type(),
        zenui_render::ControlType::Button,
        "an explicit role wins"
    );
    assert_eq!(
        tree.node(node(5)).expect("interactive icon").control_type(),
        zenui_render::ControlType::Image,
        "an action keeps the node so assistive tech can find it"
    );
    assert_eq!(
        tree.node_count(),
        5,
        "window root, the container and three promoted icons"
    );
}

#[test]
fn changing_an_icon_rebuilds_only_its_paint_record() {
    let first = snapshot(
        1,
        vec![view(vec![
            glyph_icon(
                2,
                zenui::icons::CHECK,
                StyleSet::EMPTY,
                SnapshotSemantics::default(),
            ),
            glyph_icon(
                3,
                zenui::icons::X,
                StyleSet::EMPTY,
                SnapshotSemantics::default(),
            ),
        ])],
    );
    let second = snapshot(
        2,
        vec![view(vec![
            glyph_icon(
                2,
                zenui::icons::MENU,
                StyleSet::EMPTY,
                SnapshotSemantics::default(),
            ),
            glyph_icon(
                3,
                zenui::icons::X,
                StyleSet::EMPTY,
                SnapshotSemantics::default(),
            ),
        ])],
    );
    let delta = PresentationDelta::from_build(
        1,
        2,
        vec![node(2).presentation_key()],
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        false,
        false,
        false,
    );
    let mut cache = SceneCache::new();
    let mut paint = PaintCache::new();
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();

    let applied =
        Scene::build_cached(&first, viewport(), &env, &paths, &mut cache).expect("first scene");
    paint.prepare(&applied);
    paint.commit();

    let changed =
        Scene::build_cached_with_delta(&second, Some(&delta), viewport(), &env, &paths, &mut cache)
            .expect("changed scene");
    assert_eq!(changed.layout_stats().full_rebuilds(), 0);
    let stats = paint.prepare(&changed);
    assert_eq!(stats.elements_rebuilt(), 1, "only the changed icon record");
    let rect = changed.node(node(2)).expect("icon").rect();
    assert!(
        stats.damage().intersects(rect),
        "damage covers the changed icon: {:?}",
        stats.damage().rects()
    );

    paint.commit();
    let third = snapshot(
        3,
        vec![view(vec![
            glyph_icon(
                2,
                zenui::icons::MENU,
                StyleSet::EMPTY,
                SnapshotSemantics::default(),
            ),
            glyph_icon(
                3,
                zenui::icons::X,
                StyleSet::EMPTY,
                SnapshotSemantics::default(),
            ),
        ])],
    );
    let unchanged = Scene::build_cached_with_delta(
        &third,
        Some(&PresentationDelta::from_build(
            2,
            3,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            false,
            false,
            false,
        )),
        viewport(),
        &env,
        &paths,
        &mut cache,
    )
    .expect("unchanged scene");
    let stats = paint.prepare(&unchanged);
    assert_eq!(stats.elements_rebuilt(), 0);
    assert!(stats.damage().is_empty());
}

#[test]
fn tailwind_lucide_required_icons_size_stroke_and_rtl_auto_mirror_work_end_to_end() {
    let custom_svg = IconShape::from_svg_paths(["M4 12h16", "M12 4v16"]).expect("custom svg");
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view class="flex flex-row flex-wrap gap-2">
                <icon aria:label="arrow-down" glyph={zenui::icons::ARROW_DOWN} class="size-6 stroke-2 text-primary" />
                <icon aria:label="check" glyph={zenui::icons::CHECK} class="size-6 stroke-2" />
                <icon aria:label="chevron-down" glyph={zenui::icons::CHEVRON_DOWN} class="size-6" />
                <icon aria:label="chevron-left" glyph={zenui::icons::CHEVRON_LEFT} class="size-6" />
                <icon aria:label="chevron-right" glyph={zenui::icons::CHEVRON_RIGHT} class="size-6" />
                <icon aria:label="chevron-up" glyph={zenui::icons::CHEVRON_UP} class="size-6" />
                <icon aria:label="circle-check" glyph={zenui::icons::CIRCLE_CHECK} class="size-6" />
                <icon aria:label="copy" glyph={zenui::icons::COPY} class="size-6" />
                <icon aria:label="info" glyph={zenui::icons::INFO} class="size-6 stroke-[1.5]" />
                <icon aria:label="loader-2" glyph={zenui::icons::LOADER_2} class="size-6" />
                <icon aria:label="minus" glyph={zenui::icons::MINUS} class="size-6 stroke-0" />
                <icon aria:label="more-horizontal" glyph={zenui::icons::MORE_HORIZONTAL} class="size-6" />
                <icon aria:label="octagon-x" glyph={zenui::icons::OCTAGON_X} class="size-6" />
                <icon aria:label="panel-left" glyph={zenui::icons::PANEL_LEFT} class="size-6" />
                <icon aria:label="panel-left-no-mirror" glyph={zenui::icons::PANEL_LEFT} mirror={false} class="size-6" />
                <icon aria:label="panel-left-css-flip" glyph={zenui::icons::PANEL_LEFT} class="size-6 rtl:-scale-x-100" />
                <icon aria:label="search" glyph={zenui::icons::SEARCH} class="size-6" />
                <icon aria:label="triangle-alert" glyph={zenui::icons::TRIANGLE_ALERT} class="size-6" />
                <icon aria:label="x" glyph={zenui::icons::X} class="size-6" />
                <icon aria:label="custom-svg" name="custom-svg-cross" class="size-5" />
            </view>
        }
    })
    .expect("mount Tailwind lucide icons");
    let snap = rt.presentation().expect("snapshot");
    let env_ltr = SceneEnv::default()
        .with_icons(IconRegistry::new().with("custom-svg-cross", custom_svg.clone()));
    let env_rtl = env_ltr.clone().with_direction(Direction::Rtl);
    let ltr = build(&snap, &env_ltr).expect("LTR Tailwind icon scene");
    let rtl = build(&snap, &env_rtl).expect("RTL Tailwind icon scene");

    let by_label = |lbl: &str| snap.find_label(lbl).unwrap_or_else(|| panic!("{lbl}")).id();

    for lbl in [
        "arrow-down",
        "check",
        "chevron-down",
        "chevron-left",
        "chevron-right",
        "chevron-up",
        "circle-check",
        "copy",
        "info",
        "loader-2",
        "minus",
        "more-horizontal",
        "octagon-x",
        "panel-left",
        "search",
        "triangle-alert",
        "x",
    ] {
        let el = ltr.node(by_label(lbl)).unwrap_or_else(|| panic!("{lbl}"));
        let placed = el.icon().expect("icon placement");
        assert_eq!(placed.rect().width, 24.0, "{lbl}");
        assert_eq!(placed.rect().height, 24.0, "{lbl}");
        assert!(!placed.glyph().is_empty(), "{lbl}");
    }
    assert_eq!(
        ltr.node(by_label("info"))
            .expect("info")
            .icon()
            .expect("info")
            .stroke(),
        1.5,
        "Tailwind arbitrary stroke-[1.5] drives icon stroke width"
    );
    assert_eq!(
        ltr.node(by_label("minus"))
            .expect("minus")
            .icon()
            .expect("minus")
            .stroke(),
        0.0,
        "Tailwind stroke-0 disables icon stroke"
    );
    assert_eq!(
        ltr.node(by_label("custom-svg"))
            .expect("custom")
            .icon()
            .expect("custom")
            .glyph(),
        &ResolvedIconGlyph::from(custom_svg)
    );
    assert_eq!(
        ltr.node(by_label("custom-svg"))
            .expect("custom")
            .rect()
            .width,
        20.0,
        "size-5 resolves to 20px"
    );

    // 方向性图标自带 `IconFlags::RTL_MIRROR` 自动镜像语义（不污染节点世界变换矩阵）；
    // `<icon mirror={false} />` 显式关闭自动镜像；叠加 `rtl:-scale-x-100` 时世界矩阵行列式 < 0 避免二次翻转。
    for lbl in ["chevron-left", "chevron-right", "panel-left"] {
        let rtl_el = rtl.node(by_label(lbl)).expect(lbl);
        let placed = rtl_el.icon().expect("icon");
        assert!(placed.flags().contains(IconFlags::RTL_MIRROR), "{lbl}");
        assert!(!placed.mirror_opt_out(), "{lbl}");
        assert!(
            (rtl_el.world_transform_components()[0] - 1.0).abs() < 1e-4,
            "{lbl} auto-mirror runs at icon paint time without negating layout transform"
        );
    }
    assert!(
        rtl.node(by_label("panel-left-no-mirror"))
            .expect("no-mirror")
            .icon()
            .expect("icon")
            .mirror_opt_out(),
        "mirror={{false}} opts out of RTL auto-mirror"
    );
    let css_flip_rtl = rtl
        .node(by_label("panel-left-css-flip"))
        .expect("panel-left-css-flip")
        .world_transform_components();
    assert!(
        (css_flip_rtl[0] + 1.0).abs() < 1e-4,
        "explicit rtl:-scale-x-100 flips world transform (det < 0 suppresses double-flip)"
    );
}

#[test]
fn versioned_icon_and_image_registries_patch_across_refresh_and_delta_paths() {
    use zenui_render::{ImageAsset, ImageInfo, ImageRegistry};

    let mark_a = IconShape::from_svg_path("M4 12h16").expect("mark a");
    let mark_b = IconShape::from_svg_path("M12 4v16").expect("mark b");
    let img_16_a = ImageAsset::from_pixels(
        ImageInfo::new(16, 16).expect("info"),
        [255, 0, 0, 255].repeat(16 * 16),
    )
    .expect("img 16 a");
    let img_16_b = ImageAsset::from_pixels(
        ImageInfo::new(16, 16).expect("info"),
        [0, 255, 0, 255].repeat(16 * 16),
    )
    .expect("img 16 b");
    let img_32 = ImageAsset::from_pixels(
        ImageInfo::new(32, 24).expect("info"),
        [0, 0, 255, 255].repeat(32 * 24),
    )
    .expect("img 32");

    let snap1 = snapshot(
        1,
        vec![view(vec![
            icon(
                2,
                Some("brand"),
                StyleSet::EMPTY,
                SnapshotSemantics::default(),
            ),
            element(
                3,
                "image",
                vec![name_attr("hero")],
                StyleSet::EMPTY,
                SnapshotSemantics::default(),
                Vec::new(),
            ),
            element(
                4,
                "view",
                Vec::new(),
                StyleSet::EMPTY,
                SnapshotSemantics::default(),
                Vec::new(),
            ),
        ])],
    );

    let env1 = SceneEnv::default()
        .with_icons(IconRegistry::new().with("brand", mark_a.clone()))
        .with_images(ImageRegistry::new().with("hero", img_16_a.clone()));
    let paths = InteractionPaths::default();
    let mut cache = SceneCache::new();
    let s1 = Scene::build_cached(&snap1, viewport(), &env1, &paths, &mut cache).expect("s1");
    assert_eq!(scene_icon(&s1, 2).glyph(), &ResolvedIconGlyph::from(mark_a));
    assert_eq!(s1.node(node(3)).expect("img").rect().width, 16.0);
    assert_eq!(s1.cache_key().icons_version(), env1.icons().version());
    assert_eq!(s1.cache_key().images_version(), env1.images().version());

    // 1. Entrypoint 1 (`refresh_styles`): icon-only override does 0 layout & 0 cascade!
    let env2 = env1
        .clone()
        .with_icons(IconRegistry::new().with("brand", mark_b.clone()));
    let s2 = Scene::build_cached(&snap1, viewport(), &env2, &paths, &mut cache).expect("s2");
    assert_eq!(s2.layout_stats().full_rebuilds(), 0);
    assert_eq!(s2.layout_stats().nodes_recomputed(), 0);
    assert_eq!(s2.layout_stats().styles_resolved(), 0);
    assert_eq!(
        scene_icon(&s2, 2).glyph(),
        &ResolvedIconGlyph::from(mark_b.clone())
    );
    assert_eq!(s2.cache_key().icons_version(), env2.icons().version());

    // 2. Entrypoint 1 (`refresh_styles`): same-size image swap does 0 layout & 0 cascade!
    let env3 = env2
        .clone()
        .with_images(ImageRegistry::new().with("hero", img_16_b.clone()));
    let s3 = Scene::build_cached(&snap1, viewport(), &env3, &paths, &mut cache).expect("s3");
    assert_eq!(s3.layout_stats().full_rebuilds(), 0);
    assert_eq!(s3.layout_stats().nodes_recomputed(), 0);
    assert_eq!(s3.layout_stats().styles_resolved(), 0);
    assert_eq!(
        s3.node(node(3))
            .expect("img")
            .image()
            .expect("placed")
            .handle(),
        Some(img_16_b.handle())
    );

    // 3. Entrypoint 2 (`try_apply_fast_diff` non-topology): unrelated delta + simultaneous registry update must NOT drop!
    let snap2 = snapshot(
        2,
        vec![view(vec![
            icon(
                2,
                Some("brand"),
                StyleSet::EMPTY,
                SnapshotSemantics::default(),
            ),
            element(
                3,
                "image",
                vec![name_attr("hero")],
                StyleSet::EMPTY,
                SnapshotSemantics::default(),
                Vec::new(),
            ),
            element(
                4,
                "view",
                vec![SnapshotAttr::new(
                    "data-probe",
                    SnapshotValue::static_text("touched"),
                )],
                StyleSet::EMPTY,
                SnapshotSemantics::default(),
                Vec::new(),
            ),
        ])],
    );
    let delta12 = PresentationDelta::from_build(
        1,
        2,
        vec![node(4).presentation_key()],
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        false,
        false,
        false,
    );
    let env4 = env3
        .clone()
        .with_images(ImageRegistry::new().with("hero", img_32.clone()));
    let s4 = Scene::build_cached_with_delta(
        &snap2,
        Some(&delta12),
        viewport(),
        &env4,
        &paths,
        &mut cache,
    )
    .expect("s4");
    assert_eq!(s4.layout_stats().full_rebuilds(), 0);
    let img4 = s4.node(node(3)).expect("img4");
    assert_eq!(
        img4.rect().width,
        32.0,
        "resized image routed through element_layout updates intrinsic width on delta frame"
    );
    assert_eq!(img4.rect().height, 24.0);
    assert_eq!(
        img4.image().expect("placed4").handle(),
        Some(img_32.handle())
    );
}
