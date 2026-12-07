//! 探针组件：只使用公共 `view!` 语义，让 harness 断言已提交的 provider 表面。
//!
//! 每个组件把处理器调用次数记录到 `&'static` 状态里；测试线程读取这些计数，
//! 证明 pattern 动作恰好派发一次，而不是 provider 或客户端伪造状态。

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use zenui_macro::{component, view};
use zenui_runtime::prelude::*;
use zenui_ui::{
    DataGrid, DataGridOptions, DataGridSort, TableColumn, TableRow, TableRowKey, TableSelection,
    TableStore,
};

/// Invoke/Toggle/Value/Selection 探针的共享状态。
#[derive(Default)]
pub struct PatternState {
    pub clicks: AtomicUsize,
    pub locked_clicks: AtomicUsize,
    pub changes: AtomicUsize,
    pub inputs: Mutex<Vec<String>>,
}

/// 事件探针的共享状态；`barrier` 只用于证明队列已排空。
#[derive(Default)]
pub struct EventState {
    pub toggles: AtomicUsize,
}

#[component]
pub fn PatternsProbe(state: &'static PatternState) -> MountResult<MountPlan> {
    let checked = signal(false);
    let value = signal(String::from("seed"));
    let alpha = signal(true);
    let beta = signal(false);
    view! {
        <view role="main">
            <button aria:label="Act" on:click={move || {
                state.clicks.fetch_add(1, Ordering::SeqCst);
            }}>"Act"</button>
            <button aria:label="Locked" disabled={true} on:click={move || {
                state.locked_clicks.fetch_add(1, Ordering::SeqCst);
            }}>"Locked"</button>
            <checkbox
                id="flag"
                aria:label="Flag"
                checked={checked}
                on:change={move |next: bool| {
                    state.changes.fetch_add(1, Ordering::SeqCst);
                    checked.set(next);
                }}
            />
            <text-input
                id="note"
                aria:label="Note"
                value={value}
                on:input={move |next: String| {
                    state.inputs.lock().expect("inputs").push(next.clone());
                    value.set(next);
                }}
            />
            <text aria:label="Caption">"Caption"</text>
            <view role="list" aria:label="Choices">
                <view
                    role="listitem"
                    aria:label="Alpha"
                    selected={alpha}
                    on:change={move |next: bool| {
                        alpha.set(next);
                        if next {
                            beta.set(false);
                        }
                    }}
                />
                <view
                    role="listitem"
                    aria:label="Beta"
                    selected={beta}
                    on:change={move |next: bool| {
                        beta.set(next);
                        if next {
                            alpha.set(false);
                        }
                    }}
                />
            </view>
        </view>
    }
}

/// 多行编辑器探针：固定高度的内部视口与整段 TextPattern 文档。
///
/// 用显式高度而不是 `rows`，窗口根不作为滚动容器，最终只有编辑器自己的
/// 视口可滚动；`ScrollPattern` 因此必须落在 `text-input` 节点上。
#[component]
pub fn MultilineProbe() -> MountResult<MountPlan> {
    let notes = signal(String::from("line1\nline2\nline3\nline4\nline5\nline6"));
    let help = element_ref();
    view! {
        <view role="main">
            <view class="flex-col gap-2">
                <text ref={help} class="text-xs">"Shared with the team."</text>
                <text-input
                    id="notes"
                    aria:label="Notes"
                    described-by={help}
                    required={true}
                    invalid={true}
                    value={notes}
                    multiline={true}
                    style:height={once(px(52.0))}
                    on:input={move |next: String| notes.set(next)}
                />
                <text-input
                    id="locked-notes"
                    aria:label="Locked notes"
                    value="read only\ntext"
                    multiline={true}
                    read-only={true}
                    style:height={once(px(52.0))}
                />
            </view>
        </view>
    }
}

#[component]
pub fn ScrollProbe() -> MountResult<MountPlan> {
    view! {
        <view role="main">
            <view style:height={once(px(1000.0))}>
                <view style:height={once(px(30.0))}>
                    <text aria:label="Top row">"Top row"</text>
                </view>
                <view style:height={once(px(940.0))} />
                <view style:height={once(px(30.0))}>
                    <text aria:label="Bottom row">"Bottom row"</text>
                </view>
            </view>
        </view>
    }
}

/// 数据网格探针：真实 provider 上的 Grid、TableItem、Selection、Scroll 与
/// 排序列头的 ItemStatus。挂载时带一个初始排序和一个已选行，客户端无需驱动
/// 输入即可读取这些已提交语义。
#[component]
pub fn DataGridProbe() -> MountResult<MountPlan> {
    let store = TableStore::new(TableRow::schema());
    for (key, name, team, score) in [
        (0_u64, "Alpha", "Blue", "30"),
        (1, "Beta", "Green", "10"),
        (2, "Gamma", "Red", "20"),
    ] {
        store
            .insert(TableRow::new(
                key,
                [name.to_owned(), team.to_owned(), score.to_owned()],
            ))
            .expect("insert a data grid row");
    }
    let columns = vec![
        TableColumn::new("name", "Name")
            .width(px(100.0))
            .row_header(true)
            .sortable(true),
        TableColumn::new("team", "Team").width(px(90.0)),
        TableColumn::new("score", "Score")
            .width(px(80.0))
            .sortable(true),
    ];
    view! {
        <view role="main">
            <DataGrid
                store={store}
                columns={columns}
                selected={TableSelection::from(vec![1_u64])}
                label="Orders"
                options={DataGridOptions::new()
                    .sort(DataGridSort::ascending("score"))
                    .body_max_height(px(80.0))}
                on_select={move |_keys: Vec<TableRowKey>, _| {}}
                on_row_activate={move |_key: TableRowKey| {}}
            />
        </view>
    }
}

#[component]
pub fn EventsProbe(state: &'static EventState) -> MountResult<MountPlan> {
    let visible = signal(false);
    let flavor = signal(false);
    let comment = signal(String::from("initial"));
    let first = signal(true);
    let second = signal(false);
    view! {
        <view role="main">
            <button aria:label="Toggle child" on:click={move || {
                state.toggles.fetch_add(1, Ordering::SeqCst);
                visible.set(!visible.get());
            }}>"Toggle child"</button>
            <Show when={memo(move || visible.get())}>
                <text aria:label="Ephemeral">"Ephemeral"</text>
            </Show>
            <checkbox
                aria:label="Flavor"
                checked={flavor}
                on:change={move |next: bool| flavor.set(next)}
            />
            <text-input
                aria:label="Comment"
                value={comment}
                on:input={move |next: String| comment.set(next)}
            />
            <view role="list" aria:label="Letters">
                <view
                    role="listitem"
                    aria:label="First"
                    selected={first}
                    on:change={move |next: bool| {
                        first.set(next);
                        if next {
                            second.set(false);
                        }
                    }}
                />
                <view
                    role="listitem"
                    aria:label="Second"
                    selected={second}
                    on:change={move |next: bool| {
                        second.set(next);
                        if next {
                            first.set(false);
                        }
                    }}
                />
            </view>
        </view>
    }
}
