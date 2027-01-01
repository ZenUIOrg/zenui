#![allow(unused_braces)]

//! 运行时开发诊断在产生时记录窗口归属。
//!
//! 原生宿主的真实 turn 由 `crates/windows/src/host.rs` 覆盖；这里用 headless
//! Runtime 固定 `show` 挂载与 `close_window` 释放 owner 的归属，并验证显式
//! 排空与刷新报告共享同一条恰好一次交付的队列。

use std::cell::RefCell;
use std::rc::Rc;

use zenui_macro::{component, view};
use zenui_runtime::RuntimeDiagnostic;
use zenui_runtime::model::{FieldDef, FieldId, FilterId, FilterSpec, SchemaBuilder};
use zenui_runtime::prelude::*;

use crate::todo::{TodoFilter, TodoRow, TodoStore};

/// 共享 Store 的 Seed 按钮。
#[component]
fn Seeder(rows: TodoStore) -> MountResult<MountPlan> {
    view! {
        <button
            aria:label="Seed"
            on:click={move || -> Result<(), WriteError> {
                rows.insert_batch((0..1_001).map(|index| format!("r{index}")))?;
                Ok(())
            }}
        >"Seed"</button>
    }
}

/// 共享 Store 上的非窗口化 `For`；挂载 1001 行时超过告警阈值。
#[component]
fn FullList(rows: TodoStore) -> MountResult<MountPlan> {
    let set = {
        let rows = rows.clone();
        memo(move || rows.rows(TodoFilter::All))
    };
    view! {
        <For each={set} store={rows} key={|row: &TodoRow| row.id}>
            {move |row: RowView<TodoRow>| view! {
                <text>{once(format!("Row {}", row.key().raw()))}</text>
            }}
        </For>
    }
}

/// 关闭窗口时 owner cleanup panic。
#[component]
fn PanickingCleanup() -> MountResult<MountPlan> {
    on_cleanup(|| panic!("headless close cleanup boom"));
    view! { <text>"payload"</text> }
}

#[test]
fn a_show_mounts_diagnostics_under_the_shown_window() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let rows = app.setup(TodoStore::new).expect("application setup");
    app.declare_windows(move |catalog| {
        let main_rows = rows.clone();
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            let rows = main_rows.clone();
            view! { <Seeder rows={rows} /> }
        })?;
        let details_rows = rows.clone();
        catalog.window(WindowSpec::new("details"), move |_| {
            let rows = details_rows.clone();
            view! { <FullList rows={rows} /> }
        })?;
        Ok(())
    })
    .expect("declare the windows");
    app.show("main").expect("show the main window");
    app.click_label("Seed").expect("seed a thousand rows");
    assert!(
        app.take_diagnostics().is_empty(),
        "the main window has no For"
    );

    app.show("details").expect("show the details window");
    assert_eq!(
        app.take_diagnostics_with_windows(),
        [(
            Some("details"),
            RuntimeDiagnostic::NonWindowedFor { total_rows: 1_001 }
        )],
        "the show mount attributes the warning to the shown window"
    );
    assert!(
        app.take_diagnostics().is_empty(),
        "the explicit drains share one queue"
    );
}

