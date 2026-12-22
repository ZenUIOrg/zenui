#![allow(unused_braces)]

//! 验收：`icon` 叶节点的词汇、布局、绘制输入、方向、注册表与辅助功能语义。

use zenui::prelude::*;
use zenui::style::StyleList;
use zenui::style::theme::Theme;
use zenui::style::token::ColorToken;
use zenui::style::vocabulary::Role;
use zenui_presentation::{
    NodeRef, PresentationDelta, PresentationSnapshot, SnapshotAction, SnapshotActions,
    SnapshotAttr, SnapshotSemantics, SnapshotValue,
};
use zenui_render::{
    BuiltinIcon, IconCommand, IconElement, IconPath, IconPoint, IconRegistry, IconShape,
    InteractionPaths, PaintCache, Point as ScenePoint, Scene, SceneCache, SceneEnv, SceneError,
    Viewport, Visual, accessibility,
};

fn viewport() -> Viewport {
    Viewport::new(400.0, 300.0, 1.0).expect("viewport")
}

fn node(slot: u32) -> NodeId {
    NodeId::mint(1, NodeRef::new(slot, 1).expect("a nonzero generation"))
}

fn classes(text: &'static str) -> Vec<StyleDeclaration> {
    zenui::style::parse_class_literal(text).expect("registered class tokens")
}

fn element(
    slot: u32,
    tag: &'static str,
    attrs: Vec<SnapshotAttr>,
    styles: Vec<StyleDeclaration>,
    semantics: SnapshotSemantics,
    children: Vec<SnapshotNode>,
) -> SnapshotNode {
    SnapshotNode::Element(SnapshotElement::new(
        node(slot),
        tag,
        attrs,
        StyleList::from_vec(styles),
        None,
        semantics,
        children,
    ))
}

fn name_attr(name: &str) -> SnapshotAttr {
    SnapshotAttr::new("name", SnapshotValue::Text(name.to_owned()))
}

fn icon(
    slot: u32,
    name: Option<&str>,
    styles: Vec<StyleDeclaration>,
    semantics: SnapshotSemantics,
) -> SnapshotNode {
    let attrs = name.map(name_attr).into_iter().collect();
    element(slot, "icon", attrs, styles, semantics, Vec::new())
}

