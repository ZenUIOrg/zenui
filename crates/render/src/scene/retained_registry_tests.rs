use std::collections::HashSet;

use zenui_asset::{IconRegistry, ImageAsset, ImageInfo, ImageRegistry};
use zenui_presentation::{
    Appearance, NodeId, NodeRef, PresentationDelta, PresentationSnapshot, SnapshotAttr,
    SnapshotElement, SnapshotNode, SnapshotSemantics, SnapshotValue,
};
use zenui_style::cascade::{
    CapabilityMatrix, CompiledSheet, Compose, ComposeInput, Sheet, SheetRef,
};

use super::RetainedLayout;
use crate::icon::IconShape;
use crate::layout::geometry::Viewport;
use crate::scene::motion::Motion;
use crate::scene::{InteractionPaths, SceneEnv, SceneError};
use crate::text::TextShaper;

fn nid(raw: u32) -> NodeId {
    NodeId::mint(1, NodeRef::new(raw, 1).expect("node ref"))
}

fn text_attr(key: &'static str, value: &'static str) -> SnapshotAttr {
    SnapshotAttr::new(key, SnapshotValue::static_text(value))
}

fn compiled_sheet_style(css: &str) -> zenui_style::cascade::StyleSet {
    let sheet = CompiledSheet::parse_css(css, CapabilityMatrix::CURRENT).expect("parse css");
    let sref = SheetRef::new(Sheet::try_intern_compiled(sheet).expect("intern css"));
    let mut compose = ComposeInput::new();
    compose.push_scope(sref);
    Compose::run(compose).expect("compose")
}

fn make_image(w: u32, h: u32, rgba: [u8; 4]) -> ImageAsset {
    ImageAsset::from_pixels(
        ImageInfo::new(w, h).expect("image info"),
        rgba.repeat((w * h) as usize),
    )
    .expect("image asset")
}

