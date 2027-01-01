#![allow(dead_code, unused_braces)]

//! 回归：通用行 `Field` 在已挂载绑定上是活读源。
//!
//! 覆盖：`store.update` 到达已挂载的文本输入且不重挂载；`on:input` 的等值
//! 写入结算编辑器；同一 turn 内、Backspace/Delete 默认编辑派发之前的
//! `on:keydown` 写入进入这次编辑的派发快照，不结算默认编辑（同行其它字段
//! 的真实写入同样不结算，同字段真实写入仍结算，另一行的写入无关）；等值
//! 写尝试只在记录它的 turn 的派发之前或 flush 里推进——收尾早于 step 0 的
//! turn、另一个 runtime 的观察提交、以及 flush 内由 memo 发起的等值写入，
//! 都不能结算后续 turn 的编辑；真实值变化不受 turn 归属限制，过期或 flush
//! 内产生的真实写入仍到达已挂载编辑器并把它结算到已提交值，之后的编辑
//! 不会以过期本地文本覆盖模型；turn 之外的直接等值写入经 `refresh()`
//! 落实后也不结算上一 turn 遗留的本地文本；删除行后已结算的挂载绑定报
//! `FieldMissing` 并保留最后已提交值；待结算编辑按 ADR-0019 投递滞后保留
//! 本地文本直到卸载，编辑命令的收尾/flush 报告错误（值阶段之前或之后）
//! 不放弃派发，之后的删除仍按投递滞后保留文本；处理器 panic（普通编辑
//! 路径或组合提交路径）或未发布的组合提交回滚放弃派发，之后的删除把残留
//! 文本按外部替换处理；处理器返回普通 `Err`（`HandlerFailed`）不放弃派发，
//! 放弃也只作用于当前派发，更早的待结算编辑保留自己的投递滞后；
//! 删除帧的值阶段之后丢弃行
//! 写入历史（值阶段未完成时保留到重试，结构错误不阻止已完成的清理）；卸载
//! 最后一个编辑器时回收字段写入尝试（Store 继续存活），仍服务普通绑定的
//! 失效代数保留到最后一个消费者离开；同键重建只得到新 `RowId`，旧句柄与
//! 未注册字段的身份规则不变；普通文本绑定与文本输入 `value` 槽观察同一
//! 字段写入。

use std::cell::Cell;
use std::rc::Rc;

use zenui_macro::{component, view};
use zenui_runtime::model::{FieldDef, FieldId, FilterId, FilterSpec, SchemaBuilder};
use zenui_runtime::prelude::*;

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

    let mut app = Runtime::with_clock(FakeClock::new());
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
    let mounts = Rc::new(Cell::new(0));

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        let mounts = Rc::clone(&mounts);
        move || view! { <EditableNotes store={store} mounts={mounts} /> }
    })
    .expect("mount the note list");
    let node = editor_node(&app, "editor 1");
    app.focus("editor 1").expect("focus the editor");
    app.set_caret_node(node, 5).expect("caret at the end");
    let evaluations = app.binding_evaluations();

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
    assert_eq!(
        mounts.get(),
        1,
        "the equal write does not rerun the row factory"
    );
    assert_eq!(
        app.binding_evaluations() - evaluations,
        1,
        "only the editor value binding re-observes; plain text and attribute bindings skip an equal write"
    );
    app.refresh().expect("a later refresh keeps the settlement");
    assert_eq!(editor_text(&app, "editor 1").as_deref(), Some("alpha"));
}

/// 正控制：同一 turn 的 `on:input` 等值写入仍必须结算本地编辑。
///
/// 三条 turn 归属负向用例在没有通用行写尝试机制的 base 上会平凡通过；
/// 它们各自调用本 helper，保证失败发生在预期的机制上，并在提交日志不再
/// 记录 `Commit::updated` 时捕获回归。
fn assert_on_input_equal_write_settles_the_editor() {
    let store = note_store();
    insert(&store, note(1, "alpha"));
    let mounts = Rc::new(Cell::new(0));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        let mounts = Rc::clone(&mounts);
        move || view! { <EditableNotes store={store} mounts={mounts} /> }
    })
    .expect("mount the positive control");
    let node = editor_node(&app, "editor 1");
    app.focus("editor 1").expect("focus the editor");
    app.set_caret_node(node, 5).expect("caret at the end");

    app.type_text_node(node, "X")
        .expect("the on:input handler writes the old value back");

    assert_eq!(
        editor_text(&app, "editor 1").as_deref(),
        Some("alpha"),
        "a same-turn handler equal write settles the local edit"
    );
    assert_eq!(
        app.storage_report().field_write_entries,
        1,
        "the handler's equal write is recorded as one attempt"
    );
    assert_eq!(
        mounts.get(),
        1,
        "the row factory does not rerun for an equal write"
    );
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
    let mut app = Runtime::with_clock(FakeClock::new());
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
    let storage = app.storage_report();
    assert_eq!(
        storage.field_write_entries, 0,
        "the deletion's write attempts are purged after the value stage"
    );
    assert_eq!(
        storage.write_epoch_entries, 0,
        "the deletion's field epochs are purged after the value stage"
    );
    assert_eq!(
        storage.pending_row_purges, 0,
        "the value stage settles the queued purge"
    );

    let report = app.refresh().expect("the faulting bindings retry");
    assert!(
        field_faults(&report).contains(&FieldError::MissingRow(row)),
        "a faulting binding keeps retrying the deleted row"
    );
    assert_eq!(text_of(&app, "fixed text"), "alpha");
    assert_eq!(editor_text(&app, "fixed editor").as_deref(), Some("alpha"));
    let storage = app.storage_report();
    // 这条提交在第一次刷新已经丢弃；重试没有可重放的行，两个计数都
    // 必须保持 0（如果重试重新排队，`pending_row_purges` 会先变 1）。
    assert_eq!(
        storage.field_write_entries, 0,
        "a retry leaves no field attempt entry for the deleted row"
    );
    assert_eq!(
        storage.write_epoch_entries, 0,
        "a retry leaves no field epoch entry for the deleted row"
    );
    assert_eq!(
        storage.pending_row_purges, 0,
        "a retry has no queued purge to settle"
    );
}

/// 有本地未提交编辑的编辑器在行删除后按 ADR-0019 投递滞后保留本地文本。
///
/// `MissingRow` 是永久 fault，已提交值不变；编辑器看到的是同一次投递，
/// 因此不是外部重置。本地文本随控件存在，卸载后消失；已结算的普通绑定
/// 与编辑器仍保持最后已提交值。
#[component]
fn PendingEditDeleteNotes(store: RowStore<Note>, row: RowId) -> MountResult<MountPlan> {
    let visible = signal(true);
    let field = store.field::<String>(row, TEXT);
    let text = field;
    view! {
        <view>
            <Show when={visible}>
                <text-input
                    aria:label="pending delete editor"
                    value={text}
                    on:input={move |_value: String| {}}
                />
            </Show>
            <text aria:label="pending delete text">{field}</text>
            <button aria:label="unmount pending editor" on:click={move || visible.set(false)}>
                "Unmount"
            </button>
        </view>
    }
}

#[test]
fn a_deleted_rows_pending_edit_keeps_the_local_text_until_unmount() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <PendingEditDeleteNotes store={store} row={row} /> }
    })
    .expect("mount the pending edit host");
    let node = editor_node(&app, "pending delete editor");
    app.focus_node(node).expect("focus the editor");
    app.set_caret_node(node, 5).expect("caret at the end");

    let report = app
        .type_text_node(node, "X")
        .expect("type into the mounted editor");
    assert!(
        report.errors().is_empty(),
        "the edit turn completes: {:?}",
        report.errors()
    );
    assert_eq!(
        editor_text(&app, "pending delete editor").as_deref(),
        Some("alphaX")
    );
    assert_eq!(
        store.get(row).expect("the row").text,
        "alpha",
        "the local edit was not committed"
    );

    store.remove(row).expect("delete the row");
    let report = app.refresh().expect("the deletion reaches the bindings");
    let faults = field_faults(&report);
    assert!(
        faults.contains(&FieldError::MissingRow(row)),
        "the deleted row is reported as MissingRow: {faults:?}"
    );
    assert_eq!(
        editor_text(&app, "pending delete editor").as_deref(),
        Some("alphaX"),
        "ADR-0019 delivery lag keeps the pending local edit on a permanent MissingRow"
    );
    assert_eq!(
        text_of(&app, "pending delete text"),
        "alpha",
        "settled bindings keep the last committed value"
    );

    // `MissingRow` 是永久 fault：再次刷新仍按投递滞后处理，不是外部重置。
    let report = app.refresh().expect("the faulting binding retries");
    assert!(
        field_faults(&report).contains(&FieldError::MissingRow(row)),
        "the binding keeps retrying the deleted row"
    );
    assert_eq!(
        editor_text(&app, "pending delete editor").as_deref(),
        Some("alphaX"),
        "a retry does not turn the permanent fault into an external reset"
    );

    app.click_label("unmount pending editor")
        .expect("the editor unmounts");
    assert!(
        app.presentation()
            .expect("snapshot")
            .find_label("pending delete editor")
            .is_none(),
        "the local text lives with the mounted widget"
    );
    assert_eq!(
        text_of(&app, "pending delete text"),
        "alpha",
        "the surviving binding keeps the last committed value"
    );
}

/// 同一个 turn 里删除行并插入一条会让 row factory 失败的新行。
///
/// 删除走 step 0，新行的 factory 在结构阶段失败；值阶段仍然完整执行，
/// 用来验证「值阶段之后的错误不把删除留到重试」。
#[component]
fn DeleteWithStructureErrorNotes(
    store: RowStore<Note>,
    row: RowId,
    armed: Rc<Cell<bool>>,
) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    let field = store.field::<String>(row, TEXT);
    let write = store.clone();
    let arm = Rc::clone(&armed);
    let factory_armed = Rc::clone(&armed);
    view! {
        <view>
            <button aria:label="delete with structure error" on:click={move || {
                write.remove(row).expect("delete the row");
                arm.set(true);
                write.insert(note(3, "gamma")).expect("insert the failing row");
            }}>"Delete"</button>
            <text aria:label="structure error text">{field}</text>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| {
                    if factory_armed.get() {
                        return Err(MountError::Component("structure boom"));
                    }
                    view! {
                        <text aria:label={once(format!("structure row {}", row.key()))}>
                            {row.field::<String>(TEXT)}
                        </text>
                    }
                }}
            </For>
        </view>
    }
}

