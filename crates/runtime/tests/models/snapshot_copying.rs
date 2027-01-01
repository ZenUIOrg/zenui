//! 验收：快照跨 revision 的路径复制。
//!
//! 断言分两层：公共语义（快照内容、delta 集合与全量比较一致、旧根仍有效）
//! 和文档化的复用契约（`snapshot_nodes_copied` / `snapshot_subtrees_reused`）。
//! 不断言块大小或私有布局；复用只通过计数与被共享子树的内容验证。

#![allow(unused_braces)]

use zenui_macro::{component, view};
use zenui_runtime::prelude::*;

use crate::todo::{TodoFilter, TodoRow, TodoStore};

#[component]
fn SharingRoot() -> MountResult<MountPlan> {
    let first = signal(String::from("first"));
    let second = signal(String::from("second"));
    let third = signal(String::from("third"));
    view! {
        <view aria:label="root">
            <view aria:label="row-0"><text aria:label="text-0">{first}</text></view>
            <view aria:label="row-1"><text aria:label="text-1">{second}</text></view>
            <view aria:label="row-2"><text aria:label="text-2">{third}</text></view>
            <button aria:label="change" on:click={move || second.set(String::from("second-1"))}>"change"</button>
            <button aria:label="noop" on:click={move || {}}>"noop"</button>
        </view>
    }
}

#[component]
fn ListRoot() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let visible = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    let add_store = store.clone();
    let drop_store = store.clone();
    let reverse_store = store.clone();
    view! {
        <view aria:label="root">
            <button aria:label="seed" on:click={move || {
                let _ = seed_store.insert_batch([
                    String::from("a"),
                    String::from("b"),
                    String::from("c"),
                ]);
            }}>"seed"</button>
            <button aria:label="add" on:click={move || {
                let _ = add_store.insert("d");
            }}>"add"</button>
            <button aria:label="drop" on:click={move || {
                if let Some(first) = drop_store.ids().first().copied() {
                    let _ = drop_store.remove(first);
                }
            }}>"drop"</button>
            <button aria:label="reverse" on:click={move || {
                let mut ids = reverse_store.keys(TodoFilter::All);
                ids.reverse();
                let _ = reverse_store.reorder(&ids);
            }}>"reverse"</button>
            <For each={visible} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| view! {
                    <view aria:label={once(format!("row {}", row.get().title))}>
                        <text>{once(row.get().title.clone())}</text>
                    </view>
                }}
            </For>
        </view>
    }
}

#[component]
fn WindowList() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let visible = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || {
                let _ = seed_store.insert_batch((0..8).map(|index| format!("row {index}")));
            }}>"seed"</button>
            <For
                each={visible}
                store={store}
                key={|row: &TodoRow| row.id}
                row-height={px(20.0)}
            >
                {move |row: RowView<TodoRow>| view! {
                    <view><text>{once(row.get().title.clone())}</text></view>
                }}
            </For>
        </view>
    }
}

#[component]
fn ShowRoot() -> MountResult<MountPlan> {
    let show = signal(true);
    view! {
        <view aria:label="root">
            <Show when={show}><view aria:label="detail"><text>"detail"</text></view></Show>
            <text aria:label="summary">"summary"</text>
            <button aria:label="toggle" on:click={move || show.set(!show.get())}>"toggle"</button>
        </view>
    }
}

#[component]
fn RootShow() -> MountResult<MountPlan> {
    let show = signal(false);
    view! {
        <Show when={show}><text aria:label="first">"first"</text></Show>
        <text aria:label="second">"second"</text>
        <button aria:label="toggle" on:click={move || show.set(!show.get())}>"toggle"</button>
    }
}

fn mount_root(component: impl FnOnce() -> MountResult<MountPlan> + 'static) -> Runtime {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(component).expect("mount");
    let report = app.refresh().expect("drain the mount report");
    assert!(report.is_ok(), "mount: {:?}", report.errors());
    app
}

