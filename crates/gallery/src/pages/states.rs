//! 状态页面：disabled、read-only、loading 与 invalid 的静态矩阵。

use zenui::model::Store;
use zenui::prelude::*;
use zenui::style::TextAlign;
use zenui::ui::ListSelection;
use zenui::ui::autocomplete::{Autocomplete, AutocompleteHandle, AutocompleteOptions};
use zenui::ui::behavior::kernel::ChangeDetails;
use zenui::ui::behavior::locale::calendar::DateRange;
use zenui::ui::behavior::locale::{CivilDate, TimeOfDay};
use zenui::ui::combobox::{Combobox, ComboboxHandle, ComboboxOptions, ComboboxText};
use zenui::ui::listbox::{ListEntry, ListGroup, ListOption, Listbox, ListboxOptions};
use zenui::ui::select::{Select, SelectHandle, SelectOptions};
use zenui::ui::{
    ButtonOptions, Calendar, CalendarOptions, CalendarValue, DataGrid, DataGridOptions,
    DataGridSort, DatePicker, DatePickerOptions, DateRangePicker, DateRangePickerOptions,
    DragReorder, DragReorderOptions, Pagination, PaginationOptions, RangeCalendar,
    RangeCalendarOptions, RangeSlider, ReorderItem, ReorderOrder, ReorderSelection, ResizableSplit,
    SegmentEntry, SegmentedControl, SegmentedOptions, SegmentedSelection, Slider, SliderOptions,
    SplitOptions, TableColumn, TableRow, TableRowKey, TableSelection, TableStore, Textarea,
    TextareaOptions, TextareaValue, TimePicker, TimePickerOptions, Toolbar, ToolbarButton,
    ToolbarGroup, ToolbarOptions, ToolbarToggleButton, Tree, TreeNode, TreeOptions, TreeSelection,
};

fn project_tree() -> Vec<TreeNode> {
    vec![
        TreeNode::new("src", "src").icon("search").children([
            TreeNode::new("lib", "lib")
                .icon("search")
                .child(TreeNode::new("main", "main.rs").icon("check")),
            TreeNode::new("assets", "assets")
                .icon("search")
                .disabled(true),
        ]),
        TreeNode::new("readme", "README").icon("check"),
    ]
}

fn checkable_tree() -> Vec<TreeNode> {
    vec![
        TreeNode::new("src", "src").checkable(true).children([
            TreeNode::new("lib", "lib")
                .checkable(true)
                .child(TreeNode::new("main", "main.rs").checkable(true)),
            TreeNode::new("assets", "assets").checkable(true),
        ]),
        TreeNode::new("readme", "README").checkable(true),
    ]
}

fn range_start() -> CivilDate {
    CivilDate::from_ymd(2026, 3, 10).expect("gallery date is in range")
}

fn range_end() -> CivilDate {
    CivilDate::from_ymd(2026, 3, 14).expect("gallery date is in range")
}

fn noon() -> TimeOfDay {
    TimeOfDay::new(12, 0, 0).expect("noon is a valid time")
}

fn evening() -> TimeOfDay {
    TimeOfDay::new(18, 0, 0).expect("18:00 is a valid time")
}