fn view(children: Vec<SnapshotNode>) -> SnapshotNode {
    element(
        1,
        "view",
        Vec::new(),
        Vec::new(),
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
fn every_builtin_icon_emits_a_visible_glyph() {
    for builtin in BuiltinIcon::ALL {
        let snapshot = snapshot(
            1,
            vec![view(vec![icon(
                2,
                Some(builtin.name()),
                Vec::new(),
                SnapshotSemantics::default(),
            )])],
        );
        let scene = build(&snapshot, &SceneEnv::default()).expect("icon scene");
        let element = scene.node(node(2)).expect("icon element");
        assert_eq!(element.visual(), Visual::Icon, "{}", builtin.name());
        let placement = element.icon().expect("icon placement");
        assert_eq!(placement.rect().width, 16.0, "{}", builtin.name());
        assert_eq!(placement.rect().height, 16.0, "{}", builtin.name());
        assert!(!placement.shape().is_empty(), "{}", builtin.name());
        assert!(!placement.mirrored());
        assert!(
            scene.hit_test(ScenePoint::new(8.0, 8.0)) == Some(node(2)),
            "{} participates in hit testing",
            builtin.name()
        );
    }
}

#[test]
fn icons_take_tokenized_size_and_text_color() {
    let snapshot = snapshot(
        1,
        vec![view(vec![
            icon(
                2,
                Some("check"),
                classes("w-6 h-6 text-muted"),
                SnapshotSemantics::default(),
            ),
            icon(3, Some("x"), Vec::new(), SnapshotSemantics::default()),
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
            icon(
                2,
                Some("check"),
                classes("stroke-2 w-4 h-4"),
                SnapshotSemantics::default(),
            ),
            icon(3, Some("x"), Vec::new(), SnapshotSemantics::default()),
            icon(
                4,
                Some("minus"),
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
fn directional_icons_mirror_only_with_the_explicit_marker() {
    let snapshot = snapshot(
        1,
        vec![view(vec![
            icon(
                2,
                Some("chevron-left"),
                classes("mirror-rtl"),
                SnapshotSemantics::default(),
            ),
            icon(
                3,
                Some("chevron-left"),
                Vec::new(),
                SnapshotSemantics::default(),
            ),
        ])],
    );
    let ltr = build(&snapshot, &SceneEnv::default()).expect("LTR scene");
    let rtl = build(
        &snapshot,
        &SceneEnv::default().with_direction(Direction::Rtl),
    )
    .expect("RTL scene");
    assert!(!scene_icon(&ltr, 2).mirrored());
    assert!(scene_icon(&rtl, 2).mirrored());
    assert!(!scene_icon(&rtl, 3).mirrored(), "the marker is opt-in");

    let probe = IconPoint::new(0.0, 6.0);
    let plain = scene_icon(&ltr, 2).point(probe);
    let mirrored = scene_icon(&rtl, 2).point(probe);
    assert_eq!(plain.x, scene_icon(&ltr, 2).rect().x);
    assert_eq!(mirrored.x, scene_icon(&rtl, 2).rect().right());
    assert_eq!(plain.y, mirrored.y, "mirroring is horizontal only");
    assert_eq!(
        scene_icon(&ltr, 2).rect().width,
        scene_icon(&rtl, 2).rect().width,
        "mirroring is a paint flag, not a size change"
    );
    assert_eq!(
        scene_icon(&ltr, 2).rect().height,
        scene_icon(&rtl, 2).rect().height,
        "mirroring is a paint flag, not a size change"
    );
}

#[test]
fn custom_registry_entries_resolve_by_stable_name_and_shadow_builtins() {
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
                Vec::new(),
                SnapshotSemantics::default(),
            ),
            icon(3, Some("check"), Vec::new(), SnapshotSemantics::default()),
            icon(4, Some("star"), Vec::new(), SnapshotSemantics::default()),
        ])],
    );
    let scene = build(&snapshot, &env).expect("registered icons resolve");
    assert_eq!(scene_icon(&scene, 2).shape(), &custom);
    assert_eq!(scene_icon(&scene, 3).shape(), &shadow);
    assert_eq!(
        scene_icon(&scene, 4).shape(),
        &BuiltinIcon::Star.shape(),
        "unshadowed builtins remain resolvable"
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
        scene_icon(&first, 2).shape(),
        scene_icon(&second, 2).shape()
    );
}

#[test]
fn missing_and_unknown_icon_names_are_explicit_errors() {
    let missing = snapshot(
        1,
        vec![view(vec![icon(
            2,
            None,
            Vec::new(),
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
            Vec::new(),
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
            Vec::new(),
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
            vec![name_attr("check")],
            Vec::new(),
            SnapshotSemantics::default(),
            vec![element(
                3,
                "view",
                Vec::new(),
                Vec::new(),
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
            icon(2, Some("x"), Vec::new(), SnapshotSemantics::default()),
            icon(
                3,
                Some("search"),
                Vec::new(),
                SnapshotSemantics::default().with_label("Search"),
            ),
            icon(
                4,
                Some("plus"),
                Vec::new(),
                SnapshotSemantics::default().with_role(Role::Button),
            ),
            icon(
                5,
                Some("menu"),
                Vec::new(),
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
            icon(2, Some("check"), Vec::new(), SnapshotSemantics::default()),
            icon(3, Some("x"), Vec::new(), SnapshotSemantics::default()),
        ])],
    );
    let second = snapshot(
        2,
        vec![view(vec![
            icon(2, Some("menu"), Vec::new(), SnapshotSemantics::default()),
            icon(3, Some("x"), Vec::new(), SnapshotSemantics::default()),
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
            icon(2, Some("menu"), Vec::new(), SnapshotSemantics::default()),
            icon(3, Some("x"), Vec::new(), SnapshotSemantics::default()),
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
fn tailwind_lucide_required_icons_size_stroke_and_rtl_scale_x_work_end_to_end() {
    let custom_svg = IconShape::from_svg_paths(["M4 12h16", "M12 4v16"]).expect("custom svg");
    let mut rt = Runtime::new();
    rt.mount(|| {
        view! {
            <view class="flex flex-row flex-wrap gap-2">
                <icon aria:label="arrow-down" name="arrow-down" class="size-6 stroke-2 text-primary" />
                <icon aria:label="check" name="check" class="size-6 stroke-2" />
                <icon aria:label="chevron-down" name="chevron-down" class="size-6" />
                <icon aria:label="chevron-left" name="chevron-left" class="size-6 rtl:-scale-x-100" />
                <icon aria:label="chevron-right" name="chevron-right" class="size-6 rtl:-scale-x-100" />
                <icon aria:label="chevron-up" name="chevron-up" class="size-6" />
                <icon aria:label="circle-check" name="circle-check" class="size-6" />
                <icon aria:label="copy" name="copy" class="size-6" />
                <icon aria:label="info" name="info" class="size-6 stroke-[1.5]" />
                <icon aria:label="loader-2" name="loader-2" class="size-6" />
                <icon aria:label="minus" name="minus" class="size-6 stroke-0" />
                <icon aria:label="more-horizontal" name="more-horizontal" class="size-6" />
                <icon aria:label="octagon-x" name="octagon-x" class="size-6" />
                <icon aria:label="panel-left" name="panel-left" class="size-6 rtl:-scale-x-100" />
                <icon aria:label="panel-left-plain" name="panel-left" class="size-6" />
                <icon aria:label="search" name="search" class="size-6" />
                <icon aria:label="triangle-alert" name="triangle-alert" class="size-6" />
                <icon aria:label="x" name="x" class="size-6" />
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
        assert!(!placed.shape().is_empty(), "{lbl}");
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
            .shape(),
        &custom_svg
    );
    assert_eq!(
        ltr.node(by_label("custom-svg"))
            .expect("custom")
            .rect()
            .width,
        20.0,
        "size-5 resolves to 20px"
    );

    // Tailwind 4.3.5 `rtl:-scale-x-100` 经 2D 变换树在 RTL 下水平翻转，LTR 下保持正向；
    // 未声明翻转类的方向性图标在 RTL 下仍保持正向（显式 opt-in）。
    for lbl in ["chevron-left", "chevron-right", "panel-left"] {
        let ltr_m = ltr
            .node(by_label(lbl))
            .expect(lbl)
            .world_transform_components();
        let rtl_m = rtl
            .node(by_label(lbl))
            .expect(lbl)
            .world_transform_components();
        assert!(
            (ltr_m[0] - 1.0).abs() < 1e-4,
            "{lbl} must stay unflipped in LTR, got {:?}",
            ltr_m
        );
        assert!(
            (rtl_m[0] + 1.0).abs() < 1e-4,
            "{lbl} with rtl:-scale-x-100 must flip horizontally in RTL, got {:?}",
            rtl_m
        );
    }
    let plain_rtl_m = rtl
        .node(by_label("panel-left-plain"))
        .expect("panel-left-plain")
        .world_transform_components();
    assert!(
        (plain_rtl_m[0] - 1.0).abs() < 1e-4,
        "panel-left without rtl:-scale-x-100 must not auto-mirror in RTL"
    );
}
