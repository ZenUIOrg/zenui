//! 锚点 overlay 的 headless 探针：构造页面与 overlay，打印最终放置结果。
//!
//! 运行：`cargo run -p zenui-render --example overlay_probe --locked`。
//! 它只读取场景几何，不创建窗口或 GPU 资源；用于人工核对边、翻转、shift、
//! clamp 与 `ResolvedPlacement` 字段。

use zenui::prelude::*;
use zenui::style::StyleList;
use zenui::style::vocabulary::AttrKey;
use zenui::style::{Property, StyleValue};
use zenui_presentation::NodeRef;
use zenui_render::{Rect, Scene, Viewport};

fn node(slot: u32) -> NodeId {
    NodeId::mint(1, NodeRef::new(slot, 1).expect("a nonzero generation"))
}

fn text_attr(name: &'static str, value: &str) -> SnapshotAttr {
    SnapshotAttr::new(name, SnapshotValue::Text(value.to_owned()))
}

fn px_length(value: f32) -> StyleDeclaration {
    StyleDeclaration::inline(Property::Width, StyleValue::Length(px(value)))
}

fn px_height(value: f32) -> StyleDeclaration {
    StyleDeclaration::inline(Property::Height, StyleValue::Length(px(value)))
}

fn element(
    slot: u32,
    tag: &'static str,
    _label: &'static str,
    styles: Vec<StyleDeclaration>,
    attrs: Vec<SnapshotAttr>,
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

fn panel(slot: u32, width: f32, height: f32) -> SnapshotNode {
    element(
        slot,
        "view",
        "panel",
        vec![px_length(width), px_height(height)],
        Vec::new(),
        SnapshotSemantics::default().with_label("panel"),
        Vec::new(),
    )
}

fn overlay(side: &str, align: &str, anchor: u32) -> SnapshotNode {
    let mut semantics = SnapshotSemantics::default().with_label("overlay");
    semantics.apply_relation_node(AttrKey::Anchor, node(anchor));
    element(
        3,
        "overlay",
        "overlay",
        Vec::new(),
        vec![
            text_attr("side", side),
            text_attr("align", align),
            text_attr("offset", "6"),
        ],
        semantics,
        vec![panel(4, 120.0, 80.0)],
    )
}

fn snapshot(side: &str, align: &str) -> PresentationSnapshot {
    let wrapper = element(
        1,
        "view",
        "wrapper",
        vec![
            StyleDeclaration::inline(Property::Width, StyleValue::Length(px(400.0))),
            StyleDeclaration::inline(Property::Height, StyleValue::Length(px(400.0))),
        ],
        Vec::new(),
        SnapshotSemantics::default().with_label("wrapper"),
        vec![
            element(
                6,
                "view",
                "spacer",
                vec![px_height(150.0)],
                Vec::new(),
                SnapshotSemantics::default().with_label("spacer"),
                Vec::new(),
            ),
            element(
                2,
                "view",
                "trigger",
                vec![px_length(120.0), px_height(32.0)],
                Vec::new(),
                SnapshotSemantics::default().with_label("trigger"),
                Vec::new(),
            ),
            overlay(side, align, 2),
        ],
    );
    PresentationSnapshot::new(vec![wrapper], None, Appearance::Light, Vec::new(), 1)
}

fn main() {
    println!("viewport  side    align   rect                    flipped clamped available");
    for (width, height) in [(400.0, 300.0), (320.0, 220.0), (800.0, 600.0)] {
        let viewport = Viewport::new(width, height, 1.0).expect("viewport");
        for side in ["top", "bottom", "left", "right"] {
            for align in ["start", "center", "end"] {
                let snapshot = snapshot(side, align);
                let scene = Scene::build(&snapshot, viewport).expect("scene");
                let rect = scene.node(node(3)).expect("overlay element").rect();
                let placement = scene.placement(node(3)).expect("resolved placement");
                println!(
                    "{width:>4.0}x{height:<4.0} {side:<7} {align:<7} {:<23} {:<7} {:<7} {:.0}x{:.0}",
                    format_rect(rect),
                    placement.flipped(),
                    placement.clamped(),
                    placement.available_width(),
                    placement.available_height(),
                );
            }
        }
    }
}

fn format_rect(rect: Rect) -> String {
    format!(
        "({:.0},{:.0} {:.0}x{:.0})",
        rect.x, rect.y, rect.width, rect.height
    )
}