/// 控件状态矩阵。
#[component]
pub(crate) fn StatesPage() -> MountResult<MountPlan> {
    let today = CivilDate::from_ymd(2026, 3, 14).expect("gallery date is in range");
    let disabled_grid = state_grid_store();
    let read_only_grid = state_grid_store();
    let loading_grid = state_grid_store();
    view! {
        <view role="main" class="flex flex-col gap-4 p-6 bg-surface">
            <text class="text-xl font-bold">"States"</text>
            <text class="text-sm text-muted">
                "Disabled, read-only and invalid are semantic states; loading, progress and spinners live on the feedback page."
            </text>
            <view class="grid grid-cols-3 gap-4">
                <view class="flex flex-col gap-2 p-3 bg-surface border rounded-md">
                    <text class="text-sm font-semibold">"Disabled"</text>
                    <button class="bg-control text-disabled rounded-md px-3 py-1" label="Disabled primary" disabled={true}>"Primary"</button>
                    <button class="bg-accent text-inverse rounded-md px-3 py-1 opacity-50" label="Disabled accent" disabled={true}>"Accent"</button>
                    <checkbox label="Disabled checkbox" checked={true} disabled={true} />
                    <text-input label="Disabled field" value="Cannot edit" disabled={true} />
                    <Textarea
                        label="Disabled notes"
                        value={TextareaValue::Uncontrolled(String::from("Cannot edit either"))}
                        on_input={|_next: String| {}}
                        options={TextareaOptions::new().rows(2).disabled(true)}
                    />
                    <DataGrid
                        store={disabled_grid}
                        columns={state_grid_columns()}
                        selected={TableSelection::none()}
                        label="Disabled grid"
                        options={DataGridOptions::new()
                            .disabled(true)
                            .body_max_height(px(72.0))}
                        on_select={move |_keys: Vec<TableRowKey>, _| {}}
                        on_row_activate={move |_key: TableRowKey| {}}
                    />
                </view>
                <view class="flex flex-col gap-2 p-3 bg-surface border rounded-md">
                    <text class="text-sm font-semibold">"Read-only"</text>
                    <text-input label="Read-only field" value="Selectable text" read-only={true} />
                    <text-input label="Read-only password" value="secret" read-only={true} password={true} />
                    <Textarea
                        label="Read-only notes"
                        value={TextareaValue::Uncontrolled(String::from("Selectable\nmultiline text"))}
                        on_input={|_next: String| {}}
                        options={TextareaOptions::new().rows(2).read_only(true)}
                    />
                    <view class="flex flex-row gap-2 items-center">
                        <text class="text-xs text-muted">"Read-only keeps focus and selection."</text>
                    </view>
                    <DataGrid
                        store={read_only_grid}
                        columns={state_grid_columns()}
                        selected={TableSelection::from(vec![TableRowKey::new(2)])}
                        label="Read-only grid"
                        options={DataGridOptions::new()
                            .read_only(true)
                            .sort(DataGridSort::ascending("score"))
                            .body_max_height(px(72.0))}
                        on_select={move |_keys: Vec<TableRowKey>, _| {}}
                        on_row_activate={move |_key: TableRowKey| {}}
                    />
                </view>
                <view class="flex flex-col gap-2 p-3 bg-surface border rounded-md">
                    <text class="text-sm font-semibold">"Loading"</text>
                    <DataGrid
                        store={loading_grid}
                        columns={state_grid_columns()}
                        selected={TableSelection::none()}
                        label="Loading grid"
                        options={DataGridOptions::new()
                            .loading(true)
                            .body_max_height(px(72.0))}
                        on_select={move |_keys: Vec<TableRowKey>, _| {}}
                        on_row_activate={move |_key: TableRowKey| {}}
                    />
                </view>
                <view class="flex flex-col gap-2 p-3 bg-surface border rounded-md">
                    <text class="text-sm font-semibold">"Invalid"</text>
                    <text-input
                        label="Invalid field"
                        class="invalid:border-accent"
                        value=""
                        required={true}
                        invalid={true}
                        placeholder="Required"
                    />
                    <Textarea
                        label="Invalid notes"
                        value={TextareaValue::Uncontrolled(String::new())}
                        on_input={|_next: String| {}}
                        options={TextareaOptions::new()
                            .rows(2)
                            .required(true)
                            .invalid(true)
                            .placeholder("Required")
                            .error("This field is required.")}
                    />
                </view>
                <view class="flex flex-col gap-2 p-3 bg-surface border rounded-md">
                    <text class="text-sm font-semibold">"Selected and pressed"</text>
                    <button class="bg-control aria-pressed:bg-accent aria-pressed:text-inverse rounded-md px-3 py-1" label="Pressed toggle" pressed={true}>"Pressed"</button>
                    <checkbox label="Checked box" checked={true} />
                    <view role="tab" label="Selected tab" selected={true} class="px-3 py-1 rounded-md bg-control selected:bg-accent selected:text-inverse">
                        <text class="text-sm">"Selected tab"</text>
                    </view>
                </view>
                <view class="col-span-3 flex flex-row gap-4">
                    <view class="flex flex-col gap-2 p-3 bg-surface border rounded-md">
                        <text class="text-sm font-semibold">"Calendar"</text>
                        <Calendar
                            selected={CalendarValue::Uncontrolled(Some(today))}
                            on_change={|_date: Option<CivilDate>, _| {}}
                            options={CalendarOptions::new().today(today)}
                        />
                    </view>
                    <view class="flex flex-col gap-3 p-3 bg-surface border rounded-md">
                        <text class="text-sm font-semibold">"Date picker"</text>
                        <DatePicker
                            label="Release date"
                            date={Some(today)}
                            on_change={|_date: Option<CivilDate>, _| {}}
                            options={DatePickerOptions::new().today(today)}
                        />
                        <text class="text-xs text-muted">"Typed dates accept the locale pattern or YYYY-MM-DD."</text>
                    </view>
                    <view class="flex flex-col gap-1 p-2 bg-surface border rounded-md">
                        <text class="text-sm font-semibold">"Segmented, toolbar and pagination"</text>
                        <SegmentedControl
                            segments={vec![
                                SegmentEntry::new("list", "List"),
                                SegmentEntry::new("board", "Board"),
                                SegmentEntry::new("timeline", "Timeline").disabled(true),
                            ]}
                            selected={SegmentedSelection::single("board")}
                            label="Layout"
                            on_change={|_keys: Vec<String>, _| {}}
                            options={SegmentedOptions::default()}
                        />
                        <Toolbar
                            groups={vec![
                                ToolbarGroup::labeled("Format", vec![
                                    ToolbarButton::new("Bold", || {})
                                        .options(ButtonOptions::default()),
                                    ToolbarButton::new("Italic", || {}),
                                    ToolbarButton::new("Underline", || {}).disabled(true),
                                ]),
                                ToolbarGroup::new(vec![
                                    ToolbarToggleButton::new("Pin", true, |_pressed: bool, _: ChangeDetails| {}),
                                ]),
                            ]}
                            label="Editor"
                            options={ToolbarOptions::default()}
                        />
                        <Pagination
                            current={2_usize}
                            total_pages={6usize}
                            label="Results"
                            on_change={|_page: usize, _details: ChangeDetails| {}}
                            options={PaginationOptions::default()}
                        />
                    </view>
                    <view class="flex-1 flex flex-col gap-2 p-3 bg-surface border rounded-md">
                        <text class="text-sm font-semibold">"Resizable and reorder"</text>
                        <ResizableSplit
                            label="Editor split"
                            ratio={0.4}
                            start={|| view! { <view class="p-2 bg-control rounded-sm"><text class="text-xs">"Start"</text></view> }}
                            end={|| view! { <view class="p-2 bg-surface"><text class="text-xs">"End"</text></view> }}
                            on_change={|_ratio: f32| {}}
                            on_change_end={|_ratio: f32| {}}
                            options={SplitOptions::new().height(px(64.0))}
                        />
                        <DragReorder
                            items={reorder_items()}
                            order={ReorderOrder::from(vec!["review", "draft", "done"])}
                            selected={ReorderSelection::from("draft")}
                            label="Workflow steps"
                            on_reorder={|_order: Vec<String>, _| {}}
                            on_select={|_key: Option<String>, _| {}}
                            options={DragReorderOptions::new().row_height(20.0)}
                        />
                    </view>
                </view>
                <view class="flex flex-col gap-2 p-3 bg-surface border rounded-md">
                    <text class="text-sm font-semibold">"Select and listbox"</text>
                    <Select
                        items={plan_items()}
                        selected={ListSelection::single("pro")}
                        label="Plan"
                        on_change={|_keys: Vec<String>, _details: ChangeDetails| {}}
                        options={SelectOptions::new().placeholder("Choose a plan")}
                        handle={SelectHandle::new()}
                    />
                    <Listbox
                        items={language_items()}
                        selected={vec!["rust".to_owned(), "go".to_owned()]}
                        label="Languages"
                        options={ListboxOptions::new().multiple(true)}
                        on_change={|_keys: Vec<String>, _details: ChangeDetails| {}}
                    />
                    <Listbox
                        items={language_items()}
                        selected={vec![] as Vec<String>}
                        label="Disabled languages"
                        options={ListboxOptions::new().multiple(true).disabled(true)}
                        on_change={|_keys: Vec<String>, _details: ChangeDetails| {}}
                    />
                </view>
                <view class="flex flex-col gap-2 p-3 bg-surface border rounded-md">
                    <text class="text-sm font-semibold">"Tree"</text>
                    <Tree
                        nodes={project_tree()}
                        expanded={vec![String::from("src"), String::from("lib")]}
                        selected={TreeSelection::from("main")}
                        label="Project files"
                        options={TreeOptions::default().row_height(px(24.0)).max_height(px(144.0))}
                        on_expand={|_: &[String], _| {}}
                        on_select={|_: Vec<String>, _| {}}
                    />
                    <text class="text-xs text-muted">"Expanded rows, one disabled node and one selected leaf."</text>
                </view>
                <view class="flex flex-col gap-3 p-3 bg-surface border rounded-md">
                    <text class="text-sm font-semibold">"Slider and range"</text>
                    <Slider
                        label="Volume"
                        value={35.0}
                        min={0.0}
                        max={100.0}
                        step={1.0}
                        on_change={|_value: f64, _| {}}
                        on_change_end={|_value: f64, _| {}}
                        options={SliderOptions::default().ticks(5)}
                    />
                    <RangeSlider
                        label="Price"
                        value={(20.0, 80.0)}
                        min={0.0}
                        max={100.0}
                        step={5.0}
                        on_change={|_low: f64, _high: f64, _| {}}
                        on_change_end={|_low: f64, _high: f64, _| {}}
                        options={SliderOptions::default()}
                    />
                    <Slider
                        label="Locked volume"
                        value={60.0}
                        min={0.0}
                        max={100.0}
                        step={1.0}
                        on_change={|_value: f64, _| {}}
                        on_change_end={|_value: f64, _| {}}
                        options={SliderOptions::default().read_only(true)}
                    />
                    <Slider
                        label="Muted volume"
                        value={10.0}
                        min={0.0}
                        max={100.0}
                        step={1.0}
                        on_change={|_value: f64, _| {}}
                        on_change_end={|_value: f64, _| {}}
                        options={SliderOptions::default().disabled(true)}
                    />
                </view>
                <view class="flex flex-col gap-2 p-3 bg-surface border rounded-md">
                    <text class="text-sm font-semibold">"Combobox and autocomplete"</text>
                    <Combobox
                        label="Fruit"
                        value={ComboboxText::Uncontrolled(String::from("Apricot"))}
                        selected={ListSelection::single("apricot")}
                        items={fruit_items()}
                        on_input={|_next: String| {}}
                        on_select={|_key: Option<String>, _| {}}
                        options={ComboboxOptions::new().placeholder("Pick a fruit")}
                        handle={ComboboxHandle::new()}
                    />
                    <Combobox
                        label="Disabled fruit"
                        value={ComboboxText::Uncontrolled(String::from("Apricot"))}
                        selected={ListSelection::single("apricot")}
                        items={fruit_items()}
                        on_input={|_next: String| {}}
                        on_select={|_key: Option<String>, _| {}}
                        options={ComboboxOptions::new().disabled(true)}
                        handle={ComboboxHandle::new()}
                    />
                    <Autocomplete
                        label="Fruit search"
                        value={ComboboxText::Uncontrolled(String::from("Ap"))}
                        items={fruit_items()}
                        on_input={|_next: String| {}}
                        on_select={|_key: String, _| {}}
                        options={AutocompleteOptions::new()
                            .placeholder("Search fruit")
                            .open(true)
                            .max_height(px(120.0))}
                        handle={AutocompleteHandle::new()}
                    />
                </view>
                <view class="col-span-3 flex flex-row gap-4">
                    <view class="flex flex-col gap-2 p-3 bg-surface border rounded-md">
                        <text class="text-sm font-semibold">"Checkable and multi-select tree"</text>
                        <Tree
                            nodes={checkable_tree()}
                            expanded={vec![String::from("src"), String::from("lib")]}
                            selected={vec![String::from("src"), String::from("readme")]}
                            label="Checked project files"
                            options={TreeOptions::default()
                                .multiple(true)
                                .checked(vec![String::from("main")])
                                .row_height(px(24.0))
                                .max_height(px(144.0))}
                            on_expand={|_: &[String], _| {}}
                            on_select={|_: Vec<String>, _| {}}
                        />
                        <text class="text-xs text-muted">
                            "One checked leaf makes src and lib partial; two rows stay selected."
                        </text>
                    </view>
                    <view class="flex flex-col gap-2 p-3 bg-surface border rounded-md">
                        <text class="text-sm font-semibold">"Range calendar"</text>
                        <RangeCalendar
                            range={DateRange::new(range_start(), range_end())}
                            on_change={|_range: Option<DateRange>, _| {}}
                            options={RangeCalendarOptions::new().today(range_end())}
                        />
                    </view>
                    <view class="flex flex-col gap-3 p-3 bg-surface border rounded-md">
                        <text class="text-sm font-semibold">"Date range and time"</text>
                        <DateRangePicker
                            label="Report period"
                            range={DateRange::new(range_start(), range_end())}
                            on_change={|_range: Option<DateRange>, _| {}}
                            options={DateRangePickerOptions::new().today(range_end())}
                        />
                        <TimePicker
                            label="Starts at"
                            time={noon()}
                            on_change={|_time: Option<TimeOfDay>| {}}
                            options={TimePickerOptions::new()
                                .min(TimeOfDay::new(8, 0, 0).expect("08:00"))
                                .max(evening())}
                        />
                        <text class="text-xs text-muted">
                            "Ranges order and clamp their endpoints; time entry accepts the locale pattern or HH:MM."
                        </text>
                    </view>
                </view>
            </view>
        </view>
    }
}

