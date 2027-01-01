//! 公共 facade 的验收场景子集：只经由 `zenui::prelude::*` 观察行为。
//!
//! 用例来自 `crates/runtime/tests/turns/acceptance.rs` 的代表性场景。它们固定 factory 时机、
//! 非法上下文的拒绝、结构失败的回滚、跨 runtime 句柄与失效字段的 typed
//! 错误；需要私有状态或内部计数的用例仍留在拥有行为的 crate。

#![allow(dead_code, unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use zenui::model::{FieldDef, FieldId, FilterId, FilterSpec, SchemaBuilder, StoreError};
use zenui::prelude::*;

#[derive(Clone, Debug)]
struct Item {
    id: u64,
    title: String,
}

impl Row for Item {
    type Key = u64;

    fn key(&self) -> u64 {
        self.id
    }
}

const ITEM_TITLE: FieldId = FieldId::new(0);
const ALL_ITEMS: FilterId = FilterId::new(0);

struct AllItems;
impl FilterSpec<Item> for AllItems {
    fn id(&self) -> FilterId {
        ALL_ITEMS
    }
    fn watched_fields(&self) -> &'static [FieldId] {
        &[]
    }
    fn matches(&self, _row: &Item) -> bool {
        true
    }
}

fn new_item_store() -> RowStore<Item> {
    RowStore::new(
        SchemaBuilder::new()
            .field(FieldDef::comparing(ITEM_TITLE, |row: &Item| &row.title))
            .filter(AllItems)
            .build()
            .expect("item schema"),
    )
}

fn mount(root: impl FnOnce() -> MountResult<MountPlan> + 'static) -> Runtime {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(root).expect("mount");
    app
}

#[test]
fn show_and_children_factories_stay_deferred_and_repeatable() {
    #[component]
    fn Marked() -> MountResult<MountPlan> {
        view! { <text>"open"</text> }
    }

    #[component]
    fn Host(builds: Rc<Cell<u32>>) -> MountResult<MountPlan> {
        let expanded = signal(false);
        let fallback_builds = builds.clone();

        view! {
            <view>
                <Show
                    when={memo(move || expanded.get())}
                    fallback={move || {
                        fallback_builds.set(fallback_builds.get() + 1);
                        view! { <text>"closed"</text> }
                    }}
                >
                    <Marked />
                </Show>
                <button on:click={move || expanded.set(!expanded.get())}>"Toggle"</button>
            </view>
        }
    }

    let builds = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    assert_eq!(builds.get(), 0, "factories are not evaluated before mount");
    app.mount({
        let builds = builds.clone();
        move || view! { <Host builds={builds} /> }
    })
    .expect("mount");
    assert_eq!(
        builds.get(),
        1,
        "the fallback factory builds on first mount"
    );
    assert!(app.texts().iter().any(|text| text == "closed"));

    app.click_text("Toggle").expect("expand");
    assert!(app.texts().iter().any(|text| text == "open"));
    assert_eq!(app.setup_count("Marked"), 1, "the then branch mounts once");

    let unmounts = app.unmounts();
    app.click_text("Toggle").expect("collapse");
    assert!(app.texts().iter().any(|text| text == "closed"));
    assert_eq!(builds.get(), 2, "the fallback factory re-enters");
    assert!(app.unmounts() > unmounts, "the then branch is unmounted");

    app.click_text("Toggle").expect("expand again");
    assert_eq!(
        app.setup_count("Marked"),
        2,
        "re-entering Show mounts a fresh component"
    );
}

