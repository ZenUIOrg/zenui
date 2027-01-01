#![allow(unused_braces)]

use crate::prelude::*;
use crate::runtime::tests::todo_fixture::{
    ACTIVE_FILTER, ALL_FILTER, COMPLETED_FIELD, COMPLETED_FILTER, TITLE_FIELD, TodoFilter, TodoRow,
    TodoStore,
};
use crate::runtime::*;
use zenui_view::{attr, child, element};

#[test]
fn a_completed_flush_drains_pending_changes() {
    #[component]
    fn PendingHost(probe: Rc<Cell<usize>>) -> MountResult<MountPlan> {
        let store = TodoStore::new();
        let rows = {
            let store = store.clone();
            memo(move || store.rows(TodoFilter::All))
        };
        let commit_store = store.clone();

        view! {
            <view>
                <button aria:label="commit" on:click={move || {
                    commit_store.insert("A").expect("seed the row");
                    // 处理器执行时 flush 尚未开始：累计器已经看到提交。
                    crate::context::with_state(|state| {
                        probe.set(state.pending.borrow().len());
                    });
                }}>"Commit"</button>
                <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                    {move |_row: RowView<TodoRow>| view! { <text>"row"</text> }}
                </For>
            </view>
        }
    }

    let probe = Rc::new(Cell::new(0usize));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let probe = Rc::clone(&probe);
        move || view! { <PendingHost probe={probe} /> }
    })
    .expect("mount");
    let pending = Rc::clone(&app.state.borrow().pending);

    app.click_label("commit").expect("commit during the turn");
    assert_eq!(
        probe.get(),
        1,
        "the handler observes the commit before the flush"
    );
    assert!(
        pending.borrow().is_empty(),
        "the completed flush drains the consumed PendingChanges"
    );
}

#[component]
fn PatchHost() -> MountResult<MountPlan> {
    let expanded = signal(false);
    let label = signal(String::from("a"));
    view! {
        <view>
            <Show when={expanded}><text>"shown"</text></Show>
            <text>{label}</text>
            <button
                aria:label="go"
                on:click={move || {
                    expanded.set(true);
                    label.set(String::from("b"));
                }}
            >"go"</button>
        </view>
    }
}

#[test]
fn a_turn_records_structure_patches_before_value_patches() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <PatchHost /> }).expect("mount");
    app.click_label("go").expect("toggle the frame");

    let mut state = app.state.borrow_mut();
    let patches = state.binding_patches.take();
    let show = patches
        .iter()
        .position(|patch| patch.part == BindingPart::ShowWhen)
        .expect("the Show trigger changed");
    let text = patches
        .iter()
        .position(|patch| patch.part == BindingPart::Text)
        .expect("the text changed");
    assert!(
        show < text,
        "structure patches precede value patches: {:?}",
        patches.iter().map(|patch| patch.part).collect::<Vec<_>>()
    );
}

#[component]
fn TwoValueHost() -> MountResult<MountPlan> {
    let left = signal(String::from("left-0"));
    let right = signal(String::from("right-0"));
    view! {
        <view>
            <text aria:label="left">{left}</text>
            <text aria:label="right">{right}</text>
            <button
                aria:label="both"
                on:click={move || {
                    left.set(String::from("left-1"));
                    right.set(String::from("right-1"));
                }}
            >"both"</button>
        </view>
    }
}

#[test]
fn a_presentation_update_publishes_a_cumulative_delta_for_one_turn() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <TwoValueHost /> }).expect("mount");
    let report = app.refresh().expect("drain the mount report");
    assert!(
        report.is_ok(),
        "the mount drain reports no tree failure: {:?}",
        report.errors()
    );
    let first = app.presentation_update().expect("the first publication");
    assert!(
        first.delta().is_none(),
        "the first publication has no baseline and is a full root"
    );
    let from = first.snapshot().revision();
    assert_eq!(from, app.presentation_revision());

    app.click_label("both").expect("change both values");
    let update = app.presentation_update().expect("the changed publication");
    let delta = update.delta().expect("a cumulative delta");
    assert_eq!(delta.from_revision(), from);
    assert_eq!(delta.to_revision(), update.snapshot().revision());
    assert_ne!(delta.to_revision(), from, "the turn advanced the revision");
    for label in ["left", "right"] {
        let key = update.snapshot().find_label(label).expect("label").key();
        assert!(
            delta.changed().contains(&key),
            "{label} is part of the cumulative delta: {:?}",
            delta.changed()
        );
    }
}

#[component]
fn SharedWindowText(shared: Signal<String>) -> MountResult<MountPlan> {
    view! {
        <view>
            <text aria:label="shared">{shared}</text>
            <button
                aria:label="update"
                on:click={move || shared.set(String::from("updated"))}
            >"Update"</button>
        </view>
    }
}

#[test]
fn a_hidden_window_publishes_a_full_root_after_show() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let shared = app
        .setup(|| signal(String::from("initial")))
        .expect("application setup");
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("a").primary(), move |_| {
            view! { <SharedWindowText shared={shared} /> }
        })?;
        catalog.window(WindowSpec::new("b"), move |_| {
            view! { <SharedWindowText shared={shared} /> }
        })?;
        Ok(())
    })
    .expect("declare the windows");

    app.show("a").expect("show a");
    let b = app.show("b").expect("show b");
    let first = app
        .presentation_update_of(b)
        .expect("the first b publication");
    assert!(first.delta().is_none());
    assert_eq!(
        first.snapshot().revision(),
        app.presentation_revision_of(b).expect("b revision")
    );

    app.hide(b).expect("hide b");
    assert!(matches!(
        app.presentation_update_of(b),
        Err(WindowError::Hidden)
    ));
    let hidden_revision = app
        .presentation_revision_of(b)
        .expect("the hidden tree revision");
    app.click_label("update")
        .expect("update the shared value from the visible window");
    assert!(
        app.presentation_revision_of(b).expect("revision") > hidden_revision,
        "the hidden tree flushes the shared write synchronously"
    );

    let restored = app.show("b").expect("show b again");
    let update = app
        .presentation_update_of(restored)
        .expect("the publication after show");
    assert!(
        update.delta().is_none(),
        "a shown window publishes a full root, not a guessed delta"
    );
    assert_eq!(
        update.snapshot().revision(),
        app.presentation_revision_of(restored).expect("revision")
    );
    assert_eq!(
        update.snapshot().find_label("shared").expect("text").text(),
        "updated",
        "the full root already contains the flush performed while hidden"
    );
}

#[component]
fn RootShowHost() -> MountResult<MountPlan> {
    let show = signal(false);
    view! {
        <Show when={show}><text aria:label="first">"first"</text></Show>
        <text aria:label="second">"second"</text>
        <button
            aria:label="toggle"
            on:click={move || show.set(!show.get())}
        >"toggle"</button>
    }
}

#[test]
fn a_root_list_change_publishes_a_full_root_instead_of_an_empty_delta() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <RootShowHost /> }).expect("mount");
    let first = app.presentation_update().expect("the first publication");
    assert!(first.delta().is_none());
    let before = first.snapshot().roots().len();

    app.click_label("toggle").expect("add a top-level root");
    let update = app.presentation_update().expect("the changed publication");
    assert!(
        update.delta().is_none(),
        "a top-level root list change has no keyed representation"
    );
    assert_eq!(update.snapshot().roots().len(), before + 1);
}

#[component]
fn NestedToggleHost() -> MountResult<MountPlan> {
    let show = signal(true);
    view! {
        <view>
            <Show when={show}><text aria:label="detail">"detail"</text></Show>
            <button
                aria:label="toggle"
                on:click={move || show.set(!show.get())}
            >"toggle"</button>
        </view>
    }
}

#[test]
fn a_nested_removal_publishes_removed_keys_and_flags() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <NestedToggleHost /> }).expect("mount");
    let first = app.presentation_update().expect("the first publication");
    assert!(first.delta().is_none());
    let root = first
        .snapshot()
        .roots()
        .first()
        .and_then(SnapshotNode::as_element)
        .expect("the root view");
    let root_key = root.key();
    assert_eq!(first.snapshot().roots().len(), 1, "the view stays the root");

    app.click_label("toggle").expect("remove the detail text");
    let update = app.presentation_update().expect("the changed publication");
    let delta = update.delta().expect("a cumulative delta");
    assert!(
        !delta.removed().is_empty(),
        "the removed element and its text node are listed"
    );
    assert_eq!(
        delta.removed_subtrees().len(),
        1,
        "the removed subtree has one root"
    );
    assert!(
        delta
            .removed_subtrees()
            .iter()
            .all(|key| delta.removed().contains(key)),
        "subtree roots are part of the removed set"
    );
    assert!(
        delta.changed().contains(&root_key),
        "the surviving parent is on the changed path"
    );
    assert_eq!(
        delta.layout_roots(),
        &[root_key],
        "the topmost dirty node is the surviving root view"
    );
}

#[test]
fn a_focus_change_publishes_its_flag() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <NestedToggleHost /> }).expect("mount");
    let first = app.presentation_update().expect("the first publication");
    assert!(first.delta().is_none());
    let button = first
        .snapshot()
        .find_label("toggle")
        .expect("the toggle button")
        .id();

    app.focus_node(button).expect("focus the button");
    let update = app.presentation_update().expect("the changed publication");
    let delta = update.delta().expect("a delta");
    assert!(delta.focus_changed(), "the committed focus moved");
    assert_eq!(update.snapshot().focus(), Some(button));
}

#[test]
fn an_appearance_change_publishes_its_flag() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <NestedToggleHost /> }).expect("mount");
    let first = app.presentation_update().expect("the first publication");
    assert!(first.delta().is_none());

    app.set_appearance(Appearance::Dark)
        .expect("switch the appearance");
    let update = app.presentation_update().expect("the changed publication");
    let delta = update.delta().expect("a delta");
    assert!(delta.appearance_changed());
    assert_eq!(update.snapshot().appearance(), Appearance::Dark);
}

#[test]
fn a_row_window_change_publishes_row_band_and_node_changes() {
    let (mut app, window, bands) = two_band_fixture();
    let first = app
        .presentation_update_of(window)
        .expect("the first publication");
    assert!(first.delta().is_none());

    let report = app
        .set_row_window(window, bands[0], 4, 8)
        .expect("scroll the first band");
    assert!(
        report.is_ok(),
        "a clean scroll turn reports no tree failure: {:?}",
        report.errors()
    );
    let update = app
        .presentation_update_of(window)
        .expect("the changed publication");
    let delta = update.delta().expect("a delta");
    assert!(delta.row_bands_changed(), "the row band metadata changed");
    assert!(
        !delta.changed().is_empty() || !delta.inserted().is_empty() || !delta.removed().is_empty(),
        "entering and leaving rows are keyed"
    );
}

#[component]
fn TwoTaskHost(window: WindowCtx) -> MountResult<MountPlan> {
    let left = signal(String::from("left-0"));
    let right = signal(String::from("right-0"));
    let scope = window.task_scope();
    view! {
        <view>
            <text aria:label="left">{left}</text>
            <text aria:label="right">{right}</text>
            <button
                aria:label="spawn"
                on:click={move || {
                    if let Ok(task) = scope.spawn(|_| String::from("left-1")) {
                        let _ = task.on_done(move |value| {
                            left.set(value);
                            Ok(())
                        });
                    }
                    if let Ok(task) = scope.spawn(|_| String::from("right-1")) {
                        let _ = task.on_done(move |value| {
                            right.set(value);
                            Ok(())
                        });
                    }
                }}
            >"spawn"</button>
        </view>
    }
}

#[test]
fn multiple_delivery_commits_publish_one_cumulative_delta() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |window| {
            view! { <TwoTaskHost window={window} /> }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    let first = app
        .presentation_update_of(window)
        .expect("the first publication");
    assert!(first.delta().is_none());
    let from = first.snapshot().revision();

    app.click_label("spawn").expect("spawn both tasks");
    let before_settle = app.presentation_revision_of(window).expect("revision");
    app.settle_tasks().expect("deliver both results");
    let after_settle = app.presentation_revision_of(window).expect("revision");
    assert_eq!(
        after_settle,
        before_settle + 1,
        "one delivery batch flushes both commits once"
    );

    let update = app
        .presentation_update_of(window)
        .expect("the cumulative publication");
    let delta = update.delta().expect("a cumulative delta");
    assert_eq!(
        delta.from_revision(),
        from,
        "the delta starts at the last publication, not the last commit"
    );
    assert_eq!(delta.to_revision(), after_settle);
    for label in ["left", "right"] {
        let key = update.snapshot().find_label(label).expect("label").key();
        assert!(
            delta.changed().contains(&key),
            "both delivery commits are in the delta: {label}"
        );
    }
}

