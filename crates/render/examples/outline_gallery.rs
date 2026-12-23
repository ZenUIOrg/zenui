//! 确定性 outline / focus ring gallery 探针：按类声明打印环宽、间隙、圆角与颜色。
//!
//! Run with `cargo run -p zenui-render --example outline_gallery --locked`.
//! 输出用于检查词表到绘制输入的解析与焦点模态；它不打开窗口，也不做像素断言。
//! 焦点环只在键盘模态下出现：同一快照分别按指针与键盘环境构建，元素矩形必须
//! 完全一致，环带落在边框盒之外。

use zenui::prelude::*;
use zenui_render::{InteractionPaths, Scene, SceneEnv, Viewport};

fn gallery(_: Option<WindowCtx>) -> MountResult<MountPlan> {
    view! {
        <view class="flex flex-col gap-4 p-8">
            <view aria:label="hairline" class="w-10 h-6 outline outline-ring" />
            <view
                aria:label="accent offset"
                class="w-10 h-6 rounded-md outline-2 outline-accent outline-offset-2"
            />
            <view
                aria:label="outer ring"
                class="w-10 h-6 rounded-lg ring outline-offset-1"
            />
            <button
                aria:label="keyboard focus"
                class="w-10 h-6 focus-visible:outline-2 focus-visible:outline-ring focus-visible:outline-offset-2"
            />
        </view>
    }
}

fn main() {
    let mut app = Runtime::new();
    app.mount(|| gallery(None))
        .expect("mount the outline gallery");
    app.focus("keyboard focus").expect("focus the ring button");
    let snapshot = app.presentation().expect("snapshot");
    let viewport = Viewport::new(320.0, 320.0, 1.0).expect("viewport");
    for (modality, focus_visible) in [("pointer", false), ("keyboard", true)] {
        let scene = Scene::build_with(
            &snapshot,
            viewport,
            &SceneEnv::default().with_focus_visible(focus_visible),
            &InteractionPaths::default(),
        )
        .expect("outline scene");
        println!("modality={modality}");
        for label in ["hairline", "accent offset", "outer ring", "keyboard focus"] {
            report(&snapshot, &scene, label);
        }
    }
}

fn report(snapshot: &PresentationSnapshot, scene: &Scene, label: &str) {
    let id = snapshot.find_label(label).expect("gallery element").id();
    let element = scene.node(id).expect("scene element");
    let style = element.resolved_style();
    let rect = element.rect();
    println!(
        "  {label}: rect={}x{}@({}, {}) width={} offset={} radius={:?} full={} color={:?}",
        rect.width,
        rect.height,
        rect.x,
        rect.y,
        style.outline_width(),
        style.outline_offset(),
        style.outline_radius(),
        style.is_outline_radius_full(),
        style.outline_color(),
    );
}
