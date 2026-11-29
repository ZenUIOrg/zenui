#![allow(dead_code, unused_braces)]

//! #398 回归：通用行 `Field` 在已挂载绑定上是活读源。
//!
//! 覆盖：`store.update` 到达已挂载的文本输入且不重挂载；`on:input` 的等值
//! 写入结算编辑器；删除行后已挂载绑定报 `FieldMissing` 并保留最后已提交值；
//! 同键重建只得到新 `RowId`，旧句柄与未注册字段的身份规则不变；普通文本
//! 绑定与文本输入 `value` 槽观察同一字段写入。

use std::cell::Cell;
use std::rc::Rc;

use zenui::model::{FieldDef, FieldId, FilterId, FilterSpec, SchemaBuilder};
use zenui::prelude::*;

#[derive(Clone, Debug, PartialEq)]
struct Note {
    key: u32,
    text: String,
    pinned: bool,
}

impl Row for Note {
    type Key = u32;

    fn key(&self) -> u32 {
        self.key
    }
}

const TEXT: FieldId = FieldId::new(0);
const PINNED: FieldId = FieldId::new(1);
const UNKNOWN: FieldId = FieldId::new(9);
const ALL: FilterId = FilterId::new(0);

struct AllNotes;

impl FilterSpec<Note> for AllNotes {
    fn id(&self) -> FilterId {
        ALL
    }

    fn watched_fields(&self) -> &'static [FieldId] {
        &[]
    }

    fn matches(&self, _row: &Note) -> bool {
        true
    }
}

fn note_store() -> RowStore<Note> {
    let schema = SchemaBuilder::new()
        .field(FieldDef::comparing(TEXT, |row: &Note| &row.text))
        .field(FieldDef::comparing(PINNED, |row: &Note| &row.pinned))
        .filter(AllNotes)
        .build()
        .expect("note schema");
    RowStore::new(schema)
}

fn note(key: u32, text: &str) -> Note {
    Note {
        key,
        text: text.to_owned(),
        pinned: false,
    }
}

fn insert(store: &RowStore<Note>, row: Note) -> RowId {
    store.insert(row).expect("insert note").0
}

fn text_of(app: &Runtime, label: &str) -> String {
    app.presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("label {label}"))
        .text()
}

fn editor_text(app: &Runtime, label: &str) -> Option<String> {
    app.presentation()
        .expect("snapshot")
        .find_label(label)
        .expect("editor")
        .text_value()
        .map(str::to_owned)
}

fn editor_node(app: &Runtime, label: &str) -> NodeId {
    app.presentation()
        .expect("snapshot")
        .find_label(label)
        .expect("editor")
        .id()
}

fn field_faults(report: &RefreshReport) -> Vec<FieldError> {
    report
        .faults()
        .iter()
        .filter_map(|fault| match fault {
            ReadFault::FieldMissing(error) => Some(*error),
            _ => None,
        })
        .collect()
}

/// 行工厂把 TEXT 同时交给文本子节点与文本输入 `value`；`on:input` 总是把
/// 工厂看到的旧值写回模型，因此一次编辑只能由等值写入结算。
#[component]
fn EditableNotes(store: RowStore<Note>, mounts: Rc<Cell<u32>>) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    view! {
        <view>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| {
                    mounts.set(mounts.get() + 1);
                    let key = row.key();
                    let text = row.field::<String>(TEXT);
                    let committed = row.get().text.clone();
                    let write_back = store.clone();
                    let id = row.id();
                    view! {
                        <view>
                            <text aria:label={once(format!("text {key}"))}>{text}</text>
                            // 属性绑定与文本输入 `value` 消费同一个字段键：
                            // 两端都要观察到同一次字段写入。
                            <text aria:label={text}>"attr"</text>
                            <text-input
                                aria:label={once(format!("editor {key}"))}
                                value={text}
                                on:input={move |_value: String| {
                                    write_back
                                        .update(id, |note| note.text = committed.clone())
                                        .expect("write the old value back");
                                }}
                            />
                        </view>
                    }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_remote_field_update_reaches_a_mounted_editor_and_text_binding() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mounts = Rc::new(Cell::new(0));

    let mut app = Runtime::new();
    app.mount({
        let store = store.clone();
        let mounts = Rc::clone(&mounts);
        move || view! { <EditableNotes store={store} mounts={mounts} /> }
    })
    .expect("mount the note list");
    assert_eq!(text_of(&app, "text 1"), "alpha");
    assert_eq!(editor_text(&app, "editor 1").as_deref(), Some("alpha"));
    assert!(
        app.presentation()
            .expect("snapshot")
            .find_label("alpha")
            .is_some(),
        "the attribute binding starts at the committed value"
    );
    assert_eq!(mounts.get(), 1);
    let instance = app.for_items()[0].instance;

    store
        .update(row, |note| note.text = String::from("changed"))
        .expect("update the bound field");
    app.refresh()
        .expect("the remote update reaches the mounted bindings");

    assert_eq!(
        editor_text(&app, "editor 1").as_deref(),
        Some("changed"),
        "the mounted editor shows the committed field value"
    );
    assert_eq!(
        text_of(&app, "text 1"),
        "changed",
        "the text binding observes the same field write"
    );
    assert!(
        app.presentation()
            .expect("snapshot")
            .find_label("changed")
            .is_some(),
        "the attribute binding observes the same field write"
    );
    assert_eq!(mounts.get(), 1, "the row factory does not rerun");
    assert_eq!(
        app.for_items()[0].instance,
        instance,
        "the row instance stays mounted"
    );
}

#[test]
fn an_equal_write_from_on_input_settles_the_mounted_editor() {
    let store = note_store();
    insert(&store, note(1, "alpha"));

    let mut app = Runtime::new();
    app.mount({
        let store = store.clone();
        let mounts = Rc::new(Cell::new(0));
        move || view! { <EditableNotes store={store} mounts={mounts} /> }
    })
    .expect("mount the note list");
    let node = editor_node(&app, "editor 1");
    app.focus("editor 1").expect("focus the editor");
    app.set_caret_node(node, 5).expect("caret at the end");

    app.type_text_node(node, "X")
        .expect("the handler writes the old value back");

    assert_eq!(
        editor_text(&app, "editor 1").as_deref(),
        Some("alpha"),
        "an equal write settles the editor to the committed value"
    );
    assert_eq!(
        text_of(&app, "text 1"),
        "alpha",
        "the equal write changes no committed text"
    );
    app.refresh().expect("a later refresh keeps the settlement");
    assert_eq!(editor_text(&app, "editor 1").as_deref(), Some("alpha"));
}

/// 固定行绑定：句柄在 setup 中取得，列表删除/重建不会卸载这两个绑定。
#[component]
fn FixedNoteEditor(
    store: RowStore<Note>,
    field: Field<String>,
    unknown: Field<String>,
) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    view! {
        <view>
            <text aria:label="fixed text">{field}</text>
            <text-input
                aria:label="fixed editor"
                value={field}
                on:input={move |_value: String| {}}
            />
            <text aria:label="unknown text">{unknown}</text>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| view! {
                    <text aria:label={once(format!("row {}", row.key()))}>
                        {row.field::<String>(TEXT)}
                    </text>
                }}
            </For>
        </view>
    }
}