#[component]
fn NestedShowHost() -> MountResult<MountPlan> {
    let outer = signal(true);
    let inner = signal(false);
    view! {
        <view>
            <Show when={outer}>
                <Show when={inner}><text>"nested"</text></Show>
                <button
                    aria:label="inner"
                    on:click={move || inner.set(!inner.get())}
                >"toggle"</button>
            </Show>
            <button
                aria:label="outer"
                on:click={move || outer.set(!outer.get())}
            >"outer"</button>
        </view>
    }
}

#[test]
fn a_nested_show_updates_while_the_outer_branch_stays_mounted() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <NestedShowHost /> }).expect("mount");
    assert!(app.texts().iter().all(|text| text != "nested"));

    app.click_label("inner").expect("show the nested branch");
    assert!(
        app.texts().iter().any(|text| text == "nested"),
        "the nested Show re-evaluates while the outer branch is unchanged"
    );
    app.click_label("inner").expect("hide the nested branch");
    assert!(app.texts().iter().all(|text| text != "nested"));
}

#[component]
fn ForNestedShowHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let inner = signal(false);
    let seed_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert("row")?;
                Ok(())
            }}>"seed"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |_row: RowView<TodoRow>| view! {
                    <view>
                        <Show when={inner}><text>"row-inner"</text></Show>
                        <text>"row"</text>
                    </view>
                }}
            </For>
            <button
                aria:label="inner"
                on:click={move || inner.set(!inner.get())}
            >"inner"</button>
        </view>
    }
}

#[test]
fn a_show_inside_a_for_row_updates_with_the_row_mounted() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ForNestedShowHost /> })
        .expect("mount");
    app.click_label("seed").expect("seed a row");
    assert_eq!(app.for_items().len(), 1);
    assert!(app.texts().iter().all(|text| text != "row-inner"));

    app.click_label("inner").expect("show the nested branch");
    assert!(
        app.texts().iter().any(|text| text == "row-inner"),
        "structure triggers inside mounted rows still run"
    );
}

#[test]
fn static_and_once_text_is_committed_at_mount_and_never_patched() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        view! {
            <view>
                <text>"static"</text>
                <text>{once(String::from("snapshot"))}</text>
            </view>
        }
    })
    .expect("mount");
    assert_eq!(
        app.texts(),
        vec![String::from("static"), String::from("snapshot")],
        "static/once values are committed before the first refresh"
    );

    // 丢弃挂载期的补丁；下一次刷新不应再为静态槽产生任何补丁。
    let _ = app.state.borrow_mut().binding_patches.take();
    let report = app.refresh().expect("refresh");
    assert!(
        report.is_ok(),
        "the static/once refresh reports no tree failure: {:?}",
        report.errors()
    );
    let mut state = app.state.borrow_mut();
    assert!(
        state.binding_patches.take().is_empty(),
        "static and once slots are written once at mount"
    );
    for tree in state.trees.values() {
        for node in &tree.nodes {
            let MountedNode::Text(payload) = node else {
                continue;
            };
            let data = state.nodes.text(*payload);
            let slot = state
                .nodes
                .binding_table(data.tree)
                .and_then(|table| table.slot::<String>(data.binding))
                .expect("a mounted text slot");
            assert!(slot.source.is_static());
            assert!(slot.current.is_some(), "the mount snapshot stays committed");
        }
    }
}

fn live_binding_slots(app: &Runtime) -> usize {
    let state = app.state.borrow();
    state
        .nodes
        .binding_tables
        .values()
        .map(BindingTable::live)
        .sum()
}

#[component]
fn ToggleText() -> MountResult<MountPlan> {
    let visible = signal(true);
    let label = signal(String::from("branch"));
    view! {
        <view>
            <Show when={visible}>
                <view aria:label="branch">
                    <text>{label}</text>
                    <button disabled={once(false)}>"inside"</button>
                </view>
            </Show>
            <button
                aria:label="toggle"
                on:click={move || visible.set(!visible.get())}
            >"toggle"</button>
        </view>
    }
}

#[test]
fn a_show_branch_switch_returns_its_binding_slots() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ToggleText /> }).expect("mount");
    let mounted = live_binding_slots(&app);
    assert!(mounted > 0);

    app.click_label("toggle").expect("hide the branch");
    let hidden = live_binding_slots(&app);
    assert!(
        hidden < mounted,
        "hiding the branch returns its text and attr slots"
    );
    app.click_label("toggle").expect("show the branch");
    assert_eq!(
        live_binding_slots(&app),
        mounted,
        "the remounted branch allocates the same number of slots"
    );
    app.click_label("toggle").expect("hide the branch again");
    assert_eq!(
        live_binding_slots(&app),
        hidden,
        "repeated mount/unmount does not grow the binding table"
    );
}

#[test]
fn closing_a_window_releases_every_binding_slot_and_list() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! {
                <view>
                    <text>"hello"</text>
                    <button
                        aria:label="go"
                        disabled={once(false)}
                        style:width={once(px(10.0))}
                    >"go"</button>
                </view>
            }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    {
        let state = app.state.borrow();
        assert!(
            state
                .nodes
                .binding_tables
                .values()
                .any(|table| table.live() > 0),
            "the mount created typed binding slots"
        );
        assert!(
            state.nodes.aux.binding_lists.live() > 0,
            "elements keep their binding lists"
        );
    }

    app.close_window(window).expect("close the window");
    let state = app.state.borrow();
    assert!(
        state.nodes.binding_tables.is_empty(),
        "the retired tree drops its binding table"
    );
    assert_eq!(
        state.nodes.aux.binding_lists.live(),
        0,
        "every element returns its binding list"
    );
}

#[component]
fn ForHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    view! {
        <view>
            <button aria:label="Seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert_batch((0..2).map(|index| format!("r{index}")))?;
                Ok(())
            }}>"Seed"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| view! {
                    <text>{once(format!("row {}", row.key().raw()))}</text>
                }}
            </For>
        </view>
    }
}

#[component]
fn FaultFallbackHost(store: TodoStore) -> MountResult<MountPlan> {
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    let dup_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert("a")?;
                Ok(())
            }}>"Seed"</button>
            <button aria:label="duplicate" on:click={move || -> Result<(), WriteError> {
                dup_store.insert("b")?;
                Ok(())
            }}>"Duplicate"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.title.len()}>
                {move |row: RowView<TodoRow>| view! {
                    <text>{once(format!("row {}", row.get().title))}</text>
                }}
            </For>
        </view>
    }
}

#[component]
fn PanicText() -> MountResult<MountPlan> {
    panic!("branch setup boom")
}

#[component]
fn RejectHost() -> MountResult<MountPlan> {
    let label = signal(String::from("a"));
    let open = signal(false);
    view! {
        <view>
            <Show when={open}>
                <text>{label}</text>
                <PanicText />
            </Show>
            <button
                aria:label="go"
                on:click={move || {
                    label.set(String::from("b"));
                    open.set(true);
                }}
            >"go"</button>
        </view>
    }
}

#[test]
fn a_rejected_show_branch_rolls_back_its_pre_refresh_patches() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <RejectHost /> }).expect("mount");
    let report = app.refresh().expect("drain the mount turn");
    assert!(
        report.is_ok(),
        "the mount drain reports no tree failure: {:?}",
        report.errors()
    );
    let revision = app.presentation_revision();
    let before = app.presentation().expect("snapshot");
    let report = app
        .click_label("go")
        .expect("the proposed branch panic is contained");
    assert!(matches!(
        report.errors(),
        [TurnError::FactoryPanicked(panic)] if panic.message() == "branch setup boom"
    ));
    assert_eq!(
        app.presentation_revision(),
        revision,
        "a rejected branch is not a visible change"
    );
    assert_eq!(
        app.presentation().expect("snapshot"),
        before,
        "the snapshot is byte-identical after the rejection"
    );

    let mut state = app.state.borrow_mut();
    let patches = state.binding_patches.take();
    assert!(
        patches.iter().all(|patch| patch.part != BindingPart::Text),
        "patches for the rejected branch are rolled back: {:?}",
        patches.iter().map(|patch| patch.part).collect::<Vec<_>>()
    );
    assert!(
        patches
            .iter()
            .any(|patch| patch.part == BindingPart::ShowWhen),
        "the committed trigger patch is kept"
    );
}

#[test]
fn a_root_first_refresh_failure_rolls_back_the_committed_tree() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let error = app
        .mount(|| view! { <PanicText /> })
        .expect_err("the first refresh evaluates the poisoned memo");
    assert!(matches!(error, MountError::Panic(_)));
    {
        let state = app.state.borrow();
        assert!(
            state.trees.is_empty(),
            "a failed mount leaves no committed root tree"
        );
        assert_eq!(state.nodes.live(), 0, "every node is released");
        assert!(
            state.nodes.binding_tables.is_empty(),
            "the failed root mount drops its binding table"
        );
        assert_eq!(
            state.nodes.aux.binding_lists.live(),
            0,
            "every binding list is returned"
        );
    }
    assert_eq!(app.live_memos(), 0, "the component memo is released");

    app.mount(|| view! { <text>"calm"</text> })
        .expect("the failed mount can be retried");
    assert_eq!(app.texts(), vec![String::from("calm")]);
}

#[component]
fn WriteThenPanicShow() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let failing: Memo<bool> = memo(move || {
        let _ = store.insert("ghost");
        panic!("write then panic");
    });
    // Read via `get` inside the factory: the poisoned memo becomes a factory
    // panic, so the activation fails after the model write.
    let then = ChildrenFactory::from(move || {
        let _ = failing.get();
        view! { <text>"x"</text> }
    });
    Ok(MountPlan::new(vec![zenui_view::show(
        once(true),
        then,
        None,
    )]))
}

#[test]
fn a_failed_window_activation_discards_its_write_error() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("a").primary(), |_| {
            view! { <text>"a"</text> }
        })?;
        catalog.window(WindowSpec::new("b"), |_| {
            view! { <WriteThenPanicShow /> }
        })?;
        Ok(())
    })
    .expect("declare the windows");
    app.show("a").expect("show the calm window");
    let report = app.refresh().expect("drain the mount report");
    assert!(
        report.is_ok(),
        "the mount drain reports no tree failure: {:?}",
        report.errors()
    );
    let error = app
        .show("b")
        .expect_err("the b source writes and then panics");
    assert!(matches!(error, WindowError::Mount(MountError::Panic(_))));
    let report = app
        .refresh()
        .expect("the aborted activation's write error is discarded");
    assert!(
        report.is_ok(),
        "the discarded activation leaves no tree failure: {:?}",
        report.errors()
    );
    assert!(!report.changed(), "nothing visible changed");
}

#[component]
fn LiveThenPanicText() -> MountResult<MountPlan> {
    let live = signal(String::from("live"));
    view! { <view><text>{live}</text><PanicText /></view> }
}

#[test]
fn a_failed_window_first_refresh_removes_its_released_patches() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <LiveThenPanicText /> }
        })
    })
    .expect("declare the window");
    let error = app
        .show("main")
        .expect_err("the second child panics during the first refresh");
    assert!(matches!(error, WindowError::Mount(MountError::Panic(_))));
    let mut state = app.state.borrow_mut();
    assert!(
        state.binding_patches.take().is_empty(),
        "no patch survives the released window tree"
    );
    assert!(
        state.nodes.binding_tables.is_empty(),
        "the failed window mount drops its binding table"
    );
}

#[component]
fn WindowedRowsHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert_batch((0..40).map(|index| format!("r{index}")))?;
                Ok(())
            }}>"seed"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                {move |row: RowView<TodoRow>| view! {
                    <text>{once(format!("row {}", row.key().raw()))}</text>
                }}
            </For>
        </view>
    }
}

