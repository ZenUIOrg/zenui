//! `ScrollView` 组件的无宿主探针：打印逐轴容器、覆盖式滚动条与偏移夹取。
//!
//! 运行：`cargo run -p zenui-render --example scroll_view_probe`。
//! 组件在无窗口 runtime 上挂载，场景用固定视口构建；不需要 GPU 或平台宿主。
//! 这是 gallery crate 交付前的可见/几何探针，不进入顶层测试预算。

use zenui::prelude::*;
use zenui::ui::{ScrollView, ScrollViewAxes, ScrollViewOptions, ScrollViewScrollbar};
use zenui_render::{InteractionPaths, Scene, SceneEnv, ScrollOffset, Viewport};

fn main() {
    let mut runtime = Runtime::new();
    runtime
        .mount(|| {
            view! {
                <view>
                    <ScrollView
                        label="List"
                        options={ScrollViewOptions::default()
                            .max_height(px(120.0))
                            .scrollbar(ScrollViewScrollbar::Thin)}
                    >
                        <view
                            aria:label="Tall"
                            style:width={once(px(160.0))}
                            style:height={once(px(400.0))}
                        />
                    </ScrollView>
                    <ScrollView
                        label="Strip"
                        options={ScrollViewOptions::default()
                            .axes(ScrollViewAxes::Horizontal)
                            .width(px(240.0))
                            .height(px(48.0))}
                    >
                        <view
                            aria:label="Wide"
                            style:width={once(px(600.0))}
                            style:height={once(px(32.0))}
                        />
                    </ScrollView>
                </view>
            }
        })
        .expect("mount");

    let snapshot = runtime.presentation().expect("snapshot");
    let list = snapshot.find_label("List").expect("List").id();
    let strip = snapshot.find_label("Strip").expect("Strip").id();
    let viewport = Viewport::new(480.0, 320.0, 1.0).expect("viewport");

    let scenarios = [
        ("initial", Vec::new()),
        (
            "scrolled",
            vec![
                (list, ScrollOffset::new(0, 200)),
                (strip, ScrollOffset::new(300, 0)),
            ],
        ),
        (
            "over-max clamps",
            vec![
                (list, ScrollOffset::new(0, 100_000)),
                (strip, ScrollOffset::new(100_000, 0)),
            ],
        ),
    ];
    for (description, offsets) in scenarios {
        let env = SceneEnv::default().with_scroll_offsets(offsets);
        let scene = Scene::build_with(&snapshot, viewport, &env, &InteractionPaths::default())
            .expect("scene");
        println!("== {description}");
        for container in scene.scroll_containers() {
            if container.node().is_none() {
                continue;
            }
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
        for bar in scene.scrollbars() {
            if bar.container().is_none() {
                continue;
            }
            println!(
                "bar {:?}/{:?}: track={:?} thumb={:?}",
                bar.container(),
                bar.axis(),
                bar.track(),
                bar.thumb(),
            );
        }
    }
}
