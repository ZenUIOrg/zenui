//! 导航页面：标签条、折叠区、下拉菜单、锚点浮层与面包屑。

use zenui::prelude::*;
use zenui::ui::{
    Accordion, AccordionExpansion, AccordionItem, AccordionOptions, AccordionPolicy, Breadcrumb,
    BreadcrumbItem, BreadcrumbOptions, Collapsible, CollapsibleOpen, CollapsibleOptions,
    DropdownMenu, DropdownMenuOptions, MenuCheckboxItem, MenuEntry, MenuGroup, MenuHandle,
    MenuItem, MenuRadioItem, MenuSelection, MenuSubmenu, Popover, PopoverController, PopoverOpen,
    PopoverOptions, TabEntry, Tabs, TabsOptions,
};

/// 标签条、折叠区、菜单、浮层与面包屑。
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
    let tab = signal(Some(0_usize));
    let help =
        PopoverController::new(PopoverOptions::default().open(PopoverOpen::Uncontrolled(true)))?;
    let menu = MenuHandle::new();
    let selected = signal(String::from("none"));
    view! {
        <view role="main" class="flex flex-col gap-4 p-6 bg-surface">
            <text role="heading" level="1" class="text-xl font-bold">"Navigation"</text>
            <view class="flex flex-col gap-2">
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
            <view class="flex flex-row gap-4">
                <view class="flex flex-col gap-3 flex-1">
                    <view class="flex flex-col gap-1">
                        <text class="text-xs text-muted">"Tabs"</text>
                        <Tabs
                            tabs={vec![
                                TabEntry::new("Overview")
                                    .access_key('o')
                                    .content(|| -> MountResult<MountPlan> {
                                        view! { <text class="text-sm">"Overview keeps the current selection and panel identity."</text> }
                                    }),
                                TabEntry::new("Activity")
                                    .content(|| -> MountResult<MountPlan> {
                                        view! { <text class="text-sm">"Activity panels mount only while selected."</text> }
                                    }),
                                TabEntry::new("Settings")
                                    .disabled(true)
                                    .content(|| -> MountResult<MountPlan> {
                                        view! { <text class="text-sm">"Disabled tab"</text> }
                                    }),
                            ]}
                            selected={tab}
                            on_change={move |index: usize, _| tab.set(Some(index))}
                            options={TabsOptions::default()}
                        />
                    </view>
                    <view class="flex flex-col gap-1">
                        <text class="text-xs text-muted">"Accordion and collapsible"</text>
                        <Accordion
                            items={vec![
                                AccordionItem::new("General").content(|| -> MountResult<MountPlan> {
                                    view! { <text class="text-sm">"General settings are expanded on mount."</text> }
                                }),
                                AccordionItem::new("Advanced").content(|| -> MountResult<MountPlan> {
                                    view! { <text class="text-sm">"Advanced settings stay collapsed."</text> }
                                }),
                            ]}
                            expanded={AccordionExpansion::from(vec![0_usize])}
                            on_change={|_open: &[usize]| {}}
                            options={AccordionOptions::default().policy(AccordionPolicy::Single)}
                        />
                        <Collapsible
                            label="Details"
                            open={CollapsibleOpen::from(true)}
                            on_change={|_open: bool| {}}
                            options={CollapsibleOptions::default().access_key('d')}
                            content={|| -> MountResult<MountPlan> {
                                view! { <text class="text-sm">"Collapsible content shares the disclosure behavior."</text> }
                            }}
                        />
                    </view>
                </view>
                <view class="flex flex-col gap-3 flex-1">
                    <view class="flex flex-row gap-3 items-center">
                        <DropdownMenu
                            trigger="More actions"
                            items={menu_items()}
                            on_select={move |selection: MenuSelection| {
                                selected.set(selection.key().to_owned());
                            }}
                            options={DropdownMenuOptions::new().label("More actions")}
                            handle={menu}
                        />
                        <Popover
                            label="Help"
                            trigger_label="Show help"
                            controller={help}
                            trigger={move || view! {
                                <view class="flex flex-row gap-2 items-center px-3 py-1 rounded-sm bg-control">
                                    <icon name="search" class="w-4 h-4" />
                                    <text class="text-sm">"Show help"</text>
                                </view>
                            }}
                        >
                            <text class="text-sm">"The popover is anchored to its trigger."</text>
                            <text class="text-xs text-muted">"Outside press and Escape dismiss it."</text>
                        </Popover>
                    </view>
                </view>
            </view>
        </view>
    }
}

fn menu_items() -> Vec<MenuEntry> {
    vec![
        MenuEntry::action(MenuItem::new("new", "New file").shortcut("Ctrl+N")),
        MenuEntry::action(MenuItem::new("open", "Open folder").disabled(true)),
        MenuEntry::separator(),
        MenuEntry::checkbox(MenuCheckboxItem::new("wrap", "Word wrap", true)),
        MenuEntry::group(MenuGroup::new(
            "Alignment",
            [
                MenuEntry::radio(MenuRadioItem::new("left", "Left", "align", true)),
                MenuEntry::radio(MenuRadioItem::new("right", "Right", "align", false)),
            ],
        )),
        MenuEntry::submenu(MenuSubmenu::new(
            "format",
            "Format",
            [MenuEntry::action(MenuItem::new("export", "Export"))],
        )),
    ]
}