#[test]
fn row_window_ticks_do_not_accumulate_stale_patches() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <WindowedRowsHost /> }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    app.click_label("seed").expect("seed the rows");
    let band = app.presentation_of(window).expect("snapshot").row_bands()[0].key();
    for tick in 0..6 {
        let revision = app.presentation_revision_of(window).expect("revision");
        let report = app
            .set_row_window(window, band, 4 + tick * 4, 4)
            .expect("scroll down");
        assert!(
            report.is_ok(),
            "tick {tick} reports no tree failure: {:?}",
            report.errors()
        );
        assert_ne!(
            app.presentation_revision_of(window).expect("revision"),
            revision,
            "tick {tick} advances the revision for a changed window"
        );
        let mut state = app.state.borrow_mut();
        let patches = state.binding_patches.parts();
        assert!(
            !patches.is_empty(),
            "tick {tick} changes the spacer heights"
        );
        for (tree, node, part) in &patches {
            assert!(
                state.nodes.get(*node).is_ok(),
                "tick {tick} left a patch for a released node: {part:?}"
            );
            assert_eq!(
                state.nodes.tree_of(*node),
                Some(*tree),
                "tick {tick} patch names its tree"
            );
        }
        assert!(
            patches.len() <= 8,
            "tick {tick} keeps a bounded per-turn log: {}",
            patches.len()
        );
        let _ = state.binding_patches.take();
    }
}

#[component]
fn ShowTextHost() -> MountResult<MountPlan> {
    let open = signal(false);
    let label = signal(String::from("a"));
    view! {
        <view>
            <Show when={open}><text>{label}</text></Show>
            <button
                aria:label="open"
                on:click={move || {
                    label.set(String::from("b"));
                    open.set(true);
                }}
            >"open"</button>
        </view>
    }
}

#[test]
fn a_show_mount_turn_evaluates_each_binding_once() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ShowTextHost /> }).expect("mount");
    let report = app.refresh().expect("drain the mount turn");
    assert!(
        report.is_ok(),
        "the mount drain reports no tree failure: {:?}",
        report.errors()
    );
    let _ = crate::node::take_binding_evaluations();
    app.click_label("open").expect("open the branch");
    assert_eq!(
        crate::node::take_binding_evaluations(),
        2,
        "one when evaluation and one text evaluation in the turn"
    );
}

#[component]
fn ForShowHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let inner = signal(true);
    let seed_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert("row")?;
                Ok(())
            }}>"seed"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |_row: RowView<TodoRow>| view! {
                    <Show when={inner}><text>"row"</text></Show>
                }}
            </For>
        </view>
    }
}

#[test]
fn a_for_row_mount_evaluates_nested_triggers_once() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ForShowHost /> }).expect("mount");
    let report = app.refresh().expect("drain the mount turn");
    assert!(
        report.is_ok(),
        "the mount drain reports no tree failure: {:?}",
        report.errors()
    );
    let _ = crate::node::take_binding_evaluations();
    app.click_label("seed").expect("seed a row");
    assert_eq!(
        crate::node::take_binding_evaluations(),
        2,
        "one ForEach evaluation and one nested when evaluation in the turn"
    );
}

#[component]
fn ForRejectHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let calls = Rc::new(Cell::new(0usize));
    let item_calls = calls.clone();
    let seed_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert_batch(["A".to_owned(), "B".to_owned()])?;
                Ok(())
            }}>"seed"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |_row: RowView<TodoRow>| -> MountResult<MountPlan> {
                    let index = item_calls.get();
                    item_calls.set(index + 1);
                    if index == 1 {
                        return Err(MountError::Component("row factory boom"));
                    }
                    view! { <Show when={once(true)}><text>"row"</text></Show> }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_rejected_for_row_does_not_bump_the_tree_revision() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ForRejectHost /> }).expect("mount");
    let report = app.refresh().expect("drain the mount turn");
    assert!(
        report.is_ok(),
        "the mount drain reports no tree failure: {:?}",
        report.errors()
    );
    let revision = app.presentation_revision();
    let before = app.presentation().expect("snapshot");
    let report = app
        .click_label("seed")
        .expect("the second fresh row failure is contained");
    assert!(matches!(
        report.errors(),
        [TurnError::FactoryFailed(MountError::Component(
            "row factory boom"
        ))]
    ));
    assert_eq!(
        app.presentation_revision(),
        revision,
        "rejected rows are not a visible change"
    );
    assert_eq!(
        app.presentation().expect("snapshot"),
        before,
        "the snapshot is unchanged after the rejected rows"
    );
}

#[component]
fn FailingBranch() -> MountResult<MountPlan> {
    Err(MountError::Component("branch boom"))
}

#[component]
fn BrokenShowHost() -> MountResult<MountPlan> {
    let first = signal(false);
    let second = signal(false);
    view! {
        <view>
            <Show when={first}><FailingBranch /></Show>
            <Show when={second}><text>"second shown"</text></Show>
            <button
                aria:label="go"
                on:click={move || {
                    first.set(true);
                    second.set(true);
                }}
            >"go"</button>
        </view>
    }
}

#[test]
fn a_rejected_branch_does_not_freeze_later_structure() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <BrokenShowHost /> }).expect("mount");
    let report = app.refresh().expect("drain the mount turn");
    assert!(
        report.is_ok(),
        "the mount drain reports no tree failure: {:?}",
        report.errors()
    );
    let report = app
        .click_label("go")
        .expect("the first branch failure is contained");
    assert!(
        matches!(
            report.errors(),
            [TurnError::FactoryFailed(MountError::Component(
                "branch boom"
            ))]
        ),
        "unexpected failure: {:?}",
        report.errors()
    );
    assert!(
        app.texts().iter().any(|text| text == "second shown"),
        "the sibling Show still evaluates and mounts"
    );

    let report = app
        .refresh()
        .expect("the broken branch is retried next turn");
    assert_eq!(
        report.errors(),
        [MountError::Component("branch boom")],
        "the retried refresh reports exactly the rejected branch"
    );
    assert!(
        app.texts().iter().any(|text| text == "second shown"),
        "the sibling stays mounted while the failure persists"
    );
}

#[component]
fn FailingWindowA(store: TodoStore) -> MountResult<MountPlan> {
    let open = signal(false);
    view! {
        <view>
            <button aria:label="break" on:click={move || -> Result<(), WriteError> {
                store.insert("row")?;
                open.set(true);
                Ok(())
            }}>"break"</button>
            <Show when={open}><FailingBranch /></Show>
        </view>
    }
}

#[component]
fn StatusWindowB(store: TodoStore) -> MountResult<MountPlan> {
    let status = memo(move || format!("{} rows", store.rows(TodoFilter::All).len()));
    view! { <text aria:label="status">{status}</text> }
}

fn status_text(app: &Runtime, window: WindowCtx) -> String {
    app.presentation_of(window)
        .expect("snapshot")
        .find_label("status")
        .expect("the status element")
        .text()
}

#[test]
fn a_failing_window_does_not_freeze_other_windows() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let store = app.setup(TodoStore::new).expect("application setup");
    app.declare_windows(move |catalog| {
        let store_a = store.clone();
        let store_b = store.clone();
        catalog.window(WindowSpec::new("a").primary(), move |_| {
            let store = store_a.clone();
            view! { <FailingWindowA store={store} /> }
        })?;
        catalog.window(WindowSpec::new("b"), move |_| {
            let store = store_b.clone();
            view! { <StatusWindowB store={store} /> }
        })?;
        Ok(())
    })
    .expect("declare the windows");
    let a = app.show("a").expect("show window a");
    let b = app.show("b").expect("show window b");
    assert_eq!(status_text(&app, b), "0 rows");

    let node = app
        .presentation_of(a)
        .expect("snapshot")
        .find_label("break")
        .expect("the break button")
        .id();
    let report = app
        .click_node(node)
        .expect("the a branch failure is contained");
    assert!(
        matches!(
            report.errors(),
            [TurnError::FactoryFailed(MountError::Component(
                "branch boom"
            ))]
        ),
        "unexpected failure: {:?}",
        report.errors()
    );
    assert_eq!(
        status_text(&app, b),
        "1 rows",
        "the later window still refreshes in the failing turn"
    );
}

#[component]
fn RowFaultWindow() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let calls = Rc::new(Cell::new(0usize));
    let item_calls = calls.clone();
    let armed = signal(false);
    let seed_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert_batch((0..40).map(|index| format!("r{index}")))?;
                Ok(())
            }}>"seed"</button>
            <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
            <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                {move |_row: RowView<TodoRow>| -> MountResult<MountPlan> {
                    let index = item_calls.get();
                    item_calls.set(index + 1);
                    if armed.get() && index >= 34 {
                        return Err(MountError::Component("row boom"));
                    }
                    view! { <text>"row"</text> }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_failed_row_window_tick_keeps_the_revision_and_can_retry() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <RowFaultWindow /> }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    app.click_label("seed").expect("seed the rows");
    app.click_label("arm").expect("arm the row fault");
    let band = app.presentation_of(window).expect("snapshot").row_bands()[0].key();
    let revision = app.presentation_revision_of(window).expect("revision");

    let failure = app
        .set_row_window(window, band, 32, 8)
        .expect_err("the fresh row fails");
    assert!(
        matches!(
            &failure,
            WindowError::Mount(MountError::FactoryFailed(error))
                if **error == MountError::Component("row boom")
        ),
        "unexpected failure: {failure:?}"
    );
    assert_eq!(
        app.presentation_revision_of(window).expect("revision"),
        revision,
        "a rejected window request does not advance the revision"
    );
    assert_eq!(
        app.presentation_of(window).expect("snapshot").row_bands()[0].first_row(),
        0,
        "the failed request is rolled back"
    );

    let failure = app
        .set_row_window(window, band, 32, 8)
        .expect_err("the retry still hits the armed fault");
    assert!(
        matches!(
            &failure,
            WindowError::Mount(MountError::FactoryFailed(error))
                if **error == MountError::Component("row boom")
        ),
        "an identical retry is not swallowed: {failure:?}"
    );

    app.click_label("disarm").expect("disarm the row fault");
    let report = app
        .set_row_window(window, band, 32, 8)
        .expect("the retry applies");
    assert!(
        report.is_ok(),
        "the recovered structure turn is clean: {:?}",
        report.errors()
    );
    assert!(
        report.changed(),
        "the window change is applied once the rows mount"
    );
    assert_eq!(
        app.presentation_of(window).expect("snapshot").row_bands()[0].first_row(),
        32
    );
}

#[component]
fn CommittedTickWindow() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let broken = signal(false);
    let seed_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert_batch((0..40).map(|index| format!("r{index}")))?;
                Ok(())
            }}>"seed"</button>
            <button aria:label="break" on:click={move || broken.set(true)}>"break"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                {move |_row: RowView<TodoRow>| view! { <text>"row"</text> }}
            </For>
            <Show when={broken}><FailingBranch /></Show>
        </view>
    }
}

fn row_band_first(app: &Runtime, window: WindowCtx) -> usize {
    app.presentation_of(window).expect("snapshot").row_bands()[0].first_row()
}

