//! 验收：窗口化 `For` 的挂载窗口跟随所属滚动容器视口（ADR-0011、ADR-0048）。
//!
//! 行带在场景中按布局祖先链解析出最近的垂直裁剪视口；宿主只用这一份几何
//! 换算每个行带的 `(first, count)`。用例覆盖嵌套容器、双轴偏移、容器尺寸
//! 变化、滚到末尾、裁剪但不滚动的容器、RTL 与空/短列表。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui_demo::{TodoFilter, TodoRow, TodoStore};
use zenui_render::{Direction, InteractionPaths, Scene, SceneEnv, ScrollOffset, Viewport};

const ROW_HEIGHT: f32 = 20.0;
const LIST_HEIGHT: f32 = 320.0;
const ROWS: usize = 10_000;

/// 外层滚动容器包住内层列表；列表里是 10k 行窗口化 `For`。
///
/// 外层容器有自己的填充内容，因此内外两个偏移互不相干：行带必须跟随
/// 内层列表，而不是外层或窗口根。
#[component]
fn NestedVirtualList(store: TodoStore, rows: usize) -> MountResult<MountPlan> {
    let visible = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let list_height = signal(px(LIST_HEIGHT));
    let seed_store = store.clone();
    let row_store = store.clone();
    view! {
        <view role="main">
            <button aria:label="seed" on:click={move || {
                let _ = seed_store.insert_batch((0..rows).map(|index| format!("row {index:05}")));
            }}>"Seed"</button>
            <button aria:label="grow" on:click={move || list_height.set(px(LIST_HEIGHT * 2.0))}>"Grow"</button>
            <view
                aria:label="outer"
                class="overflow-y-auto"
                style:height={once(px(400.0))}
            >
                <view
                    aria:label="list"
                    class="overflow-y-auto"
                    style:height={list_height}
                >
                    <view aria:label="content" class="gap-0">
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

/// 一个裁剪但不接受用户滚动的容器；它的 padding box 仍是行带视口。
#[component]
fn ClippedVirtualList(store: TodoStore, rows: usize) -> MountResult<MountPlan> {
    let visible = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    let row_store = store.clone();
    view! {
        <view role="main">
            <button aria:label="seed" on:click={move || {
                let _ = seed_store.insert_batch((0..rows).map(|index| format!("row {index:05}")));
            }}>"Seed"</button>
            <view
                aria:label="clip"
                class="overflow-hidden"
                style:height={once(px(LIST_HEIGHT))}
            >
                <view aria:label="clip-content" class="gap-0">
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
        </view>
    }
}

fn nested_app(rows: usize) -> (Runtime, WindowCtx) {
    let mut app = Runtime::new();
    let store = app.setup(TodoStore::new).expect("the fixture store");
    let window = app
        .open_window("main", move |_| {
            let store = store.clone();
            view! { <NestedVirtualList store={store} rows={rows} /> }
        })
        .expect("open the nested window");
    app.click_label("seed").expect("seed the rows");
    (app, window)
}

fn clipped_app(rows: usize) -> (Runtime, WindowCtx) {
    let mut app = Runtime::new();
    let store = app.setup(TodoStore::new).expect("the fixture store");
    let window = app
        .open_window("main", move |_| {
            let store = store.clone();
            view! { <ClippedVirtualList store={store} rows={rows} /> }
        })
        .expect("open the clipped window");
    app.click_label("seed").expect("seed the rows");
    (app, window)
}

fn viewport() -> Viewport {
    Viewport::new(900.0, 600.0, 1.0).expect("viewport")
}

fn scene_with(snapshot: &PresentationSnapshot, env: &SceneEnv) -> Scene {
    Scene::build_with(snapshot, viewport(), env, &InteractionPaths::default())
        .expect("the scene builds")
}

fn list_node(snapshot: &PresentationSnapshot, label: &str) -> NodeId {
    snapshot
        .find_label(label)
        .unwrap_or_else(|| panic!("no element labelled {label:?}"))
        .id()
}

#[test]
fn a_nested_windowed_list_windows_against_its_inner_container() {
    let (app, window) = nested_app(ROWS);
    let snapshot = app.presentation_of(window).expect("the window snapshot");
    let outer = list_node(&snapshot, "outer");
    let list = list_node(&snapshot, "list");
    let base = scene_with(&snapshot, &SceneEnv::default());
    let band = base.row_bands()[0];

    assert_eq!(band.total_rows(), ROWS);
    assert_eq!(
        band.container(),
        Some(list),
        "the band follows the inner scroll container, not the outer one"
    );
    assert_eq!(band.viewport_height(), LIST_HEIGHT);
    assert_eq!(band.offset(), 0);
    assert_eq!(
        base.row_window_for(band),
        Some((0, 16)),
        "320 points show 16 rows of 20"
    );
    assert!(
        base.elements().len() < 300,
        "only the mounted window is laid out, not 10k rows"
    );
    assert!(snapshot.find_label("row 09999").is_none());

    // 内层偏移推进窗口；外层偏移不参与。
    let inner_offset =
        SceneEnv::default().with_scroll_offsets(vec![(list, ScrollOffset::new(0, 200))]);
    let inner = scene_with(&snapshot, &inner_offset);
    let inner_band = inner.row_bands()[0];
    assert_eq!(inner_band.offset(), 200);
    assert_eq!(
        inner.row_window_for(inner_band),
        Some((10, 16)),
        "the inner container's offset selects the mounted rows"
    );
    assert_eq!(
        snapshot.row_bands()[0].first_row(),
        0,
        "the scene reports the window; only the runtime mounts rows"
    );

    let outer_only = SceneEnv::default()
        .with_scroll_offset(300)
        .with_scroll_offsets(vec![(outer, ScrollOffset::new(0, 120))]);
    let page = scene_with(&snapshot, &outer_only);
    let page_band = page.row_bands()[0];
    assert_eq!(
        page_band.offset(),
        0,
        "neither the page nor the outer row moves the band viewport"
    );
    assert_eq!(page.row_window_for(page_band), Some((0, 16)));
    assert!(
        page.scroll_offset() > 0
            || page
                .scroll_container(Some(outer))
                .is_some_and(|c| c.offset().y() > 0),
        "the page and outer container really scrolled"
    );
}

#[test]
fn a_horizontal_offset_leaves_the_vertical_window_unchanged() {
    let (app, window) = nested_app(ROWS);
    let snapshot = app.presentation_of(window).expect("the window snapshot");
    let list = list_node(&snapshot, "list");
    let env = SceneEnv::default().with_scroll_offsets(vec![(list, ScrollOffset::new(120, 0))]);
    let scene = scene_with(&snapshot, &env);
    let band = scene.row_bands()[0];
    assert_eq!(band.offset(), 0, "only the vertical offset selects rows");
    assert_eq!(scene.row_window_for(band), Some((0, 16)));
}

#[test]
fn scrolling_the_container_to_its_end_mounts_the_last_rows() {
    let (app, window) = nested_app(ROWS);
    let snapshot = app.presentation_of(window).expect("the window snapshot");
    let list = list_node(&snapshot, "list");
    let env = SceneEnv::default().with_scroll_offsets(vec![(list, ScrollOffset::new(0, i32::MAX))]);
    let scene = scene_with(&snapshot, &env);
    let band = scene.row_bands()[0];
    let container = scene
        .scroll_container(Some(list))
        .expect("the list metrics");
    assert_eq!(band.offset(), container.max_offset().y());
    let (first, count) = scene.row_window_for(band).expect("a non-degenerate band");
    assert_eq!(
        first + count,
        ROWS,
        "the window ends exactly at the declared row count"
    );
    assert_eq!(count, 16);
    assert_eq!(first, ROWS - 16);
}

#[test]
fn resizing_the_container_grows_the_window_without_remounting_the_list() {
    let (mut app, window) = nested_app(ROWS);
    let lines = app.presentation_of(window).expect("the window snapshot");
    let list = list_node(&lines, "list");
    let base = scene_with(&lines, &SceneEnv::default());
    assert_eq!(base.row_bands()[0].viewport_height(), LIST_HEIGHT);
    assert_eq!(base.row_window_for(base.row_bands()[0]), Some((0, 16)));

    app.click_label("grow").expect("grow the list container");
    let taller = app.presentation_of(window).expect("the resized snapshot");
    let scene = scene_with(&taller, &SceneEnv::default());
    let band = scene.row_bands()[0];
    assert_eq!(band.container(), Some(list));
    assert_eq!(band.viewport_height(), LIST_HEIGHT * 2.0);
    assert_eq!(
        scene.row_window_for(band),
        Some((0, 32)),
        "the larger viewport asks for twice the rows"
    );
    assert_eq!(taller.row_bands()[0].total_rows(), ROWS);
}

#[test]
fn a_clipping_container_that_cannot_scroll_still_scopes_the_window() {
    let (app, window) = clipped_app(ROWS);
    let snapshot = app.presentation_of(window).expect("the window snapshot");
    let clip = list_node(&snapshot, "clip");
    let env = SceneEnv::default().with_scroll_offsets(vec![(clip, ScrollOffset::new(0, 200))]);
    let scene = scene_with(&snapshot, &env);
    let band = scene.row_bands()[0];
    assert_eq!(band.container(), Some(clip));
    assert_eq!(band.offset(), 0, "hidden containers do not accept scroll");
    assert_eq!(band.viewport_height(), LIST_HEIGHT);
    assert_eq!(
        scene.row_window_for(band),
        Some((0, 16)),
        "the clip box bounds the visible rows even without scrolling"
    );
}

#[test]
fn an_empty_or_short_list_keeps_a_degenerate_or_capped_window() {
    let (app, window) = nested_app(3);
    let snapshot = app.presentation_of(window).expect("the short snapshot");
    let scene = scene_with(&snapshot, &SceneEnv::default());
    let band = scene.row_bands()[0];
    assert_eq!(band.total_rows(), 3);
    assert_eq!(
        scene.row_window_for(band),
        Some((0, 3)),
        "a short list never mounts past its declared rows"
    );

    let (empty, empty_window) = nested_app(0);
    let snapshot = empty
        .presentation_of(empty_window)
        .expect("the empty snapshot");
    let scene = scene_with(&snapshot, &SceneEnv::default());
    if let Some(band) = scene.row_bands().first() {
        assert_eq!(band.total_rows(), 0);
        assert_eq!(
            scene.row_window_for(*band),
            None,
            "an empty band has no rows to mount"
        );
    }
}

#[test]
fn rtl_keeps_the_same_vertical_window() {
    let (app, window) = nested_app(ROWS);
    let snapshot = app.presentation_of(window).expect("the window snapshot");
    let list = list_node(&snapshot, "list");
    let env = SceneEnv::default()
        .with_direction(Direction::Rtl)
        .with_scroll_offsets(vec![(list, ScrollOffset::new(0, 200))]);
    let scene = scene_with(&snapshot, &env);
    let band = scene.row_bands()[0];
    assert_eq!(band.container(), Some(list));
    assert_eq!(
        scene.row_window_for(band),
        Some((10, 16)),
        "vertical row windows do not depend on inline direction"
    );
}