/// 删除与 memo 阶段 fault 同一 turn：flush 在值阶段之前结束。
#[component]
fn DeleteWithMemoFaultNotes(store: RowStore<Note>, row: RowId) -> MountResult<MountPlan> {
    let trip = signal(false);
    let sink = signal(0u32);
    let write = store.clone();
    let probe = memo(move || {
        let tripped = trip.get();
        if tripped {
            // Memo 阶段写 Signal 非法：本轮 flush 在值阶段之前失败。
            sink.set(0);
        }
        format!("memo fault {tripped}")
    });
    let field = store.field::<String>(row, TEXT);
    view! {
        <view>
            <button aria:label="delete with memo fault" on:click={move || {
                write.remove(row).expect("delete the row");
                trip.set(true);
            }}>"Delete"</button>
            <button aria:label="heal memo fault" on:click={move || trip.set(false)}>"Heal"</button>
            <text aria:label="memo fault probe">{probe}</text>
            <text aria:label="memo fault field">{field}</text>
        </view>
    }
}

/// 结构错误在值阶段之后才返回；删除清理与已消费提交不应留到重试。
///
/// 修复前：结构错误让整次刷新提前返回，`pending_row_purges` 与字段条目
/// 保留，重试再按 removed×fields 重放。
#[test]
fn a_structure_error_after_the_value_stage_settles_the_deletion() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        let armed = Rc::clone(&armed);
        move || view! { <DeleteWithStructureErrorNotes store={store} row={row} armed={armed} /> }
    })
    .expect("mount the structure error host");
    assert_eq!(text_of(&app, "structure error text"), "alpha");

    let report = app
        .click_label("delete with structure error")
        .expect("the structure error stays in the turn report");
    assert!(
        report
            .errors()
            .iter()
            .any(|error| matches!(error, TurnError::FactoryFailed(_))),
        "the failing branch is reported: {:?}",
        report.errors()
    );

    let storage = app.storage_report();
    assert_eq!(
        storage.pending_row_purges, 0,
        "the value stage completed before the structure error; the deletion is settled"
    );
    assert_eq!(
        storage.field_write_entries, 0,
        "the deletion attempts are purged after the value stage"
    );
    assert_eq!(
        storage.write_epoch_entries, 0,
        "the deleted row's field epochs are purged"
    );

    // 结构仍然失败时重试：日志已经丢弃，不得再次按删除行排队或推进代数。
    let report = app
        .refresh()
        .expect("a structure error is reported, not fatal");
    assert!(
        report
            .errors()
            .iter()
            .any(|error| matches!(error, MountError::FactoryFailed(_))),
        "the failing branch is retried: {:?}",
        report.errors()
    );
    let storage = app.storage_report();
    assert_eq!(
        storage.pending_row_purges, 0,
        "a retry must not re-queue the already settled deletion"
    );
    assert_eq!(
        storage.field_write_entries, 0,
        "a retry must not re-apply the already settled attempts"
    );
    assert_eq!(storage.write_epoch_entries, 0);
    assert_eq!(
        text_of(&app, "structure error text"),
        "alpha",
        "the deleted row's surviving binding keeps its last committed value"
    );
}

/// 值阶段之前失败时删除清理必须保留；重试完成值阶段后才结算。
#[test]
fn a_failed_flush_before_the_value_stage_keeps_the_deletion_for_the_retry() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <DeleteWithMemoFaultNotes store={store} row={row} /> }
    })
    .expect("mount the memo fault host");

    let report = app
        .click_label("delete with memo fault")
        .expect("the fault is contained in the turn report");
    assert!(
        report.errors().iter().any(|error| matches!(
            error,
            TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                ..
            })
        )),
        "the memo fault ends the flush before the value stage: {:?}",
        report.errors()
    );
    let storage = app.storage_report();
    assert_eq!(
        storage.pending_row_purges, 1,
        "the value stage did not run; the deletion must wait for a retry"
    );
    assert_eq!(
        storage.field_write_entries, 0,
        "no editor observes this row, so unobserved write-attempt entries are never allocated"
    );
    assert_eq!(
        storage.write_epoch_entries, 2,
        "the observed TEXT field epoch plus the trip Signal write stay readable until the value stage"
    );

    let report = app
        .click_label("heal memo fault")
        .expect("the heal turn completes");
    assert!(
        !report
            .errors()
            .iter()
            .any(|error| matches!(error, TurnError::Reactive(ReactiveError::Context { .. }))),
        "the healed memo no longer faults: {:?}",
        report.errors()
    );
    let storage = app.storage_report();
    assert_eq!(
        storage.field_write_entries, 0,
        "the retry's completed value stage purges the deletion attempts"
    );
    assert_eq!(
        storage.pending_row_purges, 0,
        "the retry's completed value stage settles the deferred purge"
    );
    assert_eq!(
        storage.write_epoch_entries, 1,
        "only the trip Signal write epoch survives the field purge"
    );
}

/// 编辑所在 turn 在值阶段之前失败（`on:input` 让 memo 在 Memo 阶段非法写
/// Signal）：派发与 turn 身份保留，屏幕上的本地文本仍处于待结算状态。
/// 之后 turn 的删除是投递滞后：编辑器保留本地文本直到卸载，删除仍报告
/// `MissingRow`。
#[component]
fn PreValueStageFaultThenDelete(store: RowStore<Note>, row: RowId) -> MountResult<MountPlan> {
    let text = store.field::<String>(row, TEXT);
    let shown = text;
    let trip = signal(false);
    let sink = signal(0u32);
    let visible = signal(true);
    let probe = memo(move || {
        if trip.get() {
            // Memo 阶段写 Signal 非法：本轮 flush 在值阶段之前失败。
            sink.set(0);
        }
        String::from("probe")
    });
    let write = store.clone();
    view! {
        <view>
            <text aria:label="pre-value probe">{probe}</text>
            <button aria:label="delete after pre-value fault" on:click={move || {
                // 先停止故障，让删除 turn 的 flush 完成值阶段。
                trip.set(false);
                write.remove(row).expect("delete the edited row");
            }}>"Delete"</button>
            <Show when={visible}>
                <text-input
                    aria:label="pre-value editor"
                    value={text}
                    on:input={move |_value: String| trip.set(true)}
                />
            </Show>
            <text aria:label="pre-value text">{shown}</text>
            <button aria:label="unmount pre-value editor" on:click={move || visible.set(false)}>
                "Unmount"
            </button>
        </view>
    }
}

#[test]
fn a_later_turn_deletion_after_a_pre_value_stage_failure_keeps_the_local_text_until_unmount() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <PreValueStageFaultThenDelete store={store} row={row} /> }
    })
    .expect("mount the pre-value fault host");
    let node = editor_node(&app, "pre-value editor");
    app.focus_node(node).expect("focus the editor");
    app.set_caret_node(node, 5).expect("caret at the end");

    let report = app
        .type_text_node(node, "X")
        .expect("type into the mounted editor");
    assert!(
        report.errors().iter().any(|error| matches!(
            error,
            TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                ..
            })
        )),
        "the memo fault ends the edit's flush before the value stage: {:?}",
        report.errors()
    );
    assert_eq!(
        editor_text(&app, "pre-value editor").as_deref(),
        Some("alphaX"),
        "the failed turn leaves the residual local text on screen"
    );
    assert_eq!(
        store.get(row).expect("the row").text,
        "alpha",
        "the local edit was never committed"
    );

    let report = app
        .click_label("delete after pre-value fault")
        .expect("the deletion turn completes");
    assert!(
        report.errors().iter().any(|error| matches!(
            error,
            TurnError::FieldFault(ReadFault::FieldMissing(FieldError::MissingRow(missing)))
                if *missing == row
        )),
        "the deleted row is reported as MissingRow: {:?}",
        report.errors()
    );
    assert_eq!(
        editor_text(&app, "pre-value editor").as_deref(),
        Some("alphaX"),
        "a deletion after the failed edit turn is delivery lag; the pending edit keeps its text"
    );

    let report = app.refresh().expect("the permanent fault is retried");
    assert!(
        field_faults(&report).contains(&FieldError::MissingRow(row)),
        "the deletion keeps reporting MissingRow: {:?}",
        field_faults(&report)
    );
    assert_eq!(
        editor_text(&app, "pre-value editor").as_deref(),
        Some("alphaX"),
        "the retried deletion does not reset the local text either"
    );

    app.click_label("unmount pre-value editor")
        .expect("the editor unmounts");
    assert!(
        app.presentation()
            .expect("snapshot")
            .find_label("pre-value editor")
            .is_none(),
        "the local text lives with the mounted widget"
    );
    assert_eq!(
        text_of(&app, "pre-value text"),
        "alpha",
        "the surviving binding keeps the last committed value"
    );
}

/// 编辑所在的命令在值阶段之后失败（`on:input` 插入一条 factory 会失败的
/// 新行）：值阶段先按投递滞后保留 `alphaX`，随后结构阶段让整条命令以
/// 错误结束。命令错误不放弃派发；之后 turn 的删除仍是投递滞后，编辑器
/// 保留本地文本直到卸载，并继续报告 `MissingRow`。
#[component]
fn PostValueStageStructureFailureThenDelete(
    store: RowStore<Note>,
    row: RowId,
    armed: Rc<Cell<bool>>,
) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    let text = store.field::<String>(row, TEXT);
    let write = store.clone();
    let arm = Rc::clone(&armed);
    let factory_armed = Rc::clone(&armed);
    let delete = store.clone();
    view! {
        <view>
            <button aria:label="delete after post-value fault" on:click={move || {
                delete.remove(row).expect("delete the edited row");
            }}>"Delete"</button>
            <text-input
                aria:label="post-value editor"
                value={text}
                on:input={move |_value: String| {
                    arm.set(true);
                    write
                        .insert(note(3, "gamma"))
                        .expect("insert the failing row");
                }}
            />
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| {
                    if factory_armed.get() {
                        return Err(MountError::Component("post-value structure boom"));
                    }
                    view! {
                        <text aria:label={once(format!("post-value row {}", row.key()))}>
                            {row.field::<String>(TEXT)}
                        </text>
                    }
                }}
            </For>
        </view>
    }
}

