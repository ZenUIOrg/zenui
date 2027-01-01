#![allow(unused_braces)]

use zenui_macro::{component, view};
use zenui_runtime::RuntimeDiagnostic;
use zenui_runtime::prelude::*;

use crate::todo::{TodoFilter, TodoId, TodoRow, TodoStore};

/// 一个窗口化列表夹具：固定 20 点行高的 `For`，每行一个带标签按钮。
///
/// 行集通过 Seed / Swap / Reverse 按钮在事件阶段修改；测试只通过公开的
/// runtime/窗口接口观察挂载窗口、Node 身份与焦点。
#[component]
fn WindowedList(store: TodoStore) -> MountResult<MountPlan> {
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed = {
        let store = store.clone();
        move || {
            let _ = store.insert_batch((0..100).map(|index| format!("r{index}")));
        }
    };
    let swap = {
        let store = store.clone();
        move || {
            let mut ids: Vec<TodoId> = store.keys(TodoFilter::All);
            if ids.len() >= 2 {
                ids.swap(0, 1);
                let _ = store.reorder(&ids);
            }
        }
    };
    let reverse = {
        let store = store.clone();
        move || {
            let ids: Vec<TodoId> = store.keys(TodoFilter::All);
            let reversed: Vec<TodoId> = ids.into_iter().rev().collect();
            let _ = store.reorder(&reversed);
        }
    };
    let row_store = store.clone();

    view! {
        <view role="main">
            <text aria:label="Header">"windowed"</text>
            <button aria:label="Seed" on:click={move || seed()}>"Seed"</button>
            <button aria:label="Swap" on:click={move || swap()}>"Swap"</button>
            <button aria:label="Reverse" on:click={move || reverse()}>"Reverse"</button>
            <view class="gap-0">
                <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                    {move |row: RowView<TodoRow>| {
                        let title = row_store.title(row.id()).read_once()?;
                        let label = format!("Row {title}");
                        view! {
                            <view style:height={once(px(20.0))}>
                                <button aria:label={once(label)}>"row"</button>
                            </view>
                        }
                    }}
                </For>
            </view>
        </view>
    }
}

fn fixture() -> (Runtime, WindowCtx) {
    let mut app = Runtime::with_clock(FakeClock::new());
    let store = app.setup(TodoStore::new).expect("application setup");
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main").primary().sized(900, 700),
            move |_| {
                let store = store.clone();
                view! { <WindowedList store={store} /> }
            },
        )
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    app.click_label("Seed").expect("seed one hundred rows");
    (app, window)
}

fn band(app: &Runtime, window: WindowCtx) -> SnapshotRowBand {
    app.presentation_of(window)
        .expect("window snapshot")
        .row_bands()[0]
}

fn label_order(app: &Runtime, window: WindowCtx, wanted: &[&str]) -> Vec<String> {
    app.presentation_of(window)
        .expect("window snapshot")
        .elements()
        .filter_map(SnapshotElement::label)
        .filter(|label| wanted.contains(label))
        .map(str::to_owned)
        .collect()
}

#[component]
fn NonWindowedList() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    view! {
        <view>
            <button aria:label="Seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert_batch((0..1_001).map(|index| format!("r{index}")))?;
                Ok(())
            }}>"Seed"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| view! {
                    <text>{once(format!("Row {}", row.key().raw()))}</text>
                }}
            </For>
        </view>
    }
}

#[test]
fn a_non_windowed_for_over_the_threshold_reports_one_diagnostic_and_mounts_all() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <NonWindowedList /> }).expect("mount");
    app.click_label("Seed").expect("seed the full list");

    let report = app.refresh().expect("refresh");
    assert!(
        report.is_ok(),
        "the full-mount refresh reports no tree failure: {:?}",
        report.errors()
    );
    assert!(
        report
            .diagnostics()
            .contains(&RuntimeDiagnostic::NonWindowedFor { total_rows: 1_001 }),
        "the over-threshold For reports its full-mount cost: {:?}",
        report.diagnostics()
    );
    assert_eq!(
        app.texts()
            .iter()
            .filter(|text| text.starts_with("Row "))
            .count(),
        1_001,
        "the diagnostic does not change the full-mount behavior"
    );
    let report = app.refresh().expect("second refresh");
    assert!(
        report.is_ok(),
        "the second refresh reports no tree failure: {:?}",
        report.errors()
    );
    assert!(
        report.diagnostics().is_empty(),
        "the diagnostic is reported once per For"
    );
}