#[test]
fn distinct_for_nodes_keep_distinct_non_windowed_diagnostics() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let rows = app.setup(TodoStore::new).expect("application setup");
    app.declare_windows(move |catalog| {
        let main_rows = rows.clone();
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            let rows = main_rows.clone();
            view! { <Seeder rows={rows} /> }
        })?;
        let first_rows = rows.clone();
        catalog.window(WindowSpec::new("first"), move |_| {
            let rows = first_rows.clone();
            view! { <FullList rows={rows} /> }
        })?;
        let second_rows = rows.clone();
        catalog.window(WindowSpec::new("second"), move |_| {
            let rows = second_rows.clone();
            view! { <FullList rows={rows} /> }
        })?;
        Ok(())
    })
    .expect("declare the windows");
    app.show("main").expect("show the main window");
    app.click_label("Seed").expect("seed a thousand rows");
    assert!(app.take_diagnostics().is_empty(), "main has no For");

    // 两个不同的 For 节点总行数相同；值去重会在一次排空前合并它们，
    // 让第二个窗口的归属丢失。
    app.show("first").expect("show the first list");
    app.show("second").expect("show the second list");
    assert_eq!(
        app.take_diagnostics_with_windows(),
        [
            (
                Some("first"),
                RuntimeDiagnostic::NonWindowedFor { total_rows: 1_001 }
            ),
            (
                Some("second"),
                RuntimeDiagnostic::NonWindowedFor { total_rows: 1_001 }
            ),
        ],
        "每一条诊断保留自己的窗口归属"
    );
}

/// 点击后启动任务；continuation 在交付批次里向共享 Store 插入 1001 行。
#[component]
fn DeliveringRows(window: WindowCtx, rows: TodoStore) -> MountResult<MountPlan> {
    let set = {
        let rows = rows.clone();
        memo(move || rows.rows(TodoFilter::All))
    };
    let task_rows = rows.clone();
    let scope = window.task_scope();
    view! {
        <view>
            <button aria:label="Seed later" on:click={move || {
                let task_rows = task_rows.clone();
                let _ = scope.spawn(|_| ()).and_then(|task| {
                    task.on_done(move |_| {
                        task_rows
                            .insert_batch((0..1_001).map(|index| format!("r{index}")))
                            .map(|_| ())
                            .map_err(MountError::from)
                    })
                });
            }}>"Seed later"</button>
            <For each={set} store={rows} key={|row: &TodoRow| row.id}>
                {move |row: RowView<TodoRow>| view! {
                    <text>{once(format!("Row {}", row.key().raw()))}</text>
                }}
            </For>
        </view>
    }
}

#[test]
fn a_delivery_batch_diagnostic_drains_without_a_window() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let rows = app.setup(TodoStore::new).expect("application setup");
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |window| {
            let rows = rows.clone();
            view! { <DeliveringRows window={window} rows={rows} /> }
        })
    })
    .expect("declare the window");
    app.show("main").expect("show the window");
    assert!(
        app.take_diagnostics().is_empty(),
        "an empty list mounts cleanly"
    );

    app.click_label("Seed later")
        .expect("start the delivery task");
    app.settle_tasks().expect("deliver the rows");
    assert_eq!(
        app.take_diagnostics_with_windows(),
        [(
            None,
            RuntimeDiagnostic::NonWindowedFor { total_rows: 1_001 }
        )],
        "the delivery refresh has no single window"
    );
}

#[test]
fn identical_cleanup_panics_keep_their_window_attributions() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <PanickingCleanup /> }
        })?;
        catalog.window(WindowSpec::new("second"), |_| {
            view! { <PanickingCleanup /> }
        })?;
        Ok(())
    })
    .expect("declare the windows");
    let main = app.show("main").expect("show the main window");
    let second = app.show("second").expect("show the second window");
    assert!(app.take_diagnostics().is_empty(), "mounting is clean");

    // 两个窗口的 cleanup 抛出同一条消息；值去重不能把第二个窗口的
    // 归属吞掉。
    app.close_window(main).expect("close the main window");
    app.close_window(second).expect("close the second window");
    let diagnostics = app.take_diagnostics_with_windows();
    assert_eq!(
        diagnostics.len(),
        2,
        "one cleanup panic per window: {diagnostics:?}"
    );
    assert!(
        matches!(
            &diagnostics[0],
            (Some("main"), RuntimeDiagnostic::CleanupPanicked(panic))
                if panic.message() == "headless close cleanup boom"
        ),
        "the first panic keeps its window: {diagnostics:?}"
    );
    assert!(
        matches!(
            &diagnostics[1],
            (Some("second"), RuntimeDiagnostic::CleanupPanicked(panic))
                if panic.message() == "headless close cleanup boom"
        ),
        "the identical second panic keeps its window: {diagnostics:?}"
    );
    assert!(
        app.take_diagnostics().is_empty(),
        "the explicit drains share one queue"
    );
}

