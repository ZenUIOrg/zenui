#![allow(unused_braces)]

//! #405：运行时开发诊断在产生时记录窗口归属。
//!
//! 原生宿主的真实 turn 由 `crates/windows/src/host.rs` 覆盖；这里用 headless
//! Runtime 固定 `show` 挂载与 `close_window` 释放 owner 的归属，并验证显式
//! 排空与刷新报告共享同一条恰好一次交付的队列。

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
