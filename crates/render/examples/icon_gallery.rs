//! 确定性图标 gallery 探针：内建字形与一个注册字形按 LTR/RTL 布局并打印放置。
//!
//! Run with `cargo run -p zenui-render --example icon_gallery --locked`.
//! 输出用于检查图标名称解析、内容盒、描边与 `mirror-rtl` 标记；它不打开窗口，
//! 也不做像素断言。

use zenui::prelude::*;
use zenui_render::{
    BuiltinIcon, IconCommand, IconPath, IconRegistry, IconShape, InteractionPaths, Scene, SceneEnv,
    Viewport,
};

fn gallery(_: Option<WindowCtx>) -> MountResult<MountPlan> {
    view! {
        <view class="flex flex-col gap-2">
            <icon name="check" class="w-6 h-6" />
            <icon name="chevron-down" class="w-6 h-6" />
            <icon name="chevron-up" class="w-6 h-6" />
            <icon name="chevron-left" class="w-6 h-6 mirror-rtl" />
            <icon name="chevron-right" class="w-6 h-6 mirror-rtl" />
            <icon name="x" class="w-6 h-6" />
            <icon name="plus" class="w-6 h-6" />
            <icon name="minus" class="w-6 h-6" />
            <icon name="eye" class="w-6 h-6" />
            <icon name="eye-off" class="w-6 h-6" />
            <icon name="calendar" class="w-6 h-6" />
            <icon name="pipette" class="w-6 h-6" />
            <icon name="star" class="w-6 h-6" />
            <icon name="search" class="w-6 h-6" />
            <icon name="menu" class="w-6 h-6" />
            <icon name="more-horizontal" class="w-6 h-6" />
            <icon name="drag-handle" class="w-6 h-6" />
            <icon name="app-mark" class="w-6 h-6 stroke-2" aria:label="Application mark" />
        </view>
    }
}

fn custom_mark() -> IconShape {
    IconShape::new([IconPath::filled([
        IconCommand::move_to(4.0, 4.0),
        IconCommand::line_to(20.0, 4.0),
        IconCommand::line_to(12.0, 20.0),
        IconCommand::Close,
    ])])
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
    let viewport = Viewport::new(360.0, 600.0, 1.0).expect("viewport");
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
    println!(
        "  {name}: x={} y={} size={}x{} stroke={} mirrored={} paths={}",
        icon.rect().x,
        icon.rect().y,
        icon.rect().width,
        icon.rect().height,
        icon.stroke_width(),
        icon.mirrored(),
        icon.shape().paths().len(),
    );
}