#[test]
fn refresh_registry_nodes_preserves_retained_meta_on_partial_failure() {
    let styles = compiled_sheet_style(r#"[data-k="root"] { display: flex; }"#);
    let mark_a = IconShape::from_svg_path("M4 12h16").expect("mark a");
    let mark_b = IconShape::from_svg_path("M12 4v16").expect("mark b");
    let img_a = make_image(16, 16, [255, 0, 0, 255]);
    let img_b = make_image(16, 16, [0, 255, 0, 255]);

    let snap = PresentationSnapshot::new(
        vec![SnapshotNode::Element(
            SnapshotElement::new(
                nid(1),
                "view",
                vec![text_attr("data-k", "root")],
                None,
                SnapshotSemantics::default(),
                vec![
                    SnapshotNode::Element(
                        SnapshotElement::new(
                            nid(2),
                            "icon",
                            vec![text_attr("name", "first")],
                            None,
                            SnapshotSemantics::default(),
                            Vec::new(),
                        )
                        .with_style_set(styles),
                    ),
                    SnapshotNode::Element(
                        SnapshotElement::new(
                            nid(3),
                            "icon",
                            vec![text_attr("name", "second")],
                            None,
                            SnapshotSemantics::default(),
                            Vec::new(),
                        )
                        .with_style_set(styles),
                    ),
                    SnapshotNode::Element(
                        SnapshotElement::new(
                            nid(4),
                            "image",
                            vec![text_attr("name", "img-first")],
                            None,
                            SnapshotSemantics::default(),
                            Vec::new(),
                        )
                        .with_style_set(styles),
                    ),
                    SnapshotNode::Element(
                        SnapshotElement::new(
                            nid(5),
                            "image",
                            vec![text_attr("name", "img-second")],
                            None,
                            SnapshotSemantics::default(),
                            Vec::new(),
                        )
                        .with_style_set(styles),
                    ),
                ],
            )
            .with_style_set(styles),
        )],
        None,
        Appearance::Light,
        Vec::new(),
        1,
    );

    let env_ok = SceneEnv::default()
        .with_icons(
            IconRegistry::new()
                .with("first", mark_a.clone())
                .with("second", mark_a.clone()),
        )
        .with_images(
            ImageRegistry::new()
                .with("img-first", img_a.clone())
                .with("img-second", img_a.clone()),
        );
    let vp = Viewport::new(320.0, 200.0, 1.0).expect("vp");
    let paths = InteractionPaths::default();
    let mut shaper = TextShaper::new();
    let motion = Motion::new();

    let (mut layout, _, _) =
        RetainedLayout::full(&snap, vp, &env_ok, &paths, &motion, &mut shaper).expect("build");
    let tnode_icon_1 = layout.nodes[&nid(2).presentation_key()];
    let tnode_img_1 = layout.nodes[&nid(4).presentation_key()];
    let orig_icon_1 = layout.meta[&tnode_icon_1].icon.clone().expect("orig icon");
    let orig_img_1 = layout.meta[&tnode_img_1].image.clone().expect("orig img");
    let orig_icons_ver = layout.icons_version;
    let orig_images_ver = layout.images_version;

    // 1. 直接在同一活体 `RetainedLayout` 上触发半失败图标刷新：必须返回 `UnknownIcon` 且零原地污染。
    let env_bad_icon = env_ok
        .clone()
        .with_icons(IconRegistry::new().with("first", mark_b));
    let cascade_env_icon = layout.cascade_env_for(&snap, vp, &env_bad_icon);
    layout.last_style_dirty_nodes.clear();
    let mut invalidated = HashSet::new();
    let err_icon = layout
        .refresh_registry_nodes(
            &snap,
            vp,
            &env_bad_icon,
            &paths,
            &motion,
            &cascade_env_icon,
            &mut invalidated,
        )
        .expect_err("missing second icon must fail");
    assert!(matches!(err_icon, SceneError::UnknownIcon { .. }));
    assert_eq!(
        layout.meta[&tnode_icon_1].icon.as_ref(),
        Some(&orig_icon_1),
        "first icon meta must stay untouched when a later icon fails resolution"
    );
    assert!(
        layout.last_style_dirty_nodes.is_empty(),
        "failed icon refresh must not record dirty nodes"
    );
    assert_eq!(layout.icons_version, orig_icons_ver);

    // 2. 直接在同一活体 `RetainedLayout` 上触发半失败图像刷新：必须返回 `UnknownImage` 且零原地污染。
    let env_bad_img = env_ok
        .clone()
        .with_images(ImageRegistry::new().with("img-first", img_b));
    let cascade_env_img = layout.cascade_env_for(&snap, vp, &env_bad_img);
    layout.last_style_dirty_nodes.clear();
    invalidated.clear();
    let err_img = layout
        .refresh_registry_nodes(
            &snap,
            vp,
            &env_bad_img,
            &paths,
            &motion,
            &cascade_env_img,
            &mut invalidated,
        )
        .expect_err("missing second image must fail");
    assert!(matches!(err_img, SceneError::UnknownImage { .. }));
    assert_eq!(
        layout.meta[&tnode_img_1].image.as_ref(),
        Some(&orig_img_1),
        "first image meta must stay untouched when a later image fails resolution"
    );
    assert!(
        layout.last_style_dirty_nodes.is_empty(),
        "failed image refresh must not record dirty nodes"
    );
    assert_eq!(layout.images_version, orig_images_ver);
}

#[test]
fn try_apply_with_index_non_topology_refreshes_registries_without_top_down_rebuild() {
    let styles = compiled_sheet_style(r#"[data-k="root"] { display: flex; }"#);
    let mark_a = IconShape::from_svg_path("M4 12h16").expect("mark a");
    let mark_b = IconShape::from_svg_path("M12 4v16").expect("mark b");
    let img_16 = make_image(16, 16, [255, 0, 0, 255]);
    let img_32 = make_image(32, 24, [0, 0, 255, 255]);

    let make_snap = |rev: u64, probe: &'static str| {
        PresentationSnapshot::new(
            vec![SnapshotNode::Element(
                SnapshotElement::new(
                    nid(1),
                    "view",
                    vec![text_attr("data-k", "root")],
                    None,
                    SnapshotSemantics::default(),
                    vec![
                        SnapshotNode::Element(
                            SnapshotElement::new(
                                nid(2),
                                "icon",
                                vec![text_attr("name", "brand")],
                                None,
                                SnapshotSemantics::default(),
                                Vec::new(),
                            )
                            .with_style_set(styles),
                        ),
                        SnapshotNode::Element(
                            SnapshotElement::new(
                                nid(3),
                                "image",
                                vec![text_attr("name", "hero")],
                                None,
                                SnapshotSemantics::default(),
                                Vec::new(),
                            )
                            .with_style_set(styles),
                        ),
                        SnapshotNode::Element(
                            SnapshotElement::new(
                                nid(4),
                                "view",
                                vec![text_attr("data-probe", probe)],
                                None,
                                SnapshotSemantics::default(),
                                Vec::new(),
                            )
                            .with_style_set(styles),
                        ),
                    ],
                )
                .with_style_set(styles),
            )],
            None,
            Appearance::Light,
            Vec::new(),
            rev,
        )
    };

    let snap1 = make_snap(1, "p1");
    let snap2 = make_snap(2, "p2");
    let env1 = SceneEnv::default()
        .with_icons(IconRegistry::new().with("brand", mark_a))
        .with_images(ImageRegistry::new().with("hero", img_16));
    let env2 = env1
        .clone()
        .with_icons(IconRegistry::new().with("brand", mark_b.clone()))
        .with_images(ImageRegistry::new().with("hero", img_32.clone()));

    let vp = Viewport::new(320.0, 200.0, 1.0).expect("vp");
    let paths = InteractionPaths::default();
    let mut shaper = TextShaper::new();
    let motion = Motion::new();

    let (mut layout, _, _) =
        RetainedLayout::full(&snap1, vp, &env1, &paths, &motion, &mut shaper).expect("build");

    // 直接调用 Entrypoint 4 (`try_apply_with_index`) 的 `!global_changed` 非拓扑级联分支：
    // 仅 dirty 与注册表无关的节点 4，且同时变更 `icons_version` 与 `images_version`（尺寸由 16×16 变为 32×24）。
    let delta = PresentationDelta::from_build(
        1,
        2,
        vec![nid(4).presentation_key()],
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        false,
        false,
        false,
    );
    let (_invalidated, styles_resolved) = layout
        .try_apply_with_index(&snap2, &delta, vp, &env2, &paths, &motion, &mut shaper)
        .expect("apply")
        .expect("non-topology cascade path must succeed without full rebuild");

    // 严格证明走的是非拓扑级联增量分支（而非 `refresh_all_top_down` 全树 4 节点重算）：
    // 仅节点 4（属性变更）与节点 3（图像固有尺寸变更）被级联重求值，总求值数严格小于全树 4 个元素。
    assert!(
        styles_resolved < 4,
        "non-topology try_apply_with_index must not run top-down full refresh (resolved={styles_resolved})"
    );
    assert!(
        !layout.last_layout_was_full,
        "non-topology registry refresh must keep last_layout_was_full == false"
    );
    let tnode_icon = layout.nodes[&nid(2).presentation_key()];
    let tnode_img = layout.nodes[&nid(3).presentation_key()];
    assert_eq!(
        layout.meta[&tnode_icon].icon.as_ref().map(|e| &e.glyph),
        Some(&crate::icon::ResolvedIconGlyph::from(mark_b)),
        "Entrypoint 4 non-topology branch must refresh icons_version"
    );
    assert_eq!(
        layout.meta[&tnode_img].image.as_ref(),
        Some(&crate::image::ResolvedImage::ready(img_32)),
        "Entrypoint 4 non-topology branch must refresh resized images_version"
    );
    let img_layout = layout.tree.layout(tnode_img).expect("img layout");
    assert_eq!(img_layout.size.width, 32.0);
    assert_eq!(img_layout.size.height, 24.0);
    assert_eq!(layout.icons_version, env2.icons().version());
    assert_eq!(layout.images_version, env2.images().version());
}
