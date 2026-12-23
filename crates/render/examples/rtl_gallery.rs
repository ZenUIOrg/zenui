//! 确定性 RTL gallery 探针：同一棵小界面分别按 LTR/RTL 布局并打印几何。
//!
//! Run with `cargo run -p zenui-render --example rtl_gallery --locked`.
//! 输出用于检查行顺序、start/end 文本对齐、滚动条侧与方向性图标标记；
//! 它不打开窗口，也不做像素断言。

use zenui::prelude::*;
use zenui_render::{Direction, InteractionPaths, Scene, SceneEnv, Viewport};

fn gallery(_: Option<WindowCtx>) -> MountResult<MountPlan> {
    view! {
        <view>
            <view class="flex flex-row w-full" style:height={once(px(48.0))}>
                <button aria:label="Save">"Save"</button>
                <text
                    aria:label="Title"
                    class="text-start"
                    style:width={once(px(240.0))}
                >
                    "Account"
                </text>
                <text
                    aria:label="Chevron"
                    class="rtl:-scale-x-100 text-end"
                    style:width={once(px(40.0))}
                >
                    ">"
                </text>
            </view>
            <view style:height={once(px(1200.0))} />
        </view>
    }
}

fn main() {
    let mut app = Runtime::new();
    app.mount(|| gallery(None)).expect("mount the RTL gallery");
    let snapshot = app.presentation().expect("snapshot");
    let viewport = Viewport::new(480.0, 320.0, 1.0).expect("viewport");
    for direction in [Direction::Ltr, Direction::Rtl] {
        let scene = Scene::build_with(
            &snapshot,
            viewport,
            &SceneEnv::default().with_direction(direction),
            &InteractionPaths::default(),
        )
        .expect("scene");
        let bar = scene.scrollbar().expect("the gallery scrolls");
        println!(
            "direction={direction:?} scrollbar_x={} scrollbar_width={}",
            bar.track().x,
            bar.track().width
        );
        for label in ["Save", "Title", "Chevron"] {
            let id = snapshot.find_label(label).expect("label").id();
            let element = scene.node(id).expect("scene element");
            let first_glyph = element
                .text()
                .iter()
                .flat_map(|run| run.glyphs())
                .map(|glyph| glyph.x)
                .fold(f32::MAX, f32::min);
            println!(
                "  {label}: x={} text_align={:?} starts_at_right={} rtl_flipped={}",
                element.rect().x,
                element.resolved_style().text_align(),
                element.rect().right() - first_glyph < 8.0,
                element.world_transform_components()[0] < 0.0,
            );
        }
    }
}