#[test]
fn a_failed_batch_restores_the_committed_windows() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <CommittedTickWindow /> }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    app.click_label("seed").expect("seed the rows");
    let band = app.presentation_of(window).expect("snapshot").row_bands()[0].key();
    let report = app
        .set_row_window(window, band, 2, 8)
        .expect("the first window applies");
    assert!(
        report.is_ok(),
        "a clean window application reports no tree failure: {:?}",
        report.errors()
    );
    assert!(report.changed());
    assert_eq!(row_band_first(&app, window), 2);

    // 后续兄弟节点失败：整个批量结构 turn 失败，已经提交的新窗口也要
    // 搬回旧窗口，请求映射与已提交的 first_row/spacer 不能分叉。
    let report = app
        .click_label("break")
        .expect("the show branch failure is contained");
    assert!(
        matches!(
            report.errors(),
            [TurnError::FactoryFailed(MountError::Component(
                "branch boom"
            ))]
        ),
        "unexpected failure: {:?}",
        report.errors()
    );
    let revision = app.presentation_revision_of(window).expect("revision");
    let failure = app
        .set_row_window(window, band, 4, 8)
        .expect_err("the later sibling fails the turn");
    assert!(
        matches!(
            failure,
            WindowError::Mount(MountError::Component("branch boom"))
        ),
        "unexpected failure: {failure:?}"
    );
    assert_eq!(
        row_band_first(&app, window),
        2,
        "the failed batch restores the committed window"
    );
    {
        let state = app.state.borrow();
        assert!(
            state.row_window_batch.is_none(),
            "the failed turn leaves no batch marker behind"
        );
    }
    assert_ne!(
        app.presentation_revision_of(window).expect("revision"),
        revision,
        "the failed batch reports the restored window as a change"
    );
    let report = app
        .set_row_window(window, band, 2, 8)
        .expect("the restored request is recorded");
    assert!(
        report.is_ok(),
        "the restored request is not a failure: {:?}",
        report.errors()
    );
    assert!(
        !report.changed(),
        "the restored request matches the committed window"
    );

    // 普通刷新失败也不能把窗口悄悄挪回默认值：请求映射必须描述
    // 已提交的行窗口。
    let report = app.refresh().expect("the branch still fails");
    assert_eq!(
        report.errors(),
        [MountError::Component("branch boom")],
        "the failing refresh reports exactly the rejected branch"
    );
    assert_eq!(
        row_band_first(&app, window),
        2,
        "a failing refresh keeps the committed window"
    );

    // 被回滚的请求不会因为“请求已存在”被吞掉：重试仍然先经过
    // 结构 turn，并再次失败。
    let failure = app
        .set_row_window(window, band, 4, 8)
        .expect_err("the retry still fails the turn");
    assert!(
        matches!(
            failure,
            WindowError::Mount(MountError::Component("branch boom"))
        ),
        "unexpected failure: {failure:?}"
    );
    assert_eq!(
        row_band_first(&app, window),
        2,
        "the retried batch restores the committed window again"
    );
}

#[component]
fn RetainedRowStructureHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let inner = signal(false);
    let armed = signal(false);
    let seed_store = store.clone();
    let go_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert_batch(["a".to_owned(), "b".to_owned()])?;
                Ok(())
            }}>"seed"</button>
            <button aria:label="go" on:click={move || -> Result<(), WriteError> {
                go_store.insert("c")?;
                armed.set(true);
                inner.set(true);
                Ok(())
            }}>"go"</button>
            <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                {move |_row: RowView<TodoRow>| -> MountResult<MountPlan> {
                    if armed.get() {
                        return Err(MountError::Component("row boom"));
                    }
                    view! { <Show when={inner}><text>"row-inner"</text></Show> }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_failed_for_row_does_not_freeze_retained_row_structure() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <RetainedRowStructureHost /> })
        .expect("mount");
    let report = app.refresh().expect("drain the mount turn");
    assert!(
        report.is_ok(),
        "the mount drain reports no tree failure: {:?}",
        report.errors()
    );
    app.click_label("seed").expect("seed the retained rows");

    // 新插入的行挂载失败，但已提交行的嵌套 Show 仍要在这一帧求值。
    let report = app
        .click_label("go")
        .expect("the fresh row failure is contained");
    assert!(
        matches!(
            report.errors(),
            [TurnError::FactoryFailed(MountError::Component("row boom"))]
        ),
        "unexpected failure: {:?}",
        report.errors()
    );
    let inners = app
        .texts()
        .iter()
        .filter(|text| text.as_str() == "row-inner")
        .count();
    assert_eq!(
        inners, 2,
        "both retained rows mount their nested branch in the failing turn"
    );

    let report = app.refresh().expect("the fresh row still fails");
    assert_eq!(
        report.errors(),
        [MountError::FactoryFailed(Box::new(MountError::Component(
            "row boom"
        )))],
        "the failing fresh row stays a typed refresh failure"
    );
    assert_eq!(
        app.texts()
            .iter()
            .filter(|text| text.as_str() == "row-inner")
            .count(),
        2,
        "the retained branches stay mounted while the failure persists"
    );

    app.click_label("disarm").expect("disarm the row fault");
    assert_eq!(
        app.texts()
            .iter()
            .filter(|text| text.as_str() == "row-inner")
            .count(),
        3,
        "the fresh row mounts its nested branch once the fault clears"
    );
}

#[component]
fn RetainedFallbackStructureHost() -> MountResult<MountPlan> {
    let inner = signal(false);
    let broken = signal(false);
    view! {
        <view>
            <button aria:label="go" on:click={move || {
                broken.set(true);
                inner.set(true);
            }}>"go"</button>
            <Show when={broken} fallback={move || view! {
                <Show when={inner}><text>"fallback-inner"</text></Show>
            }}>
                <FailingBranch />
            </Show>
        </view>
    }
}

#[test]
fn a_failed_show_branch_does_not_freeze_the_retained_branch_structure() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <RetainedFallbackStructureHost /> })
        .expect("mount");
    let report = app.refresh().expect("drain the mount turn");
    assert!(
        report.is_ok(),
        "the mount drain reports no tree failure: {:?}",
        report.errors()
    );

    let report = app
        .click_label("go")
        .expect("the proposed branch failure is contained");
    assert!(
        matches!(
            report.errors(),
            [TurnError::FactoryFailed(MountError::Component(
                "branch boom"
            ))]
        ),
        "unexpected failure: {:?}",
        report.errors()
    );
    assert!(
        app.texts().iter().any(|text| text == "fallback-inner"),
        "the retained fallback still evaluates its nested Show"
    );

    let report = app
        .refresh()
        .expect("the proposed branch is retried next turn");
    assert_eq!(
        report.errors(),
        [MountError::Component("branch boom")],
        "the retried refresh reports exactly the rejected branch"
    );
    assert!(
        app.texts().iter().any(|text| text == "fallback-inner"),
        "the retained fallback stays mounted while the failure persists"
    );
}

#[component]
fn RetainedThenStructureHost() -> MountResult<MountPlan> {
    let inner = signal(false);
    let shown = signal(true);
    view! {
        <view>
            <button aria:label="go" on:click={move || {
                shown.set(false);
                inner.set(true);
            }}>"go"</button>
            <Show
                when={shown}
                fallback={move || -> MountResult<MountPlan> {
                    Err(MountError::Component("fallback boom"))
                }}
            >
                <Show when={inner}><text>"then-inner"</text></Show>
            </Show>
        </view>
    }
}

#[test]
fn a_failed_fallback_factory_does_not_freeze_the_retained_then_branch() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <RetainedThenStructureHost /> })
        .expect("mount");
    let report = app.refresh().expect("drain the mount turn");
    assert!(
        report.is_ok(),
        "the mount drain reports no tree failure: {:?}",
        report.errors()
    );

    let report = app
        .click_label("go")
        .expect("the proposed fallback failure is contained");
    assert!(
        matches!(
            report.errors(),
            [TurnError::FactoryFailed(MountError::Component(
                "fallback boom"
            ))]
        ),
        "unexpected failure: {:?}",
        report.errors()
    );
    assert!(
        app.texts().iter().any(|text| text == "then-inner"),
        "the retained then branch still evaluates its nested Show"
    );
}

#[component]
fn WindowedForInShowHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let open = signal(false);
    let seed_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert_batch((0..40).map(|index| format!("r{index}")))?;
                Ok(())
            }}>"seed"</button>
            <button aria:label="toggle" on:click={move || open.set(!open.get())}>"toggle"</button>
            <Show when={open}>
                {{
                    let store = store.clone();
                    ChildrenFactory::from(move || {
                        let store = store.clone();
                        view! {
                            <For each={rows} store={store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                                {move |_row: RowView<TodoRow>| view! { <text>"row"</text> }}
                            </For>
                        }
                    })
                }}
            </Show>
        </view>
    }
}

fn assert_no_row_window_batch_state(app: &Runtime) {
    let state = app.state.borrow();
    assert!(
        state.row_window_batch.is_none(),
        "no row-window batch state survives its turn"
    );
}

#[test]
fn row_window_batch_state_does_not_survive_or_accumulate() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <WindowedForInShowHost /> }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    app.click_label("seed").expect("seed the rows");
    // 普通刷新（没有宿主批量 turn）不留下任何批状态。
    app.click_label("toggle").expect("open the windowed for");
    assert_no_row_window_batch_state(&app);
    let band = app.presentation_of(window).expect("snapshot").row_bands()[0].key();

    // 成功的批量 turn 结束后同样清零，而不是把批标记留给下一轮。
    let report = app
        .set_row_window(window, band, 2, 4)
        .expect("the batch applies");
    assert!(
        report.is_ok(),
        "a clean batch reports no tree failure: {:?}",
        report.errors()
    );
    assert!(report.changed());
    assert_no_row_window_batch_state(&app);
    assert_eq!(
        app.presentation_of(window).expect("snapshot").row_bands()[0].first_row(),
        2,
        "the successful batch applies its window"
    );

    // 卸载/重挂多轮也不会累积批状态；行带请求随 owner 释放。
    for _ in 0..4 {
        app.click_label("toggle").expect("close the windowed for");
        app.click_label("toggle").expect("reopen the windowed for");
        assert_no_row_window_batch_state(&app);
    }
    {
        let state = app.state.borrow();
        assert_eq!(
            state.owner_bands.len(),
            1,
            "the live windowed for owns exactly one band"
        );
    }
    app.click_label("toggle").expect("close the windowed for");
    assert_no_row_window_batch_state(&app);
    let state = app.state.borrow();
    assert!(
        state.row_windows.is_empty(),
        "row-window requests die with their for"
    );
    assert!(
        state.owner_bands.is_empty(),
        "band ownership dies with its for"
    );
}

/// 两个兄弟窗口化 `For`：A 正常，B 在 armed 时让新行工厂失败。
#[component]
fn TwoBandRows() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let armed = signal(false);
    // 动态文本绑定：失败回滚重挂的行必须重新求值。
    let mark = signal(String::from("m"));
    let seed_store = store.clone();
    let store_a = store.clone();
    let store_b = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert_batch((0..40).map(|index| format!("r{index}")))?;
                Ok(())
            }}>"seed"</button>
            <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
            <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
            <For each={rows} store={store_a} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                {move |row: RowView<TodoRow>| view! {
                    <button aria:label={once(format!("a {}", row.key().raw()))}>
                        <text>{mark}</text>
                    </button>
                }}
            </For>
            <For each={rows} store={store_b} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                {move |row: RowView<TodoRow>| {
                    if armed.get() {
                        return Err(MountError::Component("b boom"));
                    }
                    view! {
                        <button aria:label={once(format!("b {}", row.key().raw()))}>"b"</button>
                    }
                }}
            </For>
        </view>
    }
}

/// 第一条 band 的焦点行可通过一行 grace 保留，第二条 band 可注入工厂失败。
#[component]
fn GraceBandRows() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let armed = signal(false);
    let seed_store = store.clone();
    let store_a = store.clone();
    let store_b = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert_batch((0..40).map(|index| format!("r{index}")))?;
                Ok(())
            }}>"seed"</button>
            <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
            <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
            <view class="gap-0">
                <For each={rows} store={store_a} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                    {move |row: RowView<TodoRow>| {
                        let label = format!("a {}", row.key().raw());
                        view! {
                            <view style:height={once(px(20.0))}>
                                <text-input
                                    aria:label={once(label)}
                                    value={once(format!("v{}", row.key().raw()))}
                                />
                            </view>
                        }
                    }}
                </For>
            </view>
            <view class="gap-0">
                <For each={rows} store={store_b} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                    {move |row: RowView<TodoRow>| {
                        if armed.get() {
                            return Err(MountError::Component("b boom"));
                        }
                        view! {
                            <view style:height={once(px(20.0))}>
                                <text>{once(format!("b {}", row.key().raw()))}</text>
                            </view>
                        }
                    }}
                </For>
            </view>
        </view>
    }
}