#[test]
fn take_with_windows_and_the_refresh_report_share_the_queue_exactly_once() {
    let mut app = Runtime::with_clock(FakeClock::new());
    let rows = app.setup(TodoStore::new).expect("application setup");
    app.declare_windows(move |catalog| {
        let main_rows = rows.clone();
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            let rows = main_rows.clone();
            view! { <Seeder rows={rows} /> }
        })?;
        let details_rows = rows.clone();
        catalog.window(WindowSpec::new("details"), move |_| {
            let rows = details_rows.clone();
            view! { <FullList rows={rows} /> }
        })?;
        Ok(())
    })
    .expect("declare the windows");
    app.show("main").expect("show the main window");
    app.click_label("Seed").expect("seed a thousand rows");
    assert!(app.take_diagnostics().is_empty(), "main has no For");

    app.show("details").expect("show the details window");
    assert_eq!(
        app.take_diagnostics_with_windows(),
        [(
            Some("details"),
            RuntimeDiagnostic::NonWindowedFor { total_rows: 1_001 }
        )],
        "the with-windows drain returns the accumulated diagnostics"
    );
    assert!(
        app.refresh()
            .expect("refresh after the drain")
            .diagnostics()
            .is_empty(),
        "the refresh report and the with-windows drain share one queue"
    );
}

#[test]
fn a_close_attributes_cleanup_panics_to_the_closed_window() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <PanickingCleanup /> }
        })
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    assert!(app.take_diagnostics().is_empty(), "mounting is clean");

    app.close_window(window).expect("close the window");
    let diagnostics = app.take_diagnostics_with_windows();
    assert_eq!(diagnostics.len(), 1, "one cleanup panic: {diagnostics:?}");
    match &diagnostics[0] {
        (Some("main"), RuntimeDiagnostic::CleanupPanicked(panic)) => {
            assert_eq!(panic.message(), "headless close cleanup boom");
        }
        other => panic!("unexpected diagnostic: {other:?}"),
    }
    assert!(
        app.take_diagnostics().is_empty(),
        "the explicit drains share one queue"
    );
}

/// 两个 cleanup 抛出不同消息，用于验证同窗口内不同诊断都保留。
#[component]
fn FirstPanickingCleanup() -> MountResult<MountPlan> {
    on_cleanup(|| panic!("first cleanup boom"));
    view! { <text>"first"</text> }
}

#[component]
fn SecondPanickingCleanup() -> MountResult<MountPlan> {
    on_cleanup(|| panic!("second cleanup boom"));
    view! { <text>"second"</text> }
}

#[test]
fn identical_cleanup_panics_in_one_window_are_reported_once() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! {
                <view>
                    <PanickingCleanup />
                    <PanickingCleanup />
                </view>
            }
        })
    })
    .expect("declare the window");
    let main = app.show("main").expect("show the window");
    assert!(app.take_diagnostics().is_empty(), "mounting is clean");

    // 同一窗口的两个 cleanup 抛出同一条消息；同一窗口键下同值只保留一条。
    app.close_window(main).expect("close the window");
    let diagnostics = app.take_diagnostics_with_windows();
    assert_eq!(
        diagnostics.len(),
        1,
        "identical cleanup panics in one window are one entry: {diagnostics:?}"
    );
    assert!(
        matches!(
            &diagnostics[0],
            (Some("main"), RuntimeDiagnostic::CleanupPanicked(panic))
                if panic.message() == "headless close cleanup boom"
        ),
        "the surviving panic keeps the window key: {diagnostics:?}"
    );
    assert!(
        app.take_diagnostics().is_empty(),
        "the explicit drains share one queue"
    );
}