#[test]
fn a_post_value_stage_command_failure_keeps_the_pending_edit() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let armed = Rc::new(Cell::new(false));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        let armed = Rc::clone(&armed);
        move || {
            view! {
                <PostValueStageStructureFailureThenDelete
                    store={store}
                    row={row}
                    armed={armed}
                />
            }
        }
    })
    .expect("mount the post-value structure failure host");
    let node = editor_node(&app, "post-value editor");
    app.focus_node(node).expect("focus the editor");
    app.set_caret_node(node, 5).expect("caret at the end");

    let report = app
        .type_text_node(node, "X")
        .expect("the structure error stays in the turn report");
    assert!(
        report
            .errors()
            .iter()
            .any(|error| matches!(error, TurnError::FactoryFailed(_))),
        "the structure pass fails after the value stage: {:?}",
        report.errors()
    );
    assert_eq!(
        editor_text(&app, "post-value editor").as_deref(),
        Some("alphaX"),
        "the value stage completed first and kept the local text as delivery lag"
    );
    assert_eq!(
        store.get(row).expect("the row").text,
        "alpha",
        "the local edit was never committed"
    );

    // 停止结构故障，让删除 turn 的 flush 正常完成。
    armed.set(false);
    let report = app
        .click_label("delete after post-value fault")
        .expect("the deletion turn completes");
    assert!(
        report.errors().iter().any(|error| matches!(
            error,
            TurnError::FieldFault(ReadFault::FieldMissing(FieldError::MissingRow(missing)))
                if *missing == row
        )),
        "the deleted row is reported as MissingRow: {:?}",
        report.errors()
    );
    assert_eq!(
        editor_text(&app, "post-value editor").as_deref(),
        Some("alphaX"),
        "a command that failed after the value stage keeps the pending edit: the later deletion is delivery lag"
    );

    let report = app.refresh().expect("the permanent fault is retried");
    assert!(
        field_faults(&report).contains(&FieldError::MissingRow(row)),
        "the deletion keeps reporting MissingRow: {:?}",
        field_faults(&report)
    );
    assert_eq!(
        editor_text(&app, "post-value editor").as_deref(),
        Some("alphaX"),
        "the retried deletion does not reset the local text either"
    );
    assert!(
        store.get(row).is_none(),
        "the deletion committed even though the edit's command failed"
    );
}

/// 组合提交的 `on:input` panic：这次派发被放弃，编辑器回到最后已提交值。
///
/// 修复前：派发留在待结算状态，编辑器保留组合后的 `alpha你`（投递滞后），
/// 之后的删除也不会把残留文本按外部替换处理。放弃后收尾刷新立即重置；
/// 之后的删除只报告 `MissingRow`/`FieldMissing` 并保留最后已提交值。
#[component]
fn ComposingPanicEditor(store: RowStore<Note>, row: RowId) -> MountResult<MountPlan> {
    let text = store.field::<String>(row, TEXT);
    let shown = text;
    let write = store.clone();
    view! {
        <view>
            <button aria:label="delete composed row" on:click={move || {
                write.remove(row).expect("delete the composed row");
            }}>"Delete"</button>
            <text aria:label="composed text">{shown}</text>
            <text-input
                aria:label="composed editor"
                value={text}
                on:input={move |_value: String| -> () {
                    panic!("compose input boom");
                }}
            />
        </view>
    }
}

#[test]
fn a_panicking_composition_input_abandons_the_dispatch() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <ComposingPanicEditor store={store} row={row} /> }
    })
    .expect("mount the composing panic editor");
    assert_eq!(
        editor_text(&app, "composed editor").as_deref(),
        Some("alpha")
    );
    assert_eq!(text_of(&app, "composed text"), "alpha");

    app.focus("composed editor").expect("focus the editor");
    assert!(app.set_caret("composed editor", 5), "caret at the end");
    app.compose_start("composed editor")
        .expect("start the composition");
    app.compose_update("composed editor", "ni")
        .expect("update the preedit");

    let report = app
        .compose_commit("composed editor", "你")
        .expect("the panic stays in the turn report");
    assert!(
        matches!(
            report.errors(),
            [TurnError::HandlerPanicked(panic)] if panic.message() == "compose input boom"
        ),
        "the panicking composition input is reported: {:?}",
        report.errors()
    );
    assert_eq!(
        editor_text(&app, "composed editor").as_deref(),
        Some("alpha"),
        "the panicking composition dispatch is abandoned and the editor returns to the last committed value"
    );
    assert_eq!(text_of(&app, "composed text"), "alpha");

    app.refresh().expect("a later refresh keeps the settlement");
    assert_eq!(
        editor_text(&app, "composed editor").as_deref(),
        Some("alpha"),
        "the abandoned dispatch does not come back as delivery lag on a later refresh"
    );

    let report = app
        .click_label("delete composed row")
        .expect("the deletion turn completes");
    assert!(
        report.errors().iter().any(|error| matches!(
            error,
            TurnError::FieldFault(ReadFault::FieldMissing(FieldError::MissingRow(missing)))
                if *missing == row
        )),
        "the deleted row is reported as MissingRow: {:?}",
        report.errors()
    );
    assert_eq!(
        editor_text(&app, "composed editor").as_deref(),
        Some("alpha"),
        "the later deletion applies the last committed value instead of keeping composition residue"
    );
    assert_eq!(text_of(&app, "composed text"), "alpha");

    let report = app.refresh().expect("the faulting binding retries");
    assert!(
        field_faults(&report).contains(&FieldError::MissingRow(row)),
        "the binding keeps retrying the deleted row"
    );
    assert_eq!(
        editor_text(&app, "composed editor").as_deref(),
        Some("alpha")
    );
}

/// `on:compositionend` panic 与 `on:input` panic 一样放弃组合提交：收尾
/// 刷新把编辑器带回最后已提交值，之后的删除只报告 `MissingRow`/
/// `FieldMissing` 并保留该值，不会把组合残留留到卸载。
#[component]
fn CompositionEndPanicEditor(store: RowStore<Note>, row: RowId) -> MountResult<MountPlan> {
    let text = store.field::<String>(row, TEXT);
    let shown = text;
    let write = store.clone();
    view! {
        <view>
            <button aria:label="delete composition end row" on:click={move || {
                write.remove(row).expect("delete the composition end row");
            }}>"Delete"</button>
            <text aria:label="composition end text">{shown}</text>
            <text-input
                aria:label="composition end editor"
                value={text}
                on:compositionend={move |_event: CompositionEvent| -> () {
                    panic!("composition end boom");
                }}
            />
        </view>
    }
}

#[test]
fn a_panicking_composition_end_abandons_the_dispatch() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <CompositionEndPanicEditor store={store} row={row} /> }
    })
    .expect("mount the composition end panic editor");
    assert_eq!(
        editor_text(&app, "composition end editor").as_deref(),
        Some("alpha")
    );
    assert_eq!(text_of(&app, "composition end text"), "alpha");

    app.focus("composition end editor")
        .expect("focus the editor");
    assert!(
        app.set_caret("composition end editor", 5),
        "caret at the end"
    );
    app.compose_start("composition end editor")
        .expect("start the composition");
    app.compose_update("composition end editor", "ni")
        .expect("update the preedit");

    let report = app
        .compose_commit("composition end editor", "你")
        .expect("the panic stays in the turn report");
    assert!(
        matches!(
            report.errors(),
            [TurnError::HandlerPanicked(panic)] if panic.message() == "composition end boom"
        ),
        "the panicking composition-end handler is reported: {:?}",
        report.errors()
    );
    assert_eq!(
        editor_text(&app, "composition end editor").as_deref(),
        Some("alpha"),
        "the panicking composition-end dispatch is abandoned and the editor returns to the last committed value"
    );
    assert_eq!(text_of(&app, "composition end text"), "alpha");

    app.refresh().expect("a later refresh keeps the settlement");
    assert_eq!(
        editor_text(&app, "composition end editor").as_deref(),
        Some("alpha"),
        "the abandoned dispatch does not come back as delivery lag on a later refresh"
    );

    let report = app
        .click_label("delete composition end row")
        .expect("the deletion turn completes");
    assert!(
        report.errors().iter().any(|error| matches!(
            error,
            TurnError::FieldFault(ReadFault::FieldMissing(FieldError::MissingRow(missing)))
                if *missing == row
        )),
        "the deleted row is reported as MissingRow: {:?}",
        report.errors()
    );
    assert_eq!(
        editor_text(&app, "composition end editor").as_deref(),
        Some("alpha"),
        "the later deletion applies the last committed value instead of keeping the abandoned composition text"
    );
    assert_eq!(text_of(&app, "composition end text"), "alpha");

    let report = app.refresh().expect("the faulting binding retries");
    assert!(
        field_faults(&report).contains(&FieldError::MissingRow(row)),
        "the binding keeps retrying the deleted row"
    );
    assert_eq!(
        editor_text(&app, "composition end editor").as_deref(),
        Some("alpha")
    );
}

/// 更早的待结算编辑（`on:input` 不写模型）+ 组合结束 panic + 收尾 flush
/// 在值阶段之前失败：放弃只作用于这次组合派发，不能弹掉更早的在途记录。
/// 之后的删除仍是更早编辑的投递滞后，编辑器保留它的本地文本。
#[component]
fn OlderPendingEditThenCompositionPanic(
    store: RowStore<Note>,
    row: RowId,
) -> MountResult<MountPlan> {
    let text = store.field::<String>(row, TEXT);
    let shown = text;
    let trip = signal(false);
    let sink = signal(0u32);
    let probe = memo(move || {
        if trip.get() {
            // Memo 阶段写 Signal 非法：本轮 flush 在值阶段之前失败。
            sink.set(0);
        }
        String::from("probe")
    });
    let write = store.clone();
    view! {
        <view>
            <button aria:label="delete pending edit row" on:click={move || {
                // 先停止故障，让删除 turn 的 flush 完成值阶段。
                trip.set(false);
                write.remove(row).expect("delete the edited row");
            }}>"Delete"</button>
            <text aria:label="pending edit probe">{probe}</text>
            <text aria:label="pending edit text">{shown}</text>
            <text-input
                aria:label="pending edit editor"
                value={text}
                on:input={move |_value: String| -> () {}}
                on:compositionend={move |_event: CompositionEvent| -> () {
                    trip.set(true);
                    panic!("composition end boom");
                }}
            />
        </view>
    }
}

#[test]
fn a_panicking_composition_end_keeps_an_older_pending_edit() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <OlderPendingEditThenCompositionPanic store={store} row={row} /> }
    })
    .expect("mount the older pending edit host");
    let node = editor_node(&app, "pending edit editor");
    app.focus_node(node).expect("focus the editor");
    app.set_caret_node(node, 5).expect("caret at the end");

    let report = app
        .type_text_node(node, "X")
        .expect("the silent handler keeps the edit pending");
    assert!(
        report.errors().is_empty(),
        "the silent handler reports nothing: {:?}",
        report.errors()
    );
    assert_eq!(
        editor_text(&app, "pending edit editor").as_deref(),
        Some("alphaX"),
        "the uncommitted edit is pending delivery lag"
    );
    assert_eq!(
        store.get(row).expect("the row").text,
        "alpha",
        "the older edit never wrote the model"
    );

    app.compose_start("pending edit editor")
        .expect("start the composition");
    app.compose_update("pending edit editor", "ni")
        .expect("update the preedit");

    let report = app
        .compose_commit("pending edit editor", "你")
        .expect("the panic and the failed flush stay in the turn report");
    assert!(
        report.errors().iter().any(|error| matches!(
            error,
            TurnError::HandlerPanicked(panic) if panic.message() == "composition end boom"
        )),
        "the composition-end panic is reported: {:?}",
        report.errors()
    );
    assert!(
        report.errors().iter().any(|error| matches!(
            error,
            TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                ..
            })
        )),
        "the flush fails before the value stage: {:?}",
        report.errors()
    );
    assert_eq!(
        editor_text(&app, "pending edit editor").as_deref(),
        Some("alphaX"),
        "the unpublished composition commit restores the frame before the attempted commit"
    );

    let report = app
        .click_label("delete pending edit row")
        .expect("the deletion turn completes");
    assert!(
        report.errors().iter().any(|error| matches!(
            error,
            TurnError::FieldFault(ReadFault::FieldMissing(FieldError::MissingRow(missing)))
                if *missing == row
        )),
        "the deleted row is reported as MissingRow: {:?}",
        report.errors()
    );
    assert_eq!(
        text_of(&app, "pending edit text"),
        "alpha",
        "the model keeps the last committed value"
    );
    assert_eq!(
        editor_text(&app, "pending edit editor").as_deref(),
        Some("alphaX"),
        "the abandoned composition dispatch does not pop the older pending edit; it keeps its own delivery lag"
    );
}

