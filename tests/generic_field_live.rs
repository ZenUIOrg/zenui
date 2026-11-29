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

/// 失败 flush 之后的重试不能再次推进字段尝试代数。
///
/// turn 1 处理器做一次等值 `store.update`，随后 flush 在 memo 结算阶段因
/// 非法 `Signal::set` 以 Context 错误结束：值阶段没有运行，`PendingChanges`
/// 保留这条提交。turn 2 用户输入一个字符，`on:input` 不写模型。过期尝试
/// 若在重试时再推进一次，派发时记录的代数就会显得“处理器写过”，编辑器
/// 会被结算回旧值；投递滞后规则要求保留刚输入的文字。
#[component]
fn FailedFlushNotes(store: RowStore<Note>, row: RowId) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    let trip = signal(false);
    let sink = signal(0u32);
    let trip_label = memo(move || {
        let tripped = trip.get();
        if tripped {
            // Memo 阶段写 Signal 是非法写入：本轮 flush 在值阶段之前失败。
            sink.set(0);
        }
        if tripped {
            String::from("tripped")
        } else {
            String::from("idle")
        }
    });
    let write = store.clone();
    view! {
        <view>
            <text aria:label="trip label">{trip_label}</text>
            <button aria:label="trip" on:click={move || {
                write
                    .update(row, |note| note.text = String::from("alpha"))
                    .expect("equal write");
                trip.set(true);
            }}>"Trip"</button>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| view! {
                    <text-input
                        aria:label={once(format!("editor {}", row.key()))}
                        value={row.field::<String>(TEXT)}
                        on:input={move |_value: String| {}}
                    />
                }}
            </For>
        </view>
    }
}

#[test]
fn a_failed_flush_does_not_reapply_the_update_attempt() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::new();
    app.mount({
        let store = store.clone();
        move || view! { <FailedFlushNotes store={store} row={row} /> }
    })
    .expect("mount the note list");
    let node = editor_node(&app, "editor 1");
    app.focus_node(node).expect("focus the editor");
    app.set_caret_node(node, 5).expect("caret at the end");

    let report = app
        .click_label("trip")
        .expect("the flush error is contained in the turn report");
    assert!(
        matches!(
            report.errors(),
            [TurnError::ActionFailed(MountError::Context {
                operation: "Signal::set",
                ..
            })]
        ),
        "the failed flush is reported before the value stage: {:?}",
        report.errors()
    );
    assert_eq!(editor_text(&app, "editor 1").as_deref(), Some("alpha"));

    let report = app
        .type_text_node(node, "X")
        .expect("type into the mounted editor");
    assert!(
        report.errors().is_empty(),
        "the retry flush completes: {:?}",
        report.errors()
    );
    assert_eq!(
        editor_text(&app, "editor 1").as_deref(),
        Some("alphaX"),
        "the stale attempt must not settle the edit: delivery lag keeps the typed text"
    );
    assert_eq!(text_of(&app, "trip label"), "tripped");
}

/// 只有编辑器绑定的组件：删除行后 `MissingRow` 只能来自编辑器本身。
#[component]
fn LoneNoteEditor(field: Field<String>) -> MountResult<MountPlan> {
    view! {
        <view>
            <text-input
                aria:label="lone editor"
                value={field}
                on:input={move |_value: String| {}}
            />
        </view>
    }
}

#[test]
fn a_lone_mounted_editor_reports_a_deleted_row_and_keeps_its_value() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::new();
    {
        let store = store.clone();
        app.mount(move || {
            let field = store.field::<String>(row, TEXT);
            view! { <LoneNoteEditor field={field} /> }
        })
        .expect("mount the lone editor");
    }
    assert_eq!(editor_text(&app, "lone editor").as_deref(), Some("alpha"));

    store.remove(row).expect("delete the row");
    let report = app.refresh().expect("the deletion reaches the lone editor");
    let faults = field_faults(&report);
    assert!(
        faults.contains(&FieldError::MissingRow(row)),
        "the editor alone must report the missing row: {faults:?}"
    );
    assert_eq!(
        editor_text(&app, "lone editor").as_deref(),
        Some("alpha"),
        "the mounted editor keeps the last committed value"
    );

    let report = app.refresh().expect("the faulting editor retries");
    assert!(
        field_faults(&report).contains(&FieldError::MissingRow(row)),
        "the lone editor keeps retrying the deleted row"
    );
    assert_eq!(editor_text(&app, "lone editor").as_deref(), Some("alpha"));
}