fn publish(app: &mut Runtime) -> PresentationUpdate {
    app.presentation_update().expect("a publication")
}

/// 发布的 delta 必须与全量比较一致；无法累计时两边都必须是完整根。
fn assert_delta_agrees(previous: &PresentationSnapshot, update: &PresentationUpdate) {
    let reference = PresentationDelta::between(previous, update.snapshot());
    match (update.delta(), &reference) {
        (Some(actual), Some(expected)) => assert_eq!(actual, expected),
        (None, None) => {}
        (actual, expected) => panic!(
            "published delta and full comparison disagree: published {actual:?}, full {expected:?}"
        ),
    }
}

fn counting_publish(app: &mut Runtime, previous: &PresentationSnapshot) -> PresentationUpdate {
    let update = publish(app);
    assert_delta_agrees(previous, &update);
    update
}

#[test]
fn a_text_change_copies_only_its_ancestor_path() {
    let mut app = mount_root(|| view! { <SharingRoot /> });
    let first = publish(&mut app);
    assert!(
        first.delta().is_none(),
        "the first publication is a full root"
    );
    let total = first.snapshot().node_count() as u64;
    assert_eq!(
        app.snapshot_nodes_copied(),
        total,
        "a full root copies every element and text node"
    );
    assert_eq!(app.snapshot_subtrees_reused(), 0);
    let baseline = first.snapshot().clone();

    app.click_label("change").expect("change one text");
    let update = publish(&mut app);
    assert_eq!(
        app.snapshot_nodes_copied() - total,
        4,
        "only the root, its row, the text element and the text node are rebuilt"
    );
    assert_eq!(
        app.snapshot_subtrees_reused(),
        4,
        "the two unchanged rows and both buttons keep their shared subtrees"
    );
    assert_delta_agrees(&baseline, &update);
    let delta = update.delta().expect("a contiguous delta");
    assert_eq!(
        delta.layout_roots().len(),
        1,
        "the surviving root is the single layout root: {:?}",
        delta.layout_roots()
    );
    assert!(delta.inserted().is_empty());
    assert!(delta.removed().is_empty());
    assert_eq!(
        update
            .snapshot()
            .find_label("text-1")
            .expect("the changed text")
            .text(),
        "second-1"
    );
    assert_eq!(
        baseline
            .find_label("text-1")
            .expect("the old root keeps its text")
            .text(),
        "second",
        "old roots stay valid after a new revision is built"
    );
}

#[test]
fn an_empty_turn_reuses_the_published_root_and_copies_nothing() {
    let mut app = mount_root(|| view! { <SharingRoot /> });
    let first = publish(&mut app);
    let revision = first.snapshot().revision();
    let copied = app.snapshot_nodes_copied();
    let builds = app.presentation_builds();

    app.click_label("noop").expect("an empty handler");
    let update = publish(&mut app);
    assert!(
        update.delta().is_none(),
        "an unchanged revision has no delta"
    );
    assert_eq!(update.snapshot().revision(), revision);
    assert_eq!(app.presentation_builds(), builds, "no root is rebuilt");
    assert_eq!(app.snapshot_nodes_copied(), copied, "nothing is copied");
    assert_eq!(
        update.snapshot(),
        first.snapshot(),
        "repeated reads share the published root"
    );
}