/// `on:input` 在同一 turn 里删除被编辑的行：写入发生在派发之后，仍结算编辑。
#[component]
fn SameTurnDeleteEditor(store: RowStore<Note>, row: RowId) -> MountResult<MountPlan> {
    let text = store.field::<String>(row, TEXT);
    let write = store.clone();
    view! {
        <view>
            <text-input
                aria:label="same turn delete editor"
                value={text}
                on:input={move |_value: String| {
                    write.remove(row).expect("delete the edited row");
                }}
            />
        </view>
    }
}

#[test]
fn an_on_input_deletion_settles_the_edit_to_the_last_committed_value() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <SameTurnDeleteEditor store={store} row={row} /> }
    })
    .expect("mount the same-turn delete editor");
    let node = editor_node(&app, "same turn delete editor");
    app.focus_node(node).expect("focus the editor");
    app.set_caret_node(node, 5).expect("caret at the end");

    let report = app
        .type_text_node(node, "X")
        .expect("the edit deletes its own row");
    assert!(
        !report
            .errors()
            .iter()
            .any(|error| matches!(error, TurnError::Reactive(ReactiveError::Context { .. }))),
        "the turn has no handler fault: {:?}",
        report.errors()
    );
    assert!(
        store.get(row).is_none(),
        "the on:input handler deleted the row"
    );
    assert_eq!(
        editor_text(&app, "same turn delete editor").as_deref(),
        Some("alpha"),
        "a handler write after the dispatch settles the edit to the last committed value"
    );
    let storage = app.storage_report();
    assert_eq!(
        storage.pending_row_purges, 0,
        "the deletion in the edit turn is settled by the flush"
    );
    assert_eq!(
        storage.field_write_entries, 0,
        "the deleted row's attempts are purged after the value stage"
    );
}

/// 两个编辑器共享同一字段：卸载一个仍保留尝试条目，全部卸载才回收。
#[component]
fn TwoEditorsOneField(store: RowStore<Note>, row: RowId) -> MountResult<MountPlan> {
    let first = signal(true);
    let second = signal(true);
    let field = store.field::<String>(row, TEXT);
    let first_field = field;
    let second_field = field;
    view! {
        <view>
            <Show when={first}>
                <text-input
                    aria:label="shared first editor"
                    value={first_field}
                    on:input={move |_value: String| {}}
                />
            </Show>
            <Show when={second}>
                <text-input
                    aria:label="shared second editor"
                    value={second_field}
                    on:input={move |_value: String| {}}
                />
            </Show>
            <text aria:label="shared field text">{field}</text>
            <button aria:label="unmount first editor" on:click={move || first.set(false)}>
                "First"
            </button>
            <button aria:label="unmount second editor" on:click={move || second.set(false)}>
                "Second"
            </button>
        </view>
    }
}

#[test]
fn releasing_one_of_two_editors_keeps_the_shared_field_epoch() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <TwoEditorsOneField store={store} row={row} /> }
    })
    .expect("mount the shared editors");
    assert_eq!(
        editor_text(&app, "shared first editor").as_deref(),
        Some("alpha")
    );
    assert_eq!(
        editor_text(&app, "shared second editor").as_deref(),
        Some("alpha")
    );

    store
        .update(row, |note| note.text = String::from("beta"))
        .expect("the remote update");
    app.refresh().expect("the update reaches both editors");
    assert_eq!(
        editor_text(&app, "shared first editor").as_deref(),
        Some("beta")
    );
    assert_eq!(
        editor_text(&app, "shared second editor").as_deref(),
        Some("beta")
    );
    assert_eq!(
        app.storage_report().field_write_entries,
        1,
        "the shared field has one attempt entry"
    );

    app.click_label("unmount first editor")
        .expect("unmount the first editor");
    assert_eq!(
        app.storage_report().field_write_entries,
        1,
        "the surviving editor keeps the attempt entry"
    );
    app.click_label("unmount second editor")
        .expect("unmount the last editor");
    assert_eq!(
        app.storage_report().field_write_entries,
        0,
        "the last editor releases the attempt entry"
    );
    assert_eq!(text_of(&app, "shared field text"), "beta");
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
    let mut app = Runtime::with_clock(FakeClock::new());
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
            [TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                ..
            })]
        ),
        "the failed flush is reported before the value stage: {:?}",
        report.errors()
    );
    assert_eq!(editor_text(&app, "editor 1").as_deref(), Some("alpha"));
    assert_eq!(
        app.storage_report().field_write_entries,
        1,
        "the handler's attempt was applied at step 0 before the flush failed"
    );

    let report = app
        .type_text_node(node, "X")
        .expect("type into the mounted editor");
    assert!(
        report.errors().is_empty(),
        "the retry flush completes: {:?}",
        report.errors()
    );
    assert_eq!(
        app.storage_report().field_write_entries,
        1,
        "the next turn introduces no additional attempt key (map length cannot show a re-advance)"
    );
    assert_eq!(
        editor_text(&app, "editor 1").as_deref(),
        Some("alphaX"),
        "the stale attempt must not settle the edit: delivery lag keeps the typed text"
    );
    assert_eq!(text_of(&app, "trip label"), "tripped");
}

/// turn 1 做两次真实写入（最终值回到原值）后让 flush 在 memo 阶段失败，
/// 提交留到重试。turn 2 编辑同一行并修复 fault；重试的 step 0 必须按字段
/// 重新推进保留的 `ChangeSet.fields`（条目计数无法观察重复推进）。
#[component]
fn RetainedFieldReplayNotes(store: RowStore<Note>, row: RowId) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    let trip = signal(false);
    let sink = signal(0u32);
    let trip_label = memo(move || {
        let tripped = trip.get();
        if tripped {
            // Memo 阶段写 Signal 非法：本轮 flush 在值阶段之前失败。
            sink.set(0);
        }
        format!("trip {tripped}")
    });
    let write = store.clone();
    let heal = trip;
    view! {
        <view>
            <text aria:label="field replay trip">{trip_label}</text>
            <button aria:label="field replay" on:click={move || {
                write
                    .update(row, |note| note.text = String::from("beta"))
                    .expect("the first real write");
                write
                    .update(row, |note| note.text = String::from("alpha"))
                    .expect("the second real write");
                trip.set(true);
            }}>"Replay"</button>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| view! {
                    <text-input
                        aria:label={once(format!("replay editor {}", row.key()))}
                        value={row.field::<String>(TEXT)}
                        on:input={move |_value: String| heal.set(false)}
                    />
                }}
            </For>
        </view>
    }
}

#[test]
fn a_retry_replays_retained_real_field_changes_before_settling_the_edit() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <RetainedFieldReplayNotes store={store} row={row} /> }
    })
    .expect("mount the replay list");
    let node = editor_node(&app, "replay editor 1");
    app.focus_node(node).expect("focus the editor");
    app.set_caret_node(node, 5).expect("caret at the end");

    let report = app
        .click_label("field replay")
        .expect("the flush error is contained in the turn report");
    assert!(
        matches!(
            report.errors(),
            [TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                ..
            })]
        ),
        "the failed flush is reported before the value stage: {:?}",
        report.errors()
    );
    assert_eq!(
        editor_text(&app, "replay editor 1").as_deref(),
        Some("alpha"),
        "the failed flush never delivered the writes to the editor"
    );

    let report = app
        .type_text_node(node, "X")
        .expect("the edit retries the flush");
    assert!(
        report.errors().is_empty(),
        "the healed retry completes: {:?}",
        report.errors()
    );
    assert_eq!(
        editor_text(&app, "replay editor 1").as_deref(),
        Some("alpha"),
        "the retried stale field attempts advance the epoch and settle the edit"
    );
}

/// turn 1 删除被编辑的行并让 flush 在 memo 阶段失败：删除留到重试。
/// turn 2 输入字符并修复 fault；重试必须重放删除行的尝试代数，结算编辑。
#[component]
fn RetainedRemovalReplayNotes(store: RowStore<Note>, row: RowId) -> MountResult<MountPlan> {
    let trip = signal(false);
    let sink = signal(0u32);
    let probe = memo(move || {
        let tripped = trip.get();
        if tripped {
            // Memo 阶段写 Signal 非法：本轮 flush 在值阶段之前失败。
            sink.set(0);
        }
        format!("removal trip {tripped}")
    });
    let text = store.field::<String>(row, TEXT);
    let write = store.clone();
    let heal = trip;
    view! {
        <view>
            <text aria:label="removal replay trip">{probe}</text>
            <button aria:label="removal replay" on:click={move || {
                write.remove(row).expect("delete the edited row");
                trip.set(true);
            }}>"Delete"</button>
            <text-input
                aria:label="removal replay editor"
                value={text}
                on:input={move |_value: String| heal.set(false)}
            />
        </view>
    }
}

#[test]
fn a_retry_replays_a_retained_removal_before_settling_the_edit() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <RetainedRemovalReplayNotes store={store} row={row} /> }
    })
    .expect("mount the removal replay host");
    let node = editor_node(&app, "removal replay editor");
    app.focus_node(node).expect("focus the editor");
    app.set_caret_node(node, 5).expect("caret at the end");

    let report = app
        .click_label("removal replay")
        .expect("the flush error is contained in the turn report");
    assert!(
        matches!(
            report.errors(),
            [TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                ..
            })]
        ),
        "the failed flush is reported before the value stage: {:?}",
        report.errors()
    );
    assert_eq!(
        editor_text(&app, "removal replay editor").as_deref(),
        Some("alpha"),
        "the failed flush never delivered the deletion to the editor"
    );

    let report = app
        .type_text_node(node, "X")
        .expect("the edit retries the flush");
    assert!(
        !report
            .errors()
            .iter()
            .any(|error| matches!(error, TurnError::Reactive(ReactiveError::Context { .. }))),
        "the healed retry has no handler fault: {:?}",
        report.errors()
    );
    assert!(
        store.get(row).is_none(),
        "the deletion committed in the failed turn"
    );
    assert_eq!(
        editor_text(&app, "removal replay editor").as_deref(),
        Some("alpha"),
        "the retried removal advances the attempt epoch and settles the edit"
    );
}

