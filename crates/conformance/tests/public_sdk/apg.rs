//! 公共组件面的 APG pattern 目录。
//!
//! 每个 fixture 把一个公共组件挂进测试宿主窗口；`check_patterns` 按角色扫描
//! 整棵已提交树，校验其中每个 pattern 根。组件不需要登记自己属于哪个
//! pattern：只要挂载出来，角色就决定它被哪条契约校验。
//!
//! 已知的组件偏差按 issue 逐条钉住：每个问题都必须命中一条钉子，每条钉子
//! 也必须仍然命中一个问题。偏差修好后钉子会失效，目录随之收紧。

#![allow(unused_braces)]

use std::collections::BTreeSet;

use zenui::prelude::*;
use zenui::shadcn::{
    Checkbox as ShadcnCheckbox, NativeSelect as ShadcnNativeSelect,
    NativeSelectOptGroup as ShadcnNativeSelectOptGroup,
    NativeSelectOption as ShadcnNativeSelectOption, RadioGroup as ShadcnRadioGroup,
    RadioGroupItem as ShadcnRadioGroupItem, Slider as ShadcnSlider, Switch as ShadcnSwitch,
};
use zenui::ui::{
    Accordion, AccordionExpansion, AccordionItem, AccordionOptions, AlertDialog,
    AlertDialogOptions, Autocomplete, AutocompleteHandle, AutocompleteOptions, Checkbox,
    CheckboxValue, Collapsible, CollapsibleOpen, CollapsibleOptions, Combobox, ComboboxHandle,
    ComboboxInputHandler, ComboboxOptions, ComboboxText, CommandEntry, CommandPalette,
    CommandPaletteController, CommandPaletteOptions, Dialog, DialogController, DialogOptions,
    DragReorder, DragReorderOptions, Drawer, DropdownMenu, DropdownMenuOptions, ListEntry,
    ListOption, ListSelection, Listbox, ListboxOptions, Menu, MenuEntry, MenuHandle, MenuItem,
    MenuOptions, MenuSelection, NativeSelect, NativeSelectContext, NativeSelectOptGroup,
    NativeSelectOption, Popconfirm, PopconfirmOptions, Popover, PopoverController, PopoverOptions,
    Radio, RadioGroup, RadioGroupContext, RadioOrientation, ReorderItem, ReorderOrder,
    ReorderSelection, Select, SelectHandle, SelectOptions, Sheet, SheetController, SheetOptions,
    SheetSide, Slider, SliderContext, SliderControl, SliderIndicator, SliderThumb, SliderTrack,
    Switch, TabEntry, Tabs, TabsOptions, TabsSelection, Toolbar, ToolbarButton, ToolbarGroup,
    ToolbarIconButton, ToolbarItem, ToolbarOptions, Tree, TreeExpansion, TreeNode, TreeOptions,
    TreeSelection,
};
use zenui_test::apg::{self, Pattern, PatternError, PatternProblem, PatternRoot};
use zenui_test::{TestApp, TestError, TestWindow};

/// 一条已知的组件偏差。
struct Pin {
    pattern: Pattern,
    /// 元素描述里必须出现的片段：部件槽位、角色或名称。
    element: &'static str,
    /// 缺失契约里必须出现的片段。
    rule: &'static str,
    /// 记录该偏差的 issue。
    issue: u32,
}