#[test]
fn illegal_context_writes_fail_before_state_changes_and_recover() {
    #[component]
    fn Probe() -> MountResult<MountPlan> {
        let store = new_item_store();
        let value = signal(0);
        let shown = memo(move || format!("v={}", value.get()));
        let store_count = store.clone();
        let row_count = memo(move || store_count.watch_rows(ALL_ITEMS).expect("all").len());
        let rows = memo(move || format!("n={}", row_count.get()));
        let bad_signal = memo(move || {
            value.set(99);
            0
        });
        let bad_model = memo(move || {
            let _ = store.insert(Item {
                id: 1,
                title: String::from("ghost"),
            });
            0
        });

        view! {
            <view>
                <text>{shown}</text>
                <text>{rows}</text>
                <button on:click={move || {
                    let _ = bad_signal.get();
                }}>"BadSignal"</button>
                <button on:click={move || {
                    let _ = bad_model.get();
                }}>"BadModel"</button>
                <button on:click={move || value.set(value.get() + 1)}>"Good"</button>
            </view>
        }
    }

    let mut app = mount(|| view! { <Probe /> });
    assert!(app.texts().iter().any(|text| text == "v=0"));
    assert!(app.texts().iter().any(|text| text == "n=0"));

    let report = app
        .click_text("BadSignal")
        .expect("the rejected memo write is contained in the turn report");
    assert!(matches!(
        report.errors(),
        [TurnError::Reactive(ReactiveError::Context {
            operation: "Signal::set",
            ..
        })]
    ));
    assert!(
        app.texts().iter().any(|text| text == "v=0"),
        "the rejected write did not change the signal"
    );

    app.click_text("Good").expect("a legal event still runs");
    assert!(app.texts().iter().any(|text| text == "v=1"));

    let report = app
        .click_text("BadModel")
        .expect("the rejected model write is contained in the turn report");
    assert!(matches!(
        report.errors(),
        [TurnError::Reactive(ReactiveError::Write(
            WriteError::Context {
                operation: "RowStore::insert",
                ..
            }
        ))]
    ));
    assert!(
        app.texts().iter().any(|text| text == "n=0"),
        "no model row is published from a memo"
    );

    app.click_text("Good").expect("later legal recovery");
    assert!(app.texts().iter().any(|text| text == "v=2"));
}

#[test]
fn duplicate_for_keys_fail_before_publication() {
    #[component]
    fn BadList() -> MountResult<MountPlan> {
        let store = new_item_store();
        let store_rows = store.clone();
        let rows = memo(move || store_rows.watch_rows(ALL_ITEMS).expect("all"));
        let store_seed = store.clone();
        let first = Cell::new(None);

        view! {
            <view>
                <button on:click={move || {
                    let _ = store_seed.insert(Item { id: 1, title: String::from("A") });
                    let _ = store_seed.insert(Item { id: 2, title: String::from("B") });
                }}>"Seed"</button>
                <For
                    each={rows}
                    store={store}
                    key={move |row: &Item| {
                        if first.get().is_none() {
                            first.set(Some(row.id));
                        }
                        first.get().expect("a first key")
                    }}
                >
                    {move |row: RowView<Item>| view! {
                        <text>{once(row.key().to_string())}</text>
                    }}
                </For>
            </view>
        }
    }

    let mut app = mount(|| view! { <BadList /> });
    let before = app.texts();

    let report = app
        .click_text("Seed")
        .expect("duplicate keys are contained in the turn report");
    assert_eq!(
        report.errors(),
        [TurnError::Reactive(ReactiveError::DuplicateKey)]
    );
    assert_eq!(app.texts(), before, "the committed interface is untouched");
    assert!(app.for_items().is_empty(), "no duplicate row was mounted");
}

#[test]
fn typed_key_events_reach_the_target_handler() {
    #[component]
    fn Editor() -> MountResult<MountPlan> {
        let text = signal(String::from("draft"));

        view! {
            <view>
                <text>{text}</text>
                <text-input
                    value={text}
                    aria:label="Editor"
                    on:keydown={move |event: &mut KeyEvent| {
                        if event.key() == Key::Escape {
                            text.set(String::new());
                        }
                    }}
                />
            </view>
        }
    }

    let mut app = mount(|| view! { <Editor /> });
    app.keydown("Editor", Key::Escape).expect("keydown");
    assert_eq!(app.texts(), vec![String::new()]);
}

#[test]
fn a_handle_cannot_cross_runtimes() {
    #[component]
    fn Leak(slot: Rc<RefCell<Option<Signal<i32>>>>) -> MountResult<MountPlan> {
        *slot.borrow_mut() = Some(signal(1));
        view! { <text>"leak"</text> }
    }

    let slot = Rc::new(RefCell::new(None));
    let mut first = Runtime::with_clock(FakeClock::new());
    first
        .mount({
            let slot = slot.clone();
            move || view! { <Leak slot={slot} /> }
        })
        .expect("first runtime");
    let leaked = slot.borrow().expect("a signal handle");

    let mut second = Runtime::with_clock(FakeClock::new());
    second
        .mount(move || {
            view! {
                <view>
                    <button on:click={move || {
                        let _ = leaked.get();
                    }}>"Touch"</button>
                </view>
            }
        })
        .expect("second runtime");
    let report = second
        .click_text("Touch")
        .expect("the click turn contains the foreign read");
    assert!(matches!(
        report.errors(),
        [TurnError::HandlerPanicked(panic)] if panic.message().contains("another ZenUI Runtime")
    ));
}

