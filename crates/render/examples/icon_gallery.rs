//! 确定性图标 gallery 探针：常用 Lucide 编译期字形与自定义 SVG 字形按 LTR/RTL 布局并打印放置。
//!
//! Run with `cargo run -p zenui-render --example icon_gallery --locked`.
//! 使用编译期 `<icon glyph={...} />` 与 `IconFlags::RTL_MIRROR` 自动镜像验证内容盒、描边与 RTL 语义；
//! 它不打开窗口，也不做像素断言。

use zenui::prelude::*;
use zenui::view::{attr, element, semantic_label};
use zenui_render::{
    IconGlyph, IconRegistry, IconShape, InteractionPaths, Scene, SceneEnv, Viewport,
};

const SAMPLE_ICONS: &[(&str, IconGlyph)] = &[
    ("arrow-down", zenui::icons::ARROW_DOWN),
    ("arrow-right", zenui::icons::ARROW_RIGHT),
    ("check", zenui::icons::CHECK),
    ("chevron-left", zenui::icons::CHEVRON_LEFT),
    ("chevron-right", zenui::icons::CHEVRON_RIGHT),
    ("circle-check", zenui::icons::CIRCLE_CHECK),
    ("info", zenui::icons::INFO),
    ("loader-2", zenui::icons::LOADER_2),
    ("panel-left", zenui::icons::PANEL_LEFT),
    ("search", zenui::icons::SEARCH),
    ("send", zenui::icons::SEND),
    ("star", zenui::icons::STAR),
    ("triangle-alert", zenui::icons::TRIANGLE_ALERT),
    ("x", zenui::icons::X),
];

fn gallery(_: Option<WindowCtx>) -> MountResult<MountPlan> {
    let mut children = Vec::with_capacity(SAMPLE_ICONS.len() + 1);
    for &(_name, glyph) in SAMPLE_ICONS {
        let node = element("icon", vec![attr("glyph", glyph)], Vec::new())
            .with_class_input(once("size-6".to_owned()));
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

fn icon_id(snapshot: &PresentationSnapshot, name: &str, glyph: Option<IconGlyph>) -> NodeId {
    snapshot
        .elements()
        .find(|element| {
            element.tag() == "icon"
                && if let Some(target) = glyph {
                    element
                        .attr("glyph")
                        .and_then(SnapshotAttr::as_icon)
                        .is_some_and(|value| value == target)
                } else {
                    element
                        .attr("name")
                        .and_then(SnapshotAttr::as_text)
                        .is_some_and(|value| value == name)
                }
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
        for &(name, glyph) in SAMPLE_ICONS {
            report(&snapshot, &scene, name, Some(glyph), direction);
        }
        report(&snapshot, &scene, "app-mark", None, direction);
    }
}

fn report(
    snapshot: &PresentationSnapshot,
    scene: &Scene,
    name: &str,
    glyph: Option<IconGlyph>,
    direction: Direction,
) {
    let element = scene
        .node(icon_id(snapshot, name, glyph))
        .expect("icon element");
    let icon = element.icon().expect("icon placement");
    let rtl_mirror = direction == Direction::Rtl
        && icon.flags().contains(zenui_render::IconFlags::RTL_MIRROR)
        && !icon.mirror_opt_out();
    println!(
        "  {name}: x={} y={} size={}x{} stroke={} rtl_mirror={} bytecode_len={}",
        icon.rect().x,
        icon.rect().y,
        icon.rect().width,
        icon.rect().height,
        icon.stroke_width(),
        rtl_mirror,
        icon.glyph().bytecode().len(),
    );
}