#[test]
fn take_diagnostics_drains_the_shared_queue_exactly_once() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <NonWindowedList /> }).expect("mount");
    app.click_label("Seed").expect("seed the full list");

    assert_eq!(
        app.take_diagnostics(),
        [RuntimeDiagnostic::NonWindowedFor { total_rows: 1_001 }],
        "the explicit drain returns the accumulated runtime diagnostics"
    );
    assert!(
        app.refresh()
            .expect("refresh after the drain")
            .diagnostics()
            .is_empty(),
        "the refresh report and the explicit drain share one queue"
    );
}

#[test]
fn a_windowed_for_mounts_only_the_requested_rows_and_remounts_fresh() {
    let (mut app, window) = fixture();
    let snapshot = app.presentation_of(window).expect("snapshot");
    let band = snapshot.row_bands()[0];
    assert_eq!(band.total_rows(), 100, "the whole list is declared");
    assert_eq!(band.first_row(), 0);
    assert!(
        snapshot.find_label("Header").is_some(),
        "chrome stays mounted"
    );
    assert!(snapshot.find_label("Row r0").is_some());
    assert!(
        snapshot.find_label("Row r40").is_none(),
        "rows outside the default window are not mounted"
    );
    let first = snapshot.find_label("Row r0").expect("row zero").id();
    let first_instance = app.for_items()[0].instance;

    let report = app
        .set_row_window(window, band.key(), 40, 10)
        .expect("apply the window");
    assert!(
        report.is_ok(),
        "a clean scroll reports no tree failure: {:?}",
        report.errors()
    );
    assert!(report.changed(), "the requested window differs");
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(snapshot.row_bands()[0].first_row(), 40);
    assert_eq!(snapshot.row_bands()[0].total_rows(), 100);
    assert!(snapshot.find_label("Row r40").is_some());
    assert!(snapshot.find_label("Row r49").is_some());
    assert!(snapshot.find_label("Row r50").is_none());
    assert!(snapshot.find_label("Row r0").is_none());
    assert!(snapshot.find_label("Header").is_some());
    assert_eq!(
        app.node_status(first),
        NodeStatus::Stale,
        "a row outside the window is unmounted"
    );

    let report = app
        .set_row_window(window, band.key(), 0, 10)
        .expect("return to the top");
    assert!(
        report.is_ok(),
        "returning to the top reports no tree failure: {:?}",
        report.errors()
    );
    assert!(report.changed());
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(snapshot.row_bands()[0].first_row(), 0);
    let remounted = snapshot
        .find_label("Row r0")
        .expect("row zero is back")
        .id();
    assert_ne!(remounted, first, "a re-entering row gets a fresh NodeId");
    assert!(
        app.for_items()[0].instance > first_instance,
        "a re-entering row mounts a fresh instance"
    );
    assert_eq!(app.node_status(first), NodeStatus::Stale);
    assert_eq!(app.node_status(remounted), NodeStatus::Live);
}

