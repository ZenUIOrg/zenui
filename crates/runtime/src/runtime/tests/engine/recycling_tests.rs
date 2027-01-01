#![allow(unused_braces)]

use crate::prelude::*;
use crate::runtime::tests::todo_fixture::{TodoFilter, TodoRow, TodoStore};
use crate::runtime::*;

/// 一行一个组件、一个元素与一个 click handler：覆盖元素、组件与事件槽位。
#[component]
fn RecycledRow(id: RowId, store: TodoStore) -> MountResult<MountPlan> {
    let title = store.title(id).read_once()?;
    let label = format!("Row {title}");
    view! {
        <view style:height={once(px(20.0))}>
            <button aria:label={once(label)} on:click={move || {}}>"row"</button>
        </view>
    }
}

#[component]
fn RecycledList(store: TodoStore) -> MountResult<MountPlan> {
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    let seed = move || {
        seed_store
            .insert_batch((0..200).map(|index| format!("r{index}")))
            .expect("seed the rows");
    };
    let row_store = store.clone();
    view! {
        <view role="main">
            <button aria:label="Seed" on:click={move || seed()}>"Seed"</button>
            <view class="gap-0">
                <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                    {move |row: RowView<TodoRow>| {
                        let store = row_store.clone();
                        view! {
                            <RecycledRow id={row.id()} store={store} />
                        }
                    }}
                </For>
            </view>
        </view>
    }
}

fn fixture() -> (Runtime, WindowCtx, u64) {
    let mut app = Runtime::with_clock(FakeClock::new());
    let store = app.setup(TodoStore::new).expect("application setup");
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main").primary().sized(900, 700),
            move |_| {
                let store = store.clone();
                view! { <RecycledList store={store} /> }
            },
        )
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    app.click_label("Seed").expect("seed the rows");
    let band = app.presentation_of(window).expect("snapshot").row_bands()[0].key();
    (app, window, band)
}

/// 当前所有挂载存储的长度；槽位复用时这些长度不随挂载次数增长。
fn store_lengths(app: &Runtime) -> (usize, usize, usize, usize) {
    let state = app.state.borrow();
    (
        state.elements.len(),
        state.components.len(),
        state.events.len(),
        state.owners.len(),
    )
}

#[test]
fn windowed_remounts_recycle_slots_and_keep_stale_ids() {
    let (mut app, window, band) = fixture();
    let baseline = store_lengths(&app);
    let first = app
        .presentation_of(window)
        .expect("snapshot")
        .find_label("Row r0")
        .expect("row zero")
        .id();

    // 两个窗口尺寸来回切换：挂载与卸载交错，槽位只应稳定在第一个
    // 生命周期内的峰值，而不是随切换次数增长。
    for _ in 0..40 {
        let report = app
            .set_row_window(window, band, 40, 10)
            .expect("shrink the row window");
        assert!(
            report.is_ok(),
            "a clean window tick reports no tree failure: {:?}",
            report.errors()
        );
        assert!(report.changed());
        let report = app
            .set_row_window(window, band, 0, 32)
            .expect("restore the row window");
        assert!(
            report.is_ok(),
            "a clean window tick reports no tree failure: {:?}",
            report.errors()
        );
        assert!(report.changed());
    }
    let steady = store_lengths(&app);
    assert_eq!(
        app.node_status(first),
        NodeStatus::Stale,
        "the first row was unmounted and remounted with a new identity"
    );
    for _ in 0..40 {
        let report = app
            .set_row_window(window, band, 40, 10)
            .expect("shrink the row window");
        assert!(
            report.is_ok(),
            "a clean window tick reports no tree failure: {:?}",
            report.errors()
        );
        assert!(report.changed());
        let report = app
            .set_row_window(window, band, 0, 32)
            .expect("restore the row window");
        assert!(
            report.is_ok(),
            "a clean window tick reports no tree failure: {:?}",
            report.errors()
        );
        assert!(report.changed());
    }
    assert_eq!(
        store_lengths(&app),
        steady,
        "repeated remounts reuse the same slots"
    );
    assert!(
        steady.0 <= baseline.0 + 32
            && steady.1 <= baseline.1 + 16
            && steady.2 <= baseline.2 + 16
            && steady.3 <= baseline.3 + 16,
        "the steady state stays near the live window: baseline {baseline:?}, steady {steady:?}"
    );
}