#[test]
fn a_failed_band_batch_keeps_the_focused_grace_row_and_its_caret() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <GraceBandRows /> }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    app.click_label("seed").expect("seed the rows");
    let bands = {
        let snapshot = app.presentation_of(window).expect("snapshot");
        [snapshot.row_bands()[0].key(), snapshot.row_bands()[1].key()]
    };

    app.focus("a 5").expect("focus the grace row");
    assert!(app.set_caret("a 5", 1), "place the caret in the row");
    let focused = app
        .presentation_of(window)
        .expect("snapshot")
        .find_label("a 5")
        .expect("the focused row")
        .id();
    assert_eq!(
        app.presentation_of(window).expect("snapshot").focus(),
        Some(focused),
        "the input holds the presented focus before the window move"
    );

    let report = app
        .set_row_window(window, bands[0], 5, 10)
        .expect("the focused row is kept by one-row grace");
    assert!(
        report.is_ok(),
        "the grace window turn is clean: {:?}",
        report.errors()
    );
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(
        snapshot.row_bands()[0].first_row(),
        4,
        "the grace row expands the committed window"
    );
    assert_eq!(snapshot.focus(), Some(focused));

    app.click_label("arm").expect("arm the second band");
    let failure = app
        .set_row_windows(
            window,
            &[
                (bands[0], RowWindow::new(4, 10)),
                (bands[1], RowWindow::new(35, 5)),
            ],
        )
        .expect_err("the second band's factory fails");
    assert!(
        matches!(
            &failure,
            WindowError::Mount(MountError::FactoryFailed(error))
                if **error == MountError::Component("b boom")
        ),
        "unexpected failure: {failure:?}"
    );

    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(
        snapshot.row_bands()[0].first_row(),
        4,
        "the repair restores the pre-turn grace window"
    );
    assert!(
        snapshot.find_label("a 5").is_some(),
        "the focused row stays mounted"
    );
    assert_eq!(snapshot.focus(), Some(focused));
    assert_eq!(
        app.caret("a 5"),
        Some(1),
        "the focused input keeps its caret"
    );
    assert_eq!(
        app.state.borrow().row_windows.get(&bands[0]),
        Some(&RowWindow::new(5, 10)),
        "the request is rolled back to the pre-turn raw window"
    );
}

#[test]
fn a_hidden_window_rejects_row_window_batches_before_any_structure_change() {
    let (mut app, window, bands) = two_band_fixture();
    app.hide(window).expect("hide the window");
    let failure = app
        .set_row_windows(window, &[(bands[0], RowWindow::new(5, 10))])
        .expect_err("a hidden window rejects the batch");
    assert!(matches!(failure, WindowError::Hidden));
    assert!(
        app.state.borrow().row_windows.is_empty(),
        "the rejected batch installs no request"
    );
}

/// Confirm 策略的双 band 列表；close handler 显示声明的确认窗口并
/// 返回 `Pending`。epoch 完全由公开 `request_close` 建立，测试不注入
/// `state.close_epochs`。
fn two_band_confirm_fixture() -> (Runtime, WindowCtx, [u64; 2]) {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main")
                .primary()
                .close_policy(ClosePolicy::Confirm),
            |window| {
                window
                    .on_close(move |_event| {
                        window
                            .request_show("confirm")
                            .expect("the close handler shows the confirmation window");
                        CloseOutcome::Pending
                    })
                    .expect("register the close handler");
                view! { <TwoBandRows /> }
            },
        )?;
        catalog.window(WindowSpec::new("confirm").confirmation_for("main"), |_| {
            view! { <view><text>"confirm"</text></view> }
        })
    })
    .expect("declare the confirm windows");
    let window = app.show("main").expect("show the main window");
    app.click_label("seed").expect("seed the rows");
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(snapshot.row_bands().len(), 2, "two windowed fors");
    let bands = [snapshot.row_bands()[0].key(), snapshot.row_bands()[1].key()];
    (app, window, bands)
}

#[test]
fn a_close_suspended_window_rejects_row_window_batches_before_any_factory() {
    let (mut app, window, bands) = two_band_confirm_fixture();
    app.request_close(window)
        .expect("the public close request creates the pending epoch");
    assert!(
        !app.window_accepts_input(window),
        "the pending epoch suspends the parent window"
    );

    let failure = app
        .set_row_windows(window, &[(bands[0], RowWindow::new(5, 10))])
        .expect_err("a close-suspended window rejects the batch");
    assert!(matches!(failure, WindowError::Suspended));
    assert!(
        app.state.borrow().row_windows.is_empty(),
        "the rejected batch installs no request"
    );
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(
        snapshot.row_bands()[0].first_row(),
        0,
        "the rejected batch does not move the mounted band"
    );
}

/// 公开关闭协议：Deny 解除 epoch 后父窗口恢复输入；随后关闭并重开的
/// 新 activation 不受任何遗留挂起影响，窗口化批次正常应用。
#[test]
fn a_denied_close_epoch_does_not_suspend_the_reopened_window() {
    let (mut app, window, _) = two_band_confirm_fixture();
    app.request_close(window)
        .expect("the public close request creates the pending epoch");
    assert!(!app.window_accepts_input(window));

    let confirmation = app
        .windows()
        .iter()
        .find(|info| info.spec.key() == "confirm")
        .expect("the close handler showed the confirmation window")
        .window;
    app.request_close(confirmation)
        .expect("the confirmation close denies the pending epoch");
    assert!(
        app.window_accepts_input(window),
        "Deny restores the parent's input"
    );
    assert!(app.window_alive(window), "the parent stays open");

    app.close_window(window).expect("close the parent");
    let reopened = app.show("main").expect("reopen the window");
    assert_ne!(
        window.activation(),
        reopened.activation(),
        "a reopened key gets a new activation"
    );
    assert!(
        app.window_accepts_input(reopened),
        "the old activation's epoch does not suspend the reopened window"
    );
    app.click_label("seed").expect("seed the reopened rows");
    let snapshot = app.presentation_of(reopened).expect("snapshot");
    assert_eq!(snapshot.row_bands().len(), 2, "two windowed fors");
    let bands = [snapshot.row_bands()[0].key(), snapshot.row_bands()[1].key()];
    let report = app
        .set_row_windows(reopened, &[(bands[0], RowWindow::new(5, 10))])
        .expect("the reopened window accepts row-window batches");
    assert!(
        report.is_ok(),
        "the reopened batch reports no tree failure: {:?}",
        report.errors()
    );
    let snapshot = app.presentation_of(reopened).expect("snapshot");
    assert_eq!(
        snapshot.row_bands()[0].first_row(),
        5,
        "the batch applies to the new activation"
    );
}

fn count_labels(app: &Runtime, window: WindowCtx, prefix: &str) -> usize {
    app.presentation_of(window)
        .expect("snapshot")
        .elements()
        .filter_map(SnapshotElement::label)
        .filter(|label| label.starts_with(prefix))
        .count()
}

fn two_band_fixture() -> (Runtime, WindowCtx, [u64; 2]) {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <TwoBandRows /> }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    app.click_label("seed").expect("seed the rows");
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(snapshot.row_bands().len(), 2, "two windowed fors");
    let bands = [snapshot.row_bands()[0].key(), snapshot.row_bands()[1].key()];
    (app, window, bands)
}

#[test]
fn a_batch_applies_every_band_and_unchanged_batches_reuse_the_scene() {
    let (mut app, window, bands) = two_band_fixture();
    let revision = app.presentation_revision_of(window).expect("revision");
    let report = app
        .set_row_windows(
            window,
            &[
                (bands[0], RowWindow::new(40, 10)),
                (bands[1], RowWindow::new(20, 5)),
            ],
        )
        .expect("both bands apply");
    assert!(
        report.is_ok(),
        "a clean batch reports no tree failure: {:?}",
        report.errors()
    );
    assert!(report.changed(), "a changed batch reports a new scene");
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(snapshot.row_bands()[0].first_row(), 40);
    assert_eq!(snapshot.row_bands()[1].first_row(), 20);
    assert_eq!(
        count_labels(&app, window, "b "),
        5,
        "the second band mounts exactly its own window"
    );
    assert_eq!(
        count_labels(&app, window, "a "),
        0,
        "the first band unmounts rows outside its empty window"
    );
    assert_ne!(
        app.presentation_revision_of(window).expect("revision"),
        revision,
        "a changed batch advances the revision"
    );

    let revision = app.presentation_revision_of(window).expect("revision");
    let report = app
        .set_row_windows(
            window,
            &[
                (bands[0], RowWindow::new(40, 10)),
                (bands[1], RowWindow::new(20, 5)),
            ],
        )
        .expect("the identical batch is a no-op");
    assert!(
        report.is_ok(),
        "an identical batch reports no tree failure: {:?}",
        report.errors()
    );
    assert!(
        !report.changed(),
        "an identical batch reuses the committed scene"
    );
    assert_eq!(
        app.presentation_revision_of(window).expect("revision"),
        revision,
        "an identical batch does not advance the revision"
    );
}

#[test]
fn an_empty_batch_is_a_no_op() {
    let (mut app, window, _bands) = two_band_fixture();
    let revision = app.presentation_revision_of(window).expect("revision");
    let report = app
        .set_row_windows(window, &[])
        .expect("an empty batch succeeds");
    assert!(
        report.is_ok(),
        "an empty batch reports no tree failure: {:?}",
        report.errors()
    );
    assert!(!report.changed());
    assert_eq!(
        app.presentation_revision_of(window).expect("revision"),
        revision
    );
}

#[test]
fn a_batch_with_one_stale_band_applies_none_of_its_bands() {
    let (mut app, window, bands) = two_band_fixture();
    let revision = app.presentation_revision_of(window).expect("revision");
    let failure = app
        .set_row_windows(
            window,
            &[
                (bands[0], RowWindow::new(40, 10)),
                (bands[1].wrapping_add(1), RowWindow::new(20, 5)),
            ],
        )
        .expect_err("the stale band rejects the batch");
    assert!(
        matches!(failure, WindowError::Stale),
        "unexpected failure: {failure:?}"
    );
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(snapshot.row_bands()[0].first_row(), 0);
    assert_eq!(snapshot.row_bands()[1].first_row(), 0);
    assert_eq!(
        app.presentation_revision_of(window).expect("revision"),
        revision,
        "a rejected batch does not refresh"
    );
    assert!(
        app.state.borrow().row_windows.is_empty(),
        "a rejected batch installs no requests"
    );
}

#[test]
fn a_batch_with_a_foreign_band_applies_none_of_its_bands() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <TwoBandRows /> }
        })?;
        catalog.window(WindowSpec::new("other"), |_| {
            view! { <TwoBandRows /> }
        })?;
        Ok(())
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show main");
    let other = app.show("other").expect("show other");
    app.show("main").expect("focus main again");
    let main_band = app.presentation_of(main).expect("snapshot").row_bands()[0].key();
    let other_band = app.presentation_of(other).expect("snapshot").row_bands()[0].key();
    let failure = app
        .set_row_windows(
            main,
            &[
                (main_band, RowWindow::new(20, 5)),
                (other_band, RowWindow::new(20, 5)),
            ],
        )
        .expect_err("a band from another window rejects the batch");
    assert!(
        matches!(failure, WindowError::Stale),
        "unexpected failure: {failure:?}"
    );
    assert!(
        app.state.borrow().row_windows.is_empty(),
        "the foreign band applies nothing"
    );
    assert_eq!(
        app.presentation_of(main).expect("snapshot").row_bands()[0].first_row(),
        0
    );
}