#[test]
fn focus_keeps_a_row_one_outside_the_window_but_drops_it_further() {
    let (mut app, window) = fixture();
    app.focus("Row r0").expect("focus the first row");
    let band = band(&app, window);

    let report = app
        .set_row_window(window, band.key(), 1, 10)
        .expect("scroll one row down");
    assert!(
        report.is_ok(),
        "the grace scroll reports no tree failure: {:?}",
        report.errors()
    );
    assert!(report.changed());
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(
        snapshot.row_bands()[0].first_row(),
        0,
        "the grace window expands upward to keep the focused row"
    );
    assert!(snapshot.find_label("Row r0").is_some());
    assert!(snapshot.focus().is_some());
    assert_eq!(
        app.focused().and_then(|info| info.label),
        Some(String::from("Row r0"))
    );

    let report = app
        .set_row_window(window, band.key(), 5, 10)
        .expect("scroll far down");
    assert!(
        report.is_ok(),
        "the far scroll reports no tree failure: {:?}",
        report.errors()
    );
    assert!(report.changed());
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(snapshot.row_bands()[0].first_row(), 5);
    assert!(
        snapshot.find_label("Row r0").is_none(),
        "the focused row is unmounted beyond one row of grace"
    );
    assert_eq!(
        snapshot.focus(),
        None,
        "the runtime clears focus instead of settling to a neighbour"
    );
    assert!(app.focused().is_none());
}

#[test]
fn tab_traverses_only_the_mounted_window_and_leaves_at_its_boundary() {
    let (mut app, window) = fixture();
    let band = band(&app, window);
    let report = app
        .set_row_window(window, band.key(), 20, 5)
        .expect("mount rows 20..24");
    assert!(
        report.is_ok(),
        "mounting the tab rows reports no tree failure: {:?}",
        report.errors()
    );

    app.focus("Row r20").expect("focus the first mounted row");
    for expected in ["Row r21", "Row r22", "Row r23", "Row r24"] {
        app.focus_next().expect("traverse the mounted rows");
        assert_eq!(
            app.focused().and_then(|info| info.label),
            Some(String::from(expected)),
            "Tab stays inside the mounted window"
        );
    }
    // 最后一个已挂载行之后，Tab 离开列表去下一个可聚焦元素；
    // 窗口外的行在滚动挂载它们之前不可遍历。
    app.focus_next().expect("leave the list at its boundary");
    assert_eq!(
        app.focused().and_then(|info| info.label),
        Some(String::from("Seed")),
        "Tab leaves the list instead of mounting an off-window row"
    );
}

#[test]
fn a_band_outside_the_tree_is_rejected_as_stale() {
    let (mut app, window) = fixture();
    let band = band(&app, window).key();
    assert!(
        matches!(
            app.set_row_window(window, band.wrapping_add(1), 0, 10),
            Err(WindowError::Stale)
        ),
        "an obsolete band key is rejected instead of mounting rows"
    );
}

#[test]
fn reordering_rows_rewindows_without_duplicating_keys() {
    let (mut app, window) = fixture();
    let band = band(&app, window);
    let report = app
        .set_row_window(window, band.key(), 0, 10)
        .expect("keep the first window");
    assert!(
        report.is_ok(),
        "keeping the first window reports no tree failure: {:?}",
        report.errors()
    );

    app.click_label("Reverse").expect("reverse the model");
    let snapshot = app.presentation_of(window).expect("snapshot");
    let band = snapshot.row_bands()[0];
    assert_eq!(band.total_rows(), 100);
    assert_eq!(band.first_row(), 0);
    assert!(
        snapshot.find_label("Row r99").is_some(),
        "the first window shows the new business order"
    );
    assert!(snapshot.find_label("Row r90").is_some());
    assert!(
        snapshot.find_label("Row r0").is_none(),
        "the old tail is outside the window"
    );
    assert_eq!(
        app.for_items().len(),
        10,
        "the window still mounts ten unique rows"
    );
}

