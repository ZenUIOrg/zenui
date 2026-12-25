use super::*;
use crate::scene::{Scene, SceneCache};
use zenui_presentation::{NodeRef, PresentationDelta, SnapshotSemantics};
use zenui_style::cascade::{CompiledSheet, Compose, ComposeInput, InlineDecl, Sheet, SheetRef};

#[test]
fn unchanged_container_chain_retained_refresh_never_mutates_element_tree_or_rebuilds_index() {
    let nid = |slot: u32| NodeId::mint(1, NodeRef::new(slot, 1).expect("nonzero gen"));
    let leaf_sheet = CompiledSheet::parse_css(
        "@container (min-width: 1px) { view[data-leaf] { opacity: 0.5; } }",
        CapabilityMatrix::CURRENT,
    )
    .expect("leaf cq");
    let mut compose = ComposeInput::new();
    compose.push_scope(SheetRef::new(
        Sheet::try_intern_compiled(leaf_sheet).expect("intern"),
    ));
    let leaf_ss = Compose::run(compose).expect("compose");

    let build_chain = |rev: u64, appearance: Appearance| {
        let mut node = SnapshotNode::Element(
            SnapshotElement::new(
                nid(33),
                "view",
                vec![SnapshotAttr::new(
                    "data-leaf",
                    SnapshotValue::Text(String::new()),
                )],
                None,
                SnapshotSemantics::default(),
                Vec::new(),
            )
            .with_style_set(leaf_ss)
            .with_inline_decls(
                InlineDecl::parse_css("width: 1px; height: 1px", CapabilityMatrix::CURRENT)
                    .expect("leaf size"),
            ),
        );
        for slot in (1..=32u32).rev() {
            node = SnapshotNode::Element(
                SnapshotElement::new(
                    nid(slot),
                    "view",
                    Vec::new(),
                    None,
                    SnapshotSemantics::default(),
                    vec![node],
                )
                .with_inline_decls(
                    InlineDecl::parse_css(
                        "container-type: inline-size; width: 100px; height: 10px",
                        CapabilityMatrix::CURRENT,
                    )
                    .expect("container decl"),
                ),
            );
        }
        PresentationSnapshot::new(vec![node], None, appearance, Vec::new(), rev)
    };

    let mut cache = SceneCache::new();
    let env = SceneEnv::default();
    let viewport = Viewport::new(200.0, 200.0, 1.0).expect("viewport");
    let snap1 = build_chain(1, Appearance::Light);
    let scene1 = Scene::build_cached(
        &snap1,
        viewport,
        &env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("frame 1");
    assert_eq!(
        scene1.node(nid(33)).unwrap().resolved_style().opacity(),
        0.5
    );

    // 额外持有一份 `Arc<ElementTree>`：若 Frame 2 增量刷新对 32 个不变容器中的任何一个调用 `node_mut`，
    // `Arc::make_mut` 都会分配新树并导致 `Arc::ptr_eq` 失败（同时避免 O(N²) `TreeIndex` 重建）。
    let tree_before = cache.cascade_tree_arc().expect("active cascade tree");
    let snap2 = build_chain(2, Appearance::Dark);
    let delta = PresentationDelta::between(&snap1, &snap2).expect("appearance delta");
    let scene2 = Scene::build_cached_with_delta(
        &snap2,
        Some(&delta),
        viewport,
        &env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("frame 2");
    assert_eq!(scene2.layout_stats().full_rebuilds(), 0);
    assert_eq!(
        scene2.node(nid(33)).unwrap().resolved_style().opacity(),
        0.5
    );
    let tree_after = cache.cascade_tree_arc().expect("active cascade tree");
    assert!(
        Arc::ptr_eq(&tree_before, &tree_after),
        "appearance-only retained refresh over unchanged containers must not mutate ElementTree or rebuild TreeIndex"
    );
}