#[test]
fn for_insert_delete_and_reorder_publish_exact_deltas() {
    let mut app = mount_root(|| view! { <ListRoot /> });
    let mut previous = publish(&mut app).into_snapshot();
    assert!(previous.roots().len() == 1);

    app.click_label("seed").expect("seed three rows");
    let update = counting_publish(&mut app, &previous);
    let delta = update.delta().expect("a contiguous delta");
    assert_eq!(
        delta.inserted().len(),
        9,
        "three rows with a text element and a text node each are inserted"
    );
    assert!(delta.removed().is_empty());
    previous = update.into_snapshot();

    let reused = app.snapshot_subtrees_reused();
    app.click_label("add").expect("add one row");
    let update = counting_publish(&mut app, &previous);
    let delta = update.delta().expect("a contiguous delta");
    assert_eq!(
        delta.inserted().len(),
        3,
        "the new row, its text element and text"
    );
    assert!(delta.removed().is_empty());
    assert!(
        app.snapshot_subtrees_reused() > reused,
        "the existing rows are attached by shared handles"
    );
    previous = update.into_snapshot();

    app.click_label("drop").expect("drop the first row");
    let update = counting_publish(&mut app, &previous);
    let delta = update.delta().expect("a contiguous delta");
    assert_eq!(
        delta.removed().len(),
        3,
        "the row, its text element and text are removed"
    );
    assert_eq!(
        delta.removed_subtrees().len(),
        1,
        "the removed row element roots the removed subtree"
    );
    assert!(
        delta
            .removed_subtrees()
            .iter()
            .all(|key| delta.removed().contains(key))
    );
    previous = update.into_snapshot();

    app.click_label("reverse").expect("reorder the rows");
    let update = counting_publish(&mut app, &previous);
    let delta = update.delta().expect("a contiguous delta");
    assert!(
        delta.inserted().is_empty() && delta.removed().is_empty(),
        "a pure reorder inserts and removes nothing"
    );
    let labels: Vec<String> = update
        .snapshot()
        .elements()
        .filter_map(SnapshotElement::label)
        .filter(|label| label.starts_with("row "))
        .map(str::to_owned)
        .collect();
    assert_eq!(
        labels,
        vec![
            String::from("row d"),
            String::from("row c"),
            String::from("row b")
        ],
        "the committed order follows the model"
    );
    previous = update.into_snapshot();
    let _ = previous;
}

#[test]
fn a_row_window_shift_shares_the_rows_that_stay_visible() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = app
        .open_window("main", |_| view! { <WindowList /> })
        .expect("open the window");
    app.click_label("seed").expect("seed eight rows");
    let band = app
        .presentation_of(window)
        .expect("the first snapshot")
        .row_bands()
        .first()
        .expect("a windowed For")
        .key();
    app.set_row_window(window, band, 0, 4)
        .expect("seat the window");
    let first = app
        .presentation_update_of(window)
        .expect("the first publication");
    let previous = first.into_snapshot();
    let copied = app.snapshot_nodes_copied();
    let removed = app.snapshot_subtrees_reused();

    app.set_row_window(window, band, 1, 4)
        .expect("shift the window by one row");
    let update = app
        .presentation_update_of(window)
        .expect("the shifted publication");
    assert_delta_agrees(&previous, &update);
    let delta = update.delta().expect("a contiguous delta");
    let copied = app.snapshot_nodes_copied() - copied;
    assert!(
        copied <= 6,
        "only the entering row, spacers and the root are copied: {copied}"
    );
    assert!(
        app.snapshot_subtrees_reused() > removed,
        "rows that stay visible keep their shared subtrees"
    );
    assert_eq!(
        delta.removed_subtrees().len(),
        1,
        "the leaving row is one removed subtree"
    );
    assert_eq!(
        delta.inserted().len(),
        3,
        "the entering row, its text element and text"
    );
    assert!(delta.row_bands_changed(), "the row band moved");
}

#[test]
fn show_branch_swaps_publish_inserted_and_removed_subtrees() {
    let mut app = mount_root(|| view! { <ShowRoot /> });
    let mut previous = publish(&mut app).into_snapshot();
    assert!(previous.find_label("detail").is_some());

    app.click_label("toggle").expect("hide the branch");
    let update = counting_publish(&mut app, &previous);
    let delta = update.delta().expect("a contiguous delta");
    assert_eq!(
        delta.removed().len(),
        3,
        "the branch view, its text element and text"
    );
    assert_eq!(delta.removed_subtrees().len(), 1);
    assert!(update.snapshot().find_label("detail").is_none());
    previous = update.into_snapshot();

    app.click_label("toggle").expect("show the branch again");
    let update = counting_publish(&mut app, &previous);
    let delta = update.delta().expect("a contiguous delta");
    assert_eq!(
        delta.inserted().len(),
        3,
        "the branch view, its text element and text"
    );
    assert!(delta.removed().is_empty());
    assert!(update.snapshot().find_label("detail").is_some());
    let _ = update;
}