/// turn 在 step 0 之前结束：处理器先做等值写入，再惰性求值一个在 Memo
/// 阶段写 Signal 的 memo。收尾在 `refresh_internal` 之前返回 Context fault，
/// 提交留在日志里；下一个 turn 的 flush 不能在派发快照之后应用这条过期尝试。
#[component]
fn PreStepFaultNotes(store: RowStore<Note>, row: RowId) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    let trip = signal(false);
    let sink = signal(0u32);
    let lazy = memo(move || {
        if trip.get() {
            // 处理器内首次惰性求值运行在 Memo 阶段：这次写入非法，turn
            // 在刷新开始前结束。
            sink.set(0);
        }
        String::from("idle")
    });
    let write = store.clone();
    view! {
        <view>
            <text aria:label="lazy label">{lazy}</text>
            <button aria:label="pre-step fault" on:click={move || {
                write
                    .update(row, |note| note.text = String::from("alpha"))
                    .expect("equal write");
                trip.set(true);
                // 在处理器内触发惰性求值：memo 的 `Signal::set` 让本 turn
                // 没有到达任何 flush 的 step 0。
                let _ = lazy.get();
            }}>"Fault"</button>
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
fn a_turn_aborted_before_step_zero_does_not_settle_the_next_edit() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <PreStepFaultNotes store={store} row={row} /> }
    })
    .expect("mount the note list");
    let node = editor_node(&app, "editor 1");
    app.focus_node(node).expect("focus the editor");
    app.set_caret_node(node, 5).expect("caret at the end");

    let report = app
        .click_label("pre-step fault")
        .expect("the fault is contained in the turn report");
    assert!(
        matches!(
            report.errors(),
            [TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                ..
            })]
        ),
        "the handler fault ends the turn before the flush: {:?}",
        report.errors()
    );
    assert_eq!(editor_text(&app, "editor 1").as_deref(), Some("alpha"));
    assert_eq!(
        app.storage_report().field_write_entries,
        0,
        "no flush reached step 0, so the attempt was not applied yet"
    );

    let report = app
        .type_text_node(node, "X")
        .expect("type into the mounted editor");
    assert!(
        report.errors().is_empty(),
        "the next edit's flush completes: {:?}",
        report.errors()
    );
    assert_eq!(
        editor_text(&app, "editor 1").as_deref(),
        Some("alphaX"),
        "an attempt whose turn ended before step 0 must not settle the next edit"
    );
    assert_eq!(
        app.storage_report().field_write_entries,
        0,
        "the stale attempt is dropped without advancing the field epoch"
    );

    // 正控制：没有它，这条负向用例在 base 上会因缺少尝试机制而平凡通过。
    assert_on_input_equal_write_settles_the_editor();
}

/// 失败的 turn 在 step 0 之前结束时提交留在日志里；只要下一个
/// `begin_turn` 还没发生，普通 `Runtime::refresh()` 仍按当前 turn 落实
/// 这条尝试。随后 turn 的编辑仍保留本地文本：派发快照已经包含它。
#[test]
fn a_refresh_before_the_next_turn_applies_a_leftover_attempt() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <PreStepFaultNotes store={store} row={row} /> }
    })
    .expect("mount the note list");
    let node = editor_node(&app, "editor 1");
    app.focus_node(node).expect("focus the editor");
    app.set_caret_node(node, 5).expect("caret at the end");

    let report = app
        .click_label("pre-step fault")
        .expect("the fault is contained in the turn report");
    assert!(
        matches!(
            report.errors(),
            [TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                ..
            })]
        ),
        "the handler fault ends the turn before the flush: {:?}",
        report.errors()
    );
    assert_eq!(
        app.storage_report().field_write_entries,
        0,
        "no flush reached step 0, so the attempt was not applied yet"
    );

    app.refresh()
        .expect("the refresh still belongs to the recording turn");
    assert_eq!(
        app.storage_report().field_write_entries,
        1,
        "a refresh before the next begin_turn applies the leftover attempt"
    );

    let report = app
        .type_text_node(node, "X")
        .expect("type into the mounted editor");
    assert!(
        report.errors().is_empty(),
        "the edit turn completes: {:?}",
        report.errors()
    );
    assert_eq!(
        editor_text(&app, "editor 1").as_deref(),
        Some("alphaX"),
        "the edit's dispatch snapshot already contains the applied attempt"
    );
    assert_eq!(
        app.storage_report().field_write_entries,
        1,
        "the stale entry is dropped once the next turn begins"
    );
}

/// 安装自己的提交观察者，并在一个 turn 里等值更新共享 Store 的另一个 runtime。
#[component]
fn RemoteEqualWriter(store: RowStore<Note>, row: RowId) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    let write = store.clone();
    view! {
        <view>
            <button aria:label="remote equal" on:click={move || {
                write
                    .update(row, |note| note.text = String::from("alpha"))
                    .expect("equal write");
            }}>"Write"</button>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| view! {
                    <text aria:label={once(format!("remote text {}", row.key()))}>
                        {row.field::<String>(TEXT)}
                    </text>
                }}
            </For>
        </view>
    }
}

/// 只观察共享 Store；`on:input` 不写模型，等值写入只能来自另一个 runtime。
#[component]
fn PassiveEditorNotes(store: RowStore<Note>) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    view! {
        <view>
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
fn another_runtimes_equal_write_does_not_settle_this_runtimes_edit() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));

    let mut writer = Runtime::with_clock(FakeClock::new());
    writer
        .mount({
            let store = store.clone();
            move || view! { <RemoteEqualWriter store={store} row={row} /> }
        })
        .expect("mount the writer runtime");
    assert_eq!(text_of(&writer, "remote text 1"), "alpha");

    // 两个 runtime 同时观察同一个 RowStore：写入者的提交也会进入被观察者
    // 的 PendingChanges，但它不是被观察者当前 turn 的处理器写入。
    let mut editor = Runtime::with_clock(FakeClock::new());
    editor
        .mount({
            let store = store.clone();
            move || view! { <PassiveEditorNotes store={store} /> }
        })
        .expect("mount the observing runtime");
    let node = editor_node(&editor, "editor 1");
    editor.focus_node(node).expect("focus the editor");
    editor.set_caret_node(node, 5).expect("caret at the end");

    writer
        .click_label("remote equal")
        .expect("the equal write commits in the writer's turn");
    assert_eq!(
        editor.storage_report().field_write_entries,
        0,
        "the observing runtime has not applied the other runtime's attempt"
    );
    assert_eq!(editor_text(&editor, "editor 1").as_deref(), Some("alpha"));

    let report = editor
        .type_text_node(node, "X")
        .expect("type into the observing runtime");
    assert!(
        report.errors().is_empty(),
        "the edit turn completes: {:?}",
        report.errors()
    );
    assert_eq!(
        editor_text(&editor, "editor 1").as_deref(),
        Some("alphaX"),
        "another runtime's attempt is not this turn's handler write"
    );
    assert_eq!(
        editor.storage_report().field_write_entries,
        0,
        "the cross-runtime attempt is dropped without advancing the field epoch"
    );

    // 正控制：同一 turn 的处理器写入必须仍能结算本地编辑。
    assert_on_input_equal_write_settles_the_editor();
}

/// flush 内由 memo 计算发起的等值 Store 写入：被模型写入门在 `Phase::Memo`
/// 拦截，既不修改 Store，也不会结算下一个 turn 的编辑。
#[component]
fn FlushWriteNotes(store: RowStore<Note>, row: RowId) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    let trip = signal(false);
    let write = store.clone();
    let probe = memo(move || {
        if trip.get() {
            let err = write
                .update(row, |note| note.text = String::from("alpha"))
                .expect_err("memo-phase RowStore write is rejected by model_write_gate");
            assert_eq!(
                err,
                zenui_runtime::model::StoreError::WriteRejected {
                    operation: "RowStore::update"
                }
            );
        }
        String::from("probe")
    });
    view! {
        <view>
            <text aria:label="probe">{probe}</text>
            <button aria:label="flush write" on:click={move || trip.set(true)}>"Trip"</button>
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
fn a_flush_time_equal_write_does_not_settle_the_following_edit() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <FlushWriteNotes store={store} row={row} /> }
    })
    .expect("mount the note list");
    let node = editor_node(&app, "editor 1");
    app.focus_node(node).expect("focus the editor");
    app.set_caret_node(node, 5).expect("caret at the end");

    let flush_report = app
        .click_label("flush write")
        .expect("the memo write rejection is contained");
    assert_eq!(
        flush_report.errors(),
        [TurnError::Reactive(ReactiveError::Write(
            WriteError::Context {
                operation: "RowStore::update",
                phase: Phase::Memo,
            }
        ))],
        "memo-phase RowStore write reports typed WriteError::Context"
    );
    assert_eq!(
        app.storage_report().field_write_entries,
        0,
        "the rejected in-flush write records no field write attempt"
    );
    assert_eq!(editor_text(&app, "editor 1").as_deref(), Some("alpha"));

    let report = app
        .type_text_node(node, "X")
        .expect("type into the mounted editor");
    assert!(
        report.errors().is_empty(),
        "the edit turn completes: {:?}",
        report.errors()
    );
    assert_eq!(
        editor_text(&app, "editor 1").as_deref(),
        Some("alphaX"),
        "an in-flush equal write from an earlier turn must not settle this edit"
    );
    assert_eq!(
        app.storage_report().field_write_entries,
        0,
        "the stale in-flush attempt is dropped without advancing the field epoch"
    );

    // 正控制：提交日志不再记录 `Commit::updated` 时这里会失败。
    assert_on_input_equal_write_settles_the_editor();
}

/// 在另一个 runtime 里发起一次真实写入；观察者只挂载文本与编辑器。
#[component]
fn RemoteRealWriter(store: RowStore<Note>, row: RowId) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    let write = store.clone();
    view! {
        <view>
            <button aria:label="remote real" on:click={move || {
                write
                    .update(row, |note| note.text = String::from("beta"))
                    .expect("real write");
            }}>"Write"</button>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| view! {
                    <text aria:label={once(format!("remote text {}", row.key()))}>
                        {row.field::<String>(TEXT)}
                    </text>
                }}
            </For>
        </view>
    }
}