#[test]
fn distinct_cleanup_panics_in_one_window_all_survive() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! {
                <view>
                    <FirstPanickingCleanup />
                    <SecondPanickingCleanup />
                </view>
            }
        })
    })
    .expect("declare the window");
    let main = app.show("main").expect("show the window");
    assert!(app.take_diagnostics().is_empty(), "mounting is clean");

    // 同一个窗口里消息不同的两条诊断不能只按窗口合并；去重键包含值。
    app.close_window(main).expect("close the window");
    let diagnostics = app.take_diagnostics_with_windows();
    assert_eq!(
        diagnostics.len(),
        2,
        "distinct same-window diagnostics all survive: {diagnostics:?}"
    );
    let messages: Vec<&str> = diagnostics
        .iter()
        .filter_map(|(window, diagnostic)| match diagnostic {
            RuntimeDiagnostic::CleanupPanicked(panic) if matches!(window, Some("main")) => {
                Some(panic.message())
            }
            _ => None,
        })
        .collect();
    assert!(
        messages.contains(&"first cleanup boom") && messages.contains(&"second cleanup boom"),
        "both panic messages keep their own entry: {diagnostics:?}"
    );
}

/// 重挂载复用 Signal 槽位；上一次挂载留下的句柄绑在两个文本槽上。
#[component]
fn StaleTextBindings(stale: Rc<RefCell<Option<Signal<String>>>>) -> MountResult<MountPlan> {
    let fresh = signal(String::from("fresh"));
    let previous = stale.borrow_mut().replace(fresh);
    match previous {
        None => view! { <text>"first mount"</text> },
        Some(previous) => view! {
            <view>
                <text>{previous}</text>
                <text>{previous}</text>
            </view>
        },
    }
}

#[test]
fn a_show_mount_stale_read_is_attributed_to_the_shown_window() {
    let stale: Rc<RefCell<Option<Signal<String>>>> = Rc::new(RefCell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let stale = Rc::clone(&stale);
        move |catalog| {
            catalog.window(WindowSpec::new("main").primary(), move |_| {
                let stale = Rc::clone(&stale);
                view! { <StaleTextBindings stale={stale} /> }
            })
        }
    })
    .expect("declare the window");

    let first = app.show("main").expect("show the first mount");
    assert!(
        app.take_diagnostics_with_windows().is_empty(),
        "the first mount has no previous handle"
    );
    app.close_window(first).expect("close the first mount");

    // 第二次挂载复用被释放的槽位；两个旧句柄绑定都读到旧代际，但同一
    // 窗口键下同值只保留一条，且归属是 show 的生命周期窗口。
    app.show("main").expect("remount the payload");
    let diagnostics = app.take_diagnostics_with_windows();
    assert_eq!(
        diagnostics.len(),
        1,
        "the reused slot is reported once per window: {diagnostics:?}"
    );
    assert!(
        matches!(
            &diagnostics[0],
            (Some("main"), RuntimeDiagnostic::StaleSource { .. })
        ),
        "the show mount attributes the stale read to the shown window: {diagnostics:?}"
    );
}