#[test]
fn reorder_keeps_an_in_window_focused_row_and_drops_one_that_leaves() {
    let (mut app, window) = fixture();
    let band = band(&app, window);
    let report = app
        .set_row_window(window, band.key(), 0, 10)
        .expect("keep the first window");
    assert!(
        report.is_ok(),
        "keeping the first window reports no tree failure: {:?}",
        report.errors()
    );

    let snapshot = app.presentation_of(window).expect("snapshot");
    let first = snapshot.find_label("Row r0").expect("row zero").id();
    let focused = snapshot.find_label("Row r1").expect("row one").id();
    app.focus("Row r1").expect("focus the second row");

    app.click_label("Swap").expect("swap the first two rows");
    assert_eq!(
        label_order(&app, window, &["Row r0", "Row r1"]),
        vec![String::from("Row r1"), String::from("Row r0")],
        "a non-reversal reorder really swaps the mounted rows"
    );
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(
        snapshot.find_label("Row r1").expect("row one").id(),
        focused,
        "an in-window reorder keeps the row's mounted node"
    );
    assert_eq!(
        snapshot.find_label("Row r0").expect("row zero").id(),
        first,
        "the other swapped row keeps its node too"
    );
    assert_eq!(
        snapshot.focus(),
        Some(focused),
        "focus follows the row identity through an in-window reorder"
    );

    app.click_label("Reverse").expect("reverse the whole model");
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(
        app.node_status(focused),
        NodeStatus::Stale,
        "the focused row leaves the window"
    );
    assert_eq!(
        snapshot.focus(),
        None,
        "focus is dropped instead of settling on a stale node"
    );
    assert!(
        snapshot.find_label("Row r99").is_some(),
        "the window rewinds to the new head"
    );
}

/// 滚动容器 > 零间距内容视图 > `Show` > 窗口化 `For`。
///
/// 行带所属容器是最近的垂直裁剪祖先：普通视图与 `Show` 透传，不改变归属。
#[component]
fn NestedWindowedList() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let visible = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    let show_store = store.clone();
    let open = signal(true);
    view! {
        <view>
            <button aria:label="Seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert_batch((0..100).map(|index| format!("r{index}")))?;
                Ok(())
            }}>"Seed"</button>
            <view
                aria:label="outer"
                class="overflow-y-auto"
                style:height={once(px(200.0))}
            >
                <view aria:label="content" class="gap-0">
                    <Show when={open}>
                        {{
                            let show_store = show_store.clone();
                            ChildrenFactory::from(move || {
                                let for_store = show_store.clone();
                                view! {
                                    <For
                                        each={visible}
                                        store={for_store}
                                        key={|row: &TodoRow| row.id}
                                        row-height={px(20.0)}
                                    >
                                        {move |row: RowView<TodoRow>| view! {
                                            <text>{once(format!("Row {}", row.key().raw()))}</text>
                                        }}
                                    </For>
                                }
                            })
                        }}
                    </Show>
                </view>
            </view>
        </view>
    }
}

#[test]
fn a_nested_windowed_for_reports_its_scroll_container() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <NestedWindowedList /> })
        .expect("mount");
    app.click_label("Seed").expect("seed one hundred rows");
    let snapshot = app.presentation().expect("snapshot");
    let band = snapshot.row_bands()[0];
    let outer = snapshot
        .find_label("outer")
        .expect("the scroll container")
        .id();
    let content = snapshot
        .find_label("content")
        .expect("the content view")
        .id();
    assert_eq!(
        band.container(),
        Some(outer),
        "the nearest clipping ancestor is the band's container"
    );
    assert_ne!(
        band.container(),
        Some(content),
        "a non-clipping content view does not own the band"
    );
}

#[test]
fn a_batch_with_a_stale_nested_band_applies_none() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = app
        .open_window("nested", |_| view! { <NestedWindowedList /> })
        .expect("open the nested window");
    app.click_label("Seed").expect("seed one hundred rows");
    let band = app
        .presentation_of(window)
        .expect("window snapshot")
        .row_bands()[0]
        .key();
    assert!(
        matches!(
            app.set_row_windows(
                window,
                &[
                    (band, RowWindow::new(10, 5)),
                    (band.wrapping_add(7), RowWindow::new(20, 5)),
                ],
            ),
            Err(WindowError::Stale)
        ),
        "one stale key rejects the whole batch, including the live nested band"
    );
    let snapshot = app.presentation_of(window).expect("window snapshot");
    assert_eq!(
        snapshot.row_bands()[0].first_row(),
        0,
        "the rejected batch mounted no rows"
    );
}

