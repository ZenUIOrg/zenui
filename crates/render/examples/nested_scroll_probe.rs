//! 嵌套滚动容器的无宿主探针：打印偏移、裁剪、滚动链与滚动条几何。
//!
//! 运行：`cargo run -p zenui-render --example nested_scroll_probe`。
//! 场景是手工快照，不需要窗口、GPU 或 runtime。

use zenui::prelude::*;
use zenui::style::StyleList;
use zenui::style::parse_class_literal;
use zenui_presentation::{Appearance, NodeRef, PresentationSnapshot};
use zenui_render::{Direction, InteractionPaths, Point, Scene, SceneEnv, ScrollOffset, Viewport};

fn node(slot: u32) -> NodeId {
    NodeId::mint(1, NodeRef::new(slot, 1).expect("a nonzero generation"))
}

fn styles(class: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(class).unwrap_or_else(|errors| panic!("{class:?}: {errors:?}"))
}

fn element(
    slot: u32,
    label: &'static str,
    class: &'static str,
    extra: Vec<StyleDeclaration>,
    children: Vec<SnapshotNode>,
) -> SnapshotNode {
    let mut declarations = styles(class);
    declarations.extend(extra);
    SnapshotNode::Element(SnapshotElement::new(
        node(slot),
        "view",
        Vec::new(),
        StyleList::from_vec(declarations),
        None,
        SnapshotSemantics::default().with_label(label),
        children,
    ))
}

fn sized(property: Property, value: f32) -> StyleDeclaration {
    StyleDeclaration::inline(property, StyleValue::Length(px(value)))
}

fn inset(property: Property, value: i32) -> StyleDeclaration {
    StyleDeclaration::inline(property, StyleValue::Points(value))
}

fn snapshot() -> PresentationSnapshot {
    let frame = element(
        1,
        "frame",
        "flex flex-col",
        Vec::new(),
        vec![element(
            2,
            "outer",
            "absolute left-0 top-0 overflow-y-auto",
            vec![
                sized(Property::Width, 240.0),
                sized(Property::Height, 200.0),
            ],
            vec![
                element(
                    3,
                    "filler",
                    "absolute left-0 top-0",
                    vec![
                        sized(Property::Width, 200.0),
                        sized(Property::Height, 600.0),
                    ],
                    Vec::new(),
                ),
                element(
                    4,
                    "inner",
                    "absolute overflow-y-auto",
                    vec![
                        inset(Property::InsetLeft, 20),
                        inset(Property::InsetTop, 20),
                        sized(Property::Width, 160.0),
                        sized(Property::Height, 120.0),
                    ],
                    vec![element(
                        5,
                        "content",
                        "absolute left-0 top-24",
                        vec![
                            sized(Property::Width, 120.0),
                            sized(Property::Height, 400.0),
                        ],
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