#[test]
fn identical_stale_sources_keep_their_windows() {
    let stale: Rc<RefCell<Option<Signal<String>>>> = Rc::new(RefCell::new(None));
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows({
        let stale = Rc::clone(&stale);
        move |catalog| {
            catalog.window(WindowSpec::new("first").primary(), {
                let stale = Rc::clone(&stale);
                move |_| {
                    let stale = Rc::clone(&stale);
                    view! { <StaleTextBindings stale={stale} /> }
                }
            })?;
            catalog.window(WindowSpec::new("second"), {
                let stale = Rc::clone(&stale);
                move |_| {
                    let stale = Rc::clone(&stale);
                    view! { <StaleTextBindings stale={stale} /> }
                }
            })?;
            Ok(())
        }
    })
    .expect("declare the windows");

    let first = app.show("first").expect("show the first window");
    assert!(
        app.take_diagnostics_with_windows().is_empty(),
        "the first mount has no previous handle"
    );
    app.close_window(first).expect("close the first window");

    // second 复用 first 释放的槽位；first 再次挂载又复用同一槽位。两条
    // 诊断的值相同，但记录时的窗口键不同，都不能被对方吞掉。
    let second = app.show("second").expect("show the second window");
    app.close_window(second).expect("close the second window");
    app.show("first").expect("show the first window again");

    let recorded: Vec<(&'static str, u32)> = app
        .take_diagnostics_with_windows()
        .iter()
        .filter_map(|(window, diagnostic)| match diagnostic {
            RuntimeDiagnostic::StaleSource { slot } => Some(((*window)?, *slot)),
            _ => None,
        })
        .collect();
    assert_eq!(
        recorded.len(),
        2,
        "both windows keep their stale source: {recorded:?}"
    );
    assert_eq!(
        recorded[0].0, "second",
        "the first recorded entry belongs to the second window: {recorded:?}"
    );
    assert_eq!(
        recorded[1].0, "first",
        "the second recorded entry belongs to the first window: {recorded:?}"
    );
    assert_eq!(
        recorded[0].1, recorded[1].1,
        "the two entries report the same reused slot: {recorded:?}"
    );
}

/// 隐式 memo：`value` 的无参数闭包在挂载时降级为 `memo`。
#[component]
fn ImplicitMemoEditor() -> MountResult<MountPlan> {
    let draft = signal(String::from("a"));
    view! {
        <text-input
            aria:label="implicit-memo"
            value={move || draft.get()}
            on:input={move |value: String| draft.set(value)}
        />
    }
}

/// 显式 `memo(...)` 句柄。
#[component]
fn ExplicitMemoEditor() -> MountResult<MountPlan> {
    let draft = signal(String::from("a"));
    let shown = memo(move || draft.get());
    view! {
        <text-input
            aria:label="explicit-memo"
            value={shown}
            on:input={move |value: String| draft.set(value)}
        />
    }
}

/// 普通 Signal 值绑定。
#[component]
fn SignalEditor() -> MountResult<MountPlan> {
    let draft = signal(String::from("a"));
    view! {
        <text-input
            aria:label="signal-value"
            value={draft}
            on:input={move |value: String| draft.set(value)}
        />
    }
}

/// 只读展示的 Memo 值绑定没有 `on:input`，不涉及本地编辑结算。
#[component]
fn MemoValueWithoutInput() -> MountResult<MountPlan> {
    let draft = signal(String::from("a"));
    let shown = memo(move || draft.get());
    view! {
        <text-input
            aria:label="memo-readonly"
            value={shown}
        />
    }
}

/// 两条不同的 Memo 值绑定，用于验证每个挂载的编辑器各记录一次、刷新不重发。
#[component]
fn TwoMemoEditors() -> MountResult<MountPlan> {
    let draft = signal(String::from("a"));
    view! {
        <view>
            <text-input
                aria:label="first-memo"
                value={move || draft.get()}
                on:input={move |value: String| draft.set(value)}
            />
            <text-input
                aria:label="second-memo"
                value={move || draft.get()}
                on:input={move |value: String| draft.set(value)}
            />
        </view>
    }
}

#[test]
fn an_implicit_memo_value_binding_emits_the_signal_diagnostic() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ImplicitMemoEditor /> })
        .expect("mount");
    let input = app
        .presentation()
        .expect("snapshot")
        .find_label("implicit-memo")
        .expect("the input")
        .id();

    let diagnostics = app.take_diagnostics();
    assert_eq!(
        diagnostics,
        [RuntimeDiagnostic::MemoValueBinding { node: input }],
        "the implicit memo value binding is diagnosed at mount"
    );
    let suggestion = diagnostics[0]
        .suggestion()
        .expect("the memo diagnostic names a fix");
    assert!(
        suggestion.contains("Signal<String>"),
        "the diagnostic names the Signal alternative: {suggestion}"
    );
    assert!(
        suggestion.contains("value={draft}") && suggestion.contains("draft.set(value)"),
        "the diagnostic shows the Signal form: {suggestion}"
    );
}