#[test]
fn a_windowed_for_without_a_clipping_ancestor_belongs_to_the_window_root() {
    let (app, window) = fixture();
    let snapshot = app.presentation_of(window).expect("window snapshot");
    assert_eq!(
        snapshot.row_bands()[0].container(),
        None,
        "the root-hosted list keeps the window-root viewport"
    );
}

#[component]
fn WindowedDirectRowSiblingPeer(store: TodoStore) -> MountResult<MountPlan> {
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    view! {
        <view class="gap-0">
            <button
                aria:label="Seed"
                on:click={move || {
                    let _ = seed_store.insert_batch((0..40).map(|i| format!("r{i}")));
                }}
            >"Seed"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                {move |_row: RowView<TodoRow>| view! {
                    <view class="peer peer-hover:bg-[#ff0000] h-[20px]" />
                }}
            </For>
        </view>
    }
}

#[component]
fn WindowedInternalPeerAndSharedCss(store: TodoStore) -> MountResult<MountPlan> {
    css! {
        .inner-a:hover + .inner-b, .row-shell {
            opacity: 0.5;
        }
        .row-shell {
            height: 20px;
        }
    }
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    view! {
        <view class="gap-0">
            <button
                aria:label="Seed"
                on:click={move || {
                    let _ = seed_store.insert_batch((0..40).map(|i| format!("r{i}")));
                }}
            >"Seed"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                {move |_row: RowView<TodoRow>| view! {
                    <view class="row-shell flex flex-row">
                        <view class="peer inner-a w-[10px] h-[10px]" />
                        <view class="peer-hover:bg-[#00ff00] inner-b w-[10px] h-[10px]" />
                    </view>
                }}
            </For>
        </view>
    }
}

#[test]
fn windowed_for_direct_row_root_sibling_relation_emits_diagnostic_once_and_skips_internal_peer() {
    // 1. 直接行根声明 peer-hover（兄弟关系选择器）时，首次窗口化挂载恰好报告 1 条诊断，滚动不重复。
    let mut app = Runtime::with_clock(FakeClock::new());
    let store = app.setup(TodoStore::new).expect("store");
    let window = app
        .open_window("main", move |_| {
            let store = store.clone();
            view! { <WindowedDirectRowSiblingPeer store={store} /> }
        })
        .expect("open");
    app.click_label("Seed").expect("seed");
    let diags = app.take_diagnostics();
    let sib_diags: Vec<_> = diags
        .iter()
        .filter(|d| matches!(d, RuntimeDiagnostic::WindowedForSiblingRelation { .. }))
        .collect();
    assert_eq!(
        sib_diags.len(),
        1,
        "direct row root with sibling relation must emit exactly one diagnostic, got {diags:?}"
    );
    assert!(
        sib_diags[0].suggestion().is_some(),
        "WindowedForSiblingRelation must carry an actionable suggestion"
    );

    let band_key = app.presentation_of(window).unwrap().row_bands()[0].key();
    app.set_row_window(window, band_key, 10, 8)
        .expect("scroll window");
    let after_scroll = app.take_diagnostics();
    assert!(
        after_scroll
            .iter()
            .all(|d| !matches!(d, RuntimeDiagnostic::WindowedForSiblingRelation { .. })),
        "scrolling a windowed For must not re-emit WindowedForSiblingRelation"
    );

    // 2. 行内部子节点使用 peer 或组件作用域 css! 对内部子节点声明 `+` 兄弟规则时，零误报。
    let mut clean_app = Runtime::with_clock(FakeClock::new());
    let clean_store = clean_app.setup(TodoStore::new).expect("clean store");
    let _w2 = clean_app
        .open_window("clean", move |_| {
            let clean_store = clean_store.clone();
            view! { <WindowedInternalPeerAndSharedCss store={clean_store} /> }
        })
        .expect("open clean");
    clean_app.click_label("Seed").expect("seed clean");
    let clean_diags = clean_app.take_diagnostics();
    assert!(
        clean_diags
            .iter()
            .all(|d| !matches!(d, RuntimeDiagnostic::WindowedForSiblingRelation { .. })),
        "row-internal peer and scoped inner sibling rules must not false-positive on direct row root, got {clean_diags:?}"
    );
}

