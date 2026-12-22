//! 确定性图标 gallery 探针：全部内建 Lucide 字形与自定义 SVG 字形按 LTR/RTL 布局并打印放置。
//!
//! Run with `cargo run -p zenui-render --example icon_gallery --locked`.
//! 使用 Tailwind 4.3.5 工具类（`size-6`、`stroke-2`、`rtl:-scale-x-100`）验证图标名称解析、
//! 内容盒、描边与 RTL 水平翻转；它不打开窗口，也不做像素断言。

use zenui::prelude::*;
use zenui::view::{attr, element, semantic_label};
use zenui_render::{
    BuiltinIcon, IconRegistry, IconShape, InteractionPaths, Scene, SceneEnv, Viewport,
};

fn gallery(_: Option<WindowCtx>) -> MountResult<MountPlan> {
    let mut children = Vec::with_capacity(BuiltinIcon::ALL.len() + 1);
    for &builtin in BuiltinIcon::ALL {
        let classes = if builtin.is_directional() {
            "size-6 rtl:-scale-x-100"
        } else {
            "size-6"
        };
        let node = element("icon", vec![attr("name", builtin.name())], Vec::new())
            .with_class_input(once(classes.to_owned()));
        children.push(node);
    }
    let custom = element(
        "icon",
        vec![attr("name", "app-mark"), semantic_label("Application mark")],
        Vec::new(),
    )
    .with_class_input(once("size-6 stroke-2".to_owned()));
    children.push(custom);

    let root = element("view", Vec::new(), children)
        .with_class_input(once("flex flex-row flex-wrap gap-2".to_owned()));
    Ok(MountPlan::new(vec![root]))
}

fn custom_mark() -> IconShape {
    IconShape::from_svg_paths(["M4 4L20 4L12 20Z"]).expect("valid SVG triangle")
}

fn icon_id(snapshot: &PresentationSnapshot, name: &str) -> NodeId {
    snapshot
        .elements()
        .find(|element| {
            element.tag() == "icon"
                && element
                    .attr("name")
                    .and_then(SnapshotAttr::as_text)
                    .is_some_and(|value| value == name)
        })
        .map(SnapshotElement::id)
        .unwrap_or_else(|| panic!("no icon named {name}"))
}

fn main() {
    let mut app = Runtime::new();
    app.mount(|| gallery(None)).expect("mount the icon gallery");
    let snapshot = app.presentation().expect("snapshot");
    let viewport = Viewport::new(480.0, 600.0, 1.0).expect("viewport");
    let registry = IconRegistry::new().with("app-mark", custom_mark());
    for direction in [Direction::Ltr, Direction::Rtl] {
        let scene = Scene::build_with(
            &snapshot,
            viewport,
            &SceneEnv::default()
                .with_direction(direction)
                .with_icons(registry.clone()),
            &InteractionPaths::default(),
        )
        .expect("icon scene");
        println!("direction={direction:?}");
        for builtin in BuiltinIcon::ALL {
            report(&snapshot, &scene, builtin.name());
        }
        report(&snapshot, &scene, "app-mark");
    }
}

fn report(snapshot: &PresentationSnapshot, scene: &Scene, name: &str) {
    let element = scene.node(icon_id(snapshot, name)).expect("icon element");
    let icon = element.icon().expect("icon placement");
    let flipped = element.world_transform_components()[0] < 0.0;
    println!(
        "  {name}: x={} y={} size={}x{} stroke={} rtl_flipped={} paths={}",
        icon.rect().x,
        icon.rect().y,
        icon.rect().width,
        icon.rect().height,
        icon.stroke_width(),
        flipped,
        icon.shape().paths().len(),
    );
}