/// 观察共享 Store 的文本与编辑器；`on:input` 把输入的完整值写回，便于
/// 发现一次基于过期本地文本的丢失更新。`For` 同时为这个 runtime 安装
/// 提交观察者，直接字段绑定不会安装。
#[component]
fn SharedEditorHost(store: RowStore<Note>) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    let write = store.clone();
    view! {
        <view>
            <button aria:label="noop" on:click={move || {}}>"Noop"</button>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| {
                    let text = row.field::<String>(TEXT);
                    let write = write.clone();
                    let id = row.id();
                    view! {
                        <text aria:label="shared text">{text}</text>
                        <text-input
                            aria:label="shared editor"
                            value={text}
                            on:input={move |value: String| {
                                write
                                    .update(id, |note| note.text = value.clone())
                                    .expect("write the edit");
                            }}
                        />
                    }
                }}
            </For>
        </view>
    }
}

/// 另一个 runtime 的真实写入落在观察者上一个 turn 之后：观察者的下一个
/// turn 只能看到一条过期提交。真实值变化必须越过 turn 归属到达编辑器，
/// 否则编辑器保留过期本地文本，用户的下一次输入会覆盖对方的真实写入。
#[test]
fn a_cross_runtime_real_write_reaches_the_mounted_editor() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));

    let mut writer = Runtime::with_clock(FakeClock::new());
    writer
        .mount({
            let store = store.clone();
            move || view! { <RemoteRealWriter store={store} row={row} /> }
        })
        .expect("mount the writer runtime");
    assert_eq!(text_of(&writer, "remote text 1"), "alpha");

    let mut editor = Runtime::with_clock(FakeClock::new());
    editor
        .mount({
            let store = store.clone();
            move || view! { <SharedEditorHost store={store} /> }
        })
        .expect("mount the observing runtime");
    let node = editor_node(&editor, "shared editor");
    editor.focus_node(node).expect("focus the editor");
    editor.set_caret_node(node, 5).expect("caret at the end");

    // 观察者先走一个 turn：写入者的提交因此归属观察者的更早 turn。
    editor
        .click_label("noop")
        .expect("the observer's first turn");
    writer
        .click_label("remote real")
        .expect("the real write commits in the writer's turn");
    assert_eq!(
        editor_text(&editor, "shared editor").as_deref(),
        Some("alpha"),
        "the observing runtime has not flushed the foreign commit yet"
    );

    editor
        .click_label("noop")
        .expect("the observing turn delivers the real change");
    assert_eq!(
        text_of(&editor, "shared text"),
        "beta",
        "the value binding observes the stale real change"
    );
    assert_eq!(
        editor_text(&editor, "shared editor").as_deref(),
        Some("beta"),
        "the stale real change reaches the editor and settles it to the committed value"
    );
    assert_eq!(
        editor.storage_report().field_write_entries,
        1,
        "the stale real change advances the editor attempt"
    );

    // 下一次编辑基于已结算的提交值；过期本地文本不再覆盖模型。
    let report = editor
        .type_text_node(node, "X")
        .expect("edit the settled editor");
    assert!(
        report.errors().is_empty(),
        "the edit turn completes: {:?}",
        report.errors()
    );
    assert_eq!(
        editor_text(&editor, "shared editor").as_deref(),
        Some("betaX"),
        "the edit extends the committed value, not the stale local text"
    );
    assert_eq!(
        store.get(row).expect("the row").text,
        "betaX",
        "the handler writes the settled text, so the foreign change is not lost"
    );
}

/// 直接写入发生在任何 turn 之外：观察者在一个 turn 的 flush 里才结算它。
/// turn 归属让这条提交显得过期，但真实值变化仍必须到达已挂载编辑器。
#[test]
fn a_direct_update_before_a_turn_reaches_the_mounted_editor() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <SharedEditorHost store={store} /> }
    })
    .expect("mount the observing runtime");
    let node = editor_node(&app, "shared editor");
    app.focus_node(node).expect("focus the editor");
    app.set_caret_node(node, 5).expect("caret at the end");

    store
        .update(row, |note| note.text = String::from("beta"))
        .expect("the out-of-turn update");
    assert_eq!(
        editor_text(&app, "shared editor").as_deref(),
        Some("alpha"),
        "the direct update stays pending until a flush"
    );

    app.click_label("noop")
        .expect("the first turn delivers the out-of-turn update");
    assert_eq!(text_of(&app, "shared text"), "beta");
    assert_eq!(
        editor_text(&app, "shared editor").as_deref(),
        Some("beta"),
        "the stale real commit reaches the editor on the first turn"
    );

    let report = app
        .type_text_node(node, "X")
        .expect("edit the settled editor");
    assert!(
        report.errors().is_empty(),
        "the edit turn completes: {:?}",
        report.errors()
    );
    assert_eq!(
        store.get(row).expect("the row").text,
        "betaX",
        "the edit is based on the committed value"
    );
}

/// turn 之外的直接等值写入只落实一次写尝试：`Runtime::refresh()` 不会
/// 把上一 turn 遗留的本地编辑结算回已提交值。“直接写模型后 refresh 结算”
/// 只对真实值变化成立，等值写入的结算信号属于编辑所在的 turn。
#[test]
fn a_direct_equal_write_and_refresh_keeps_the_leftover_local_text() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <PassiveEditorNotes store={store} /> }
    })
    .expect("mount the passive editor");
    let node = editor_node(&app, "editor 1");
    app.focus_node(node).expect("focus the editor");
    app.set_caret_node(node, 5).expect("caret at the end");

    app.type_text_node(node, "X")
        .expect("the edit lags behind the model");
    assert_eq!(editor_text(&app, "editor 1").as_deref(), Some("alphaX"));

    store
        .update(row, |note| note.text = String::from("alpha"))
        .expect("the out-of-turn equal write");
    app.refresh().expect("the refresh applies the attempt");

    assert_eq!(
        app.storage_report().field_write_entries,
        1,
        "the equal write is recorded as one attempt"
    );
    assert_eq!(
        editor_text(&app, "editor 1").as_deref(),
        Some("alphaX"),
        "an equal write outside the edit's turn does not settle the leftover local text"
    );

    store
        .update(row, |note| note.text = String::from("beta"))
        .expect("the out-of-turn real write");
    app.refresh().expect("the refresh delivers the real change");
    assert_eq!(
        editor_text(&app, "editor 1").as_deref(),
        Some("beta"),
        "a real value change outside a turn still settles the editor on refresh"
    );
}

/// turn 在 step 0 之前结束：处理器先做一次真实写入，再惰性求值一个在
/// Memo 阶段写 Signal 的 memo。收尾在 `refresh_internal` 之前返回 fault，
/// 提交留在日志里；下一个 turn 的 flush 仍必须把真实值变化送到编辑器。
#[component]
fn PreStepRealFaultNotes(store: RowStore<Note>, row: RowId) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    let trip = signal(false);
    let sink = signal(0u32);
    let lazy = memo(move || {
        if trip.get() {
            // 处理器内首次惰性求值运行在 Memo 阶段：这次写入非法，turn
            // 在刷新开始前结束。
            sink.set(0);
        }
        String::from("idle")
    });
    let write = store.clone();
    view! {
        <view>
            <text aria:label="pre-step lazy label">{lazy}</text>
            <button aria:label="pre-step real fault" on:click={move || {
                write
                    .update(row, |note| note.text = String::from("beta"))
                    .expect("real write");
                trip.set(true);
                let _ = lazy.get();
            }}>"Fault"</button>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| view! {
                    <text aria:label={once(format!("pre-step text {}", row.key()))}>
                        {row.field::<String>(TEXT)}
                    </text>
                    <text-input
                        aria:label={once(format!("pre-step editor {}", row.key()))}
                        value={row.field::<String>(TEXT)}
                        on:input={move |_value: String| {}}
                    />
                }}
            </For>
        </view>
    }
}

#[test]
fn a_turn_faulting_before_step_zero_still_delivers_a_real_change() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <PreStepRealFaultNotes store={store} row={row} /> }
    })
    .expect("mount the note list");
    let node = editor_node(&app, "pre-step editor 1");
    app.focus_node(node).expect("focus the editor");
    app.set_caret_node(node, 5).expect("caret at the end");

    let report = app
        .click_label("pre-step real fault")
        .expect("the fault is contained in the turn report");
    assert!(
        matches!(
            report.errors(),
            [TurnError::Reactive(ReactiveError::Context {
                operation: "Signal::set",
                ..
            })]
        ),
        "the handler fault ends the turn before the flush: {:?}",
        report.errors()
    );
    assert_eq!(
        app.storage_report().field_write_entries,
        0,
        "no flush reached step 0, so the attempt was not applied yet"
    );

    let report = app
        .type_text_node(node, "X")
        .expect("type into the mounted editor");
    assert!(
        report.errors().is_empty(),
        "the next edit's flush completes: {:?}",
        report.errors()
    );
    assert_eq!(
        text_of(&app, "pre-step text 1"),
        "beta",
        "the text binding observes the stale real change"
    );
    assert_eq!(
        editor_text(&app, "pre-step editor 1").as_deref(),
        Some("beta"),
        "the stale real change settles the edit to the committed value instead of keeping alphaX"
    );
    assert_eq!(
        store.get(row).expect("the row").text,
        "beta",
        "the handler wrote nothing, so the model keeps the real change"
    );
}

/// flush 内由 memo 计算发起的写入被模型写入门拒绝；turn 之外的真实写入
/// 仍在下一次 turn flush 把新值送到编辑器。
#[component]
fn FlushRealWriteNotes(store: RowStore<Note>, row: RowId) -> MountResult<MountPlan> {
    let rows = store.rows(AllNotes)?;
    let trip = signal(false);
    let write = store.clone();
    let probe = memo(move || {
        if trip.get() {
            let err = write
                .update(row, |note| note.text = String::from("beta"))
                .expect_err("memo-phase RowStore write is rejected by model_write_gate");
            assert_eq!(
                err,
                zenui_runtime::model::StoreError::WriteRejected {
                    operation: "RowStore::update"
                }
            );
        }
        String::from("probe")
    });
    view! {
        <view>
            <text aria:label="flush real probe">{probe}</text>
            <button aria:label="flush real write" on:click={move || trip.set(true)}>"Trip"</button>
            <For each={rows} key={|note: &Note| note.key}>
                {move |row: RowView<Note>| view! {
                    <text-input
                        aria:label={once(format!("flush real editor {}", row.key()))}
                        value={row.field::<String>(TEXT)}
                        on:input={move |_value: String| {}}
                    />
                }}
            </For>
        </view>
    }
}

