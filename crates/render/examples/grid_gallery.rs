//! 确定性 grid gallery 探针：显式/隐式轨道、跨列、跨行与 gap 按 LTR/RTL 布局并打印放置。
//!
//! Run with `cargo run -p zenui-render --example grid_gallery --locked`.
//! 它不打开窗口，也不做像素断言；输出用于检查轨道几何、跨度与方向语义。

use zenui::prelude::*;
use zenui_render::{Direction, InteractionPaths, Scene, SceneEnv, Viewport};

fn gallery(_: Option<WindowCtx>) -> MountResult<MountPlan> {
    view! {
        <view class="grid grid-cols-3 gap-2 p-2 bg-surface" aria:label="board">
            <view class="col-span-2 h-10 bg-control" aria:label="header" />
            <view class="row-span-2 h-full bg-accent" aria:label="rail" />
            <view class="h-6 bg-control" aria:label="cell-a" />
            <view class="h-6 bg-control" aria:label="cell-b" />
            <view class="col-span-2 h-6 bg-control" aria:label="footer" />
        </view>
        <view
            class="grid grid-cols-none grid-flow-col auto-cols-6 auto-rows-4 gap-1"
            aria:label="implicit"
        >
            <view class="bg-control" aria:label="fixed-1" />
            <view class="bg-control" aria:label="fixed-2" />
            <view class="bg-control" aria:label="fixed-3" />
        </view>
    }
}

fn main() {
    let mut app = Runtime::new();
    app.mount(|| gallery(None)).expect("mount the grid gallery");
    let snapshot = app.presentation().expect("snapshot");
    let viewport = Viewport::new(360.0, 480.0, 1.0).expect("viewport");
    let labelled: Vec<(String, NodeId)> = snapshot
        .elements()
        .filter_map(|element| {
            element
                .semantics()
                .label()
                .map(|label| (label.to_owned(), element.id()))
        })
        .collect();
    for direction in [Direction::Ltr, Direction::Rtl] {
        let scene = Scene::build_with(
            &snapshot,
            viewport,
            &SceneEnv::default().with_direction(direction),
            &InteractionPaths::default(),
        )
        .expect("grid scene");
        println!("direction={direction:?}");
        for (label, id) in &labelled {
            let element = scene.node(*id).expect("a labelled element");
            let rect = element.rect();
            println!(
                "  {label}: x={} y={} size={}x{}",
                rect.x, rect.y, rect.width, rect.height
            );
        }
    }
}