/// 同一行的两个字段：编辑器的 `on:input` 只写另一个字段。
#[component]
fn CrossFieldEditor(store: RowStore<Note>, row: RowId) -> MountResult<MountPlan> {
    let text = store.field::<String>(row, TEXT);
    let pinned = store.field::<bool>(row, PINNED);
    let pinned_label = memo(move || {
        if pinned.get().unwrap_or(false) {
            String::from("pinned")
        } else {
            String::from("unpinned")
        }
    });
    let write = store.clone();
    view! {
        <view>
            <text-input
                aria:label="cross editor"
                value={text}
                on:input={move |_value: String| {
                    write
                        .update(row, |note| note.pinned = !note.pinned)
                        .expect("write the other field");
                }}
            />
            <text aria:label="pinned label">{pinned_label}</text>
        </view>
    }
}

#[test]
fn a_same_turn_update_of_another_field_settles_the_editor() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::new();
    app.mount({
        let store = store.clone();
        move || view! { <CrossFieldEditor store={store} row={row} /> }
    })
    .expect("mount the cross-field editor");
    assert_eq!(editor_text(&app, "cross editor").as_deref(), Some("alpha"));
    assert_eq!(text_of(&app, "pinned label"), "unpinned");
    let node = editor_node(&app, "cross editor");
    app.focus_node(node).expect("focus the editor");
    app.set_caret_node(node, 5).expect("caret at the end");

    app.type_text_node(node, "X")
        .expect("the handler updates the other field");

    assert_eq!(
        text_of(&app, "pinned label"),
        "pinned",
        "the other field's binding observes the update"
    );
    assert_eq!(
        editor_text(&app, "cross editor").as_deref(),
        Some("alpha"),
        "row-grained attempts settle an editor whose own field did not change"
    );
}

/// 组件自己的 Store 与编辑器；隐藏分支会先卸载编辑器，再释放 Store。
#[component]
fn OwnedStoreEditor() -> MountResult<MountPlan> {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let text = store.field::<String>(row, TEXT);
    let write = store.clone();
    view! {
        <view>
            <button aria:label="equal write" on:click={move || {
                write
                    .update(row, |note| note.text = String::from("alpha"))
                    .expect("equal write");
            }}>"Write"</button>
            <text-input
                aria:label="owned editor"
                value={text}
                on:input={move |_value: String| {}}
            />
        </view>
    }
}

#[component]
fn OwnedStoreHost() -> MountResult<MountPlan> {
    let visible = signal(true);
    view! {
        <view>
            <button aria:label="hide owned" on:click={move || visible.set(false)}>"Hide"</button>
            <Show when={visible}><OwnedStoreEditor /></Show>
        </view>
    }
}

#[test]
fn unmounting_the_last_editor_releases_the_attempt_entry() {
    let mut app = Runtime::new();
    app.mount(|| view! { <OwnedStoreHost /> })
        .expect("mount the owned store");
    assert_eq!(app.storage_report().field_write_entries, 0);

    app.click_label("equal write")
        .expect("the equal write commits");
    assert_eq!(
        app.storage_report().field_write_entries,
        1,
        "the mounted editor observes the write attempt"
    );

    app.click_label("hide owned")
        .expect("unmount the editor and its store");
    assert_eq!(
        app.storage_report().field_write_entries,
        0,
        "the last editor consumer releases the attempt entry"
    );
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