#[test]
fn a_flush_time_real_write_reaches_the_editor_on_the_next_turn() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <FlushRealWriteNotes store={store} row={row} /> }
    })
    .expect("mount the note list");
    let node = editor_node(&app, "flush real editor 1");
    app.focus_node(node).expect("focus the editor");

    let flush_report = app
        .click_label("flush real write")
        .expect("the memo write rejection is contained");
    assert_eq!(
        flush_report.errors(),
        [TurnError::Reactive(ReactiveError::Write(
            WriteError::Context {
                operation: "RowStore::update",
                phase: Phase::Memo,
            }
        ))],
        "memo-phase RowStore write reports typed WriteError::Context"
    );
    assert_eq!(
        app.storage_report().field_write_entries,
        0,
        "the rejected memo write records no field attempt"
    );
    assert_eq!(
        store.get(row).expect("the row").text,
        "alpha",
        "the rejected memo write does not mutate the model"
    );
    assert_eq!(
        editor_text(&app, "flush real editor 1").as_deref(),
        Some("alpha")
    );

    // turn 之外（例如另一宿主/外部写入）提交的真实变化仍在下一次 turn 抵达编辑器。
    store
        .update(row, |note| note.text = String::from("beta"))
        .expect("out-of-turn real write succeeds");
    app.click_label("flush real write")
        .expect("the second turn settles the pending real write");
    assert_eq!(
        editor_text(&app, "flush real editor 1").as_deref(),
        Some("beta"),
        "the out-of-turn real change reaches the editor on the next turn"
    );
    assert_eq!(
        app.storage_report().field_write_entries,
        1,
        "the real change advances the editor attempt"
    );
    assert_eq!(
        store.get(row).expect("the row").text,
        "beta",
        "the model keeps the real write"
    );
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
    let mut app = Runtime::with_clock(FakeClock::new());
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

/// 同一行同时挂载文本绑定与编辑器；删除后两处 binding 读到同一个
/// `MissingRow`，flush 级去重让 turn 报告恰好一条 typed `FieldFault`。
#[component]
fn MountedDeleteFault(store: RowStore<Note>, row: RowId) -> MountResult<MountPlan> {
    let field = store.field::<String>(row, TEXT);
    view! {
        <view>
            <text aria:label="deleted field">{field}</text>
            <text-input
                aria:label="deleted editor"
                value={field}
                on:input={move |_value: String| {}}
            />
            <button aria:label="deleted noop" on:click={|| {}}>"Noop"</button>
        </view>
    }
}

#[test]
fn a_mounted_generic_field_reports_one_exact_deletion_fault_and_stays_mounted() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <MountedDeleteFault store={store} row={row} /> }
    })
    .expect("mount the fixed bindings");
    let snapshot = app.presentation().expect("snapshot");
    let text = snapshot
        .find_label("deleted field")
        .expect("the text binding")
        .id();
    let editor = snapshot
        .find_label("deleted editor")
        .expect("the editor")
        .id();

    store.remove(row).expect("delete the row");
    for round in 0..2 {
        let report = app
            .click_label("deleted noop")
            .expect("the deletion turn completes");
        assert_eq!(
            report.errors(),
            [TurnError::FieldFault(ReadFault::FieldMissing(
                FieldError::MissingRow(row)
            ))],
            "round {round}: the two bindings share one typed deletion fault"
        );

        let snapshot = app.presentation().expect("snapshot");
        assert_eq!(
            snapshot
                .find_label("deleted field")
                .expect("the text binding")
                .text(),
            "alpha",
            "round {round}: the text binding keeps the last committed value"
        );
        let editor_element = snapshot.find_label("deleted editor").expect("the editor");
        assert_eq!(
            editor_element.text_value(),
            Some("alpha"),
            "round {round}: the committed snapshot keeps the editor value"
        );
        assert_eq!(
            editor_element.id(),
            editor,
            "round {round}: the editor keeps its NodeId"
        );
        assert_eq!(
            app.node_status(editor),
            NodeStatus::Live,
            "round {round}: the editor is still mounted"
        );
        assert_eq!(
            app.node_status(text),
            NodeStatus::Live,
            "round {round}: the text binding is still mounted"
        );
    }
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
    let mut app = Runtime::with_clock(FakeClock::new());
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

/// `on:keydown` 写入同一行的模式；Backspace/Delete 默认编辑随后运行。
#[derive(Clone, Copy, PartialEq, Eq)]
enum KeydownWrite {
    /// 同一字段写回相等值。
    Equal,
    /// 同一字段的真实写入。
    SameField,
    /// 同一行另一字段的真实写入。
    OtherField,
    /// 另一行的真实写入。
    OtherRow,
}

/// 编辑器在 `on:keydown` 中更新 Store：写入发生在 Backspace/Delete
/// 默认编辑派发之前，必须进入这次编辑的派发快照。Signal 在处理器内
/// 同步推进写入代数；通用行尝试也必须这样被派发快照看见。
#[component]
fn KeydownWriteNotes(
    store: RowStore<Note>,
    row: RowId,
    other: RowId,
    write: KeydownWrite,
) -> MountResult<MountPlan> {
    let text = store.field::<String>(row, TEXT);
    let pinned = store.field::<bool>(row, PINNED);
    let pinned_label = memo(move || match pinned.get() {
        Ok(true) => String::from("pinned"),
        Ok(false) => String::from("unpinned"),
        Err(_) => String::from("missing"),
    });
    let write_store = store.clone();
    view! {
        <view>
            <text-input
                aria:label="keydown editor"
                value={text}
                on:keydown={move |event: &mut KeyEvent| {
                    if !matches!(event.key(), Key::Backspace | Key::Delete) {
                        return;
                    }
                    match write {
                        KeydownWrite::Equal => {
                            write_store
                                .update(row, |note| {
                                    let current = note.text.clone();
                                    note.text = current;
                                })
                                .expect("the equal write");
                        }
                        KeydownWrite::SameField => {
                            write_store
                                .update(row, |note| note.text = String::from("beta"))
                                .expect("the same-field write");
                        }
                        KeydownWrite::OtherField => {
                            write_store
                                .update(row, |note| note.pinned = !note.pinned)
                                .expect("the other-field write");
                        }
                        KeydownWrite::OtherRow => {
                            write_store
                                .update(other, |note| note.text = String::from("beta"))
                                .expect("the other-row write");
                        }
                    }
                }}
                on:input={move |_value: String| {}}
            />
            <text aria:label="keydown pinned">{pinned_label}</text>
        </view>
    }
}

fn keydown_write_app(write: KeydownWrite) -> (Runtime, RowStore<Note>, RowId, RowId) {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let other = insert(&store, note(2, "omega"));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <KeydownWriteNotes store={store} row={row} other={other} write={write} /> }
    })
    .expect("mount the keydown editor");
    let node = editor_node(&app, "keydown editor");
    app.focus_node(node).expect("focus the editor");
    (app, store, row, other)
}

#[test]
fn a_pre_dispatch_equal_write_does_not_settle_the_backspace_default() {
    let (mut app, store, row, _other) = keydown_write_app(KeydownWrite::Equal);
    let node = editor_node(&app, "keydown editor");
    app.set_caret_node(node, 5).expect("caret at the end");

    let report = app
        .dispatch_intent(Intent::keydown(node, Key::Backspace, Modifiers::default()))
        .expect("the backspace turn");
    assert!(
        report.errors().is_empty(),
        "the turn completes: {:?}",
        report.errors()
    );

    assert_eq!(
        editor_text(&app, "keydown editor").as_deref(),
        Some("alph"),
        "an equal write recorded before the edit dispatch must not be credited to it"
    );
    assert_eq!(
        store.get(row).expect("the row").text,
        "alpha",
        "the handler wrote the committed value back"
    );
    assert_eq!(
        app.storage_report().field_write_entries,
        1,
        "the pre-dispatch attempt is still recorded exactly once"
    );
}

#[test]
fn a_pre_dispatch_equal_write_does_not_settle_the_delete_default() {
    let (mut app, store, row, _other) = keydown_write_app(KeydownWrite::Equal);
    let node = editor_node(&app, "keydown editor");
    app.set_caret_node(node, 0).expect("caret at the start");

    app.dispatch_intent(Intent::keydown(node, Key::Delete, Modifiers::default()))
        .expect("the delete turn");

    assert_eq!(
        editor_text(&app, "keydown editor").as_deref(),
        Some("lpha"),
        "the Delete default survives an equal write recorded before the dispatch"
    );
    assert_eq!(
        store.get(row).expect("the row").text,
        "alpha",
        "the handler wrote the committed value back, not the default-edited text"
    );
    assert_eq!(
        app.storage_report().field_write_entries,
        1,
        "the pre-dispatch attempt is recorded exactly once"
    );
}

#[test]
fn a_pre_dispatch_same_field_real_write_still_settles_the_editor() {
    let (mut app, store, row, _other) = keydown_write_app(KeydownWrite::SameField);
    let node = editor_node(&app, "keydown editor");
    app.set_caret_node(node, 5).expect("caret at the end");

    app.dispatch_intent(Intent::keydown(node, Key::Backspace, Modifiers::default()))
        .expect("the backspace turn");

    assert_eq!(
        store.get(row).expect("the row").text,
        "beta",
        "the handler's real write is committed"
    );
    assert_eq!(
        editor_text(&app, "keydown editor").as_deref(),
        Some("beta"),
        "a real field change always reaches and settles the editor"
    );
}

#[test]
fn a_pre_dispatch_other_field_write_does_not_settle_the_default_edit() {
    let (mut app, _store, _row, _other) = keydown_write_app(KeydownWrite::OtherField);
    let node = editor_node(&app, "keydown editor");
    app.set_caret_node(node, 5).expect("caret at the end");

    app.dispatch_intent(Intent::keydown(node, Key::Backspace, Modifiers::default()))
        .expect("the backspace turn");

    assert_eq!(
        text_of(&app, "keydown pinned"),
        "pinned",
        "the row-grained attempt still reaches the other field's binding"
    );
    assert_eq!(
        editor_text(&app, "keydown editor").as_deref(),
        Some("alph"),
        "a same-row write recorded before the dispatch must not settle the edit"
    );
    assert_eq!(
        app.storage_report().field_write_entries,
        1,
        "the pre-dispatch row attempt is applied once"
    );
}

#[test]
fn a_pre_dispatch_other_row_write_does_not_settle_the_default_edit() {
    let (mut app, store, _row, other) = keydown_write_app(KeydownWrite::OtherRow);
    let node = editor_node(&app, "keydown editor");
    app.set_caret_node(node, 5).expect("caret at the end");

    app.dispatch_intent(Intent::keydown(node, Key::Backspace, Modifiers::default()))
        .expect("the backspace turn");

    assert_eq!(
        store.get(other).expect("the other row").text,
        "beta",
        "the handler's write to the other row is committed"
    );
    assert_eq!(
        editor_text(&app, "keydown editor").as_deref(),
        Some("alph"),
        "a write to another row is unrelated to this editor"
    );
    assert_eq!(
        app.storage_report().field_write_entries,
        0,
        "the other row has no mounted editor consumer"
    );
}