#[test]
fn a_field_handle_cannot_read_across_runtimes() {
    #[component]
    fn LeakField(
        store: RowStore<Item>,
        row_id: RowId,
        slot: Rc<RefCell<Option<Field<String>>>>,
    ) -> MountResult<MountPlan> {
        *slot.borrow_mut() = Some(store.field::<String>(row_id, ITEM_TITLE));
        view! { <text>"leak"</text> }
    }

    let store = new_item_store();
    let (row_id, _) = store
        .insert(Item {
            id: 1,
            title: String::from("x"),
        })
        .expect("seed");
    let slot = Rc::new(RefCell::new(None));
    let mut first = Runtime::with_clock(FakeClock::new());
    first
        .mount({
            let slot = slot.clone();
            let store = store.clone();
            move || view! { <LeakField store={store} row_id={row_id} slot={slot} /> }
        })
        .expect("first runtime");
    let leaked = slot.borrow().expect("a field handle");

    let mut second = Runtime::with_clock(FakeClock::new());
    second
        .mount(move || {
            view! {
                <view>
                    <button on:click={move || {
                        let _ = leaked.get();
                    }}>"Touch"</button>
                </view>
            }
        })
        .expect("second runtime");
    let report = second
        .click_text("Touch")
        .expect("the click turn contains the foreign field read");
    assert!(matches!(
        report.errors(),
        [TurnError::HandlerPanicked(panic)] if panic.message().contains("another ZenUI Runtime")
    ));
}

#[test]
fn stale_field_and_write_errors_are_reported() {
    #[component]
    fn StaleProbe() -> MountResult<MountPlan> {
        let store = new_item_store();
        let last = Rc::new(Cell::new(None::<RowId>));
        let shown = signal(String::from("none"));
        let item_last = last.clone();
        let delete_last = last.clone();
        let probe_last = last.clone();
        let again_last = last.clone();
        let store_rows = store.clone();
        let rows = memo(move || store_rows.watch_rows(ALL_ITEMS).expect("all"));
        let store_seed = store.clone();
        let store_del = store.clone();
        let store_probe = store.clone();
        let store_again = store.clone();

        view! {
            <view>
                <button on:click={move || {
                    let _ = store_seed.insert(Item { id: 1, title: String::from("A") });
                }}>"Seed"</button>
                <button on:click={move || {
                    if let Some(id) = delete_last.get() {
                        let _ = store_del.remove(id);
                    }
                }}>"Delete"</button>
                <button on:click={move || {
                    if let Some(id) = probe_last.get() {
                        shown.set(format!("{:?}", store_probe.field::<String>(id, ITEM_TITLE).get()));
                    }
                }}>"Probe"</button>
                <button on:click={move || -> Result<(), StoreError> {
                    if let Some(id) = again_last.get() {
                        store_again.remove(id)?;
                    }
                    Ok(())
                }}>"DeleteAgain"</button>
                <text>{shown}</text>
                <For each={rows} store={store} key={|row: &Item| row.id}>
                    {move |row: RowView<Item>| {
                        item_last.set(Some(row.id()));
                        view! { <text>{once(row.key().to_string())}</text> }
                    }}
                </For>
            </view>
        }
    }

    let mut app = mount(|| view! { <StaleProbe /> });
    app.click_text("Seed").expect("seed");
    app.click_text("Delete").expect("delete");
    app.click_text("Probe").expect("probe");
    assert!(
        app.texts().iter().any(|text| text.contains("MissingRow")),
        "a removed field reads as MissingRow: {:?}",
        app.texts()
    );

    let report = app
        .click_text("DeleteAgain")
        .expect("a stale write is contained in the turn report");
    assert!(
        matches!(report.errors(), [TurnError::HandlerFailed(err)] if err.message().contains("not live")),
        "expected HandlerFailed(not live), got {:?}",
        report.errors()
    );
}

#[test]
fn a_failing_root_plan_releases_its_setup_resources() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let failure = app
        .mount(|| {
            let _root_signal = signal(1);
            Err(MountError::Component("root"))
        })
        .expect_err("the root plan fails");
    assert_eq!(failure, MountError::Component("root"));
    assert_eq!(app.live_signals(), 0, "root setup resources are released");

    #[component]
    fn Good() -> MountResult<MountPlan> {
        view! { <text>"ok"</text> }
    }

    app.mount(|| view! { <Good /> })
        .expect("the same Runtime retries");
    assert_eq!(app.texts(), vec!["ok"]);
}
