//! 数据页面：基础表格、数据列表、截断、数值与状态徽标。

use std::cell::RefCell;

use zenui::model::Store;
use zenui::prelude::*;
use zenui::style::TextAlign;
use zenui::ui::{
    ScrollView, ScrollViewOptions, ScrollViewScrollbar, Table, TableColumn, TableOptions, TableRow,
    TableRowKey, TableSelection, TableStore,
};

thread_local! {
    /// 可见 gallery 的演示行 Store；在打开窗口前准备，由页面挂载时读取。
    static DEMO_STORE: RefCell<Option<TableStore>> = const { RefCell::new(None) };
}

/// 可见 gallery 的数据页：从已经准备好的演示 Store 读取句柄。
///
/// 页面切换使用 `Show` 工厂，工厂必须可重复调用；Store 不是 `Copy`，因此
/// 不能作为组件 prop 穿过工厂。演示 Store 在挂载前写入线程局部槽位，页面
/// 挂载时只读取句柄。
#[component]
pub(crate) fn DataPageHost() -> MountResult<MountPlan> {
    let store = DEMO_STORE
        .with(|slot| slot.borrow().clone())
        .ok_or(MountError::Component(
            "the gallery data store is not prepared",
        ))?;
    view! { <DataPage store={store} /> }
}

/// 准备可见 gallery 的演示 Store；必须在结构 staging 之外调用。
pub(crate) fn prepare_demo_store() {
    let store = sample_table_store();
    DEMO_STORE.with(|slot| *slot.borrow_mut() = Some(store));
}

/// 表格、数据列表、截断与状态徽标。
#[component]
pub(crate) fn DataPage(store: TableStore) -> MountResult<MountPlan> {
    let selected = TableSelection::from(vec![TableRowKey::new(1), TableRowKey::new(3)]);
    view! {
        <view role="main" class="flex-col gap-4 p-6 bg-surface">
            <text class="text-xl font-bold">"Data"</text>
            <text class="text-sm text-muted">
                "Table roles, aligned numerics, row lists, truncation and status badges."
            </text>
            <Table
                store={store}
                columns={vec![
                    TableColumn::new("invoice", "Invoice")
                        .width(px(140.0))
                        .row_header(true),
                    TableColumn::new("customer", "Customer"),
                    TableColumn::new("status", "Status"),
                    TableColumn::new("total", "Total")
                        .width(px(120.0))
                        .align(TextAlign::End),
                ]}
                selected={selected}
                label="Recent invoices"
                options={TableOptions::new()
                    .multiple(true)
                    .body_max_height(em(14.0))}
                on_select={move |_keys: Vec<TableRowKey>| {}}
                on_row_activate={move |_key: TableRowKey| {}}
            />
            <view class="flex-row gap-6">
                <view role="list" label="Recent activity" class="flex-col gap-1" style:width={once(px(420.0))}>
                    <text class="text-xs text-muted">"Activity list"</text>
                    <view class="flex-row justify-between items-center p-2 bg-control rounded-sm">
                        <text class="text-sm">"Deploy succeeded"</text>
                        <text class="text-xs text-muted">"2 minutes ago"</text>
                    </view>
                    <view class="flex-row justify-between items-center p-2 bg-control rounded-sm">
                        <text class="text-sm">"Schema migrated"</text>
                        <text class="text-xs text-muted">"1 hour ago"</text>
                    </view>
                    <view class="flex-row justify-between items-center p-2 bg-control rounded-sm">
                        <text class="text-sm">"Invite accepted"</text>
                        <text class="text-xs text-muted">"Yesterday"</text>
                    </view>
                </view>
                <view class="flex-col gap-2" style:width={once(px(280.0))}>
                    <text class="text-xs text-muted">"Truncation"</text>
                    <text class="truncate text-sm">"A single line that is far too long for the column and ends with an ellipsis"</text>
                    <text class="line-clamp-2 text-sm">"Two lines are allowed here, and the remainder is clipped with an ellipsis once the second line is full."</text>
                    <text class="break-all text-sm">"averylongunbrokenidentifierthatexceedstheavailablewidth"</text>
                </view>
            </view>
            <view class="flex-col gap-2" style:width={once(px(420.0))}>
                <text class="text-xs text-muted">"Scroll viewport"</text>
                <ScrollView
                    label="Scrollable activity"
                    options={ScrollViewOptions::default()
                        .height(px(120.0))
                        .scrollbar(ScrollViewScrollbar::Thin)}
                >
                    <view class="flex-col gap-0">
                        <view class="flex-row items-center justify-between px-2 bg-control" style:height={once(px(26.0))}>
                            <text class="text-sm">"Worker restarted"</text>
                            <text class="text-xs text-muted">"09:12"</text>
                        </view>
                        <view class="flex-row items-center justify-between px-2" style:height={once(px(26.0))}>
                            <text class="text-sm">"Cache warmed"</text>
                            <text class="text-xs text-muted">"09:10"</text>
                        </view>
                        <view class="flex-row items-center justify-between px-2 bg-control" style:height={once(px(26.0))}>
                            <text class="text-sm">"Index rebuilt"</text>
                            <text class="text-xs text-muted">"09:04"</text>
                        </view>
                        <view class="flex-row items-center justify-between px-2" style:height={once(px(26.0))}>
                            <text class="text-sm">"Backup verified"</text>
                            <text class="text-xs text-muted">"08:58"</text>
                        </view>
                        <view class="flex-row items-center justify-between px-2 bg-control" style:height={once(px(26.0))}>
                            <text class="text-sm">"Deploy promoted"</text>
                            <text class="text-xs text-muted">"08:47"</text>
                        </view>
                        <view class="flex-row items-center justify-between px-2" style:height={once(px(26.0))}>
                            <text class="text-sm">"Schema migrated"</text>
                            <text class="text-xs text-muted">"08:31"</text>
                        </view>
                        <view class="flex-row items-center justify-between px-2 bg-control" style:height={once(px(26.0))}>
                            <text class="text-sm">"Invite accepted"</text>
                            <text class="text-xs text-muted">"08:22"</text>
                        </view>
                        <view class="flex-row items-center justify-between px-2" style:height={once(px(26.0))}>
                            <text class="text-sm">"Session expired"</text>
                            <text class="text-xs text-muted">"08:05"</text>
                        </view>
                    </view>
                </ScrollView>
            </view>
            <view class="flex-row gap-3 items-center">
                <text class="text-xs text-muted">"Badges"</text>
                <Badge label="Paid" tone="accent" />
                <Badge label="Pending" tone="muted" />
                <Badge label="Overdue" tone="danger" />
                <text class="text-sm">"Count: 3"</text>
                <text class="text-sm">"Rate: 12.5%"</text>
            </view>
        </view>
    }
}

