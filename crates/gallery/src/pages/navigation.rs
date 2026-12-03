//! 导航页面：标签条、面包屑、列表侧栏、菜单与工具栏。

use zenui::prelude::*;
use zenui::ui::{Breadcrumb, BreadcrumbItem, BreadcrumbOptions};

/// 标签条、面包屑、侧栏列表、菜单与工具栏。
#[component]
pub(crate) fn NavigationPage() -> MountResult<MountPlan> {
    let active = signal(0_u8);
    let breadcrumb = vec![
        BreadcrumbItem::link("Home", move || active.set(0)),
        BreadcrumbItem::link("Projects", move || active.set(1)),
        BreadcrumbItem::current("Gallery"),
    ];
    let collapsed = vec![
        BreadcrumbItem::link("Home", move || active.set(0)),
        BreadcrumbItem::link("Projects", move || active.set(1)),
        BreadcrumbItem::link("Design", move || active.set(2)),
        BreadcrumbItem::link("Components", move || active.set(3)),
        BreadcrumbItem::current("Gallery"),
    ];
    view! {
        <view role="main" class="flex-col gap-4 p-6 bg-surface">
            <text role="heading" level="1" class="text-xl font-bold">"Navigation"</text>
            <view class="flex-col gap-2">
                <text class="text-xs text-muted">"Breadcrumb"</text>
                <Breadcrumb
                    label="Breadcrumb"
                    items={breadcrumb}
                    options={BreadcrumbOptions::default()}
                />
                <Breadcrumb
                    label="Collapsed breadcrumb"
                    items={collapsed}
                    options={BreadcrumbOptions::new().max_items(3)}
                />
            </view>
            <view class="flex-col gap-2">
                <text class="text-xs text-muted">"Tabs"</text>
                <view role="tablist" label="Gallery sections" class="flex-row gap-2">
                    <view
                        role="tab"
                        label="Overview tab"
                        selected={true}
                        class="px-3 py-1 rounded-md bg-control selected:bg-accent selected:text-inverse"
                    >
                        <text class="text-sm">"Overview"</text>
                    </view>
                    <view
                        role="tab"
                        label="Activity tab"
                        selected={false}
                        class="px-3 py-1 rounded-md bg-control selected:bg-accent selected:text-inverse"
                    >
                        <text class="text-sm">"Activity"</text>
                    </view>
                    <view
                        role="tab"
                        label="Settings tab"
                        selected={false}
                        class="px-3 py-1 rounded-md bg-control selected:bg-accent selected:text-inverse"
                    >
                        <text class="text-sm">"Settings"</text>
                    </view>
                </view>
            </view>
            <view class="flex-row gap-4">
                <view role="list" label="Sections" class="flex-col gap-1 p-2 bg-control rounded-md" style:width={once(px(220.0))}>
                    <view class="px-2 py-1 rounded-sm bg-accent text-inverse" on:click={move || active.set(0)}>
                        <text class="text-sm">"Inbox"</text>
                    </view>
                    <view class="px-2 py-1 rounded-sm hover:bg-surface" on:click={move || active.set(1)}>
                        <text class="text-sm">"Drafts"</text>
                    </view>
                    <view class="px-2 py-1 rounded-sm hover:bg-surface" on:click={move || active.set(2)}>
                        <text class="text-sm">"Archive"</text>
                    </view>
                </view>
                <view role="menu" label="Actions menu" class="flex-col gap-1 p-2 bg-surface border rounded-md" style:width={once(px(260.0))}>
                    <view role="menuitem" label="New file" class="flex-row justify-between items-center px-2 py-1 rounded-sm hover:bg-control">
                        <text class="text-sm">"New file"</text>
                        <text class="text-xs text-muted">"Ctrl+N"</text>
                    </view>
                    <view role="menuitem" label="Open folder" class="flex-row justify-between items-center px-2 py-1 rounded-sm hover:bg-control">
                        <text class="text-sm">"Open folder"</text>
                        <text class="text-xs text-muted">"Ctrl+O"</text>
                    </view>
                    <view role="separator" class="border-t" />
                    <view role="menuitem" label="Settings item" class="flex-row justify-between items-center px-2 py-1 rounded-sm hover:bg-control">
                        <text class="text-sm">"Settings"</text>
                        <icon name="chevron-right" class="w-4 h-4 text-muted" />
                    </view>
                </view>
            </view>
            <view role="toolbar" label="Editor toolbar" class="flex-row gap-2 items-center p-2 bg-control rounded-md">
                <view role="button" label="Bold" class="px-3 py-1 rounded-sm bg-surface" on:click={move || active.set(3)}>
                    <text class="text-sm font-semibold">"Bold"</text>
                </view>
                <view role="button" label="Italic" class="px-3 py-1 rounded-sm bg-surface" on:click={move || active.set(4)}>
                    <text class="text-sm">"Italic"</text>
                </view>
                <view role="separator" orientation="vertical" class="border-l" style:height={once(px(24.0))} />
                <view role="button" label="Link" class="flex-row gap-1 items-center px-3 py-1 rounded-sm bg-surface" on:click={move || active.set(5)}>
                    <icon name="chevron-right" class="w-4 h-4" />
                    <text class="text-sm">"Link"</text>
                </view>
                <text class="text-xs text-muted">{move || format!("Selected section {}", active.get())}</text>
            </view>
        </view>
    }
}