/// 两个行带的工厂共享同一个失败条件：回滚时旧行也挂不回去。
#[component]
fn SharedFaultBands() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let armed = signal(false);
    // 动态文本绑定：修复重挂的行必须重新求值，否则呈现为空。
    let mark = signal(String::from("m"));
    let seed_store = store.clone();
    let store_a = store.clone();
    let store_b = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert_batch((0..40).map(|index| format!("r{index}")))?;
                Ok(())
            }}>"seed"</button>
            <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
            <button aria:label="disarm" on:click={move || armed.set(false)}>"disarm"</button>
            <For each={rows} store={store_a} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                {move |row: RowView<TodoRow>| {
                    if armed.get() {
                        return Err(MountError::Component("a boom"));
                    }
                    view! {
                        <button aria:label={once(format!("a {}", row.key().raw()))}>
                            <text>{mark}</text>
                        </button>
                    }
                }}
            </For>
            <For each={rows} store={store_b} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                {move |row: RowView<TodoRow>| {
                    if armed.get() {
                        return Err(MountError::Component("b boom"));
                    }
                    view! {
                        <button aria:label={once(format!("b {}", row.key().raw()))}>"b"</button>
                    }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_failed_rollback_keeps_requests_describing_the_committed_windows() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <SharedFaultBands /> }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    app.click_label("seed").expect("seed the rows");
    let snapshot = app.presentation_of(window).expect("snapshot");
    let bands = [snapshot.row_bands()[0].key(), snapshot.row_bands()[1].key()];
    app.click_label("arm").expect("arm the shared fault");
    let failure = app
        .set_row_windows(
            window,
            &[
                // 第一个行带的目标区间已经挂载，不需要运行工厂即可提交。
                (bands[0], RowWindow::new(5, 10)),
                // 第二个行带必须新挂载行，共享故障让它失败。
                (bands[1], RowWindow::new(35, 5)),
            ],
        )
        .expect_err("the second band's factory fails");
    assert!(
        matches!(
            &failure,
            WindowError::Mount(MountError::FactoryFailed(error))
                if **error == MountError::Component("b boom")
        ),
        "unexpected failure: {failure:?}"
    );
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(
        snapshot.row_bands()[0].first_row(),
        5,
        "the first band keeps its committed window when its old rows cannot remount"
    );
    assert_eq!(
        app.texts()
            .iter()
            .filter(|text| text.as_str() == "m")
            .count(),
        10,
        "the repaired rows evaluate their value bindings instead of rendering empty"
    );
    assert_eq!(
        app.state.borrow().row_windows.get(&bands[0]).copied(),
        Some(RowWindow::new(5, 10)),
        "the request map describes the window that is actually committed"
    );
    assert_eq!(
        app.state.borrow().row_windows.get(&bands[1]).copied(),
        None,
        "the failed band keeps its old default window"
    );

    // 失败的修复不能留下一个会在下一次普通刷新时偷偷移动的窗口。
    app.click_label("disarm").expect("disarm the shared fault");
    let report = app.refresh().expect("the ordinary refresh succeeds");
    assert!(
        report.is_ok(),
        "the ordinary refresh after the repair is clean: {:?}",
        report.errors()
    );
    assert_eq!(
        app.presentation_of(window).expect("snapshot").row_bands()[0].first_row(),
        5,
        "the committed window stays where the failed batch left it"
    );
    assert_eq!(
        count_labels(&app, window, "a "),
        10,
        "the committed window still mounts exactly its rows"
    );
}

/// 外层、嵌套内层与兄弟三个行带共享同一个失败条件；外层与内层的目标
/// 区间都已挂载（提交不需要工厂），兄弟行带需要新行并失败。
#[component]
fn NestedFaultBands() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let armed = signal(false);
    let seed_store = store.clone();
    let outer_store = store.clone();
    let inner_template = store.clone();
    let sibling_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert_batch((0..40).map(|index| format!("r{index}")))?;
                Ok(())
            }}>"seed"</button>
            <button aria:label="arm" on:click={move || armed.set(true)}>"arm"</button>
            <For each={rows} store={outer_store} key={|row: &TodoRow| row.id} row-height={px(40.0)}>
                {move |group: RowView<TodoRow>| {
                    let inner_store = inner_template.clone();
                    view! {
                        <view>
                            <text>{once(format!("g{}", group.key().raw()))}</text>
                            <For each={rows} store={inner_store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                                {move |item: RowView<TodoRow>| {
                                    if armed.get() {
                                        return Err(MountError::Component("item boom"));
                                    }
                                    view! {
                                        <text>{once(format!("i{}", item.key().raw()))}</text>
                                    }
                                }}
                            </For>
                        </view>
                    }
                }}
            </For>
            <For each={rows} store={sibling_store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                {move |_item: RowView<TodoRow>| {
                    if armed.get() {
                        return Err(MountError::Component("c boom"));
                    }
                    view! { <text>"c"</text> }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_nested_applied_band_is_repaired_in_its_own_refresh_round() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <NestedFaultBands /> }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    app.click_label("seed").expect("seed the rows");
    let snapshot = app.presentation_of(window).expect("snapshot");
    // O band，随后每个已挂载外层行一个 B band，最后是兄弟 C band。
    let outer = snapshot.row_bands()[0].key();
    let nested = snapshot.row_bands()[1 + 5].key();
    let sibling = snapshot.row_bands().last().expect("the sibling band").key();
    // 内层 band 的 id 总是大于外层；确认选择的是一个嵌套行带。
    assert!(
        nested > outer,
        "the chosen band is nested in the outer rows"
    );
    app.click_label("arm").expect("arm the shared fault");
    let failure = app
        .set_row_windows(
            window,
            &[
                (outer, RowWindow::new(5, 10)),
                (nested, RowWindow::new(5, 10)),
                (sibling, RowWindow::new(35, 5)),
            ],
        )
        .expect_err("the sibling needs new rows from a failing factory");
    assert!(
        matches!(&failure, WindowError::Mount(MountError::FactoryFailed(_))),
        "unexpected failure: {failure:?}"
    );
    let requests = app.state.borrow().row_windows.clone();
    assert_eq!(
        requests.get(&nested).copied(),
        Some(RowWindow::new(5, 10)),
        "the nested band's request describes its committed window"
    );
    assert_eq!(
        requests.get(&outer).copied(),
        Some(RowWindow::new(5, 10)),
        "the outer band's request describes its committed window"
    );
    assert_eq!(
        requests.get(&sibling).copied(),
        None,
        "the failed sibling keeps its old window"
    );
    let snapshot = app.presentation_of(window).expect("snapshot");
    let nested_band = snapshot
        .row_bands()
        .iter()
        .find(|band| band.key() == nested)
        .expect("the nested band stays mounted");
    assert_eq!(nested_band.first_row(), 5);

    // 请求与已提交窗口一致后，普通刷新不会搬动任何行带。
    let report = app.refresh().expect("the ordinary refresh succeeds");
    assert!(
        report.is_ok(),
        "the ordinary refresh after the nested repair is clean: {:?}",
        report.errors()
    );
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(
        snapshot.row_bands()[0].first_row(),
        5,
        "the outer window stays where the failed batch left it"
    );
    assert_eq!(
        app.state.borrow().row_windows.get(&nested).copied(),
        Some(RowWindow::new(5, 10)),
        "the nested request is stable across an ordinary refresh"
    );
}

#[test]
fn a_batch_with_a_duplicate_band_is_rejected() {
    let (mut app, window, bands) = two_band_fixture();
    let failure = app
        .set_row_windows(
            window,
            &[
                (bands[0], RowWindow::new(4, 2)),
                (bands[0], RowWindow::new(8, 2)),
            ],
        )
        .expect_err("a duplicate band is ambiguous");
    assert!(
        matches!(failure, WindowError::DuplicateRowBand),
        "unexpected failure: {failure:?}"
    );
    assert!(
        app.state.borrow().row_windows.is_empty(),
        "a duplicate band installs no requests"
    );
}

#[test]
fn one_failed_band_rolls_back_every_band_in_the_batch() {
    let (mut app, window, bands) = two_band_fixture();
    app.click_label("arm").expect("arm the second factory");
    let failure = app
        .set_row_windows(
            window,
            &[
                (bands[0], RowWindow::new(40, 10)),
                (bands[1], RowWindow::new(35, 5)),
            ],
        )
        .expect_err("the second band's factory fails");
    assert!(
        matches!(
            &failure,
            WindowError::Mount(MountError::FactoryFailed(error))
                if **error == MountError::Component("b boom")
        ),
        "unexpected failure: {failure:?}"
    );
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(
        snapshot.row_bands()[0].first_row(),
        0,
        "the committed first band is rolled back with the failed batch"
    );
    assert_eq!(
        count_labels(&app, window, "a "),
        32,
        "the first band's old rows are restored"
    );
    assert_eq!(
        app.texts()
            .iter()
            .filter(|text| text.as_str() == "m")
            .count(),
        32,
        "the restored rows evaluate their value bindings"
    );
    assert_eq!(snapshot.row_bands()[1].first_row(), 0);
    assert!(
        app.state.borrow().row_windows.is_empty(),
        "the rollback leaves no requests behind"
    );
    assert!(
        app.state.borrow().row_window_batch.is_none(),
        "the failed batch leaves no marker behind"
    );

    app.click_label("disarm")
        .expect("disarm the second factory");
    let report = app
        .set_row_windows(
            window,
            &[
                (bands[0], RowWindow::new(40, 10)),
                (bands[1], RowWindow::new(35, 5)),
            ],
        )
        .expect("the retried batch applies");
    assert!(
        report.is_ok(),
        "the retried batch reports no tree failure: {:?}",
        report.errors()
    );
    assert!(report.changed());
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(snapshot.row_bands()[0].first_row(), 40);
    assert_eq!(snapshot.row_bands()[1].first_row(), 35);
    assert_eq!(
        count_labels(&app, window, "b "),
        5,
        "the retried batch mounts the second band's new rows"
    );
}

/// 一个外层窗口化行，每行里面再挂一个窗口化 `For`。
///
/// 共享 `TodoStore` 句柄让内外两层读同一份行集；行工厂只在内层挂文本，不会递归。
#[component]
fn NestedBandsHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    let outer_store = store.clone();
    let inner_template = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert_batch((0..26).map(|index| format!("r{index}")))?;
                Ok(())
            }}>"seed"</button>
            <For each={rows} store={outer_store} key={|row: &TodoRow| row.id} row-height={px(40.0)}>
                {move |group: RowView<TodoRow>| {
                    let inner_store = inner_template.clone();
                    view! {
                        <view>
                            <text>{once(format!("g{}", group.key().raw()))}</text>
                            <For each={rows} store={inner_store} key={|row: &TodoRow| row.id} row-height={px(20.0)}>
                                {move |item: RowView<TodoRow>| view! {
                                    <text>{once(format!("i{}", item.key().raw()))}</text>
                                }}
                            </For>
                        </view>
                    }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_batch_applies_nested_bands_without_rejecting_unmounted_inner_bands() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <NestedBandsHost /> }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    app.click_label("seed").expect("seed both levels");
    let snapshot = app.presentation_of(window).expect("snapshot");
    // 第一项是外层行带；其余按已挂载外层行的顺序排列内层行带。
    let total = snapshot.row_bands()[0].total_rows();
    assert_eq!(
        snapshot.row_bands().len(),
        1 + total,
        "one outer band and one inner band per mounted outer row"
    );
    let outer = snapshot.row_bands()[0].key();
    let leaving_inner = snapshot.row_bands()[1].key();
    let staying_inner = snapshot.row_bands()[3].key();

    let report = app
        .set_row_windows(
            window,
            &[
                (outer, RowWindow::new(2, 4)),
                // 外层窗口卸载第 0 行后，这个内层行带随行一起释放；它的
                // 请求可以留在同一批里，不能因此拒绝整批。
                (leaving_inner, RowWindow::new(0, 2)),
                (staying_inner, RowWindow::new(5, 2)),
            ],
        )
        .expect("nested bands apply atomically");
    assert!(
        report.is_ok(),
        "the nested batch reports no tree failure: {:?}",
        report.errors()
    );
    assert!(report.changed());
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(snapshot.row_bands()[0].first_row(), 2);
    assert_eq!(
        snapshot.row_bands().len(),
        1 + 4,
        "only the surviving outer rows keep their inner bands"
    );
    let inner = snapshot
        .row_bands()
        .iter()
        .find(|band| band.key() == staying_inner)
        .expect("the surviving inner band stays mounted");
    assert_eq!(inner.first_row(), 5);
}

#[test]
fn a_failed_batch_clears_focus_on_rows_it_remounted() {
    let (mut app, window, bands) = two_band_fixture();
    let snapshot = app.presentation_of(window).expect("snapshot");
    let label = snapshot
        .elements()
        .find_map(|element| {
            element
                .label()
                .filter(|label| label.starts_with("a "))
                .map(str::to_owned)
        })
        .expect("the first band has a focusable row");
    app.focus(&label).expect("focus a row");
    let focused = app
        .presentation_of(window)
        .expect("snapshot")
        .focus()
        .expect("the row holds focus");
    app.click_label("arm").expect("arm the second factory");
    app.set_row_windows(
        window,
        &[
            (bands[0], RowWindow::new(40, 10)),
            (bands[1], RowWindow::new(35, 5)),
        ],
    )
    .expect_err("the second band's factory fails");
    // 已提交的行带被回滚刷新重挂：旧行身份不存在，焦点按行窗口卸载
    // 策略清除，而不是结算到相邻行或复活一个 Stale 节点。
    assert_eq!(
        app.presentation_of(window).expect("snapshot").focus(),
        None,
        "a failed batch never leaves focus on a remounted row"
    );
    assert_eq!(app.node_status(focused), NodeStatus::Stale);
    assert!(app.focused().is_none());
    app.focus(&label)
        .expect("the restored row is focusable again");
}