#[test]
fn an_explicit_memo_value_binding_emits_the_signal_diagnostic() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ExplicitMemoEditor /> })
        .expect("mount");
    let input = app
        .presentation()
        .expect("snapshot")
        .find_label("explicit-memo")
        .expect("the input")
        .id();

    assert_eq!(
        app.take_diagnostics(),
        [RuntimeDiagnostic::MemoValueBinding { node: input }],
        "an explicit Memo<String> value binding gets the same diagnostic"
    );
}

#[test]
fn a_signal_value_binding_emits_no_diagnostic() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <SignalEditor /> }).expect("mount");
    assert!(
        app.take_diagnostics().is_empty(),
        "a plain Signal value binding has a write epoch and needs no warning"
    );
}

#[test]
fn a_memo_value_binding_without_input_emits_no_diagnostic() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <MemoValueWithoutInput /> })
        .expect("mount");
    assert!(
        app.take_diagnostics().is_empty(),
        "a Memo value without on:input has no local edit to settle"
    );
}

#[test]
fn memo_value_diagnostics_are_emitted_once_at_mount_and_not_per_refresh() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <TwoMemoEditors /> }).expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let first = snapshot
        .find_label("first-memo")
        .expect("the first input")
        .id();
    let second = snapshot
        .find_label("second-memo")
        .expect("the second input")
        .id();
    assert_eq!(
        app.take_diagnostics(),
        [
            RuntimeDiagnostic::MemoValueBinding { node: first },
            RuntimeDiagnostic::MemoValueBinding { node: second },
        ],
        "each mounted editor emits once at mount, in mount order"
    );

    for _ in 0..3 {
        assert!(
            app.refresh()
                .expect("refresh the mounted tree")
                .diagnostics()
                .is_empty(),
            "the mount-time diagnostic is not re-emitted per flush"
        );
    }
}

/// Memo 依赖上的相等写入不会推进值变化代数。
#[component]
fn MemoEqualWriteEditor() -> MountResult<MountPlan> {
    let draft = signal(String::from("a"));
    let shown = memo(move || draft.get());
    view! {
        <view>
            <text>{shown}</text>
            <text-input
                aria:label="memo-equal"
                value={shown}
                on:input={move |_value: String| draft.set(draft.get())}
            />
        </view>
    }
}

#[test]
fn an_equal_write_cannot_settle_a_memo_backed_editor() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <MemoEqualWriteEditor /> })
        .expect("mount");
    let input = app
        .presentation()
        .expect("snapshot")
        .find_label("memo-equal")
        .expect("the input")
        .id();
    assert_eq!(
        app.refresh().expect("refresh the mount").diagnostics(),
        [RuntimeDiagnostic::MemoValueBinding { node: input }],
        "the diagnostic is observable through the refresh report"
    );
    assert_eq!(app.texts(), ["a"], "the memo starts at the old value");

    app.set_caret_node(input, 1).expect("caret");
    app.insert_text_node(input, "b").expect("edit");
    let snapshot = app.presentation().expect("snapshot");
    let editor = snapshot.find_label("memo-equal").expect("the input");
    assert_eq!(
        editor.text_value(),
        Some("ab"),
        "the equal write to the memo dependency cannot settle the editor"
    );
    assert_eq!(
        app.texts(),
        ["a"],
        "the memo dependency stayed unchanged, so the binding never settled"
    );
    assert!(
        app.take_diagnostics().is_empty(),
        "the binding is diagnosed once at mount, not on each edit"
    );
}

/// 与 [`MemoEqualWriteEditor`] 相同的相等写入，但 `value` 直接绑定 Signal。
#[component]
fn SignalEqualWriteEditor() -> MountResult<MountPlan> {
    let draft = signal(String::from("a"));
    view! {
        <view>
            <text>{draft}</text>
            <text-input
                aria:label="signal-equal"
                value={draft}
                on:input={move |_value: String| draft.set(draft.get())}
            />
        </view>
    }
}

