//! 嵌套滚动容器的无宿主探针：打印偏移、裁剪、滚动链与滚动条几何。
//!
//! 运行：`cargo run -p zenui-render --example nested_scroll_probe`。
//! 场景是手工快照，不需要窗口、GPU 或 runtime。

use std::convert::Infallible;

use zenui::prelude::*;
use zenui::style::cascade::{CapabilityMatrix, Compose, ComposeInput, InlineDecl, Sheet, StyleSet};
use zenui_presentation::{Appearance, NodeRef, PresentationSnapshot};
use zenui_render::{Direction, InteractionPaths, Point, Scene, SceneEnv, ScrollOffset, Viewport};
use zenui_tailwind::utility::DesignSystem;

fn node(slot: u32) -> NodeId {
    NodeId::mint(1, NodeRef::new(slot, 1).expect("a nonzero generation"))
}

fn style_set(class: &str) -> StyleSet {
    let trimmed = class.trim();
    if trimmed.is_empty() {
        return StyleSet::EMPTY;
    }
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    let lowered = DesignSystem::zenui()
        .lower_candidates_with_defaults(&tokens, CapabilityMatrix::CURRENT)
        .unwrap_or_else(|err| panic!("{class:?}: {err}"));
    let sheet =
        Sheet::try_intern_lowered_class_with(&tokens, || Ok::<_, Infallible>(lowered.sheet))
            .expect("infallible")
            .expect("intern sheet");
    Compose::run(ComposeInput::new().with_caller(sheet)).expect("compose style set")
}

fn element(
    slot: u32,
    label: &'static str,
    class: &'static str,
    css: &str,
    children: Vec<SnapshotNode>,
) -> SnapshotNode {
    let inline = if css.trim().is_empty() {
        Vec::new()
    } else {
        InlineDecl::parse_css(css, CapabilityMatrix::CURRENT).expect("valid inline css")
    };
    SnapshotNode::Element(
        SnapshotElement::new(
            node(slot),
            "view",
            Vec::new(),
            None,
            SnapshotSemantics::default().with_label(label),
            children,
        )
        .with_style_set(style_set(class))
        .with_inline_decls(inline),
    )
}

fn snapshot() -> PresentationSnapshot {
    let frame = element(
        1,
        "frame",
        "flex flex-col",
        "",
        vec![element(
            2,
            "outer",
            "absolute left-0 top-0 overflow-y-auto",
            "width: 240px; height: 200px",
            vec![
                element(
                    3,
                    "filler",
                    "absolute left-0 top-0",
                    "width: 200px; height: 600px",
                    Vec::new(),
                ),
                element(
                    4,
                    "inner",
                    "absolute overflow-y-auto",
                    "left: 20px; top: 20px; width: 160px; height: 120px",
                    vec![element(
                        5,
                        "content",
                        "absolute left-0 top-24",
                        "width: 120px; height: 400px",
                        Vec::new(),
                    )],
                ),
            ],
        )],
    );
    PresentationSnapshot::new(vec![frame], None, Appearance::Light, Vec::new(), 1)
}

fn main() {
    let snapshot = snapshot();
    let viewport = Viewport::new(600.0, 400.0, 1.0).expect("viewport");
    let outer = node(2);
    let inner = node(4);
    let content = node(5);

    for offsets in [
        Vec::new(),
        vec![(inner, ScrollOffset::new(0, 90))],
        vec![
            (inner, ScrollOffset::new(0, 200)),
            (outer, ScrollOffset::new(0, 120)),
        ],
    ] {
        let env = SceneEnv::default()
            .with_direction(Direction::Ltr)
            .with_scroll_offsets(offsets);
        let scene = Scene::build_with(&snapshot, viewport, &env, &InteractionPaths::default())
            .expect("scene");
        println!("== offsets requested: {:?}", env.scroll_offsets());
        for container in scene.scroll_containers() {
            println!(
                "container {:?}: offset={:?} max={:?} content={}x{} padding={:?}",
                container.node(),
                container.offset(),
                container.max_offset(),
                container.content_width(),
                container.content_height(),
                container.padding_box(),
            );
        }
        let rect = scene.node(content).expect("content").rect();
        let clip = scene.node(content).expect("content").clip();
        println!("content rect={rect:?} clip={clip:?}");
        println!(
            "chain at (30, 40) = {:?}",
            scene.scroll_chain_at(Point::new(30.0, 40.0))
        );
        for bar in scene.scrollbars() {
            println!(
                "bar {:?} {:?}: track={:?} thumb={:?}",
                bar.container(),
                bar.axis(),
                bar.track(),
                bar.thumb()
            );
        }
    }
}
