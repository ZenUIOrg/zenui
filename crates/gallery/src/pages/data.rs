//! 数据页面：表格、数据列表、截断、数值与状态徽标。

use zenui::prelude::*;
use zenui::ui::{ScrollView, ScrollViewOptions, ScrollViewScrollbar};

/// 表格、数据列表、截断与状态徽标。
#[component]
pub(crate) fn DataPage() -> MountResult<MountPlan> {
    view! {
        <view role="main" class="flex-col gap-4 p-6 bg-surface">
            <text class="text-xl font-bold">"Data"</text>
            <text class="text-sm text-muted">
                "Table roles, aligned numerics, row lists, truncation and status badges."
            </text>
            <view role="table" label="Recent invoices" class="flex-col gap-1">
                <view role="row" class="grid grid-cols-4 gap-1 p-2 bg-control rounded-sm">
                    <view role="columnheader" class="p-1">
                        <text class="text-xs font-semibold">"Invoice"</text>
                    </view>
                    <view role="columnheader" class="p-1">
                        <text class="text-xs font-semibold">"Customer"</text>
                    </view>
                    <view role="columnheader" class="p-1">
                        <text class="text-xs font-semibold">"Status"</text>
                    </view>
                    <view role="columnheader" class="p-1">
                        <text class="text-xs font-semibold">"Total"</text>
                    </view>
                </view>
                <view role="row" class="grid grid-cols-4 gap-1 p-2 border-b">
                    <view role="rowheader" class="p-1">
                        <text class="text-sm font-medium">"INV-1042"</text>
                    </view>
                    <view role="cell" class="p-1">
                        <text class="text-sm">"Northwind"</text>
                    </view>
                    <view role="cell" class="p-1">
                        <Badge label="Paid" tone="accent" />
                    </view>
                    <view role="cell" class="p-1">
                        <text class="text-sm">"1,248.00"</text>
                    </view>
                </view>
                <view role="row" class="grid grid-cols-4 gap-1 p-2 border-b">
                    <view role="rowheader" class="p-1">
                        <text class="text-sm font-medium">"INV-1043"</text>
                    </view>
                    <view role="cell" class="p-1">
                        <text class="text-sm">"Contoso"</text>
                    </view>
                    <view role="cell" class="p-1">
                        <Badge label="Pending" tone="muted" />
                    </view>
                    <view role="cell" class="p-1">
                        <text class="text-sm">"86.50"</text>
                    </view>
                </view>
                <view role="row" class="grid grid-cols-4 gap-1 p-2">
                    <view role="rowheader" class="p-1">
                        <text class="text-sm font-medium">"INV-1044"</text>
                    </view>
                    <view role="cell" class="p-1">
                        <text class="text-sm">"Fabrikam"</text>
                    </view>
                    <view role="cell" class="p-1">
                        <Badge label="Overdue" tone="danger" />
                    </view>
                    <view role="cell" class="p-1">
                        <text class="text-sm">"12,500.00"</text>
                    </view>
                </view>
            </view>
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