#[component]
fn WindowedSemanticAttrRowRootSibling(store: TodoStore) -> MountResult<MountPlan> {
    css! {
        [data-state="open"] + [data-state="open"] {
            opacity: 0.5;
        }
    }
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    view! {
        <view class="gap-0">
            <button
                aria:label="Seed"
                on:click={move || {
                    let _ = seed_store.insert_batch((0..20).map(|i| format!("s{i}")));
                }}
            >"Seed"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                {move |_row: RowView<TodoRow>| view! {
                    <view expanded={true} class="h-[20px]" />
                }}
            </For>
        </view>
    }
}

#[component]
fn WindowedTransparentNestedForSibling(
    store: TodoStore,
    inner_store: TodoStore,
) -> MountResult<MountPlan> {
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let inner_rows = {
        let inner_store = inner_store.clone();
        memo(move || inner_store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    let seed_inner = inner_store.clone();
    view! {
        <view class="gap-0">
            <button
                aria:label="Seed"
                on:click={move || {
                    let _ = seed_inner.insert("item");
                    let _ = seed_store.insert_batch((0..20).map(|i| format!("n{i}")));
                }}
            >"Seed"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                {move |_row: RowView<TodoRow>| {
                    let inner_store = inner_store.clone();
                    view! {
                        <For each={inner_rows} store={inner_store} key={|r: &TodoRow| r.id}>
                            {move |_inner: RowView<TodoRow>| view! {
                                <view class="peer peer-hover:bg-[#ff0000] h-[20px]" />
                            }}
                        </For>
                    }
                }}
            </For>
        </view>
    }
}

#[test]
fn windowed_for_sibling_diagnostic_covers_semantic_attrs_and_transparent_nested_for() {
    let mut sem_app = Runtime::with_clock(FakeClock::new());
    let sem_store = sem_app.setup(TodoStore::new).expect("sem store");
    let _w1 = sem_app
        .open_window("sem", move |_| {
            let sem_store = sem_store.clone();
            view! { <WindowedSemanticAttrRowRootSibling store={sem_store} /> }
        })
        .expect("open sem");
    sem_app.click_label("Seed").expect("seed sem");
    let sem_diags = sem_app.take_diagnostics();
    assert_eq!(
        sem_diags
            .iter()
            .filter(|d| matches!(d, RuntimeDiagnostic::WindowedForSiblingRelation { .. }))
            .count(),
        1,
        "projected semantic data-state row root sibling selector must emit diagnostic, got {sem_diags:?}"
    );

    let mut nested_app = Runtime::with_clock(FakeClock::new());
    let (nested_store, inner_store) = nested_app
        .setup(|| (TodoStore::new(), TodoStore::new()))
        .expect("stores");
    let _w2 = nested_app
        .open_window("nested", move |_| {
            let nested_store = nested_store.clone();
            let inner_store = inner_store.clone();
            view! {
                <WindowedTransparentNestedForSibling
                    store={nested_store}
                    inner_store={inner_store}
                />
            }
        })
        .expect("open nested");
    nested_app.click_label("Seed").expect("seed nested");
    let nested_diags = nested_app.take_diagnostics();
    assert_eq!(
        nested_diags
            .iter()
            .filter(|d| matches!(d, RuntimeDiagnostic::WindowedForSiblingRelation { .. }))
            .count(),
        1,
        "transparent nested For emitting direct sibling row roots must emit diagnostic, got {nested_diags:?}"
    );
}