fn reorder_items() -> Vec<ReorderItem> {
    vec![
        ReorderItem::new("draft", "Draft"),
        ReorderItem::new("review", "Review").disabled(true),
        ReorderItem::new("done", "Done"),
    ]
}

/// 状态卡片里的数据网格列：一个固定起始列、一个可调整列与一个数值列。
fn state_grid_columns() -> Vec<TableColumn> {
    vec![
        TableColumn::new("name", "Name")
            .width(px(84.0))
            .row_header(true)
            .sortable(true)
            .pin_start(),
        TableColumn::new("team", "Team")
            .width(px(96.0))
            .resizable(true),
        TableColumn::new("score", "Score")
            .width(px(56.0))
            .align(TextAlign::End)
            .sortable(true),
    ]
}

/// 状态卡片的数据网格行；每张卡片使用独立 Store，互不影响。
fn state_grid_store() -> TableStore {
    let store = Store::new(TableRow::schema());
    for (key, name, team, score) in [
        (1_u64, "Ada", "Blue", "310"),
        (2, "Grace", "Green", "86"),
        (3, "Linus", "Red", "1248"),
    ] {
        store
            .insert(TableRow::new(key, [name, team, score]))
            .expect("state grid rows are unique");
    }
    store
}

fn plan_items() -> Vec<ListEntry> {
    vec![
        ListEntry::option(ListOption::new("free", "Free")),
        ListEntry::option(ListOption::new("pro", "Pro")),
        ListEntry::option(ListOption::new("enterprise", "Enterprise").disabled(true)),
    ]
}

fn fruit_items() -> Vec<ListEntry> {
    vec![
        ListEntry::option(ListOption::new("apple", "Apple")),
        ListEntry::option(ListOption::new("apricot", "Apricot")),
        ListEntry::option(ListOption::new("banana", "Banana")),
        ListEntry::option(ListOption::new("cherry", "Cherry")),
    ]
}

fn language_items() -> Vec<ListEntry> {
    vec![
        ListEntry::group(ListGroup::new(
            "Systems",
            [ListOption::new("rust", "Rust"), ListOption::new("go", "Go")],
        )),
        ListEntry::separator(),
        ListEntry::option(ListOption::new("ts", "TypeScript")),
    ]
}
