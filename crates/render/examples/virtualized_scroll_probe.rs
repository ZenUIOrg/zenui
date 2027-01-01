//! 逐容器虚拟化的无宿主探针：打印行带视口与不同容器偏移下的挂载窗口。
//!
//! 运行：`cargo run -p zenui-render --example virtualized_scroll_probe`。
//! 场景由真实 runtime 快照构建；偏移是 `SceneEnv` 的宿主环境输入，不进入
//! 快照。窗口只由场景几何换算，探针本身不挂载或卸载行。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui_demo::{TodoFilter, TodoRow, TodoStore};
use zenui_render::{InteractionPaths, Scene, SceneEnv, ScrollOffset, Viewport};

const ROWS: usize = 10_000;
const ROW_HEIGHT: f32 = 20.0;
const LIST_HEIGHT: f32 = 320.0;

#[component]
fn ProbeList(store: TodoStore) -> MountResult<MountPlan> {
    let visible = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    let row_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || {
                let _ = seed_store.insert_batch((0..ROWS).map(|index| format!("row {index:05}")));
            }}>"Seed"</button>
            <view
                aria:label="outer"
                class="overflow-y-auto"
                style:height={once(px(400.0))}
            >
                <view
                    aria:label="list"
                    class="overflow-y-auto"
                    style:height={once(px(LIST_HEIGHT))}
                >
                    <view class="gap-0">
                        <For
                            each={visible}
                            store={store}
                            key={|row: &TodoRow| row.id}
                            row-height={px(ROW_HEIGHT)}
                        >
                            {move |row: RowView<TodoRow>| {
                                let title = row_store.title(row.id()).read_once()?;
                                view! {
                                    <view style:height={once(px(ROW_HEIGHT))}>
                                        <text>{once(title)}</text>
                                    </view>
                                }
                            }}
                        </For>
                    </view>
                </view>
                <view style:height={once(px(1_200.0))} />
            </view>
            <view style:height={once(px(1_000.0))} />
        </view>
    }
}

fn main() {
    let mut app = Runtime::new();
    let store = app.setup(TodoStore::new).expect("the probe store");
    let window = app
        .open_window("probe", move |_| {
            let store = store.clone();
            view! { <ProbeList store={store} /> }
        })
        .expect("open the probe window");
    app.click_label("seed").expect("seed ten thousand rows");
    let snapshot = app.presentation_of(window).expect("the published snapshot");
    let list = snapshot
        .find_label("list")
        .expect("the scroll container")
        .id();
    let band = snapshot.row_bands()[0];
    println!(
        "snapshot band: key={} total={} first={} container={:?} (list={list:?})",
        band.key(),
        band.total_rows(),
        band.first_row(),
        band.container()
    );

    let viewport = Viewport::new(900.0, 600.0, 1.0).expect("viewport");
    for requested in [0, 200, 5_000, i32::MAX] {
        let env =
            SceneEnv::default().with_scroll_offsets(vec![(list, ScrollOffset::new(0, requested))]);
        let scene = Scene::build_with(&snapshot, viewport, &env, &InteractionPaths::default())
            .expect("the probe scene");
        let band = scene.row_bands()[0];
        let window = scene.row_window_for(band).expect("a non-degenerate band");
        println!(
            "requested={requested} applied={} viewport={} window={:?} elements={} first_row={}",
            band.offset(),
            band.viewport_height(),
            window,
            scene.elements().len(),
            band.first_row()
        );
    }

    // 窗口根偏移与行带视口无关：嵌套容器里的列表不会被整页滚动带走。
    let env = SceneEnv::default().with_scroll_offset(300);
    let scene = Scene::build_with(&snapshot, viewport, &env, &InteractionPaths::default())
        .expect("the page-scrolled scene");
    let band = scene.row_bands()[0];
    println!(
        "page offset={} band offset={} window={:?}",
        scene.scroll_offset(),
        band.offset(),
        scene.row_window_for(band)
    );
}
