//! 确定性响应式 gallery 探针：同一棵树在多个视口下解析视口与 container 条件。
//!
//! Run with `cargo run -p zenui-render --example responsive_gallery --locked`.
//! 输出用于检查断点切换、声明容器与固定宽度容器的几何；Node ID 在各视口
//! 之间保持不变。它不打开窗口，也不做像素断言。

use zenui::prelude::*;
use zenui_render::{Scene, Viewport};

fn gallery(_: Option<WindowCtx>) -> MountResult<MountPlan> {
    view! {
        <view class="flex flex-col gap-4">
            <view aria:label="toolbar" class="flex flex-col sm:flex-row gap-2">
                <button aria:label="save">"Save"</button>
                <button aria:label="cancel">"Cancel"</button>
            </view>
            <view aria:label="responsive-outer" class="container w-full">
                <view aria:label="card" class="flex flex-col @md:flex-row gap-2">
                    <text aria:label="card-title" class="flex-1">"Card title"</text>
                    <text aria:label="card-body" class="flex-1">"Card body"</text>
                </view>
            </view>
            <view
                aria:label="fixed-outer"
                class="container"
                style:width={once(px(500.0))}
            >
                <view aria:label="fixed-card" class="flex flex-col @sm:flex-row gap-2">
                    <text aria:label="fixed-title" class="flex-1">"Fixed card"</text>
                    <text aria:label="fixed-body" class="flex-1">"Stays stacked"</text>
                </view>
            </view>
        </view>
    }
}

fn main() {
    let mut app = Runtime::new();
    app.mount(|| gallery(None))
        .expect("mount the responsive gallery");
    let snapshot = app.presentation().expect("snapshot");
    let labels = ["toolbar", "card", "fixed-card"];
    let mut identities = Vec::new();
    for label in labels {
        let id = snapshot
            .find_label(label)
            .unwrap_or_else(|| panic!("label {label}"))
            .id();
        identities.push((label, id));
    }
    for width in [600.0, 700.0, 800.0, 1100.0] {
        let viewport = Viewport::new(width, 700.0, 1.0).expect("viewport");
        let scene = Scene::build(&snapshot, viewport).expect("scene");
        for (label, id) in &identities {
            let element = scene.node(*id).expect("scene element");
            let rect = element.rect();
            println!(
                "width={width} {label}: x={} y={} w={} h={}",
                rect.x, rect.y, rect.width, rect.height
            );
        }
    }
}
