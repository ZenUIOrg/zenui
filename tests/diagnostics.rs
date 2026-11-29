#![allow(unused_braces)]

//! #405：运行时开发诊断在产生时记录窗口归属。
//!
//! 原生宿主的真实 turn 由 `crates/windows/src/host.rs` 覆盖；这里用 headless
//! Runtime 固定 `show` 挂载与 `close_window` 释放 owner 的归属，并验证显式
//! 排空与刷新报告共享同一条恰好一次交付的队列。

use std::cell::RefCell;
use std::rc::Rc;

use zenui::RuntimeDiagnostic;
use zenui::prelude::*;

/// 共享 Store 的 Seed 按钮。
#[component]
fn Seeder(rows: Store) -> MountResult<MountPlan> {
    view! {
        <button
            aria:label="Seed"
            on:click={move || -> Result<(), WriteError> {
                let mut transaction = Transaction::new();
                for index in 0..1_001 {
                    transaction = transaction.write(rows.insert(format!("r{index}")));
                }
                transaction.finish()
            }}
        >"Seed"</button>
    }
}

/// 共享 Store 上的非窗口化 `For`；挂载 1001 行时超过告警阈值。
#[component]
fn FullList(rows: Store) -> MountResult<MountPlan> {
    let set = memo(move || rows.rows(Filter::All));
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
    let mut app = Runtime::new();
    let rows = app.setup(Store::new).expect("application setup");
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            view! { <Seeder rows={rows} /> }
        })?;
        catalog.window(WindowSpec::new("details"), move |_| {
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
    let mut app = Runtime::new();
    let rows = app.setup(Store::new).expect("application setup");
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            view! { <Seeder rows={rows} /> }
        })?;
        catalog.window(WindowSpec::new("first"), move |_| {
            view! { <FullList rows={rows} /> }
        })?;
        catalog.window(WindowSpec::new("second"), move |_| {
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
fn DeliveringRows(window: WindowCtx, rows: Store) -> MountResult<MountPlan> {
    let set = memo(move || rows.rows(Filter::All));
    let scope = window.task_scope();
    view! {
        <view>
            <button aria:label="Seed later" on:click={move || {
                let _ = scope.spawn(|_| ()).and_then(|task| {
                    task.on_done(move |_| {
                        let mut transaction = Transaction::new();
                        for index in 0..1_001 {
                            transaction = transaction.write(rows.insert(format!("r{index}")));
                        }
                        transaction.finish().map_err(MountError::from)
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
    let mut app = Runtime::new();
    let rows = app.setup(Store::new).expect("application setup");
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |window| {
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
    let mut app = Runtime::new();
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
    let mut app = Runtime::new();
    let rows = app.setup(Store::new).expect("application setup");
    app.declare_windows(move |catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| {
            view! { <Seeder rows={rows} /> }
        })?;
        catalog.window(WindowSpec::new("details"), move |_| {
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
    let mut app = Runtime::new();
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
    let mut app = Runtime::new();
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
    let mut app = Runtime::new();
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
    let mut app = Runtime::new();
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
    let mut app = Runtime::new();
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