/// 构造数据页面的演示行 Store；可见 gallery 与离屏黄金共用同一份数据。
///
/// 行数超过正文视口，页面因此在离屏矩阵中同时覆盖表头固定、窗口化行、
/// 斑马纹、选中行与禁用行。调用方必须在结构 staging 之外写入 Store；页面
/// 挂载入口与可见 gallery 外壳都在挂载前准备好数据。
pub(crate) fn sample_table_store() -> TableStore {
    let store = Store::new(TableRow::schema());
    let rows = [
        ("INV-1042", "Northwind", "Paid", "1,248.00"),
        ("INV-1043", "Contoso", "Pending", "86.50"),
        ("INV-1044", "Fabrikam", "Overdue", "12,500.00"),
        ("INV-1045", "Adventure Works", "Paid", "640.00"),
        ("INV-1046", "Tailspin", "Pending", "2,340.75"),
        ("INV-1047", "Woodgrove", "Paid", "98.00"),
        ("INV-1048", "Proseware", "Overdue", "4,120.00"),
        ("INV-1049", "Lucerne", "Paid", "720.50"),
        ("INV-1050", "Blue Yonder", "Pending", "310.25"),
        ("INV-1051", "Wingtip", "Paid", "1,980.00"),
        ("INV-1052", "Trey Research", "Overdue", "56.00"),
        ("INV-1053", "Litware", "Pending", "7,400.00"),
    ];
    for (index, (invoice, customer, status, total)) in rows.into_iter().enumerate() {
        let row = TableRow::new(index as u64, [invoice, customer, status, total]);
        let row = if index == 4 { row.disabled(true) } else { row };
        store.insert(row).expect("gallery table rows are unique");
    }
    store
}

/// 一个小状态徽标；`tone` 选择强调、中性或危险底色。
#[component]
fn Badge(label: &'static str, tone: &'static str) -> MountResult<MountPlan> {
    match tone {
        "accent" => view! {
            <view class="px-2 py-1 bg-accent text-inverse rounded-full">
                <text class="text-xs font-medium">{label}</text>
            </view>
        },
        "danger" => view! {
            <view class="px-2 py-1 bg-danger text-inverse rounded-full">
                <text class="text-xs font-medium">{label}</text>
            </view>
        },
        _ => view! {
            <view class="px-2 py-1 bg-control rounded-full">
                <text class="text-xs font-medium">{label}</text>
            </view>
        },
    }
}