/// `on:keydown` 在默认编辑之前删除被编辑的行。删除行不是
/// `Commit::updated` 更新尝试：它的字段尝试由 step 0 在派发之后推进，
/// 因此这次默认编辑仍结算到最后已提交值（同一 turn 的删除规则）。
#[component]
fn KeydownDeleteEditor(store: RowStore<Note>, row: RowId) -> MountResult<MountPlan> {
    let text = store.field::<String>(row, TEXT);
    let write = store.clone();
    view! {
        <view>
            <text-input
                aria:label="keydown delete editor"
                value={text}
                on:keydown={move |event: &mut KeyEvent| {
                    if matches!(event.key(), Key::Backspace | Key::Delete) {
                        write.remove(row).expect("delete the edited row");
                    }
                }}
                on:input={move |_value: String| {}}
            />
        </view>
    }
}

#[test]
fn a_pre_dispatch_deletion_still_settles_the_default_edit() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <KeydownDeleteEditor store={store} row={row} /> }
    })
    .expect("mount the keydown delete editor");
    let node = editor_node(&app, "keydown delete editor");
    app.focus_node(node).expect("focus the editor");
    app.set_caret_node(node, 5).expect("caret at the end");

    let report = app
        .dispatch_intent(Intent::keydown(node, Key::Backspace, Modifiers::default()))
        .expect("the keydown turn");
    assert!(
        store.get(row).is_none(),
        "the on:keydown handler deleted the edited row"
    );
    assert_eq!(
        editor_text(&app, "keydown delete editor").as_deref(),
        Some("alpha"),
        "a deletion committed in the edit's own turn settles the default edit"
    );
    assert!(
        report.errors().iter().any(|error| matches!(
            error,
            TurnError::FieldFault(ReadFault::FieldMissing(FieldError::MissingRow(missing)))
                if *missing == row
        )),
        "the retained editor reports the deleted row: {:?}",
        report.errors()
    );
}

/// 外部 Store + 只隐藏编辑器的宿主：Store 在编辑器卸载后仍然存活。
#[component]
fn ExternalStoreEditor(store: RowStore<Note>, row: RowId) -> MountResult<MountPlan> {
    let visible = signal(true);
    let text = store.field::<String>(row, TEXT);
    let write = store.clone();
    view! {
        <view>
            <button aria:label="real write" on:click={move || {
                write
                    .update(row, |note| note.text = String::from("beta"))
                    .expect("real write");
            }}>"Write"</button>
            <button aria:label="hide editor" on:click={move || visible.set(false)}>"Hide"</button>
            <Show when={visible}>
                <text-input
                    aria:label="external editor"
                    value={text}
                    on:input={move |_value: String| {}}
                />
            </Show>
        </view>
    }
}

#[test]
fn unmounting_the_last_editor_releases_the_attempt_entry() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        // 测试持有 Store 句柄：编辑器卸载后 Store 仍然存活，回收只能来自
        // 最后一个消费者边消失，而不是 Store 析构。
        let store = store.clone();
        move || view! { <ExternalStoreEditor store={store} row={row} /> }
    })
    .expect("mount the external store editor");
    assert_eq!(app.storage_report().field_write_entries, 0);
    assert_eq!(app.storage_report().write_epoch_entries, 0);

    app.click_label("real write")
        .expect("the real write commits");
    assert_eq!(
        editor_text(&app, "external editor").as_deref(),
        Some("beta"),
        "the mounted editor observes the real write"
    );
    assert_eq!(
        app.storage_report().field_write_entries,
        1,
        "the mounted editor observes the write attempt"
    );
    assert_eq!(
        app.storage_report().write_epoch_entries,
        1,
        "the real value change records the field epoch"
    );

    app.click_label("hide editor")
        .expect("unmount the editor while the store stays alive");
    let report = app.storage_report();
    assert_eq!(
        report.field_write_entries, 0,
        "the last editor consumer releases the attempt entry while the store is alive"
    );
    assert_eq!(
        report.write_epoch_entries, 1,
        "the field epoch entry is released with the last consumer; only the hide toggle's own Signal entry remains"
    );

    // Store 句柄仍然可读：上面的回收不是因为 Store 被丢弃。
    assert_eq!(
        store.keys(),
        vec![1],
        "the store outlives the unmounted editor"
    );
}

/// 外部 Store + 常驻文本绑定 + 可卸载编辑器：编辑器离开后，字段失效
/// 代数仍服务常驻绑定，只有写尝试条目随最后一个编辑器消费者回收。
#[component]
fn ExternalStoreEditorWithText(store: RowStore<Note>, row: RowId) -> MountResult<MountPlan> {
    let visible = signal(true);
    let text = store.field::<String>(row, TEXT);
    let write = store.clone();
    view! {
        <view>
            <button aria:label="split write" on:click={move || {
                write
                    .update(row, |note| note.text = String::from("beta"))
                    .expect("real write");
            }}>"Write"</button>
            <button aria:label="split hide" on:click={move || visible.set(false)}>"Hide"</button>
            <text aria:label="surviving text">{text}</text>
            <Show when={visible}>
                <text-input
                    aria:label="split editor"
                    value={text}
                    on:input={move |_value: String| {}}
                />
            </Show>
        </view>
    }
}

#[test]
fn unmounting_the_editor_keeps_the_surviving_bindings_field_epoch() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <ExternalStoreEditorWithText store={store} row={row} /> }
    })
    .expect("mount the split host");
    assert_eq!(app.storage_report().field_write_entries, 0);
    assert_eq!(app.storage_report().write_epoch_entries, 0);

    app.click_label("split write")
        .expect("the real write commits");
    assert_eq!(editor_text(&app, "split editor").as_deref(), Some("beta"));
    assert_eq!(text_of(&app, "surviving text"), "beta");
    assert_eq!(
        app.storage_report().field_write_entries,
        1,
        "the editor observes the write attempt"
    );
    assert_eq!(
        app.storage_report().write_epoch_entries,
        1,
        "the real value change records the field epoch"
    );

    app.click_label("split hide")
        .expect("unmount the editor while the text binding stays");
    let report = app.storage_report();
    assert_eq!(
        report.field_write_entries, 0,
        "the last editor consumer releases the attempt entry"
    );
    assert_eq!(
        report.write_epoch_entries, 2,
        "the surviving text binding keeps the field epoch; the hide Signal adds its own"
    );

    store
        .update(row, |note| note.text = String::from("delta"))
        .expect("the later real write");
    app.refresh()
        .expect("the later write reaches the surviving binding");
    assert_eq!(
        text_of(&app, "surviving text"),
        "delta",
        "the retained field epoch still makes the surviving binding re-evaluate"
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

/// 窗口关闭释放最后一个编辑器消费者的字段尝试条目；Store 继续存活。
#[component]
fn WindowEditor(store: RowStore<Note>, row: RowId) -> MountResult<MountPlan> {
    let text = store.field::<String>(row, TEXT);
    let write = store.clone();
    view! {
        <view>
            <button aria:label="window write" on:click={move || {
                write
                    .update(row, |note| note.text = note.text.clone())
                    .expect("equal write");
            }}>"Write"</button>
            <text-input
                aria:label="window editor"
                value={text}
                on:input={move |_value: String| {}}
            />
        </view>
    }
}

#[test]
fn closing_the_last_window_releases_the_editors_field_attempts() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::with_clock(FakeClock::new());
    let window = app
        .open_window("main", {
            let store = store.clone();
            move |_| {
                let store = store.clone();
                view! { <WindowEditor store={store} row={row} /> }
            }
        })
        .expect("open the editor window");
    assert_eq!(app.storage_report().field_write_entries, 0);

    app.click_label("window write")
        .expect("the equal handler write");
    assert_eq!(
        app.storage_report().field_write_entries,
        1,
        "the mounted editor holds one attempt entry"
    );

    app.close_window(window).expect("close the last window");
    assert_eq!(
        app.storage_report().field_write_entries,
        0,
        "closing the window releases the last editor's attempt entry"
    );
    assert_eq!(
        store.get(row).expect("the store survives the window").text,
        "alpha",
        "the model is untouched by the window teardown"
    );
}

/// 受控复选框的 `on:change` 直接提交通用 Store 的字段：提交在 handler 期间
/// 进入 `PendingChanges`（net_commits），字段失效与树提交发生在收尾值阶段。
/// witness 的 Store 腿必须把这次写入算作处理器的可见写入。
#[component]
fn StoreChangeWitness(store: RowStore<Note>, row: RowId) -> MountResult<MountPlan> {
    let text = store.field::<String>(row, TEXT);
    let checked = signal(false);
    let write = store.clone();
    view! {
        <view>
            <text aria:label="field">{text}</text>
            <checkbox
                aria:label="box"
                checked={checked}
                on:change={move |_next: bool| {
                    write
                        .update(row, |note| note.text = String::from("committed"))
                        .expect("commit the field");
                }}
            />
        </view>
    }
}

/// 同一组件的等值写入：提交只带 `updated` 行，净变化为空，不进入 witness。
#[component]
fn StoreEqualChangeWitness(store: RowStore<Note>, row: RowId) -> MountResult<MountPlan> {
    let text = store.field::<String>(row, TEXT);
    let checked = signal(false);
    let write = store.clone();
    view! {
        <view>
            <text aria:label="field">{text}</text>
            <checkbox
                aria:label="box"
                checked={checked}
                on:change={move |_next: bool| {
                    write.update(row, |_note| {}).expect("equal commit");
                }}
            />
        </view>
    }
}

#[test]
fn a_store_commit_from_a_change_handler_is_a_committed_visible_write() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <StoreChangeWitness store={store} row={row} /> }
    })
    .expect("mount the change witness");
    let checkbox = app
        .presentation()
        .expect("snapshot")
        .find_label("box")
        .expect("box")
        .id();
    let revision = app.presentation_revision();

    let report = app.change_node(checkbox, true).expect("change turn");
    assert!(
        report.changed(),
        "a non-empty Store commit is a visible handler write even though the controlled toggle re-aligns"
    );
    assert_eq!(text_of(&app, "field"), "committed");
    assert_eq!(
        app.checked("box"),
        Some(false),
        "the checked binding remains authoritative"
    );
    assert_ne!(
        app.presentation_revision(),
        revision,
        "the committed field change advances the tree revision"
    );
}

#[test]
fn an_equal_store_write_does_not_enter_the_handler_witness() {
    let store = note_store();
    let row = insert(&store, note(1, "alpha"));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount({
        let store = store.clone();
        move || view! { <StoreEqualChangeWitness store={store} row={row} /> }
    })
    .expect("mount the equal change witness");
    let checkbox = app
        .presentation()
        .expect("snapshot")
        .find_label("box")
        .expect("box")
        .id();
    let revision = app.presentation_revision();

    let report = app.change_node(checkbox, true).expect("change turn");
    assert_ne!(
        app.presentation_revision(),
        revision,
        "the local default still commits a revision; the gate must come from the witness"
    );
    assert!(
        !report.changed(),
        "an equal Store write has no net change and is not a visible handler write"
    );
    assert_eq!(text_of(&app, "field"), "alpha");
    assert_eq!(app.checked("box"), Some(false));
}