fn mount_fixed(store: &RowStore<Note>, row: RowId) -> Runtime {
    let mut app = Runtime::new();
    let store = store.clone();
    app.mount(move || {
        let field = store.field::<String>(row, TEXT);
        let unknown = store.field::<String>(row, UNKNOWN);
        view! { <FixedNoteEditor store={store} field={field} unknown={unknown} /> }
    })
    .expect("mount the fixed bindings");
    app
}

#[test]
fn deleting_a_row_faults_mounted_bindings_and_keeps_the_last_value() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = mount_fixed(&store, row);
    assert_eq!(text_of(&app, "fixed text"), "alpha");
    assert_eq!(editor_text(&app, "fixed editor").as_deref(), Some("alpha"));

    store.remove(row).expect("delete the row");
    let report = app.refresh().expect("the deletion reaches the bindings");
    let faults = field_faults(&report);
    assert!(
        faults.contains(&FieldError::MissingRow(row)),
        "the deleted row is reported as MissingRow: {faults:?}"
    );
    assert_eq!(
        text_of(&app, "fixed text"),
        "alpha",
        "the text binding keeps the last committed value"
    );
    assert_eq!(
        editor_text(&app, "fixed editor").as_deref(),
        Some("alpha"),
        "the mounted editor keeps the last committed value"
    );

    let report = app.refresh().expect("the faulting bindings retry");
    assert!(
        field_faults(&report).contains(&FieldError::MissingRow(row)),
        "a faulting binding keeps retrying the deleted row"
    );
    assert_eq!(text_of(&app, "fixed text"), "alpha");
    assert_eq!(editor_text(&app, "fixed editor").as_deref(), Some("alpha"));
}

#[test]
fn same_key_reinsertion_never_resolves_the_old_handles() {
    let store = note_store();
    let old_row = insert(&store, note(1, "alpha"));
    let mut app = mount_fixed(&store, old_row);
    assert_eq!(
        text_of(&app, "unknown text"),
        "",
        "an unregistered field starts absent"
    );

    store.remove(old_row).expect("delete the row");
    let report = app.refresh().expect("the deletion reaches the bindings");
    let faults = field_faults(&report);
    assert!(faults.contains(&FieldError::MissingRow(old_row)));
    assert!(
        faults.iter().any(|error| matches!(
            error,
            FieldError::UnknownField { field, .. } if *field == UNKNOWN
        )),
        "the schema check precedes row liveness: {faults:?}"
    );

    let new_row = insert(&store, note(1, "omega"));
    assert_ne!(new_row, old_row, "the same key gets a new RowId");
    let report = app.refresh().expect("the reinsertion mounts a new row");
    assert_eq!(
        text_of(&app, "row 1"),
        "omega",
        "the new row binds its field"
    );
    let faults = field_faults(&report);
    assert!(
        faults.contains(&FieldError::MissingRow(old_row)),
        "the old handle never resolves the reinserted row: {faults:?}"
    );
    assert!(
        faults.iter().any(|error| matches!(
            error,
            FieldError::UnknownField { field, .. } if *field == UNKNOWN
        )),
        "an unregistered field stays UnknownField after reinsertion: {faults:?}"
    );
    assert_eq!(
        text_of(&app, "fixed text"),
        "alpha",
        "the retained binding keeps the last committed value"
    );
    assert_eq!(
        editor_text(&app, "fixed editor").as_deref(),
        Some("alpha"),
        "the retained editor keeps the last committed value"
    );
}