#[test]
fn an_equal_write_settles_a_signal_backed_editor_without_a_diagnostic() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <SignalEqualWriteEditor /> })
        .expect("mount");
    assert!(
        app.take_diagnostics().is_empty(),
        "a Signal needs no warning"
    );
    let input = app
        .presentation()
        .expect("snapshot")
        .find_label("signal-equal")
        .expect("the input")
        .id();

    app.set_caret_node(input, 1).expect("caret");
    app.insert_text_node(input, "b").expect("edit");
    let snapshot = app.presentation().expect("snapshot");
    let editor = snapshot.find_label("signal-equal").expect("the input");
    assert_eq!(
        editor.text_value(),
        Some("a"),
        "a Signal equal write still settles the edit to the committed value"
    );
    assert_eq!(app.texts(), ["a"], "the Signal value never changed");
}

/// 通用行 `Field<String>` 直接绑定 `value`：Field 有写入尝试代数，不是 memo。
#[component]
fn FieldValueEditor(field: Field<String>) -> MountResult<MountPlan> {
    view! {
        <text-input
            aria:label="field-value"
            value={field}
            on:input={move |_value: String| {}}
        />
    }
}

#[derive(Clone, Debug, PartialEq)]
struct DiagnosticNote {
    key: u32,
    text: String,
}

impl Row for DiagnosticNote {
    type Key = u32;

    fn key(&self) -> u32 {
        self.key
    }
}

const DIAGNOSTIC_TEXT: FieldId = FieldId::new(0);
const DIAGNOSTIC_ALL: FilterId = FilterId::new(0);

struct AllDiagnosticNotes;

impl FilterSpec<DiagnosticNote> for AllDiagnosticNotes {
    fn id(&self) -> FilterId {
        DIAGNOSTIC_ALL
    }

    fn watched_fields(&self) -> &'static [FieldId] {
        &[]
    }

    fn matches(&self, _row: &DiagnosticNote) -> bool {
        true
    }
}

#[test]
fn a_field_value_binding_emits_no_memo_diagnostic() {
    let schema = SchemaBuilder::new()
        .field(FieldDef::comparing(
            DIAGNOSTIC_TEXT,
            |row: &DiagnosticNote| &row.text,
        ))
        .filter(AllDiagnosticNotes)
        .build()
        .expect("note schema");
    let store = RowStore::new(schema);
    let row = store
        .insert(DiagnosticNote {
            key: 1,
            text: String::from("a"),
        })
        .expect("insert the note")
        .0;

    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(move || {
        let field = store.field::<String>(row, DIAGNOSTIC_TEXT);
        view! { <FieldValueEditor field={field} /> }
    })
    .expect("mount");
    assert!(
        app.take_diagnostics().is_empty(),
        "a Field value binding has a write epoch and needs no warning"
    );
}

/// `Show` 分支里的 Memo 值绑定，用于验证每次挂载各记录一次。
#[component]
fn ShowRemountedMemoEditor() -> MountResult<MountPlan> {
    let visible = signal(true);
    let draft = signal(String::from("a"));
    view! {
        <view>
            <button aria:label="toggle" on:click={move || visible.set(!visible.get())}>
                "Toggle"
            </button>
            <Show when={visible}>
                <text-input
                    aria:label="remounted-memo"
                    value={move || draft.get()}
                    on:input={move |value: String| draft.set(value)}
                />
            </Show>
        </view>
    }
}