#[test]
fn a_batch_clears_focus_that_leaves_its_window_instead_of_settling() {
    let (mut app, window, bands) = two_band_fixture();
    let snapshot = app.presentation_of(window).expect("snapshot");
    let focused_label = snapshot
        .elements()
        .find_map(|element| {
            element
                .label()
                .filter(|label| label.starts_with("a "))
                .map(str::to_owned)
        })
        .expect("the first band has a focusable row");
    app.focus(&focused_label).expect("focus a row");
    assert!(app.focused().is_some());
    let report = app
        .set_row_windows(
            window,
            &[
                (bands[0], RowWindow::new(40, 10)),
                (bands[1], RowWindow::new(20, 5)),
            ],
        )
        .expect("the batch applies");
    assert!(
        report.is_ok(),
        "the clean batch reports no tree failure: {:?}",
        report.errors()
    );
    let snapshot = app.presentation_of(window).expect("snapshot");
    assert_eq!(
        snapshot.focus(),
        None,
        "a focused row that leaves the window is cleared, not reassigned"
    );
    assert!(app.focused().is_none());
}

#[component]
fn PlainForHost() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    view! {
        <view>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |_row: RowView<TodoRow>| view! { <text>"row"</text> }}
            </For>
        </view>
    }
}

#[test]
fn a_band_without_a_row_height_is_not_a_window() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <PlainForHost /> }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    let band = {
        let state = app.state.borrow();
        *state
            .owner_bands
            .values()
            .flatten()
            .next()
            .expect("the plain for owns its band")
    };
    let failure = app
        .set_row_windows(window, &[(band, RowWindow::new(0, 4))])
        .expect_err("a non-windowed band is not addressable");
    assert!(
        matches!(failure, WindowError::Stale),
        "unexpected failure: {failure:?}"
    );
}

#[component]
fn EqualWriteHost(store: TodoStore) -> MountResult<MountPlan> {
    let rows = {
        let store = store.clone();
        memo(move || store.rows(TodoFilter::All))
    };
    let seed_store = store.clone();
    let equal_store = store.clone();
    let change_store = store.clone();
    let row_store = store.clone();
    view! {
        <view>
            <button aria:label="seed" on:click={move || -> Result<(), WriteError> {
                seed_store.insert("row")?;
                Ok(())
            }}>"seed"</button>
            <button aria:label="equal" on:click={move || -> Result<(), WriteError> {
                if let Some(row) = equal_store.ids().into_iter().next() {
                    let result = equal_store.row_store().transaction(|tx| {
                        tx.update(row, |item| item.title = String::from("row"))?;
                        tx.update(row, |item| item.completed = false)?;
                        tx.reorder(&[row])?;
                        Ok::<_, zenui_core::model::StoreError>(())
                    });
                    if let Err(
                        zenui_core::model::TransactionError::Aborted(err)
                        | zenui_core::model::TransactionError::Store(err),
                    ) = result
                    {
                        return Err(WriteError::from(err));
                    }
                }
                Ok(())
            }}>"equal"</button>
            <button aria:label="change" on:click={move || -> Result<(), WriteError> {
                if let Some(row) = change_store.ids().into_iter().next() {
                    change_store.set_title(row, "changed")?;
                }
                Ok(())
            }}>"change"</button>
            <For each={rows} store={store} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| view! {
                    <text>{row_store.title(row.id())}</text>
                }}
            </For>
        </view>
    }
}

#[test]
fn equal_store_writes_do_not_bump_field_or_row_dependencies() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let store = app.setup(TodoStore::new).expect("application setup");
    let window_store = store.clone();
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            let store = window_store.clone();
            view! { <EqualWriteHost store={store} /> }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    app.click_label("seed").expect("seed the row");
    let row = store.ids()[0];
    let runtime = app.state.borrow().id;
    let store_id = store.row_store().id();
    assert!(app.texts().iter().any(|text| text == "row"));

    let (view_key, store_key) = crate::context::install(&app.state, || {
        let view: crate::store::Field<String> =
            crate::store::RowStoreField::field(store.row_store(), row, TITLE_FIELD);
        (view.field_key(), store.title(row).field_key())
    });
    assert_eq!(
        view_key, store_key,
        "RowView::field and TodoStore::title share one generic field key"
    );

    let title = crate::node::FieldKey::new(runtime, store_id, Some(row), TITLE_FIELD);
    let completed = crate::node::FieldKey::new(runtime, store_id, Some(row), COMPLETED_FIELD);
    let title_ck = crate::reactive::compact_dep::CompactFieldKey::from_field_key(title);
    let completed_ck = crate::reactive::compact_dep::CompactFieldKey::from_field_key(completed);
    let filter_ids = [ALL_FILTER, ACTIVE_FILTER, COMPLETED_FILTER];
    let snapshot_versions = |state: &State| -> Vec<u64> {
        let mut v = vec![
            state.reactive.fields.version_of_key(title_ck),
            state.reactive.fields.version_of_key(completed_ck),
        ];
        for filter in filter_ids {
            v.push(state.reactive.filters.version_of(store_id, filter));
        }
        v
    };
    let before = snapshot_versions(&app.state.borrow());
    let revision = app.presentation_revision_of(window).expect("revision");
    let before_evals = app.binding_evaluations();

    app.click_label("equal").expect("equal writes are allowed");
    {
        let state = app.state.borrow();
        let after = snapshot_versions(&state);
        assert_eq!(after, before, "equal writes bump no field or filter epoch");
        assert_eq!(
            state.field_write_epoch(title),
            0,
            "plain text binding without an editor allocates no write-attempt history"
        );
        assert_eq!(
            state.field_write_epoch(completed),
            0,
            "unobserved field allocates no write-attempt history"
        );
    }
    assert_eq!(
        app.binding_evaluations(),
        before_evals,
        "equal writes evaluate zero bindings"
    );
    assert_eq!(
        app.presentation_revision_of(window).expect("revision"),
        revision,
        "equal writes change nothing visible"
    );

    app.click_label("change").expect("real title write");
    assert!(app.presentation_revision_of(window).expect("revision") > revision);
    assert!(app.binding_evaluations() > before_evals);
    assert!(app.texts().iter().any(|text| text == "changed"));
}

#[component]
fn WriteCountingHost(store: TodoStore) -> MountResult<MountPlan> {
    let insert_store = store.clone();
    let clear_store = store.clone();
    view! {
        <view>
            <button aria:label="two-inserts" on:click={move || -> Result<(), WriteError> {
                insert_store.insert_batch(["a".to_owned(), "b".to_owned()])?;
                Ok(())
            }}>"two"</button>
            <button aria:label="empty-clear" on:click={move || -> Result<(), WriteError> {
                clear_store.clear_completed()?;
                Ok(())
            }}>"clear"</button>
        </view>
    }
}

#[test]
fn a_batch_transaction_advances_data_revision_only_on_effective_writes() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let store = app.setup(TodoStore::new).expect("application setup");
    let window_store = store.clone();
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            let store = window_store.clone();
            view! { <WriteCountingHost store={store} /> }
        })
    })
    .expect("declare the window");
    app.show("main").expect("show the window");

    let before_rev = store.row_store().data_revision();
    app.click_label("two-inserts").expect("two inserts");
    assert_eq!(store.ids().len(), 2, "each insert commits one row");
    assert_eq!(
        store.row_store().data_revision(),
        before_rev + 1,
        "one batch transaction advances the store revision once"
    );

    let after_insert_rev = store.row_store().data_revision();
    app.click_label("empty-clear").expect("nothing to clear");
    assert_eq!(
        store.row_store().data_revision(),
        after_insert_rev,
        "an empty clear batch writes nothing"
    );
}

fn first_for(state: &State, nodes: &[MountedNode]) -> Option<u32> {
    for node in nodes {
        match node {
            MountedNode::Text(_) => {}
            MountedNode::Element(id) => {
                if let Some(found) = first_for(state, &state.elements[*id].children) {
                    return Some(found);
                }
            }
            MountedNode::Component(id) => {
                if let Some(found) = first_for(state, &state.components[*id].children) {
                    return Some(found);
                }
            }
            MountedNode::Show(payload) => {
                let show = state.nodes.show(*payload);
                if let Some(branch) = &show.active
                    && let Some(found) = first_for(state, &branch.children)
                {
                    return Some(found);
                }
            }
            MountedNode::For(payload) => return Some(*payload),
        }
    }
    None
}

#[test]
fn duplicate_attribute_and_style_declarations_keep_one_live_slot() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            Ok(MountPlan::new(vec![
                element(
                    "view",
                    vec![attr("type", "a"), attr("type", "b")],
                    vec![child("dup")],
                ),
                element("view", Vec::new(), Vec::new())
                    .with_css_style("color", once(Color::Literal([1, 2, 3, 255])))
                    .with_css_style("color", once(Color::Literal([9, 8, 7, 255]))),
            ]))
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    {
        let state = app.state.borrow();
        let tree = state
            .trees
            .get(&TreeSlot::Window("main"))
            .expect("the window tree");
        let MountedNode::Element(bound) = tree.nodes[0] else {
            panic!("the first node is the bound element");
        };
        assert_eq!(
            state.element_attrs(bound).len(),
            1,
            "duplicate attribute declarations collapse into one"
        );
        assert_eq!(
            state.element_attr_text(bound, "type"),
            Some("b"),
            "the last attribute declaration wins"
        );
        let MountedNode::Element(styled) = tree.nodes[1] else {
            panic!("the second node is the styled element");
        };
        let style_set = state.element_style_set(styled);
        assert_eq!(
            style_set.parts().inline().len(),
            1,
            "duplicate static style declarations collapse into one"
        );
        assert_eq!(
            live_binding_slots(&app),
            2,
            "one text attribute and one text child slot stay live"
        );
    }

    app.close_window(window).expect("close the window");
    assert!(
        app.state.borrow().nodes.binding_tables.is_empty(),
        "the retired tree returned every slot before its table was dropped"
    );
}

#[component]
fn PanicShow() -> MountResult<MountPlan> {
    let then = ChildrenFactory::from(|| -> MountResult<MountPlan> { panic!("show factory boom") });
    Ok(MountPlan::new(vec![zenui_view::show(
        once(true),
        then,
        None,
    )]))
}

#[component]
fn PanicFor() -> MountResult<MountPlan> {
    let store = TodoStore::new();
    let failing: Memo<RowSet> = memo(|| panic!("for memo boom"));
    view! {
        <For each={failing} store={store} key={|row: &TodoRow| row.id}>
            {move |_row: RowView<TodoRow>| view! { <text>"row"</text> }}
        </For>
    }
}

#[test]
fn a_show_factory_panic_at_mount_is_a_contained_mount_error() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let error = app
        .mount(|| view! { <PanicShow /> })
        .expect_err("the factory panic fails the mount");
    assert!(matches!(error, MountError::Panic(_)));
    let state = app.state.borrow();
    assert!(
        state.nodes.binding_tables.is_empty(),
        "the failed mount drops its binding table"
    );
    assert_eq!(state.nodes.live(), 0, "no node stays live");
    assert_eq!(
        state.nodes.aux.binding_lists.live(),
        0,
        "no binding list stays live"
    );
}

#[test]
fn a_for_source_panic_at_mount_is_a_typed_fault() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <PanicFor /> })
        .expect("the source fault does not fail the mount");
    let report = app.refresh().expect("refresh reports the source fault");
    assert!(
        report.is_ok(),
        "a typed binding fault is not a failed tree: {:?}",
        report.errors()
    );
    assert!(
        report.faults().contains(&ReadFault::ComputedPanicked),
        "the For source fault is typed: {:?}",
        report.faults()
    );
    assert_eq!(
        app.for_items().len(),
        0,
        "a faulting source mounts an empty committed row set"
    );
    assert!(
        !app.state.borrow().nodes.binding_tables.is_empty(),
        "the mounted tree keeps its binding table"
    );
}