/// 校验前把弹层打开的步骤。
type Prepare = fn(&mut TestWindow<'_>) -> Result<(), TestError>;

/// 目录里的一项：一个公共组件的最小可用挂载。
struct Fixture {
    name: &'static str,
    root: fn() -> MountResult<MountPlan>,
    /// 校验前把弹层打开的步骤。
    prepare: Option<Prepare>,
    /// 扫描之外再对整棵窗口树显式校验的 pattern：结构本身不宣告角色的组件。
    patterns: &'static [Pattern],
    pinned: &'static [Pin],
}

const CATALOG: &[Fixture] = &[
    Fixture {
        name: "Checkbox",
        root: checkbox,
        prepare: None,
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "Checkbox (mixed)",
        root: checkbox_mixed,
        prepare: None,
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "Switch",
        root: switch,
        prepare: None,
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "RadioGroup",
        root: radio_group,
        prepare: None,
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "Slider",
        root: slider,
        prepare: None,
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "Slider (range)",
        root: range_slider,
        prepare: None,
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "shadcn::Checkbox",
        root: shadcn_checkbox,
        prepare: None,
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "shadcn::Switch",
        root: shadcn_switch,
        prepare: None,
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "shadcn::RadioGroup",
        root: shadcn_radio_group,
        prepare: None,
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "shadcn::Slider",
        root: shadcn_slider,
        prepare: None,
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "shadcn::Slider (range)",
        root: shadcn_range_slider,
        prepare: None,
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "Tabs",
        root: tabs,
        prepare: None,
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "Toolbar",
        root: toolbar,
        prepare: None,
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "Accordion",
        root: accordion,
        prepare: None,
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "Collapsible",
        root: collapsible,
        prepare: None,
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "Listbox",
        root: listbox,
        prepare: None,
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "Listbox (multiple)",
        root: listbox_multiple,
        prepare: None,
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "DragReorder",
        root: drag_reorder,
        prepare: None,
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "Tree",
        root: tree,
        prepare: None,
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "Select",
        root: select,
        prepare: Some(open_choice),
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "NativeSelect (ui)",
        root: native_select_ui,
        prepare: None,
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "NativeSelect (shadcn)",
        root: native_select_shadcn,
        prepare: None,
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "Combobox",
        root: combobox,
        prepare: None,
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "Autocomplete",
        root: autocomplete,
        prepare: None,
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "DropdownMenu",
        root: dropdown_menu,
        prepare: Some(open_actions),
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "Menu",
        root: menu,
        prepare: None,
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "Dialog",
        root: dialog,
        prepare: Some(open_trigger),
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "AlertDialog",
        root: alert_dialog,
        prepare: Some(open_trigger),
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "Sheet",
        root: sheet,
        prepare: Some(open_trigger),
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "Drawer",
        root: drawer,
        prepare: Some(open_trigger),
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "Popover",
        root: popover,
        prepare: Some(open_settings),
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "Popconfirm",
        root: popconfirm,
        prepare: Some(open_delete),
        patterns: &[],
        pinned: &[],
    },
    Fixture {
        name: "CommandPalette",
        root: command_palette,
        prepare: Some(open_palette),
        patterns: &[],
        pinned: &[],
    },
];

/// 一个 fixture 的校验结果。
struct Sweep {
    roots: Vec<PatternRoot>,
    problems: Vec<PatternProblem>,
}

/// 把 fixture 挂进测试宿主窗口、打开它的弹层并扫描整棵树。
fn sweep(fixture: &Fixture) -> Sweep {
    let root = fixture.root;
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), move |_| root())?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut view = app.window(window).expect("view");
    if let Some(prepare) = fixture.prepare {
        prepare(&mut view).unwrap_or_else(|error| panic!("{}: {error}", fixture.name));
    }
    let mut problems = Vec::new();
    let roots = match apg::check_patterns(&mut view) {
        Ok(roots) => roots,
        Err(PatternError::Problems(report)) => {
            problems.extend(report.problems);
            Vec::new()
        }
        Err(PatternError::Harness(error)) => panic!("{}: {error}", fixture.name),
    };
    for pattern in fixture.patterns {
        match apg::check_pattern(&mut view, *pattern) {
            Ok(()) => {}
            Err(PatternError::Problems(report)) => problems.extend(report.problems),
            Err(PatternError::Harness(error)) => panic!("{}: {error}", fixture.name),
        }
    }
    Sweep { roots, problems }
}

