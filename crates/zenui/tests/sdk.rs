#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::shadcn::Label;
use zenui::ui::Button;

#[component]
fn Counter() -> MountResult<MountPlan> {
    let count = signal(0);
    let label = memo(move || format!("count={}", count.get()));

    view! {
        <view>
            <text>{label}</text>
            <button on:click={move || count.set(count.get() + 1)}>"Add"</button>
        </view>
    }
}

#[test]
fn a_component_mounts_once_and_updates_its_binding() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <Counter /> }).expect("mount");

    assert_eq!(app.texts(), vec!["count=0", "Add"]);
    assert_eq!(app.setup_count("Counter"), 1);

    app.click_text("Add").expect("click");
    assert_eq!(app.texts(), vec!["count=1", "Add"]);
    assert_eq!(
        app.setup_count("Counter"),
        1,
        "a field update does not rerun component setup"
    );
}

#[derive(Clone)]
struct Item {
    id: u64,
}

impl Row for Item {
    type Key = u64;

    fn key(&self) -> u64 {
        self.id
    }
}

const ALL_ITEMS: zenui::model::FilterId = zenui::model::FilterId::new(0);

struct AllItems;

impl zenui::model::FilterSpec<Item> for AllItems {
    fn id(&self) -> zenui::model::FilterId {
        ALL_ITEMS
    }

    fn watched_fields(&self) -> &'static [zenui::model::FieldId] {
        &[]
    }

    fn matches(&self, _row: &Item) -> bool {
        true
    }
}

#[component]
fn RowCount() -> MountResult<MountPlan> {
    let schema = zenui::model::SchemaBuilder::new()
        .filter(AllItems)
        .build()
        .expect("schema");
    let store = RowStore::new(schema);
    let next_id = std::rc::Rc::new(std::cell::Cell::new(1u64));
    let store_read = store.clone();
    let count = memo(move || store_read.watch_rows(ALL_ITEMS).expect("all").len());
    let label = memo(move || format!("n={}", count.get()));

    view! {
        <view>
            <text>{label}</text>
            <button on:click={move || {
                let id = next_id.get();
                next_id.set(id + 1);
                let _ = store.insert(Item { id });
            }}>"Insert"</button>
        </view>
    }
}

#[test]
fn the_ui_layer_is_reachable_through_the_facade() {
    // 行为层的规范入口是 `zenui::ui::behavior`；路径本身由这一导入固定，
    // kernel 与 locale 的导出项再经子模块进入。
    use zenui::ui::behavior as _;

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        view! {
            <view>
                <Label>"Hello from shadcn"</Label>
                <Button>"Hello from ui"</Button>
            </view>
        }
    })
    .expect("mount");
    assert_eq!(app.texts(), vec!["Hello from shadcn", "Hello from ui"]);
}

#[test]
fn a_rows_memo_sees_a_committed_insert() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <RowCount /> }).expect("mount");
    assert_eq!(app.texts(), vec!["n=0", "Insert"]);
    app.click_text("Insert").expect("insert");
    println!("after insert: {:?}", app.texts());
    assert_eq!(app.texts(), vec!["n=1", "Insert"]);
}

#[test]
fn icon_file_macro_compiles_svg_fixture_through_facade() {
    const FIXTURE_ICON: IconGlyph = icon_file!(
        name = "sample-fixture";
        rtl_mirror = true;
        "tests/fixtures/sample_icon.svg"
    );
    assert_eq!(FIXTURE_ICON.name(), Some("sample-fixture"));
    assert!(FIXTURE_ICON.is_rtl_mirror());
    assert!(
        FIXTURE_ICON
            .flags()
            .contains(zenui::asset::IconFlags::HAS_FILL)
    );
    assert!(
        FIXTURE_ICON
            .flags()
            .contains(zenui::asset::IconFlags::HAS_STROKE)
    );
    assert!(
        FIXTURE_ICON
            .flags()
            .contains(zenui::asset::IconFlags::DUOTONE)
    );
    assert!(
        FIXTURE_ICON
            .flags()
            .contains(zenui::asset::IconFlags::MULTI_OP)
    );
    assert!(!FIXTURE_ICON.bytecode().is_empty());

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| {
        view! {
            <icon glyph={FIXTURE_ICON} label="Sample fixture" />
        }
    })
    .expect("mount icon_file! glyph");
    let snap = app.presentation().expect("snapshot");
    let el = snap.find_label("Sample fixture").expect("icon node");
    assert_eq!(
        el.attr("glyph").and_then(|v| v.as_icon()),
        Some(FIXTURE_ICON)
    );
}