#[test]
fn a_root_mount_fault_releases_root_text_slots() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let error = app
        .mount(|| {
            let value = signal(0u32);
            let _derived: Memo<u32> = memo(move || value.get() + 1);
            value.set(1);
            Ok(MountPlan::new(vec![child("root text")]))
        })
        .expect_err("an idle-phase write is a context fault");
    assert!(matches!(error, MountError::Context { .. }));
    {
        let state = app.state.borrow();
        assert!(
            state.nodes.binding_tables.is_empty(),
            "the faulted root mount drops its binding table"
        );
        assert_eq!(state.nodes.live(), 0, "the root text node is released");
    }
    assert_eq!(
        app.live_signals(),
        0,
        "the failed mount releases owner-0 signals"
    );
    assert_eq!(
        app.live_memos(),
        0,
        "the failed mount releases owner-0 memos"
    );
}

#[component]
fn BrokenSibling() -> MountResult<MountPlan> {
    Err(MountError::Component("broken sibling"))
}

#[component]
fn PatchLeakHost() -> MountResult<MountPlan> {
    let open = signal(true);
    view! {
        <view>
            <Show when={open}><text>"branch"</text></Show>
            <BrokenSibling />
        </view>
    }
}

#[test]
fn a_failed_mount_rolls_back_the_patches_of_its_mounted_siblings() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let error = app
        .mount(|| view! { <PatchLeakHost /> })
        .expect_err("the sibling fails the mount");
    assert!(matches!(error, MountError::Component("broken sibling")));
    let mut state = app.state.borrow_mut();
    assert!(
        state.binding_patches.take().is_empty(),
        "no patch survives for a released mount"
    );
    assert!(
        state.nodes.binding_tables.is_empty(),
        "the failed mount drops its binding table"
    );
}

#[test]
fn a_failed_window_mount_rolls_back_its_patches() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <PatchLeakHost /> }
        })
    })
    .expect("declare the window");
    let error = app
        .show("main")
        .expect_err("the sibling fails the window mount");
    assert!(matches!(
        error,
        WindowError::Mount(MountError::Component("broken sibling"))
    ));
    let mut state = app.state.borrow_mut();
    assert!(
        state.binding_patches.take().is_empty(),
        "no patch survives for a released window mount"
    );
    assert!(
        state.nodes.binding_tables.is_empty(),
        "the failed window mount drops its binding table"
    );
}

#[component]
fn StyledFaultHost() -> MountResult<MountPlan> {
    let width = signal(px(10.0));
    view! { <button aria:label="styled" style:width={width}>"styled"</button> }
}

fn styled_width_px(app: &Runtime) -> Option<f32> {
    use zenui_style::cascade::{
        Environment, Facts, Inherited, LengthPercentage, NodeFacts, Resolve, ResolveInput,
        SizeValue, ThemeGeneration,
    };
    let snapshot = app.presentation().expect("snapshot");
    let element = snapshot.find_label("styled").expect("the styled element");
    if element.inline_decls().is_empty() {
        return None;
    }
    let facts = Facts::standalone(NodeFacts::new(element.tag()));
    let env = Environment::new();
    let inherited = Inherited::root(&env);
    let style = Resolve::run_with_extra_inline(
        ResolveInput::new(
            element.style_set(),
            &facts,
            &inherited,
            &env,
            ThemeGeneration::INITIAL,
        ),
        element.inline_decls(),
    )
    .expect("resolve styled element")
    .style;
    match style.layout.width {
        SizeValue::Length(LengthPercentage::Px(px)) => Some(px.to_f32_px()),
        _ => None,
    }
}

/// 找到带 `aria:label` 的元素并释放它 `style:width` 的来源。
fn dispose_width_source(app: &Runtime, clear_current: bool) {
    let mut state = app.state.borrow_mut();
    let element = (0..state.elements.len())
        .find(|element| state.element_label_text(*element) == Some("styled"))
        .expect("the styled element");
    let tree = state
        .element_tree(element)
        .expect("the element belongs to a tree");
    let binding = state
        .element_dynamic_css_styles(element)
        .iter()
        .find(|style| style.property == "width")
        .and_then(|style| style.binding)
        .expect("the width declaration");
    let slot = state
        .nodes
        .binding_table_mut(tree)
        .slot_mut::<Length>(binding)
        .expect("the width slot");
    let ReadSlot::Signal(source) = slot.source else {
        panic!("the width is bound to a signal");
    };
    if clear_current {
        slot.current = None;
        slot.fault = None;
    }
    state
        .reactive
        .signals_hot
        .get_mut(source.id as usize)
        .expect("the width signal")
        .set_disposed(true);
    // 复刻生产释放路径：卸载消费者边并让绑定重新求值。
    state.detach_source_consumers(crate::reactive::compact_dep::CompactDep::signal(source.id));
}

#[test]
fn a_style_slot_keeps_its_last_committed_value_after_a_source_fault() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <StyledFaultHost /> }).expect("mount");
    assert_eq!(
        styled_width_px(&app),
        Some(10.0),
        "the mounted style is committed"
    );

    dispose_width_source(&app, false);
    let report = app.refresh().expect("refresh reports the fault");
    assert!(
        report.is_ok(),
        "a typed binding fault is not a failed tree: {:?}",
        report.errors()
    );
    assert!(
        report
            .faults()
            .iter()
            .any(|fault| matches!(fault, ReadFault::Disposed)),
        "the disposed style source is a typed fault: {:?}",
        report.faults()
    );
    assert_eq!(
        styled_width_px(&app),
        Some(10.0),
        "a later failure keeps the last committed style"
    );
}

#[test]
fn a_first_style_failure_uses_the_intrinsic_default() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <StyledFaultHost /> }).expect("mount");
    dispose_width_source(&app, true);

    let report = app.refresh().expect("refresh reports the fault");
    assert!(
        report.is_ok(),
        "a typed binding fault is not a failed tree: {:?}",
        report.errors()
    );
    assert!(
        report
            .faults()
            .iter()
            .any(|fault| matches!(fault, ReadFault::Disposed)),
        "the disposed style source is a typed fault: {:?}",
        report.faults()
    );
    assert_eq!(
        styled_width_px(&app),
        None,
        "a first failure falls back to the intrinsic default instead of a value"
    );
}

#[test]
fn a_first_failed_for_evaluation_mounts_an_empty_row_set() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ForHost /> }).expect("mount");
    assert!(app.for_items().is_empty());

    {
        let mut state = app.state.borrow_mut();
        let tree_key = state.arena_trees[&TreeSlot::Root];
        let payload = {
            let tree = state.trees.get(&TreeSlot::Root).expect("root tree");
            first_for(&state, &tree.nodes).expect("the For node")
        };
        let MountedForRows::Read(binding) = state.nodes.for_node(payload).rows else {
            panic!("the For is bound to a memo");
        };
        let slot = state
            .nodes
            .binding_table_mut(tree_key)
            .slot_mut::<RowSet>(binding)
            .expect("the For binding slot");
        let ReadSlot::Memo(source) = slot.source else {
            panic!("For is bound to a memo");
        };
        // 注入“首次求值前源已释放”：没有最后值，也没有可重算的 compute。
        slot.current = None;
        slot.fault = None;
        let idx = source.id as usize;
        state.reactive.memos_hot[idx].set_disposed(true);
        state.reactive.memos_hot[idx].set_state(crate::reactive::graph::MemoState::Dirty);
        state.reactive.memos_hot[idx].set_outcome(crate::reactive::graph::MemoOutcome::Uninit);
        state.reactive.memos_compute[idx] = None;
        state.reactive.memos_value[idx].last_good = crate::reactive::value_slot::ValueSlot::Empty;
        state.detach_source_consumers(crate::reactive::compact_dep::CompactDep::memo(source.id));
    }

    let report = app.refresh().expect("refresh");
    assert!(
        report.is_ok(),
        "a typed binding fault is not a failed tree: {:?}",
        report.errors()
    );
    assert!(
        app.for_items().is_empty(),
        "a source that never produced rows mounts an empty row set"
    );
    assert!(
        report
            .faults()
            .iter()
            .any(|fault| matches!(fault, ReadFault::Disposed)),
        "the disposed For source is a typed fault: {:?}",
        report.faults()
    );
}

#[test]
fn a_disposed_for_source_keeps_the_committed_rows() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ForHost /> }).expect("mount");
    app.click_label("Seed").expect("seed the rows");
    assert_eq!(app.for_items().len(), 2);

    {
        let mut state = app.state.borrow_mut();
        let tree_key = state.arena_trees[&TreeSlot::Root];
        let payload = {
            let tree = state.trees.get(&TreeSlot::Root).expect("root tree");
            first_for(&state, &tree.nodes).expect("the For node")
        };
        let MountedForRows::Read(binding) = state.nodes.for_node(payload).rows else {
            panic!("the For is bound to a memo");
        };
        let slot = state
            .nodes
            .binding_table_mut(tree_key)
            .slot_mut::<RowSet>(binding)
            .expect("the For binding slot");
        let ReadSlot::Memo(source) = slot.source else {
            panic!("For is bound to a memo");
        };
        // 槽位没有最后值，但已提交投影仍在：失败帧必须保留它。
        slot.current = None;
        slot.fault = None;
        state.reactive.memos_hot[source.id as usize].set_disposed(true);
        state.detach_source_consumers(crate::reactive::compact_dep::CompactDep::memo(source.id));
    }

    let report = app
        .refresh()
        .expect("a fault keeps the committed rows and reports the fault");
    assert!(
        report.is_ok(),
        "a typed binding fault is not a failed tree: {:?}",
        report.errors()
    );
    assert!(
        report
            .faults()
            .iter()
            .any(|fault| matches!(fault, ReadFault::Disposed)),
        "the disposed source is still reported: {:?}",
        report.faults()
    );
    assert_eq!(
        app.for_items().len(),
        2,
        "a source fault keeps the last committed rows"
    );
}

#[test]
fn a_faulting_for_source_keeps_the_committed_projection() {
    let store = TodoStore::new();
    let mount_store = store.clone();
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(move || {
        let store = mount_store.clone();
        view! { <FaultFallbackHost store={store} /> }
    })
    .expect("mount");
    app.click_label("seed").expect("seed a");
    let report = app
        .click_label("duplicate")
        .expect("the duplicate key failure is contained");
    assert_eq!(
        report.errors(),
        [TurnError::Reactive(ReactiveError::DuplicateKey)]
    );
    assert_eq!(
        app.for_items().len(),
        1,
        "the rejected frame kept the old mapping"
    );

    {
        let mut state = app.state.borrow_mut();
        let tree_key = state.arena_trees[&TreeSlot::Root];
        let payload = {
            let tree = state.trees.get(&TreeSlot::Root).expect("root tree");
            first_for(&state, &tree.nodes).expect("the For node")
        };
        let MountedForRows::Read(binding) = state.nodes.for_node(payload).rows else {
            panic!("the For is bound to a memo");
        };
        let memo_id = {
            let slot = state
                .nodes
                .binding_table_mut(tree_key)
                .slot_mut::<RowSet>(binding)
                .expect("the For binding slot");
            let ReadSlot::Memo(source) = slot.source else {
                panic!("For is bound to a memo");
            };
            source.id as usize
        };
        // 修复 b 的键，并在同一帧让源失效：失败帧不能把拟议行集变成已提交顺序。
        let b = store.ids()[1];
        store
            .row_store()
            .update(b, |row| row.title = String::from("bb"))
            .expect("heal b");
        state.reactive.memos_hot[memo_id].set_disposed(true);
        state.detach_source_consumers(crate::reactive::compact_dep::CompactDep::memo(
            memo_id as u32,
        ));
    }

    let report = app.refresh().expect("a fault keeps the committed rows");
    assert!(
        report.is_ok(),
        "a typed binding fault is not a failed tree: {:?}",
        report.errors()
    );
    assert!(
        report
            .faults()
            .iter()
            .any(|fault| matches!(fault, ReadFault::Disposed)),
        "the disposed source is still reported: {:?}",
        report.faults()
    );
    assert_eq!(
        app.for_items().len(),
        1,
        "the never-committed b row must not mount"
    );
    let rows: Vec<String> = app
        .texts()
        .into_iter()
        .filter(|text| text.starts_with("row "))
        .collect();
    assert_eq!(rows, vec!["row a"]);
}