#[test]
fn every_public_component_satisfies_its_apg_patterns() {
    let mut failures = Vec::new();
    for fixture in CATALOG {
        let problems = sweep(fixture).problems;
        if let Some(unpinned) = unpinned(fixture, &problems) {
            failures.push(format!("{}: {}", fixture.name, unpinned.join("\n  ")));
        }
        for pin in fixture.pinned {
            if !problems.iter().any(|problem| matches_pin(pin, problem)) {
                failures.push(format!(
                    "{}: the pin for #{} no longer matches any problem",
                    fixture.name, pin.issue
                ));
            }
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn every_pattern_is_exercised_by_the_catalog() {
    let mut seen = BTreeSet::new();
    for fixture in CATALOG {
        let sweep = sweep(fixture);
        seen.extend(sweep.roots.iter().map(|root| root.pattern.name()));
        seen.extend(sweep.problems.iter().map(|problem| problem.pattern.name()));
        seen.extend(fixture.patterns.iter().map(|pattern| pattern.name()));
    }

    let missing: Vec<&str> = ALL_PATTERNS
        .iter()
        .map(|pattern| pattern.name())
        .filter(|name| !seen.contains(name))
        .collect();
    assert!(missing.is_empty(), "no fixture exercises {missing:?}");
}

/// 目录必须覆盖的全部 pattern；新增 pattern 时这里要同步，漏掉就没有 fixture。
const ALL_PATTERNS: [Pattern; 14] = [
    Pattern::Checkbox,
    Pattern::Switch,
    Pattern::Slider,
    Pattern::Disclosure,
    Pattern::Accordion,
    Pattern::Listbox,
    Pattern::Tabs,
    Pattern::RadioGroup,
    Pattern::Toolbar,
    Pattern::Tree,
    Pattern::Menu,
    Pattern::Dialog,
    Pattern::AlertDialog,
    Pattern::Combobox,
];

fn matches_pin(pin: &Pin, problem: &PatternProblem) -> bool {
    problem.pattern == pin.pattern
        && problem.element.contains(pin.element)
        && problem.rule.contains(pin.rule)
}

/// 没有被任何钉子解释的问题。
fn unpinned(fixture: &Fixture, problems: &[PatternProblem]) -> Option<Vec<String>> {
    let found: Vec<String> = problems
        .iter()
        .filter(|problem| !fixture.pinned.iter().any(|pin| matches_pin(pin, problem)))
        .map(ToString::to_string)
        .collect();
    (!found.is_empty()).then_some(found)
}

fn items() -> Vec<ListEntry> {
    vec![
        ListEntry::option(ListOption::new("alpha", "Alpha")),
        ListEntry::option(ListOption::new("beta", "Beta")),
        ListEntry::option(ListOption::new("gamma", "Gamma")),
    ]
}

fn menu_items() -> Vec<MenuEntry> {
    vec![
        MenuEntry::action(MenuItem::new("new", "New")),
        MenuEntry::action(MenuItem::new("copy", "Copy")),
        MenuEntry::separator(),
        MenuEntry::action(MenuItem::new("delete", "Delete")),
    ]
}

fn checkbox() -> MountResult<MountPlan> {
    view! {
        <Checkbox checked={false} aria:label="Select all" />
    }
}

fn checkbox_mixed() -> MountResult<MountPlan> {
    view! {
        <Checkbox checked={CheckboxValue::indeterminate()} aria:label="Select all" />
    }
}

fn switch() -> MountResult<MountPlan> {
    view! {
        <Switch checked={false} aria:label="Wi-Fi" />
    }
}

fn radio_group() -> MountResult<MountPlan> {
    let ctx = RadioGroupContext::builder("one")
        .orientation(RadioOrientation::Both)
        .build();
    view! {
        <RadioGroup context={ctx} aria:label="Size">
            <Radio context={ctx} value="one" aria:label="One" />
            <Radio context={ctx} value="two" aria:label="Two" />
        </RadioGroup>
    }
}

fn slider() -> MountResult<MountPlan> {
    let ctx = SliderContext::builder(40.0)
        .min(0.0)
        .max(100.0)
        .step(1.0)
        .build();
    view! {
        <Slider context={ctx}>
            <SliderControl context={ctx}>
                <SliderTrack context={ctx}>
                    <SliderIndicator context={ctx} />
                </SliderTrack>
                <SliderThumb context={ctx} index={0usize} aria:label="Volume" />
            </SliderControl>
        </Slider>
    }
}

fn range_slider() -> MountResult<MountPlan> {
    let ctx = SliderContext::builder((20.0, 80.0))
        .min(0.0)
        .max(100.0)
        .step(1.0)
        .build();
    view! {
        <Slider context={ctx} aria:label="Price">
            <SliderControl context={ctx}>
                <SliderTrack context={ctx}>
                    <SliderIndicator context={ctx} />
                </SliderTrack>
                <SliderThumb context={ctx} index={0usize} aria:label="Price minimum" />
                <SliderThumb context={ctx} index={1usize} aria:label="Price maximum" />
            </SliderControl>
        </Slider>
    }
}

fn shadcn_checkbox() -> MountResult<MountPlan> {
    view! {
        <ShadcnCheckbox checked={false} aria:label="Accept terms" />
    }
}

fn shadcn_switch() -> MountResult<MountPlan> {
    view! {
        <ShadcnSwitch checked={false} aria:label="Notifications" />
    }
}

fn shadcn_radio_group() -> MountResult<MountPlan> {
    let ctx = RadioGroupContext::builder("a")
        .orientation(RadioOrientation::Both)
        .build();
    view! {
        <ShadcnRadioGroup context={ctx} aria:label="Density">
            <ShadcnRadioGroupItem context={ctx} value="a" aria:label="Default" />
            <ShadcnRadioGroupItem context={ctx} value="b" aria:label="Compact" />
        </ShadcnRadioGroup>
    }
}

fn shadcn_slider() -> MountResult<MountPlan> {
    view! {
        <ShadcnSlider
            value={40.0}
            min={0.0}
            max={100.0}
            step={1.0}
            thumb_labels={vec![String::from("Volume")]}
        />
    }
}

fn shadcn_range_slider() -> MountResult<MountPlan> {
    view! {
        <ShadcnSlider
            value={(20.0, 80.0)}
            min={0.0}
            max={100.0}
            step={1.0}
            aria:label="Price"
            thumb_labels={vec![
                String::from("Price minimum"),
                String::from("Price maximum"),
            ]}
        />
    }
}

fn tabs() -> MountResult<MountPlan> {
    view! {
        <Tabs
            tabs={vec![
                TabEntry::new("Alpha").content(|| -> MountResult<MountPlan> {
                    view! { <text>"alpha body"</text> }
                }),
                TabEntry::new("Beta").content(|| -> MountResult<MountPlan> {
                    view! { <text>"beta body"</text> }
                }),
            ]}
            selected={TabsSelection::from(0usize)}
            on_change={|_: usize, _| {}}
            options={TabsOptions::default()}
        />
    }
}

fn toolbar() -> MountResult<MountPlan> {
    view! {
        <Toolbar
            groups={vec![
                ToolbarGroup::labeled(
                    "Format",
                    vec![
                        ToolbarButton::new("Bold", || {}),
                        ToolbarButton::new("Italic", || {}),
                    ],
                ),
                ToolbarGroup::labeled(
                    "Align",
                    vec![ToolbarItem::from(ToolbarIconButton::new(
                        "Center",
                        zenui::icons::MENU,
                        || {},
                    ))],
                ),
            ]}
            label="Editor"
            options={ToolbarOptions::default()}
        />
    }
}

fn accordion() -> MountResult<MountPlan> {
    view! {
        <Accordion
            items={vec![
                AccordionItem::new("General").content(|| -> MountResult<MountPlan> {
                    view! { <text>"general body"</text> }
                }),
                AccordionItem::new("Advanced").content(|| -> MountResult<MountPlan> {
                    view! { <text>"advanced body"</text> }
                }),
            ]}
            expanded={AccordionExpansion::default()}
            on_change={|_: &[usize]| {}}
            options={AccordionOptions::default()}
        />
    }
}

fn collapsible() -> MountResult<MountPlan> {
    view! {
        <Collapsible
            label="Details"
            open={CollapsibleOpen::from(false)}
            on_change={|_: bool| {}}
            options={CollapsibleOptions::default()}
            content={|| -> MountResult<MountPlan> { view! { <text>"details body"</text> } }}
        />
    }
}

fn listbox() -> MountResult<MountPlan> {
    view! {
        <Listbox
            items={items()}
            selected={ListSelection::single("alpha")}
            label="Items"
            options={ListboxOptions::new()}
            on_change={|_: Vec<String>, _| {}}
        />
    }
}

fn listbox_multiple() -> MountResult<MountPlan> {
    view! {
        <Listbox
            items={items()}
            selected={ListSelection::single("alpha")}
            label="Items"
            options={ListboxOptions::new().multiple(true)}
            on_change={|_: Vec<String>, _| {}}
        />
    }
}

fn drag_reorder() -> MountResult<MountPlan> {
    view! {
        <DragReorder
            items={vec![
                ReorderItem::new("alpha", "Alpha"),
                ReorderItem::new("bravo", "Bravo"),
                ReorderItem::new("charlie", "Charlie"),
            ]}
            order={ReorderOrder::from(vec!["alpha", "bravo", "charlie"])}
            selected={ReorderSelection::from(Option::<String>::None)}
            label="Workflow steps"
            on_reorder={|_: Vec<String>, _| {}}
            on_select={|_: Option<String>, _| {}}
            options={DragReorderOptions::default()}
        />
    }
}

fn tree() -> MountResult<MountPlan> {
    view! {
        <Tree
            nodes={vec![
                TreeNode::new("a", "Alpha").children([
                    TreeNode::new("a1", "Alpha One"),
                    TreeNode::new("a2", "Alpha Two"),
                ]),
                TreeNode::new("b", "Beta"),
            ]}
            expanded={TreeExpansion::Uncontrolled(vec![String::from("a")])}
            selected={TreeSelection::single("a1")}
            label="Files"
            options={TreeOptions::default()}
            on_expand={|_: &[String], _| {}}
            on_select={|_: Vec<String>, _| {}}
        />
    }
}

fn select() -> MountResult<MountPlan> {
    view! {
        <Select
            items={items()}
            selected={ListSelection::single("alpha")}
            label="Choice"
            on_change={|_: Vec<String>, _| {}}
            options={SelectOptions::new()}
            handle={SelectHandle::new()}
        />
    }
}

fn native_select_ui() -> MountResult<MountPlan> {
    let ctx = NativeSelectContext::builder("alpha")
        .aria_label("Choice")
        .build();
    view! {
        <NativeSelect context={ctx}>
            <NativeSelectOption context={ctx} value="alpha" label="Alpha" />
            <NativeSelectOption context={ctx} value="bravo" label="Bravo" />
            <NativeSelectOptGroup label="More">
                <NativeSelectOption context={ctx} value="charlie" label="Charlie" />
            </NativeSelectOptGroup>
        </NativeSelect>
    }
}

fn native_select_shadcn() -> MountResult<MountPlan> {
    let ctx = NativeSelectContext::builder("alpha")
        .aria_label("Choice")
        .build();
    view! {
        <ShadcnNativeSelect context={ctx}>
            <ShadcnNativeSelectOption context={ctx} value="alpha" label="Alpha" />
            <ShadcnNativeSelectOption context={ctx} value="bravo" label="Bravo" />
            <ShadcnNativeSelectOptGroup label="More">
                <ShadcnNativeSelectOption context={ctx} value="charlie" label="Charlie" />
            </ShadcnNativeSelectOptGroup>
        </ShadcnNativeSelect>
    }
}

fn combobox() -> MountResult<MountPlan> {
    view! {
        <Combobox
            label="Fruit"
            value={ComboboxText::Uncontrolled(String::new())}
            selected={Vec::<String>::new()}
            items={items()}
            on_input={|_: String| {}}
            on_select={|_: Option<String>, _| {}}
            options={ComboboxOptions::new()}
            handle={ComboboxHandle::new()}
        />
    }
}

fn autocomplete() -> MountResult<MountPlan> {
    view! {
        <Autocomplete
            label="Search"
            value={ComboboxText::Uncontrolled(String::from("a"))}
            items={items()}
            on_input={ComboboxInputHandler::new(|_: String| {})}
            on_select={|_: String, _| {}}
            options={AutocompleteOptions::new()}
            handle={AutocompleteHandle::new()}
        />
    }
}

fn dropdown_menu() -> MountResult<MountPlan> {
    view! {
        <DropdownMenu
            trigger="Actions"
            items={menu_items()}
            on_select={|_: MenuSelection| {}}
            options={DropdownMenuOptions::new().label("Actions menu")}
            handle={MenuHandle::new()}
        />
    }
}

fn menu() -> MountResult<MountPlan> {
    view! {
        <Menu
            items={menu_items()}
            on_select={|_: MenuSelection| {}}
            options={MenuOptions::new().label("Actions")}
        />
    }
}

fn dialog() -> MountResult<MountPlan> {
    let controller = DialogController::new(DialogOptions::default())?;
    let open = controller.clone();
    let close = controller.clone();
    view! {
        <view>
            <button aria:label="Open" on:click={move || open.open()}>"Open"</button>
            <Dialog
                title="Rename this file?"
                description="The name is used across the project."
                controller={controller}
            >
                <button aria:label="Close" on:click={move || close.close()}>"Close"</button>
            </Dialog>
        </view>
    }
}

fn alert_dialog() -> MountResult<MountPlan> {
    let controller = DialogController::new(DialogOptions::default())?;
    let open = controller.clone();
    view! {
        <view>
            <button aria:label="Open" on:click={move || open.open()}>"Open"</button>
            <AlertDialog
                title="Delete this file?"
                message="This cannot be undone."
                on_confirm={|| {}}
                controller={controller}
                options={AlertDialogOptions::default()}
            />
        </view>
    }
}

fn sheet() -> MountResult<MountPlan> {
    let controller = SheetController::new(
        SheetOptions::default()
            .side(SheetSide::End)
            .size(Length::em(20.0)),
    )?;
    let open = controller.clone();
    let close = controller.clone();
    view! {
        <view>
            <button aria:label="Open" on:click={move || open.open()}>"Open"</button>
            <Sheet
                title="Filters"
                description="Narrow the results."
                controller={controller}
            >
                <button aria:label="Close" on:click={move || close.close()}>"Close"</button>
            </Sheet>
        </view>
    }
}

fn drawer() -> MountResult<MountPlan> {
    let controller = SheetController::new(
        SheetOptions::drawer()
            .side(SheetSide::Start)
            .size(Length::px(240.0)),
    )?;
    let trigger = element_ref();
    let open = controller.clone();
    view! {
        <view>
            <button ref={trigger} aria:label="Open" on:click={move || open.open()}>"Open"</button>
            <Drawer
                title="Navigation"
                description="Jump to a section."
                controller={controller}
                trigger={trigger}
            >
                <text>"Links"</text>
            </Drawer>
        </view>
    }
}

fn popover() -> MountResult<MountPlan> {
    let controller = PopoverController::new(PopoverOptions::default())?;
    view! {
        <Popover
            label="Settings"
            trigger_label="Open settings"
            controller={controller}
            trigger={|| view! { <text>"Open"</text> }}
        >
            <text>"Body"</text>
        </Popover>
    }
}

fn popconfirm() -> MountResult<MountPlan> {
    let controller = PopoverController::new(PopoverOptions::default())?;
    view! {
        <Popconfirm
            label="Delete this file?"
            trigger_label="Delete"
            message="This cannot be undone."
            on_confirm={|| {}}
            controller={controller}
            trigger={|| view! { <text>"Delete"</text> }}
            options={PopconfirmOptions::default()}
        />
    }
}

fn command_palette() -> MountResult<MountPlan> {
    let controller = CommandPaletteController::new(CommandPaletteOptions::default())?;
    let open = controller.clone();
    view! {
        <view>
            <button aria:label="Open palette" on:click={move || open.open()}>"Open palette"</button>
            <CommandPalette
                label="Commands"
                commands={vec![
                    CommandEntry::new("open-file", "Open file"),
                    CommandEntry::new("close-file", "Close file"),
                ]}
                controller={controller}
            />
        </view>
    }
}

fn open_choice(view: &mut TestWindow<'_>) -> Result<(), TestError> {
    view.click("Choice").map(|_| ())
}

fn open_actions(view: &mut TestWindow<'_>) -> Result<(), TestError> {
    view.click("Actions").map(|_| ())
}

fn open_trigger(view: &mut TestWindow<'_>) -> Result<(), TestError> {
    view.focus("Open")?;
    view.click("Open").map(|_| ())
}

fn open_settings(view: &mut TestWindow<'_>) -> Result<(), TestError> {
    view.focus("Open settings")?;
    view.click("Open settings").map(|_| ())
}

fn open_delete(view: &mut TestWindow<'_>) -> Result<(), TestError> {
    view.focus("Delete")?;
    view.click("Delete").map(|_| ())
}

fn open_palette(view: &mut TestWindow<'_>) -> Result<(), TestError> {
    view.focus("Open palette")?;
    view.click("Open palette").map(|_| ())
}