#[test]
fn focus_and_appearance_changes_do_not_copy_subtrees() {
    let mut app = mount_root(|| view! { <SharingRoot /> });
    let first = publish(&mut app);
    let button = first
        .snapshot()
        .find_label("change")
        .expect("the button")
        .id();
    let copied = app.snapshot_nodes_copied();
    let reused = app.snapshot_subtrees_reused();

    app.focus_node(button).expect("focus the button");
    let update = publish(&mut app);
    let delta = update.delta().expect("a focus delta");
    assert!(delta.focus_changed());
    assert_eq!(delta.changed(), &[] as &[PresentationKey]);
    assert_eq!(delta.inserted(), &[] as &[PresentationKey]);
    assert_eq!(delta.removed(), &[] as &[PresentationKey]);
    assert_eq!(
        app.snapshot_nodes_copied(),
        copied,
        "a focus change copies no subtree"
    );
    assert_eq!(
        app.snapshot_subtrees_reused(),
        reused + 1,
        "the unchanged root is attached by its shared handle"
    );
    let focused = update.into_snapshot();

    app.set_appearance(Appearance::Dark)
        .expect("switch appearance");
    let update = publish(&mut app);
    let delta = update.delta().expect("an appearance delta");
    assert!(delta.appearance_changed());
    assert!(delta.changed().is_empty());
    assert_eq!(
        app.snapshot_nodes_copied(),
        copied,
        "appearance is a root field and copies no subtree"
    );
    assert_delta_agrees(&focused, &update);
}

#[test]
fn a_top_level_root_change_publishes_a_full_root() {
    let mut app = mount_root(|| view! { <RootShow /> });
    let first = publish(&mut app);
    assert!(first.delta().is_none());
    let roots = first.snapshot().roots().len();

    app.click_label("toggle").expect("mount a top-level root");
    let update = publish(&mut app);
    assert!(
        update.delta().is_none(),
        "a top-level root list change has no keyed representation"
    );
    assert_eq!(update.snapshot().roots().len(), roots + 1);
}

#[test]
fn a_publication_after_an_unpublished_build_falls_back_to_a_full_root() {
    let mut app = mount_root(|| view! { <ListRoot /> });
    let _first = publish(&mut app);
    app.click_label("seed").expect("seed three rows");
    let seeded = publish(&mut app);
    assert!(seeded.delta().is_some(), "a contiguous delta");
    let published = seeded.into_snapshot();

    // 第一次变化后先读取（构建）但不发布；第二次变化再发布时，构建基线
    // 已经不是已发布根，不能把两段变化拼成一个风险不明的 delta。
    app.click_label("add").expect("add a row");
    let unread = app.presentation().expect("a read builds the root");
    assert!(unread.revision() > published.revision());
    app.click_label("add").expect("add another row");
    let update = publish(&mut app);
    assert!(
        update.delta().is_none(),
        "the build baseline is not the published root; publish a full root"
    );
    assert!(update.snapshot().revision() > unread.revision());
}

#[test]
fn a_random_turn_sequence_keeps_deltas_equal_to_full_comparison() {
    let mut app = mount_root(|| view! { <ListRoot /> });
    let mut previous = publish(&mut app).into_snapshot();
    let operations = [
        "seed", "add", "add", "reverse", "drop", "reverse", "add", "drop", "drop", "seed",
    ];
    for operation in operations {
        app.click_label(operation).expect(operation);
        let update = publish(&mut app);
        if update.snapshot().revision() == previous.revision() {
            assert!(update.delta().is_none(), "{operation}: no new revision");
            continue;
        }
        assert_delta_agrees(&previous, &update);
        previous = update.into_snapshot();
    }
}