#[test]
fn a_show_remount_reports_one_memo_value_diagnostic_per_mount() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.mount(|| view! { <ShowRemountedMemoEditor /> })
        .expect("mount");
    let first = app
        .presentation()
        .expect("snapshot")
        .find_label("remounted-memo")
        .expect("the input")
        .id();
    assert_eq!(
        app.take_diagnostics(),
        [RuntimeDiagnostic::MemoValueBinding { node: first }],
        "the first mount emits one diagnostic"
    );
    assert!(
        app.refresh()
            .expect("refresh the mounted tree")
            .diagnostics()
            .is_empty(),
        "a refresh does not re-emit the mount-time diagnostic"
    );

    app.click_label("toggle").expect("hide the branch");
    assert!(
        app.presentation()
            .expect("snapshot")
            .find_label("remounted-memo")
            .is_none(),
        "the branch is unmounted"
    );
    assert!(
        app.take_diagnostics().is_empty(),
        "unmounting the branch emits no diagnostic"
    );

    app.click_label("toggle").expect("show the branch again");
    let second = app
        .presentation()
        .expect("snapshot")
        .find_label("remounted-memo")
        .expect("the remounted input")
        .id();
    assert_ne!(second, first, "the remount gets a fresh NodeId");
    assert_eq!(
        app.take_diagnostics(),
        [RuntimeDiagnostic::MemoValueBinding { node: second }],
        "the remount emits its own diagnostic once"
    );
}

/// `Display` 是面向宿主的稳定英文消息：每个变体自包含，`MemoValueBinding`
/// 的修复建议与 `suggestion()` 共用同一来源。
#[test]
fn every_variant_displays_a_self_contained_developer_message() {
    let mut app = Runtime::with_clock(FakeClock::new());
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            view! { <button aria:label="display-anchor">"display"</button> }
        })?;
        Ok(())
    })
    .expect("declare the window");
    let window = app.show("main").expect("show the window");
    let activation = window.activation_id();
    let node = app
        .presentation()
        .expect("snapshot")
        .find_label("display-anchor")
        .expect("the labeled button")
        .id();
    let memo = RuntimeDiagnostic::MemoValueBinding { node };

    let cases = [
        (
            RuntimeDiagnostic::NonWindowedFor { total_rows: 1_001 },
            String::from(
                "For mounted 1001 rows without a declared row-height; every row is mounted \
                 eagerly (the warning threshold is 1000)",
            ),
        ),
        (
            RuntimeDiagnostic::StaleSource { slot: 7 },
            String::from("a stale Signal/Memo handle read reused slot 7; the read was rejected"),
        ),
        (
            RuntimeDiagnostic::CleanupPanicked(PanicInfo::new("cleanup boom")),
            String::from("cleanup panicked: user code panicked: cleanup boom"),
        ),
        (
            RuntimeDiagnostic::WindowRequestFailed(WindowError::Hidden),
            String::from("window request failed: the window is hidden"),
        ),
        (
            RuntimeDiagnostic::CloseConfirmationNotShown {
                window: activation,
                key: String::from("main"),
            },
            format!(
                "window main kept close request {activation:?} without a visible confirmation \
                 window"
            ),
        ),
        (
            memo.clone(),
            format!(
                "text-input `value` binding for {node:?} is a Memo while the element also declares \
                 `on:input`; {}",
                memo.suggestion().expect("the memo diagnostic names a fix")
            ),
        ),
    ];

    for (diagnostic, expected) in cases {
        assert_eq!(
            diagnostic.to_string(),
            expected,
            "the display text is stable and self-contained: {diagnostic:?}"
        );
    }
    assert_eq!(
        memo.suggestion(),
        Some(
            "bind `value` to a Signal<String> instead: `value={draft}` with \
             `on:input={move |value: String| draft.set(value)}`"
        ),
        "the structured suggestion keeps its exact text"
    );
    assert_eq!(
        RuntimeDiagnostic::StaleSource { slot: 7 }.suggestion(),
        None,
        "diagnostics without a fixed fix have no suggestion"
    );
    assert!(
        !RuntimeDiagnostic::StaleSource { slot: 7 }
            .to_string()
            .contains("instead"),
        "Display does not invent a suggestion"
    );
}
