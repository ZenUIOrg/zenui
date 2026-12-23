#![allow(unused_braces)]

//! 验收：`image` 叶节点的词汇、布局、fit/对齐、占位、damage 与 UIA。

use zenui::prelude::*;
use zenui::style::ObjectFit;
use zenui::style::vocabulary::Role;
use zenui::ui::{Image, ImageOptions, ImageSource};
use zenui_presentation::{
    NodeRef, PresentationDelta, PresentationSnapshot, SnapshotAction, SnapshotActions,
    SnapshotAttr, SnapshotSemantics, SnapshotValue,
};
use zenui_render::{
    ImageAlphaMode, ImageAsset, ImageInfo, ImageRegistry, InteractionPaths, PaintCache, Point,
    Scene, SceneCache, SceneEnv, SceneError, Viewport, Visual, accessibility,
};

fn viewport() -> Viewport {
    Viewport::new(400.0, 300.0, 1.0).expect("viewport")
}

fn node(slot: u32) -> NodeId {
    NodeId::mint(1, NodeRef::new(slot, 1).expect("a nonzero generation"))
}

/// 解析两段静态 class 字面量并按顺序拼接。
fn merged_classes(base: &'static str, extra: &'static str) -> StyleSet {
    let combined = format!("{base} {extra}");
    crate::tw_fixture::style_set(&combined)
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

fn text_attr(name: &'static str, value: &str) -> SnapshotAttr {
    SnapshotAttr::new(name, SnapshotValue::Text(value.to_owned()))
}

fn image(
    slot: u32,
    name: Option<&str>,
    alt: Option<&str>,
    styles: StyleSet,
    semantics: SnapshotSemantics,
) -> SnapshotNode {
    let mut attrs = Vec::new();
    if let Some(name) = name {
        attrs.push(text_attr("name", name));
    }
    if let Some(alt) = alt {
        attrs.push(text_attr("alt", alt));
    }
    element(slot, "image", attrs, styles, semantics, Vec::new())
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

fn solid(width: u32, height: u32, rgba: [u8; 4]) -> ImageAsset {
    let pixels = (0..width * height).flat_map(|_| rgba).collect::<Vec<_>>();
    let info = ImageInfo::new(width, height)
        .expect("valid dimensions")
        .with_alpha(ImageAlphaMode::Straight);
    ImageAsset::from_pixels(info, pixels).expect("valid pixels")
}

fn registry(name: &str, asset: &ImageAsset) -> ImageRegistry {
    ImageRegistry::new().with(name, asset.clone())
}

fn build(snapshot: &PresentationSnapshot, env: &SceneEnv) -> Result<Scene, SceneError> {
    Scene::build_with(snapshot, viewport(), env, &InteractionPaths::default())
}

fn scene_image(scene: &Scene, slot: u32) -> zenui_render::ImageElement {
    scene
        .node(node(slot))
        .expect("scene element")
        .image()
        .expect("image placement")
        .clone()
}

/// 目标矩形相对内容盒左上角的偏移与尺寸。
fn relative(image: &zenui_render::ImageElement) -> (f32, f32, f32, f32) {
    let content = image.content_rect();
    let rect = image.rect();
    (
        rect.x - content.x,
        rect.y - content.y,
        rect.width,
        rect.height,
    )
}

#[test]
fn a_named_image_uses_its_intrinsic_size_and_center_contains() {
    let logo = solid(40, 20, [255, 0, 0, 255]);
    let snapshot = snapshot(
        1,
        vec![view(vec![image(
            2,
            Some("logo"),
            None,
            StyleSet::EMPTY,
            SnapshotSemantics::default(),
        )])],
    );
    let scene = build(
        &snapshot,
        &SceneEnv::default().with_images(registry("logo", &logo)),
    )
    .expect("image scene");
    let element = scene.node(node(2)).expect("image element");
    assert_eq!(element.visual(), Visual::Image);
    assert_eq!(element.rect().width, 40.0);
    assert_eq!(element.rect().height, 20.0);
    let placed = scene_image(&scene, 2);
    assert_eq!(placed.handle(), Some(logo.handle()));
    assert!(!placed.is_placeholder());
    assert_eq!(relative(&placed), (0.0, 0.0, 40.0, 20.0));
}

#[test]
fn width_and_height_classes_override_the_intrinsic_size() {
    let logo = solid(40, 20, [255, 0, 0, 255]);
    let snapshot = snapshot(
        1,
        vec![view(vec![image(
            2,
            Some("logo"),
            None,
            classes("w-20 h-10"),
            SnapshotSemantics::default(),
        )])],
    );
    let scene = build(
        &snapshot,
        &SceneEnv::default().with_images(registry("logo", &logo)),
    )
    .expect("image scene");
    let element = scene.node(node(2)).expect("image element");
    assert_eq!((element.rect().width, element.rect().height), (80.0, 40.0));
    assert_eq!(relative(&scene_image(&scene, 2)), (0.0, 0.0, 80.0, 40.0));
}

#[test]
fn fit_modes_place_the_destination_rect() {
    let dot = solid(1, 1, [255, 0, 0, 255]);
    let env = SceneEnv::default().with_images(registry("dot", &dot));
    let cases = [
        ("object-contain", (20.0, 0.0, 40.0, 40.0)),
        ("object-fill", (0.0, 0.0, 80.0, 40.0)),
        ("object-cover", (0.0, -20.0, 80.0, 80.0)),
        ("object-none", (39.5, 19.5, 1.0, 1.0)),
        ("object-scale-down", (39.5, 19.5, 1.0, 1.0)),
    ];
    for (class, expected) in cases {
        let snapshot = snapshot(
            1,
            vec![view(vec![image(
                2,
                Some("dot"),
                None,
                merged_classes("w-20 h-10", class),
                SnapshotSemantics::default(),
            )])],
        );
        let scene = build(&snapshot, &env).expect("image scene");
        let placed = scene_image(&scene, 2);
        let (x, y, width, height) = relative(&placed);
        assert!(
            (x - expected.0).abs() < 0.01
                && (y - expected.1).abs() < 0.01
                && (width - expected.2).abs() < 0.01
                && (height - expected.3).abs() < 0.01,
            "{class}: got {x} {y} {width} {height}, expected {expected:?}"
        );
    }
}

#[test]
fn object_position_aligns_logically_and_physically() {
    let dot = solid(1, 1, [255, 0, 0, 255]);
    let images = registry("dot", &dot);
    let cases = [
        ("object-left-top", Direction::Ltr, (0.0, 0.0)),
        ("object-right-bottom", Direction::Ltr, (40.0, 0.0)),
        (
            "ltr:object-left rtl:object-right",
            Direction::Ltr,
            (0.0, 0.0),
        ),
        (
            "ltr:object-left rtl:object-right",
            Direction::Rtl,
            (40.0, 0.0),
        ),
        (
            "ltr:object-right rtl:object-left",
            Direction::Rtl,
            (0.0, 0.0),
        ),
        ("object-left", Direction::Rtl, (0.0, 0.0)),
    ];
    for (class, direction, expected) in cases {
        let snapshot = snapshot(
            1,
            vec![view(vec![image(
                2,
                Some("dot"),
                None,
                merged_classes("w-20 h-10 object-contain", class),
                SnapshotSemantics::default(),
            )])],
        );
        let scene = build(
            &snapshot,
            &SceneEnv::default()
                .with_images(images.clone())
                .with_direction(direction),
        )
        .expect("image scene");
        let placed = scene_image(&scene, 2);
        let (x, y, width, height) = relative(&placed);
        assert_eq!((width, height), (40.0, 40.0), "{class} {direction:?}");
        assert!(
            (x - expected.0).abs() < 0.01,
            "{class} {direction:?}: x={x}, expected {}",
            expected.0
        );
        if expected.1 == 0.0 {
            assert!((y - expected.1).abs() < 0.01, "{class}: y={y}");
        }
    }
}

#[test]
fn a_missing_name_or_invalid_state_is_a_placeholder() {
    let logo = solid(40, 20, [255, 0, 0, 255]);
    let images = registry("logo", &logo);
    let empty = snapshot(
        1,
        vec![view(vec![image(
            2,
            None,
            None,
            classes("w-4 h-4"),
            SnapshotSemantics::default(),
        )])],
    );
    let scene =
        build(&empty, &SceneEnv::default().with_images(images.clone())).expect("placeholder scene");
    let placed = scene_image(&scene, 2);
    assert!(placed.is_placeholder());
    assert_eq!(placed.handle(), None);
    assert_eq!(relative(&placed), (0.0, 0.0, 16.0, 16.0));

    let invalid = snapshot(
        1,
        vec![view(vec![image(
            2,
            Some("logo"),
            None,
            classes("w-20 h-10"),
            SnapshotSemantics::default().with_state(SnapshotState::Invalid, true),
        )])],
    );
    let scene = build(&invalid, &SceneEnv::default().with_images(images))
        .expect("invalid placeholder scene");
    let placed = scene_image(&scene, 2);
    assert!(placed.is_placeholder());
    assert_eq!(
        placed.handle(),
        Some(logo.handle()),
        "the failed image keeps its size for a stable placeholder"
    );
    assert_eq!(relative(&placed), (0.0, 0.0, 80.0, 40.0));

    let invalid_unknown = snapshot(
        1,
        vec![view(vec![
            image(
                2,
                Some("missing"),
                None,
                StyleSet::EMPTY,
                SnapshotSemantics::default().with_state(SnapshotState::Invalid, true),
            ),
            image(3, None, None, StyleSet::EMPTY, SnapshotSemantics::default()),
        ])],
    );
    let scene = build(&invalid_unknown, &SceneEnv::default()).expect("invalid does not fail");
    assert!(scene_image(&scene, 2).is_placeholder());
    let placeholder = scene_image(&scene, 3);
    assert_eq!(
        relative(&placeholder),
        (0.0, 0.0, 64.0, 64.0),
        "an unloaded placeholder defaults to a 64x64 box"
    );
    let content = placeholder.content_rect();
    assert_eq!(
        scene.hit_test(Point::new(content.x + 4.0, content.y + 4.0)),
        Some(node(3))
    );
}

#[test]
fn an_unknown_name_is_a_build_error() {
    let snapshot = snapshot(
        1,
        vec![view(vec![image(
            2,
            Some("missing"),
            None,
            StyleSet::EMPTY,
            SnapshotSemantics::default(),
        )])],
    );
    assert_eq!(
        build(&snapshot, &SceneEnv::default()).expect_err("unknown image"),
        SceneError::UnknownImage {
            node: node(2),
            name: String::from("missing"),
        }
    );
}

#[test]
fn the_image_leaf_participates_in_hit_testing() {
    let logo = solid(8, 8, [255, 0, 0, 255]);
    let snapshot = snapshot(
        1,
        vec![view(vec![image(
            2,
            Some("logo"),
            None,
            classes("w-4 h-4"),
            SnapshotSemantics::default(),
        )])],
    );
    let scene = build(
        &snapshot,
        &SceneEnv::default().with_images(registry("logo", &logo)),
    )
    .expect("image scene");
    let rect = scene.node(node(2)).expect("image").rect();
    assert_eq!(
        scene.hit_test(Point::new(rect.x + 2.0, rect.y + 2.0)),
        Some(node(2))
    );
}

#[test]
fn uia_names_images_from_alt_and_label_and_skips_decorative_ones() {
    let logo = solid(4, 4, [255, 0, 0, 255]);
    let mut actions = SnapshotActions::default();
    actions.insert(SnapshotAction::Click);
    let snapshot = snapshot(
        1,
        vec![view(vec![
            image(
                2,
                Some("logo"),
                None,
                StyleSet::EMPTY,
                SnapshotSemantics::default(),
            ),
            image(
                3,
                Some("logo"),
                Some("A red square"),
                StyleSet::EMPTY,
                SnapshotSemantics::default(),
            ),
            image(
                4,
                Some("logo"),
                Some("ignored alt"),
                StyleSet::EMPTY,
                SnapshotSemantics::default().with_label("Chosen"),
            ),
            image(
                5,
                Some("logo"),
                None,
                StyleSet::EMPTY,
                SnapshotSemantics::new(false, actions),
            ),
            image(
                6,
                Some("logo"),
                None,
                StyleSet::EMPTY,
                SnapshotSemantics::default().with_role(Role::Presentation),
            ),
            image(7, None, None, StyleSet::EMPTY, SnapshotSemantics::default()),
            image(
                8,
                None,
                Some("Loading preview"),
                StyleSet::EMPTY,
                SnapshotSemantics::default(),
            ),
        ])],
    );
    let scene = build(
        &snapshot,
        &SceneEnv::default().with_images(registry("logo", &logo)),
    )
    .expect("image scene");
    let tree = accessibility::build(&snapshot, &scene, "Images", true);
    assert!(
        tree.node(node(2)).is_none(),
        "an alt-less image is decorative"
    );
    let alt = tree.node(node(3)).expect("alt names the image");
    assert_eq!(alt.control_type(), zenui_render::ControlType::Image);
    assert_eq!(alt.name(), "A red square");
    assert_eq!(
        tree.node(node(4)).expect("labeled image").name(),
        "Chosen",
        "label wins over alt"
    );
    assert_eq!(
        tree.node(node(5))
            .expect("interactive image")
            .control_type(),
        zenui_render::ControlType::Image,
        "an action keeps the node even without a name"
    );
    assert!(
        tree.node(node(6)).is_none(),
        "role=presentation is an explicit decorative marker"
    );
    assert!(
        tree.node(node(7)).is_none(),
        "a loading placeholder is decorative"
    );
    let placeholder = tree
        .node(node(8))
        .expect("a placeholder with alt stays in the tree");
    assert_eq!(placeholder.control_type(), zenui_render::ControlType::Image);
    assert_eq!(placeholder.name(), "Loading preview");
}

#[test]
fn changing_the_registered_image_rebuilds_only_its_paint_record() {
    let red = solid(8, 8, [255, 0, 0, 255]);
    let green = solid(8, 8, [0, 255, 0, 255]);
    let first = snapshot(
        1,
        vec![view(vec![
            image(
                2,
                Some("logo"),
                None,
                classes("w-4 h-4"),
                SnapshotSemantics::default(),
            ),
            image(
                3,
                Some("dot"),
                None,
                classes("w-4 h-4"),
                SnapshotSemantics::default(),
            ),
        ])],
    );
    let second = snapshot(
        2,
        vec![view(vec![
            image(
                2,
                Some("logo"),
                None,
                classes("w-4 h-4"),
                SnapshotSemantics::default(),
            ),
            image(
                3,
                Some("dot"),
                None,
                classes("w-4 h-4"),
                SnapshotSemantics::default(),
            ),
        ])],
    );
    let first_images = ImageRegistry::new()
        .with("logo", red.clone())
        .with("dot", green.clone());
    let second_images = ImageRegistry::new()
        .with("logo", green.clone())
        .with("dot", green);
    let env = SceneEnv::default().with_images(first_images);
    let paths = InteractionPaths::default();
    let mut cache = SceneCache::new();
    let mut paint = PaintCache::new();

    let applied = Scene::build_cached(&first, viewport(), &env, &paths, &mut cache)
        .expect("first image scene");
    paint.prepare(&applied);
    paint.commit();

    let changed_env = SceneEnv::default()
        .with_images(second_images)
        .with_env_generation(1);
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
    let changed = Scene::build_cached_with_delta(
        &second,
        Some(&delta),
        viewport(),
        &changed_env,
        &paths,
        &mut cache,
    )
    .expect("changed image scene");
    assert_eq!(changed.layout_stats().full_rebuilds(), 0);
    let stats = paint.prepare(&changed);
    assert_eq!(stats.elements_rebuilt(), 1, "only the changed image record");
    let rect = changed.node(node(2)).expect("image").rect();
    assert!(
        stats.damage().intersects(rect),
        "damage covers the changed image: {:?}",
        stats.damage().rects()
    );

    paint.commit();
    let again = paint.prepare(&changed);
    assert_eq!(again.elements_rebuilt(), 0);
    assert!(again.damage().is_empty());
}

#[test]
fn a_handle_attribute_selects_the_registered_content_identity() {
    let logo = solid(40, 20, [255, 0, 0, 255]);
    let handle = text_attr("handle", &logo.handle().id().to_string());
    let snapshot = snapshot(
        1,
        vec![view(vec![element(
            2,
            "image",
            vec![handle],
            StyleSet::EMPTY,
            SnapshotSemantics::default(),
            Vec::new(),
        )])],
    );
    let scene = build(
        &snapshot,
        &SceneEnv::default().with_images(registry("logo", &logo)),
    )
    .expect("handle image scene");
    let placed = scene_image(&scene, 2);
    assert_eq!(placed.handle(), Some(logo.handle()));
    assert!(!placed.is_placeholder());
    assert_eq!(relative(&placed), (0.0, 0.0, 40.0, 20.0));
}

#[test]
fn unknown_or_malformed_handles_are_explicit_and_invalid_keeps_a_placeholder() {
    let logo = solid(8, 8, [255, 0, 0, 255]);
    let images = registry("logo", &logo);
    let unknown = snapshot(
        1,
        vec![view(vec![element(
            2,
            "image",
            vec![text_attr("handle", "999999")],
            StyleSet::EMPTY,
            SnapshotSemantics::default(),
            Vec::new(),
        )])],
    );
    assert_eq!(
        build(&unknown, &SceneEnv::default().with_images(images.clone()))
            .expect_err("unknown handle"),
        SceneError::UnknownImageHandle {
            node: node(2),
            id: 999_999,
        }
    );

    let invalid_unknown = snapshot(
        1,
        vec![view(vec![element(
            2,
            "image",
            vec![text_attr("handle", "999999")],
            StyleSet::EMPTY,
            SnapshotSemantics::default().with_state(SnapshotState::Invalid, true),
            Vec::new(),
        )])],
    );
    let scene = build(
        &invalid_unknown,
        &SceneEnv::default().with_images(images.clone()),
    )
    .expect("a failure state does not fail the build");
    assert!(scene_image(&scene, 2).is_placeholder());

    let malformed = snapshot(
        1,
        vec![view(vec![element(
            2,
            "image",
            vec![text_attr("handle", "logo")],
            StyleSet::EMPTY,
            SnapshotSemantics::default(),
            Vec::new(),
        )])],
    );
    assert!(matches!(
        build(&malformed, &SceneEnv::default().with_images(images.clone())),
        Err(SceneError::InvalidAttributeValue {
            node,
            name: "handle",
            ..
        }) if node == self::node(2)
    ));

    let both = snapshot(
        1,
        vec![view(vec![element(
            2,
            "image",
            vec![text_attr("name", "logo"), text_attr("handle", "1")],
            StyleSet::EMPTY,
            SnapshotSemantics::default(),
            Vec::new(),
        )])],
    );
    assert!(matches!(
        build(&both, &SceneEnv::default().with_images(images)),
        Err(SceneError::InvalidAttributeValue { name: "handle", .. })
    ));
}

fn component_scene(snapshot: &PresentationSnapshot, env: &SceneEnv, scale: f32) -> Scene {
    Scene::build_with(
        snapshot,
        Viewport::new(400.0, 300.0, scale).expect("viewport"),
        env,
        &InteractionPaths::default(),
    )
    .expect("component image scene")
}

#[test]
fn the_image_component_keeps_logical_fit_geometry_at_fractional_dpi() {
    let mut runtime = Runtime::new();
    runtime
        .mount(|| {
            view! {
                <Image
                    source="logo"
                    alt="Logo"
                    options={ImageOptions::default()
                        .fit(ObjectFit::Contain)
                        .width(px(101.0))
                        .height(px(63.0))}
                />
            }
        })
        .expect("mount");
    let presenting = runtime.presentation().expect("snapshot");
    let logo = solid(40, 20, [255, 0, 0, 255]);
    let env = SceneEnv::default().with_images(registry("logo", &logo));
    let exact = component_scene(&presenting, &env, 1.0);
    let scaled = component_scene(&presenting, &env, 1.5);
    let (element, image) = exact
        .elements()
        .iter()
        .find_map(|element| element.image().map(|image| (element, image)))
        .expect("image placement");
    let (scaled_element, scaled_image) = scaled
        .elements()
        .iter()
        .find_map(|element| element.image().map(|image| (element, image)))
        .expect("image placement");
    assert_eq!(element.rect(), scaled_element.rect(), "layout is logical");
    assert_eq!(image.rect(), scaled_image.rect(), "fit is logical");
    assert_eq!(image.content_rect(), scaled_image.content_rect());
    assert_eq!(image.rect().width, 101.0);
    assert_eq!(image.rect().height, 50.5);
    assert_eq!(image.content_rect(), element.rect());
    let expected_height = image.content_rect().width / 2.0;
    assert_eq!(image.rect().height, expected_height, "contain keeps 2:1");
    assert_eq!(
        image.rect().y,
        image.content_rect().y + (image.content_rect().height - expected_height) / 2.0,
        "center placement is computed once in logical space"
    );
}

#[test]
fn the_image_component_reserves_its_box_while_loading_ready_and_failed() {
    let logo = solid(8, 8, [255, 0, 0, 255]);
    let env = SceneEnv::default().with_images(registry("logo", &logo));
    let states = [("", false), ("logo", false), ("logo", true)];
    let mut boxes = Vec::new();
    for (source, failed) in states {
        let mut runtime = Runtime::new();
        let source = source.to_owned();
        runtime
            .mount(move || {
                view! {
                    <Image
                        source={ImageSource::name(once(source))}
                        alt="Logo"
                        options={ImageOptions::default()
                            .width(px(48.0))
                            .height(px(32.0))
                            .failed(failed)}
                    />
                }
            })
            .expect("mount");
        let presenting = runtime.presentation().expect("snapshot");
        let scene = component_scene(&presenting, &env, 1.0);
        let element = scene
            .elements()
            .iter()
            .find(|element| element.visual() == Visual::Image)
            .expect("image element");
        boxes.push((
            element.rect(),
            element.image().expect("placement").is_placeholder(),
        ));
    }
    assert_eq!(boxes[0].0, boxes[1].0, "loading → ready keeps the box");
    assert_eq!(boxes[1].0, boxes[2].0, "ready → failed keeps the box");
    assert!(boxes[0].1, "an empty source is a placeholder");
    assert!(!boxes[1].1, "a registered source draws pixels");
    assert!(boxes[2].1, "a failed source draws the placeholder");
}
